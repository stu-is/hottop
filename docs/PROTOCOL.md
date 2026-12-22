# Hottop serial protocol

What we know about talking to the roaster, how we know it, and what is still
unknown. Code: `hottop-proto/src/lib.rs`. Real captures:
`hottop-proto/tests/fixtures/real_packets.txt`.

Roaster: Hottop (exact model: _fill in_). Host: Linux, USB-serial adapter
appearing as `/dev/ttyUSB*`. Verified December 2026.

Status legend: **verified** = captured from a real roaster and checked by a
test; **observed** = seen on hardware but not proven by a test;
**inferred** = reasoned from other results, not directly seen.

## Transport

| Setting | Value | Status |
|---|---|---|
| Baud | 115200 | verified (works) |
| Framing | 8 data bits, no parity, 1 stop bit | verified (works) |
| Flow control | none | verified (works) |
| Packet size | 36 bytes, both directions | verified |
| Checksum | byte 35 = sum of bytes 0..=34, mod 256 | verified (all captures) |

## Reply packet (roaster to host)

Header, bytes 0-6, is always `A5 96 A0 B0 01 01 24`.

| Byte | Meaning | Values | Status |
|---|---|---|---|
| 0-6 | header | `A5 96 A0 B0 01 01 24` | verified |
| 10 | heater | 0-100 (percent) | verified at 0 and 10 only |
| 11 | no effect found | sent as 5 and 10, alone and with cooling: nothing happened; reply stays 0 | observed |
| 12 | fan (main fan; also runs the cooling fan) | 0-10 | verified at 0 and 5 only |
| 16 | solenoid (bean drop door) | 0 / 1 | verified |
| 17 | drum motor | 0 / 1 | verified |
| 18 | cooling motor | 0 / 1 | verified |
| 19 | unknown | `01` in every capture | observed |
| 23-24 | ET, environment temperature | u16 big-endian, degrees C | verified at 21 C only |
| 25-26 | BT, bean temperature | u16 big-endian, degrees C | verified at 21 C only |
| 35 | checksum | see above | verified |
| all others | zero | | observed |

Notes:

- The reply **echoes the controls** (heater, fan, solenoid, drum, cooling) as
  the roaster currently has them, in the same offsets we use to command them.
- **There is one fan control, byte 12, and it also runs the cooling fan.**
  Hands-on probe results (December 2026): fan = 5 alone started both the main
  fan and the cooling fan; cooling alone ran only the agitator, no fans; and
  byte 11 set to 10, alone or together with cooling, did nothing audible. So
  cooling only blows air when the fan is above 0, and the CLI and UI set fan 10
  when cooling is turned on. History: byte 11 was first sent as a generic
  "fan", removed when the reply never echoed it, brought back as a suspected
  cooling fan, and removed again after this test. Not being echoed was never
  proof of no effect; this test is what settled it. Whether byte 11 does
  anything at all is still unknown, only that nothing audible happens.
- Temperatures are only verified at room temperature (0x0015 = 21 C). That
  they are whole degrees C with no scaling is **inferred** for higher values;
  confirm against a thermometer or Artisan during a real roast.

## Command packet (host to roaster)

Header sent: `A5 96 B0 A0 01 01 24` (bytes 2 and 3 are swapped compared with
the reply). Controls use the same offsets as the reply table, and the checksum
is computed the same way.

Status: **observed, not captured.** We have never sniffed our own command
bytes on the wire. What we know is behavioural: with this header and these
offsets, the drum, cooling motor, solenoid, fan and heater commands each took
effect and each produced the matching change in the reply. The command layout
mirroring the reply layout is therefore **inferred** and works in practice.
A wire capture (for example a second adapter, or watching Artisan's traffic)
would settle it.

## Behaviour that matters for software

- **The roaster seems to stream replies continuously**, faster than we poll.
  **Inferred** from this failure: when we read one chunk per command and left
  the rest buffered, replies lagged further and further behind, and a whole
  probe run showed the first state forever. The fix, which worked, is to clear
  the serial input buffer before each command and return the first complete
  packet after it (`SerialRoaster::exchange`).
- **The first reply after clearing already reflected the new command** in
  every step of the final probe run. The probe still discards two readings
  after each change to be safe.
- **A heartbeat is sent every tick** (1 s on the real roaster) by repeating the
  desired command. It works at that rate. Whether the roaster stops or falls
  back if commands stop arriving is **unknown**; do not rely on it.
- **The roaster keeps its last state when we disconnect.** After the program
  exits it is left in the safe state (heater off, cooling and drum on, fan 10)
  until powered off at its switch.
- Connecting does not start anything: the controller idles with every output
  off until the first command.

## Unknowns

1. Meaning of byte 19 (always 1) and whether bytes 20-22 and 27-34 are ever
   non-zero (for example during a roast or when a fault occurs). Whether byte
   11 has any function at all.
2. Temperature scaling and range above room temperature.
3. Heater granularity: only 0 and 10 percent tested, and heat output was not
   confirmed from temperature change during the short test.
4. Fan values other than 0 and 5.
5. What the roaster does if commands stop arriving (see above).
6. Whether the solenoid is held on or pulsed to open the drop door.
7. Whether other Hottop models or firmware use the same header and layout.

## How the layout was verified

Procedure: `hottop-cli --probe --raw /dev/ttyUSB0`. With the drum empty and the
roaster power-cycled, it runs these steps, each changing one control from an
all-off baseline: everything off, drum only, fan 5, cooling only, solenoid
only, then heater 10% with drum and fan on. For every reading it prints the
state the roaster reports, flags which bytes changed since the previous
packet, and (with `--raw`) prints the packet as hex.

Result (final run, after the stale-read fix), bytes that changed compared with
all-off, excluding the checksum:

| Step | Changed bytes |
|---|---|
| drum only | 17 |
| fan = 5 only | 12 |
| cooling only | 18 |
| solenoid only | 16 |
| heater 10% + drum + fan 5 | 10, 12, 17 |

Observed by ear in the same probe (not visible in the reply):

| Step | What ran |
|---|---|
| fan = 5 only | main fan and cooling fan |
| cooling only | agitator only, no fans |
| cooling fan only (byte 11 = 10) | nothing |
| cooling + byte 11 = 10 | agitator only |
| solenoid only | solenoid, as expected |

`tests/real_packets.rs` re-checks both the decoded state and these byte
positions against the stored captures on every `cargo test`.

## Adding a capture

1. Power-cycle the roaster, drum empty, then run the probe with `--raw`.
2. Copy a `RAW ...` line from a step you trust into
   `hottop-proto/tests/fixtures/real_packets.txt` as a new line:
   `name | heater fan drum cooling solenoid | bt et | hex`.
3. If it introduces a new combination of controls, add its expected changed
   bytes to the table in `each_control_changes_only_its_own_byte`.
4. Run `cargo test -p hottop-proto`. Add or change a row in the tables above
   in the same commit, and say whether it is verified, observed or inferred.

For a temperature check, capture with the roaster warm, note the temperature
shown on its display or a thermometer, and add a fixture with those values.

## Testing without hardware

`hottop-core`'s `SimRoaster` implements the same `Roaster` trait and returns
`Reading`s built with `Reading::new`, so its packets are valid replies and
decode like the real ones. `hottop-cli --sim` and `hottop-cli --probe --sim`
exercise everything except the serial port.

## Safety rules implemented

In `hottop-core/src/safety.rs`, applied to every command before it is sent:

- No heater unless the drum is on.
- No heater while cooling is on.
- The main fan is **not** required for heating: the chamber can be heated with
  the main fan off. (It used to be required; that was removed on request, so
  the chamber can be preheated without airflow.) The over-temperature trip in
  the CLI is the protection for that case.
- Heater clamped to 0-100, fans to 0-10.
- On repeated errors or on shutdown, the controller sends the safe state:
  heater 0, fan 10 (which also runs the cooling fan), drum on, cooling on.
