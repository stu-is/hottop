//! Checks the protocol layout in docs/PROTOCOL.md against packets captured
//! from a real roaster (tests/fixtures/real_packets.txt).

use hottop_proto::{decode, off, Command, PACKET_LEN};
use std::collections::HashMap;

struct Capture {
    name: String,
    state: Command,
    bt: f32,
    et: f32,
    bytes: Vec<u8>,
}

fn load() -> Vec<Capture> {
    let text = include_str!("fixtures/real_packets.txt");
    let mut out = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let parts: Vec<&str> = line.split('|').map(str::trim).collect();
        assert_eq!(parts.len(), 4, "bad fixture line: {line}");
        let s: Vec<u32> = parts[1].split_whitespace().map(|x| x.parse().unwrap()).collect();
        let t: Vec<f32> = parts[2].split_whitespace().map(|x| x.parse().unwrap()).collect();
        out.push(Capture {
            name: parts[0].to_string(),
            state: Command {
                heater: s[0] as u8,
                fan: s[1] as u8,
                drum: s[2] != 0,
                cooling: s[3] != 0,
                solenoid: s[4] != 0,
            },
            bt: t[0],
            et: t[1],
            bytes: parts[3].split_whitespace().map(|h| u8::from_str_radix(h, 16).unwrap()).collect(),
        });
    }
    out
}

#[test]
fn captures_decode_to_the_documented_state() {
    let caps = load();
    assert!(caps.len() >= 6);
    for c in &caps {
        assert_eq!(c.bytes.len(), PACKET_LEN, "{}", c.name);
        let r = decode(&c.bytes).unwrap_or_else(|e| panic!("{}: {e}", c.name));
        assert_eq!(r.state, c.state, "{}", c.name);
        assert_eq!((r.bean_temp_c, r.env_temp_c), (c.bt, c.et), "{}", c.name);
    }
}

/// Each control must live in exactly the byte the docs say: comparing every
/// capture with `all_off` must change only those bytes (plus the checksum).
#[test]
fn each_control_changes_only_its_own_byte() {
    let caps = load();
    let base = caps.iter().find(|c| c.name == "all_off").expect("all_off fixture");
    let expected: HashMap<&str, Vec<usize>> = HashMap::from([
        ("all_off", vec![]),
        ("drum_only", vec![off::DRUM]),
        ("fan_5_only", vec![off::FAN]),
        ("cooling_only", vec![off::COOLING]),
        ("solenoid_only", vec![off::SOLENOID]),
        ("heater_10_drum_fan_5", vec![off::HEATER, off::FAN, off::DRUM]),
    ]);
    for c in &caps {
        let want = expected.get(c.name.as_str()).unwrap_or_else(|| panic!("no expectation for {}", c.name));
        let changed: Vec<usize> = (0..off::CHECKSUM).filter(|&i| c.bytes[i] != base.bytes[i]).collect();
        assert_eq!(&changed, want, "{}", c.name);
    }
}
