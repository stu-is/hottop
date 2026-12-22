//! hottop-cli: monitor, probe, and interactive control of a Hottop roaster.
//!
//! Usage: hottop-cli [options] <serial-port | --sim>
//!
//! Modes (default is monitor):
//!   (none)              monitor for 60 s: drum + fan on, heater OFF
//!   --probe [--raw]     step through each control one at a time (see docs/PROTOCOL.md)
//!   --control           interactive control, INCLUDING THE HEATER
//!
//! Control-mode options:
//!   --max-heater N      heater cap in percent, 0-100 (default 50)
//!   --max-temp N        trip if BT or ET exceeds N deg C (default 250)
//!   --heater-timeout S  heater turns itself off S seconds after the last
//!                       `heater` command (default 120)
//!
//! Ctrl-C is caught: the loop ends, the handle drops, and the controller
//! sends the safe state (heater off, cooling on, drum on, fan 10).

use hottop_core::{enforce, spawn, Command, Handle, RorCalculator, SerialRoaster, SimRoaster};
use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

struct Options {
    sim: bool,
    port: Option<String>,
    probe: bool,
    raw: bool,
    control: bool,
    max_heater: u8,
    max_temp: f32,
    heater_timeout: Duration,
}

fn usage() -> ! {
    eprintln!("usage: hottop-cli [--probe [--raw] | --control [--max-heater N] [--max-temp N] [--heater-timeout S]] <serial-port | --sim>");
    std::process::exit(2);
}

fn number(it: &mut impl Iterator<Item = String>, flag: &str) -> f64 {
    it.next().and_then(|v| v.parse().ok()).unwrap_or_else(|| {
        eprintln!("{flag} needs a number");
        std::process::exit(2);
    })
}

fn parse_args() -> Options {
    let mut o = Options {
        sim: false,
        port: None,
        probe: false,
        raw: false,
        control: false,
        max_heater: 50,
        max_temp: 250.0,
        heater_timeout: Duration::from_secs(120),
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--sim" => o.sim = true,
            "--probe" => o.probe = true,
            "--raw" => o.raw = true,
            "--control" => o.control = true,
            "--max-heater" => o.max_heater = number(&mut it, "--max-heater").clamp(0.0, 100.0) as u8,
            "--max-temp" => o.max_temp = number(&mut it, "--max-temp") as f32,
            "--heater-timeout" => o.heater_timeout = Duration::from_secs_f64(number(&mut it, "--heater-timeout").max(1.0)),
            "-h" | "--help" => {
                println!("see the header of hottop-cli/src/main.rs");
                usage();
            }
            s if s.starts_with("--") => {
                eprintln!("unknown option {s}");
                usage();
            }
            _ => o.port = Some(a.clone()),
        }
    }
    if !o.sim && o.port.is_none() {
        usage();
    }
    if o.probe && o.control {
        eprintln!("--probe and --control cannot be combined");
        usage();
    }
    o
}

fn main() {
    let o = parse_args();

    let stop = Arc::new(AtomicBool::new(false));
    {
        let s = stop.clone();
        ctrlc::set_handler(move || s.store(true, Ordering::SeqCst)).expect("cannot install Ctrl-C handler");
    }

    let handle = if o.sim {
        spawn(SimRoaster::new(), Duration::from_millis(200))
    } else {
        let port = o.port.as_deref().unwrap();
        match SerialRoaster::open(port) {
            Ok(dev) => spawn(dev, Duration::from_millis(1000)),
            Err(e) => {
                eprintln!("cannot open {port}: {e}");
                std::process::exit(1);
            }
        }
    };

    if o.probe {
        run_probe(&handle, &stop, o.raw);
    } else if o.control {
        run_control(&handle, &stop, &o);
    } else {
        run_monitor(&handle, &stop);
    }
    // `handle` drops here -> controller sends the safe state.
    println!("Done. Roaster left in safe state (heater off, cooling + drum on). Power it off at its switch when finished.");
}

fn baseline() -> Command {
    Command { heater: 0, fan: 5, drum: true, ..Default::default() }
}

fn run_monitor(handle: &Handle, stop: &AtomicBool) {
    let _ = handle.commands.send(baseline());
    let start = Instant::now();
    let mut ror = RorCalculator::new(30.0);
    println!("t(s)   BT(C)  ET(C)  RoR(C/min)");
    while start.elapsed() < Duration::from_secs(60) && !stop.load(Ordering::SeqCst) {
        if let Ok(r) = handle.readings.recv_timeout(Duration::from_secs(3)) {
            let t = start.elapsed().as_secs_f64();
            let rr = ror.push(t, r.bean_temp_c as f64).map_or("-".into(), |v| format!("{v:.1}"));
            println!("{t:5.1}  {:5.0}  {:5.0}  {rr}", r.bean_temp_c, r.env_temp_c);
        }
        while let Ok(e) = handle.errors.try_recv() {
            eprintln!("error: {e}");
        }
    }
}

// -------------------------------------------------------------- control

/// What the operator has asked for, plus the safety latches around the heater.
struct Ctl {
    desired: Command,
    heater_set_at: Option<Instant>,
    tripped: bool,
}

enum Flow {
    Continue,
    Quit,
}

impl Ctl {
    fn new() -> Self {
        Self { desired: baseline(), heater_set_at: None, tripped: false }
    }

    /// After any change: if the heater is no longer allowed, switch it off
    /// explicitly, so it cannot silently resume when the condition clears.
    fn drop_heater_if_inhibited(&mut self) {
        if self.desired.heater > 0 && enforce(self.desired).heater == 0 {
            self.desired.heater = 0;
            self.heater_set_at = None;
            println!("heater turned off: it needs the drum on, fan above 0 and cooling off");
        }
    }

    fn set_heater(&mut self, n: u32, max: u8) {
        let n = if n > max as u32 {
            println!("capped at {max}% (see --max-heater)");
            max as u32
        } else {
            n
        };
        if n > 0 {
            if self.tripped {
                println!("refused: over-temperature trip is active; type 'reset' first");
                return;
            }
            let mut trial = self.desired;
            trial.heater = n as u8;
            if enforce(trial).heater == 0 {
                println!("refused: heater needs the drum on, fan above 0 and cooling off");
                return;
            }
            self.desired.heater = n as u8;
            self.heater_set_at = Some(Instant::now());
        } else {
            self.desired.heater = 0;
            self.heater_set_at = None;
        }
        println!("heater {}%", self.desired.heater);
    }

    /// Returns true if the command changed and must be sent.
    fn check_trip(&mut self, bt: f32, et: f32, limit: f32) -> bool {
        if self.tripped || (bt <= limit && et <= limit) {
            return false;
        }
        self.tripped = true;
        self.desired.heater = 0;
        self.desired.cooling = true;
        self.heater_set_at = None;
        println!("!! TRIP: BT {bt:.0} / ET {et:.0} is above {limit:.0} C. Heater off, cooling on. Type 'reset' to clear.");
        true
    }

    /// Returns true if the command changed and must be sent.
    fn check_timeout(&mut self, timeout: Duration) -> bool {
        match self.heater_set_at {
            Some(at) if self.desired.heater > 0 && at.elapsed() >= timeout => {
                self.desired.heater = 0;
                self.heater_set_at = None;
                println!("heater timeout: heater off. Type 'heater N' again to continue.");
                true
            }
            _ => false,
        }
    }
}

fn parse_on_off(v: &str) -> Option<bool> {
    match v.to_ascii_lowercase().as_str() {
        "on" | "1" | "true" | "yes" => Some(true),
        "off" | "0" | "false" | "no" => Some(false),
        _ => None,
    }
}

fn print_help(max_heater: u8) {
    println!("  heater N        set heater to N percent (0-{max_heater}); 0 turns it off");
    println!("  fan N           fan 0-10");
    println!("  drum on|off     drum motor");
    println!("  cool on|off     cooling motor (turns the heater off)");
    println!("  solenoid on|off bean drop door");
    println!("  stop            safe state: heater 0, fan 10, drum on, cooling on");
    println!("  reset           clear an over-temperature trip");
    println!("  status          show what is requested");
    println!("  quit            safe state and exit (also Ctrl-C)");
}

fn handle_line(line: &str, c: &mut Ctl, max_heater: u8) -> Flow {
    let mut words = line.split_whitespace();
    let Some(cmd) = words.next() else { return Flow::Continue };
    let cmd = cmd.to_ascii_lowercase();
    let arg = words.next();

    match (cmd.as_str(), arg) {
        ("heater" | "h", Some(v)) => match v.parse::<u32>() {
            Ok(n) => c.set_heater(n, max_heater),
            Err(_) => println!("usage: heater <0-{max_heater}>"),
        },
        ("fan" | "f", Some(v)) => match v.parse::<u32>() {
            Ok(n) => {
                c.desired.fan = n.min(10) as u8;
                println!("fan {}", c.desired.fan);
                c.drop_heater_if_inhibited();
            }
            Err(_) => println!("usage: fan <0-10>"),
        },
        ("drum", Some(v)) => match parse_on_off(v) {
            Some(b) => {
                c.desired.drum = b;
                println!("drum {}", if b { "on" } else { "off" });
                c.drop_heater_if_inhibited();
            }
            None => println!("usage: drum on|off"),
        },
        ("cool" | "cooling", Some(v)) => match parse_on_off(v) {
            Some(b) => {
                c.desired.cooling = b;
                println!("cooling {}", if b { "on" } else { "off" });
                c.drop_heater_if_inhibited();
            }
            None => println!("usage: cool on|off"),
        },
        ("solenoid" | "sol", Some(v)) => match parse_on_off(v) {
            Some(b) => {
                c.desired.solenoid = b;
                println!("solenoid {}", if b { "on" } else { "off" });
            }
            None => println!("usage: solenoid on|off"),
        },
        ("stop" | "s", _) => {
            c.desired = Command::safe_state();
            c.heater_set_at = None;
            println!("safe state: heater off, fan 10, drum on, cooling on");
        }
        ("reset", _) => {
            c.tripped = false;
            println!("trip cleared (heater stays off until you set it)");
        }
        ("status", _) => {
            let d = c.desired;
            println!(
                "requested: heater {}% fan {} drum {} cool {} solenoid {}{}",
                d.heater, d.fan, d.drum as u8, d.cooling as u8, d.solenoid as u8,
                if c.tripped { "  [TRIPPED]" } else { "" }
            );
        }
        ("help" | "?", _) => print_help(max_heater),
        ("quit" | "q" | "exit", _) => return Flow::Quit,
        _ => println!("unknown command; type 'help'"),
    }
    Flow::Continue
}

fn run_control(handle: &Handle, stop: &AtomicBool, o: &Options) {
    println!("CONTROL MODE: the heater can be switched on.");
    println!(
        "Limits: heater max {}%, trip above {:.0} C (BT or ET), heater turns itself off {} s after your last 'heater' command.",
        o.max_heater, o.max_temp, o.heater_timeout.as_secs()
    );
    println!("Temperatures are only verified at room temperature; compare them with the roaster's own display.");
    println!("Stay with the roaster, on a stable surface, chaff tray in place. 'stop' or Ctrl-C returns to the safe state.");
    if !confirm("Enable heater control?") {
        println!("Aborted.");
        return;
    }

    // Read stdin on its own thread so the status loop never blocks on typing.
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            let Ok(l) = line else { break };
            if tx.send(l).is_err(){
                break;
            }
        }
    });

    let mut ctl = Ctl::new();
    let _ = handle.commands.send(ctl.desired);
    let start = Instant::now();
    let mut ror = RorCalculator::new(30.0);
    let mut last_print: Option<Instant> = None;

    println!("Drum and fan 5 are on, heater off. Type 'help' for commands.");
    println!("  t(s)    BT    ET   RoR | heat fan drum cool sol | sync");

    'main: loop {
        if stop.load(Ordering::SeqCst) {
            println!("Ctrl-C: stopping.");
            break;
        }

        // operator input
        loop {
            match rx.try_recv() {
                Ok(line) => {
                    let flow = handle_line(&line, &mut ctl, o.max_heater);
                    let _ = handle.commands.send(ctl.desired);
                    if let Flow::Quit = flow {
                        break 'main;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => break 'main, // stdin closed
            }
        }

        // roaster readings drive the loop clock and the safety checks
        match handle.readings.recv_timeout(Duration::from_millis(500)) {
            Ok(r) => {
                let t = start.elapsed().as_secs_f64();
                let rate = ror.push(t, r.bean_temp_c as f64);
                if ctl.check_trip(r.bean_temp_c, r.env_temp_c, o.max_temp) {
                    let _ = handle.commands.send(ctl.desired);
                }
                if ctl.check_timeout(o.heater_timeout) {
                    let _ = handle.commands.send(ctl.desired);
                }
                if last_print.map_or(true, |p| p.elapsed() >= Duration::from_secs(1)) {
                    last_print = Some(Instant::now());
                    let s = r.state;
                    let sync = if s == enforce(ctl.desired) { "ok" } else { "syncing" };
                    let rr = rate.map_or("    -".to_string(), |v| format!("{v:5.1}"));
                    println!(
                        "{t:6.1} {:5.0} {:5.0} {rr} | {:4} {:3} {:4} {:4} {:3} | {sync}",
                        r.bean_temp_c, r.env_temp_c, s.heater, s.fan, s.drum as u8, s.cooling as u8, s.solenoid as u8
                    );
                }
            }
            Err(e) if e.is_disconnected() => {
                eprintln!("device thread ended; stopping.");
                break;
            }
            Err(_) => {}
        }
        while let Ok(e) = handle.errors.try_recv() {
            eprintln!("error: {e}");
        }
    }

    let _ = handle.commands.send(Command::safe_state());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heater_is_capped() {
        let mut c = Ctl::new();
        handle_line("heater 80", &mut c, 50);
        assert_eq!(c.desired.heater, 50);
    }

    #[test]
    fn heater_refused_without_drum_or_fan() {
        let mut c = Ctl::new();
        c.desired = Command::default(); // everything off
        handle_line("heater 30", &mut c, 50);
        assert_eq!(c.desired.heater, 0);
        handle_line("drum on", &mut c, 50);
        handle_line("heater 30", &mut c, 50); // fan still 0
        assert_eq!(c.desired.heater, 0);
        handle_line("fan 5", &mut c, 50);
        handle_line("heater 30", &mut c, 50);
        assert_eq!(c.desired.heater, 30);
    }

    #[test]
    fn heater_does_not_resume_after_cooling_toggles() {
        let mut c = Ctl::new();
        handle_line("heater 30", &mut c, 50);
        assert_eq!(c.desired.heater, 30);
        handle_line("cool on", &mut c, 50);
        assert_eq!(c.desired.heater, 0);
        handle_line("cool off", &mut c, 50);
        assert_eq!(c.desired.heater, 0, "heater must stay off until set again");
    }

    #[test]
    fn heater_off_when_fan_or_drum_removed() {
        let mut c = Ctl::new();
        handle_line("heater 30", &mut c, 50);
        handle_line("fan 0", &mut c, 50);
        assert_eq!(c.desired.heater, 0);
    }

    #[test]
    fn over_temperature_trips_and_blocks_heater() {
        let mut c = Ctl::new();
        handle_line("heater 30", &mut c, 50);
        assert!(c.check_trip(100.0, 260.0, 250.0));
        assert_eq!(c.desired.heater, 0);
        assert!(c.desired.cooling);
        handle_line("cool off", &mut c, 50);
        handle_line("heater 20", &mut c, 50);
        assert_eq!(c.desired.heater, 0, "refused while tripped");
        handle_line("reset", &mut c, 50);
        handle_line("heater 20", &mut c, 50);
        assert_eq!(c.desired.heater, 20);
    }

    #[test]
    fn trip_fires_once() {
        let mut c = Ctl::new();
        assert!(c.check_trip(300.0, 100.0, 250.0));
        assert!(!c.check_trip(300.0, 100.0, 250.0));
    }

    #[test]
    fn heater_times_out() {
        let mut c = Ctl::new();
        handle_line("heater 30", &mut c, 50);
        assert!(!c.check_timeout(Duration::from_secs(3600)));
        assert_eq!(c.desired.heater, 30);
        assert!(c.check_timeout(Duration::ZERO));
        assert_eq!(c.desired.heater, 0);
    }

    #[test]
    fn stop_returns_to_safe_state() {
        let mut c = Ctl::new();
        handle_line("heater 30", &mut c, 50);
        handle_line("stop", &mut c, 50);
        assert_eq!(c.desired, Command::safe_state());
        assert!(c.heater_set_at.is_none());
    }

    #[test]
    fn quit_and_bad_input() {
        let mut c = Ctl::new();
        assert!(matches!(handle_line("quit", &mut c, 50), Flow::Quit));
        assert!(matches!(handle_line("heater banana", &mut c, 50), Flow::Continue));
        assert!(matches!(handle_line("", &mut c, 50), Flow::Continue));
        assert_eq!(c.desired.heater, 0);
    }
}

// ---------------------------------------------------------------- probe

/// Readings discarded after each command change: the controller may be
/// mid-exchange with the old command, and the roaster's report trails by one.
const SETTLE: usize = 2;

struct Step {
    name: &'static str,
    cmd: Command,
    readings: usize,
    hint: &'static str,
    heater_step: bool,
}

fn steps() -> Vec<Step> {
    let off = Command::default();
    vec![
        Step { name: "everything OFF", cmd: off, readings: 3, hint: "drum, fans and cooling should all stop", heater_step: false },
        Step { name: "drum only", cmd: Command { drum: true, ..off }, readings: 3, hint: "drum turns, nothing else", heater_step: false },
        Step { name: "fan = 5 only", cmd: Command { fan: 5, ..off }, readings: 3, hint: "note any airflow change", heater_step: false },
        Step { name: "cooling only", cmd: Command { cooling: true, ..off }, readings: 3, hint: "cooling tray motor / stirrer", heater_step: false },
        Step { name: "solenoid only", cmd: Command { solenoid: true, ..off }, readings: 3, hint: "a click; the drop door may open", heater_step: false },
        Step {
            name: "heater 10% (drum + fan on)",
            cmd: Command { heater: 10, fan: 5, drum: true, ..off },
            readings: 6,
            hint: "element warms; ET creeps up; feel the exhaust",
            heater_step: true,
        },
    ]
}

fn confirm(prompt: &str) -> bool {
    print!("{prompt} Type 'yes' to continue: ");
    let _ = io::stdout().flush();
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line).ok();
    line.trim() == "yes"
}

fn field_diffs(rep: &Command, want: &Command) -> String {
    let mut d: Vec<String> = Vec::new();
    if rep.heater != want.heater { d.push(format!("heater {} (want {})", rep.heater, want.heater)); }
    if rep.fan != want.fan { d.push(format!("fan {} (want {})", rep.fan, want.fan)); }
    if rep.drum != want.drum { d.push(format!("drum {} (want {})", rep.drum as u8, want.drum as u8)); }
    if rep.cooling != want.cooling { d.push(format!("cooling {} (want {})", rep.cooling as u8, want.cooling as u8)); }
    if rep.solenoid != want.solenoid { d.push(format!("solenoid {} (want {})", rep.solenoid as u8, want.solenoid as u8)); }
    d.join(", ")
}

fn run_probe(handle: &Handle, stop: &AtomicBool, raw: bool) {
    println!("PROBE MODE");
    println!("Make sure the drum is EMPTY, the roaster is on a stable surface, and the chaff tray is in place.");
    println!("Power-cycle the roaster before starting so it begins from a clean state.");
    println!("Each step changes ONE thing. Note what you hear, see or feel in each step.");
    if !confirm("Ready?") {
        println!("Aborted.");
        return;
    }

    let mut summary: Vec<(&'static str, String)> = Vec::new();
    let mut prev_raw: Option<[u8; 36]> = None;

    'steps: for step in steps() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        if step.heater_step {
            println!();
            println!("HEATER TEST: 10% for about {} seconds. Keep a hand near the power switch.", SETTLE + step.readings);
            if !confirm("Proceed with heater?") {
                summary.push((step.name, "SKIPPED".into()));
                break 'steps;
            }
        }

        println!("\n== {} -- {}", step.name, step.hint);
        println!("  #   BT    ET | reported: heat fan drum cool sol | status");

        // Drop readings that queued up while we waited, then change the command.
        while handle.readings.try_recv().is_ok() {}
        let _ = handle.commands.send(step.cmd);

        let total = SETTLE + step.readings;
        let mut got = 0usize;
        let mut last_state: Option<Command> = None;
        while got < total {
            if stop.load(Ordering::SeqCst) {
                summary.push((step.name, "INTERRUPTED".into()));
                break 'steps;
            }
            if let Ok(e) = handle.errors.try_recv() {
                eprintln!("controller error: {e}");
                summary.push((step.name, format!("ERROR: {e}")));
                break 'steps;
            }
            let Ok(r) = handle.readings.recv_timeout(Duration::from_secs(3)) else {
                summary.push((step.name, "NO READINGS".into()));
                break 'steps;
            };
            got += 1;
            let s = r.state;
            let settling = got <= SETTLE;
            if !settling {
                last_state = Some(s);
            }
            let status = if settling { "settling" } else if s == step.cmd { "match" } else { "DIFFERS" };
            println!(
                " {:2} {:5.0} {:5.0} |          {:4} {:4} {:4} {:4} {:3} | {}",
                got, r.bean_temp_c, r.env_temp_c, s.heater, s.fan,
                s.drum as u8, s.cooling as u8, s.solenoid as u8, status
            );
            if let Some(p) = prev_raw {
                if p != r.raw {
                    let ch: Vec<String> = (0..r.raw.len())
                        .filter(|&i| p[i] != r.raw[i])
                        .map(|i| format!("[{i}] {:02X}->{:02X}", p[i], r.raw[i]))
                        .collect();
                    println!("     CHANGED {}", ch.join("  "));
                }
            }
            if raw {
                let hex: Vec<String> = r.raw.iter().map(|b| format!("{b:02X}")).collect();
                println!("     RAW {}", hex.join(" "));
            }
            prev_raw = Some(r.raw);
        }
        let res = match last_state {
            Some(s) if s == step.cmd => "reported state matches".to_string(),
            Some(s) => format!("differs: {}", field_diffs(&s, &step.cmd)),
            None => "NO READINGS".to_string(),
        };
        summary.push((step.name, res));
    }

    // Always return to a safe command before summarising.
    let _ = handle.commands.send(Command::safe_state());

    println!("\n==== SUMMARY ====");
    for (name, res) in &summary {
        println!("{name:34} {res}");
    }
    println!();
    println!("Also note what you OBSERVED in each step (sound, click, airflow, heat).");
    println!("CHANGED lines show which packet bytes moved, which tells us the true reply layout.");
}
