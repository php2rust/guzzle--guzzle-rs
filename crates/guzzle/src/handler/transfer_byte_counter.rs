//! Port of Handler/TransferByteCounter.php: byte counts that fit a PHP
//! integer.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/TransferByteCounter.php

use guzzle_psr7::exception;
use php2rs_compatibility_tools::value::{PhpString, Thrown, Value};

const PROGRESS_OVERFLOW: &str =
    "Progress byte count exceeds the maximum integer size supported on this platform";

/// `(float) \PHP_INT_MAX`, which is 2**63.
const INT_MAX_AS_FLOAT: f64 = 9_223_372_036_854_775_808.0;

fn overflow(message: impl Into<PhpString>) -> Thrown {
    exception::new("OverflowException", message)
}

/// `TransferByteCounter::progressValueToInt($value)`.
pub fn progress_value_to_int(value: &Value) -> Result<i64, Thrown> {
    match value {
        Value::Int(value) if *value >= 0 => Ok(*value),
        #[expect(
            clippy::cast_possible_truncation,
            reason = "PHP's (int) cast of a float in range"
        )]
        Value::Float(value) if (0.0..INT_MAX_AS_FLOAT).contains(value) => Ok(*value as i64),
        Value::Int(_) | Value::Float(_) => Err(overflow(PROGRESS_OVERFLOW)),
        _ => Err(exception::new(
            "UnexpectedValueException",
            "Progress byte count must be an integer or float",
        )),
    }
}

/// `TransferByteCounter::add($current, $delta, $message)`: the sum, or an
/// `OverflowException` with the message.
pub fn add(current: i64, delta: i64, message: &str) -> Result<i64, Thrown> {
    if current < 0 || delta < 0 {
        return Err(overflow(message));
    }
    current.checked_add(delta).ok_or_else(|| overflow(message))
}

/// Adds the length of data read from a response body.
pub(super) fn add_body_length(position: i64, length: usize) -> Result<i64, Thrown> {
    add(
        position,
        i64::try_from(length).unwrap_or(i64::MAX),
        "Response body exceeds the maximum integer size supported on this platform",
    )
}
