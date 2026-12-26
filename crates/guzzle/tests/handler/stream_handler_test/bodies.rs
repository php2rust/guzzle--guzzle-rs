//! The tests of StreamHandlerTest.php on response bodies that arrive
//! slowly, and on `timeout` and `read_timeout`.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::http_stream::{Ini, ini, set_ini};
use php2rs_compatibility_tools::value::{PhpString, Value};
use php2rs_guzzle_guzzle::exception::{
    NETWORK_EXCEPTION_INTERFACE, RESPONSE_TIMEOUT_EXCEPTION, instance_of,
};
use php2rs_guzzle_guzzle::php::{as_response, from_thrown};
use php2rs_guzzle_guzzle::transfer_stats::as_transfer_stats;
use psr_http_message::{MessageInterface as _, ResponseInterface as _, Stream};
use rstest::rstest;

use super::{body, default_handler, request, run, send, serve_raw, url};
use crate::server::{Part, Queued, Server};
use crate::support::{
    Calls, arr, expect_thrown, same_object, same_request, same_response, thrown_message,
    transfer_exception,
};

const TIMEOUT_EXCEPTION: &str = "GuzzleHttp\\Psr7\\Exception\\TimeoutException";
const TIMED_OUT: &str = "Timed out while transferring the response body";

/// A GET of `$url` with `stream`.
fn get(server: &Server, stream: bool) -> String {
    let options = arr([("stream", Value::Bool(stream))]);
    let response = send(
        &default_handler(),
        &request("GET", &url(server), &[]),
        &options,
    );
    body(&response).to_php_string().unwrap().to_string()
}

/// `streamOptionProvider()`.
#[rstest]
#[case::buffered(false)]
#[case::streamed(true)]
fn test_content_length_zero_response_body_is_empty(#[case] stream: bool) {
    let server = serve_raw(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\nhi there");

    assert_eq!(get(&server, stream), "");
}

#[rstest]
#[case::buffered(false)]
#[case::streamed(true)]
fn test_response_body_stops_at_declared_content_length(#[case] stream: bool) {
    let server = serve_raw(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello there");

    assert_eq!(get(&server, stream), "hello");
}

/// The streamed response of a GET of `path` with `options`.
fn streamed_response(server: &Server, path: &str, options: &[(&str, Value)]) -> Response {
    let mut options = arr(options.iter().cloned());
    options.insert("stream", Value::Bool(true));
    let request = request("GET", &format!("{}{path}", url(server)), &[]);
    send(&default_handler(), &request, &options)
}

/// The streamed body of a GET of `path` with `options`.
fn streamed_body(server: &Server, path: &str, options: &[(&str, Value)]) -> Stream {
    body(&streamed_response(server, path, options))
}

#[test]
fn test_streamed_response_body_throws_when_shorter_than_content_length() {
    let server = serve_raw(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhel");
    let body = streamed_body(&server, "", &[]);

    assert_eq!(body.read(5).unwrap(), "hel");
    assert!(!body.eof());

    let e = from_thrown(body.read(5).unwrap_err());
    assert!(instance_of(&e, "RuntimeException"));
    assert_eq!(
        thrown_message(&e),
        "Response body ended before the declared Content-Length was reached"
    );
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
fn test_ends_streamed_body_at_content_length_while_connection_stays_open() {
    let server = serve_parts(vec![
        bytes("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhel"),
        Part::Delay(200),
        bytes("lo"),
        Part::Delay(5000),
    ]);
    let body = streamed_body(&server, "", &[("read_timeout", Value::Int(1))]);

    let result = body.get_contents();
    let eof = body.eof();
    body.close().unwrap();
    assert_eq!(result.unwrap(), "hello");
    assert!(eof);
}

#[test]
fn test_reads_streamed_body_bytes_that_arrived_with_the_headers() {
    let server = serve_parts(vec![
        bytes("HTTP/1.1 200 OK\r\n\r\nhel"),
        Part::Delay(3000),
        bytes("lo"),
    ]);
    let body = streamed_body(&server, "", &[("read_timeout", Value::Int(10))]);

    let first = body.read(8192);
    body.close().unwrap();
    assert_eq!(first.unwrap(), "hel");
}

#[test]
fn test_reads_streamed_chunked_body_incrementally() {
    let server = Server::start();
    let body = streamed_body(&server, "guzzle-server/drip-timeout", &[]);

    // The server sends one byte every 100ms, so a read that waits to fill
    // the requested length returns the whole body.
    let data = body.read(8192).unwrap();
    assert_ne!(data, "");
    assert!(data.len() < 20);

    assert_eq!(
        format!("{data}{}", body.get_contents().unwrap()),
        ".".repeat(20)
    );
}

/// `readAfterTimeouts($body)`.
#[track_caller]
fn read_after_timeouts(body: &Stream) -> String {
    for _ in 0..10 {
        match body.read(8192) {
            Ok(data) if !data.is_empty() => return data.to_string(),
            Ok(_) => {}
            Err(e) => assert!(instance_of(&from_thrown(e), TIMEOUT_EXCEPTION)),
        }
    }
    panic!("Expected more of the streamed body");
}

#[test]
fn test_reads_streamed_chunked_body_as_it_arrives_while_connection_stays_open() {
    let server = serve_parts(vec![
        bytes("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\na\r\n"),
        Part::Delay(1000),
        bytes("1\r\nb\r\n0\r\n\r\n"),
        Part::Delay(5000),
    ]);
    let body = streamed_body(&server, "", &[("read_timeout", Value::Float(0.5))]);

    assert_eq!(body.read(8192).unwrap(), "a");

    let e = from_thrown(body.read(8192).unwrap_err());
    assert!(instance_of(&e, TIMEOUT_EXCEPTION));

    assert_eq!(read_after_timeouts(&body), "b");
    assert!(body.eof());
    body.close().unwrap();
}

#[test]
fn test_completes_buffered_chunked_body_while_connection_stays_open() {
    let server = serve_parts(vec![
        bytes("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\na\r\n"),
        Part::Delay(200),
        bytes("1\r\nb\r\n0\r\n\r\n"),
        Part::Delay(5000),
    ]);
    let options = arr([("read_timeout", Value::Int(1))]);
    let response = send(
        &default_handler(),
        &request("GET", &url(&server), &[]),
        &options,
    );

    assert_eq!(body(&response).to_php_string().unwrap(), "ab");
}

/// A buffered GET of `path` that times out with a `ResponseTimeoutException`,
/// with the request, the exception and the `on_stats` calls.
fn drain_times_out(path: &str, options: &[(&str, Value)]) -> (Request, Value, Calls) {
    let server = Server::start();
    let request = request("GET", &format!("{}{path}", url(&server)), &[]);
    let stats = Calls::new();
    let mut options = arr(options.iter().cloned());
    options.insert("on_stats", stats.returning(Value::Null));

    let result = run(&default_handler(), &request, &options);
    let e = expect_thrown(result, RESPONSE_TIMEOUT_EXCEPTION, "");
    let exception = transfer_exception(&e);
    assert!(same_request(&request, exception.get_request()));
    assert_eq!(exception.get_response().unwrap().get_status_code(), 200);
    assert_eq!(thrown_message(&e), TIMED_OUT);
    (request, e, stats)
}

/// The previous exception is a `Psr7\Exception\TimeoutException`.
#[track_caller]
fn assert_previous_timeout(e: &Value) {
    assert!(instance_of(
        transfer_exception(e).get_previous().unwrap(),
        TIMEOUT_EXCEPTION
    ));
}

/// `$stats` belongs to the response and the exception.
#[track_caller]
fn assert_stats_of(e: &Value, stats: &Calls) {
    assert_eq!(stats.count(), 1);
    let stats = stats.argument(0, 0);
    let stats = as_transfer_stats(&stats).unwrap();
    assert!(stats.has_response());
    let response = transfer_exception(e).get_response().unwrap();
    assert!(same_response(response, stats.get_response()));
    assert!(same_object(e, Some(stats.get_handler_error_data())));
}

#[test]
fn test_throws_response_timeout_exception_when_draining_response_body_times_out() {
    let (_, e, stats) = drain_times_out(
        "guzzle-server/read-timeout",
        &[("read_timeout", Value::Float(1.5))],
    );
    assert_previous_timeout(&e);
    assert!(!instance_of(&e, NETWORK_EXCEPTION_INTERFACE));

    assert_stats_of(&e, &stats);
}

#[test]
fn test_throws_response_timeout_exception_when_draining_gzip_body_times_out() {
    let (_, e, stats) = drain_times_out(
        "guzzle-server/read-timeout-gzip",
        &[
            ("decode_content", Value::Bool(true)),
            ("read_timeout", Value::Float(1.5)),
        ],
    );
    assert_previous_timeout(&e);
    assert!(!instance_of(&e, NETWORK_EXCEPTION_INTERFACE));

    assert_stats_of(&e, &stats);
}

#[test]
fn test_timeout_aborts_draining_when_response_body_arrives_slowly() {
    let (_, e, stats) = drain_times_out(
        "guzzle-server/drip-timeout",
        &[("timeout", Value::Float(1.5))],
    );
    assert_previous_timeout(&e);
    assert!(!instance_of(&e, NETWORK_EXCEPTION_INTERFACE));

    assert_stats_of(&e, &stats);
}

#[test]
fn test_timeout_aborts_draining_when_read_timeout_is_longer() {
    drain_times_out(
        "guzzle-server/drip-timeout",
        &[
            ("timeout", Value::Float(1.5)),
            ("read_timeout", Value::Int(10)),
        ],
    );
}

#[test]
fn test_read_timeout_aborts_draining_when_body_stalls_within_deadline() {
    let (_, e, _) = drain_times_out(
        "guzzle-server/stall-brief",
        &[
            ("timeout", Value::Int(10)),
            ("read_timeout", Value::Float(1.0)),
        ],
    );
    assert_previous_timeout(&e);
}

#[test]
fn test_timeout_does_not_cap_streamed_body_idle_time() {
    let server = Server::start();
    let response = streamed_response(
        &server,
        "guzzle-server/stall-brief",
        &[("timeout", Value::Float(1.0))],
    );

    assert_eq!(response.get_status_code(), 200);
    assert_eq!(body(&response).get_contents().unwrap(), "partial-rest");
}

/// `ini_set('default_socket_timeout', '1')` for this thread.
fn default_socket_timeout_of_one_second() {
    set_ini(Ini {
        default_socket_timeout: 1.0,
        ..ini()
    });
}

/// A GET of `/guzzle-server/stall-brief` with `options`, after
/// `ini_set('default_socket_timeout', '1')`: its status and body.
fn stall_brief(options: &[(&str, Value)]) -> (i64, String) {
    let server = Server::start();
    default_socket_timeout_of_one_second();
    let request = request(
        "GET",
        &format!("{}guzzle-server/stall-brief", url(&server)),
        &[],
    );
    let response = run(&default_handler(), &request, &arr(options.iter().cloned())).unwrap();
    let response = as_response(&response).unwrap();
    let body = response.get_body().get_contents().unwrap().to_string();
    (response.get_status_code(), body)
}

#[test]
fn test_zero_read_timeout_disables_the_idle_timeout() {
    let (status, body) = stall_brief(&[("read_timeout", Value::Int(0))]);

    assert_eq!(status, 200);
    assert_eq!(body, "partial-rest");
}

#[test]
fn test_unset_timeout_does_not_inherit_default_socket_timeout_ini_when_buffering() {
    let (status, body) = stall_brief(&[("timeout", Value::Int(0))]);

    assert_eq!(status, 200);
    assert_eq!(body, "partial-rest");
}

#[test]
fn test_unset_timeout_does_not_inherit_default_socket_timeout_ini_when_streaming() {
    let (status, body) = stall_brief(&[("stream", Value::Bool(true))]);

    assert_eq!(status, 200);
    assert_eq!(body, "partial-rest");
}

#[test]
fn test_timeout_aborts_draining_when_gzip_body_arrives_slowly() {
    let (_, e, _) = drain_times_out(
        "guzzle-server/drip-timeout-gzip",
        &[
            ("decode_content", Value::Bool(true)),
            ("timeout", Value::Float(1.5)),
        ],
    );
    assert_previous_timeout(&e);
}

#[test]
fn test_timeout_does_not_apply_to_streamed_response_body() {
    let server = Server::start();
    let response = streamed_response(
        &server,
        "guzzle-server/drip-timeout",
        &[("timeout", Value::Float(1.5))],
    );

    assert_eq!(response.get_status_code(), 200);
    assert_eq!(
        body(&response).get_contents().unwrap(),
        PhpString::from(".".repeat(20))
    );
}
