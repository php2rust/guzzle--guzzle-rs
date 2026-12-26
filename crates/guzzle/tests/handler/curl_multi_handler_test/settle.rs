//! How transfers end: in `tick()`, with an exception of a callback, or when
//! libcurl does not take them.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlMultiHandlerTest.php

use std::sync::Arc;

use guzzle_promises::PromiseRef;
use php2rs_compatibility_tools::curl::constants::CURLM_INTERNAL_ERROR;
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::handler::clock;
use php2rs_guzzle_guzzle::handler::curl_factory::FactoryObject;
use php2rs_guzzle_guzzle::php::callable;

use super::{
    Handler, REQUEST_EXCEPTION, URL, assert_no_requests, assert_ok, change_capture,
    default_handler, delay, handler, is_fulfilled, is_pending, is_rejected, only_id, selecting,
    send, send_plain, server, tick_until, tick_until_settled, url,
};
use crate::handler::recording::{Events, recording_factory};
use crate::server::Server;
use crate::support::{arr, expect_thrown, get, same_object, throwable};

const NOT_ADDED: &str = "Unable to add the cURL handle";

/// A request whose `on_stats` throws, and what it throws.
#[track_caller]
pub(super) fn with_failing_stats(handler: &Handler, server: &Server) -> (PromiseRef, Value) {
    let previous = throwable("RuntimeException", "stats failed");
    let thrown = previous.clone();
    let on_stats = callable(move |_| Err(thrown.clone()));
    let options = arr([("on_stats", on_stats)]);
    (send(handler, &url(server), &options), previous)
}

/// `$promise->wait()` throws this very object.
#[track_caller]
fn assert_throws(promise: &PromiseRef, expected: &Value) {
    let thrown = promise.wait(true).unwrap_err();
    assert!(same_object(expected, Some(&thrown)), "{thrown:?}");
}

/// Makes every `curl_multi_add_handle()` fail, or work again.
fn fail_attachments(fails: bool) {
    let result = fails.then_some(CURLM_INTERNAL_ERROR);
    change_capture(|capture| capture.multi_add_handle_result = result);
}

/// The handler throws for a request that libcurl does not take.
#[track_caller]
fn assert_not_added(handler: &Handler) {
    let result = handler.invoke(&get(URL), &PhpArray::new());
    expect_thrown(result, REQUEST_EXCEPTION, NOT_ADDED);
}

#[test]
fn test_delays_concurrently() {
    let server = server(1);
    let handler = default_handler();
    let expected = clock::now() + 0.1;
    assert_ok(&send(&handler, &url(&server), &delay(100)));
    assert!(clock::now() >= expected);
}

#[test]
fn test_manual_tick_rejects_promise_when_finish_throws() {
    let server = server(1);
    let handler = selecting(0);
    let (promise, previous) = with_failing_stats(&handler, &server);
    tick_until_settled(&handler, &promise);
    assert!(is_rejected(&promise));
    assert_throws(&promise, &previous);
    handler.close().unwrap();
}

#[test]
fn test_finish_throw_does_not_affect_sibling_transfers() {
    let server = server(2);
    let handler = selecting(0);
    let (bad, previous) = with_failing_stats(&handler, &server);
    let good = send_plain(&handler, &url(&server));
    tick_until(&handler, || !is_pending(&bad) && !is_pending(&good));
    assert!(is_fulfilled(&good));
    assert_ok(&good);
    assert!(is_rejected(&bad));
    assert_throws(&bad, &previous);
    handler.close().unwrap();
}

#[test]
fn test_releases_handle_when_on_stats_throws_during_tick() {
    let server = server(1);
    let events = Events::default();
    let factory = FactoryObject::value(Arc::new(recording_factory(&events)));
    let options = [
        ("select_timeout", Value::Int(0)),
        ("handle_factory", factory),
    ];
    let handler = handler(&arr(options));
    let previous = throwable("RuntimeException", "stats failed");
    let on_stats = events.throwing("on_stats", &previous);
    let promise = send(&handler, &url(&server), &arr([("on_stats", on_stats)]));
    tick_until_settled(&handler, &promise);
    assert!(is_rejected(&promise));
    events.assert(&["release", "on_stats"]);
    assert_no_requests(&handler);
    handler.close().unwrap();
}

#[test]
fn test_failed_attachment_rolls_back_immediate_request() {
    let handler = default_handler();
    fail_attachments(true);
    assert_not_added(&handler);
    assert_no_requests(&handler);
    assert_eq!(handler.state().active_tunnels.len(), 0);

    fail_attachments(false);
    let server = server(1);
    assert_ok(&send_plain(&handler, &url(&server)));
    handler.close().unwrap();
}

#[test]
fn test_failed_attachment_rejects_escaped_delayed_request() {
    let handler = default_handler();
    let promise = send(&handler, URL, &delay(1));
    let id = only_id(&handler);
    fail_attachments(true);
    handler.state().delays = [(id, clock::now() - 1.0)].into();
    handler.tick().unwrap();
    assert!(is_rejected(&promise));
    assert_no_requests(&handler);
    expect_thrown(promise.wait(true), REQUEST_EXCEPTION, NOT_ADDED);
    handler.close().unwrap();
}

#[test]
fn test_valid_sibling_survives_another_requests_failed_attachment() {
    let server = server(1);
    let handler = default_handler();
    let sibling = send_plain(&handler, &url(&server));
    fail_attachments(true);
    assert_not_added(&handler);
    fail_attachments(false);
    assert_eq!(handler.state().handles.len(), 1);
    assert_ok(&sibling);
    handler.close().unwrap();
}
