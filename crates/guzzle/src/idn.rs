//! Port of Idn.php: the `idn_conversion` option and converting a URI's
//! internationalized host to ASCII.
//!
//! Upstream converts with ext-intl's `idn_to_ascii()`. php-value has no
//! intl yet and the oracle PHP (`php:8.4.27-cli-bookworm`) has no ext-intl,
//! so this port behaves as upstream does without it: converting a URI
//! with a host throws the `\Error` upstream throws.
//!
//! Upstream: guzzlehttp/guzzle src/Idn.php

use guzzle_promises::exception::Throws;
use php_value::Value;
use psr_http_message::Uri as PsrUri;

use crate::exception::invalid_argument;
use crate::php::error;

/// `IDNA_DEFAULT`.
pub const IDNA_DEFAULT: i64 = 0;

/// `Idn::normalizeConversionOption($value)`: the IDNA options, `None`
/// for no conversion.
pub fn normalize_conversion_option(value: &Value) -> Throws<Option<i64>> {
    match value {
        Value::Null | Value::Bool(false) => Ok(None),
        Value::Bool(true) => Ok(Some(IDNA_DEFAULT)),
        Value::Int(i) => Ok(Some(*i)),
        _ => Err(invalid_argument(
            "idn_conversion must be true, false, null, or an integer IDNA_* bitmask",
            0,
            None,
        )),
    }
}

/// `Idn::convertUri($uri, $options)`.
pub fn convert_uri(uri: PsrUri, _options: i64) -> Throws<PsrUri> {
    if uri.get_host().as_bytes().is_empty() {
        return Ok(uri);
    }
    Err(error(
        "Error",
        "ext-idn or symfony/polyfill-intl-idn not loaded or too old",
    ))
}
