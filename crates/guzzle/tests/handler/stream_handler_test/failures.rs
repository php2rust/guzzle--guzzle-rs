//! The tests of StreamHandlerTest.php on `on_headers` and on sinks and
//! response bodies that fail.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::utils::{stream_for, stream_to_value};
use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Thrown, Value};
use php2rs_guzzle_guzzle::exception::{
    NETWORK_EXCEPTION_INTERFACE, RESPONSE_EXCEPTION, RESPONSE_TIMEOUT_EXCEPTION,
    RESPONSE_TRANSFER_EXCEPTION, instance_of,
};
use php2rs_guzzle_guzzle::php::{as_request, as_response, callable, from_thrown, to_thrown};
use php2rs_guzzle_guzzle::transfer_stats::as_transfer_stats;
use psr_http_message::{MessageInterface as _, ResponseInterface as _, Stream};

use super::{
    REQUEST_EXCEPTION, create_response_of, default_handler, new_response, queue_res, request, run,
    serve, url,
};
use crate::server::Server;
use crate::support::{
    Calls, arr, expect_thrown, same_object, same_request, same_response, throwable, thrown_message,
    transfer_exception,
};

/// A server with `new Response(200, ['X-Foo' => 'bar'], 'abc 123')`.
fn serve_abc() -> Server {
    serve(&[new_response(200, &[("X-Foo", "bar")], "abc 123")])
}

/// `Psr7\Utils::streamFor($data)`.
fn stream_for_text(data: &str) -> Stream {
    stream_for(data.into(), &PhpArray::new()).unwrap()
}

/// A callable that throws `exception`.
fn throwing(exception: &Value) -> Value {
    let exception = exception.clone();
    callable(move |_| Err(exception.clone()))
}

/// The exception of a failed transfer, and its `on_stats` calls.
struct Failure {
    e: Value,
    stats: Calls,
}

/// A transfer whose `on_headers` throws a `$class('test')`.
fn on_headers_failure(class: &str) -> Failure {
    let server = serve_abc();
    let request = request("GET", &url(&server), &[]);
    let stats = Calls::new();
    let options = arr([
        ("on_headers", throwing(&throwable(class, "test"))),
        ("on_stats", stats.returning(Value::Null)),
    ]);
    let result = run(&default_handler(), &request, &options);
    Failure {
        e: expect_thrown(result, REQUEST_EXCEPTION, ""),
        stats,
    }
}

const ON_HEADERS: &str = "An error was encountered during the on_headers event";

#[test]
fn test_rejects_promise_when_on_headers_fails() {
    let Failure { e, .. } = on_headers_failure("Exception");
    assert!(thrown_message(&e).contains(ON_HEADERS));
}

#[test]
fn test_rejects_promise_when_on_headers_throws_throwable() {
    let Failure { e, .. } = on_headers_failure("Error");
    assert!(thrown_message(&e).contains(ON_HEADERS));
    assert!(instance_of(
        transfer_exception(&e).get_previous().unwrap(),
        "Error"
    ));
    assert!(!instance_of(&e, RESPONSE_TRANSFER_EXCEPTION));
    assert!(!instance_of(&e, NETWORK_EXCEPTION_INTERFACE));
}

/// `$gotStats`, the only call of `on_stats`.
#[track_caller]
fn only_stats(stats: &Calls) -> Value {
    assert_eq!(stats.count(), 1);
    stats.argument(0, 0)
}

#[test]
fn test_invokes_on_stats_when_on_headers_fails() {
    let Failure { e, stats } = on_headers_failure("RuntimeException");
    assert!(thrown_message(&e).contains(ON_HEADERS));
    assert!(!instance_of(&e, RESPONSE_TRANSFER_EXCEPTION));
    assert!(!instance_of(&e, NETWORK_EXCEPTION_INTERFACE));
    let got_stats = only_stats(&stats);
    let got_stats = as_transfer_stats(&got_stats).unwrap();
    assert!(got_stats.has_response());
    assert_eq!(got_stats.get_response().unwrap().get_status_code(), 200);
    assert!(same_object(&e, Some(got_stats.get_handler_error_data())));
}

#[test]
fn test_successfully_calls_on_headers_before_writing_to_sink() {
    let server = serve_abc();
    let req = request("GET", &url(&server), &[]);
    let got = Arc::new(AtomicBool::new(false));
    let got_request = Calls::new();

    let stream = stream_for_text("");
    let (inner, seen) = (Arc::clone(&stream), Arc::clone(&got));
    let stream: Stream = FnStream::decorate(
        &stream,
        FnMethods::new().write(move |data| {
            assert!(seen.load(Ordering::SeqCst));
            inner.write(data)
        }),
    );

    let set = Arc::clone(&got);
    let on_headers = got_request.closure(move |arguments| {
        set.store(true, Ordering::SeqCst);
        let res = as_response(&arguments[0]).unwrap();
        assert_eq!(res.get_header_line(b"X-Foo"), "bar");
        Ok(Value::Null)
    });
    let options = arr([
        ("sink", stream_to_value(stream)),
        ("on_headers", on_headers),
    ]);
    let response = run(&default_handler(), &req, &options).unwrap();

    let got_request = got_request.argument(0, 1);
    assert!(same_request(&req, as_request(&got_request).unwrap()));
    let response = as_response(&response).unwrap();
    assert_eq!(response.get_status_code(), 200);
    assert_eq!(response.get_header_line(b"X-Foo"), "bar");
    assert_eq!(response.get_body().to_php_string().unwrap(), "abc 123");
}

/// A sink whose `write()` does `write`.
fn sink_writing(write: impl Fn(&[u8]) -> Result<i64, Thrown> + Send + Sync + 'static) -> Stream {
    FnStream::decorate(&stream_for_text(""), FnMethods::new().write(write))
}

/// A sink whose `write()` throws `previous`.
fn sink_throwing(previous: &Value) -> Stream {
    let previous = previous.clone();
    sink_writing(move |_| Err(to_thrown(&previous)))
}

/// Sends a GET with `sink` to a server with `queueRes()`, and gives its
/// request, the exception and the `on_stats` calls.
fn send_to_sink(sink: Stream) -> (Request, Value, Calls) {
    let server = queue_res();
    let request = request("GET", &url(&server), &[]);
    let stats = Calls::new();
    let options = arr([
        ("sink", stream_to_value(sink)),
        ("on_stats", stats.returning(Value::Null)),
    ]);
    let result = run(&default_handler(), &request, &options);
    (
        request,
        expect_thrown(result, RESPONSE_EXCEPTION, ""),
        stats,
    )
}

/// `assertSame($exception->getResponse(), $stats->getResponse())` and
/// `assertSame($exception, $stats->getHandlerErrorData())`.
#[track_caller]
fn assert_stats_of(e: &Value, stats: &Calls) {
    let stats = only_stats(stats);
    let stats = as_transfer_stats(&stats).unwrap();
    assert!(stats.has_response());
    let response = transfer_exception(e).get_response();
    assert!(same_response(response.unwrap(), stats.get_response()));
    assert!(same_object(e, Some(stats.get_handler_error_data())));
}

/// `$e->getRequest()` is `$request` and `$e->getResponse()` a 200.
#[track_caller]
fn assert_request_and_response(e: &Value, request: &Request) {
    let exception = transfer_exception(e);
    assert!(same_request(request, exception.get_request()));
    assert_eq!(exception.get_response().unwrap().get_status_code(), 200);
}

#[test]
fn test_throws_response_exception_when_sink_write_times_out() {
    let previous = throwable(
        "GuzzleHttp\\Psr7\\Exception\\TimeoutException",
        "Unable to write to stream: timed out",
    );
    let write_called = Arc::new(AtomicBool::new(false));
    let (called, thrown) = (Arc::clone(&write_called), previous.clone());
    let sink = sink_writing(move |_| {
        called.store(true, Ordering::SeqCst);
        Err(to_thrown(&thrown))
    });

    let (request, e, stats) = send_to_sink(sink);
    assert_request_and_response(&e, &request);
    assert_eq!(
        thrown_message(&e),
        "Timed out while writing the response body"
    );
    assert!(same_object(
        &previous,
        transfer_exception(&e).get_previous()
    ));
    assert!(!instance_of(&e, RESPONSE_TIMEOUT_EXCEPTION));
    assert!(!instance_of(&e, RESPONSE_TRANSFER_EXCEPTION));
    assert!(!instance_of(&e, NETWORK_EXCEPTION_INTERFACE));

    assert!(write_called.load(Ordering::SeqCst));
    assert_stats_of(&e, &stats);
}

#[test]
fn test_throws_response_exception_when_sink_write_fails() {
    let message = PhpString::from(&b"sink \x1B\xFF failed"[..]);
    let previous = from_thrown(Thrown::new("Exception", message.clone(), 0));

    let (request, e, stats) = send_to_sink(sink_throwing(&previous));
    assert_eq!(to_thrown(&e).message, message);
    assert!(!instance_of(&e, RESPONSE_TRANSFER_EXCEPTION));
    assert!(!instance_of(&e, NETWORK_EXCEPTION_INTERFACE));
    assert_request_and_response(&e, &request);
    assert!(same_object(
        &previous,
        transfer_exception(&e).get_previous()
    ));

    assert_stats_of(&e, &stats);
}

#[test]
fn test_sink_write_error_propagates() {
    let server = queue_res();
    let request = request("GET", &url(&server), &[]);
    let previous = throwable("Error", "sink bug");

    let options = arr([("sink", stream_to_value(sink_throwing(&previous)))]);
    let e = run(&default_handler(), &request, &options).unwrap_err();
    assert!(same_object(&previous, Some(&e)));
}

/// A source of "abc" whose `read()` throws `previous`.
fn source_reading_throws(previous: &Value) -> Stream {
    let previous = previous.clone();
    FnStream::decorate(
        &stream_for_text("abc"),
        FnMethods::new().read(move |_| Err(to_thrown(&previous))),
    )
}

const OK_3: [&str; 2] = ["HTTP/1.1 200 OK", "Content-Length: 3"];

/// `new Request('GET', Server::$url)`, for a test that never sends it.
fn unsent_request() -> Request {
    request("GET", "http://127.0.0.1:8126/", &[])
}

#[test]
fn test_throws_response_transfer_exception_when_response_body_read_fails() {
    let request = unsent_request();
    let previous = throwable("Exception", "SSL: Connection reset by peer");
    let stats = Calls::new();
    let source = source_reading_throws(&previous);

    let options = arr([("on_stats", stats.returning(Value::Null))]);
    let result = create_response_of(&request, &options, source, &OK_3);

    let e = expect_thrown(result, RESPONSE_TRANSFER_EXCEPTION, "");
    assert_request_and_response(&e, &request);
    assert!(same_object(
        &previous,
        transfer_exception(&e).get_previous()
    ));
    assert!(!instance_of(&e, NETWORK_EXCEPTION_INTERFACE));
    assert_stats_of(&e, &stats);
}

#[test]
fn test_response_body_read_error_propagates() {
    let request = unsent_request();
    let previous = throwable("Error", "source bug");
    let source = source_reading_throws(&previous);

    let e = create_response_of(&request, &PhpArray::new(), source, &OK_3).unwrap_err();
    assert!(same_object(&previous, Some(&e)));
}

#[test]
fn test_keeps_sink_write_failure_as_response_exception_when_underlying_sink_reports_timed_out() {
    let previous = throwable("RuntimeException", "sink failed");
    let underlying = stream_for_text("");
    let (thrown, inner) = (previous.clone(), Arc::clone(&underlying));
    let sink: Stream = FnStream::decorate(
        &underlying,
        FnMethods::new()
            .write(move |_| Err(to_thrown(&thrown)))
            .get_metadata(move |key| {
                if key == Some(b"timed_out".as_slice()) {
                    return Ok(Value::Bool(true));
                }
                Ok(inner.get_metadata(key))
            }),
    );

    let (request, e, _) = send_to_sink(sink);
    assert_request_and_response(&e, &request);
    assert_eq!(thrown_message(&e), "sink failed");
    assert!(same_object(
        &previous,
        transfer_exception(&e).get_previous()
    ));
    assert!(!instance_of(&e, RESPONSE_TIMEOUT_EXCEPTION));
    assert!(!instance_of(&e, RESPONSE_TRANSFER_EXCEPTION));
    assert!(!instance_of(&e, NETWORK_EXCEPTION_INTERFACE));
}

#[test]
fn test_throws_response_exception_when_sink_write_returns_zero() {
    let (request, e, _) = send_to_sink(sink_writing(|_| Ok(0)));
    assert_request_and_response(&e, &request);
    assert_eq!(thrown_message(&e), "Unable to write to stream");
    assert!(!instance_of(&e, RESPONSE_TIMEOUT_EXCEPTION));
    assert!(!instance_of(&e, RESPONSE_TRANSFER_EXCEPTION));
    assert!(!instance_of(&e, NETWORK_EXCEPTION_INTERFACE));
}

#[test]
fn test_uses_fallback_message_when_response_body_read_fails_with_empty_message() {
    let request = unsent_request();
    let previous = throwable("RuntimeException", "");
    let source = source_reading_throws(&previous);

    let result = create_response_of(&request, &PhpArray::new(), source, &OK_3);
    let e = expect_thrown(result, RESPONSE_TRANSFER_EXCEPTION, "");
    assert_request_and_response(&e, &request);
    assert_eq!(
        thrown_message(&e),
        "Failed while transferring the response body"
    );
    assert!(same_object(
        &previous,
        transfer_exception(&e).get_previous()
    ));
}

#[test]
fn test_uses_fallback_message_when_sink_write_fails_with_empty_message() {
    let previous = throwable("RuntimeException", "");

    let (_, e, _) = send_to_sink(sink_throwing(&previous));
    assert_eq!(thrown_message(&e), "Failed to write the response body");
    assert!(same_object(
        &previous,
        transfer_exception(&e).get_previous()
    ));
    assert!(!instance_of(&e, RESPONSE_TRANSFER_EXCEPTION));
    assert!(!instance_of(&e, RESPONSE_TIMEOUT_EXCEPTION));
}

/// A sink whose `rewind()` throws `previous`.
fn sink_rewind_throwing(previous: &Value) -> Stream {
    let previous = previous.clone();
    FnStream::decorate(
        &stream_for_text(""),
        FnMethods::new().rewind(move || Err(to_thrown(&previous))),
    )
}

#[test]
fn test_surfaces_seekable_sink_rewind_failure_as_response_exception() {
    let previous = throwable("Exception", "rewind failed");

    let (request, e, stats) = send_to_sink(sink_rewind_throwing(&previous));
    assert_request_and_response(&e, &request);
    assert!(same_object(
        &previous,
        transfer_exception(&e).get_previous()
    ));
    assert!(!instance_of(&e, RESPONSE_TRANSFER_EXCEPTION));
    assert!(!instance_of(&e, RESPONSE_TIMEOUT_EXCEPTION));
    assert!(!instance_of(&e, NETWORK_EXCEPTION_INTERFACE));

    assert_stats_of(&e, &stats);
}

#[test]
fn test_seekable_sink_rewind_error_propagates() {
    let server = queue_res();
    let request = request("GET", &url(&server), &[]);
    let previous = throwable("Error", "rewind bug");

    let options = arr([("sink", stream_to_value(sink_rewind_throwing(&previous)))]);
    let e = run(&default_handler(), &request, &options).unwrap_err();
    assert!(same_object(&previous, Some(&e)));
}

#[test]
fn test_non_seekable_sink_succeeds_without_rewind() {
    let server = queue_res();
    let request = request("GET", &url(&server), &[]);
    let underlying = stream_for_text("");
    let stats = Calls::new();
    let rewind_called = Arc::new(AtomicBool::new(false));
    let seek_called = Arc::new(AtomicBool::new(false));
    let (rewound, sought) = (Arc::clone(&rewind_called), Arc::clone(&seek_called));
    let sink: Stream = FnStream::decorate(
        &underlying,
        FnMethods::new()
            .is_seekable(|| Ok(false))
            .rewind(move || {
                rewound.store(true, Ordering::SeqCst);
                Err(Thrown::new(
                    "RuntimeException",
                    "must not rewind a non-seekable sink",
                    0,
                ))
            })
            .seek(move |_, _| {
                sought.store(true, Ordering::SeqCst);
                Err(Thrown::new(
                    "RuntimeException",
                    "must not seek a non-seekable sink",
                    0,
                ))
            }),
    );

    let options = arr([
        ("sink", stream_to_value(Arc::clone(&sink))),
        ("on_stats", stats.returning(Value::Null)),
    ]);
    let response = run(&default_handler(), &request, &options).unwrap();
    let response: &Response = as_response(&response).unwrap();

    assert_eq!(response.get_status_code(), 200);
    assert!(Arc::ptr_eq(&sink, &response.get_body()));
    assert!(!rewind_called.load(Ordering::SeqCst));
    assert!(!seek_called.load(Ordering::SeqCst));
    underlying.rewind().unwrap();
    assert_eq!(underlying.get_contents().unwrap(), "hi there");
    let stats = only_stats(&stats);
    let stats = as_transfer_stats(&stats).unwrap();
    assert!(stats.has_response());
    assert!(same_response(response, stats.get_response()));
    assert_eq!(stats.get_handler_error_data(), &Value::Null);
}

/// A source of "abc" whose first `close()` throws `failure`.
pub fn source_whose_first_close_throws(failure: &Value) -> (Stream, Arc<AtomicBool>) {
    let close_called = Arc::new(AtomicBool::new(false));
    let throw_on_close = AtomicBool::new(true);
    let (called, failure) = (Arc::clone(&close_called), failure.clone());
    let source: Stream = FnStream::decorate(
        &stream_for_text("abc"),
        FnMethods::new().close(move || {
            called.store(true, Ordering::SeqCst);
            if throw_on_close.swap(false, Ordering::SeqCst) {
                return Err(to_thrown(&failure));
            }
            Ok(())
        }),
    );
    (source, close_called)
}

#[test]
fn test_ignores_source_close_failure_after_complete_body() {
    let request = unsent_request();
    let (source, close_called) =
        source_whose_first_close_throws(&throwable("RuntimeException", "close failed"));

    let response = create_response_of(&request, &PhpArray::new(), source, &OK_3).unwrap();
    let response = as_response(&response).unwrap();

    assert_eq!(response.get_status_code(), 200);
    assert_eq!(response.get_body().to_php_string().unwrap(), "abc");
    assert!(close_called.load(Ordering::SeqCst));
}

#[test]
fn test_attempts_source_close_when_sink_rewind_fails() {
    let request = unsent_request();
    let rewind_failure = throwable("RuntimeException", "rewind failed");
    let close_failure = throwable("RuntimeException", "close failed");
    let (source, close_called) = source_whose_first_close_throws(&close_failure);
    let sink = sink_rewind_throwing(&rewind_failure);

    let options = arr([("sink", stream_to_value(sink))]);
    let result = create_response_of(&request, &options, source, &OK_3);
    let e = expect_thrown(result, RESPONSE_EXCEPTION, "");
    let previous = transfer_exception(&e).get_previous();
    assert!(same_object(&rewind_failure, previous));
    assert!(!same_object(&close_failure, previous));
    assert!(!instance_of(&e, RESPONSE_TRANSFER_EXCEPTION));

    assert!(close_called.load(Ordering::SeqCst));
}
