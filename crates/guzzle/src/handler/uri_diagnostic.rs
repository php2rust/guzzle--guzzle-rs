//! Port of Handler/UriDiagnostic.php: removes the secrets of a request URI
//! from an error message of a transport.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/UriDiagnostic.php

use guzzle_psr7::{diagnostic_value, rfc3986, uri_redactor};
use psr_http_message::UriInterface;

use crate::stand_ins::{htmlspecialchars, str_replace};

/// `UriDiagnostic::redactInMessage($message, $uri)`: the message without
/// the user info, the query and the fragment of the URI.
pub fn redact_in_message(message: &[u8], uri: &dyn UriInterface) -> String {
    let string = uri.to_php_string();
    let string = string.as_bytes();

    // PHP quotes the URL masked up to its first "@", which a query can
    // hold, and HTML-escaped when html_errors is on.
    let quoted = mask(until(string, b"#"));
    let bare = mask(until(string, b"?#"));
    let message = str_replace(&quoted, &bare, message);
    let message = str_replace(
        &htmlspecialchars(&quoted),
        &htmlspecialchars(&bare),
        &message,
    );

    let mut message = uri_redactor::redact_user_info_in_string(&message, string);
    for (delimiter, component) in [(b"?", uri.get_query()), (b"#", uri.get_fragment())] {
        if !component.is_empty() {
            let search = [delimiter, component.as_bytes()].concat();
            message = str_replace(&search, b"", &message);
        }
    }
    diagnostic_value::escape(&message)
}

/// The start of a URL up to one of the delimiters.
fn until<'a>(url: &'a [u8], delimiters: &[u8]) -> &'a [u8] {
    url.split(|b| delimiters.contains(b)).next().unwrap_or(url)
}

/// `mask($url)`: the text before the first "@" as up to three dots, as PHP
/// masks it.
fn mask(url: &[u8]) -> Vec<u8> {
    let Some(start) = rfc3986::find(url, b"://").map(|at| at + 3) else {
        return url.to_vec();
    };
    let (scheme, rest) = url.split_at(start);
    rest.iter().position(|&b| b == b'@').map_or_else(
        || url.to_vec(),
        |at| [scheme, &b"..."[..at.min(3)], &rest[at..]].concat(),
    )
}
