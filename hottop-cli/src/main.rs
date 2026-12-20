//! Usage:
//!   hottop-cli --sim                     monitor the simulator
//!   hottop-cli <port>                    monitor (drum + fans on, heater OFF)
//!   hottop-cli --probe <port>            step through cooling / solenoid / heater
//!   hottop-cli --probe --sim             dry-run the probe against the simulator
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
    let target = args.iter().find(|a| *a != "--probe").cloned().unwrap_or_else(|| {
        eprintln!("usage: hottop-cli [--probe] --sim | <serial-port>");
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
        run_probe(&handle, &stop);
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

struct Step {
    name: &'static str,
    cmd: Command,
    readings: usize,
    hint: &'static str,
    /// Does the roaster's reported state reflect what we asked for?
    check: fn(&Command) -> bool,
    heater_step: bool,
}

fn steps() -> Vec<Step> {
    let b = baseline();
    vec![
        Step {
            name: "baseline (drum + fans)",
            cmd: b,
            readings: 4,
            hint: "drum turning, fans running",
            check: |s| s.drum && s.fan == 5 && s.main_fan == 5 && !s.cooling && !s.solenoid && s.heater == 0,
            heater_step: false,
        },
        Step {
            name: "cooling motor ON",
            cmd: Command { cooling: true, ..b },
            readings: 6,
            hint: "listen for the cooling tray motor / stirrer",
            check: |s| s.cooling,
            heater_step: false,
        },
        Step {
            name: "solenoid ON",
            cmd: Command { solenoid: true, ..b },
            readings: 4,
            hint: "listen for a click; the bean drop door may open",
            check: |s| s.solenoid,
            heater_step: false,
        },
        Step {
            name: "heater 10%",
            cmd: Command { heater: 10, ..b },
            readings: 8,
            hint: "element warms; ET should start creeping up; feel the exhaust",
            check: |s| s.heater == 10,
            heater_step: true,
        },
        Step {
            name: "heater OFF",
            cmd: b,
            readings: 3,
            hint: "heater reported 0",
            check: |s| s.heater == 0,
            heater_step: false,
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

fn run_probe(handle: &Handle, stop: &AtomicBool) {
    println!("PROBE MODE");
    println!("Make sure the drum is EMPTY, the roaster is on a stable surface, and the chaff tray is in place.");
    if !confirm("Ready?") {
        println!("Aborted.");
        return;
    }

    let mut summary: Vec<(&'static str, String)> = Vec::new();

    'steps: for step in steps() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        if step.heater_step {
            println!();
            println!("HEATER TEST: 10% for about {} seconds. Keep a hand near the power switch.", step.readings);
            if !confirm("Proceed with heater?") {
                summary.push((step.name, "SKIPPED".into()));
                break 'steps; // don't run later steps that assume heater state
            }
        }

        println!("\n== {} -- {}", step.name, step.hint);
        println!("  #   BT    ET | rep: heat fan main drum cool sol | matches");
        let _ = handle.commands.send(step.cmd);

        let mut last_ok = false;
        let mut got = 0usize;
        while got < step.readings {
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
            last_ok = (step.check)(&s);
            println!(
                " {:2} {:5.0} {:5.0} |      {:4} {:3} {:4} {:4} {:4} {:3} | {}",
                got,
                r.bean_temp_c,
                r.env_temp_c,
                s.heater,
                s.fan,
                s.main_fan,
                s.drum as u8,
                s.cooling as u8,
                s.solenoid as u8,
                // the first reading may still reflect the previous command
                if last_ok { "yes" } else if got == 1 { "(lag?)" } else { "NO" }
            );
        }
        summary.push((step.name, if last_ok { "reported state matches".into() } else { "MISMATCH".into() }));
    }

    // Always return to a safe command before summarising.
    let _ = handle.commands.send(Command::safe_state());

    println!("\n==== SUMMARY ====");
    for (name, res) in &summary {
        println!("{name:28} {res}");
    }
    println!();
    println!("Also note what you OBSERVED for each step (sound, click, heat). The reported state only");
    println!("proves the roaster echoed the byte; your eyes and ears prove the byte does what we think.");
    println!("A MISMATCH on a step means that control byte's offset is probably wrong.");
}
