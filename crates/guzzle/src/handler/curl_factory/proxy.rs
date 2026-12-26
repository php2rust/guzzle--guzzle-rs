//! The part of CurlFactory.php about proxies: which ones libcurl can use,
//! which requests may share a connection to one, and the proxy's headers.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/CurlFactory.php

use guzzle_promises::exception::Throws;
use guzzle_psr7::utils::{ascii_to_lower, caseless_equals};
use guzzle_psr7::{Request, diagnostic_value};
use php2rs_compatibility_tools::curl::constants::{
    CURLHEADER_SEPARATE, CURLOPT_CONNECT_TO, CURLOPT_HEADEROPT, CURLOPT_HTTPHEADER,
    CURLOPT_HTTPPROXYTUNNEL, CURLOPT_PROXY, CURLOPT_PROXY_KEYPASSWD, CURLOPT_PROXY_SSLCERT,
    CURLOPT_PROXY_SSLCERT_BLOB, CURLOPT_PROXY_SSLKEY, CURLOPT_PROXY_SSLVERSION,
    CURLOPT_PROXY_TLSAUTH_PASSWORD, CURLOPT_PROXY_TLSAUTH_USERNAME, CURLOPT_PROXYHEADER,
    CURLOPT_PROXYPASSWORD, CURLOPT_PROXYTYPE, CURLOPT_PROXYUSERNAME, CURLOPT_PROXYUSERPWD,
    CURLOPT_SUPPRESS_CONNECT_HEADERS, CURLPROXY_SOCKS4, CURLPROXY_SOCKS4A, CURLPROXY_SOCKS5,
    CURLPROXY_SOCKS5_HOSTNAME,
};
use php2rs_compatibility_tools::hash::{Output, hash};
use php2rs_compatibility_tools::value::serialize::serialize;
use php2rs_compatibility_tools::value::string::trim;
use php2rs_compatibility_tools::value::url::{Url, parse_url};
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Value};
use psr_http_message::{MessageInterface as _, RequestInterface as _};

use super::raw_options::setopt_error;
use crate::exception::{TransferClass, TransferException, invalid_argument};
use crate::handler::curl_version;
use crate::php::from_thrown;
use crate::proxy_options;

/// The owner of the tunnels whose credentials libcurl compares itself.
const DELEGATED_PROXY_TUNNEL_OWNER: &[u8] = b"proxy-tunnel:delegated-to-libcurl";

/// The credential options whose stringable values are cast once, so that
/// the signature and libcurl see the same string.
const STRINGABLE_CREDENTIALS: [i64; 8] = [
    CURLOPT_PROXYUSERPWD,
    CURLOPT_PROXYUSERNAME,
    CURLOPT_PROXYPASSWORD,
    CURLOPT_PROXY_SSLCERT,
    CURLOPT_PROXY_SSLKEY,
    CURLOPT_PROXY_KEYPASSWD,
    CURLOPT_PROXY_TLSAUTH_USERNAME,
    CURLOPT_PROXY_TLSAUTH_PASSWORD,
];

fn invalid(message: &str) -> Value {
    invalid_argument(message, 0, None)
}

pub(super) fn request_error(message: impl Into<PhpString>, request: &Request) -> Value {
    let class = TransferClass::Request;
    TransferException::new(class, message, request.clone(), 0, None).into_value()
}

fn option(conf: &PhpArray, option: i64) -> Option<&Value> {
    conf.get(&Key::Int(option))
}

/// `normalizeStringableProxyCredentialOptions($conf)`.
pub fn cast_credentials(conf: &mut PhpArray) -> Throws<()> {
    for option in STRINGABLE_CREDENTIALS.map(Key::Int) {
        let Some(Value::Object(object)) = conf.get(&option) else {
            continue;
        };
        let string = match object.call_method("__toString", &[]) {
            Some(string) => string.map_err(|e| setopt_error(&option, from_thrown(e)))?,
            None => match object.to_php_string() {
                Some(string) => Value::String(string),
                None => continue,
            },
        };
        conf.insert(option, string);
    }
    Ok(())
}

/// `assertSelectedProxySupported($selectedProxy, $request)`.
pub fn assert_supported(proxy: Option<&PhpString>, request: &Request) -> Throws<()> {
    let Some(proxy) = proxy.filter(|proxy| !proxy.is_empty()) else {
        return Ok(());
    };
    let scheme = proxy_options::proxy_scheme(proxy.as_bytes())?;
    if !matches!(
        scheme.as_bytes(),
        b"http" | b"https" | b"socks4" | b"socks4a" | b"socks5" | b"socks5h"
    ) {
        let scheme = diagnostic_value::escape(scheme.as_bytes());
        let message =
            format!("The \"{scheme}\" proxy scheme is not supported by the cURL handler.");
        return Err(invalid(&message));
    }

    let proxy = proxy.as_bytes();
    let last_at = proxy.iter().rposition(|&b| b == b'@').unwrap_or_default();
    // libcurl 7.76.0 to 8.17.0 skips a proxy with such credentials
    let is_encoded_control =
        |w: &[u8]| w[0] == b'%' && matches!(w[1], b'0' | b'1') && w[2].is_ascii_hexdigit();
    if proxy[..last_at].windows(3).any(is_encoded_control) {
        let message = "Proxy credentials must not contain percent-encoded control characters.";
        return Err(invalid(message));
    }
    // libcurl before 7.65.0 reads the host after the first "@", and 7.47.0
    // to 7.51.0 skip a proxy with a host of "."
    let authority = after(proxy, b"://").unwrap_or(proxy);
    let host = after(authority, b"@").unwrap_or(authority);
    let is_dot = matches!(host, [b'.'] | [b'.', b':' | b'/', ..]);
    if proxy.split(|&b| b == b'@').nth(2).is_some() || is_dot {
        return Err(invalid("Invalid proxy URL."));
    }

    if scheme.as_bytes() == b"https" && !curl_version::supports_https_proxy() {
        return Err(request_error(
            "HTTPS proxies are not supported by the installed libcurl; libcurl 7.54.0 or newer \
             built with HTTPS-proxy support is required.",
            request,
        ));
    }
    Ok(())
}

/// What follows the first `separator`.
fn after<'a>(string: &'a [u8], separator: &[u8]) -> Option<&'a [u8]> {
    let mut windows = string.windows(separator.len());
    let at = windows.position(|window| window == separator)?;
    string.get(at + separator.len()..)
}

/// `getEffectiveProxy($conf)`.
pub fn effective(conf: &PhpArray) -> Option<PhpString> {
    match option(conf, CURLOPT_PROXY) {
        Some(Value::String(proxy)) if !proxy.is_empty() => Some(proxy.clone()),
        _ => None,
    }
}

/// `isOpaqueShareAnonymousProxyTunnel($request, $proxy, $conf)`, for a
/// share handle that may have connections from elsewhere: a tunnel made
/// with a literal `Proxy-Authorization` header is not told apart by
/// libcurl, so a request without credentials must not get it.
pub fn is_anonymous_tunnel(request: &Request, proxy: &PhpString, conf: &PhpArray) -> bool {
    let has_user_info =
        parse(proxy.as_bytes()).is_some_and(|url| url.user.is_some() || url.pass.is_some());
    curl_version::supports_share_connection_caches()
        && uses_tunnel(request, conf)
        && is_http_proxy(proxy.as_bytes(), conf)
        && authorization_values(conf).is_empty()
        && !has_tls_credentials(conf)
        && !has_credentials(conf)
        && !has_user_info
}

/// `parse_url()` of a proxy that may have no scheme.
fn parse(proxy: &[u8]) -> Option<Url> {
    if after(proxy, b"://").is_some() {
        parse_url(proxy)
    } else {
        parse_url(&[b"http://", proxy].concat())
    }
}

/// `requiresFreshConnectionForAuthenticatedProxy($request, $proxy,
/// $conf)`: whether libcurl could give the request another identity's
/// connection.
pub fn requires_fresh_connection(request: &Request, proxy: &PhpString, conf: &PhpArray) -> bool {
    let proxy = proxy.as_bytes();
    if is_socks_proxy(proxy, conf) {
        return !curl_version::supports_socks_proxy_credential_aware_connection_reuse();
    }
    if !uses_tunnel(request, conf) || !is_http_proxy(proxy, conf) {
        return false;
    }
    let Some(url) = parse(proxy) else {
        return false;
    };
    if !authorization_values(conf).is_empty() {
        return true;
    }
    // libcurl before 7.83.1 does not compare TLS-SRP (CVE-2022-27782)
    if !curl_version::supports_proxy_tls_credential_aware_connection_reuse()
        && has_tls_credentials(conf)
    {
        return true;
    }
    !curl_version::supports_proxy_credential_aware_connection_reuse()
        && (url.user.is_some() || url.pass.is_some() || has_credentials(conf))
}

/// `applyProxyConnectHeaderSuppression($request, $conf)`: keeps the
/// proxy's answer to CONNECT away from the header callback.
pub fn suppress_connect_headers(request: &Request, conf: &mut PhpArray) -> Throws<()> {
    let Some(proxy) = effective(conf) else {
        return Ok(());
    };
    if is_socks_proxy(proxy.as_bytes(), conf) || !uses_tunnel(request, conf) {
        return Ok(());
    }
    if !curl_version::supports_proxy_tunneling() {
        return Err(request_error(
            "Tunneling requests through an HTTP proxy is not supported by the installed \
             libcurl; libcurl 7.54.0 or newer is required.",
            request,
        ));
    }
    conf.insert(
        Key::Int(CURLOPT_SUPPRESS_CONNECT_HEADERS),
        Value::Bool(true),
    );
    Ok(())
}

/// `usesProxyTunnel($request, $conf)`: for https, with a connect-to, or
/// when asked for.
fn uses_tunnel(request: &Request, conf: &PhpArray) -> bool {
    let connects_to = || match option(conf, CURLOPT_CONNECT_TO) {
        Some(Value::Array(hosts)) => !hosts.is_empty(),
        Some(Value::String(host)) => !host.is_empty(),
        None | Some(Value::Null | Value::Bool(false)) => false,
        Some(_) => true,
    };
    match request.get_uri().get_scheme().as_bytes() {
        b"https" => true,
        b"http" if connects_to() => true,
        _ => option(conf, CURLOPT_HTTPPROXYTUNNEL).is_some_and(Value::is_truthy),
    }
}

/// `isHttpProxyForConnectionReuse($proxy, $conf)`.
fn is_http_proxy(proxy: &[u8], conf: &PhpArray) -> bool {
    if after(proxy, b"://").is_none() {
        return !is_socks_type(conf);
    }
    let scheme = parse_url(proxy).and_then(|url| url.scheme);
    scheme.is_some_and(|scheme| {
        [b"http".as_slice(), b"https"].contains(&ascii_to_lower(&scheme).as_slice())
    })
}

/// `isSocksProxy($proxy, $conf)`. libcurl keeps a SOCKS type behind an
/// http scheme; any other scheme replaces it.
fn is_socks_proxy(proxy: &[u8], conf: &PhpArray) -> bool {
    let Some(authority) = after(proxy, b"://") else {
        return is_socks_type(conf);
    };
    let scheme = &proxy[..proxy.len() - authority.len() - 3];
    match ascii_to_lower(scheme).as_slice() {
        b"socks" | b"socks4" | b"socks4a" | b"socks5" | b"socks5h" => true,
        b"http" => is_socks_type(conf),
        _ => false,
    }
}

/// `isSocksProxyType($conf[CURLOPT_PROXYTYPE] ?? null)`.
fn is_socks_type(conf: &PhpArray) -> bool {
    matches!(
        option(conf, CURLOPT_PROXYTYPE),
        Some(Value::Int(
            CURLPROXY_SOCKS4 | CURLPROXY_SOCKS5 | CURLPROXY_SOCKS4A | CURLPROXY_SOCKS5_HOSTNAME
        ))
    )
}

fn has_any(conf: &PhpArray, options: &[i64]) -> bool {
    options.iter().any(|&id| option(conf, id).is_some())
}

/// `hasCurlProxyCredentials($conf)`.
fn has_credentials(conf: &PhpArray) -> bool {
    let options = [
        CURLOPT_PROXYUSERPWD,
        CURLOPT_PROXYUSERNAME,
        CURLOPT_PROXYPASSWORD,
    ];
    has_any(conf, &options)
}

/// `hasCurlProxyTlsCredentials($conf)`.
fn has_tls_credentials(conf: &PhpArray) -> bool {
    let options = [
        CURLOPT_PROXY_SSLCERT,
        CURLOPT_PROXY_SSLCERT_BLOB,
        CURLOPT_PROXY_TLSAUTH_USERNAME,
        CURLOPT_PROXY_TLSAUTH_PASSWORD,
    ];
    has_any(conf, &options)
}

/// `managedProxyAuthorizationHeaderLines($request)`: the request's own
/// `Proxy-Authorization` fields, which only a proxy may see.
pub fn managed_authorization(request: &Request) -> Vec<Value> {
    let line = |value: PhpString| {
        if value.is_empty() {
            // curl's way to leave out a field it would add
            Value::from("Proxy-Authorization;")
        } else {
            let line = [b"Proxy-Authorization: ", value.as_bytes()].concat();
            Value::String(PhpString::from(line))
        }
    };
    let values = request.get_header(b"Proxy-Authorization");
    values.into_iter().map(line).collect()
}

/// `applyProxyAuthorizationHeaderHandling($request, $conf,
/// $managedHeaders)`: sends them in libcurl's list of proxy headers.
pub fn apply_headers(request: &Request, conf: &mut PhpArray, managed: Vec<Value>) -> Throws<()> {
    let separate = |conf: &mut PhpArray| {
        conf.insert(Key::Int(CURLOPT_HEADEROPT), Value::Int(CURLHEADER_SEPARATE));
    };
    if !managed.is_empty() || option(conf, CURLOPT_PROXYHEADER).is_some() {
        if !curl_version::supports_proxy_header_separation() {
            return Err(request_error(
                "Proxy headers require libcurl 7.37.0 or newer built with proxy header \
                 separation support.",
                request,
            ));
        }
        if !managed.is_empty() {
            append_headers(conf, managed)?;
        }
        separate(conf);
    }
    let is_tunnel = effective(conf)
        .is_some_and(|proxy| is_http_proxy(proxy.as_bytes(), conf) && uses_tunnel(request, conf));
    if is_tunnel && curl_version::supports_proxy_header_separation() {
        separate(conf);
    }
    Ok(())
}

/// `appendCurlProxyHeaders($conf, $headers)`.
fn append_headers(conf: &mut PhpArray, managed: Vec<Value>) -> Throws<()> {
    let key = Key::Int(CURLOPT_PROXYHEADER);
    let headers = match conf.get(&key) {
        None => PhpArray::list(managed),
        // array_merge(): string keys stay, integer keys are counted again
        Some(Value::Array(headers)) => {
            let mut merged = PhpArray::new();
            for (name, header) in headers {
                if matches!(name, Key::Str(_)) {
                    merged.insert(name.clone(), header.clone());
                } else {
                    let _ = merged.push(header.clone());
                }
            }
            for header in managed {
                let _ = merged.push(header);
            }
            merged
        }
        Some(_) => {
            return Err(invalid(
                "CURLOPT_PROXYHEADER must be an array when a Proxy-Authorization request \
                 header is routed to the proxy header channel.",
            ));
        }
    };
    conf.insert(key, Value::Array(headers));
    Ok(())
}

/// `normalizeCurlHeaderOptions($conf)`: the header lines as strings
/// without line breaks.
pub fn normalize_header_lines(conf: &mut PhpArray) -> Throws<()> {
    for (id, name) in [
        (CURLOPT_HTTPHEADER, "CURLOPT_HTTPHEADER"),
        (CURLOPT_PROXYHEADER, "CURLOPT_PROXYHEADER"),
    ] {
        let Some(Value::Array(lines)) = option(conf, id) else {
            continue;
        };
        let mut normalized = PhpArray::new();
        for (key, line) in lines {
            let line = match line {
                Value::String(line) => Some(line.clone()),
                Value::Object(object) => object.to_php_string(),
                _ => None,
            };
            let Some(line) = line else {
                let message = format!("{name} entries must be strings or stringable objects.");
                return Err(invalid(&message));
            };
            if line.as_bytes().iter().any(|b| matches!(b, b'\r' | b'\n')) {
                let message =
                    format!("{name} entries must not contain a carriage return or line feed.");
                return Err(invalid(&message));
            }
            normalized.insert(key.clone(), Value::String(line));
        }
        conf.insert(Key::Int(id), Value::Array(normalized));
    }
    Ok(())
}

/// `curlProxyAuthorizationHeaderValues($conf)`.
fn authorization_values(conf: &PhpArray) -> Vec<&[u8]> {
    let Some(Value::Array(headers)) = option(conf, CURLOPT_PROXYHEADER) else {
        return Vec::new();
    };
    headers.values().filter_map(authorization_value).collect()
}

fn authorization_value(header: &Value) -> Option<&[u8]> {
    let Value::String(header) = header else {
        return None;
    };
    let header = header.as_bytes();
    let colon = header.iter().position(|&b| b == b':')?;
    let value = trim(&header[colon + 1..]);
    let is_authorization = caseless_equals(trim(&header[..colon]), b"Proxy-Authorization");
    (is_authorization && !value.is_empty()).then_some(value)
}

/// `proxyTunnelSignature($request, $conf)`: tells apart the proxy
/// identities whose connections libcurl might mix up; `None` when there is
/// nothing to tell apart.
pub fn tunnel_signature(request: &Request, conf: &PhpArray) -> Throws<Option<PhpString>> {
    let Some(proxy) = effective(conf) else {
        return Ok(None);
    };
    let state = |options: &[(&str, i64)]| {
        let state = options.iter().map(|&(name, id)| {
            let value = option(conf, id).cloned().unwrap_or_default();
            (name, value)
        });
        Value::Array(state.collect())
    };
    let sign = |parts: Vec<Value>| {
        let parts = serialize(&Value::Array(PhpArray::list(parts)));
        hash(b"sha256", parts.as_bytes(), Output::Hex).map_err(from_thrown)
    };
    let mut credentials = vec![
        ("CURLOPT_PROXYUSERPWD", CURLOPT_PROXYUSERPWD),
        ("CURLOPT_PROXYUSERNAME", CURLOPT_PROXYUSERNAME),
        ("CURLOPT_PROXYPASSWORD", CURLOPT_PROXYPASSWORD),
        ("CURLOPT_PROXYTYPE", CURLOPT_PROXYTYPE),
    ];

    if is_socks_proxy(proxy.as_bytes(), conf) {
        if curl_version::supports_socks_proxy_credential_aware_connection_reuse() {
            return Ok(None);
        }
        let parts = vec![
            Value::from("socks"),
            Value::String(proxy),
            state(&credentials),
        ];
        return sign(parts).map(Some);
    }
    if !uses_tunnel(request, conf) || !is_http_proxy(proxy.as_bytes(), conf) {
        return Ok(None);
    }

    let authorization = authorization_values(conf);
    if authorization.is_empty() && curl_version::supports_proxy_credential_aware_connection_reuse()
    {
        return Ok(Some(PhpString::from(DELEGATED_PROXY_TUNNEL_OWNER)));
    }
    // Too much in the signature only costs a new connection
    credentials.extend([
        ("CURLOPT_PROXY_SSLCERT", CURLOPT_PROXY_SSLCERT),
        ("CURLOPT_PROXY_SSLCERT_BLOB", CURLOPT_PROXY_SSLCERT_BLOB),
        ("CURLOPT_PROXY_SSLKEY", CURLOPT_PROXY_SSLKEY),
        ("CURLOPT_PROXY_KEYPASSWD", CURLOPT_PROXY_KEYPASSWD),
        (
            "CURLOPT_PROXY_TLSAUTH_USERNAME",
            CURLOPT_PROXY_TLSAUTH_USERNAME,
        ),
        (
            "CURLOPT_PROXY_TLSAUTH_PASSWORD",
            CURLOPT_PROXY_TLSAUTH_PASSWORD,
        ),
        ("CURLOPT_PROXY_SSLVERSION", CURLOPT_PROXY_SSLVERSION),
    ]);
    let authorization = authorization
        .into_iter()
        .map(|value| Value::String(PhpString::from(value)));
    let authorization = Value::Array(PhpArray::list(authorization));
    let parts = vec![Value::String(proxy), state(&credentials), authorization];
    sign(parts).map(Some)
}
