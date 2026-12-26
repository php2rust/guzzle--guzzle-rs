//! Port of Handler/CurlVersion.php: what the installed libcurl can do.
//!
//! The constants of PHP's curl extension that upstream looks for are all
//! there (php2rust-curl has those of PHP 8.4 on libcurl 8.22), so only the
//! version and the features decide.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/CurlVersion.php

use std::cell::RefCell;

use guzzle_promises::exception::Throws;
use guzzle_psr7::Request;
use php2rs_compatibility_tools::curl as php_curl;
use php2rs_compatibility_tools::curl::constants::{
    CURL_VERSION_HTTP2, CURL_VERSION_HTTP3, CURL_VERSION_HTTPS_PROXY, CURL_VERSION_SSL,
};
use php2rs_compatibility_tools::value::version::version_compare;
use php2rs_compatibility_tools::value::{Key, Value};

use crate::exception::{NetworkClass, TransferException, invalid_argument};
use crate::php::as_int;

const MIN_VERSION: &str = "7.34.0";
const TLS_13_VERSION: &str = "7.52.0";
/// `CURLOPT_SSL_EC_CURVES`, which libcurl also compares before it reuses a
/// connection or a TLS session. Only OpenSSL 1.1.1 and newer applies it.
const TLS_GROUPS_VERSION: &str = "7.73.0";
const TLS_GROUPS_OPENSSL_VERSION: &str = "1.1.1";
/// HTTP/3 connections had a fixed list until 8.4.0, and the msh3 backend
/// ignored the option until it was removed.
const TLS_GROUPS_HTTP_3_VERSION: &str = "8.16.0";
/// `CURLOPT_PIPEWAIT` works reliably from here: 7.65.0 and 7.65.1 lost the
/// multiplexing default.
const MULTIPLEX_VERSION: &str = "7.65.2";
/// From here libcurl gives a transfer that wants HTTP/1 no HTTP/2
/// connection, except from 8.11.0 to 8.12.1.
const HTTP_VERSION_REUSE_MATCH_VERSION: &str = "7.77.0";
const HTTP_VERSION_REUSE_MATCH_REGRESSION: &str = "8.11.0";
const HTTP_VERSION_REUSE_MATCH_RESTORED: &str = "8.13.0";
/// Between these a handle that still wants to rewind an earlier request
/// body fails every transfer, also after `curl_reset()`.
const HANDLE_REUSE_AFTER_REWIND_REGRESSION: &str = "8.14.0";
const HANDLE_REUSE_AFTER_REWIND_RESTORED: &str = "8.16.0";
/// Before this a 2xx response instead of `100 Continue` ends the transfer
/// with the body unsent, and the connection is kept.
const SUCCESS_BEFORE_REQUEST_BODY_REUSE_VERSION: &str = "8.18.0";
/// Below these a transfer that requires HTTP/2 or HTTP/3 can get a
/// connection of a lower version.
const REQUIRED_HTTP2_MULTIPLEX_VERSION: &str = "8.14.0";
const REQUIRED_HTTP3_MULTIPLEX_VERSION: &str = "8.13.0";
/// HTTPS proxies came with 7.52.0, with flaws in the verification until
/// 7.54.0 (CVE-2017-2629, CVE-2017-7468).
const HTTPS_PROXY_VERSION: &str = "7.54.0";
/// `CURL_HTTP_VERSION_3ONLY`.
const HTTP_3_VERSION: &str = "7.88.0";
const PROTOCOLS_STR_VERSION: &str = "7.85.0";
const HANDLER_SHARING_VERSION: &str = "7.35.0";
const SSL_SESSION_SHARING_VERSION: &str = "8.6.0";
const CONNECTION_SHARING_VERSION: &str = "8.12.0";
/// Share handles can hold connections (`CURL_LOCK_DATA_CONNECT`).
const SHARE_CONNECTION_CACHE_VERSION: &str = "7.57.0";
/// `CurlVersion::SHARED_POOL_CONNECTION_CAP_VERSION`: the connection caps
/// of a multi handle count for connections of a share handle.
pub const SHARED_POOL_CONNECTION_CAP_VERSION: &str = "8.22.0";
/// libcurl keeps `CURLOPT_PATH_AS_IS` when it replays a request.
const PATH_AS_IS_REPLAY_VERSION: &str = "7.84.0";
/// `CURLOPT_SSL_OPTIONS` and proxy TLS-SRP are compared before a connection
/// is reused (CVE-2022-27782).
const SSL_OPTIONS_REUSE_MATCH_VERSION: &str = "7.83.1";
const PROXY_TLS_CREDENTIAL_REUSE_VERSION: &str = "7.83.1";
/// The TLS settings of an HTTPS proxy are compared for a request that is not
/// https; older libcurl compares the origin's there.
const PROXY_TLS_REUSE_MATCH_VERSION: &str = "8.5.0";
/// Proxy credentials are compared (CVE-2026-3784 and the fixes after it).
const PROXY_CREDENTIAL_REUSE_VERSION: &str = "8.20.0";
const SOCKS_PROXY_CREDENTIAL_REUSE_VERSION: &str = "7.69.0";
const PROXY_HEADER_SEPARATION_VERSION: &str = "7.37.0";
/// `CURLOPT_SUPPRESS_CONNECT_HEADERS`, without which a proxy's answer to
/// CONNECT looks like the response.
const PROXY_TUNNEL_VERSION: &str = "7.54.0";

/// What `curl_version()` says, as far as Guzzle reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionInfo {
    /// `version`.
    pub version: String,
    /// `features`.
    pub features: i64,
    /// `ssl_version`.
    pub ssl_version: String,
}

impl VersionInfo {
    fn read() -> Option<Self> {
        let info = php_curl::curl_version();
        let text = |key: &str| match info.get(&Key::from(key)) {
            Some(Value::String(text)) => Some(text.to_string_lossy().into_owned()),
            _ => None,
        };
        Some(Self {
            version: text("version")?,
            features: as_int(info.get(&Key::from("features"))?)?,
            ssl_version: text("ssl_version").unwrap_or_default(),
        })
    }

    fn is_at_least(&self, version: &str) -> bool {
        is_at_least(&self.version, version)
    }

    const fn has(&self, feature: i64) -> bool {
        self.features & feature != 0
    }
}

fn is_at_least(version: &str, minimum: &str) -> bool {
    version_compare(version.as_bytes(), minimum.as_bytes()) >= 0
}

thread_local! {
    #[expect(
        clippy::option_option,
        reason = "PHP's property: null until it is read, false without information"
    )]
    /// `CurlVersion::$versionInfo`: `None` until it is read, `Some(None)`
    /// when there is no information.
    static VERSION_INFO: RefCell<Option<Option<VersionInfo>>> = const { RefCell::new(None) };
}

/// Replaces the static property, which upstream's tests do by reflection;
/// `None` is its `null`. It counts for this thread.
#[doc(hidden)]
#[expect(
    clippy::option_option,
    reason = "PHP's property: null until it is read, false without information"
)]
pub fn set_version_info(info: Option<Option<VersionInfo>>) {
    VERSION_INFO.set(info);
}

fn version_info() -> Option<VersionInfo> {
    VERSION_INFO.with_borrow_mut(|info| info.get_or_insert_with(VersionInfo::read).clone())
}

/// Whether the version is known and `minimum` or newer.
fn supports(minimum: &str) -> bool {
    version_info().is_some_and(|info| info.is_at_least(minimum))
}

/// [`supports`], with a feature.
fn supports_feature(minimum: &str, feature: i64) -> bool {
    version_info().is_some_and(|info| info.is_at_least(minimum) && info.has(feature))
}

/// `CurlVersion::supportsCurlHandler()`.
pub fn supports_curl_handler() -> bool {
    supports_feature(MIN_VERSION, CURL_VERSION_SSL)
}

/// `CurlVersion::supportsTls13()`.
pub fn supports_tls13() -> bool {
    supports(TLS_13_VERSION)
}

/// `CurlVersion::supportsTlsGroups()`.
pub fn supports_tls_groups() -> bool {
    version_info().is_some_and(|info| {
        info.is_at_least(TLS_GROUPS_VERSION)
            && active_openssl_version(&info.ssl_version)
                .is_some_and(|version| is_at_least(version, TLS_GROUPS_OPENSSL_VERSION))
    })
}

/// The OpenSSL version when it is the active TLS backend: libcurl names the
/// inactive ones in parentheses, also ahead of it.
/// `#^(?:\([^()]+\) )*OpenSSL/(\d+\.\d+\.\d+)#`
fn active_openssl_version(mut ssl_version: &str) -> Option<&str> {
    while let Some(inactive) = ssl_version.strip_prefix('(') {
        let (name, rest) = inactive.split_once(") ")?;
        if name.is_empty() || name.contains(['(', ')']) {
            return None;
        }
        ssl_version = rest;
    }
    let version = ssl_version.strip_prefix("OpenSSL/")?;
    let mut end = 0;
    for part in 0..3 {
        if part > 0 {
            end += usize::from(version[end..].starts_with('.'));
        }
        let digits = version[end..].bytes().take_while(u8::is_ascii_digit);
        let digits = digits.count();
        if digits == 0 || (part > 0 && !version[..end].ends_with('.')) {
            return None;
        }
        end += digits;
    }
    Some(&version[..end])
}

/// `CurlVersion::supportsHttp3TlsGroups()`.
pub fn supports_http3_tls_groups() -> bool {
    supports_tls_groups() && supports(TLS_GROUPS_HTTP_3_VERSION)
}

/// `CurlVersion::supportsMultiplex()`.
pub fn supports_multiplex() -> bool {
    supports(MULTIPLEX_VERSION)
}

/// `CurlVersion::supportsHttpVersionReuseMatching()`.
pub fn supports_http_version_reuse_matching() -> bool {
    supports(HTTP_VERSION_REUSE_MATCH_VERSION)
        && (!supports(HTTP_VERSION_REUSE_MATCH_REGRESSION)
            || supports(HTTP_VERSION_REUSE_MATCH_RESTORED))
}

/// `CurlVersion::supportsHandleReuseAfterPendingRewind()`.
pub fn supports_handle_reuse_after_pending_rewind() -> bool {
    version_info().is_some_and(|info| {
        !info.is_at_least(HANDLE_REUSE_AFTER_REWIND_REGRESSION)
            || info.is_at_least(HANDLE_REUSE_AFTER_REWIND_RESTORED)
    })
}

/// `CurlVersion::supportsConnectionReuseAfterSuccessBeforeRequestBody()`.
pub fn supports_connection_reuse_after_success_before_request_body() -> bool {
    supports(SUCCESS_BEFORE_REQUEST_BODY_REUSE_VERSION)
}

/// `CurlVersion::supportsRequiredHttp2Multiplex()`.
pub fn supports_required_http2_multiplex() -> bool {
    supports_http2() && supports(REQUIRED_HTTP2_MULTIPLEX_VERSION)
}

/// `CurlVersion::supportsHttp2()`.
pub fn supports_http2() -> bool {
    supports_feature(MULTIPLEX_VERSION, CURL_VERSION_HTTP2)
}

/// `CurlVersion::supportsHttp3()`.
pub fn supports_http3() -> bool {
    supports_feature(HTTP_3_VERSION, CURL_VERSION_HTTP3)
}

/// `CurlVersion::supportsRequiredHttp3Multiplex()`.
pub fn supports_required_http3_multiplex() -> bool {
    supports_http3() && supports(REQUIRED_HTTP3_MULTIPLEX_VERSION)
}

/// `CurlVersion::supportsHttpsProxy()`.
pub fn supports_https_proxy() -> bool {
    supports_feature(HTTPS_PROXY_VERSION, CURL_VERSION_HTTPS_PROXY)
}

/// `CurlVersion::supportsHandlerSharing()`.
pub fn supports_handler_sharing() -> bool {
    supports(HANDLER_SHARING_VERSION)
}

fn ensure_sharing(is_supported: bool, requirement: &str) -> Throws<()> {
    if is_supported {
        return Ok(());
    }
    let message = format!("The \"transport_sharing\" option requires libcurl {requirement}.");
    Err(invalid_argument(message, 0, None))
}

/// `CurlVersion::ensureHandlerSharingSupported()`.
pub fn ensure_handler_sharing_supported() -> Throws<()> {
    let requirement = format!("{HANDLER_SHARING_VERSION} or higher for cURL share handles");
    ensure_sharing(supports_handler_sharing(), &requirement)
}

/// `CurlVersion::supportsSslSessionSharing()`.
pub fn supports_ssl_session_sharing() -> bool {
    supports_feature(SSL_SESSION_SHARING_VERSION, CURL_VERSION_SSL)
}

/// `CurlVersion::ensureSslSessionSharingSupported()`.
pub fn ensure_ssl_session_sharing_supported() -> Throws<()> {
    let requirement =
        format!("{SSL_SESSION_SHARING_VERSION} or higher with SSL support for SSL session sharing");
    ensure_sharing(supports_ssl_session_sharing(), &requirement)
}

/// `CurlVersion::supportsConnectionSharing()`.
pub fn supports_connection_sharing() -> bool {
    supports(CONNECTION_SHARING_VERSION)
}

/// `CurlVersion::ensureConnectionSharingSupported()`.
pub fn ensure_connection_sharing_supported() -> Throws<()> {
    let requirement =
        format!("{CONNECTION_SHARING_VERSION} or higher for persistent connection sharing");
    ensure_sharing(supports_connection_sharing(), &requirement)
}

/// `CurlVersion::supportsSharedPoolConnectionCaps()`.
pub fn supports_shared_pool_connection_caps() -> bool {
    supports(SHARED_POOL_CONNECTION_CAP_VERSION)
}

/// `CurlVersion::supportsShareConnectionCaches()`: also true when the
/// version is not known, so that the safeguards apply.
pub fn supports_share_connection_caches() -> bool {
    version_info().is_none_or(|info| info.is_at_least(SHARE_CONNECTION_CACHE_VERSION))
}

/// `CurlVersion::supportsPathAsIsReplay()`.
pub fn supports_path_as_is_replay() -> bool {
    supports(PATH_AS_IS_REPLAY_VERSION)
}

/// `CurlVersion::supportsSslOptionsReuseMatching()`.
pub fn supports_ssl_options_reuse_matching() -> bool {
    supports(SSL_OPTIONS_REUSE_MATCH_VERSION)
}

/// `CurlVersion::supportsProxyTlsCredentialAwareConnectionReuse()`.
pub fn supports_proxy_tls_credential_aware_connection_reuse() -> bool {
    supports(PROXY_TLS_CREDENTIAL_REUSE_VERSION)
}

/// `CurlVersion::supportsProxyTlsReuseMatching()`.
pub fn supports_proxy_tls_reuse_matching() -> bool {
    supports(PROXY_TLS_REUSE_MATCH_VERSION)
}

/// `CurlVersion::supportsProxyCredentialAwareConnectionReuse()`.
pub fn supports_proxy_credential_aware_connection_reuse() -> bool {
    supports(PROXY_CREDENTIAL_REUSE_VERSION)
}

/// `CurlVersion::supportsSocksProxyCredentialAwareConnectionReuse()`.
pub fn supports_socks_proxy_credential_aware_connection_reuse() -> bool {
    supports(SOCKS_PROXY_CREDENTIAL_REUSE_VERSION)
}

/// `CurlVersion::supportsProxyHeaderSeparation()`.
pub fn supports_proxy_header_separation() -> bool {
    supports(PROXY_HEADER_SEPARATION_VERSION)
}

/// `CurlVersion::supportsProtocolsStr()`.
pub fn supports_protocols_str() -> bool {
    supports(PROTOCOLS_STR_VERSION)
}

/// `CurlVersion::supportsProxyTunneling()`.
pub fn supports_proxy_tunneling() -> bool {
    supports(PROXY_TUNNEL_VERSION)
}

/// `CurlVersion::ensureSupported($request)`.
pub fn ensure_supported(request: &Request) -> Throws<()> {
    if supports_curl_handler() {
        return Ok(());
    }
    let message = match version_info() {
        Some(info) if info.is_at_least(MIN_VERSION) => {
            "The cURL handler requires libcurl SSL support.".to_owned()
        }
        info => {
            let version = info.map_or_else(|| "an unknown version".to_owned(), |info| info.version);
            format!(
                "cURL {MIN_VERSION} or higher is required by the cURL handler; \
                 {version} is installed."
            )
        }
    };
    let class = NetworkClass::Connect;
    Err(TransferException::network(class, message, request.clone(), None).into_value())
}
