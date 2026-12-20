//! Hottop KN-8828B-2K+ wire protocol: pure encode/decode, no I/O.
//!
//! !! The byte offsets below come from recollection of Artisan's `hottop.py`
//! !! and pyhottop. VERIFY them against those sources and real captures
//! !! before trusting them. All offsets live in `off` so fixing is one place.

pub const PACKET_LEN: usize = 36;
pub const HEADER: [u8; 7] = [0xA5, 0x96, 0xB0, 0xA0, 0x01, 0x01, 0x24];

/// Byte offsets within a 36-byte packet.
pub mod off {
    pub const HEATER: usize = 10; // 0..=100 (%)
    pub const FAN: usize = 11; // 0..=10
    pub const MAIN_FAN: usize = 12; // 0..=10
    pub const SOLENOID: usize = 16; // 0/1
    pub const DRUM: usize = 17; // 0/1
    pub const COOLING: usize = 18; // 0/1
    pub const ET: usize = 23; // u16 big-endian, deg C
    pub const BT: usize = 25; // u16 big-endian, deg C
    pub const CHECKSUM: usize = 35; // sum(0..35) mod 256
}

/// What we ask the roaster to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Command {
    pub heater: u8,   // 0..=100
    pub fan: u8,      // 0..=10
    pub main_fan: u8, // 0..=10
    pub solenoid: bool,
    pub drum: bool,
    pub cooling: bool,
}

impl Command {
    /// Heater off, cooling on, drum on: the state we fall back to on any fault.
    pub fn safe_state() -> Self {
        Self { heater: 0, fan: 10, main_fan: 10, solenoid: false, drum: true, cooling: true }
    }

    pub fn encode(&self) -> [u8; PACKET_LEN] {
        let mut b = [0u8; PACKET_LEN];
        b[..HEADER.len()].copy_from_slice(&HEADER);
        b[off::HEATER] = self.heater.min(100);
        b[off::FAN] = self.fan.min(10);
        b[off::MAIN_FAN] = self.main_fan.min(10);
        b[off::SOLENOID] = self.solenoid as u8;
        b[off::DRUM] = self.drum as u8;
        b[off::COOLING] = self.cooling as u8;
        b[off::CHECKSUM] = checksum(&b);
        b
    }
}

/// What the roaster reports.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub bean_temp_c: f32,
    pub env_temp_c: f32,
    pub state: Command,
    /// The exact 36 bytes received, for diagnostics.
    pub raw: [u8; PACKET_LEN],
}

impl Default for Reading {
    fn default() -> Self {
        Self { bean_temp_c: 0.0, env_temp_c: 0.0, state: Command::default(), raw: [0; PACKET_LEN] }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
    BadLength(usize),
    BadHeader,
    BadChecksum { expected: u8, got: u8 },
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for DecodeError {}

pub fn checksum(buf: &[u8; PACKET_LEN]) -> u8 {
    buf[..off::CHECKSUM].iter().fold(0u8, |a, &x| a.wrapping_add(x))
}

fn u16_be(b: &[u8], i: usize) -> u16 {
    ((b[i] as u16) << 8) | b[i + 1] as u16
}

pub fn decode(buf: &[u8]) -> Result<Reading, DecodeError> {
    if buf.len() != PACKET_LEN {
        return Err(DecodeError::BadLength(buf.len()));
    }
    if buf[0] != HEADER[0] || buf[1] != HEADER[1] {
        return Err(DecodeError::BadHeader);
    }
    let arr: [u8; PACKET_LEN] = buf.try_into().unwrap();
    let expected = checksum(&arr);
    if expected != arr[off::CHECKSUM] {
        return Err(DecodeError::BadChecksum { expected, got: arr[off::CHECKSUM] });
    }
    Ok(Reading {
        bean_temp_c: u16_be(buf, off::BT) as f32,
        env_temp_c: u16_be(buf, off::ET) as f32,
        state: Command {
            heater: buf[off::HEATER],
            fan: buf[off::FAN],
            main_fan: buf[off::MAIN_FAN],
            solenoid: buf[off::SOLENOID] != 0,
            drum: buf[off::DRUM] != 0,
            cooling: buf[off::COOLING] != 0,
        },
        raw: arr,
    })
}

/// Accumulates raw serial bytes and yields complete, checksum-valid packets,
/// resynchronising on the 0xA5 0x96 header after garbage.
#[derive(Default)]
pub struct Framer {
    buf: Vec<u8>,
}

impl Framer {
    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    pub fn next_reading(&mut self) -> Option<Reading> {
        loop {
            // find header
            let start = self.buf.windows(2).position(|w| w == [HEADER[0], HEADER[1]]);
            match start {
                None => {
                    // keep a trailing 0xA5 in case the header is split
                    let keep = self.buf.last().copied() == Some(HEADER[0]);
                    let n = self.buf.len();
                    self.buf.drain(..n - keep as usize);
                    return None;
                }
                Some(s) => {
                    self.buf.drain(..s);
                }
            }
            if self.buf.len() < PACKET_LEN {
                return None;
            }
            match decode(&self.buf[..PACKET_LEN]) {
                Ok(r) => {
                    self.buf.drain(..PACKET_LEN);
                    return Some(r);
                }
                Err(_) => {
                    self.buf.drain(..1); // false header; slide forward
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_reading_packet(bt: u16, et: u16) -> [u8; PACKET_LEN] {
        let mut b = Command { heater: 50, fan: 5, main_fan: 5, drum: true, ..Default::default() }.encode();
        b[off::BT] = (bt >> 8) as u8;
        b[off::BT + 1] = bt as u8;
        b[off::ET] = (et >> 8) as u8;
        b[off::ET + 1] = et as u8;
        b[off::CHECKSUM] = checksum(&b);
        b
    }

    #[test]
    fn command_roundtrips_through_decode() {
        let cmd = Command { heater: 70, fan: 6, main_fan: 4, solenoid: true, drum: true, cooling: false };
        let r = decode(&cmd.encode()).unwrap();
        assert_eq!(r.state, cmd);
    }

    #[test]
    fn values_are_clamped() {
        let b = Command { heater: 250, fan: 99, main_fan: 99, ..Default::default() }.encode();
        assert_eq!((b[off::HEATER], b[off::FAN], b[off::MAIN_FAN]), (100, 10, 10));
    }

    #[test]
    fn decodes_temperatures() {
        let r = decode(&fake_reading_packet(187, 205)).unwrap();
        assert_eq!((r.bean_temp_c, r.env_temp_c), (187.0, 205.0));
    }

    #[test]
    fn rejects_bad_checksum() {
        let mut p = fake_reading_packet(100, 100);
        p[off::CHECKSUM] ^= 0xFF;
        assert!(matches!(decode(&p), Err(DecodeError::BadChecksum { .. })));
    }

    #[test]
    fn framer_resyncs_after_garbage_and_split_reads() {
        let p = fake_reading_packet(150, 160);
        let mut f = Framer::default();
        f.push(&[0x00, 0xA5, 0x12, 0xFF]); // junk incl. false header start
        f.push(&p[..10]);
        assert!(f.next_reading().is_none());
        f.push(&p[10..]);
        let r = f.next_reading().unwrap();
        assert_eq!(r.bean_temp_c, 150.0);
        assert!(f.next_reading().is_none());
    }
}
