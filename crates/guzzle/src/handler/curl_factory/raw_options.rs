//! The part of CurlFactory.php about the `curl` request option: which
//! cURL options it may have.
//!
//! The constants PHP 8.4 does not define are left out, as upstream skips
//! them: `CURLOPT_SEEKFUNCTION` and `CURLOPT_INFILESIZE_LARGE`.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/CurlFactory.php

use guzzle_promises::exception::Throws;
use guzzle_psr7::{Request, diagnostic_value};
use php2rs_compatibility_tools::curl::constants::{
    CURLOPT_ADDRESS_SCOPE, CURLOPT_CAINFO, CURLOPT_CAPATH, CURLOPT_CERTINFO, CURLOPT_CONNECT_TO,
    CURLOPT_CONNECTTIMEOUT, CURLOPT_CONNECTTIMEOUT_MS, CURLOPT_COOKIE, CURLOPT_COOKIEFILE,
    CURLOPT_COOKIEJAR, CURLOPT_COOKIELIST, CURLOPT_COOKIESESSION, CURLOPT_CUSTOMREQUEST,
    CURLOPT_DNS_CACHE_TIMEOUT, CURLOPT_DNS_INTERFACE, CURLOPT_DNS_LOCAL_IP4, CURLOPT_DNS_LOCAL_IP6,
    CURLOPT_DNS_SERVERS, CURLOPT_DNS_SHUFFLE_ADDRESSES, CURLOPT_ENCODING, CURLOPT_FILE,
    CURLOPT_FOLLOWLOCATION, CURLOPT_FORBID_REUSE, CURLOPT_FRESH_CONNECT,
    CURLOPT_HAPPY_EYEBALLS_TIMEOUT_MS, CURLOPT_HEADERFUNCTION, CURLOPT_HTTP_VERSION,
    CURLOPT_HTTPAUTH, CURLOPT_HTTPGET, CURLOPT_HTTPHEADER, CURLOPT_HTTPPROXYTUNNEL, CURLOPT_INFILE,
    CURLOPT_INFILESIZE, CURLOPT_INTERFACE, CURLOPT_IPRESOLVE, CURLOPT_KEYPASSWD, CURLOPT_LOCALPORT,
    CURLOPT_LOCALPORTRANGE, CURLOPT_LOW_SPEED_LIMIT, CURLOPT_LOW_SPEED_TIME, CURLOPT_MAXAGE_CONN,
    CURLOPT_MAXCONNECTS, CURLOPT_MAXLIFETIME_CONN, CURLOPT_MAXREDIRS, CURLOPT_NOBODY,
    CURLOPT_NOPROGRESS, CURLOPT_NOPROXY, CURLOPT_NOSIGNAL, CURLOPT_PATH_AS_IS, CURLOPT_PIPEWAIT,
    CURLOPT_PORT, CURLOPT_POST, CURLOPT_POSTFIELDS, CURLOPT_POSTREDIR, CURLOPT_PREREQFUNCTION,
    CURLOPT_PROGRESSFUNCTION, CURLOPT_PROTOCOLS, CURLOPT_PROTOCOLS_STR, CURLOPT_PROXY,
    CURLOPT_PROXY_CAINFO, CURLOPT_PROXY_CAPATH, CURLOPT_PROXY_SSL_VERIFYHOST,
    CURLOPT_PROXY_SSL_VERIFYPEER, CURLOPT_PROXYHEADER, CURLOPT_PROXYTYPE, CURLOPT_PROXYUSERPWD,
    CURLOPT_PUT, CURLOPT_READDATA, CURLOPT_READFUNCTION, CURLOPT_REDIR_PROTOCOLS,
    CURLOPT_REDIR_PROTOCOLS_STR, CURLOPT_REFERER, CURLOPT_RESOLVE, CURLOPT_SHARE,
    CURLOPT_SSL_CIPHER_LIST, CURLOPT_SSL_EC_CURVES, CURLOPT_SSL_OPTIONS, CURLOPT_SSL_VERIFYHOST,
    CURLOPT_SSL_VERIFYPEER, CURLOPT_SSLCERT, CURLOPT_SSLCERTPASSWD, CURLOPT_SSLCERTTYPE,
    CURLOPT_SSLKEY, CURLOPT_SSLKEYPASSWD, CURLOPT_SSLKEYTYPE, CURLOPT_SSLVERSION, CURLOPT_STDERR,
    CURLOPT_TCP_FASTOPEN, CURLOPT_TCP_KEEPALIVE, CURLOPT_TCP_KEEPCNT, CURLOPT_TCP_KEEPIDLE,
    CURLOPT_TCP_KEEPINTVL, CURLOPT_TCP_NODELAY, CURLOPT_TIMEOUT, CURLOPT_TIMEOUT_MS,
    CURLOPT_TLS13_CIPHERS, CURLOPT_UNIX_SOCKET_PATH, CURLOPT_UPLOAD, CURLOPT_URL,
    CURLOPT_USERAGENT, CURLOPT_USERPWD, CURLOPT_VERBOSE, CURLOPT_WRITEFUNCTION,
    CURLOPT_XFERINFOFUNCTION,
};
use php2rs_compatibility_tools::curl::{CurlHandle, option_name};
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Value};

use super::proxy::request_error;
use crate::exception::invalid_argument;
use crate::handler::{curl_functions, curl_version};
use crate::php::{get, is_callable, isset, to_thrown};

/// `conflictingCurlOptions()`: the options that Guzzle sets itself, and
/// what to use instead.
const CONFLICTING: &[(i64, &str)] = &[
    (
        CURLOPT_SHARE,
        "the \"transport_sharing\" client option or cURL handler option",
    ),
    (CURLOPT_URL, "the request URI"),
    (CURLOPT_PORT, "the request URI"),
    (CURLOPT_CUSTOMREQUEST, "the request method"),
    (CURLOPT_HTTPGET, "the request method"),
    (CURLOPT_POST, "the request method and body"),
    (CURLOPT_PUT, "the request method and body"),
    (CURLOPT_NOBODY, "the request method"),
    (CURLOPT_UPLOAD, "the request body"),
    (CURLOPT_POSTFIELDS, "the request body"),
    (CURLOPT_READFUNCTION, "the request body"),
    (CURLOPT_READDATA, "the request body"),
    (CURLOPT_INFILE, "the request body"),
    (CURLOPT_INFILESIZE, "the request body"),
    (CURLOPT_HTTPHEADER, "the request headers"),
    (CURLOPT_USERAGENT, "the request headers"),
    (CURLOPT_REFERER, "the request headers"),
    (CURLOPT_HEADERFUNCTION, "the \"on_headers\" request option"),
    (CURLOPT_WRITEFUNCTION, "the \"sink\" request option"),
    (CURLOPT_FILE, "the \"sink\" request option"),
    (CURLOPT_TIMEOUT, "the \"timeout\" request option"),
    (CURLOPT_TIMEOUT_MS, "the \"timeout\" request option"),
    (
        CURLOPT_CONNECTTIMEOUT,
        "the \"connect_timeout\" request option",
    ),
    (
        CURLOPT_CONNECTTIMEOUT_MS,
        "the \"connect_timeout\" request option",
    ),
    (
        CURLOPT_NOSIGNAL,
        "the \"timeout\" or \"connect_timeout\" request option",
    ),
    (CURLOPT_NOPROGRESS, "the \"progress\" request option"),
    (CURLOPT_PROGRESSFUNCTION, "the \"progress\" request option"),
    (CURLOPT_XFERINFOFUNCTION, "the \"progress\" request option"),
    (CURLOPT_VERBOSE, "the \"debug\" request option"),
    (CURLOPT_STDERR, "the \"debug\" request option"),
    (CURLOPT_PROXY, "the \"proxy\" request option"),
    (CURLOPT_NOPROXY, "the \"proxy\" request option"),
    (
        CURLOPT_PROXYTYPE,
        "the \"proxy\" request option with a scheme-prefixed URL",
    ),
    (
        CURLOPT_FOLLOWLOCATION,
        "the \"allow_redirects\" request option",
    ),
    (CURLOPT_MAXREDIRS, "the \"allow_redirects\" request option"),
    (CURLOPT_POSTREDIR, "the \"allow_redirects\" request option"),
    (
        CURLOPT_REDIR_PROTOCOLS,
        "the \"allow_redirects\" request option",
    ),
    (
        CURLOPT_REDIR_PROTOCOLS_STR,
        "the \"allow_redirects\" request option",
    ),
    (CURLOPT_PROTOCOLS, "the \"protocols\" request option"),
    (CURLOPT_PROTOCOLS_STR, "the \"protocols\" request option"),
    (CURLOPT_HTTP_VERSION, "the request protocol version"),
    (CURLOPT_PIPEWAIT, "the \"multiplex\" request option"),
    (CURLOPT_IPRESOLVE, "the \"force_ip_resolve\" request option"),
    (CURLOPT_SSL_VERIFYPEER, "the \"verify\" request option"),
    (CURLOPT_SSL_VERIFYHOST, "the \"verify\" request option"),
    (CURLOPT_CAINFO, "the \"verify\" request option"),
    (CURLOPT_CAPATH, "the \"verify\" request option"),
    (
        CURLOPT_PROXY_SSL_VERIFYPEER,
        "the \"proxy_tls\" request option",
    ),
    (
        CURLOPT_PROXY_SSL_VERIFYHOST,
        "the \"proxy_tls\" request option",
    ),
    (CURLOPT_PROXY_CAINFO, "the \"proxy_tls\" request option"),
    (CURLOPT_PROXY_CAPATH, "the \"proxy_tls\" request option"),
    (
        CURLOPT_SSLVERSION,
        "the \"crypto_method\" or \"crypto_method_max\" request option",
    ),
    (CURLOPT_SSLCERT, "the \"cert\" request option"),
    (CURLOPT_SSLCERTPASSWD, "the \"cert\" request option"),
    (CURLOPT_SSLCERTTYPE, "the \"cert_type\" request option"),
    (CURLOPT_SSLKEY, "the \"ssl_key\" request option"),
    (CURLOPT_SSLKEYPASSWD, "the \"ssl_key\" request option"),
    (CURLOPT_KEYPASSWD, "the \"ssl_key\" request option"),
    (CURLOPT_SSLKEYTYPE, "the \"ssl_key_type\" request option"),
    (
        CURLOPT_COOKIE,
        "the \"Cookie\" request header or Guzzle cookie middleware",
    ),
    (CURLOPT_COOKIEFILE, "Guzzle cookie middleware"),
    (CURLOPT_COOKIEJAR, "Guzzle cookie middleware"),
    (CURLOPT_COOKIELIST, "Guzzle cookie middleware"),
    (CURLOPT_COOKIESESSION, "Guzzle cookie middleware"),
];

/// `supportedCurlOptions()`: the options that the handlers pass on.
const SUPPORTED: &[i64] = &[
    CURLOPT_ADDRESS_SCOPE,
    CURLOPT_CERTINFO,
    CURLOPT_CONNECT_TO,
    CURLOPT_DNS_CACHE_TIMEOUT,
    CURLOPT_DNS_INTERFACE,
    CURLOPT_DNS_LOCAL_IP4,
    CURLOPT_DNS_LOCAL_IP6,
    CURLOPT_DNS_SERVERS,
    CURLOPT_DNS_SHUFFLE_ADDRESSES,
    CURLOPT_ENCODING,
    CURLOPT_FORBID_REUSE,
    CURLOPT_FRESH_CONNECT,
    CURLOPT_HAPPY_EYEBALLS_TIMEOUT_MS,
    CURLOPT_HTTPAUTH,
    CURLOPT_INTERFACE,
    CURLOPT_LOCALPORT,
    CURLOPT_LOCALPORTRANGE,
    CURLOPT_LOW_SPEED_LIMIT,
    CURLOPT_LOW_SPEED_TIME,
    CURLOPT_MAXAGE_CONN,
    CURLOPT_MAXCONNECTS,
    CURLOPT_MAXLIFETIME_CONN,
    CURLOPT_HTTPPROXYTUNNEL,
    CURLOPT_PATH_AS_IS,
    CURLOPT_PREREQFUNCTION,
    CURLOPT_PROXYHEADER,
    CURLOPT_PROXYUSERPWD,
    CURLOPT_RESOLVE,
    CURLOPT_SSL_CIPHER_LIST,
    CURLOPT_SSL_EC_CURVES,
    CURLOPT_SSL_OPTIONS,
    CURLOPT_TCP_FASTOPEN,
    CURLOPT_TCP_KEEPALIVE,
    CURLOPT_TCP_KEEPIDLE,
    CURLOPT_TCP_KEEPINTVL,
    CURLOPT_TCP_KEEPCNT,
    CURLOPT_TCP_NODELAY,
    CURLOPT_TLS13_CIPHERS,
    CURLOPT_UNIX_SOCKET_PATH,
    CURLOPT_USERPWD,
];

fn invalid(message: impl Into<PhpString>) -> Value {
    invalid_argument(message, 0, None)
}

/// `$options['curl']`, when it is an array with entries.
fn raw_options(options: &PhpArray) -> Option<&PhpArray> {
    match get(options, "curl") {
        Some(Value::Array(raw)) if !raw.is_empty() => Some(raw),
        _ => None,
    }
}

/// `formatCurlOption($option)`.
fn format_option(option: &Key) -> String {
    match option {
        Key::Int(id) => {
            option_name(*id).map_or_else(|| id.to_string(), |name| format!("{name} ({id})"))
        }
        Key::Str(_) => format!("\"{}\"", diagnostic_value::escape(&option.bytes())),
    }
}

/// `rejectConflictingCurlOptions($options)`.
pub fn reject_conflicting(options: &PhpArray) -> Throws<()> {
    for option in raw_options(options).into_iter().flat_map(PhpArray::keys) {
        let Key::Int(id) = option else { continue };
        let Some((_, replacement)) = CONFLICTING
            .iter()
            .find(|(conflicting, _)| conflicting == id)
        else {
            continue;
        };
        return Err(invalid(format!(
            "Passing {} in the \"curl\" request option is not supported because it conflicts with \
             Guzzle-managed request handling. Use {replacement} instead.",
            format_option(option)
        )));
    }
    Ok(())
}

/// `rejectUnsupportedCurlOptions($options)`.
pub fn reject_unsupported(options: &PhpArray) -> Throws<()> {
    for option in raw_options(options).into_iter().flat_map(PhpArray::keys) {
        let Key::Int(id) = option else { continue };
        if SUPPORTED.contains(id) || CONFLICTING.iter().any(|(conflicting, _)| conflicting == id) {
            continue;
        }
        return Err(invalid(format!(
            "Passing {} in the \"curl\" request option is not supported because it is outside the \
             built-in cURL handlers' allow-list.",
            format_option(option)
        )));
    }
    Ok(())
}

/// `assertPathAsIsSupported($request, $options)` and
/// `assertSslOptionsSupported($request, $options)`: libcurl must handle the
/// option in every case, before the body is read.
pub fn check_versions(options: &PhpArray, request: &Request) -> Throws<()> {
    let has = |option| raw_options(options).is_some_and(|raw| raw.contains_key(&Key::Int(option)));
    if has(CURLOPT_PATH_AS_IS) && !curl_version::supports_path_as_is_replay() {
        return Err(request_error(
            "The CURLOPT_PATH_AS_IS cURL option requires libcurl 7.84.0 or newer.",
            request,
        ));
    }
    // Rejected rather than isolated on a fresh connection: below 7.83.1
    // libcurl's TLS session cache ignores SSL options as well.
    if has(CURLOPT_SSL_OPTIONS) && !curl_version::supports_ssl_options_reuse_matching() {
        return Err(request_error(
            "The CURLOPT_SSL_OPTIONS cURL option requires libcurl 7.83.1 or newer.",
            request,
        ));
    }
    Ok(())
}

/// `rejectUnsupportedRequestOptions($options)`,
/// `assertOnStatsCallable($options)` and
/// `assertOnTrailersCallable($options)`.
pub fn check_request_options(options: &PhpArray) -> Throws<()> {
    if get(options, "stream_context").is_some() {
        return Err(invalid(
            "Passing the \"stream_context\" request option to a cURL handler is not supported because \
             cURL handlers ignore PHP stream context options.",
        ));
    }
    for option in ["on_stats", "on_trailers"] {
        if isset(options, option) && !get(options, option).is_some_and(is_callable) {
            return Err(invalid(format!("{option} must be callable")));
        }
    }
    Ok(())
}

/// `rejectRequestLevelShareConflict($options)`, for a factory with a share
/// handle.
pub fn reject_share(options: &PhpArray) -> Throws<()> {
    if raw_options(options).is_some_and(|raw| raw.contains_key(&Key::Int(CURLOPT_SHARE))) {
        return Err(invalid(
            "The request-level CURLOPT_SHARE cURL option cannot be combined with configured \
             transport sharing.",
        ));
    }
    Ok(())
}

/// `rejectPersistentRequireConnectionReuseConflicts($options)`, for a
/// factory that requires persistent sharing.
pub fn reject_disabled_reuse(options: &PhpArray) -> Throws<()> {
    for (id, name) in [
        (CURLOPT_FRESH_CONNECT, "CURLOPT_FRESH_CONNECT"),
        (CURLOPT_FORBID_REUSE, "CURLOPT_FORBID_REUSE"),
    ] {
        let value = raw_options(options).and_then(|raw| raw.get(&Key::Int(id)));
        if value.is_some_and(Value::is_truthy) {
            return Err(invalid(format!(
                "The {name} cURL option cannot be used when persistent cURL sharing is required \
                 because it disables connection reuse."
            )));
        }
    }
    Ok(())
}

/// What `applyCurlOptions()` throws for an exception of `curl_setopt()`.
pub fn setopt_error(option: &Key, thrown: Value) -> Value {
    let reason = to_thrown(&thrown).message;
    let message = format!(
        "Unable to set cURL option {}: {}",
        format_option(option),
        reason.to_string_lossy()
    );
    invalid_argument(message, 0, Some(thrown))
}

/// `applyCurlOptions($handle, $conf)`.
pub fn apply(handle: &CurlHandle, conf: &PhpArray) -> Throws<()> {
    for (option, value) in conf {
        let Key::Int(id) = option else {
            return Err(invalid(format!(
                "Invalid cURL option {}.",
                format_option(option)
            )));
        };
        let set = curl_functions::curl_setopt(handle, *id, value);
        if !set.map_err(|thrown| setopt_error(option, thrown))? {
            let option = format_option(option);
            return Err(invalid(format!("Unable to set cURL option {option}.")));
        }
    }
    Ok(())
}
