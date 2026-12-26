//! `transport_sharing` and share handles.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use php2rs_compatibility_tools::curl::constants::{
    CURL_VERSION_SSL, CURLOPT_FORBID_REUSE, CURLOPT_FRESH_CONNECT, CURLOPT_PROXYHEADER,
    CURLOPT_PROXYUSERPWD, CURLOPT_SHARE,
};
use php2rs_compatibility_tools::curl::{CurlShareHandle, curl_share_init};
use php2rs_compatibility_tools::value::object::StringableObject;
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::handler::curl_factory::{
    CurlFactory, CurlFactoryInterface as _, ShareHandle,
};
use php2rs_guzzle_guzzle::handler::curl_functions::{Capture, capture};
use php2rs_guzzle_guzzle::handler::curl_share_handle_state::CurlShareHandleState;
use php2rs_guzzle_guzzle::transport_sharing;
use rstest::rstest;

use super::{INVALID_ARGUMENT, URL, create, create_on, curl, curl_version, raw, raw_options};
use crate::support::{arr, expect_thrown, get, list, strings};

const FRESH: &str = "fresh proxy tunnel connection";

/// `new CurlFactory(3, $mode, $shareHandle)`, and its share handle.
fn shared(mode: &str) -> (CurlFactory, CurlShareHandle) {
    capture(Capture::default());
    let share = curl_share_init().unwrap();
    let handle = Some(ShareHandle::Handle(share.clone()));
    let factory = CurlFactory::with_share(3, &Value::from(mode), handle).unwrap();
    (factory, share)
}

fn persistent_require() -> CurlFactory {
    shared(transport_sharing::PERSISTENT_REQUIRE).0
}

/// The options with a proxy and others.
fn proxied(proxy: &str, mut options: PhpArray) -> PhpArray {
    options.insert("proxy", Value::from(proxy));
    options
}

const PROXY: &str = "http://proxy.example.com:8080";

#[track_caller]
fn assert_persistent_require_rejects(options: &PhpArray, message: &str) {
    let result = persistent_require().create(&get("https://example.com"), options);
    expect_thrown(result, INVALID_ARGUMENT, message);
}

#[test]
fn test_applies_configured_curl_share_handle() {
    let (factory, share) = shared(transport_sharing::HANDLER_PREFER);
    let _easy = factory.create(&get(URL), &PhpArray::new()).unwrap();
    assert!(curl(CURLOPT_SHARE).unwrap().identical(&share.to_value()));
}

#[rstest]
#[case::handler_prefer(transport_sharing::HANDLER_PREFER)]
#[case::handler_require(transport_sharing::HANDLER_REQUIRE)]
#[case::persistent_prefer(transport_sharing::PERSISTENT_PREFER)]
#[case::persistent_require(transport_sharing::PERSISTENT_REQUIRE)]
fn test_rejects_request_level_share_when_configured_curl_share_handle_exists(#[case] mode: &str) {
    let (factory, _) = shared(mode);
    let options = raw(CURLOPT_SHARE, curl_share_init().unwrap().to_value());
    let result = factory.create(&get(URL), &options);
    expect_thrown(result, INVALID_ARGUMENT, "CURLOPT_SHARE");
}

#[test]
fn test_rejects_enabled_share_mode_without_share_handle() {
    let mode = Value::from(transport_sharing::HANDLER_PREFER);
    let result = CurlFactory::with_share(3, &mode, None);
    expect_thrown(result, INVALID_ARGUMENT, "share handle is required");
}

#[test]
fn test_rejects_share_handle_when_sharing_is_disabled() {
    let handle = ShareHandle::Handle(curl_share_init().unwrap());
    let mode = Value::from(transport_sharing::NONE);
    let result = CurlFactory::with_share(3, &mode, Some(handle));
    expect_thrown(result, INVALID_ARGUMENT, "cannot be provided");
}

#[test]
fn test_persistent_require_rejects_fresh_connect() {
    let options = raw(CURLOPT_FRESH_CONNECT, true);
    assert_persistent_require_rejects(&options, "CURLOPT_FRESH_CONNECT");
}

#[test]
fn test_persistent_require_rejects_forbid_reuse() {
    let options = raw(CURLOPT_FORBID_REUSE, true);
    assert_persistent_require_rejects(&options, "CURLOPT_FORBID_REUSE");
}

#[test]
fn test_persistent_require_allows_explicit_reuse_options_set_to_false() {
    let options = raw_options(vec![
        (CURLOPT_FRESH_CONNECT, Value::Bool(false)),
        (CURLOPT_FORBID_REUSE, Value::Bool(false)),
    ]);
    let factory = persistent_require();
    let easy = factory.create(&get("https://example.com"), &options);
    assert_eq!(curl(CURLOPT_FRESH_CONNECT), Some(Value::Bool(false)));
    assert_eq!(curl(CURLOPT_FORBID_REUSE), Some(Value::Bool(false)));
    factory.release(&easy.unwrap()).unwrap();
}

const AUTHORIZATION: &str = "Proxy-Authorization: Basic abc";

#[test]
fn test_persistent_require_rejects_requests_that_require_fresh_proxy_tunnel_connections() {
    let options = raw(CURLOPT_PROXYHEADER, list(&[AUTHORIZATION]));
    assert_persistent_require_rejects(&proxied(PROXY, options), FRESH);
}

#[test]
fn test_persistent_require_rejects_stringable_proxy_authorization_header_that_requires_fresh_proxy_tunnel_connection()
 {
    let line = Value::new_object(StringableObject::new("class@anonymous", AUTHORIZATION));
    let options = raw(CURLOPT_PROXYHEADER, Value::Array(PhpArray::list([line])));
    assert_persistent_require_rejects(&proxied(PROXY, options), FRESH);
}

const PROXY_WITH_CREDENTIALS: &str = "http://username:password@proxy.example.com:8080";

#[rstest]
#[case::proxy_url_userinfo_connection_sharing_floor(
    "8.12.0",
    strings(&[("proxy", PROXY_WITH_CREDENTIALS)])
)]
#[case::proxy_url_userinfo_affected_curl("8.19.0", strings(&[("proxy", PROXY_WITH_CREDENTIALS)]))]
#[case::curl_proxy_credentials_affected_curl(
    "8.19.0",
    proxied(PROXY, raw(CURLOPT_PROXYUSERPWD, "username:password"))
)]
fn test_persistent_require_rejects_parsed_proxy_credentials_below_proxy_credential_floor(
    #[case] version: &str,
    #[case] options: PhpArray,
) {
    let factory = persistent_require();
    let result = create_on(&factory, version, "https://example.com", &options);
    expect_thrown(result, INVALID_ARGUMENT, FRESH);
}

#[test]
fn test_persistent_require_allows_parsed_proxy_credentials_at_proxy_credential_floor() {
    let options = strings(&[("proxy", PROXY_WITH_CREDENTIALS)]);
    let factory = persistent_require();
    let easy = create_on(&factory, "8.20.0", "https://example.com", &options).unwrap();
    assert!(easy.lock().handle.is_some());
}

#[test]
fn test_persistent_prefer_forces_fresh_anonymous_proxy_tunnels_under_opaque_shares() {
    let (factory, _) = shared(transport_sharing::PERSISTENT_PREFER);
    let options = strings(&[("proxy", PROXY)]);
    create_on(&factory, "8.21.0", "https://example.com", &options).unwrap();
    assert_eq!(curl(CURLOPT_FRESH_CONNECT), Some(Value::Bool(true)));
    assert_eq!(curl(CURLOPT_FORBID_REUSE), Some(Value::Bool(true)));
}

#[test]
fn test_persistent_require_rejects_anonymous_proxy_tunnels_under_opaque_shares() {
    assert_persistent_require_rejects(&strings(&[("proxy", PROXY)]), FRESH);
}

/// PHP 8.4 has no persistent share handles, so there is always the
/// fallback.
#[test]
fn test_persistent_prefer_fallback_share_state_remains_trusted() {
    capture(Capture::default());
    curl_version("8.21.0", CURL_VERSION_SSL);
    let sharing = Value::from(transport_sharing::PERSISTENT_PREFER);
    let state = CurlShareHandleState::from_option(&sharing)
        .unwrap()
        .unwrap();
    assert_eq!(state.mode, transport_sharing::HANDLER_PREFER);
    let mode = Value::from(state.mode);
    let factory = CurlFactory::with_share(3, &mode, Some(ShareHandle::State(state))).unwrap();

    let options = strings(&[("proxy", PROXY)]);
    create_on(&factory, "8.21.0", "https://example.com", &options).unwrap();
    assert_eq!(curl(CURLOPT_FRESH_CONNECT), None);
    assert_eq!(curl(CURLOPT_FORBID_REUSE), None);
}

#[test]
fn test_close_releases_configured_curl_share_handle() {
    let (factory, share) = shared(transport_sharing::HANDLER_PREFER);
    let kept = factory.share_handle().unwrap();
    assert!(kept.to_value().identical(&share.to_value()));
    factory.close().unwrap();
    assert!(factory.share_handle().is_none());
}

#[rstest]
#[case::null(Value::Null)]
#[case::none(transport_sharing::NONE.into())]
#[case::handler_prefer(transport_sharing::HANDLER_PREFER.into())]
#[case::handler_require(transport_sharing::HANDLER_REQUIRE.into())]
#[case::persistent_prefer(transport_sharing::PERSISTENT_PREFER.into())]
#[case::persistent_require(transport_sharing::PERSISTENT_REQUIRE.into())]
#[case::invalid("invalid".into())]
fn test_ignores_request_level_transport_sharing_option(#[case] sharing: Value) {
    create(URL, &arr([("transport_sharing", sharing)]));
    assert_eq!(curl(CURLOPT_SHARE), None);
}
