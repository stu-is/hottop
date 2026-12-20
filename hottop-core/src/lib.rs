//! Device abstraction, safety rules, controller thread, simulator, RoR.

mod controller;
mod ror;
mod safety;
mod sim;
#[cfg(feature = "serial")]
mod serial;

pub use controller::{spawn, Handle};
pub use hottop_proto::{Command, Reading};
pub use ror::RorCalculator;
pub use safety::enforce;
pub use sim::SimRoaster;
#[cfg(feature = "serial")]
pub use serial::SerialRoaster;

#[derive(Debug)]
pub enum RoasterError {
    Io(String),
    Timeout,
    Protocol(String),
}

impl std::fmt::Display for RoasterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for RoasterError {}

/// One command out, one reading back. Implemented by the real serial device
/// and by the simulator so everything above can be tested without hardware.
pub trait Roaster {
    fn exchange(&mut self, cmd: &Command) -> Result<Reading, RoasterError>;
}
