//! The tests of StreamHandlerTest.php on a `progress` callback that throws.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use guzzle_psr7::utils::copy_to_string;
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::exception::{
    NetworkClass, RESPONSE_EXCEPTION, RESPONSE_TRANSFER_EXCEPTION, TransferException, instance_of,
};
use php2rs_guzzle_guzzle::php::{callable, from_thrown};
use php2rs_guzzle_guzzle::transfer_stats::as_transfer_stats;
use psr_http_message::ResponseInterface as _;
use rstest::rstest;

use super::{
    REQUEST_EXCEPTION, body, default_handler, new_response, queue_res, request, run, send, serve,
    url,
};
use crate::server::Server;
use crate::support::{
    Calls, arr, expect_thrown, get, same_object, same_request, throwable, thrown_message,
    transfer_exception,
};

const FAILED: &str = "An error was encountered during the progress event";

/// `progressExceptionProvider()`.
fn exceptions() -> [Value; 3] {
    let request = get("http://nested.example");
    let class = NetworkClass::Connect;
    let message = "progress failed".to_owned();
    [
        throwable("RuntimeException", "progress failed"),
        throwable("InvalidArgumentException", "progress failed"),
        TransferException::network(class, message, request, None).into_value(),
    ]
}

/// A `progress` callback that throws at once.
fn throwing(exception: &Value) -> Value {
    let exception = exception.clone();
    callable(move |_| Err(exception.clone()))
}

/// `on_headers`, and a `progress` callback that throws after it.
fn throwing_after_headers(exception: &Value) -> [(&'static str, Value); 2] {
    let received = Arc::new(AtomicBool::new(false));
    let (set, exception) = (Arc::clone(&received), exception.clone());
    let on_headers = callable(move |_| {
        set.store(true, Ordering::Relaxed);
        Ok(Value::Null)
    });
    let progress = callable(move |_| {
        if received.load(Ordering::Relaxed) {
            return Err(exception.clone());
        }
        Ok(Value::Null)
    });
    [("on_headers", on_headers), ("progress", progress)]
}

/// A server with `new Response(200, [], str_repeat('a', 65536))`.
fn serve_long_body() -> Server {
    serve(&[new_response(200, &[], &"a".repeat(65536))])
}

/// `$gotStats->getHandlerErrorData()` is the exception.
#[track_caller]
fn assert_stats_of(e: &Value, stats: &Calls) {
    let stats = stats.argument(stats.count() - 1, 0);
    let stats = as_transfer_stats(&stats).unwrap();
    assert!(same_object(e, Some(stats.get_handler_error_data())));
}

#[rstest]
#[case::exception(0)]
#[case::invalid_argument(1)]
#[case::transfer_exception(2)]
fn test_progress_exception_rejects_with_request_exception(#[case] index: usize) {
    let previous = &exceptions()[index];
    let server = queue_res();
    let request = request("GET", &url(&server), &[]);
    let stats = Calls::new();
    let options = arr([
        ("progress", throwing(previous)),
        ("on_stats", stats.returning(Value::Null)),
    ]);
    let result = run(&default_handler(), &request, &options);
    let e = expect_thrown(result, REQUEST_EXCEPTION, "");
    assert_eq!(thrown_message(&e), FAILED);
    assert!(!instance_of(&e, RESPONSE_EXCEPTION));
    let exception = transfer_exception(&e);
    assert!(same_object(previous, exception.get_previous()));
    assert!(same_request(&request, exception.get_request()));
    assert_stats_of(&e, &stats);
}

#[rstest]
#[case::exception(0)]
#[case::invalid_argument(1)]
#[case::transfer_exception(2)]
fn test_progress_exception_rejects_with_response_exception_after_headers(#[case] index: usize) {
    let previous = &exceptions()[index];
    let server = serve_long_body();
    let stats = Calls::new();
    let mut options = arr(throwing_after_headers(previous));
    options.insert("on_stats", stats.returning(Value::Null));
    let request = request("GET", &url(&server), &[]);
    let result = run(&default_handler(), &request, &options);
    let e = expect_thrown(result, RESPONSE_EXCEPTION, "");
    assert_eq!(thrown_message(&e), FAILED);
    assert!(!instance_of(&e, RESPONSE_TRANSFER_EXCEPTION));
    let exception = transfer_exception(&e);
    assert!(same_object(previous, exception.get_previous()));
    assert_eq!(exception.get_response().unwrap().get_status_code(), 200);
    assert_stats_of(&e, &stats);
}

#[test]
fn test_progress_error_propagates() {
    let server = queue_res();
    let previous = throwable("Error", "progress bug");
    let request = request("GET", &url(&server), &[]);
    let options = arr([("progress", throwing(&previous))]);
    let e = default_handler().invoke(&request, &options).err();
    assert!(same_object(&previous, e.as_ref()));
}

#[test]
fn test_progress_exception_rejects_streamed_request() {
    let server = queue_res();
    let previous = throwable("RuntimeException", "progress failed");
    let options = arr([
        ("stream", Value::Bool(true)),
        ("progress", throwing(&previous)),
    ]);
    let request = request("GET", &url(&server), &[]);
    let result = run(&default_handler(), &request, &options);
    let e = expect_thrown(result, REQUEST_EXCEPTION, "");
    assert_eq!(thrown_message(&e), FAILED);
    let exception = transfer_exception(&e);
    assert!(same_object(&previous, exception.get_previous()));
}

#[test]
fn test_progress_exception_fails_streamed_body_read() {
    let server = serve_long_body();
    let thrown = throwable("RuntimeException", "progress failed");
    let mut options: PhpArray = arr(throwing_after_headers(&thrown));
    options.insert("stream", Value::Bool(true));
    let request = request("GET", &url(&server), &[]);
    let response = send(&default_handler(), &request, &options);

    let e = copy_to_string(&*body(&response), -1).unwrap_err();
    assert_eq!(e.class, "RuntimeException");
    assert_eq!(e.message, "Unable to read from stream");
    let previous = from_thrown(*e.previous.unwrap());
    assert!(same_object(&thrown, Some(&previous)));
}
