use hottop_proto::Command;

/// The last line of defence before anything reaches the hardware.
/// The UI and any auto-control may ask for anything; this decides what is allowed.
pub fn enforce(mut c: Command) -> Command {
    c.heater = c.heater.min(100);
    c.fan = c.fan.min(10);
    c.main_fan = c.main_fan.min(10);
    // No heat without airflow and a turning drum.
    if !c.drum || c.main_fan == 0 {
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
    fn no_heat_without_drum_or_fan() {
        let c = enforce(Command { heater: 80, main_fan: 5, drum: false, ..Default::default() });
        assert_eq!(c.heater, 0);
        let c = enforce(Command { heater: 80, main_fan: 0, drum: true, ..Default::default() });
        assert_eq!(c.heater, 0);
    }

    #[test]
    fn no_heat_while_cooling() {
        let c = enforce(Command { heater: 80, main_fan: 5, drum: true, cooling: true, ..Default::default() });
        assert_eq!(c.heater, 0);
    }

    #[test]
    fn heat_allowed_when_safe() {
        let c = enforce(Command { heater: 80, main_fan: 5, drum: true, ..Default::default() });
        assert_eq!(c.heater, 80);
    }
}
