use crate::{Roaster, RoasterError};
use hottop_proto::{Command, Framer, Reading};
use std::io::{Read, Write};
use std::time::{Duration, Instant};

pub struct SerialRoaster {
    port: Box<dyn serialport::SerialPort>,
    framer: Framer,
}

impl SerialRoaster {
    pub fn open(path: &str) -> Result<Self, RoasterError> {
        let port = serialport::new(path, 115_200)
            .data_bits(serialport::DataBits::Eight)
            .parity(serialport::Parity::None)
            .stop_bits(serialport::StopBits::One)
            .flow_control(serialport::FlowControl::None)
            .timeout(Duration::from_millis(100))
            .open()
            .map_err(|e| RoasterError::Io(e.to_string()))?;
        Ok(Self { port, framer: Framer::default() })
    }
}

impl Roaster for SerialRoaster {
    fn exchange(&mut self, cmd: &Command) -> Result<Reading, RoasterError> {
        self.port.write_all(&cmd.encode()).map_err(|e| RoasterError::Io(e.to_string()))?;
        let deadline = Instant::now() + Duration::from_millis(1500);
        let mut buf = [0u8; 64];
        let mut latest = None;
        while Instant::now() < deadline {
            match self.port.read(&mut buf) {
                Ok(n) if n > 0 => {
                    self.framer.push(&buf[..n]);
                    while let Some(r) = self.framer.next_reading() {
                        latest = Some(r); // keep the newest if several queued
                    }
                    if latest.is_some() {
                        return Ok(latest.unwrap());
                    }
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(e) => return Err(RoasterError::Io(e.to_string())),
            }
        }
        Err(RoasterError::Timeout)
    }
}
