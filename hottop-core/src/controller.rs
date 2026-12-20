use crate::{safety::enforce, Roaster};
use crossbeam_channel::{bounded, unbounded, Receiver, Sender, TryRecvError};
use hottop_proto::{Command, Reading};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const MAX_CONSECUTIVE_ERRORS: u32 = 5;

pub struct Handle {
    pub commands: Sender<Command>,
    pub readings: Receiver<Reading>,
    pub errors: Receiver<String>,
    join: Option<JoinHandle<()>>,
}

impl Drop for Handle {
    fn drop(&mut self) {
        // Dropping `commands` (field drop happens after this) ends the loop,
        // which sends the safe state. Join so exit is orderly.
        let (dead, _) = bounded(1);
        self.commands = dead;
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// Owns the device on a dedicated thread. Heartbeats the last desired command
/// every `tick`, publishes readings, and falls back to the safe state on faults
/// or when the handle is dropped.
pub fn spawn<R: Roaster + Send + 'static>(mut dev: R, tick: Duration) -> Handle {
    let (cmd_tx, cmd_rx) = unbounded::<Command>();
    let (read_tx, read_rx) = unbounded::<Reading>();
    let (err_tx, err_rx) = unbounded::<String>();

    let join = thread::spawn(move || {
        // Idle until told otherwise: connecting must not start motors.
        // (Fault fallback still uses Command::safe_state().)
        let mut desired = Command::default();
        let mut consecutive_errors = 0u32;
        loop {
            // keep only the latest requested command
            loop {
                match cmd_rx.try_recv() {
                    Ok(c) => desired = c,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        let _ = dev.exchange(&Command::safe_state());
                        return;
                    }
                }
            }
            match dev.exchange(&enforce(desired)) {
                Ok(r) => {
                    consecutive_errors = 0;
                    let _ = read_tx.send(r);
                }
                Err(e) => {
                    consecutive_errors += 1;
                    let _ = err_tx.send(e.to_string());
                    if consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
                        let _ = dev.exchange(&Command::safe_state());
                        let _ = err_tx.send("too many errors; controller stopped".into());
                        return;
                    }
                }
            }
            thread::sleep(tick);
        }
    });

    Handle { commands: cmd_tx, readings: read_rx, errors: err_rx, join: Some(join) }
}
