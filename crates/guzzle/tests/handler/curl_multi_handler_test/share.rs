//! The `transport_sharing` option, connection caps and custom factories.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlMultiHandlerTest.php

use std::sync::Arc;

use php2rs_compatibility_tools::curl::constants::{
    CURL_LOCK_DATA_DNS, CURL_LOCK_DATA_SSL_SESSION, CURLMOPT_MAX_HOST_CONNECTIONS, CURLOPT_SHARE,
    CURLSHOPT_SHARE,
};
use php2rs_compatibility_tools::value::{PhpArray, PhpObject as _, Value};
use php2rs_guzzle_guzzle::handler::CurlMultiHandler;
use php2rs_guzzle_guzzle::handler::curl_factory::{CurlFactory, FactoryObject};
use php2rs_guzzle_guzzle::handler::curl_functions::captured;
use php2rs_guzzle_guzzle::handler::curl_version::set_version_info;
use php2rs_guzzle_guzzle::transport_sharing;
use rstest::rstest;

use super::{assert_rejected, curl, curl_multi, curl_version, handler, send_plain, server, url};
use crate::support::{arr, expect_thrown, strings};

fn sharing(mode: &str) -> PhpArray {
    strings(&[("transport_sharing", mode)])
}

/// No share handle was made (`_curl_share_init_count` is not set).
#[track_caller]
fn assert_no_share() {
    assert_eq!(captured().share_init_count, 0);
}

/// A request of a handler has a share handle for DNS and TLS sessions
/// (`self::assertHandlerShareWasCreated()`). PHP 8.4 has no persistent
/// ones.
#[track_caller]
fn assert_share_is_applied(options: &PhpArray) {
    let server = server(1);
    let handler = handler(options);
    send_plain(&handler, &url(&server)).wait(true).unwrap();
    assert!(curl(CURLOPT_SHARE).is_some());
    let captured = captured();
    assert_eq!(captured.share_init_count, 1);
    let locks = [CURL_LOCK_DATA_DNS, CURL_LOCK_DATA_SSL_SESSION];
    assert_eq!(captured.share, locks.map(|lock| (CURLSHOPT_SHARE, lock)));
}

#[test]
fn test_rejects_raw_connection_cap_curl_multi_options_before_creating_share_state() {
    let mut raw = PhpArray::new();
    raw.insert(CURLMOPT_MAX_HOST_CONNECTIONS, Value::Int(5));
    let options = arr([
        (
            "transport_sharing",
            transport_sharing::PERSISTENT_REQUIRE.into(),
        ),
        ("options", Value::Array(raw)),
    ]);
    assert_rejected(&options, &["Passing CURLMOPT_MAX_HOST_CONNECTIONS"]);
    assert_no_share();
}

#[test]
fn test_transport_sharing_option_applies_curl_share() {
    assert_share_is_applied(&sharing(transport_sharing::HANDLER_PREFER));
}

#[test]
fn test_transport_sharing_passes_share_state_to_factory() {
    let handler = handler(&sharing(transport_sharing::HANDLER_PREFER));
    assert!(!handler.own_factory().unwrap().has_opaque_share());
}

#[test]
fn test_persistent_prefer_transport_sharing_option_applies_curl_share() {
    assert_share_is_applied(&sharing(transport_sharing::PERSISTENT_PREFER));
}

#[rstest]
#[case::max_host_connections("max_host_connections")]
#[case::max_total_connections("max_total_connections")]
fn test_rejects_connection_cap_options_with_required_persistent_transport_sharing(
    #[case] option: &str,
) {
    curl_version("8.21.0", 0);
    let options = arr([
        (
            "transport_sharing",
            transport_sharing::PERSISTENT_REQUIRE.into(),
        ),
        (option, Value::Int(1)),
    ]);
    let message = format!("{option} cannot be combined with persistent transport sharing");
    assert_rejected(&options, &[&message]);
    set_version_info(None);
    assert_no_share();
}

#[test]
fn test_rejects_invalid_connection_cap_values_before_persistent_sharing_conflicts() {
    let options = arr([
        (
            "transport_sharing",
            transport_sharing::PERSISTENT_REQUIRE.into(),
        ),
        ("max_host_connections", Value::Int(0)),
    ]);
    let message = "max_host_connections must be a positive integer.";
    assert_rejected(&options, &[message]);
}

#[test]
fn test_degrades_persistent_prefer_transport_sharing_with_connection_caps() {
    curl_version("8.21.0", 0);
    assert_share_is_applied(&arr([
        (
            "transport_sharing",
            transport_sharing::PERSISTENT_PREFER.into(),
        ),
        ("max_host_connections", Value::Int(2)),
    ]));
    set_version_info(None);
    assert_eq!(
        curl_multi(CURLMOPT_MAX_HOST_CONNECTIONS),
        Some(Value::Int(2))
    );
}

/// The options of a handler with a custom factory and another option.
fn with_custom_factory(name: &str, value: Value) -> PhpArray {
    let factory = FactoryObject::value(Arc::new(CurlFactory::new(0)));
    arr([("handle_factory", factory), (name, value)])
}

#[track_caller]
fn assert_accepted(options: &PhpArray) {
    assert_eq!(handler(options).class(), CurlMultiHandler::CLASS);
}

#[rstest]
#[case::handler_prefer(transport_sharing::HANDLER_PREFER)]
#[case::persistent_prefer(transport_sharing::PERSISTENT_PREFER)]
fn test_preferred_transport_sharing_can_be_used_with_custom_factory(#[case] mode: &str) {
    assert_accepted(&with_custom_factory("transport_sharing", mode.into()));
}

#[rstest]
#[case::handler_require(transport_sharing::HANDLER_REQUIRE)]
#[case::persistent_require(transport_sharing::PERSISTENT_REQUIRE)]
fn test_required_transport_sharing_cannot_be_used_with_custom_factory(#[case] mode: &str) {
    let options = with_custom_factory("transport_sharing", mode.into());
    expect_thrown(
        CurlMultiHandler::new(&options),
        "InvalidArgumentException",
        "handle_factory",
    );
}

#[test]
fn test_disabled_transport_sharing_can_be_used_with_custom_factory() {
    let none = Value::from(transport_sharing::NONE);
    assert_accepted(&with_custom_factory("transport_sharing", none));
}

#[test]
fn test_max_idle_handles_cannot_be_used_with_custom_factory() {
    assert_rejected(
        &with_custom_factory("max_idle_handles", Value::Int(51)),
        &[
            "The \"max_idle_handles\" CurlMultiHandler option cannot be combined with a custom \
           \"handle_factory\". Configure idle handle retention on the factory instead.",
        ],
    );
}

#[test]
fn test_null_max_idle_handles_can_be_used_with_custom_factory() {
    assert_accepted(&with_custom_factory("max_idle_handles", Value::Null));
}

#[test]
fn test_close_releases_share_handle_state() {
    let handler = handler(&sharing(transport_sharing::HANDLER_PREFER));
    assert!(handler.state().share.is_some());
    handler.close().unwrap();
    assert!(handler.state().share.is_none());
}
