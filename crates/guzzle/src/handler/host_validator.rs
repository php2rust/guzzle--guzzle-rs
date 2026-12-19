//! Port of Handler/HostValidator.php: refuses request hosts that a handler
//! could read as another host than the one the request names.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/HostValidator.php

use std::fmt::Write as _;

use guzzle_promises::exception::Throws;
use guzzle_psr7::utils::caseless_equals;
use guzzle_psr7::{Request, rfc3986, uri};
use psr_http_message::{MessageInterface as _, RequestInterface as _, Uri as PsrUri};

use crate::exception::{TransferClass, TransferException};

/// `HostValidator::assertRequestHost($request)`.
///
/// The URI host has to be printable ASCII without percent escapes, a valid
/// RFC 3986 host and no numeric address with dots after it. The string form
/// of a URI that is no `GuzzleHttp\Psr7\Uri` has to be free of control
/// characters and to name the scheme, host and port of its components.
/// Every `Host` header has to be printable ASCII.
pub fn assert_request_host(request: &Request) -> Throws<()> {
    let uri = request.get_uri();
    let host = uri.get_host();
    check_uri_host(host.as_bytes())
        .and_then(|()| check_uri_string(&uri, host.as_bytes()))
        .and_then(|()| {
            request
                .get_header(b"Host")
                .iter()
                .try_for_each(|value| check_host_header(value.as_bytes()))
        })
        .map_err(|message| {
            TransferException::new(TransferClass::Request, message, request.clone(), 0, None)
                .into_value()
        })
}

/// `assertUriHost($host)`: the message of the exception it throws.
fn check_uri_host(host: &[u8]) -> Result<(), String> {
    if !is_printable_ascii(host) {
        return Err(format!(
            "The request URI host \"{}\" must contain only printable ASCII characters, because a handler can otherwise connect to a host that differs from the one the request names. An internationalized host name has an A-label form that this rule accepts.",
            escape(host)
        ));
    }
    if host.contains(&b'%') {
        return Err(format!(
            "The request URI host \"{}\" must not contain a percent escape, because a handler decodes it and can then connect to a host that differs from the one the request names.",
            escape(host)
        ));
    }
    if !rfc3986::is_valid_host(host) {
        return Err(format!(
            "The request URI host \"{}\" must be a valid RFC 3986 host, because a handler reparses the URI and can then connect to a host that differs from the one the request names.",
            escape(host)
        ));
    }
    // libcurl 8.21.0 drops a trailing dot of a numeric host before it
    // connects, where other readers see a name.
    let dots = host.iter().rev().take_while(|&&b| b == b'.').count();
    if dots > 0 && is_numeric_ipv4_host(&host[..host.len() - dots]) {
        return Err(format!(
            "The request URI host \"{}\" must not be written as one to four decimal, octal or hexadecimal parts followed by one or more trailing dots, because a handler can read that spelling as an IPv4 address and connect to that address while the rest of the process reads a name.",
            escape(host)
        ));
    }
    Ok(())
}

/// The check of one `Host` header.
fn check_host_header(value: &[u8]) -> Result<(), String> {
    if is_printable_ascii(value) {
        return Ok(());
    }
    Err(format!(
        "The request Host header \"{}\" must contain only printable ASCII characters, because an intermediary or an origin server can otherwise read it as an authority that differs from the one the request names. An internationalized host name has an A-label form that this rule accepts.",
        escape(value)
    ))
}

/// `assertUriString($uri)`: a handler connects to the string form. That of
/// `GuzzleHttp\Psr7\Uri` is built from the components, so only other
/// classes are checked.
fn check_uri_string(uri: &PsrUri, host: &[u8]) -> Result<(), String> {
    if host.is_empty() || uri::class_of(uri) == Some("GuzzleHttp\\Psr7\\Uri") {
        return Ok(());
    }
    let string = uri.to_php_string();
    if string.as_bytes().iter().any(u8::is_ascii_control) {
        return Err("The request URI must have a string form free of control characters, because a handler writes the string form into the request line and can otherwise send a request line that differs from the one the request names.".to_owned());
    }
    let scheme = uri.get_scheme();
    if !names_origin(string.as_bytes(), scheme.as_bytes(), host, uri.get_port()) {
        return Err("The request URI must have a string form with the scheme, host and port that its components report, because a handler connects to the string form and can otherwise connect to an origin that differs from the one the request names.".to_owned());
    }
    Ok(())
}

/// `namesOrigin($string, $scheme, $host, $port)`: the string starts with
/// this scheme, host and port, apart from the case of the host and the
/// default port.
fn names_origin(string: &[u8], scheme: &[u8], host: &[u8], port: Option<i64>) -> bool {
    let prefix: &[&[u8]] = if scheme.is_empty() {
        &[b"//"]
    } else {
        &[scheme, b"://"]
    };
    let Some(rest) = string.strip_prefix(prefix.concat().as_slice()) else {
        return false;
    };
    // PHP reads the host after the last "@", older libcurl after the first.
    let authority = rest.split(|b| b"/?#".contains(b)).next().unwrap_or(rest);
    let authority = authority
        .iter()
        .position(|&b| b == b'@')
        .map_or(authority, |at| &authority[at + 1..]);
    let Some((written_host, written_port)) = authority.split_at_checked(host.len()) else {
        return false;
    };
    let default = match scheme {
        b"http" => Some(80),
        b"https" => Some(443),
        _ => None,
    };
    caseless_equals(written_host, host)
        && match written_port {
            [] | [b':'] => port.is_none() || port == default,
            [b':', digits @ ..] => {
                digits.iter().all(u8::is_ascii_digit)
                    && Some(rfc3986::parse_digits(digits)) == port.or(default)
            }
            _ => false,
        }
}

/// `HostValidator::isNumericIpv4Host($host)`: one to four decimal, octal
/// (`0`) or hexadecimal (`0x`) parts, as `inet_aton()` reads them. Their
/// range is not checked.
pub fn is_numeric_ipv4_host(host: &[u8]) -> bool {
    let parts = || host.split(|&b| b == b'.');
    parts().count() <= 4 && parts().all(is_numeric_ipv4_part)
}

fn is_numeric_ipv4_part(part: &[u8]) -> bool {
    match part {
        [] => false,
        [b'0', b'x' | b'X', digits @ ..] => {
            !digits.is_empty() && digits.iter().all(u8::is_ascii_hexdigit)
        }
        [b'0', digits @ ..] => digits.iter().all(|b| matches!(b, b'0'..=b'7')),
        _ => part.iter().all(u8::is_ascii_digit),
    }
}

/// `/\A[\x21-\x7E]*\z/D`.
fn is_printable_ascii(value: &[u8]) -> bool {
    value.iter().all(u8::is_ascii_graphic)
}

/// `escape($value)`: bytes other than printable ASCII as `\xNN`. Unlike
/// `DiagnosticValue::escape()` this also escapes valid UTF-8, which can be
/// invisible.
fn escape(value: &[u8]) -> String {
    let mut escaped = String::with_capacity(value.len());
    for &byte in value {
        if matches!(byte, b' '..=b'~') {
            escaped.push(char::from(byte));
        } else {
            let _ = write!(escaped, "\\x{byte:02X}");
        }
    }
    escaped
}
