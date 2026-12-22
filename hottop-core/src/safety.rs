use hottop_proto::Command;

/// The last line of defence before anything reaches the hardware.
/// The UI and any auto-control may ask for anything; this decides what is allowed.
///
/// The main fan is deliberately NOT required for heating: the chamber can be
/// heated with the fan off. The over-temperature trip in the front ends is the
/// protection for that case.
pub fn enforce(mut c: Command) -> Command {
    c.heater = c.heater.min(100);
    c.fan = c.fan.min(10);
    // No heat unless the drum is turning.
    if !c.drum {
        c.heater = 0;
    }
    // Cooling and heating never together.
    if c.cooling {
        c.heater = 0;
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_heat_without_drum() {
        let c = enforce(Command { heater: 80, fan: 5, drum: false, ..Default::default() });
        assert_eq!(c.heater, 0);
    }

    #[test]
    fn heat_allowed_with_main_fan_off() {
        let c = enforce(Command { heater: 80, fan: 0, drum: true, ..Default::default() });
        assert_eq!(c.heater, 80);
    }

    #[test]
    fn no_heat_while_cooling() {
        let c = enforce(Command { heater: 80, fan: 5, drum: true, cooling: true, ..Default::default() });
        assert_eq!(c.heater, 0);
    }

    #[test]
    fn heat_allowed_when_safe() {
        let c = enforce(Command { heater: 80, fan: 5, drum: true, ..Default::default() });
        assert_eq!(c.heater, 80);
    }

    #[test]
    fn values_are_clamped() {
        let c = enforce(Command { heater: 250, fan: 99, drum: true, ..Default::default() });
        assert_eq!((c.heater, c.fan), (100, 10));
    }
}
