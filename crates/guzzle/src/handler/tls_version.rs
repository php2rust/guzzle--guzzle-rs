//! Port of Handler/TlsVersion.php: the `crypto_method` options.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/TlsVersion.php

use guzzle_promises::exception::Throws;
use php_value::Value;

use crate::exception::invalid_argument;

/// `STREAM_CRYPTO_METHOD_TLSv1_0_CLIENT`.
pub const STREAM_CRYPTO_METHOD_TLSV1_0_CLIENT: i64 = 9;
/// `STREAM_CRYPTO_METHOD_TLSv1_1_CLIENT`.
pub const STREAM_CRYPTO_METHOD_TLSV1_1_CLIENT: i64 = 17;
/// `STREAM_CRYPTO_METHOD_TLSv1_2_CLIENT`.
pub const STREAM_CRYPTO_METHOD_TLSV1_2_CLIENT: i64 = 33;
/// `STREAM_CRYPTO_METHOD_TLSv1_3_CLIENT`.
pub const STREAM_CRYPTO_METHOD_TLSV1_3_CLIENT: i64 = 65;

/// `TlsVersion::ordinal($option, $value)`: 10 to 13.
pub fn ordinal(option: &str, value: &Value) -> Throws<i64> {
    match value {
        Value::Int(STREAM_CRYPTO_METHOD_TLSV1_0_CLIENT) => Ok(10),
        Value::Int(STREAM_CRYPTO_METHOD_TLSV1_1_CLIENT) => Ok(11),
        Value::Int(STREAM_CRYPTO_METHOD_TLSV1_2_CLIENT) => Ok(12),
        Value::Int(STREAM_CRYPTO_METHOD_TLSV1_3_CLIENT) => Ok(13),
        _ => {
            let message = format!("Invalid {option} request option: unknown version provided");
            Err(invalid_argument(message, 0, None))
        }
    }
}

/// `TlsVersion::assertRange($min, $max)`.
pub fn assert_range(min: Option<&Value>, max: Option<&Value>) -> Throws<()> {
    let is_set = |value: &&Value| !matches!(value, Value::Null);
    let (Some(min), Some(max)) = (min.filter(is_set), max.filter(is_set)) else {
        return Ok(());
    };
    if ordinal("crypto_method_max", max)? < ordinal("crypto_method", min)? {
        return Err(invalid_argument(
            "Invalid crypto_method_max request option: maximum TLS version must be greater \
             than or equal to crypto_method",
            0,
            None,
        ));
    }
    Ok(())
}
