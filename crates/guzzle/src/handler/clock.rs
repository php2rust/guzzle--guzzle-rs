//! Port of Handler/Clock.php: a monotonic clock and sleeping.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/Clock.php

use crate::stand_ins::{hrtime, usleep};

/// `Clock::now()`: monotonic seconds.
pub fn now() -> f64 {
    hrtime()
}

/// `Clock::sleep($microseconds)`; nothing for zero or less.
pub fn sleep(microseconds: i64) {
    usleep(microseconds);
}
