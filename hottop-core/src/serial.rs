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
        // The roaster appears to stream status packets continuously. Anything
        // buffered since the last exchange is stale, so drop it; otherwise
        // replies lag further behind with every tick.
        self.port
            .clear(serialport::ClearBuffer::Input)
            .map_err(|e| RoasterError::Io(e.to_string()))?;
        self.framer = Framer::default();

        self.port.write_all(&cmd.encode()).map_err(|e| RoasterError::Io(e.to_string()))?;
        self.port.flush().map_err(|e| RoasterError::Io(e.to_string()))?;

        let deadline = Instant::now() + Duration::from_millis(1500);
        let mut buf = [0u8; 256];
        while Instant::now() < deadline {
            match self.port.read(&mut buf) {
                Ok(n) if n > 0 => {
                    self.framer.push(&buf[..n]);
                    let mut latest = None;
                    while let Some(r) = self.framer.next_reading() {
                        latest = Some(r); // newest complete packet wins
                    }
                    if let Some(r) = latest {
                        return Ok(r);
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
