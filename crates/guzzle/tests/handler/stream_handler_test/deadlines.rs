//! The tests of StreamHandlerTest.php on response header deadlines,
//! broken responses and request URIs the stream handler refuses.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use std::sync::{Arc, Mutex};

use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::utils::stream_for;
use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::exception::{
    CONNECT_EXCEPTION, NETWORK_EXCEPTION, NETWORK_EXCEPTION_INTERFACE, NETWORK_TIMEOUT_EXCEPTION,
    RESPONSE_EXCEPTION, RESPONSE_TIMEOUT_EXCEPTION, instance_of,
};
use php2rs_guzzle_guzzle::handler::clock;
use php2rs_guzzle_guzzle::php::{as_response, callable};
use php2rs_guzzle_guzzle::transfer_stats::as_transfer_stats;
use psr_http_message::{MessageInterface as _, ResponseInterface as _, Stream};
use rstest::rstest;

use super::{
    REQUEST_EXCEPTION, body, default_handler, queue_res, request, request_with_body, run, send,
    serve_raw, url,
};
use crate::server::{Part, Queued, Server};
use crate::support::{
    Calls, arr, expect_thrown, same_object, same_request, same_response, thrown_message,
    transfer_exception,
};

const HEADERS_TIMED_OUT: &str = "Timed out while receiving the response headers";
const EARLY_HINTS: &str = "HTTP/1.1 103 Early Hints\r\n\r\n";

/// A request for `path` on the server.
fn request_for(server: &Server, path: &str) -> Request {
    request("GET", &format!("{}{path}", url(server)), &[])
}

#[test]
fn test_timeout_allows_slow_response_body_to_complete_within_deadline() {
    let server = Server::start();
    let request = request_for(&server, "guzzle-server/drip-timeout");
    let response = send(
        &default_handler(),
        &request,
        &arr([("timeout", Value::Int(30))]),
    );

    assert_eq!(response.get_status_code(), 200);
    assert_eq!(
        body(&response).to_php_string().unwrap(),
        ".".repeat(20).as_str()
    );
}

#[test]
fn test_timeout_rejects_response_when_headers_exceed_deadline() {
    let server = Server::start();
    let request = request_for(&server, "guzzle-server/drip-timeout-headers");
    let stats = Calls::new();

    let options = arr([
        ("timeout", Value::Float(0.7)),
        ("on_stats", stats.returning(Value::Null)),
    ]);
    let result = run(&default_handler(), &request, &options);
    let e = expect_thrown(result, RESPONSE_TIMEOUT_EXCEPTION, "");
    let exception = transfer_exception(&e);
    assert!(same_request(&request, exception.get_request()));
    let response = exception.get_response().unwrap();
    assert_eq!(response.get_status_code(), 200);
    assert_eq!(thrown_message(&e), HEADERS_TIMED_OUT);
    assert!(exception.get_previous().is_none());
    assert!(!instance_of(&e, NETWORK_EXCEPTION_INTERFACE));
    assert!(response.get_body().is_readable());

    assert_eq!(stats.count(), 1);
    let stats = stats.argument(0, 0);
    let stats = as_transfer_stats(&stats).unwrap();
    assert!(stats.has_response());
    assert!(same_response(response, stats.get_response()));
    assert!(same_object(&e, Some(stats.get_handler_error_data())));
}

#[test]
fn test_timeout_rejects_streamed_response_when_headers_exceed_deadline() {
    let server = Server::start();
    let request = request_for(&server, "guzzle-server/drip-timeout-headers");

    let options = arr([
        ("timeout", Value::Float(0.7)),
        ("stream", Value::Bool(true)),
    ]);
    let result = run(&default_handler(), &request, &options);
    let e = expect_thrown(result, RESPONSE_TIMEOUT_EXCEPTION, "");
    let exception = transfer_exception(&e);
    assert!(same_request(&request, exception.get_request()));
    let response = exception.get_response().unwrap();
    assert_eq!(response.get_status_code(), 200);
    assert_eq!(thrown_message(&e), HEADERS_TIMED_OUT);
    assert!(!response.get_body().is_readable());
}

/// A server with `enqueueRawByteParts($parts)`.
fn serve_parts(parts: Vec<Part>) -> Server {
    let server = Server::start();
    server.queue([Queued::Raw(parts)]);
    server
}

fn bytes(data: &str) -> Part {
    Part::Bytes(data.as_bytes().to_vec())
}

#[test]
fn test_timeout_rejects_request_without_response() {
    let server = serve_parts(vec![Part::Delay(10000)]);
    let request = request("GET", &url(&server), &[]);
    let start = clock::now();

    let result = run(
        &default_handler(),
        &request,
        &arr([("timeout", Value::Float(0.5))]),
    );
    let e = expect_thrown(result, NETWORK_TIMEOUT_EXCEPTION, "");
    let exception = transfer_exception(&e);
    assert!(same_request(&request, exception.get_request()));
    assert_eq!(thrown_message(&e), HEADERS_TIMED_OUT);
    assert!(instance_of(
        exception.get_previous().unwrap(),
        "RuntimeException"
    ));

    // The server closes the connection after ten seconds.
    assert!(clock::now() - start < 5.0);
}

#[test]
fn test_read_timeout_rejects_request_without_response_within_deadline() {
    let server = serve_parts(vec![Part::Delay(10000)]);
    let request = request("GET", &url(&server), &[]);
    let start = clock::now();

    let options = arr([
        ("timeout", Value::Int(10)),
        ("read_timeout", Value::Float(0.5)),
    ]);
    let result = run(&default_handler(), &request, &options);
    let e = expect_thrown(result, NETWORK_EXCEPTION, "HTTP request failed!");
    assert!(same_request(&request, transfer_exception(&e).get_request()));
    // PHP does not report that the wait timed out.
    assert!(!instance_of(&e, NETWORK_TIMEOUT_EXCEPTION));

    // The server closes the connection after ten seconds.
    assert!(clock::now() - start < 5.0);
}

/// `responseHeaderTimeoutProvider()`.
#[rstest]
#[case::timeout("timeout")]
#[case::read_timeout("read_timeout")]
fn test_timeout_rejects_interim_responses_without_final_response(#[case] option: &str) {
    let server = serve_parts(vec![bytes(&EARLY_HINTS.repeat(2)), Part::Delay(3000)]);
    let request = request("GET", &url(&server), &[]);

    let result = run(
        &default_handler(),
        &request,
        &arr([(option, Value::Float(0.5))]),
    );
    let e = expect_thrown(result, NETWORK_TIMEOUT_EXCEPTION, "");
    assert!(same_request(&request, transfer_exception(&e).get_request()));
    assert_eq!(thrown_message(&e), HEADERS_TIMED_OUT);
}

#[test]
fn test_timeout_rejects_request_when_interim_responses_exceed_deadline() {
    let server = serve_parts(vec![
        bytes(&EARLY_HINTS.repeat(2)),
        Part::Delay(200),
        bytes(EARLY_HINTS),
        Part::Delay(200),
        bytes(EARLY_HINTS),
        Part::Delay(200),
        bytes("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello"),
    ]);
    let request = request("GET", &url(&server), &[]);

    let result = run(
        &default_handler(),
        &request,
        &arr([("timeout", Value::Float(0.5))]),
    );
    let e = expect_thrown(result, NETWORK_TIMEOUT_EXCEPTION, "");
    assert!(same_request(&request, transfer_exception(&e).get_request()));
    assert_eq!(thrown_message(&e), HEADERS_TIMED_OUT);
}

#[test]
fn test_timeout_allows_final_response_after_several_interim_responses() {
    let raw = format!(
        "{}HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello",
        EARLY_HINTS.repeat(2)
    );
    let server = serve_raw(raw.as_bytes());
    let request = request("GET", &url(&server), &[]);
    let response = send(
        &default_handler(),
        &request,
        &arr([("timeout", Value::Int(30))]),
    );

    assert_eq!(response.get_status_code(), 200);
    assert_eq!(body(&response).to_php_string().unwrap(), "hello");
}

#[test]
fn test_nested_request_does_not_clear_response_deadline() {
    let server = queue_res();
    let handler = default_handler();
    let request = request_for(&server, "guzzle-server/drip-timeout-headers");
    let nested_response = Arc::new(Mutex::new(None::<Response>));

    let (inner, nested, uri) = (
        Arc::clone(&handler),
        Arc::clone(&nested_response),
        url(&server),
    );
    let progress = callable(move |_| {
        let is_first = nested.lock().unwrap().is_none();
        if is_first {
            let request = super::request("GET", &uri, &[]);
            let options = arr([("timeout", Value::Int(0))]);
            let response = run(&inner, &request, &options)?;
            *nested.lock().unwrap() = as_response(&response).cloned();
        }
        Ok(Value::Null)
    });
    let options = arr([
        ("timeout", Value::Float(0.7)),
        ("stream", Value::Bool(true)),
        ("progress", progress),
    ]);
    let result = run(&handler, &request, &options);
    let e = expect_thrown(result, RESPONSE_TIMEOUT_EXCEPTION, "");
    assert!(same_request(&request, transfer_exception(&e).get_request()));
    assert_eq!(thrown_message(&e), HEADERS_TIMED_OUT);

    let nested_response = nested_response.lock().unwrap().clone().unwrap();
    assert_eq!(body(&nested_response).to_php_string().unwrap(), "hi there");
}

#[test]
fn test_handles_garbage_http_server_gracefully() {
    let server = Server::start();
    let request = request_for(&server, "guzzle-server/garbage");

    let result = run(
        &default_handler(),
        &request,
        &arr([("stream", Value::Bool(true))]),
    );
    let e = result.unwrap_err();
    let message = thrown_message(&e);
    if instance_of(&e, CONNECT_EXCEPTION) {
        assert!(message.to_lowercase().contains("refused"), "{message}");
    } else {
        assert!(instance_of(&e, REQUEST_EXCEPTION), "{message}");
        assert!(
            message.contains("HTTP invalid response format")
                || message.contains("An error was encountered while creating the response"),
            "{message}"
        );
    }
}

#[test]
fn test_handles_invalid_status_code_gracefully() {
    let server = Server::start();
    let request = request_for(&server, "guzzle-server/bad-status");
    let called = Calls::new();
    let stats = Calls::new();

    let options = arr([
        ("stream", Value::Bool(true)),
        ("on_headers", called.returning(Value::Null)),
        ("on_stats", stats.returning(Value::Null)),
    ]);
    let result = run(&default_handler(), &request, &options);
    let e = expect_thrown(result, REQUEST_EXCEPTION, "");
    assert!(thrown_message(&e).contains("An error was encountered while creating the response"));
    assert_eq!(called.count(), 0);
    assert!(!instance_of(&e, RESPONSE_EXCEPTION));
    assert!(instance_of(
        transfer_exception(&e).get_previous().unwrap(),
        "RuntimeException"
    ));
    assert_eq!(stats.count(), 1);
    let stats = stats.argument(0, 0);
    let stats = as_transfer_stats(&stats).unwrap();
    assert!(!stats.has_response());
    assert!(stats.get_response().is_none());
    assert!(same_object(&e, Some(stats.get_handler_error_data())));
}

/// `cutOffResponseHeadersProvider()`.
#[rstest]
#[case::inside_a_header_line("HTTP/1.1 200 OK\r\nFoo: Ba".to_owned())]
#[case::before_the_empty_line("HTTP/1.1 200 OK\r\nFoo: Bar\r\n".to_owned())]
#[case::after_two_interim_responses(EARLY_HINTS.repeat(2))]
#[case::before_the_empty_line_after_two_interim_responses(format!("{}HTTP/1.1 200 OK\r\nFoo: Bar\r\n", EARLY_HINTS.repeat(2)))]
#[case::inside_the_empty_line_after_two_interim_responses(format!("{}HTTP/1.1 200 OK\r\nFoo: Bar\r\n\r", EARLY_HINTS.repeat(2)))]
fn test_rejects_response_headers_cut_off_by_connection_close(#[case] bytes: String) {
    let server = serve_raw(bytes.as_bytes());
    let request = request("GET", &url(&server), &[]);

    let e = expect_thrown(
        run(&default_handler(), &request, &PhpArray::new()),
        NETWORK_EXCEPTION,
        "",
    );
    assert!(same_request(&request, transfer_exception(&e).get_request()));
    assert_eq!(
        thrown_message(&e),
        "The connection closed before a complete response header block was received"
    );
    assert!(!instance_of(&e, CONNECT_EXCEPTION));
    assert!(!instance_of(&e, NETWORK_TIMEOUT_EXCEPTION));
}

#[test]
fn test_rejects_non_http_schemes() {
    let handler = default_handler();
    let consumed = "The body must not be consumed for an unsupported URI";
    let body: Stream = FnStream::decorate(
        &stream_for("secret".into(), &PhpArray::new()).unwrap(),
        FnMethods::new()
            .get_size(|| Ok(None))
            .to_string(move || panic!("{consumed}"))
            .read(move |_| panic!("{consumed}")),
    );

    let request = request_with_body("GET", "file:///etc/passwd", &PhpArray::new(), body);
    let result = run(&handler, &request, &arr([("stream", Value::Bool(true))]));
    expect_thrown(
        result,
        REQUEST_EXCEPTION,
        "The scheme 'file' is not supported.",
    );
}

/// `uriMissingSchemeOrHostProvider()`.
#[rstest]
#[case::relative_path("baz")]
#[case::host_like_relative_path("gstatic.com/generate_204")]
#[case::path_starting_with_colon_slash_slash("://gstatic.com/generate_204")]
#[case::absolute_path("/generate_204")]
#[case::scheme_without_host("https:/generate_204")]
fn test_rejects_request_uri_missing_scheme_or_host(#[case] uri: &str) {
    let handler = default_handler();

    let result = run(
        &handler,
        &request("GET", uri, &[]),
        &arr([("stream", Value::Bool(true))]),
    );
    expect_thrown(
        result,
        REQUEST_EXCEPTION,
        "URI must include a scheme and host",
    );
}
