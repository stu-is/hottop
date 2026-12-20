use std::collections::VecDeque;

/// Rate-of-rise in deg per minute over a sliding time window.
pub struct RorCalculator {
    window_s: f64,
    samples: VecDeque<(f64, f64)>, // (t_seconds, temp)
}

impl RorCalculator {
    pub fn new(window_s: f64) -> Self {
        Self { window_s, samples: VecDeque::new() }
    }

    pub fn push(&mut self, t_s: f64, temp: f64) -> Option<f64> {
        self.samples.push_back((t_s, temp));
        while self.samples.front().map_or(false, |&(t, _)| t_s - t > self.window_s) {
            self.samples.pop_front();
        }
        let (t0, v0) = *self.samples.front()?;
        let (t1, v1) = *self.samples.back()?;
        (t1 - t0 > 1e-6).then(|| (v1 - v0) / (t1 - t0) * 60.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steady_rise_gives_expected_ror() {
        let mut r = RorCalculator::new(30.0);
        let mut last = None;
        for i in 0..60 {
            last = r.push(i as f64, 100.0 + i as f64 * 0.2); // 0.2 C/s = 12 C/min
        }
        assert!((last.unwrap() - 12.0).abs() < 1e-6);
    }
}
