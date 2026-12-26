//! Upstream: guzzlehttp/guzzle tests/Handler/CurlVersionTest.php

use php2rs_compatibility_tools::curl::constants::{
    CURL_VERSION_HTTP2, CURL_VERSION_HTTP3, CURL_VERSION_HTTPS_PROXY, CURL_VERSION_SSL,
};
use php2rs_guzzle_guzzle::exception::CONNECT_EXCEPTION;
use php2rs_guzzle_guzzle::handler::curl_version::{self, VersionInfo, set_version_info};

use crate::support::{expect_thrown, get};

/// `self::setVersionInfo([...])`, until the end of the test: each test has
/// its own thread, and so its own static property.
fn version(version: &str, features: i64, ssl_version: &str) {
    set_version_info(Some(Some(VersionInfo {
        version: version.to_owned(),
        features,
        ssl_version: ssl_version.to_owned(),
    })));
}

/// `self::setVersionInfo(false)`.
fn no_version() {
    set_version_info(Some(None));
}

#[test]
fn test_supports_curl_handler_requires_tls12_contract() {
    version("7.33.0", CURL_VERSION_SSL, "");
    assert!(!curl_version::supports_curl_handler());
    version("7.34.0", 0, "");
    assert!(!curl_version::supports_curl_handler());
    version("7.34.0", CURL_VERSION_SSL, "");
    assert!(curl_version::supports_curl_handler());
}

#[test]
fn test_supports_tls13_uses_runtime_version() {
    version("7.51.0", 0, "");
    assert!(!curl_version::supports_tls13());
    version("7.52.0", 0, "");
    assert!(curl_version::supports_tls13());
}

#[test]
fn test_supports_tls_groups_uses_runtime_version_and_tls_backend() {
    version("7.72.0", 0, "OpenSSL/1.1.1g");
    assert!(!curl_version::supports_tls_groups());
    version("7.73.0", 0, "OpenSSL/1.1.1g");
    assert!(curl_version::supports_tls_groups());
    version("8.3.0", 0, "OpenSSL/1.1.0l");
    assert!(!curl_version::supports_tls_groups());
    version("8.14.1", 0, "LibreSSL/4.1.0");
    assert!(!curl_version::supports_tls_groups());
    version("8.14.1", 0, "(OpenSSL/3.5.0) Schannel");
    assert!(!curl_version::supports_tls_groups());
    version(
        "8.14.1",
        0,
        "(wolfSSL/5.8.0) (GnuTLS/3.8.9) OpenSSL/3.5.0 (Schannel)",
    );
    assert!(curl_version::supports_tls_groups());
    version("8.14.1", 0, "");
    assert!(!curl_version::supports_tls_groups());
}

#[test]
fn test_supports_http3_tls_groups_uses_runtime_version() {
    version("8.15.0", 0, "OpenSSL/3.5.0");
    assert!(!curl_version::supports_http3_tls_groups());
    version("8.16.0", 0, "OpenSSL/3.5.0");
    assert!(curl_version::supports_http3_tls_groups());
}

#[test]
fn test_supports_multiplex_uses_runtime_version() {
    version("7.65.1", 0, "");
    assert!(!curl_version::supports_multiplex());
    version("7.65.2", 0, "");
    assert!(curl_version::supports_multiplex());
}

#[test]
fn test_supports_http_version_reuse_matching_uses_regression_window() {
    version("7.76.0", 0, "");
    assert!(!curl_version::supports_http_version_reuse_matching());
    version("7.77.0", 0, "");
    assert!(curl_version::supports_http_version_reuse_matching());
    version("8.10.1", 0, "");
    assert!(curl_version::supports_http_version_reuse_matching());
    version("8.11.0", 0, "");
    assert!(!curl_version::supports_http_version_reuse_matching());
    version("8.12.1", 0, "");
    assert!(!curl_version::supports_http_version_reuse_matching());
    version("8.13.0", 0, "");
    assert!(curl_version::supports_http_version_reuse_matching());
    no_version();
    assert!(!curl_version::supports_http_version_reuse_matching());
}

#[test]
fn test_supports_handle_reuse_after_pending_rewind_uses_regression_window() {
    version("8.13.0", 0, "");
    assert!(curl_version::supports_handle_reuse_after_pending_rewind());
    version("8.14.0", 0, "");
    assert!(!curl_version::supports_handle_reuse_after_pending_rewind());
    version("8.15.0", 0, "");
    assert!(!curl_version::supports_handle_reuse_after_pending_rewind());
    version("8.16.0", 0, "");
    assert!(curl_version::supports_handle_reuse_after_pending_rewind());
    no_version();
    assert!(!curl_version::supports_handle_reuse_after_pending_rewind());
}

#[test]
fn test_supports_connection_reuse_after_success_before_request_body_uses_safe_version() {
    version("8.17.0", 0, "");
    assert!(!curl_version::supports_connection_reuse_after_success_before_request_body());
    version("8.18.0", 0, "");
    assert!(curl_version::supports_connection_reuse_after_success_before_request_body());
    no_version();
    assert!(!curl_version::supports_connection_reuse_after_success_before_request_body());
}

#[test]
fn test_supports_required_http2_multiplex_uses_runtime_version() {
    version("8.13.0", CURL_VERSION_SSL | CURL_VERSION_HTTP2, "");
    assert!(!curl_version::supports_required_http2_multiplex());
    version("8.14.0", CURL_VERSION_SSL | CURL_VERSION_HTTP2, "");
    assert!(curl_version::supports_required_http2_multiplex());
}

#[test]
fn test_supports_http2_uses_runtime_version_and_feature() {
    version("7.65.1", CURL_VERSION_HTTP2, "");
    assert!(!curl_version::supports_http2());
    version("7.65.2", 0, "");
    assert!(!curl_version::supports_http2());
    version("7.65.2", CURL_VERSION_HTTP2, "");
    assert!(curl_version::supports_http2());
}

#[test]
fn test_supports_http3_returns_false_when_version_info_is_unavailable() {
    no_version();
    assert!(!curl_version::supports_http3());
}

#[test]
fn test_supports_http3_requires_http3_feature() {
    version("7.88.0", 0, "");
    assert!(!curl_version::supports_http3());
}

#[test]
fn test_supports_http3_requires_http3_runtime_version() {
    version("7.87.0", CURL_VERSION_HTTP3, "");
    assert!(!curl_version::supports_http3());
}

#[test]
fn test_supports_http3_when_version_and_feature_are_available() {
    version("7.88.0", CURL_VERSION_HTTP3, "");
    assert!(curl_version::supports_http3());
}

#[test]
fn test_supports_required_http3_multiplex_uses_runtime_version() {
    version("8.12.0", CURL_VERSION_HTTP3, "");
    assert!(!curl_version::supports_required_http3_multiplex());
    version("8.13.0", CURL_VERSION_HTTP3, "");
    assert!(curl_version::supports_required_http3_multiplex());
}

#[test]
fn test_supports_https_proxy_uses_minimum_version_and_feature() {
    version("7.53.1", CURL_VERSION_HTTPS_PROXY, "");
    assert!(!curl_version::supports_https_proxy());
    version("7.54.0", 0, "");
    assert!(!curl_version::supports_https_proxy());
    version("7.54.0", CURL_VERSION_HTTPS_PROXY, "");
    assert!(curl_version::supports_https_proxy());
    no_version();
    assert!(!curl_version::supports_https_proxy());
}

#[test]
fn test_supports_share_connection_caches_uses_minimum_version() {
    version("7.56.1", 0, "");
    assert!(!curl_version::supports_share_connection_caches());
    version("7.57.0", 0, "");
    assert!(curl_version::supports_share_connection_caches());
    no_version();
    assert!(curl_version::supports_share_connection_caches());
}

#[test]
fn test_supports_transport_sharing_uses_sharing_floors() {
    version("7.34.0", CURL_VERSION_SSL, "");
    assert!(!curl_version::supports_handler_sharing());
    assert!(!curl_version::supports_ssl_session_sharing());
    assert!(!curl_version::supports_connection_sharing());
    version("7.35.0", CURL_VERSION_SSL, "");
    assert!(curl_version::supports_handler_sharing());
    assert!(!curl_version::supports_ssl_session_sharing());
    assert!(!curl_version::supports_connection_sharing());
    version("8.6.0", 0, "");
    assert!(curl_version::supports_handler_sharing());
    assert!(!curl_version::supports_ssl_session_sharing());
    assert!(!curl_version::supports_connection_sharing());
    version("8.6.0", CURL_VERSION_SSL, "");
    assert!(curl_version::supports_handler_sharing());
    assert!(curl_version::supports_ssl_session_sharing());
    assert!(!curl_version::supports_connection_sharing());
    version("8.11.0", CURL_VERSION_SSL, "");
    assert!(curl_version::supports_handler_sharing());
    assert!(curl_version::supports_ssl_session_sharing());
    assert!(!curl_version::supports_connection_sharing());
    version("8.12.0", CURL_VERSION_SSL, "");
    assert!(curl_version::supports_handler_sharing());
    assert!(curl_version::supports_ssl_session_sharing());
    assert!(curl_version::supports_connection_sharing());
    version("8.20.0", CURL_VERSION_SSL, "");
    assert!(curl_version::supports_handler_sharing());
    assert!(curl_version::supports_ssl_session_sharing());
    assert!(curl_version::supports_connection_sharing());
}

#[test]
fn test_supports_path_as_is_replay_uses_minimum_version() {
    version("7.83.1", 0, "");
    assert!(!curl_version::supports_path_as_is_replay());
    version("7.84.0", 0, "");
    assert!(curl_version::supports_path_as_is_replay());
    no_version();
    assert!(!curl_version::supports_path_as_is_replay());
}

#[test]
fn test_supports_ssl_options_reuse_matching_uses_minimum_version() {
    version("7.83.0", 0, "");
    assert!(!curl_version::supports_ssl_options_reuse_matching());
    version("7.83.1", 0, "");
    assert!(curl_version::supports_ssl_options_reuse_matching());
    no_version();
    assert!(!curl_version::supports_ssl_options_reuse_matching());
}

#[test]
fn test_supports_proxy_tls_reuse_matching_uses_minimum_version() {
    version("8.4.0", 0, "");
    assert!(!curl_version::supports_proxy_tls_reuse_matching());
    version("8.5.0", 0, "");
    assert!(curl_version::supports_proxy_tls_reuse_matching());
    no_version();
    assert!(!curl_version::supports_proxy_tls_reuse_matching());
}

#[test]
fn test_supports_proxy_credential_aware_connection_reuse_uses_safe_version() {
    version("8.19.0", CURL_VERSION_SSL, "");
    assert!(!curl_version::supports_proxy_credential_aware_connection_reuse());
    version("8.20.0", CURL_VERSION_SSL, "");
    assert!(curl_version::supports_proxy_credential_aware_connection_reuse());
}

#[test]
fn test_supports_shared_pool_connection_caps_uses_fixed_version() {
    version("8.21.0", CURL_VERSION_SSL, "");
    assert!(!curl_version::supports_shared_pool_connection_caps());
    version("8.21.1", CURL_VERSION_SSL, "");
    assert!(!curl_version::supports_shared_pool_connection_caps());
    version("8.22.0", CURL_VERSION_SSL, "");
    assert!(curl_version::supports_shared_pool_connection_caps());
    no_version();
    assert!(!curl_version::supports_shared_pool_connection_caps());
}

#[test]
fn test_supports_proxy_header_separation_is_false_below_minimum_version() {
    version("7.36.0", 0, "");
    assert!(!curl_version::supports_proxy_header_separation());
}

#[test]
fn test_supports_proxy_header_separation_is_true_at_minimum_version() {
    version("7.37.0", 0, "");
    assert!(curl_version::supports_proxy_header_separation());
}

#[test]
fn test_supports_proxy_header_separation_is_true_above_minimum_version() {
    version("7.42.0", 0, "");
    assert!(curl_version::supports_proxy_header_separation());
}

#[test]
fn test_supports_proxy_header_separation_is_true_at_patch_version() {
    version("7.42.1", 0, "");
    assert!(curl_version::supports_proxy_header_separation());
}

#[test]
fn test_supports_proxy_header_separation_is_false_when_version_info_is_unavailable() {
    no_version();
    assert!(!curl_version::supports_proxy_header_separation());
}

#[test]
fn test_ensure_supported_rejects_curl_without_ssl_support() {
    version("7.34.0", 0, "");
    expect_thrown(
        curl_version::ensure_supported(&get("http://example.com")),
        CONNECT_EXCEPTION,
        "SSL support",
    );
}

#[test]
fn test_supports_protocols_str_returns_false_when_version_info_is_unavailable() {
    no_version();
    assert!(!curl_version::supports_protocols_str());
}

#[test]
fn test_supports_protocols_str_requires_runtime_version() {
    version("7.84.0", 0, "");
    assert!(!curl_version::supports_protocols_str());
}

#[test]
fn test_supports_protocols_str_when_runtime_and_constant_are_available() {
    version("7.85.0", 0, "");
    assert!(curl_version::supports_protocols_str());
}
