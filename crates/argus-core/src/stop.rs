//! The wish of a person to stop a run.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Tells everything that works on a run when to stop. Copies belong together.
#[derive(Debug, Clone, Default)]
pub struct Stop(Arc<(Mutex<bool>, Condvar)>);

impl Stop {
    /// Ask the run to stop. It can't be taken back.
    pub fn stop(&self) {
        let (stopped, changed) = &*self.0;
        *stopped.lock().unwrap_or_else(PoisonError::into_inner) = true;
        changed.notify_all();
    }

    /// Whether the run has to stop.
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        *self.0.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wait for some time, or until the run has to stop. The answer is whether it has to.
    #[must_use]
    pub fn sleep(&self, time: Duration) -> bool {
        let (stopped, changed) = &*self.0;
        let began = Instant::now();
        let mut stopped = stopped.lock().unwrap_or_else(PoisonError::into_inner);
        while !*stopped {
            let Some(left) = time.checked_sub(began.elapsed()) else {
                break;
            };
            let waited = changed.wait_timeout(stopped, left);
            stopped = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
        *stopped
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::{Duration, Instant};

    use super::Stop;

    #[test]
    fn a_sleep_ends_when_somebody_stops_the_run() {
        let stop = Stop::default();
        assert!(!stop.sleep(Duration::from_millis(5)) && !stop.is_stopped());
        let other = stop.clone();
        let began = Instant::now();
        let waiting = thread::spawn(move || other.sleep(Duration::from_secs(60)));
        stop.stop();
        assert!(waiting.join().unwrap() && stop.is_stopped());
        assert!(began.elapsed() < Duration::from_secs(30));
    }
}
