//! Usage:
//!   hottop-cli --sim
//!   hottop-cli /dev/ttyUSB0            (read-only: drum + fans on, heater OFF)
//!
//! The CLI never turns the heater on. Heat control belongs in a UI with a
//! visible stop button.

use hottop_core::{spawn, Command, RorCalculator, SerialRoaster, SimRoaster};
use std::time::{Duration, Instant};

fn main() {
    let arg = std::env::args().nth(1).unwrap_or_else(|| {
        eprintln!("usage: hottop-cli --sim | <serial-port>");
        std::process::exit(2);
    });

    let tick = Duration::from_millis(1000);
    let handle = if arg == "--sim" {
        spawn(SimRoaster::new(), Duration::from_millis(200))
    } else {
        match SerialRoaster::open(&arg) {
            Ok(dev) => spawn(dev, tick),
            Err(e) => {
                eprintln!("cannot open {arg}: {e}");
                std::process::exit(1);
            }
        }
    };

    // Monitoring only: drum and air on, no heat.
    let _ = handle.commands.send(Command { heater: 0, fan: 5, main_fan: 5, drum: true, ..Default::default() });

    let start = Instant::now();
    let mut ror = RorCalculator::new(30.0);
    println!("t(s)   BT(C)  ET(C)  RoR(C/min)");
    while start.elapsed() < Duration::from_secs(60) {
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
