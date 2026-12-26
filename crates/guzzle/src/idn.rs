//! Port of Idn.php: the `idn_conversion` option and converting a URI's
//! internationalized host to ASCII.
//!
//! Upstream: guzzlehttp/guzzle src/Idn.php

use guzzle_promises::exception::Throws;
use guzzle_psr7::{idna, rfc3986};
pub use php2rs_compatibility_tools::intl::idn::{IDNA_DEFAULT, IDNA_NONTRANSITIONAL_TO_ASCII};
use php2rs_compatibility_tools::intl::idn::{
    IDNA_ERROR_BIDI, IDNA_ERROR_CONTEXTJ, IDNA_ERROR_DISALLOWED, IDNA_ERROR_DOMAIN_NAME_TOO_LONG,
    IDNA_ERROR_EMPTY_LABEL, IDNA_ERROR_HYPHEN_3_4, IDNA_ERROR_INVALID_ACE_LABEL,
    IDNA_ERROR_LABEL_HAS_DOT, IDNA_ERROR_LABEL_TOO_LONG, IDNA_ERROR_LEADING_COMBINING_MARK,
    IDNA_ERROR_LEADING_HYPHEN, IDNA_ERROR_PUNYCODE, IDNA_ERROR_TRAILING_HYPHEN,
    INTL_IDNA_VARIANT_UTS46, idn_to_ascii,
};
use php2rs_compatibility_tools::value::Value;
use php2rs_compatibility_tools::value::string::truthy;
use psr_http_message::Uri as PsrUri;

use crate::exception::invalid_argument;
use crate::factory::UriFactory;
use crate::php::from_thrown;

/// The `IDNA_ERROR_*` constants, in the order of `get_defined_constants()`.
const ERRORS: [(i64, &str); 13] = [
    (IDNA_ERROR_EMPTY_LABEL, "IDNA_ERROR_EMPTY_LABEL"),
    (IDNA_ERROR_LABEL_TOO_LONG, "IDNA_ERROR_LABEL_TOO_LONG"),
    (
        IDNA_ERROR_DOMAIN_NAME_TOO_LONG,
        "IDNA_ERROR_DOMAIN_NAME_TOO_LONG",
    ),
    (IDNA_ERROR_LEADING_HYPHEN, "IDNA_ERROR_LEADING_HYPHEN"),
    (IDNA_ERROR_TRAILING_HYPHEN, "IDNA_ERROR_TRAILING_HYPHEN"),
    (IDNA_ERROR_HYPHEN_3_4, "IDNA_ERROR_HYPHEN_3_4"),
    (
        IDNA_ERROR_LEADING_COMBINING_MARK,
        "IDNA_ERROR_LEADING_COMBINING_MARK",
    ),
    (IDNA_ERROR_DISALLOWED, "IDNA_ERROR_DISALLOWED"),
    (IDNA_ERROR_PUNYCODE, "IDNA_ERROR_PUNYCODE"),
    (IDNA_ERROR_LABEL_HAS_DOT, "IDNA_ERROR_LABEL_HAS_DOT"),
    (IDNA_ERROR_INVALID_ACE_LABEL, "IDNA_ERROR_INVALID_ACE_LABEL"),
    (IDNA_ERROR_BIDI, "IDNA_ERROR_BIDI"),
    (IDNA_ERROR_CONTEXTJ, "IDNA_ERROR_CONTEXTJ"),
];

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

/// `Idn::createUri($uriFactory, $uri, $options)`: a URI whose raw
/// internationalized host is converted to ASCII when Guzzle's factory
/// makes it. A host that `GuzzleHttp\Psr7\Idna` refuses stays as it is.
pub fn create_uri(factory: &UriFactory, uri: &[u8], options: Option<i64>) -> Throws<PsrUri> {
    if let Some(options) = options
        && factory.is_http_factory()
        && !has_percent_encoded_host(uri)
        && let Ok(uri) = idna::uri_for(uri, Some(options))
    {
        return Ok(uri);
    }
    factory.create_uri(uri)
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

const FAILED: &str = "IDN conversion failed";

/// The message of a failed conversion with the `errors` of `$idna_info`.
fn failure(errors: i64) -> String {
    let names: Vec<_> = ERRORS
        .iter()
        .filter(|(flag, _)| errors & flag != 0)
        .map(|&(_, name)| name)
        .collect();
    if names.is_empty() {
        FAILED.to_owned()
    } else {
        format!("{FAILED} (errors: {})", names.join(", "))
    }
}

/// `Idn::convertUri($uri, $options)`: the URI with its host in ASCII.
pub fn convert_uri(uri: PsrUri, options: i64) -> Throws<PsrUri> {
    let host = uri.get_host();
    let host = host.as_bytes();
    if !truthy(host) {
        return Ok(uri);
    }
    let failed = |previous| invalid_argument(FAILED, 0, previous);
    // ICU can take quadratic time, and no valid name needs more bytes.
    if host.len() > 4096 {
        return Err(failed(None));
    }
    let conversion = idn_to_ascii(host, options, INTL_IDNA_VARIANT_UTS46).map_err(from_thrown)?;
    let errors = conversion.info().map_or(0, |info| info.errors);
    let ascii = conversion
        .into_domain()
        .ok_or_else(|| invalid_argument(failure(errors), 0, None))?;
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
