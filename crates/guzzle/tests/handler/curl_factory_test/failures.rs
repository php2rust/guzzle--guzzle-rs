//! Request bodies and sinks that throw or break their contract.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use guzzle_psr7::exception::TIMEOUT_EXCEPTION;
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::curl::constants::{
    CURLE_ABORTED_BY_CALLBACK, CURLE_WRITE_ERROR, CURLOPT_POSTFIELDS, CURLOPT_XFERINFOFUNCTION,
};
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Thrown, Value};
use php2rs_guzzle_guzzle::exception;
use php2rs_guzzle_guzzle::handler::curl_factory::CurlFactoryInterface as _;
use php2rs_guzzle_guzzle::handler::easy_handle::{EasyRef, Failures};
use php2rs_guzzle_guzzle::php::to_thrown;
use php2rs_guzzle_guzzle::transfer_stats::as_transfer_stats;
use psr_http_message::Stream;
use rstest::rstest;

use super::progress::call_progress;
use super::retry::{ABORT, easy_of, put, read, stream, unsized_stream};
use super::{
    REQUEST_EXCEPTION, Transfer, URL, curl, factory, finish, no_retry, with_curl, with_curl_multi,
};
use crate::support::{
    Calls, arr, expect_thrown, get, response_with_body, same_object, same_request, same_response,
    throwable, thrown_message, transfer_exception,
};

const RESPONSE_EXCEPTION: &str = "GuzzleHttp\\Exception\\ResponseException";
const PSR_REQUEST: &str = "Psr\\Http\\Client\\RequestExceptionInterface";
const PSR_NETWORK: &str = "Psr\\Http\\Client\\NetworkExceptionInterface";
const READ_TIMEOUT: &str = "Unable to read from stream: timed out";

/// `new $class($message)`, thrown by a stream.
fn failure(class: &str, message: &str) -> Thrown {
    Thrown::new(class, message, 0)
}

/// What the read callback noted.
fn read_failure(easy: &EasyRef) -> Option<Thrown> {
    easy.lock().failures.body_read.as_ref().map(to_thrown)
}

/// The read callback ends the transfer, with an exception of its own.
#[track_caller]
fn assert_read_refused(easy: &EasyRef, length: i64, message: &str) {
    assert_eq!(read(easy, length), Value::Int(ABORT));
    let failure = read_failure(easy).unwrap();
    assert_eq!(failure.class, "RuntimeException");
    assert_eq!(failure.message, PhpString::from(message));
}

/// The read callback of a body whose `read()` throws: the easy handle.
#[track_caller]
fn read_throws(thrown: &Thrown) -> EasyRef {
    let reads = Arc::new(AtomicUsize::new(0));
    let methods = {
        let (reads, thrown) = (Arc::clone(&reads), thrown.clone());
        FnMethods::new().read(move |_| {
            reads.fetch_add(1, Ordering::Relaxed);
            Err(thrown.clone())
        })
    };
    let body = unsized_stream("payload", methods);
    let easy = easy_of(&factory(3), &put(&[], body));
    assert_eq!(read(&easy, 8192), Value::Int(ABORT));
    assert_eq!(reads.load(Ordering::Relaxed), 1);
    easy
}

#[test]
fn test_streaming_request_body_read_psr7_timeout_aborts_read_callback() {
    let previous = failure(TIMEOUT_EXCEPTION, READ_TIMEOUT);
    let easy = read_throws(&previous);
    let noted = easy
        .lock()
        .failures
        .body_read_timeout
        .as_ref()
        .map(to_thrown);
    assert_eq!(noted, Some(previous));
}

#[test]
fn test_streaming_request_body_read_failure_aborts_read_callback() {
    let previous = failure("Error", "boom while reading");
    let easy = read_throws(&previous);
    assert_eq!(read_failure(&easy), Some(previous));
    assert_eq!(easy.lock().failures.body_read_timeout, None);
}

#[test]
fn test_streaming_request_body_stops_at_content_length_boundary() {
    let source = stream("abcdef");
    let reads = Arc::new(AtomicUsize::new(0));
    let methods = {
        let (source, reads) = (Arc::clone(&source), Arc::clone(&reads));
        FnMethods::new().get_size(|| Ok(None)).read(move |length| {
            reads.fetch_add(1, Ordering::Relaxed);
            source.read(length)
        })
    };
    let body = FnStream::decorate(&source, methods);
    let easy = easy_of(&factory(3), &put(&[("Content-Length", "3")], body));
    assert_eq!(read(&easy, 2), Value::from("ab"));
    assert_eq!(read(&easy, 8192), Value::from("c"));
    assert_eq!(read(&easy, 8192), Value::from(""));
    assert_eq!(reads.load(Ordering::Relaxed), 2);
    assert_eq!(source.get_contents().unwrap(), PhpString::from("def"));
}

#[test]
fn test_streaming_request_body_rejects_premature_end_and_aborts_progress() {
    let body = unsized_stream("ab", FnMethods::new());
    let easy = easy_of(&factory(3), &put(&[("Content-Length", "3")], body));
    assert_eq!(read(&easy, 8192), Value::from("ab"));
    let message = "Request body ended before the declared Content-Length was reached";
    assert_read_refused(&easy, 8192, message);
    assert_eq!(call_progress(&easy, [0.0; 4]), Value::Int(1));
    assert!(!easy.lock().progress_aborted);
}

const TOO_MANY_BYTES: &str = "Request body stream returned more bytes than requested";

#[test]
fn test_streaming_request_body_rejects_more_bytes_than_requested() {
    let methods = FnMethods::new().read(|_| Ok("abcd".into()));
    let body = unsized_stream("", methods);
    let easy = easy_of(&factory(3), &put(&[("Content-Length", "3")], body));
    assert_read_refused(&easy, 8192, TOO_MANY_BYTES);
}

#[test]
fn test_streaming_unknown_request_body_rejects_more_bytes_than_requested() {
    let methods = FnMethods::new().read(|length| {
        let length = usize::try_from(length).unwrap();
        Ok("x".repeat(length + 1).into())
    });
    let easy = easy_of(&factory(3), &put(&[], unsized_stream("", methods)));
    assert_read_refused(&easy, 3, TOO_MANY_BYTES);
}

/// The progress callback of an upload ends the transfer after a failure.
#[track_caller]
fn assert_progress_aborts(fail: impl FnOnce(&mut Failures)) {
    let body = unsized_stream("payload", FnMethods::new());
    let easy = easy_of(&factory(3), &put(&[], body));
    assert!(curl(CURLOPT_XFERINFOFUNCTION).is_some());
    assert_eq!(call_progress(&easy, [0.0; 4]), Value::Int(0));
    fail(&mut easy.lock().failures);
    assert_eq!(call_progress(&easy, [0.0; 4]), Value::Int(1));
    assert!(!easy.lock().progress_aborted);
}

#[test]
fn test_streaming_upload_installs_progress_abort_for_body_read_timeout() {
    let timeout = throwable(TIMEOUT_EXCEPTION, READ_TIMEOUT);
    assert_progress_aborts(|failures| failures.body_read_timeout = Some(timeout));
}

#[test]
fn test_streaming_upload_installs_progress_abort_for_body_read_failure() {
    let failure = throwable("RuntimeException", "boom while reading");
    assert_progress_aborts(|failures| failures.body_read = Some(failure));
}

/// What a transfer noted before it ended.
struct Noted {
    errno: i64,
    response: Option<Response>,
    previous: Value,
}

/// Finishes a transfer that noted an exception: the request is not sent
/// again, the rejection has the exception, and `on_stats` sees the error.
#[track_caller]
fn assert_rejected(
    request: &Request,
    noted: &Noted,
    fail: impl FnOnce(&mut Failures, Value),
    message: &str,
) {
    let factory = factory(3);
    let stats = Calls::new();
    let options = arr([("on_stats", stats.returning(Value::Null))]);
    let easy = factory.create(request, &options).unwrap();
    let framed = {
        let mut easy = easy.lock();
        easy.errno = noted.errno;
        easy.response.clone_from(&noted.response);
        fail(&mut easy.failures, noted.previous.clone());
        easy.request.clone()
    };

    let result = finish(&no_retry, &easy, &factory);

    let class = if noted.response.is_some() {
        RESPONSE_EXCEPTION
    } else {
        REQUEST_EXCEPTION
    };
    let thrown = expect_thrown(result, class, "");
    assert_eq!(thrown_message(&thrown), message);
    assert!(exception::instance_of(&thrown, PSR_REQUEST));
    let others = [
        "GuzzleHttp\\Exception\\ResponseTransferException",
        "GuzzleHttp\\Exception\\ResponseTimeoutException",
        "GuzzleHttp\\Exception\\NetworkException",
        PSR_NETWORK,
    ];
    for other in others {
        assert!(!exception::instance_of(&thrown, other), "{other}");
    }
    let is_response_exception = exception::instance_of(&thrown, RESPONSE_EXCEPTION);
    assert_eq!(is_response_exception, noted.response.is_some());
    let exception = transfer_exception(&thrown);
    assert!(same_request(&framed, exception.get_request()));
    assert!(same_object(&noted.previous, exception.get_previous()));

    let stats = stats.argument(0, 0);
    let stats = as_transfer_stats(&stats).unwrap();
    assert!(same_request(&framed, stats.get_request()));
    assert_eq!(*stats.get_handler_error_data(), Value::Int(noted.errno));
    assert_eq!(stats.has_response(), noted.response.is_some());
    if let Some(response) = &noted.response {
        assert!(same_response(response, exception.get_response()));
        assert!(same_response(response, stats.get_response()));
    }
}

fn payload() -> Request {
    put(&[], stream("payload"))
}

fn early() -> Response {
    response_with_body(200, "early")
}

fn read_timeout(response: Option<Response>) -> Noted {
    Noted {
        errno: CURLE_ABORTED_BY_CALLBACK,
        response,
        previous: throwable(TIMEOUT_EXCEPTION, READ_TIMEOUT),
    }
}

/// An exception that did not end the transfer with an error.
fn without_errno(response: Option<Response>, class: &str, message: &str) -> Noted {
    Noted {
        errno: 0,
        response,
        previous: throwable(class, message),
    }
}

const READ_TIMED_OUT: &str = "Timed out while reading the request body";

#[test]
fn test_streaming_request_body_read_psr7_timeout_rejects_as_request_exception_without_response() {
    let fail = |failures: &mut Failures, e| failures.body_read_timeout = Some(e);
    assert_rejected(&payload(), &read_timeout(None), fail, READ_TIMED_OUT);
}

#[test]
fn test_streaming_request_body_read_psr7_timeout_rejects_as_response_exception_with_response() {
    let fail = |failures: &mut Failures, e| failures.body_read_timeout = Some(e);
    assert_rejected(
        &payload(),
        &read_timeout(Some(early())),
        fail,
        READ_TIMED_OUT,
    );
}

#[test]
fn test_request_body_read_failure_rejects_as_request_exception_without_response_and_without_retry()
{
    let noted = without_errno(None, "Exception", "boom while reading");
    let fail = |failures: &mut Failures, e| failures.body_read = Some(e);
    assert_rejected(&payload(), &noted, fail, "boom while reading");
}

#[test]
fn test_request_body_read_failure_rejects_as_response_exception_with_response_and_errno_zero() {
    let noted = without_errno(Some(early()), "Exception", "boom while reading");
    let fail = |failures: &mut Failures, e| failures.body_read = Some(e);
    assert_rejected(&payload(), &noted, fail, "boom while reading");
}

#[test]
fn test_sink_write_psr7_timeout_rejects_as_request_exception_without_response() {
    let noted = Noted {
        errno: CURLE_WRITE_ERROR,
        response: None,
        previous: throwable(TIMEOUT_EXCEPTION, "Unable to write to stream: timed out"),
    };
    let fail = |failures: &mut Failures, e| failures.sink_write_timeout = Some(e);
    let message = "Timed out while writing the response body";
    assert_rejected(&get(URL), &noted, fail, message);
}

#[test]
fn test_generic_sink_write_failure_without_response_rejects_as_request_exception_without_retry() {
    let noted = without_errno(None, "RuntimeException", "sink failed");
    let fail = |failures: &mut Failures, e| failures.sink_write = Some(e);
    assert_rejected(&get(URL), &noted, fail, "sink failed");
}

#[test]
fn test_generic_sink_write_failure_with_response_rejects_without_retry_when_errno_is_zero() {
    let response = Some(response_with_body(200, "abc"));
    let noted = without_errno(response, "RuntimeException", "sink failed");
    let fail = |failures: &mut Failures, e| failures.sink_write = Some(e);
    assert_rejected(&get(URL), &noted, fail, "sink failed");
}

/// `['curl' => ['body_as_string' => true]]`.
fn as_string() -> PhpArray {
    let curl = arr([("body_as_string", Value::Bool(true))]);
    arr([("curl", Value::Array(curl))])
}

/// Counts the calls of a method that throws.
fn throwing<T>(
    calls: &Arc<AtomicUsize>,
    thrown: &Value,
) -> impl Fn() -> Result<T, Thrown> + Send + Sync + 'static {
    let (calls, thrown) = (Arc::clone(calls), to_thrown(thrown));
    move || {
        calls.fetch_add(1, Ordering::Relaxed);
        Err(thrown.clone())
    }
}

/// `create()` throws the exception of the body in a `RequestException`.
#[track_caller]
fn assert_create_rejects(
    methods: impl FnOnce(&Arc<AtomicUsize>, &Value) -> FnMethods,
    options: &PhpArray,
    previous: &Value,
    message: &str,
) {
    let calls = Arc::new(AtomicUsize::new(0));
    let body = payload_stream(methods(&calls, previous));
    let request = put(&[], body);
    let thrown = expect_thrown(factory(3).create(&request, options), REQUEST_EXCEPTION, "");
    assert_body_failed(&thrown, &request, previous, message);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

/// The `RequestException` for a body that throws `previous`.
#[track_caller]
fn assert_body_failed(thrown: &Value, request: &Request, previous: &Value, message: &str) {
    assert_eq!(thrown_message(thrown), message);
    assert!(exception::instance_of(thrown, PSR_REQUEST));
    for other in [RESPONSE_EXCEPTION, PSR_NETWORK] {
        assert!(!exception::instance_of(thrown, other), "{other}");
    }
    let exception = transfer_exception(thrown);
    assert!(same_request(request, exception.get_request()));
    assert!(same_object(previous, exception.get_previous()));
}

/// `FnStream::decorate(Utils::streamFor('payload'), $methods)`.
fn payload_stream(methods: FnMethods) -> Stream {
    FnStream::decorate(&stream("payload"), methods)
}

/// A body without a size whose `rewind()` throws.
fn throwing_rewind(calls: &Arc<AtomicUsize>, thrown: &Value) -> FnMethods {
    let methods = FnMethods::new().get_size(|| Ok(None));
    methods.rewind(throwing(calls, thrown))
}

#[test]
fn test_body_as_string_honors_explicit_content_length_boundary() {
    let source = stream("abcdef");
    let methods = FnMethods::new().get_size(|| Ok(None));
    let body = FnStream::decorate(&source, methods);
    let request = put(&[("Content-Length", "3")], body);
    factory(3).create(&request, &as_string()).unwrap();
    assert_eq!(curl(CURLOPT_POSTFIELDS), Some(Value::from("abc")));
    assert_eq!(source.get_contents().unwrap(), PhpString::from("def"));
}

/// `create()` throws the `\Error` of the body itself.
#[track_caller]
fn assert_error_propagates(
    methods: impl FnOnce(&Arc<AtomicUsize>, &Value) -> FnMethods,
    options: &PhpArray,
    message: &str,
) {
    let error = throwable("Error", message);
    let body = payload_stream(methods(&Arc::default(), &error));
    let result = factory(3).create(&put(&[], body), options);
    let thrown = expect_thrown(result, "Error", message);
    assert!(same_object(&error, Some(&thrown)));
}

#[test]
fn test_streaming_request_body_rewind_failure_rejects_as_request_exception() {
    let previous = throwable("Exception", "boom while rewinding");
    let message = "boom while rewinding";
    assert_create_rejects(throwing_rewind, &PhpArray::new(), &previous, message);
}

#[test]
fn test_streaming_request_body_rewind_error_propagates() {
    assert_error_propagates(throwing_rewind, &PhpArray::new(), "boom while rewinding");
}

#[test]
fn test_streaming_request_body_rewind_timeout_rejects_as_request_exception() {
    let previous = throwable(TIMEOUT_EXCEPTION, "Unable to rewind stream: timed out");
    let message = "Timed out while rewinding the request body";
    assert_create_rejects(throwing_rewind, &PhpArray::new(), &previous, message);
}

#[test]
fn test_streaming_request_body_rewind_failure_uses_fallback_message_when_message_empty() {
    let previous = throwable("RuntimeException", "");
    let message = "Failed to rewind the request body";
    assert_create_rejects(throwing_rewind, &PhpArray::new(), &previous, message);
}

/// A body without a size whose `__toString()` throws.
fn throwing_to_string(calls: &Arc<AtomicUsize>, thrown: &Value) -> FnMethods {
    let methods = FnMethods::new().get_size(|| Ok(None));
    methods.to_string(throwing(calls, thrown))
}

#[test]
fn test_body_as_string_request_body_read_error_propagates() {
    assert_error_propagates(throwing_to_string, &as_string(), "boom while reading");
}

#[test]
fn test_body_as_string_request_body_read_failure_rejects_as_request_exception() {
    let previous = throwable("Exception", "boom while reading");
    let message = "boom while reading";
    assert_create_rejects(throwing_to_string, &as_string(), &previous, message);
}

#[test]
fn test_body_as_string_request_body_read_failure_uses_fallback_message_when_message_empty() {
    let previous = throwable("RuntimeException", "");
    let message = "Failed to read the request body";
    assert_create_rejects(throwing_to_string, &as_string(), &previous, message);
}

#[rstest]
#[case::curl(with_curl)]
#[case::curl_multi(with_curl_multi)]
fn test_body_as_string_request_body_read_psr7_timeout_rejects_as_request_exception_through_curl_handlers(
    #[case] transfer: Transfer,
) {
    let calls = Arc::new(AtomicUsize::new(0));
    let previous = throwable(TIMEOUT_EXCEPTION, READ_TIMEOUT);
    let request = put(&[], payload_stream(throwing_to_string(&calls, &previous)));
    let thrown = expect_thrown(transfer(&request, &as_string()), REQUEST_EXCEPTION, "");
    let message = "Timed out while reading the request body";
    assert_body_failed(&thrown, &request, &previous, message);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

/// A body whose `getSize()` throws.
fn throwing_get_size(calls: &Arc<AtomicUsize>, thrown: &Value) -> FnMethods {
    FnMethods::new().get_size(throwing(calls, thrown))
}

#[test]
fn test_request_body_get_size_failure_uses_fallback_message_when_message_empty() {
    let previous = throwable("RuntimeException", "");
    let message = "Failed to determine the request body size";
    assert_create_rejects(throwing_get_size, &PhpArray::new(), &previous, message);
}

#[test]
fn test_request_body_get_size_timeout_rejects_as_request_exception() {
    let previous = throwable(
        TIMEOUT_EXCEPTION,
        "Unable to determine stream size: timed out",
    );
    let message = "Timed out while determining the request body size";
    assert_create_rejects(throwing_get_size, &PhpArray::new(), &previous, message);
}
