//! `close()` in the callbacks of a transfer: it waits until libcurl and the
//! reading of its messages are done.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlMultiHandlerTest.php

use std::time::{Duration, Instant};

use guzzle_promises::PromiseRef;
use php2rs_compatibility_tools::curl::constants::CURLOPT_WRITEFUNCTION;
use php2rs_compatibility_tools::value::Value;
use php2rs_guzzle_guzzle::php::{as_response, callable};
use psr_http_message::MessageInterface as _;

use super::{
    Handler, Slot, are_set, assert_closed, assert_no_requests, assert_ok, assert_unusable, call,
    default_handler, handler, has_multi_handle, is_rejected, large_response, large_server, limited,
    selecting, send, send_delayed, send_plain, server, tick_until, tick_until_settled, url,
};
use crate::server::{Part, Queued, Server};
use crate::support::{arr, list, response, status};

/// A callback that closes the handler once, and the variable it sets.
fn closing(handler: &Handler) -> (Value, Slot<()>) {
    let closed = Slot::new();
    let callback = {
        let (handler, closed) = (handler.clone(), closed.clone());
        call(move || {
            if closed.set_once(()) {
                handler.close().unwrap();
            }
        })
    };
    (callback, closed)
}

/// As [`closing`], after a `tick()`. That must not clear the guard of the
/// outer call, or the handler would close under libcurl.
fn ticking_and_closing(handler: &Handler) -> (Value, Slot<()>) {
    let closed = Slot::new();
    let callback = {
        let (handler, closed) = (handler.clone(), closed.clone());
        call(move || {
            if closed.set_once(()) {
                handler.tick().unwrap();
                handler.close().unwrap();
            }
        })
    };
    (callback, closed)
}

#[test]
fn test_can_close_from_progress_callback() {
    let server = large_server(1, 0);
    let handler = selecting(0);
    let (progress, closed) = closing(&handler);
    let promise = send(&handler, &url(&server), &limited("progress", progress));
    tick_until_settled(&handler, &promise);
    assert!(closed.is_set());
    assert_closed(&promise, &url(&server));
    assert_unusable(&handler);
}

#[test]
fn test_can_close_from_progress_callback_after_nested_tick() {
    let server = large_server(1, 0);
    let handler = selecting(0);
    let (progress, closed) = ticking_and_closing(&handler);
    let promise = send(&handler, &url(&server), &limited("progress", progress));
    tick_until_settled(&handler, &promise);
    assert!(closed.is_set());
    assert_closed(&promise, &url(&server));
}

/// Upstream expects that nothing is printed: without its write callback,
/// libcurl would print the rest of the body. Here the callback must still be
/// there after `close()`.
#[test]
fn test_can_close_from_on_headers_callback_after_nested_tick() {
    let server = large_server(1, 0);
    let handler = selecting(0);
    let kept = Slot::new();
    let on_headers = {
        let (handler, kept) = (handler.clone(), kept.clone());
        call(move || {
            handler.tick().unwrap();
            handler.close().unwrap();
            kept.set(are_set([CURLOPT_WRITEFUNCTION]));
        })
    };
    let promise = send(&handler, &url(&server), &limited("on_headers", on_headers));
    tick_until_settled(&handler, &promise);
    assert_eq!(kept.get(), [true]);
    assert_eq!(are_set([CURLOPT_WRITEFUNCTION]), [false]);
    assert_closed(&promise, &url(&server));
}

/// The response of the transfer is delivered before the handler closes.
#[test]
fn test_can_close_from_on_stats_callback() {
    let server = server(1);
    let handler = selecting(0);
    let (on_stats, closed) = closing(&handler);
    assert_ok(&send(
        &handler,
        &url(&server),
        &limited("on_stats", on_stats),
    ));
    assert!(closed.is_set());
    assert_unusable(&handler);
}

#[test]
fn test_can_close_from_on_stats_callback_after_nested_tick() {
    let server = server(1);
    let handler = selecting(0);
    let (on_stats, closed) = ticking_and_closing(&handler);
    assert_ok(&send(
        &handler,
        &url(&server),
        &limited("on_stats", on_stats),
    ));
    assert!(closed.is_set());
    assert_unusable(&handler);
}

#[test]
fn test_can_close_from_nested_progress_callback_during_on_stats() {
    let server = Server::start();
    server.enqueue(&[response(200), large_response()]);
    let handler = selecting(0);
    let (progress, closed) = closing(&handler);
    let spawned = Slot::<PromiseRef>::new();
    let on_stats = {
        let (handler, closed) = (handler.clone(), closed.clone());
        let (spawned, url) = (spawned.clone(), url(&server));
        call(move || {
            spawned.set(send(&handler, &url, &limited("progress", progress.clone())));
            let start = Instant::now();
            while !closed.is_set() {
                assert!(start.elapsed() < Duration::from_secs(5), "timed out");
                handler.tick().unwrap();
            }
        })
    };
    assert_ok(&send(
        &handler,
        &url(&server),
        &limited("on_stats", on_stats),
    ));
    assert!(closed.is_set());
    assert_closed(&spawned.get(), &url(&server));
}

#[test]
fn test_can_close_from_on_trailers_callback() {
    let server = Server::start();
    let bytes = b"HTTP/1.1 200 OK\r\n\
        Transfer-Encoding: chunked\r\n\
        Trailer: X-Checksum\r\n\
        \r\n\
        3\r\nabc\r\n\
        0\r\n\
        X-Checksum: abc123\r\n\
        \r\n";
    server.queue([Queued::Raw(vec![Part::Bytes(bytes.to_vec())])]);
    let handler = selecting(0);
    let trailers = Slot::new();
    let on_trailers = {
        let (handler, trailers) = (handler.clone(), trailers.clone());
        callable(move |arguments| {
            trailers.set(arguments[0].clone());
            handler.close()?;
            Ok(Value::Null)
        })
    };
    let promise = send(
        &handler,
        &url(&server),
        &limited("on_trailers", on_trailers),
    );
    let answer = promise.wait(true).unwrap();
    assert_eq!(status(&answer), 200);
    let body = as_response(&answer).unwrap().get_body();
    assert_eq!(body.to_php_string().unwrap().to_string(), "abc");
    let expected = Value::Array(arr([("x-checksum", list(&["abc123"]))]));
    assert!(trailers.get().identical(&expected));
    assert_unusable(&handler);
}

#[test]
fn test_close_from_on_stats_callback_rejects_other_in_flight_transfers() {
    let server = server(1);
    let handler = selecting(0);
    let (on_stats, _) = closing(&handler);
    let promise = send(&handler, &url(&server), &limited("on_stats", on_stats));
    let delayed = send_delayed(&handler, &url(&server), 3_600_000);
    tick_until_settled(&handler, &promise);
    assert_ok(&promise);
    assert_closed(&delayed, &url(&server));
}

/// The limit of one connection keeps the second transfer waiting in
/// libcurl.
#[test]
fn test_close_from_on_stats_callback_rejects_attached_sibling_transfer() {
    let server = server(1);
    let options = [("select_timeout", 0), ("max_host_connections", 1)];
    let handler = handler(&arr(options.map(|(name, value)| (name, Value::Int(value)))));
    let (on_stats, _) = closing(&handler);
    let promise = send(&handler, &url(&server), &limited("on_stats", on_stats));
    let sibling = send(&handler, &url(&server), &arr([("timeout", Value::Int(5))]));
    assert_eq!(handler.state().delays.len(), 0);
    assert_eq!(handler.state().handles.len(), 2);
    tick_until_settled(&handler, &promise);
    assert_ok(&promise);
    assert_closed(&sibling, &url(&server));
}

#[test]
fn test_can_close_from_progress_callback_with_delayed_transfer() {
    let server = large_server(1, 0);
    let handler = selecting(0);
    let (progress, closed) = closing(&handler);
    let active = send(&handler, &url(&server), &limited("progress", progress));
    let delayed = send_delayed(&handler, &url(&server), 3_600_000);
    tick_until(&handler, || is_rejected(&active));
    assert!(closed.is_set());
    assert_closed(&active, &url(&server));
    assert_closed(&delayed, &url(&server));
}

#[test]
fn test_close_from_native_callback_rejects_unattached_nested_request() {
    let server = server(1);
    let handler = default_handler();
    let nested = Slot::<PromiseRef>::new();
    let on_headers = {
        let (handler, nested, url) = (handler.clone(), nested.clone(), url(&server));
        call(move || {
            nested.set(send_plain(&handler, &url));
            handler.close().unwrap();
        })
    };
    let options = arr([("on_headers", on_headers)]);
    let outer = send(&handler, &url(&server), &options);
    drop(outer.wait(true));
    assert_closed(&outer, &url(&server));
    assert_no_requests(&handler);
    assert!(!has_multi_handle(&handler));
    assert_closed(&nested.get(), &url(&server));
}
