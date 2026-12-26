//! Port of Handler/Clock.php: a monotonic clock and sleeping.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/Clock.php

use php2rs_compatibility_tools::value::clock::hrtime;

use crate::stand_ins::usleep;

/// `Clock::now()`: monotonic seconds.
pub fn now() -> f64 {
    #[expect(clippy::cast_precision_loss, reason = "hrtime(true) / 1e9 is a float")]
    let nanoseconds = hrtime() as f64;
    nanoseconds / 1e9
}

/// `Clock::sleep($microseconds)`; nothing for zero or less.
pub fn sleep(microseconds: i64) {
    usleep(microseconds);
}
