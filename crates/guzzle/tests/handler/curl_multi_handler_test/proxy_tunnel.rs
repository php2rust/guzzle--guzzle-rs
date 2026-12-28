//! Which transfers may use the proxy tunnels of others.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlMultiHandlerTest.php

use std::sync::Arc;

use guzzle_promises::promise::Promise;
use php2rs_compatibility_tools::curl::constants::{
    CURLMOPT_MAX_HOST_CONNECTIONS, CURLMOPT_MAX_TOTAL_CONNECTIONS, CURLOPT_FORBID_REUSE,
    CURLOPT_FRESH_CONNECT,
};
use php2rs_compatibility_tools::curl::{CurlMultiHandle, curl_init};
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::handler::curl_factory::FactoryObject;
use php2rs_guzzle_guzzle::handler::curl_multi_handler::{Entry, Token};
use php2rs_guzzle_guzzle::handler::easy_handle::{EasyHandle, EasyRef};
use rstest::rstest;

use super::{
    Handler, INVALID_ARGUMENT, REQUEST_EXCEPTION, assert_no_requests, change_capture, curl,
    curl_multi, default_handler, delay, handler, has_multi_handle,
};
use crate::handler::recording::{Events, recording_factory};
use crate::support::{arr, expect_thrown, get, strings, thrown_message};

/// `self::easyWithSignature($signature)`.
fn easy_with_signature(signature: Option<&str>) -> EasyRef {
    let mut easy = EasyHandle::new(get("https://example.com"));
    easy.handle = Some(curl_init(None).unwrap());
    easy.proxy_tunnel_signature = signature.map(Into::into);
    EasyRef::new(easy)
}

/// `(int) $easy->handle`.
fn id(easy: &EasyRef) -> i64 {
    easy.lock().handle().unwrap().id()
}

/// `['easy' => $easy, 'deferred' => new P\Promise()]`.
fn entry(easy: &EasyRef) -> Entry {
    Entry {
        easy: easy.clone(),
        deferred: Promise::pending(),
        token: Token::new(),
        attached: false,
    }
}

/// `setMultiProperty($handler, 'proxyTunnelOwner', 'sig-a')`, and then
/// `initMultiHandle($handler)`.
#[track_caller]
fn own(handler: &Handler) -> CurlMultiHandle {
    handler.state().tunnel_owner = Some("sig-a".into());
    handler.multi_handle().unwrap()
}

/// `setMultiProperty($handler, 'handles', [0 => ['busy']])`: its token.
fn make_busy(handler: &Handler) -> Token {
    let entry = entry(&easy_with_signature(None));
    let token = entry.token;
    handler.state().handles.insert(0, entry);
    token
}

/// Sets `activeProxyTunnelHandles`, and with it the signatures.
fn activate(handler: &Handler, tunnels: &[(i64, &str)]) {
    let tunnels = tunnels
        .iter()
        .map(|&(id, signature)| (id, signature.into()));
    handler.state().active_tunnels = tunnels.collect();
}

#[track_caller]
fn assert_owner(handler: &Handler, expected: &str) {
    let owner = handler.state().tunnel_owner.clone().unwrap();
    assert_eq!(owner.to_string(), expected);
}

/// `activeProxyTunnelSignatures`, each as often as its count says.
#[track_caller]
fn assert_active(handler: &Handler, expected: &[&str]) {
    let active: Vec<_> = handler
        .state()
        .active_tunnels
        .values()
        .map(ToString::to_string)
        .collect();
    assert_eq!(active, expected);
}

#[track_caller]
fn assert_same_multi_handle(handler: &Handler, expected: &CurlMultiHandle) {
    assert_eq!(handler.state().multi_handle.as_ref(), Some(expected));
}

/// The transfer has got a connection of its own.
#[track_caller]
fn assert_isolated() {
    for option in [CURLOPT_FRESH_CONNECT, CURLOPT_FORBID_REUSE] {
        assert!(matches!(curl(option), Some(Value::Bool(true))), "{option}");
    }
}

#[track_caller]
fn assert_not_isolated() {
    assert!(curl(CURLOPT_FRESH_CONNECT).is_none());
}

#[test]
fn test_first_proxy_tunnel_owner_latches_without_recreating_multi_handle() {
    let handler = default_handler();
    let multi = handler.multi_handle().unwrap();
    let easy = easy_with_signature(Some("sig-a"));
    handler.apply_proxy_tunnel_ownership(&easy).unwrap();
    assert_owner(&handler, "sig-a");
    assert_same_multi_handle(&handler, &multi);
}

#[test]
fn test_idle_proxy_tunnel_owner_change_recreates_multi_handle() {
    let handler = default_handler();
    own(&handler);
    handler.state().active = 1;
    let easy = easy_with_signature(Some("sig-b"));
    handler.apply_proxy_tunnel_ownership(&easy).unwrap();
    assert_owner(&handler, "sig-b");
    assert_eq!(handler.state().active, 0);
    assert!(!has_multi_handle(&handler));
}

#[test]
fn test_connection_caps_are_reapplied_after_idle_proxy_tunnel_owner_handover() {
    let options = [("max_host_connections", 2), ("max_total_connections", 5)];
    let handler = handler(&arr(options.map(|(name, value)| (name, Value::Int(value)))));
    own(&handler);
    assert!(matches!(
        curl_multi(CURLMOPT_MAX_HOST_CONNECTIONS),
        Some(Value::Int(2))
    ));

    change_capture(|capture| capture.multi_options = PhpArray::new());
    let easy = easy_with_signature(Some("sig-b"));
    handler.apply_proxy_tunnel_ownership(&easy).unwrap();
    assert!(!has_multi_handle(&handler));

    handler.multi_handle().unwrap();
    assert!(matches!(
        curl_multi(CURLMOPT_MAX_HOST_CONNECTIONS),
        Some(Value::Int(2))
    ));
    assert!(matches!(
        curl_multi(CURLMOPT_MAX_TOTAL_CONNECTIONS),
        Some(Value::Int(5))
    ));
}

#[test]
fn test_fails_closed_when_connection_cap_cannot_be_reapplied_after_proxy_tunnel_handover() {
    let handler = handler(&arr([("max_host_connections", Value::Int(2))]));
    own(&handler);
    let easy = easy_with_signature(Some("sig-b"));
    handler.apply_proxy_tunnel_ownership(&easy).unwrap();
    change_capture(|capture| capture.multi_setopt_fail = Some(CURLMOPT_MAX_HOST_CONNECTIONS));
    let message = "Unable to apply the cURL multi option CURLMOPT_MAX_HOST_CONNECTIONS";
    let thrown = expect_thrown(handler.multi_handle(), INVALID_ARGUMENT, message);
    let message = thrown_message(&thrown);
    assert!(
        message.contains("rejected by the runtime libcurl"),
        "{message}"
    );
    assert!(!has_multi_handle(&handler));
}

#[test]
fn test_busy_proxy_tunnel_owner_change_isolates_the_transfer() {
    let handler = default_handler();
    let multi = own(&handler);
    make_busy(&handler);
    let easy = easy_with_signature(Some("sig-b"));
    handler.apply_proxy_tunnel_ownership(&easy).unwrap();
    assert_isolated();
    assert_owner(&handler, "sig-a");
    assert_same_multi_handle(&handler, &multi);
}

/// `new CurlMultiHandler(['handle_factory' => recordingHandleFactory()])`.
fn recording_handler(events: &Events) -> Handler {
    let factory = FactoryObject::value(Arc::new(recording_factory(events)));
    handler(&arr([("handle_factory", factory)]))
}

/// A request through a proxy fails, as `option` cannot be set.
#[track_caller]
fn assert_isolation_fails(handler: &Handler, option: i64, name: &str) {
    change_capture(|capture| capture.setopt_fail = Some(option));
    let options = strings(&[("proxy", "http://user:pass@proxy.example.com:8080")]);
    let result = handler.invoke(&get("https://example.com"), &options);
    let message = format!(
        "Unable to apply the {name} cURL option required to isolate the transfer from foreign \
         proxy tunnel connections"
    );
    expect_thrown(result, REQUEST_EXCEPTION, &message);
    change_capture(|capture| capture.setopt_fail = None);
}

#[rstest]
#[case::fresh_connect(CURLOPT_FRESH_CONNECT, "CURLOPT_FRESH_CONNECT")]
#[case::forbid_reuse(CURLOPT_FORBID_REUSE, "CURLOPT_FORBID_REUSE")]
fn test_isolation_option_failure_fails_closed_and_releases_the_transfer(
    #[case] option: i64,
    #[case] name: &str,
) {
    let events = Events::default();
    let handler = recording_handler(&events);
    let multi = own(&handler);
    let busy = make_busy(&handler);
    assert_isolation_fails(&handler, option, name);
    events.assert(&["release"]);
    let tokens: Vec<_> = {
        let state = handler.state();
        state
            .handles
            .iter()
            .map(|(id, entry)| (*id, entry.token))
            .collect()
    };
    assert_eq!(tokens, [(0, busy)]);
    assert_active(&handler, &[]);
    assert_owner(&handler, "sig-a");
    assert_same_multi_handle(&handler, &multi);
}

#[test]
fn test_attach_time_isolation_failure_rolls_back_the_pending_request() {
    let events = Events::default();
    let handler = recording_handler(&events);
    handler.multi_handle().unwrap();
    activate(&handler, &[(7, "sig-b")]);
    assert_isolation_fails(&handler, CURLOPT_FRESH_CONNECT, "CURLOPT_FRESH_CONNECT");
    // The handle is disposed of, not given back
    events.assert(&[]);
    assert_no_requests(&handler);
    assert_active(&handler, &["sig-b"]);
    assert!(handler.state().active_tunnels.contains_key(&7));
}

#[test]
fn test_processing_messages_guard_prevents_multi_recreation() {
    let handler = default_handler();
    let multi = own(&handler);
    handler.state().message_depth = 1;
    let easy = easy_with_signature(Some("sig-b"));
    handler.apply_proxy_tunnel_ownership(&easy).unwrap();
    assert_same_multi_handle(&handler, &multi);
    assert_isolated();
}

#[test]
fn test_null_signature_never_disturbs_proxy_tunnel_ownership() {
    let handler = default_handler();
    let multi = own(&handler);
    let easy = easy_with_signature(None);
    handler.apply_proxy_tunnel_ownership(&easy).unwrap();
    assert_owner(&handler, "sig-a");
    assert_same_multi_handle(&handler, &multi);
    assert_not_isolated();
}

#[test]
fn test_active_foreign_proxy_tunnel_forces_owner_transfer_isolation() {
    let handler = default_handler();
    handler.state().tunnel_owner = Some("sig-a".into());
    activate(&handler, &[(1, "sig-a"), (2, "sig-b")]);
    let easy = easy_with_signature(Some("sig-a"));
    handler
        .isolate_from_foreign_active_proxy_tunnel(&easy)
        .unwrap();
    assert_isolated();
    assert_owner(&handler, "sig-a");
}

#[test]
fn test_owner_matching_transfer_is_not_isolated_when_no_foreign_signature_is_active() {
    let handler = default_handler();
    activate(&handler, &[(1, "sig-a")]);
    let easy = easy_with_signature(Some("sig-a"));
    handler
        .isolate_from_foreign_active_proxy_tunnel(&easy)
        .unwrap();
    assert_not_isolated();
}

#[test]
fn test_foreign_transfer_is_isolated_when_owner_is_active() {
    let handler = default_handler();
    activate(&handler, &[(1, "sig-a")]);
    let easy = easy_with_signature(Some("sig-b"));
    handler
        .isolate_from_foreign_active_proxy_tunnel(&easy)
        .unwrap();
    assert_isolated();
}

#[test]
fn test_active_proxy_tunnel_signature_counts_are_reference_counted() {
    let handler = default_handler();
    let [first, second] = [(); 2].map(|()| easy_with_signature(Some("sig-b")));
    for easy in [&first, &second] {
        handler.mark_proxy_tunnel_active(id(easy), easy);
    }
    assert_active(&handler, &["sig-b", "sig-b"]);
    handler.unmark_proxy_tunnel_active(id(&first));
    assert_active(&handler, &["sig-b"]);
    handler.unmark_proxy_tunnel_active(id(&second));
    assert_active(&handler, &[]);
}

#[test]
fn test_delayed_transfer_is_not_active_until_added_to_multi_handle() {
    let handler = default_handler();
    let easy = easy_with_signature(Some("sig-a"));
    easy.lock().options = delay(10_000);
    handler.add_request(entry(&easy)).unwrap();
    assert_active(&handler, &[]);
    handler.add_handle_to_multi(id(&easy), &easy).unwrap();
    assert_active(&handler, &["sig-a"]);
}

#[test]
fn test_deferred_cancel_does_not_double_decrement_active_signature() {
    let handler = default_handler();
    let easy = easy_with_signature(Some("sig-a"));
    handler.mark_proxy_tunnel_active(id(&easy), &easy);
    assert_active(&handler, &["sig-a"]);
    handler.unmark_proxy_tunnel_active(id(&easy));
    handler.unmark_proxy_tunnel_active(id(&easy));
    assert_active(&handler, &[]);
}

#[test]
fn test_close_clears_active_proxy_tunnel_state() {
    let handler = default_handler();
    let easy = easy_with_signature(Some("sig-a"));
    handler.mark_proxy_tunnel_active(id(&easy), &easy);
    assert_active(&handler, &["sig-a"]);
    handler.close().unwrap();
    assert_active(&handler, &[]);
}

#[test]
fn test_completion_unmarks_before_finish_can_reenter() {
    let handler = default_handler();
    handler.multi_handle().unwrap();
    let easy = easy_with_signature(Some("sig-a"));
    handler.mark_proxy_tunnel_active(id(&easy), &easy);
    assert_active(&handler, &["sig-a"]);
    assert!(handler.state().active_tunnels.contains_key(&id(&easy)));
    let handle = easy.lock().handle().unwrap().clone();
    handler
        .remove_handle_from_multi(id(&easy), &handle)
        .unwrap();
    assert_active(&handler, &[]);
}

#[test]
fn test_no_delay_add_request_isolates_and_marks_through_the_wrapper() {
    let handler = default_handler();
    handler.state().tunnel_owner = Some("sig-a".into());
    activate(&handler, &[(-1, "sig-b")]);
    let easy = easy_with_signature(Some("sig-a"));
    handler.add_request(entry(&easy)).unwrap();
    assert_isolated();
    assert_active(&handler, &["sig-b", "sig-a"]);

    change_capture(|capture| capture.options = PhpArray::new());
    let unsigned = easy_with_signature(None);
    handler.add_request(entry(&unsigned)).unwrap();
    assert_not_isolated();
    assert!(!handler.state().active_tunnels.contains_key(&id(&unsigned)));
}

#[test]
fn test_null_signature_never_enters_active_maps() {
    let handler = default_handler();
    let easy = easy_with_signature(None);
    activate(&handler, &[(1, "sig-b")]);
    handler
        .isolate_from_foreign_active_proxy_tunnel(&easy)
        .unwrap();
    assert_not_isolated();
    activate(&handler, &[]);
    handler.mark_proxy_tunnel_active(id(&easy), &easy);
    assert_active(&handler, &[]);
}
