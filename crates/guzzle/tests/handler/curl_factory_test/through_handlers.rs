//! Transfers that fail, through both curl handlers
//! (`@dataProvider curlHandlerProvider`).
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use guzzle::exception;
use guzzle::handler::CurlHandler;
use guzzle::php::{as_response, callable, to_thrown};
use guzzle::transfer_stats::as_transfer_stats;
use guzzle_promises::exception::Throws;
use guzzle_psr7::exception::TIMEOUT_EXCEPTION;
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::utils::stream_to_value;
use guzzle_psr7::{Request, Response};
use php_curl::constants::CURLE_WRITE_ERROR;
use php_value::{PhpArray, PhpString, Thrown, Value};
use psr_http_message::{MessageInterface as _, ResponseInterface as _, Stream};
use rstest::rstest;

use super::retry::{stream, unsized_stream};
use super::sink::gzip;
use super::{REQUEST_EXCEPTION, Transfer, server_url, with_curl, with_curl_multi};
use crate::server::{Part, Queued, Server};
use crate::support::{
    Calls, arr, expect_thrown, get, new_response, response, response_with_body, same_object,
    same_request, same_response, status, strings, throwable, thrown_message, transfer_exception,
};

const RESPONSE_EXCEPTION: &str = "GuzzleHttp\\Exception\\ResponseException";
const RESPONSE_TIMEOUT: &str = "GuzzleHttp\\Exception\\ResponseTimeoutException";
const RESPONSE_TRANSFER: &str = "GuzzleHttp\\Exception\\ResponseTransferException";
const NETWORK: &str = "GuzzleHttp\\Exception\\NetworkException";
const PSR_REQUEST: &str = "Psr\\Http\\Client\\RequestExceptionInterface";
const PSR_NETWORK: &str = "Psr\\Http\\Client\\NetworkExceptionInterface";
const TOO_SHORT: &str = "Request body ended before the declared Content-Length was reached";
const READ_TIMEOUT: &str = "Timed out while reading the request body";

/// A server with one response.
fn server_with(response: Response) -> Server {
    let server = Server::start();
    server.enqueue(&[response]);
    server
}

/// `new Request('PUT', Server::$url, $headers, $body)`.
fn put(server: &Server, headers: &[(&str, &str)], body: Stream) -> Request {
    let headers = strings(headers);
    Request::new(
        b"PUT",
        server_url(server).as_str(),
        &headers,
        Some(body.into()),
        b"1.1",
    )
    .unwrap()
}

/// Counts the calls of a method that throws.
fn count(calls: &Arc<AtomicUsize>, thrown: &Thrown) -> Thrown {
    calls.fetch_add(1, Ordering::Relaxed);
    thrown.clone()
}

#[track_caller]
fn assert_not(thrown: &Value, classes: &[&str]) {
    for class in classes {
        assert!(!exception::instance_of(thrown, class), "{class}");
    }
}

/// The exception of a request body that cannot be read in time.
#[track_caller]
fn assert_read_timeout(result: Throws<Value>, request: &Request, previous: &Thrown) {
    let thrown = expect_thrown(result, REQUEST_EXCEPTION, "");
    assert_eq!(thrown_message(&thrown), READ_TIMEOUT);
    assert!(exception::instance_of(&thrown, PSR_REQUEST));
    assert_not(&thrown, &[RESPONSE_EXCEPTION, PSR_NETWORK]);
    let exception = transfer_exception(&thrown);
    assert!(same_request(request, exception.get_request()));
    assert_eq!(
        exception.get_previous().map(to_thrown).as_ref(),
        Some(previous)
    );
}

#[rstest]
#[case::curl(with_curl)]
#[case::curl_multi(with_curl_multi)]
fn test_progress_truthy_return_rejects_through_curl_handlers(#[case] transfer: Transfer) {
    let server = server_with(response_with_body(200, "abc"));
    let progress = callable(|_| Ok(Value::Bool(true)));
    let result = transfer(&get(&server_url(&server)), &arr([("progress", progress)]));
    let thrown = expect_thrown(result, REQUEST_EXCEPTION, "");
    let message = "The transfer was aborted by the progress callback";
    assert_eq!(thrown_message(&thrown), message);
}

#[rstest]
#[case::curl(with_curl)]
#[case::curl_multi(with_curl_multi)]
fn test_progress_throwable_rejects_through_curl_handlers(#[case] transfer: Transfer) {
    let server = server_with(response_with_body(200, "abc"));
    let previous = throwable("Error", "progress failed");
    let progress = {
        let previous = previous.clone();
        callable(move |_| Err(previous.clone()))
    };
    let result = transfer(&get(&server_url(&server)), &arr([("progress", progress)]));
    let thrown = expect_thrown(result, REQUEST_EXCEPTION, "");
    let message = "An error was encountered during the progress event";
    assert_eq!(thrown_message(&thrown), message);
    assert!(same_object(
        &previous,
        transfer_exception(&thrown).get_previous()
    ));
}

#[rstest]
#[case::curl(with_curl)]
#[case::curl_multi(with_curl_multi)]
fn test_does_not_retry_when_response_headers_are_cut_off(#[case] transfer: Transfer) {
    let server = Server::start();
    let bytes = b"HTTP/1.1 200 OK\r\nFoo: Bar\r\n".to_vec();
    server.queue([Queued::Raw(vec![Part::Bytes(bytes)])]);
    let (uri, headers) = (server_url(&server), PhpArray::new());
    let request =
        Request::new(b"POST", uri.as_str(), &headers, Some("test".into()), b"1.1").unwrap();
    let message = "cURL error 0: The connection closed before a complete response header block \
                   was received";
    expect_thrown(transfer(&request, &PhpArray::new()), NETWORK, message);
}

#[rstest]
#[case::curl(with_curl)]
#[case::curl_multi(with_curl_multi)]
fn test_content_decoding_write_error_rejects_as_response_transfer_exception_through_curl_handlers(
    #[case] transfer: Transfer,
) {
    let body = [gzip("first"), gzip("second")].concat();
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let server = Server::start();
    let bytes = [head.into_bytes(), body].concat();
    server.queue([Queued::Raw(vec![Part::Bytes(bytes)])]);
    let request = get(&server_url(&server));
    let result = transfer(&request, &arr([("decode_content", Value::Bool(true))]));
    let thrown = expect_thrown(result, RESPONSE_TRANSFER, "");
    let message = thrown_message(&thrown);
    assert!(message.starts_with("cURL error 23: "), "{message}");
    let exception = transfer_exception(&thrown);
    assert!(same_request(&request, exception.get_request()));
    assert_eq!(exception.get_response().unwrap().get_status_code(), 200);
}

#[rstest]
#[case::curl(with_curl)]
#[case::curl_multi(with_curl_multi)]
fn test_streaming_request_body_read_timeout_aborts_transfer_through_curl_handlers(
    #[case] transfer: Transfer,
) {
    let server = server_with(response_with_body(200, "hi"));
    let previous = Thrown::new(
        TIMEOUT_EXCEPTION,
        "Unable to read from stream: timed out",
        0,
    );
    let reads = Arc::new(AtomicUsize::new(0));
    let methods = {
        let (reads, previous) = (Arc::clone(&reads), previous.clone());
        FnMethods::new().read(move |_| Err(count(&reads, &previous)))
    };
    let request = put(&server, &[], unsized_stream("payload", methods));
    let result = transfer(&request, &PhpArray::new());
    assert_read_timeout(result, &request, &previous);
    assert!(reads.load(Ordering::Relaxed) > 0);
}

#[rstest]
#[case::curl(with_curl)]
#[case::curl_multi(with_curl_multi)]
fn test_short_streaming_request_body_fails_through_curl_handlers(#[case] transfer: Transfer) {
    let server = server_with(response(200));
    let body = unsized_stream("ab", FnMethods::new());
    let request = put(&server, &[("Content-Length", "3")], body);
    let result = transfer(&request, &PhpArray::new());
    let thrown = expect_thrown(result, REQUEST_EXCEPTION, "");
    assert_eq!(thrown_message(&thrown), TOO_SHORT);
    assert_not(&thrown, &[RESPONSE_TRANSFER]);
}

#[test]
fn test_short_streaming_request_body_does_not_poison_next_curl_transfer() {
    let server = server_with(response(200));
    let handler = CurlHandler::new(&PhpArray::new()).unwrap();
    let body = unsized_stream("ab", FnMethods::new());
    let request = put(&server, &[("Content-Length", "3")], body);
    let result = handler
        .invoke(&request, &PhpArray::new())
        .unwrap()
        .wait(true);
    let thrown = expect_thrown(result, REQUEST_EXCEPTION, "");
    assert_eq!(thrown_message(&thrown), TOO_SHORT);

    server.enqueue(&[response_with_body(200, "next")]);
    let next = handler.invoke(&get(&server_url(&server)), &PhpArray::new());
    let next = next.unwrap().wait(true).unwrap();
    assert_eq!(body_of(&next), "next");
    handler.close().unwrap();
}

/// `(string) $response->getBody()`.
#[track_caller]
fn body_of(response: &Value) -> String {
    let body = as_response(response).unwrap().get_body();
    body.to_php_string().to_string()
}

#[rstest]
#[case::curl(with_curl)]
#[case::curl_multi(with_curl_multi)]
fn test_body_as_string_request_body_read_psr7_timeout_rejects_as_request_exception_through_curl_handlers(
    #[case] transfer: Transfer,
) {
    let server = Server::start();
    let previous = Thrown::new(
        TIMEOUT_EXCEPTION,
        "Unable to read from stream: timed out",
        0,
    );
    let casts = Arc::new(AtomicUsize::new(0));
    let methods = {
        let (casts, previous) = (Arc::clone(&casts), previous.clone());
        FnMethods::new().to_string(move || Err(count(&casts, &previous)))
    };
    let request = put(&server, &[], unsized_stream("abc", methods));
    let curl = arr([("body_as_string", Value::Bool(true))]);
    let result = transfer(&request, &arr([("curl", Value::Array(curl))]));
    assert_read_timeout(result, &request, &previous);
    assert!(casts.load(Ordering::Relaxed) > 0);
}

/// `['sink' => FnStream::decorate(Utils::streamFor(), ['write' => ...])]`
/// with a `write()` that throws, and how often it is called.
fn failing_sink(previous: &Thrown) -> (PhpArray, Arc<AtomicUsize>) {
    let writes = Arc::new(AtomicUsize::new(0));
    let methods = {
        let (writes, previous) = (Arc::clone(&writes), previous.clone());
        FnMethods::new().write(move |_| Err(count(&writes, &previous)))
    };
    let sink = stream_to_value(FnStream::decorate(&stream(""), methods));
    (arr([("sink", sink)]), writes)
}

/// The sink's exception rejects the transfer: what is thrown.
#[track_caller]
fn assert_sink_fails(transfer: Transfer, previous: &Thrown, message: &PhpString) -> Value {
    let server = server_with(response_with_body(200, "abc"));
    let request = get(&server_url(&server));
    let (mut options, writes) = failing_sink(previous);
    let stats = Calls::new();
    options.insert("on_stats", stats.returning(Value::Null));
    let thrown = expect_thrown(transfer(&request, &options), RESPONSE_EXCEPTION, "");
    assert_eq!(to_thrown(&thrown).message, *message);
    assert!(exception::instance_of(&thrown, PSR_REQUEST));
    assert_not(&thrown, &[RESPONSE_TIMEOUT, RESPONSE_TRANSFER, PSR_NETWORK]);
    let exception = transfer_exception(&thrown);
    assert!(same_request(&request, exception.get_request()));
    assert_eq!(exception.get_response().unwrap().get_status_code(), 200);
    assert_eq!(
        exception.get_previous().map(to_thrown).as_ref(),
        Some(previous)
    );
    assert!(writes.load(Ordering::Relaxed) > 0);

    let stats = stats.argument(0, 0);
    let stats = as_transfer_stats(&stats).unwrap();
    assert_eq!(stats.get_response().unwrap().get_status_code(), 200);
    assert_eq!(
        *stats.get_handler_error_data(),
        Value::Int(CURLE_WRITE_ERROR)
    );
    thrown
}

#[rstest]
#[case::curl(with_curl)]
#[case::curl_multi(with_curl_multi)]
fn test_sink_write_psr7_timeout_rejects_as_response_exception_through_curl_handlers(
    #[case] transfer: Transfer,
) {
    let previous = Thrown::new(TIMEOUT_EXCEPTION, "Unable to write to stream: timed out", 0);
    let message = "Timed out while writing the response body";
    assert_sink_fails(transfer, &previous, &message.into());
}

#[rstest]
#[case::curl(with_curl)]
#[case::curl_multi(with_curl_multi)]
fn test_generic_sink_write_failure_rejects_as_response_exception_through_curl_handlers(
    #[case] transfer: Transfer,
) {
    let message = PhpString::from(&b"sink \x1B\xFF failed"[..]);
    let previous = Thrown::new("RuntimeException", message.clone(), 0);
    assert_sink_fails(transfer, &previous, &message);
}

#[rstest]
#[case::curl(with_curl)]
#[case::curl_multi(with_curl_multi)]
fn test_sink_write_error_rejects_as_response_exception_through_curl_handlers(
    #[case] transfer: Transfer,
) {
    let previous = Thrown::new("Error", "sink fatal", 0);
    assert_sink_fails(transfer, &previous, &"sink fatal".into());
}

#[rstest]
#[case::curl(with_curl)]
#[case::curl_multi(with_curl_multi)]
fn test_sink_write_failure_uses_fallback_message_when_throwable_message_empty(
    #[case] transfer: Transfer,
) {
    let previous = Thrown::new("RuntimeException", "", 0);
    let message = "Failed to write the response body";
    assert_sink_fails(transfer, &previous, &message.into());
}

#[rstest]
#[case::curl(with_curl)]
#[case::curl_multi(with_curl_multi)]
fn test_sink_write_returning_too_few_bytes_rejects_as_response_exception_without_previous(
    #[case] transfer: Transfer,
) {
    for is_positive in [false, true] {
        let server = server_with(response_with_body(200, &"x".repeat(1024)));
        // The largest number of bytes the sink said it wrote
        let (writes, written) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let methods = {
            let (writes, written) = (Arc::clone(&writes), Arc::clone(&written));
            FnMethods::new().write(move |data| {
                writes.fetch_add(1, Ordering::Relaxed);
                let count = if is_positive { data.len() - 1 } else { 0 };
                written.fetch_max(count, Ordering::Relaxed);
                Ok(i64::try_from(count).unwrap())
            })
        };
        let sink = stream_to_value(FnStream::decorate(&stream(""), methods));
        let result = transfer(&get(&server_url(&server)), &arr([("sink", sink)]));
        let thrown = expect_thrown(result, RESPONSE_EXCEPTION, "");
        assert_eq!(thrown_message(&thrown), "Unable to write to stream");
        assert_not(&thrown, &[RESPONSE_TRANSFER]);
        let exception = transfer_exception(&thrown);
        assert_eq!(exception.get_response().unwrap().get_status_code(), 200);
        assert!(exception.get_previous().is_none());
        assert!(writes.load(Ordering::Relaxed) > 0);
        assert_eq!(written.load(Ordering::Relaxed) > 0, is_positive);
    }
}

#[rstest]
#[case::curl(with_curl)]
#[case::curl_multi(with_curl_multi)]
fn test_non_seekable_sink_succeeds_without_rewind_through_curl_handlers(
    #[case] transfer: Transfer,
) {
    let server = server_with(new_response(200, &[("Content-Length", "3")], "abc"));
    let underlying = stream("");
    let moves = Arc::new(AtomicUsize::new(0));
    let methods = {
        let refused = Thrown::new("RuntimeException", "must not move a non-seekable sink", 0);
        let (rewinds, rewind_refused) = (Arc::clone(&moves), refused.clone());
        let seeks = Arc::clone(&moves);
        FnMethods::new()
            .is_seekable(|| Ok(false))
            .rewind(move || Err(count(&rewinds, &rewind_refused)))
            .seek(move |_, _| Err(count(&seeks, &refused)))
    };
    let sink: Stream = FnStream::decorate(&underlying, methods);
    let stats = Calls::new();
    let options = [
        ("sink", stream_to_value(Arc::clone(&sink))),
        ("on_stats", stats.returning(Value::Null)),
    ];
    let answer = transfer(&get(&server_url(&server)), &arr(options)).unwrap();
    assert_eq!(status(&answer), 200);
    let answer = as_response(&answer).unwrap();
    assert!(Arc::ptr_eq(&sink, &answer.get_body()));

    assert_eq!(moves.load(Ordering::Relaxed), 0);
    underlying.rewind().unwrap();
    assert_eq!(underlying.get_contents().unwrap(), PhpString::from("abc"));
    assert_eq!(stats.count(), 1);
    let stats = stats.argument(0, 0);
    let stats = as_transfer_stats(&stats).unwrap();
    assert!(same_response(answer, stats.get_response()));
    assert_eq!(*stats.get_handler_error_data(), Value::Int(0));
}
