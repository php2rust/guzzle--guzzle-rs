//! `close()` and the destructor.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlMultiHandlerTest.php

use guzzle_promises::utils::queue;
use guzzle_promises::{PromiseRef, callback};
use guzzle_psr7::utils::try_fopen;
use php2rs_compatibility_tools::curl::constants::{
    CURLOPT_PREREQFUNCTION, CURLOPT_PROGRESSFUNCTION, CURLOPT_XFERINFOFUNCTION,
};
use php2rs_compatibility_tools::value::stream::{Resource, fwrite};
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::handler::CurlMultiHandler;
use php2rs_guzzle_guzzle::handler::curl_factory::CurlFactoryInterface as _;
use php2rs_guzzle_guzzle::handler::curl_multi_handler::Phase;

use super::{
    CLOSED, HANDLER_CLOSED, Slot, URL, USE_AFTER_CLOSE, are_set, assert_closed, assert_no_requests,
    assert_unusable, default_handler, has_multi_handle, is_pending, is_rejected, large_server,
    on_download, selecting, send, send_delayed, send_plain, tick_until, url, with_callbacks,
};
use crate::support::{arr, assert_never_unserialized, expect_thrown, get};

const CLOSED_EXCEPTION: &str = "BadMethodCallException";

/// The caller can go on using its sink.
#[track_caller]
fn assert_still_open(sink: &Resource) {
    assert!(sink.is_open());
    assert_eq!(fwrite(sink, b"still open").unwrap(), Some(10));
}

#[test]
fn test_close_rejects_active_transfer() {
    let handler = default_handler();
    let promise = send_plain(&handler, URL);
    handler.close().unwrap();
    assert_closed(&promise, URL);
}

#[test]
fn test_close_rejects_delayed_transfer_without_initializing_multi_handle() {
    let handler = default_handler();
    let promise = send_delayed(&handler, URL, 10_000);
    assert!(!has_multi_handle(&handler));
    handler.close().unwrap();
    assert!(!has_multi_handle(&handler));
    assert!(is_rejected(&promise));
}

#[test]
fn test_close_does_not_run_promise_queue() {
    let handler = default_handler();
    let called = Slot::new();
    let promise = send_plain(&handler, URL);
    let on_rejected = {
        let called = called.clone();
        callback(move |_| {
            called.set(());
            Ok(Value::Null)
        })
    };
    drop(promise.otherwise(on_rejected));
    handler.close().unwrap();
    assert!(is_rejected(&promise));
    assert!(!called.is_set());
    queue().run().unwrap();
    assert!(called.is_set());
}

#[test]
fn test_destructor_does_not_reject_pending_promise() {
    let handler = default_handler();
    let promise = send_delayed(&handler, URL, 10_000);
    handler.destruct();
    assert!(is_pending(&promise));
}

#[test]
fn test_wait_after_destructor_rejects_pending_promise() {
    let handler = default_handler();
    let promise = send_delayed(&handler, URL, 10_000);
    handler.destruct();
    expect_thrown(promise.wait(true), HANDLER_CLOSED, CLOSED);
    assert_closed(&promise, URL);
}

#[test]
fn test_close_prevents_reuse() {
    let handler = default_handler();
    handler.close().unwrap();
    let result = handler.invoke(&get(URL), &PhpArray::new());
    expect_thrown(result, CLOSED_EXCEPTION, USE_AFTER_CLOSE);
}

#[test]
fn test_tick_after_close_throws() {
    let handler = default_handler();
    handler.close().unwrap();
    assert_unusable(&handler);
}

#[test]
fn test_execute_after_close_throws() {
    let handler = default_handler();
    handler.close().unwrap();
    expect_thrown(handler.execute(), CLOSED_EXCEPTION, USE_AFTER_CLOSE);
}

#[test]
fn test_close_is_idempotent() {
    let handler = default_handler();
    handler.close().unwrap();
    handler.close().unwrap();
    assert!(!has_multi_handle(&handler));
}

#[test]
fn test_close_closes_internally_created_factory() {
    let handler = default_handler();
    handler.close().unwrap();
    let factory = handler.own_factory().unwrap();
    let message = "Cannot use the cURL factory after it has been closed.";
    expect_thrown(
        factory.create(&get(URL), &PhpArray::new()),
        CLOSED_EXCEPTION,
        message,
    );
}

#[test]
fn test_close_pending_transfer_leaves_resource_sink_open() {
    let sink = try_fopen(b"php://temp", b"w+").unwrap();
    let handler = default_handler();
    let options = [
        ("delay", Value::Int(10_000)),
        ("sink", Value::Resource(sink.clone())),
    ];
    let promise = send(&handler, URL, &arr(options));
    handler.close().unwrap();
    assert!(is_rejected(&promise));
    assert_still_open(&sink);
}

#[test]
fn test_close_active_transfer_leaves_resource_sink_open() {
    let sink = try_fopen(b"php://temp", b"w+").unwrap();
    let handler = default_handler();
    let options = arr([("sink", Value::Resource(sink.clone()))]);
    let promise = send(&handler, URL, &options);
    handler.close().unwrap();
    assert!(is_rejected(&promise));
    assert_still_open(&sink);
}

#[test]
fn test_close_active_transfer_clears_progress_callbacks() {
    let handler = default_handler();
    let promise = send(&handler, URL, &with_callbacks());
    let callbacks = [CURLOPT_XFERINFOFUNCTION, CURLOPT_PREREQFUNCTION];
    assert_eq!(are_set(callbacks), [true; 2]);
    handler.close().unwrap();
    assert!(is_rejected(&promise));
    assert_eq!(are_set(callbacks), [false; 2]);
    assert_eq!(are_set([CURLOPT_PROGRESSFUNCTION]), [false]);
}

#[test]
fn test_close_from_premature_removal_callback_defers_close() {
    let server = large_server(1, 0);
    let handler = selecting(0);
    let (started, canceling, closed) = (Slot::new(), Slot::new(), Slot::new());
    let options = {
        let (handler, started) = (handler.clone(), started.clone());
        let (canceling, closed) = (canceling.clone(), closed.clone());
        on_download(move || {
            started.set(());
            if canceling.is_set() && closed.set_once(()) {
                handler.close().unwrap();
            }
        })
    };
    let promise = send(&handler, &url(&server), &options);
    tick_until(&handler, || started.is_set());
    canceling.set(());
    promise.cancel().unwrap();

    assert!(closed.is_set());
    assert!(is_rejected(&promise));
    assert_eq!(handler.state().phase, Phase::Closed);
    assert!(!has_multi_handle(&handler));
    assert_no_requests(&handler);
}

#[test]
fn test_close_chained_from_premature_removal_disposes_remaining_transfer() {
    let server = large_server(2, 0);
    let handler = selecting(0);
    let first = Slot::<PromiseRef>::new();
    let (started, closed, removed) = (Slot::new(), Slot::new(), Slot::new());
    // Both transfers must have begun before the first is cancelled
    let second_started = Slot::new();
    let options = {
        let (handler, first, started) = (handler.clone(), first.clone(), started.clone());
        let (closed, second_started) = (closed.clone(), second_started.clone());
        on_download(move || {
            if !second_started.is_set() {
                return;
            }
            if started.set_once(()) {
                first.get().cancel().unwrap();
                return;
            }
            let is_finishing = handler.state().is_finishing;
            if is_finishing && closed.set_once(()) {
                // Moves the other transfer to the deferred cancels that
                // are running
                handler.close().unwrap();
            }
        })
    };
    first.set(send(&handler, &url(&server), &options));
    let options = {
        let (handler, removed) = (handler.clone(), removed.clone());
        on_download(move || {
            second_started.set(());
            let is_finishing = handler.state().is_finishing;
            if is_finishing {
                removed.set(());
            }
        })
    };
    let second = send(&handler, &url(&server), &options);
    tick_until(&handler, || started.is_set());

    assert!(closed.is_set());
    assert!(
        removed.is_set(),
        "the other transfer is taken out before the multi handle closes"
    );
    assert_eq!(handler.state().phase, Phase::Closed);
    assert!(!has_multi_handle(&handler));
    assert!(is_rejected(&second));
}

#[test]
fn test_rejects_native_php_unserialization() {
    assert_never_unserialized(CurlMultiHandler::CLASS);
}
