//! Port of Handler/TlsVersion.php: the `crypto_method` options.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/TlsVersion.php

use std::sync::atomic::{AtomicU8, Ordering};

use guzzle_promises::exception::Throws;
use php2rs_compatibility_tools::value::Value;

use crate::exception::invalid_argument;

/// `STREAM_CRYPTO_METHOD_TLSv1_0_CLIENT`.
pub const STREAM_CRYPTO_METHOD_TLSV1_0_CLIENT: i64 = 9;
/// `STREAM_CRYPTO_METHOD_TLSv1_1_CLIENT`.
pub const STREAM_CRYPTO_METHOD_TLSV1_1_CLIENT: i64 = 17;
/// `STREAM_CRYPTO_METHOD_TLSv1_2_CLIENT`.
pub const STREAM_CRYPTO_METHOD_TLSV1_2_CLIENT: i64 = 33;
/// `STREAM_CRYPTO_METHOD_TLSv1_3_CLIENT`.
pub const STREAM_CRYPTO_METHOD_TLSV1_3_CLIENT: i64 = 65;

/// `STREAM_CRYPTO_PROTO_TLSv1_0`.
pub const STREAM_CRYPTO_PROTO_TLSV1_0: i64 = 8;
/// `STREAM_CRYPTO_PROTO_TLSv1_1`.
pub const STREAM_CRYPTO_PROTO_TLSV1_1: i64 = 16;
/// `STREAM_CRYPTO_PROTO_TLSv1_2`.
pub const STREAM_CRYPTO_PROTO_TLSV1_2: i64 = 32;
/// `STREAM_CRYPTO_PROTO_TLSv1_3`.
pub const STREAM_CRYPTO_PROTO_TLSV1_3: i64 = 64;

/// `self::$streamSupportsTls13`: 0 for `null`, 1 for `false`, 2 for `true`.
static STREAM_SUPPORTS_TLS13: AtomicU8 = AtomicU8::new(0);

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

/// `TlsVersion::streamSupportsTls13()`. php2rust-http-stream always has a
/// `tlsv1.3` transport that can make a client.
pub fn stream_supports_tls13() -> bool {
    match STREAM_SUPPORTS_TLS13.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => {
            STREAM_SUPPORTS_TLS13.store(2, Ordering::Relaxed);
            true
        }
    }
}

/// Sets `self::$streamSupportsTls13`, which the tests change by reflection;
/// `None` is `null`. Gives the earlier value.
#[doc(hidden)]
pub fn set_stream_supports_tls13(supported: Option<bool>) -> Option<bool> {
    let value = match supported {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    };
    match STREAM_SUPPORTS_TLS13.swap(value, Ordering::Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// `TlsVersion::streamProtocolVersion($option, $value)`.
pub fn stream_protocol_version(option: &str, value: &Value) -> Throws<i64> {
    match value {
        Value::Int(STREAM_CRYPTO_METHOD_TLSV1_0_CLIENT) => Ok(STREAM_CRYPTO_PROTO_TLSV1_0),
        Value::Int(STREAM_CRYPTO_METHOD_TLSV1_1_CLIENT) => Ok(STREAM_CRYPTO_PROTO_TLSV1_1),
        Value::Int(STREAM_CRYPTO_METHOD_TLSV1_2_CLIENT) => Ok(STREAM_CRYPTO_PROTO_TLSV1_2),
        Value::Int(STREAM_CRYPTO_METHOD_TLSV1_3_CLIENT) => Ok(STREAM_CRYPTO_PROTO_TLSV1_3),
        _ => {
            let message = format!("Invalid {option} request option: unknown version provided");
            Err(invalid_argument(message, 0, None))
        }
    }
}
