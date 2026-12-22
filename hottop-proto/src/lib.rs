//! Hottop serial protocol: pure encode/decode, no I/O.
//!
//! The verified layout, how it was verified, and what is still unknown are in
//! `docs/PROTOCOL.md`. Packets captured from a real roaster live in
//! `tests/fixtures/real_packets.txt` and are checked by `tests/real_packets.rs`.

pub const PACKET_LEN: usize = 36;

/// Header the host sends. Accepted by real hardware, but never captured on
/// the wire (see docs/PROTOCOL.md, "Command packet").
pub const COMMAND_HEADER: [u8; 7] = [0xA5, 0x96, 0xB0, 0xA0, 0x01, 0x01, 0x24];

/// Header the roaster replies with, taken from real captures.
/// Bytes 2 and 3 are swapped relative to the command header.
pub const REPLY_HEADER: [u8; 7] = [0xA5, 0x96, 0xA0, 0xB0, 0x01, 0x01, 0x24];

/// Byte offsets within a 36-byte packet.
pub mod off {
    pub const HEATER: usize = 10; // 0..=100 (%)
    // byte 11: no effect found (tested at 5 and 10, alone and with cooling); always sent as 0
    pub const FAN: usize = 12; // 0..=10; main fan, echoed. It also runs the cooling fan.
    pub const SOLENOID: usize = 16; // 0/1, bean drop door
    pub const DRUM: usize = 17; // 0/1
    pub const COOLING: usize = 18; // 0/1
    pub const ALWAYS_ONE: usize = 19; // 01 in every captured reply; meaning unknown
    pub const ET: usize = 23; // u16 big-endian, deg C (environment)
    pub const BT: usize = 25; // u16 big-endian, deg C (bean)
    pub const CHECKSUM: usize = 35; // sum(bytes 0..=34) mod 256
}

/// What we ask the roaster to do, and also what it reports back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Command {
    pub heater: u8, // 0..=100
    pub fan: u8,    // 0..=10; also drives the cooling fan, so cooling needs fan > 0 to blow air
    pub solenoid: bool,
    pub drum: bool,
    pub cooling: bool,
}

impl Command {
    /// Heater off, cooling on, drum on, fan at maximum (which also runs the
    /// cooling fan): where we go on any fault.
    pub fn safe_state() -> Self {
        Self { heater: 0, fan: 10, solenoid: false, drum: true, cooling: true }
    }

    pub fn encode(&self) -> [u8; PACKET_LEN] {
        let mut b = [0u8; PACKET_LEN];
        b[..COMMAND_HEADER.len()].copy_from_slice(&COMMAND_HEADER);
        write_state(&mut b, self);
        b[off::CHECKSUM] = checksum(&b);
        b
    }
}

fn write_state(b: &mut [u8; PACKET_LEN], c: &Command) {
    b[off::HEATER] = c.heater.min(100);
    b[off::FAN] = c.fan.min(10);
    b[off::SOLENOID] = c.solenoid as u8;
    b[off::DRUM] = c.drum as u8;
    b[off::COOLING] = c.cooling as u8;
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

impl Reading {
    /// Builds a reading together with the reply packet a real roaster would send.
    /// Used by the simulator and by tests.
    pub fn new(bean_temp_c: f32, env_temp_c: f32, state: Command) -> Self {
        let mut r = Self { bean_temp_c, env_temp_c, state, raw: [0; PACKET_LEN] };
        r.raw = encode_reply(&r);
        r
    }
}

impl Default for Reading {
    fn default() -> Self {
        Self::new(0.0, 0.0, Command::default())
    }
}

/// Encodes the packet a roaster would send for `r` (ignores `r.raw`).
pub fn encode_reply(r: &Reading) -> [u8; PACKET_LEN] {
    let mut b = [0u8; PACKET_LEN];
    b[..REPLY_HEADER.len()].copy_from_slice(&REPLY_HEADER);
    write_state(&mut b, &r.state);
    b[off::ALWAYS_ONE] = 1;
    put_temp(&mut b, off::ET, r.env_temp_c);
    put_temp(&mut b, off::BT, r.bean_temp_c);
    b[off::CHECKSUM] = checksum(&b);
    b
}

fn put_temp(b: &mut [u8; PACKET_LEN], i: usize, deg_c: f32) {
    let v = deg_c.round().clamp(0.0, 65535.0) as u16;
    b[i] = (v >> 8) as u8;
    b[i + 1] = v as u8;
}

fn get_temp(b: &[u8], i: usize) -> f32 {
    (((b[i] as u16) << 8) | b[i + 1] as u16) as f32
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

/// Decodes a roaster reply. Requires the exact reply header, so a packet
/// that is really one of our commands is rejected.
pub fn decode(buf: &[u8]) -> Result<Reading, DecodeError> {
    if buf.len() != PACKET_LEN {
        return Err(DecodeError::BadLength(buf.len()));
    }
    if buf[..REPLY_HEADER.len()] != REPLY_HEADER {
        return Err(DecodeError::BadHeader);
    }
    let arr: [u8; PACKET_LEN] = buf.try_into().unwrap();
    let expected = checksum(&arr);
    if expected != arr[off::CHECKSUM] {
        return Err(DecodeError::BadChecksum { expected, got: arr[off::CHECKSUM] });
    }
    Ok(Reading {
        bean_temp_c: get_temp(buf, off::BT),
        env_temp_c: get_temp(buf, off::ET),
        state: Command {
            heater: buf[off::HEATER],
            fan: buf[off::FAN],
            solenoid: buf[off::SOLENOID] != 0,
            drum: buf[off::DRUM] != 0,
            cooling: buf[off::COOLING] != 0,
        },
        raw: arr,
    })
}

/// Accumulates raw serial bytes and yields complete, valid reply packets,
/// resynchronising on the 0xA5 0x96 start after garbage.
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
            let start = self.buf.windows(2).position(|w| w == [REPLY_HEADER[0], REPLY_HEADER[1]]);
            match start {
                None => {
                    // keep a trailing 0xA5 in case the header is split across reads
                    let keep = self.buf.last().copied() == Some(REPLY_HEADER[0]);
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
                    self.buf.drain(..1); // false start; slide forward
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_layout() {
        let cmd = Command { heater: 70, fan: 4, solenoid: true, drum: true, cooling: false };
        let b = cmd.encode();
        assert_eq!(&b[..7], &COMMAND_HEADER);
        assert_eq!(b[off::HEATER], 70);
        assert_eq!(b[off::FAN], 4);
        assert_eq!(b[11], 0, "byte 11 is not a control and is always sent as 0");
        assert_eq!(b[off::SOLENOID], 1);
        assert_eq!(b[off::DRUM], 1);
        assert_eq!(b[off::COOLING], 0);
        assert_eq!(b[off::CHECKSUM], checksum(&b));
    }

    #[test]
    fn command_values_are_clamped() {
        let b = Command { heater: 250, fan: 99, ..Default::default() }.encode();
        assert_eq!((b[off::HEATER], b[off::FAN]), (100, 10));
    }

    #[test]
    fn reply_roundtrips() {
        let state = Command { heater: 55, fan: 7, solenoid: false, drum: true, cooling: true };
        let r = Reading::new(187.0, 205.0, state);
        assert_eq!(decode(&r.raw).unwrap(), r);
    }

    #[test]
    fn a_command_packet_is_not_a_reply() {
        let b = Command::default().encode();
        assert_eq!(decode(&b), Err(DecodeError::BadHeader));
    }

    #[test]
    fn rejects_bad_checksum() {
        let mut p = Reading::new(100.0, 100.0, Command::default()).raw;
        p[off::CHECKSUM] ^= 0xFF;
        assert!(matches!(decode(&p), Err(DecodeError::BadChecksum { .. })));
    }

    #[test]
    fn rejects_wrong_length() {
        assert_eq!(decode(&[0xA5, 0x96]), Err(DecodeError::BadLength(2)));
    }

    #[test]
    fn framer_resyncs_after_garbage_and_split_reads() {
        let p = Reading::new(150.0, 160.0, Command::default()).raw;
        let mut f = Framer::default();
        f.push(&[0x00, 0xA5, 0x12, 0xFF]); // junk, including a false start byte
        f.push(&p[..10]);
        assert!(f.next_reading().is_none());
        f.push(&p[10..]);
        let r = f.next_reading().unwrap();
        assert_eq!(r.bean_temp_c, 150.0);
        assert!(f.next_reading().is_none());
    }
}
