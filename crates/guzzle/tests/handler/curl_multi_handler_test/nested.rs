//! Requests and ticks inside the callbacks of a transfer.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlMultiHandlerTest.php

use std::sync::Arc;

use guzzle_promises::PromiseRef;
use php2rs_compatibility_tools::curl::constants::CURLM_INTERNAL_ERROR;
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::php::response_value;
use php2rs_guzzle_guzzle::{Client, HandlerStack};

use super::{
    Handler, REQUEST_EXCEPTION, Slot, assert_no_requests, assert_ok, call, change_capture,
    default_handler, is_fulfilled, is_rejected, selecting, send, send_plain, server,
    tick_until_settled, url,
};
use crate::server::Server;
use crate::support::{arr, expect_thrown, get, response, status};

const NOT_ADDED: &str = "Unable to add the cURL handle";

fn on_headers(f: impl Fn() + Send + Sync + 'static) -> PhpArray {
    arr([("on_headers", call(f))])
}

/// Makes every later `curl_multi_add_handle()` fail.
fn fail_attachments() {
    change_capture(|capture| capture.multi_add_handle_result = Some(CURLM_INTERNAL_ERROR));
}

/// Sends a request whose `on_headers` calls `f` with the handler and the
/// URL, and expects its response.
#[track_caller]
fn send_with(
    handler: &Handler,
    server: &Server,
    f: impl Fn(&Handler, &str) + Send + Sync + 'static,
) {
    let (shared, uri) = (handler.clone(), url(server));
    let options = on_headers(move || f(&shared, &uri));
    assert_ok(&send(handler, &url(server), &options));
}

#[test]
fn test_attaches_callback_created_request_after_exec_unwinds() {
    let server = server(2);
    let handler = default_handler();
    let nested = Slot::<(PromiseRef, usize)>::new();
    let created = nested.clone();
    send_with(&handler, &server, move |handler, url| {
        let promise = send_plain(handler, url);
        created.set((promise, handler.state().deferred_adds.len()));
    });
    let (nested, deferred) = nested.get();
    assert_eq!(deferred, 1, "the request waits for libcurl to return");
    assert_ok(&nested);
    assert_no_requests(&handler);
    handler.close().unwrap();
}

#[test]
fn test_failed_deferred_attachment_rejects_callback_created_request() {
    let server = server(1);
    let handler = default_handler();
    let nested = Slot::<PromiseRef>::new();
    let created = nested.clone();
    send_with(&handler, &server, move |handler, url| {
        created.set(send_plain(handler, url));
        // The outer transfer is attached already
        fail_attachments();
    });
    assert!(is_rejected(&nested.get()));
    assert_no_requests(&handler);
    expect_thrown(nested.get().wait(true), REQUEST_EXCEPTION, NOT_ADDED);
    handler.close().unwrap();
}

#[test]
fn test_settled_deferred_add_does_not_strand_siblings() {
    let server = server(1);
    let handler = default_handler();
    let nested = Slot::<[PromiseRef; 2]>::new();
    let created = nested.clone();
    send_with(&handler, &server, move |handler, url| {
        let promises = [(); 2].map(|()| send_plain(handler, url));
        created.set(promises.clone());
        promises[0].resolve(response_value(response(299))).unwrap();
        fail_attachments();
    });
    let [first, second] = nested.get();
    assert!(is_fulfilled(&first));
    assert_eq!(status(&first.wait(true).unwrap()), 299);
    assert!(is_rejected(&second));
    assert_no_requests(&handler);
    expect_thrown(second.wait(true), REQUEST_EXCEPTION, NOT_ADDED);
    handler.close().unwrap();
}

#[test]
fn test_completion_callback_can_drive_and_await_nested_callback_requests() {
    let server = server(3);
    let handler = selecting(0);
    let (inner, nested) = (Slot::<PromiseRef>::new(), Slot::<PromiseRef>::new());
    let on_stats = {
        let (handler, inner, nested) = (handler.clone(), inner.clone(), nested.clone());
        let url = url(&server);
        call(move || {
            let options = {
                let (handler, nested, url) = (handler.clone(), nested.clone(), url.clone());
                on_headers(move || nested.set(send_plain(&handler, &url)))
            };
            inner.set(send(&handler, &url, &options));
            tick_until_settled(&handler, &inner.get());
            // libcurl has returned, so the request is attached
            assert_eq!(handler.state().deferred_adds.len(), 0);
        })
    };
    assert_ok(&send(
        &handler,
        &url(&server),
        &arr([("on_stats", on_stats)]),
    ));
    assert_ok(&inner.get());
    assert_ok(&nested.get());
    handler.close().unwrap();
}

#[test]
fn test_canceling_callback_created_request_never_attaches_it() {
    let server = server(1);
    let handler = default_handler();
    let nested = Slot::<PromiseRef>::new();
    let created = nested.clone();
    send_with(&handler, &server, move |handler, url| {
        let promise = send_plain(handler, url);
        promise.cancel().unwrap();
        created.set(promise);
    });
    assert!(is_rejected(&nested.get()));
    assert_no_requests(&handler);
    assert_eq!(handler.state().deferred_cancels.len(), 0);
    assert_eq!(handler.state().active_tunnels.len(), 0);
    handler.close().unwrap();
}

#[test]
fn test_nested_synchronous_client_send_fails_with_request_exception() {
    let server = server(1);
    let handler = default_handler();
    let stack = HandlerStack::create(Some(Value::Object(handler.clone()))).unwrap();
    let client = Client::new(arr([("handler", Value::Object(stack))])).unwrap();
    let client = Arc::new(client);
    let failure = Slot::new();
    let options = {
        let (client, failure) = (Arc::<Client>::clone(&client), failure.clone());
        let request = get(&url(&server));
        on_headers(move || failure.set(client.send(&request, PhpArray::new())))
    };
    let answer = client.send(&get(&url(&server)), options).unwrap();
    assert_eq!(status(&answer), 200);
    expect_thrown(failure.get(), REQUEST_EXCEPTION, "inside a cURL callback");
    handler.close().unwrap();
}

#[test]
fn test_reentrant_tick_does_not_execute_native_curl_recursively() {
    let server = server(1);
    let handler = default_handler();
    let depth = Slot::new();
    let seen = depth.clone();
    send_with(&handler, &server, move |handler, _| {
        handler.tick().unwrap();
        seen.set(handler.state().exec_depth);
    });
    assert_eq!(
        depth.get(),
        1,
        "the nested tick leaves the guard of the outer call"
    );
    handler.close().unwrap();
}
