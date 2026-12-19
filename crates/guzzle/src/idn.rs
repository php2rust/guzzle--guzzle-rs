//! Port of Idn.php: the `idn_conversion` option and converting a URI's
//! internationalized host to ASCII.
//!
//! The conversion is ext-intl's `idn_to_ascii()`; the crate has a stand-in
//! for it. Its failures do not say which IDNA errors they are, so the
//! message of the exception has no `(errors: IDNA_ERROR_...)`.
//!
//! Upstream: guzzlehttp/guzzle src/Idn.php

use guzzle_promises::exception::Throws;
use guzzle_psr7::{HttpFactory, rfc3986};
use php_value::Value;
use php_value::string::truthy;
use psr_http_factory::UriFactoryInterface;
use psr_http_message::Uri as PsrUri;

use crate::exception::invalid_argument;
use crate::php::from_thrown;
pub use crate::stand_ins::{IDNA_DEFAULT, IDNA_NONTRANSITIONAL_TO_ASCII};
use crate::stand_ins::{idn_to_ascii, idna_uri_for};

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

/// `Idn::createUri(new HttpFactory(), $uri, $options)`: a URI whose raw
/// internationalized host is converted to ASCII. A host that
/// `GuzzleHttp\Psr7\Idna` refuses stays as it is.
pub fn create_uri(uri: &[u8], options: Option<i64>) -> Throws<PsrUri> {
    if let Some(options) = options
        && !has_percent_encoded_host(uri)
        && let Some(uri) = idna_uri_for(uri, options)
    {
        return Ok(uri);
    }
    HttpFactory::new().create_uri(uri).map_err(from_thrown)
}

/// `preg_match('~\A(?:[^:/?#]+:)?(?://)?(?:[^/?#]*@)?+[^/?#]*%[89A-Fa-f][0-9A-Fa-f]~', $uri)`:
/// the host has percent-encoded data that is not ASCII.
fn has_percent_encoded_host(uri: &[u8]) -> bool {
    let end = uri
        .iter()
        .position(|b| b":/?#".contains(b))
        .unwrap_or(uri.len());
    let after_scheme = match uri[end..].strip_prefix(b":") {
        Some(rest) if end > 0 => rest,
        _ => uri,
    };
    [uri, after_scheme].into_iter().any(|uri| {
        let authority = uri.strip_prefix(b"//").unwrap_or(uri);
        let authority = authority.split(|b| b"/?#".contains(b)).next();
        let host = authority.and_then(|authority| authority.rsplit(|&b| b == b'@').next());
        host.is_some_and(|host| {
            host.windows(3).any(|escape| {
                matches!(escape, [b'%', b'8' | b'9' | b'A'..=b'F' | b'a'..=b'f', low] if low.is_ascii_hexdigit())
            })
        })
    })
}

/// `Idn::convertUri($uri, $options)`: the URI with its host in ASCII.
pub fn convert_uri(uri: PsrUri, options: i64) -> Throws<PsrUri> {
    let host = uri.get_host();
    let host = host.as_bytes();
    if !truthy(host) {
        return Ok(uri);
    }
    let failed = |previous| invalid_argument("IDN conversion failed", 0, previous);
    // ICU can take quadratic time, and no valid name needs more bytes.
    let ascii = Some(host)
        .filter(|host| host.len() <= 4096)
        .and_then(|host| idn_to_ascii(host, options))
        .ok_or_else(|| failed(None))?;
    if ascii.as_bytes() == host {
        return Ok(uri);
    }
    // The conversion can map a character to a URI delimiter.
    if !rfc3986::is_valid_host(ascii.as_bytes()) {
        return Err(failed(None));
    }
    uri.with_host(ascii.as_bytes())
        .map_err(|e| failed(Some(from_thrown(e))))
}
