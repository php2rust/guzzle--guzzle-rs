//! Upstream: guzzlehttp/guzzle tests/Handler/RequestFramingTest.php

use std::sync::Arc;

use guzzle_psr7::Request;
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::no_seek_stream::NoSeekStream;
use guzzle_psr7::utils::{StreamSource, stream_for};
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Thrown, Value};
use php2rs_guzzle_guzzle::exception::{REQUEST_EXCEPTION, instance_of};
use php2rs_guzzle_guzzle::handler::request_framing::RequestFraming;
use psr_http_message::{MessageInterface, RequestInterface, Stream as PsrStream};
use rstest::rstest;

use crate::support::{
    arr, expect_thrown, list, same_request, strings, thrown_message, transfer_exception,
};

fn string_stream(body: &str) -> PsrStream {
    stream_for(body.into(), &PhpArray::new()).unwrap()
}

/// `FnStream::decorate(Utils::streamFor($body), $methods)`.
fn fn_stream(body: &str, methods: FnMethods) -> PsrStream {
    FnStream::decorate(&string_stream(body), methods)
}

/// Methods of a stream that does not know its size.
fn unknown_size() -> FnMethods {
    FnMethods::new().get_size(|| Ok(None))
}

/// `new Request($method, 'https://example.com', $headers, $body, $protocol)`.
fn request(method: &str, headers: &PhpArray, body: PsrStream, protocol: &str) -> Request {
    let (method, protocol) = (method.as_bytes(), protocol.as_bytes());
    let body = Some(StreamSource::Stream(body));
    Request::new(method, "https://example.com", headers, body, protocol).unwrap()
}

/// `new Request('PUT', 'https://example.com', $headers, $body)`.
fn put(headers: &[(&str, &str)], body: PsrStream) -> Request {
    request("PUT", &strings(headers), body, "1.1")
}

fn content_length(request: &Request) -> Vec<String> {
    let values = request.get_header(b"Content-Length");
    values.iter().map(ToString::to_string).collect()
}

#[rstest]
#[case::known_get_body("GET", arr([]))]
#[case::equivalent_content_lengths("PUT", arr([("Content-Length", list(&["0003", "3"]))]))]
#[case::equivalent_comma_content_lengths("PUT", strings(&[("Content-Length", "0003, 3")]))]
#[case::known_body_with_provisional_chunked("PUT", strings(&[("Transfer-Encoding", "ChUnKeD")]))]
fn test_analyzes_accepted_framing(#[case] method: &str, #[case] headers: PhpArray) {
    let request = request(method, &headers, string_stream("abc"), "1.1");
    let framing = RequestFraming::analyze(&request, true).unwrap();
    assert_eq!(framing.body_size, Some(3));
    assert_eq!(framing.content_length, Some(3));
    assert_eq!(content_length(&framing.request), ["3"]);
    assert!(!framing.request.has_header(b"Transfer-Encoding"));
}

const BOTH: &str = "must not contain both Content-Length and Transfer-Encoding";
const MISMATCH: &str = "Content-Length does not match the request body size";
const UNSUPPORTED: &str = "Unsupported Transfer-Encoding request header";

#[rstest]
#[case::malformed_content_length(
    strings(&[("Content-Length", "3x")]),
    "abc",
    "1.1",
    "Invalid Content-Length request header"
)]
#[case::content_length_and_transfer_encoding(
    strings(&[("Content-Length", "3"), ("Transfer-Encoding", "chunked")]),
    "abc",
    "1.1",
    BOTH
)]
#[case::zero_content_length_and_transfer_encoding(
    strings(&[("Content-Length", "0"), ("Transfer-Encoding", "chunked")]),
    "",
    "1.1",
    BOTH
)]
#[case::known_length_mismatch(strings(&[("Content-Length", "2")]), "abc", "1.1", MISMATCH)]
#[case::declared_length_longer_than_known_body(
    strings(&[("Content-Length", "4")]),
    "abc",
    "1.1",
    MISMATCH
)]
#[case::unsupported_transfer_coding(
    strings(&[("Transfer-Encoding", "gzip")]),
    "abc",
    "1.1",
    UNSUPPORTED
)]
#[case::transfer_coding_chain(
    strings(&[("Transfer-Encoding", "gzip, chunked")]),
    "abc",
    "1.1",
    UNSUPPORTED
)]
#[case::repeated_chunked(
    arr([("Transfer-Encoding", list(&["chunked", "chunked"]))]),
    "abc",
    "1.1",
    UNSUPPORTED
)]
#[case::chunked_on_http2(
    strings(&[("Transfer-Encoding", "chunked")]),
    "abc",
    "2",
    UNSUPPORTED
)]
fn test_rejects_invalid_framing(
    #[case] headers: PhpArray,
    #[case] body: &str,
    #[case] protocol: &str,
    #[case] message: &str,
) {
    let request = request("PUT", &headers, string_stream(body), protocol);
    let result = RequestFraming::analyze(&request, true);
    let e = expect_thrown(result, REQUEST_EXCEPTION, message);
    // assertEquals(): the order of the headers does not matter.
    let actual = transfer_exception(&e).get_request();
    let sorted = |request: &Request| {
        let mut headers = request.get_headers();
        headers.sort_by(|(a, _), (b, _)| a.as_bytes().cmp(b.as_bytes()));
        headers
    };
    assert_eq!(sorted(actual), sorted(&request));
    assert_eq!(actual.get_method(), request.get_method());
    assert!(Arc::ptr_eq(&actual.get_uri(), &request.get_uri()));
    assert!(Arc::ptr_eq(&actual.get_body(), &request.get_body()));
}

#[test]
fn test_rejects_unknown_size_http10_body_without_content_length() {
    let body = fn_stream("abc", unknown_size());
    let request = request("PUT", &PhpArray::new(), body, "1.0");
    expect_thrown(
        RequestFraming::analyze(&request, true),
        REQUEST_EXCEPTION,
        "An unknown-size HTTP/1.0 request body requires Content-Length",
    );
}

#[rstest]
#[case::get("GET", false)]
#[case::post("POST", true)]
#[case::put("PUT", true)]
fn test_adds_zero_content_length_only_for_empty_put_and_post(
    #[case] method: &str,
    #[case] has_length: bool,
) {
    let method = method.as_bytes();
    let headers = PhpArray::new();
    let request = Request::new(method, "https://example.com", &headers, None, b"1.1").unwrap();
    let framing = RequestFraming::analyze(&request, true).unwrap();
    assert_eq!(framing.request.has_header(b"Content-Length"), has_length);
    assert_eq!(framing.content_length, has_length.then_some(0));
}

#[test]
fn test_accepts_unknown_body_with_mixed_case_chunked() {
    let body = fn_stream("abc", unknown_size());
    let request = put(&[("Transfer-Encoding", "ChUnKeD")], body);
    let framing = RequestFraming::analyze(&request, true).unwrap();
    assert_eq!(framing.body_size, None);
    assert_eq!(framing.content_length, None);
    assert!(!framing.request.has_header(b"Transfer-Encoding"));
}

#[test]
fn test_rejects_unrepresentable_content_length() {
    let headers = [("Content-Length", "92233720368547758070")];
    let request = put(&headers, string_stream(""));
    let result = RequestFraming::analyze(&request, true);
    let e = expect_thrown(result, REQUEST_EXCEPTION, "");
    assert_eq!(
        thrown_message(&e),
        "Content-Length exceeds the maximum integer size supported on this platform"
    );
    let e = transfer_exception(&e);
    assert!(same_request(&request, e.get_request()));
    assert!(instance_of(e.get_previous().unwrap(), "OverflowException"));
}

#[test]
fn test_uses_remaining_size_for_positioned_non_seekable_body() {
    let body = string_stream("abcdef");
    body.read(2).unwrap();
    let request = put(&[], NoSeekStream::new(body));
    let framing = RequestFraming::analyze(&request, true).unwrap();
    assert_eq!(framing.body_size, Some(4));
    assert_eq!(content_length(&framing.request), ["4"]);
    assert_eq!(framing.materialize().unwrap().as_bytes(), b"cdef");
}

#[test]
fn test_uses_total_size_for_positioned_seekable_body() {
    let body = string_stream("abcdef");
    body.read(2).unwrap();
    let framing = RequestFraming::analyze(&put(&[], body), true).unwrap();
    assert_eq!(framing.body_size, Some(6));
    assert_eq!(content_length(&framing.request), ["6"]);
}

#[test]
fn test_treats_failed_non_seekable_tell_as_unknown_size() {
    let methods = FnMethods::new()
        .is_seekable(|| Ok(false))
        .tell(|| Err(Thrown::new("RuntimeException", "position unavailable", 0)));
    let request = put(&[], fn_stream("abc", methods));
    assert_eq!(RequestFraming::body_size(&request).unwrap(), None);
}

#[rstest]
#[case::negative(-1)]
#[case::past_end(4)]
fn test_rejects_position_outside_known_non_seekable_body(#[case] position: i64) {
    let methods = FnMethods::new()
        .is_seekable(|| Ok(false))
        .tell(move || Ok(position));
    expect_thrown(
        RequestFraming::body_size(&put(&[], fn_stream("abc", methods))),
        REQUEST_EXCEPTION,
        "The request body position is outside the stream size",
    );
}

#[test]
fn test_rejects_negative_body_size() {
    let body = fn_stream("abc", FnMethods::new().get_size(|| Ok(Some(-1))));
    let request = put(&[], body);
    let e = expect_thrown(RequestFraming::body_size(&request), REQUEST_EXCEPTION, "");
    assert_eq!(thrown_message(&e), "Request body size must not be negative");
    let e = transfer_exception(&e);
    assert!(same_request(&request, e.get_request()));
    assert!(instance_of(e.get_previous().unwrap(), "RuntimeException"));
}

#[test]
fn test_head_canonicalizes_length_and_strips_transfer_encoding_without_probing_body() {
    let methods = FnMethods::new().get_size(|| panic!("body must not be probed"));
    let headers = arr([
        ("Content-Length", list(&["0003", "3"])),
        ("Transfer-Encoding", Value::from("gzip")),
    ]);
    let request = request("HEAD", &headers, fn_stream("abc", methods), "1.1");
    let framing = RequestFraming::analyze(&request, false).unwrap();
    assert_eq!(content_length(&framing.request), ["3"]);
    assert!(!framing.request.has_header(b"Transfer-Encoding"));
    assert_eq!(framing.body_size, None);
    assert_eq!(framing.content_length, Some(3));
}

#[test]
fn test_materializes_only_declared_boundary() {
    let source = string_stream("abcdef");
    let body = FnStream::decorate(&source, unknown_size());
    let request = put(&[("Content-Length", "3")], body);
    let framing = RequestFraming::analyze(&request, true).unwrap();
    assert_eq!(framing.materialize().unwrap().as_bytes(), b"abc");
    assert_eq!(source.get_contents().unwrap().as_bytes(), b"def");
}

/// Materializes three declared bytes of this body, which must throw.
#[track_caller]
fn assert_not_materialized(body: PsrStream, message: &str) {
    let request = put(&[("Content-Length", "3")], body);
    let framing = RequestFraming::analyze(&request, true).unwrap();
    expect_thrown(framing.materialize(), REQUEST_EXCEPTION, message);
}

#[test]
fn test_rejects_premature_end_while_materializing() {
    assert_not_materialized(
        fn_stream("ab", unknown_size()),
        "Request body ended before the declared Content-Length was reached",
    );
}

#[test]
fn test_rejects_stream_returning_more_than_requested() {
    let methods = unknown_size()
        .is_seekable(|| Ok(false))
        .read(|_| Ok(PhpString::from("abcd")));
    assert_not_materialized(
        fn_stream("", methods),
        "Request body stream returned more bytes than requested",
    );
}

#[test]
fn test_zero_boundary_does_not_touch_body() {
    let methods = unknown_size()
        .is_seekable(|| panic!("The body must not be inspected past its unknown size"))
        .rewind(|| panic!("The body must not be rewound"))
        .read(|_| panic!("The body must not be read"));
    let request = put(&[("Content-Length", "0")], fn_stream("abc", methods));
    let framing = RequestFraming::analyze(&request, true).unwrap();
    assert_eq!(framing.materialize().unwrap().as_bytes(), b"");
}

#[test]
fn test_cannot_be_serialized() {
    let framing = RequestFraming::analyze(&put(&[], string_stream("abc")), true).unwrap();
    let thrown = framing.serialize().unwrap_err();
    assert_eq!(thrown.class, "LogicException");
    let message = format!("{} should never be serialized", RequestFraming::CLASS);
    assert_eq!(thrown.message, message.as_str());
}

#[test]
fn test_canonicalizes_content_length_before_inspecting_body_size() {
    let failing = FnMethods::new()
        .get_size(|| Err(Thrown::new("RuntimeException", "Cannot determine size", 0)));
    let request = put(&[("Content-Length", "0003, 3")], fn_stream("abc", failing));

    let result = RequestFraming::analyze(&request, true);
    let e = expect_thrown(result, REQUEST_EXCEPTION, "");
    assert_eq!(thrown_message(&e), "Cannot determine size");
    assert_eq!(content_length(transfer_exception(&e).get_request()), ["3"]);
}
