//! Port of Handler/Timeout.php: the timeout options in milliseconds.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/Timeout.php

use guzzle_promises::exception::Throws;
use php2rs_compatibility_tools::value::Value;
use php2rs_compatibility_tools::value::numeric::int_cast;

use crate::exception::invalid_argument;
use crate::php::{is_numeric, to_float};

/// `Timeout::toMilliseconds($value, $option)`.
pub fn to_milliseconds(value: &Value, option: &str) -> Throws<i64> {
    let invalid = |message: &str| Err(invalid_argument(format!("{option} {message}"), 0, None));
    if !is_numeric(value) {
        return invalid("must be a number of seconds");
    }
    let seconds = to_float(value);
    let milliseconds = int_cast(&Value::Float(seconds * 1000.0));
    if !seconds.is_finite() || seconds < 0.0 || (seconds > 0.0 && milliseconds == 0) {
        return invalid("must be 0 or greater than or equal to 0.001 seconds");
    }
    Ok(milliseconds)
}
