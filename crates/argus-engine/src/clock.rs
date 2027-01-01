use std::fmt;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use argus_core::stop::Stop;

/// The time of a run. Tests have one of their own, so that they need not wait.
pub trait Clock: fmt::Debug {
    /// Time since some moment.
    fn now(&self) -> Duration;

    /// Seconds since 1970.
    fn date(&self) -> f64;

    /// Let some time pass, or less if the run has to stop.
    fn sleep(&self, time: Duration, stop: &Stop);
}

/// The clock of this computer.
#[derive(Debug)]
pub struct RealClock(Instant);

impl Default for RealClock {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Clock for RealClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }

    fn date(&self) -> f64 {
        let date = SystemTime::now().duration_since(UNIX_EPOCH);
        date.unwrap_or_default().as_secs_f64()
    }

    fn sleep(&self, time: Duration, stop: &Stop) {
        // Whoever waits looks at it again.
        let _ = stop.sleep(time);
    }
}
