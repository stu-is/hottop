//! Usage:
//!   hottop-cli --sim                     monitor the simulator
//!   hottop-cli <port>                    monitor (drum + fans on, heater OFF)
//!   hottop-cli --probe <port>            step through cooling / solenoid / heater
//!   hottop-cli --probe --sim             dry-run the probe against the simulator
//!   add --raw to the probe to print each packet as hex
//!
//! Plain monitor mode never turns the heater on. Probe mode turns it on at
//! 10% for a few seconds, only after you type "yes".
//!
//! Ctrl-C is caught: the loop ends, the handle drops, and the controller
//! sends the safe state (heater off, cooling on, drum on).

use hottop_core::{spawn, Command, Handle, RorCalculator, SerialRoaster, SimRoaster};
use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let probe = args.iter().any(|a| a == "--probe");
    let raw = args.iter().any(|a| a == "--raw");
    let target = args.iter().find(|a| *a != "--probe" && *a != "--raw").cloned().unwrap_or_else(|| {
        eprintln!("usage: hottop-cli [--probe] [--raw] --sim | <serial-port>");
        std::process::exit(2);
    });

    let stop = Arc::new(AtomicBool::new(false));
    {
        let s = stop.clone();
        ctrlc::set_handler(move || s.store(true, Ordering::SeqCst)).expect("cannot install Ctrl-C handler");
    }

    let handle = if target == "--sim" {
        spawn(SimRoaster::new(), Duration::from_millis(200))
    } else {
        match SerialRoaster::open(&target) {
            Ok(dev) => spawn(dev, Duration::from_millis(1000)),
            Err(e) => {
                eprintln!("cannot open {target}: {e}");
                std::process::exit(1);
            }
        }
    };

    if probe {
        run_probe(&handle, &stop, raw);
    } else {
        run_monitor(&handle, &stop);
    }
    // `handle` drops here -> controller sends the safe state.
    println!("Done. Roaster left in safe state (heater off, cooling + drum on). Power it off at its switch when finished.");
}

fn baseline() -> Command {
    Command { heater: 0, fan: 5, main_fan: 5, drum: true, ..Default::default() }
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

// ---------------------------------------------------------------- probe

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
        Step { name: "fan (byte 11) = 5 only", cmd: Command { fan: 5, ..off }, readings: 3, hint: "note any airflow change", heater_step: false },
        Step { name: "main fan (byte 12) = 5 only", cmd: Command { main_fan: 5, ..off }, readings: 3, hint: "note any airflow change", heater_step: false },
        Step { name: "cooling only", cmd: Command { cooling: true, ..off }, readings: 3, hint: "cooling tray motor / stirrer", heater_step: false },
        Step { name: "solenoid only", cmd: Command { solenoid: true, ..off }, readings: 3, hint: "a click; the drop door may open", heater_step: false },
        Step {
            name: "heater 10% (drum + main fan on)",
            cmd: Command { heater: 10, main_fan: 5, drum: true, ..off },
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
    if rep.main_fan != want.main_fan { d.push(format!("main fan {} (want {})", rep.main_fan, want.main_fan)); }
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
        println!("  #   BT    ET | reported: heat fan main drum cool sol | status");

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
                " {:2} {:5.0} {:5.0} |          {:4} {:3} {:4} {:4} {:4} {:3} | {}",
                got, r.bean_temp_c, r.env_temp_c, s.heater, s.fan, s.main_fan,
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
