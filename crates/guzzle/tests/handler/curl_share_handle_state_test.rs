//! Upstream: guzzlehttp/guzzle tests/Handler/CurlShareHandleStateTest.php

use php2rs_compatibility_tools::curl::constants::{
    CURL_LOCK_DATA_DNS, CURL_LOCK_DATA_SSL_SESSION, CURL_VERSION_SSL, CURLSHOPT_SHARE,
};
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::handler::curl_functions::{Capture, capture, captured};
use php2rs_guzzle_guzzle::handler::curl_share_handle_state::CurlShareHandleState;
use php2rs_guzzle_guzzle::handler::curl_version::{VersionInfo, set_version_info};
use php2rs_guzzle_guzzle::transport_sharing;
use rstest::rstest;

use crate::support::{arr, expect_thrown, std_class};

/// `setUp()` and `self::setVersionInfo([...])`. Each test has its own
/// thread, so nothing needs to be put back.
fn set_up(version: &str, features: i64) {
    capture(Capture::default());
    set_version_info(Some(Some(VersionInfo {
        version: version.to_owned(),
        features,
        ssl_version: String::new(),
    })));
}

/// `setUp()` with `$_SERVER['curl_share_setopt_fail'] = CURL_LOCK_DATA_DNS`.
fn set_up_failing_setopt(version: &str) {
    set_up(version, CURL_VERSION_SSL);
    capture(Capture {
        share_setopt_fail: Some(CURL_LOCK_DATA_DNS),
        ..Capture::default()
    });
}

#[track_caller]
fn from_option(sharing: &str) -> Option<CurlShareHandleState> {
    CurlShareHandleState::from_option(&Value::from(sharing)).unwrap()
}

#[track_caller]
fn assert_rejected(sharing: &str, message: &str) {
    let state = CurlShareHandleState::from_option(&Value::from(sharing));
    expect_thrown(state, "InvalidArgumentException", message);
}

/// The state has `mode`, and one share handle was made with `locks`.
#[track_caller]
fn assert_created(sharing: &str, mode: &str, locks: &[i64]) {
    let state = from_option(sharing).unwrap();
    assert_eq!(state.mode, mode);
    let captured = captured();
    assert_eq!(captured.share_init_count, 1);
    let expected: Vec<_> = locks.iter().map(|&lock| (CURLSHOPT_SHARE, lock)).collect();
    assert_eq!(captured.share, expected);
}

const HANDLER_LOCKS: [i64; 2] = [CURL_LOCK_DATA_DNS, CURL_LOCK_DATA_SSL_SESSION];

#[test]
fn test_null_disables_sharing() {
    let state = CurlShareHandleState::from_option(&Value::Null);
    assert!(state.unwrap().is_none());
}

#[test]
fn test_none_disables_sharing() {
    assert!(from_option(transport_sharing::NONE).is_none());
}

#[test]
fn test_handler_prefer_creates_share_handle_for_dns_and_ssl_session() {
    set_up("8.6.0", CURL_VERSION_SSL);
    let mode = transport_sharing::HANDLER_PREFER;
    assert_created(mode, mode, &HANDLER_LOCKS);
}

#[test]
fn test_handler_require_creates_share_handle_for_dns_and_ssl_session() {
    set_up("8.6.0", CURL_VERSION_SSL);
    let mode = transport_sharing::HANDLER_REQUIRE;
    assert_created(mode, mode, &HANDLER_LOCKS);
}

#[test]
fn test_handler_prefer_falls_back_to_no_sharing_below_handler_sharing_floor() {
    set_up("7.34.0", CURL_VERSION_SSL);
    assert!(from_option(transport_sharing::HANDLER_PREFER).is_none());
    assert_eq!(captured().share_init_count, 0);
}

#[test]
fn test_handler_require_rejects_below_handler_sharing_floor() {
    set_up("7.34.0", CURL_VERSION_SSL);
    assert_rejected(transport_sharing::HANDLER_REQUIRE, "libcurl 7.35.0");
}

#[test]
fn test_handler_prefer_creates_dns_only_share_handle_below_ssl_session_floor() {
    set_up("8.5.0", CURL_VERSION_SSL);
    let mode = transport_sharing::HANDLER_PREFER;
    assert_created(mode, mode, &[CURL_LOCK_DATA_DNS]);
}

#[test]
fn test_handler_require_rejects_below_ssl_session_floor() {
    set_up("8.5.0", CURL_VERSION_SSL);
    assert_rejected(transport_sharing::HANDLER_REQUIRE, "SSL session sharing");
}

#[test]
fn test_handler_require_rejects_when_curl_lacks_ssl_support() {
    set_up("8.6.0", 0);
    assert_rejected(transport_sharing::HANDLER_REQUIRE, "SSL session sharing");
}

#[test]
fn test_persistent_prefer_falls_back_to_handler_sharing_below_connection_sharing_floor() {
    set_up("8.11.0", CURL_VERSION_SSL);
    assert_created(
        transport_sharing::PERSISTENT_PREFER,
        transport_sharing::HANDLER_PREFER,
        &HANDLER_LOCKS,
    );
}

#[test]
fn test_persistent_require_rejects_below_connection_sharing_floor() {
    set_up("8.11.0", CURL_VERSION_SSL);
    let message = "persistent connection sharing";
    assert_rejected(transport_sharing::PERSISTENT_REQUIRE, message);
}

#[test]
fn test_persistent_prefer_falls_back_to_handler_sharing_when_persistent_sharing_is_unavailable() {
    set_up("8.20.0", CURL_VERSION_SSL);
    assert_created(
        transport_sharing::PERSISTENT_PREFER,
        transport_sharing::HANDLER_PREFER,
        &HANDLER_LOCKS,
    );
}

#[test]
fn test_persistent_prefer_falls_back_to_no_sharing_when_handler_sharing_fallback_fails() {
    set_up_failing_setopt("8.20.0");
    assert!(from_option(transport_sharing::PERSISTENT_PREFER).is_none());
}

#[test]
fn test_persistent_require_rejects_when_persistent_sharing_is_unavailable() {
    set_up("8.20.0", CURL_VERSION_SSL);
    let message = "persistent cURL share handle support";
    assert_rejected(transport_sharing::PERSISTENT_REQUIRE, message);
}

#[rstest]
#[case::true_value(Value::Bool(true))]
#[case::false_value(Value::Bool(false))]
#[case::array(Value::Array(PhpArray::new()))]
#[case::string(Value::from("dns"))]
fn test_rejects_invalid_share_options(#[case] share: Value) {
    let state = CurlShareHandleState::from_option(&share);
    expect_thrown(state, "InvalidArgumentException", "");
}

/// The options with a custom factory, for which any object will do.
fn custom_factory(transport_sharing: &str) -> PhpArray {
    arr([
        ("handle_factory", std_class()),
        ("transport_sharing", Value::from(transport_sharing)),
    ])
}

#[rstest]
#[case::handler_require(transport_sharing::HANDLER_REQUIRE)]
#[case::persistent_require(transport_sharing::PERSISTENT_REQUIRE)]
fn test_rejects_required_sharing_with_custom_factory(#[case] transport_sharing: &str) {
    let result = CurlShareHandleState::assert_no_required_sharing_custom_factory_conflict(
        &custom_factory(transport_sharing),
        "CurlHandler",
    );
    expect_thrown(result, "InvalidArgumentException", "handle_factory");
}

#[test]
fn test_allows_handler_prefer_with_custom_factory() {
    CurlShareHandleState::assert_no_required_sharing_custom_factory_conflict(
        &custom_factory(transport_sharing::HANDLER_PREFER),
        "CurlHandler",
    )
    .unwrap();
}

#[test]
fn test_allows_disabled_transport_sharing_with_custom_factory() {
    CurlShareHandleState::assert_no_required_sharing_custom_factory_conflict(
        &custom_factory(transport_sharing::NONE),
        "CurlHandler",
    )
    .unwrap();
}

#[test]
fn test_handler_prefer_falls_back_to_no_sharing_when_share_setup_fails() {
    set_up_failing_setopt("8.6.0");
    assert!(from_option(transport_sharing::HANDLER_PREFER).is_none());
}

#[test]
fn test_handler_require_share_setopt_failure_throws() {
    set_up_failing_setopt("8.6.0");
    let message = "Unable to configure cURL share handle";
    assert_rejected(transport_sharing::HANDLER_REQUIRE, message);
}
