//! The part of StreamHandler.php about the proxy: `applyProxy()`,
//! `isRawTransportName()` and `parseProxy()`.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/StreamHandler.php

use guzzle_promises::exception::Throws;
use guzzle_psr7::{Request, diagnostic_value};
use php_value::url::{Url, parse_url, rawurldecode};
use php_value::{PhpArray, PhpString, Value};
use psr_http_message::{MessageInterface as _, RequestInterface as _};

use super::context::set;
use super::request_exception;
use crate::exception::invalid_argument;
use crate::handler::proxy_env;
use crate::proxy_options;

/// The transports php2rust-http-stream has: `stream_get_transports()`.
const TRANSPORTS: [&str; 7] = [
    "tcp", "ssl", "tls", "tlsv1.0", "tlsv1.1", "tlsv1.2", "tlsv1.3",
];

/// What `parseProxy()` gives: the proxy for the context, and the value of
/// `Proxy-Authorization`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedProxy {
    /// `'proxy'`.
    pub proxy: PhpString,
    /// `'auth'`.
    pub auth: Option<PhpString>,
}

/// `applyProxy($request, $context, $value)`: the proxy of the option or of
/// the environment, if any.
///
/// # Errors
///
/// The `InvalidArgumentException` for a proxy the wrapper cannot use and a
/// `Proxy-Authorization` header, and the `RequestException` for a TLS
/// transport this build lacks.
#[doc(hidden)]
pub fn apply_proxy(request: &Request, context: &mut PhpArray, value: &Value) -> Throws<()> {
    let selection = proxy_env::resolve_proxy_selection(&*request.get_uri(), value)?;
    let Some(proxy) = selection.get_proxy() else {
        return Ok(());
    };

    // The whole authority is checked first, so a malformed proxy fails the
    // same way on every handler; then only schemes the wrapper can carry
    // HTTP over are let through.
    let scheme = proxy_options::proxy_scheme(proxy.as_bytes())?;
    let scheme = scheme.as_bytes();
    if scheme == b"https" {
        let message = "HTTPS proxies are not supported by the stream handler.";
        return Err(invalid_argument(message, 0, None));
    }
    if [b"socks4".as_slice(), b"socks4a", b"socks5", b"socks5h"].contains(&scheme) {
        let message = "SOCKS proxies are not supported by the stream handler.";
        return Err(invalid_argument(message, 0, None));
    }
    let escaped = || diagnostic_value::escape(scheme);
    if scheme != b"http" && !is_raw_transport_name(scheme) {
        let message = format!(
            "The \"{}\" proxy scheme is not supported by the stream handler.",
            escaped()
        );
        return Err(invalid_argument(message, 0, None));
    }
    // A TLS transport may be missing from a build: a RequestException.
    if scheme != b"http"
        && !TRANSPORTS
            .iter()
            .any(|transport| transport.as_bytes() == scheme)
    {
        let message = format!(
            "The \"{}\" proxy transport is not available in this PHP build.",
            escaped()
        );
        return Err(request_exception(message, request));
    }

    let parsed = parse_proxy(proxy.as_bytes(), scheme);

    // PHP has one header block for the proxy and the origin, so a
    // Proxy-Authorization header cannot be sent to the proxy alone.
    if request.has_header(b"Proxy-Authorization") {
        let message = "Proxy-Authorization request headers are not supported through the stream \
                       handler; configure credentials in the proxy URI or use a cURL handler.";
        return Err(invalid_argument(message, 0, None));
    }

    set(context, "http", "proxy", Value::String(parsed.proxy));
    if let Some(auth) = parsed.auth {
        // PHP only takes this line out of a tunneled request when it is first.
        let header = match context.get(&"http".into()) {
            Some(Value::Array(http)) => match http.get(&"header".into()) {
                Some(Value::String(header)) => header.as_bytes().to_vec(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        let header = [
            b"Proxy-Authorization: ".as_slice(),
            auth.as_bytes(),
            b"\r\n",
            &header,
        ]
        .concat();
        set(
            context,
            "http",
            "header",
            Value::String(PhpString::from(header)),
        );
    }
    Ok(())
}

/// `isRawTransportName($scheme)`: `tcp`, `ssl`, `tls` or `tlsv1.*`, built
/// or not.
fn is_raw_transport_name(scheme: &[u8]) -> bool {
    if [b"tcp".as_slice(), b"ssl", b"tls"].contains(&scheme) {
        return true;
    }
    // /^tlsv\d+(?:\.\d+)?$/D
    let Some(version) = scheme.strip_prefix(b"tlsv") else {
        return false;
    };
    let mut parts = version.splitn(2, |&byte| byte == b'.');
    let is_digits = |part: &[u8]| !part.is_empty() && part.iter().all(u8::is_ascii_digit);
    parts.next().is_some_and(is_digits) && parts.next().is_none_or(is_digits)
}

/// `parseProxy($url, $scheme)`: an http proxy as the `tcp://` URL the
/// wrapper takes, with port 1080 as libcurl's default, and its credentials
/// as Basic authorization.
#[doc(hidden)]
pub fn parse_proxy(url: &[u8], scheme: &[u8]) -> ParsedProxy {
    let unchanged = || ParsedProxy {
        proxy: PhpString::from(url),
        auth: None,
    };
    if scheme != b"http" {
        return unchanged();
    }
    let full = if url.windows(3).any(|window| window == b"://") {
        url.to_vec()
    } else {
        [b"http://".as_slice(), url].concat()
    };
    let Some(Url {
        host: Some(host),
        port,
        user,
        pass,
        ..
    }) = parse_url(&full)
    else {
        return unchanged();
    };
    let port = port.unwrap_or(1080);
    // Each part is decoded on its own, as libcurl does.
    let user = rawurldecode(user.as_deref().unwrap_or_default());
    let pass = rawurldecode(pass.as_deref().unwrap_or_default());
    let auth = (!user.is_empty() || !pass.is_empty()).then(|| {
        let credentials = [user.as_slice(), b":", &pass].concat();
        let encoded = php_value::base64::encode(&credentials);
        PhpString::from([b"Basic ".as_slice(), encoded.as_bytes()].concat())
    });
    ParsedProxy {
        proxy: PhpString::from(
            [
                b"tcp://".as_slice(),
                &host,
                b":",
                port.to_string().as_bytes(),
            ]
            .concat(),
        ),
        auth,
    }
}
