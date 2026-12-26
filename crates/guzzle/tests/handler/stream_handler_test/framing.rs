//! The tests of StreamHandlerTest.php on the framing of responses:
//! Content-Length, Transfer-Encoding and bodiless statuses.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use guzzle_psr7::Request;
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::utils::stream_to_value;
use php2rs_compatibility_tools::value::stream::stream_context_get_options;
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Thrown, Value};
use php2rs_guzzle_guzzle::exception::{
    NETWORK_EXCEPTION_INTERFACE, RESPONSE_EXCEPTION, RESPONSE_TIMEOUT_EXCEPTION,
    RESPONSE_TRANSFER_EXCEPTION, instance_of,
};
use php2rs_guzzle_guzzle::php::{as_response, callable};
use php2rs_guzzle_guzzle::transfer_stats::as_transfer_stats;
use psr_http_message::{MessageInterface as _, ResponseInterface as _, Stream};
use rstest::rstest;

use super::{
    body, contents, create_response_of, default_handler, request, send, serve_raw, stream_of, url,
};
use crate::support::{
    Calls, arr, expect_thrown, same_object, same_request, same_response, thrown_message,
    transfer_exception,
};

/// `Server::$url`, for a request that is not sent.
const URL: &str = "http://127.0.0.1:8126/";

fn get() -> Request {
    request("GET", URL, &[])
}

/// `createResponse()` that fulfills: its response.
#[track_caller]
fn respond(
    request: &Request,
    options: &PhpArray,
    stream: Stream,
    headers: &[&str],
) -> guzzle_psr7::Response {
    let response = create_response_of(request, options, stream, headers).unwrap();
    as_response(&response).unwrap().clone()
}

/// A flag that a closure sets.
fn flag() -> (Arc<AtomicBool>, Arc<AtomicBool>) {
    let flag = Arc::new(AtomicBool::new(false));
    (Arc::clone(&flag), flag)
}

/// `assertResponseContentLengthPlatformException($e)`.
#[track_caller]
fn assert_response_content_length_platform_exception(e: &Value) {
    assert!(instance_of(e, RESPONSE_EXCEPTION));
    assert!(!instance_of(e, RESPONSE_TRANSFER_EXCEPTION));
    assert_eq!(
        thrown_message(e),
        "Content-Length exceeds the maximum integer size supported on this platform"
    );
    let previous = transfer_exception(e).get_previous().unwrap();
    assert!(instance_of(previous, "OverflowException"));
}

#[test]
fn test_throws_response_transfer_exception_when_content_length_body_is_short() {
    let request = get();
    let stats = Calls::new();

    let headers = ["HTTP/1.1 200 OK", "Content-Length: 3"];

    let options = arr([("on_stats", stats.returning(Value::Null))]);
    let result = create_response_of(&request, &options, stream_of("ab"), &headers);
    let e = expect_thrown(result, RESPONSE_TRANSFER_EXCEPTION, "");
    let exception = transfer_exception(&e);
    assert!(same_request(&request, exception.get_request()));
    assert_eq!(exception.get_response().unwrap().get_status_code(), 200);
    assert_eq!(
        thrown_message(&e),
        "Response body ended before the declared Content-Length was reached"
    );
    assert!(exception.get_previous().is_none());
    assert!(!instance_of(&e, RESPONSE_TIMEOUT_EXCEPTION));
    assert!(!instance_of(&e, NETWORK_EXCEPTION_INTERFACE));

    assert_eq!(stats.count(), 1);
    let stats = stats.argument(0, 0);
    let stats = as_transfer_stats(&stats).unwrap();
    assert!(stats.has_response());
    assert!(same_response(
        exception.get_response().unwrap(),
        stats.get_response()
    ));
    assert!(same_object(&e, Some(stats.get_handler_error_data())));
}

#[test]
fn test_exact_content_length_body_succeeds() {
    let headers = ["HTTP/1.1 200 OK", "Content-Length: 3"];

    let response = respond(&get(), &PhpArray::new(), stream_of("abc"), &headers);

    assert_eq!(response.get_status_code(), 200);
    assert_eq!(contents(&response), "abc");
}

#[test]
fn test_overlong_content_length_body_succeeds_and_stops_at_declared_length() {
    let headers = ["HTTP/1.1 200 OK", "Content-Length: 3"];

    let response = respond(&get(), &PhpArray::new(), stream_of("abcdef"), &headers);

    assert_eq!(response.get_status_code(), 200);
    assert_eq!(contents(&response), "abc");
}

/// `bodilessStatusProvider()`.
#[rstest]
#[case::continue_(100, "Continue")]
#[case::switching_protocols(101, "Switching Protocols")]
#[case::no_content(204, "No Content")]
#[case::not_modified(304, "Not Modified")]
fn test_bodiless_status_with_positive_content_length_succeeds(
    #[case] status: i64,
    #[case] reason: &str,
) {
    let status_line = format!("HTTP/1.1 {status} {reason}");
    let headers = [status_line.as_str(), "Content-Length: 3"];

    let response = respond(&get(), &PhpArray::new(), stream_of(""), &headers);

    assert_eq!(response.get_status_code(), status);
}

#[test]
fn test_short_content_length_body_on205_rejects() {
    let headers = ["HTTP/1.1 205 Reset Content", "Content-Length: 3"];

    let result = create_response_of(&get(), &PhpArray::new(), stream_of("ab"), &headers);
    let e = expect_thrown(result, RESPONSE_TRANSFER_EXCEPTION, "");
    assert_eq!(
        transfer_exception(&e)
            .get_response()
            .unwrap()
            .get_status_code(),
        205
    );
}

#[test]
fn test_exact_content_length_body_on205_succeeds() {
    let headers = ["HTTP/1.1 205 Reset Content", "Content-Length: 3"];

    let response = respond(&get(), &PhpArray::new(), stream_of("abc"), &headers);

    assert_eq!(response.get_status_code(), 205);
}

#[test]
fn test_connect2xx_with_positive_content_length_succeeds() {
    let request = request("CONNECT", URL, &[]);
    let headers = ["HTTP/1.1 200 Connection Established", "Content-Length: 3"];

    let response = respond(&request, &PhpArray::new(), stream_of(""), &headers);

    assert_eq!(response.get_status_code(), 200);
}

#[test]
fn test_leading_zero_content_length_is_enforced() {
    let headers = ["HTTP/1.1 200 OK", "Content-Length: 0003"];

    let result = create_response_of(&get(), &PhpArray::new(), stream_of("ab"), &headers);
    expect_thrown(result, RESPONSE_TRANSFER_EXCEPTION, "");
}

#[test]
fn test_duplicate_identical_content_length_is_enforced() {
    let headers = ["HTTP/1.1 200 OK", "Content-Length: 3", "Content-Length: 3"];

    let result = create_response_of(&get(), &PhpArray::new(), stream_of("ab"), &headers);
    expect_thrown(result, RESPONSE_TRANSFER_EXCEPTION, "");
}

#[test]
fn test_rejects_conflicting_content_length_before_reading_body() {
    let (read, was_read) = flag();
    let source = FnStream::decorate(
        &stream_of("ab"),
        FnMethods::new().read(move |_| {
            read.store(true, Ordering::SeqCst);
            Ok(PhpString::default())
        }),
    );

    let headers = ["HTTP/1.1 200 OK", "Content-Length: 3", "Content-Length: 5"];

    let result = create_response_of(&get(), &PhpArray::new(), source, &headers);
    let e = expect_thrown(result, RESPONSE_TRANSFER_EXCEPTION, "");
    assert_eq!(
        thrown_message(&e),
        "Invalid Content-Length response header: values conflict"
    );
    let exception = transfer_exception(&e);
    assert!(instance_of(
        exception.get_previous().unwrap(),
        "RuntimeException"
    ));
    let lengths = exception
        .get_response()
        .unwrap()
        .get_header(b"Content-Length");
    assert_eq!(lengths, [PhpString::from("3"), PhpString::from("5")]);

    assert!(!was_read.load(Ordering::SeqCst));
}

const OVERFLOW: &str = "99999999999999999999999999";

#[test]
fn test_content_length_above_php_int_max_rejects_non_streamed_response() {
    let length = format!("Content-Length: {OVERFLOW}");
    let headers = ["HTTP/1.1 200 OK", length.as_str()];

    let result = create_response_of(&get(), &PhpArray::new(), stream_of("ab"), &headers);
    let e = expect_thrown(result, RESPONSE_EXCEPTION, "");
    assert_response_content_length_platform_exception(&e);
}

#[test]
fn test_content_length_above_php_int_max_allows_streamed_response() {
    let length = format!("Content-Length: {OVERFLOW}");
    let headers = ["HTTP/1.1 200 OK", length.as_str()];

    let options = arr([("stream", Value::Bool(true))]);
    let response = respond(&get(), &options, stream_of("ab"), &headers);

    assert_eq!(response.get_header_line(b"Content-Length"), OVERFLOW);
    assert_eq!(contents(&response), "ab");
}

/// A source whose `close()` throws, and whether it was called.
fn source_whose_close_throws() -> (Stream, Arc<AtomicBool>) {
    let (closed, close_called) = flag();
    let source: Stream = FnStream::decorate(
        &stream_of("ab"),
        FnMethods::new().close(move || {
            closed.store(true, Ordering::SeqCst);
            Err(Thrown::new("RuntimeException", "close failed", 0))
        }),
    );
    (source, close_called)
}

#[test]
fn test_attempts_source_close_when_content_length_overflows() {
    let (source, close_called) = source_whose_close_throws();

    let length = format!("Content-Length: {OVERFLOW}");
    let headers = ["HTTP/1.1 200 OK", length.as_str()];

    let result = create_response_of(&get(), &PhpArray::new(), source, &headers);
    let e = expect_thrown(result, RESPONSE_EXCEPTION, "");
    assert_response_content_length_platform_exception(&e);

    assert!(close_called.load(Ordering::SeqCst));
}

#[test]
fn test_attempts_source_close_when_content_length_body_is_short() {
    let (source, close_called) = source_whose_close_throws();

    let headers = ["HTTP/1.1 200 OK", "Content-Length: 3"];

    let result = create_response_of(&get(), &PhpArray::new(), source, &headers);
    let e = expect_thrown(result, RESPONSE_TRANSFER_EXCEPTION, "");
    assert_eq!(
        thrown_message(&e),
        "Response body ended before the declared Content-Length was reached"
    );
    assert!(transfer_exception(&e).get_previous().is_none());

    assert!(close_called.load(Ordering::SeqCst));
}

#[test]
fn test_rejects_content_length_with_transfer_encoding_before_callbacks_or_body_reads() {
    let request = get();
    let (read, was_read) = flag();
    let (closed, was_closed) = flag();
    let (written, was_written) = flag();
    let (on_headers, on_headers_called) = flag();
    let stats = Calls::new();
    let source = FnStream::decorate(
        &stream_of("encoded"),
        FnMethods::new()
            .read(move |_| {
                read.store(true, Ordering::SeqCst);
                Ok(PhpString::default())
            })
            .close(move || {
                closed.store(true, Ordering::SeqCst);
                Ok(())
            }),
    );
    let sink: Stream = FnStream::decorate(
        &stream_of(""),
        FnMethods::new().write(move |data| {
            written.store(true, Ordering::SeqCst);
            Ok(data.len().try_into().unwrap())
        }),
    );

    let headers = [
        "HTTP/1.1 200 OK",
        "Content-Encoding: gzip",
        "Transfer-Encoding: chunked",
        "Content-Length: 7",
    ];

    let options = arr([
        ("decode_content", Value::Bool(true)),
        ("sink", stream_to_value(Arc::clone(&sink))),
        (
            "on_headers",
            callable(move |_| {
                on_headers.store(true, Ordering::SeqCst);
                Ok(Value::Null)
            }),
        ),
        ("on_stats", stats.returning(Value::Null)),
    ]);
    let result = create_response_of(&request, &options, source, &headers);
    let e = expect_thrown(result, RESPONSE_TRANSFER_EXCEPTION, "");
    assert_eq!(
        thrown_message(&e),
        "A response must not contain both Content-Length and Transfer-Encoding"
    );
    let response = transfer_exception(&e).get_response().unwrap();
    assert_eq!(response.get_header_line(b"Content-Encoding"), "gzip");
    assert_eq!(response.get_header_line(b"Transfer-Encoding"), "chunked");
    assert_eq!(response.get_header_line(b"Content-Length"), "7");
    assert!(!response.has_header(b"x-encoded-content-encoding"));
    assert_eq!(stats.count(), 1);
    let stats = stats.argument(0, 0);
    let stats = as_transfer_stats(&stats).unwrap();
    assert!(same_object(&e, Some(stats.get_handler_error_data())));
    assert!(same_response(response, stats.get_response()));
    assert!(!Arc::ptr_eq(&sink, &response.get_body()));
    assert!(response.get_body().is_readable());
    assert_eq!(response.get_body().get_contents().unwrap(), "");

    assert!(!was_read.load(Ordering::SeqCst));
    assert!(was_closed.load(Ordering::SeqCst));
    assert!(!was_written.load(Ordering::SeqCst));
    assert!(!on_headers_called.load(Ordering::SeqCst));
}

const CHUNKED: &[u8] =
    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n";

#[test]
fn test_chunked_response_without_content_length_remains_valid() {
    let server = serve_raw(CHUNKED);
    let handler = default_handler();
    let options = arr([("stream", Value::Bool(true))]);
    let response = send(&handler, &request("GET", &url(&server), &[]), &options);

    assert!(!response.has_header(b"Transfer-Encoding"));
    let Value::Array(wrapper_data) = body(&response).get_metadata(Some(b"wrapper_data")) else {
        panic!("wrapper_data is not an array");
    };
    assert!(
        wrapper_data
            .values()
            .any(|line| *line == Value::from("Transfer-Encoding: chunked"))
    );
    assert_eq!(contents(&response), "abc");
    let context = stream_context_get_options(&body(&response).detach().unwrap()).unwrap();
    let Some(Value::Array(http)) = context.get(&Key::from("http")) else {
        panic!("{context:?}");
    };
    assert_eq!(
        http.get(&Key::from("auto_decode")),
        Some(&Value::Bool(false))
    );
}

#[test]
fn test_buffers_chunked_response_without_exposing_transfer_encoding() {
    let server = serve_raw(CHUNKED);
    let handler = default_handler();
    let response = send(
        &handler,
        &request("GET", &url(&server), &[]),
        &PhpArray::new(),
    );

    assert!(!response.has_header(b"Transfer-Encoding"));
    assert_eq!(contents(&response), "abc");
}

#[test]
fn test_decodes_chunked_http10_response() {
    let server =
        serve_raw(b"HTTP/1.0 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n");
    let handler = default_handler();
    let response = send(
        &handler,
        &request("GET", &url(&server), &[]),
        &PhpArray::new(),
    );

    assert_eq!(response.get_protocol_version(), "1.0");
    assert!(!response.has_header(b"Transfer-Encoding"));
    assert_eq!(contents(&response), "abc");
}
