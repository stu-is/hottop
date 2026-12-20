use crate::{Roaster, RoasterError};
use hottop_proto::{Command, Reading};

/// Crude thermal model: enough to exercise the UI, safety, and RoR code.
pub struct SimRoaster {
    bean: f32,
    env: f32,
    ambient: f32,
}

impl SimRoaster {
    pub fn new() -> Self {
        Self { bean: 22.0, env: 22.0, ambient: 22.0 }
    }
}

impl Default for SimRoaster {
    fn default() -> Self {
        Self::new()
    }
}

impl Roaster for SimRoaster {
    fn exchange(&mut self, cmd: &Command) -> Result<Reading, RoasterError> {
        let dt = 1.0_f32; // pretend one second per exchange
        let heat = cmd.heater as f32 / 100.0 * 4.0;
        let cool = if cmd.cooling { 3.0 } else { 0.0 };
        let airflow = 0.01 + cmd.main_fan as f32 * 0.004;
        self.env += (heat - cool - (self.env - self.ambient) * airflow) * dt;
        self.bean += (self.env - self.bean) * 0.05 * dt;
        Ok(Reading { bean_temp_c: self.bean.round(), env_temp_c: self.env.round(), state: *cmd, raw: cmd.encode() })
    }
}
