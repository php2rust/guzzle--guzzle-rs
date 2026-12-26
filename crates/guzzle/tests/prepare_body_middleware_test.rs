//! Upstream: guzzlehttp/guzzle tests/PrepareBodyMiddlewareTest.php

use std::sync::atomic::{AtomicU32, Ordering};

use guzzle_promises::exception::Throws;
use guzzle_psr7::Request;
use guzzle_psr7::exception::TIMEOUT_EXCEPTION;
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::no_seek_stream::NoSeekStream;
use guzzle_psr7::utils::{StreamSource, stream_for, try_fopen};
use php2rs_compatibility_tools::value::{PhpArray, Thrown, Value};
use php2rs_guzzle_guzzle::exception::REQUEST_EXCEPTION;
use php2rs_guzzle_guzzle::handler::request_framing::RequestFraming;
use php2rs_guzzle_guzzle::middleware;
use php2rs_guzzle_guzzle::php::{as_request, callable, request_value, to_thrown};
use psr_http_message::{MessageInterface, Stream as PsrStream};
use rstest::rstest;

use crate::support::{
    arr, expect_thrown, mock, res, same_object, same_request, send, stack_of, status, strings,
    throwable, thrown_message, transfer_exception,
};

fn string_stream(body: &str) -> PsrStream {
    stream_for(body.into(), &PhpArray::new()).unwrap()
}

/// `Psr7\Utils::streamFor(\fopen(__DIR__.'/../composer.json', 'r'))`: this
/// repository's upstream copy of composer.json.
fn composer_json() -> PsrStream {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../upstream/guzzlehttp/guzzle/composer.json"
    );
    let file = try_fopen(path.as_bytes(), b"r").unwrap();
    stream_for(StreamSource::Value(Value::Resource(file)), &PhpArray::new()).unwrap()
}

fn request(
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: PsrStream,
    version: &str,
) -> Request {
    Request::new(
        method.as_bytes(),
        uri,
        &strings(headers),
        Some(StreamSource::Stream(body)),
        version.as_bytes(),
    )
    .unwrap()
}

/// Sends the request through `prepareBody()`: the response of a handler
/// that checks the request it gets.
fn prepare(
    request: Request,
    options: PhpArray,
    check: impl Fn(&Request) + Send + Sync + 'static,
) -> Throws<Value> {
    let handler = mock(&[callable(move |arguments| {
        check(as_request(&arguments[0]).unwrap());
        Ok(res(200))
    })]);
    let stack = stack_of(Value::Object(handler), &[middleware::prepare_body()]);
    let composed = stack.resolve().unwrap();
    send(&composed, request_value(request), options)?.wait(true)
}

fn header(request: &Request, name: &str) -> String {
    request.get_header_line(name.as_bytes()).to_string()
}

#[rstest]
fn test_adds_content_length_when_missing_and_possible(
    #[values("GET", "PUT", "POST")] method: &str,
    #[values("Test", "")] body: &'static str,
) {
    let request = request(
        method,
        "http://www.google.com",
        &[],
        string_stream(body),
        "1.1",
    );
    let response = prepare(request, PhpArray::new(), move |request| {
        if body.is_empty() {
            assert!(!request.has_header(b"Content-Length"));
        } else {
            assert_eq!(header(request, "Content-Length"), body.len().to_string());
        }
    });
    assert_eq!(status(&response.unwrap()), 200);
}

#[rstest]
#[case::http_1_0("1.0", false)]
#[case::http_1_1("1.1", true)]
#[case::http_2("2", false)]
#[case::http_3("3", false)]
fn test_adds_transfer_encoding_only_for_http11_unknown_body(
    #[case] protocol: &str,
    #[case] chunked: bool,
) {
    let body = FnStream::decorate(
        &string_stream("foo"),
        FnMethods::new().get_size(|| Ok(None)),
    );
    let request = request("PUT", "http://www.google.com", &[], body, protocol);
    let response = prepare(request, PhpArray::new(), move |request| {
        assert!(!request.has_header(b"Content-Length"));
        assert_eq!(request.has_header(b"Transfer-Encoding"), chunked);
        let expected = if chunked { "chunked" } else { "" };
        assert_eq!(header(request, "Transfer-Encoding"), expected);
    });
    assert_eq!(status(&response.unwrap()), 200);
}

#[test]
fn test_uses_remaining_size_for_positioned_non_seekable_body() {
    let body = string_stream("payload");
    body.read(2).unwrap();
    let body = NoSeekStream::new(body);
    let request = request("PUT", "http://example.com", &[], body, "1.1");
    prepare(request, PhpArray::new(), |request| {
        assert_eq!(header(request, "Content-Length"), "5");
    })
    .unwrap();
}

#[test]
fn test_final_analysis_replaces_provisional_chunked_when_size_becomes_known() {
    let calls = AtomicU32::new(0);
    let methods = FnMethods::new().is_seekable(|| Ok(false)).tell(move || {
        if calls.fetch_add(1, Ordering::Relaxed) == 0 {
            return Err(Thrown::new(
                "RuntimeException",
                "temporarily unavailable",
                0,
            ));
        }
        Ok(0)
    });
    let body = FnStream::decorate(&string_stream("abc"), methods);
    let request = request("PUT", "http://example.com", &[], body, "1.1");
    prepare(request, PhpArray::new(), |request| {
        assert_eq!(header(request, "Transfer-Encoding"), "chunked");
        let framing = RequestFraming::analyze(request, true).unwrap();
        assert_eq!(header(&framing.request, "Content-Length"), "3");
        assert!(!framing.request.has_header(b"Transfer-Encoding"));
    })
    .unwrap();
}

#[test]
fn test_adds_content_type_when_missing_and_possible() {
    let request = request("PUT", "http://www.google.com", &[], composer_json(), "1.1");
    let response = prepare(request, PhpArray::new(), |request| {
        assert_eq!(header(request, "Content-Type"), "application/json");
        assert!(request.has_header(b"Content-Length"));
    });
    assert_eq!(status(&response.unwrap()), 200);
}

#[rstest]
#[case(Value::Bool(true), "100-Continue")]
#[case(Value::Bool(false), "")]
#[case(Value::Int(10), "100-Continue")]
#[case(Value::Int(500_000), "")]
fn test_adds_expect(#[case] value: Value, #[case] result: &'static str) {
    let request = request("PUT", "http://www.google.com", &[], composer_json(), "1.1");
    let response = prepare(request, arr([("expect", value)]), move |request| {
        assert_eq!(request.has_header(b"Expect"), !result.is_empty());
        assert_eq!(header(request, "Expect"), result);
    });
    assert_eq!(status(&response.unwrap()), 200);
}

#[rstest]
#[case("1.0")]
#[case("2")]
#[case("2.0")]
#[case("3")]
#[case("3.0")]
fn test_does_not_add_expect_for_protocols_that_do_not_support_it(#[case] version: &str) {
    let request = request(
        "PUT",
        "http://www.google.com",
        &[],
        composer_json(),
        version,
    );
    let options = arr([("expect", Value::Bool(true))]);
    let response = prepare(request, options, |request| {
        assert!(!request.has_header(b"Expect"));
    });
    assert_eq!(status(&response.unwrap()), 200);
}

#[test]
fn test_ignores_if_expect_is_present() {
    let request = request(
        "PUT",
        "http://www.google.com",
        &[("Expect", "Foo")],
        composer_json(),
        "1.1",
    );
    let options = arr([("expect", Value::Bool(true))]);
    let response = prepare(request, options, |request| {
        assert_eq!(header(request, "Expect"), "Foo");
        assert_eq!(request.get_header(b"Expect").len(), 1);
    });
    assert_eq!(status(&response.unwrap()), 200);
}

/// Prepares a request with a body whose `getSize()` throws: the request
/// and the result.
fn prepare_unsized(previous: &Value) -> (Request, Throws<Value>) {
    let thrown = to_thrown(previous);
    let methods = FnMethods::new().get_size(move || Err(thrown.clone()));
    let body = FnStream::decorate(&string_stream("payload"), methods);
    let request = request("POST", "http://example.com", &[], body, "1.1");
    let result = prepare(request.clone(), PhpArray::new(), |_| {
        panic!("The request should fail before reaching the handler.")
    });
    (request, result)
}

#[rstest]
#[case::timeout(
    throwable(TIMEOUT_EXCEPTION, "Unable to determine stream size: timed out"),
    "Timed out while determining the request body size"
)]
#[case::empty_message(
    throwable("RuntimeException", ""),
    "Failed to determine the request body size"
)]
#[case::custom_message(
    throwable("RuntimeException", "cannot stat custom stream"),
    "cannot stat custom stream"
)]
fn test_request_body_get_size_failure_uses_expected_message(
    #[case] previous: Value,
    #[case] expected: &str,
) {
    let (request, result) = prepare_unsized(&previous);
    let thrown = expect_thrown(result, REQUEST_EXCEPTION, "");
    assert_eq!(thrown_message(&thrown), expected);
    let exception = transfer_exception(&thrown);
    assert!(same_request(&request, exception.get_request()));
    assert!(same_object(&previous, exception.get_previous()));
}

#[test]
fn test_request_body_get_size_error_propagates() {
    let previous = throwable("Error", "custom stream bug");
    let (_, result) = prepare_unsized(&previous);
    let thrown = expect_thrown(result, "Error", "");
    assert!(same_object(&previous, Some(&thrown)));
}
