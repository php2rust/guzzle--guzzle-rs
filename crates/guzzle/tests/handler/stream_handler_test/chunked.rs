//! The tests of StreamHandlerTest.php on chunked bodies and
//! Transfer-Encoding.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use guzzle_psr7::exception::TIMEOUT_EXCEPTION;
use php2rs_compatibility_tools::value::stream::{fclose, stream_get_contents};
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::exception::{RESPONSE_TRANSFER_EXCEPTION, instance_of};
use php2rs_guzzle_guzzle::php::{callable, from_thrown};
use psr_http_message::{MessageInterface as _, ResponseInterface as _};
use rstest::rstest;

use super::{
    body, contents, create_response_of, default_handler, gzencode, raw, request, run, send,
    serve_raw, stream_of, url,
};
use crate::support::{arr, expect_thrown, thrown_message, transfer_exception};

const URL: &str = "http://127.0.0.1:8126/";
const CHUNKED_HEAD: &str = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
const ABC: &[u8] = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n";

fn streamed() -> PhpArray {
    arr([("stream", Value::Bool(true))])
}

#[test]
fn test_detaches_unread_streamed_chunked_body_with_php_decoding() {
    let server = serve_raw(ABC);
    let handler = default_handler();
    let response = send(&handler, &request("GET", &url(&server), &[]), &streamed());

    let resource = body(&response).detach().unwrap();
    assert_eq!(
        stream_get_contents(&resource, None, -1).unwrap().unwrap(),
        "abc"
    );
    fclose(&resource).unwrap();
}

#[test]
fn test_detaches_partially_read_streamed_chunked_body() {
    let server = serve_raw(ABC);
    let handler = default_handler();
    let response = send(&handler, &request("GET", &url(&server), &[]), &streamed());
    let body = body(&response);
    assert_eq!(body.read(1).unwrap(), "a");

    let resource = body.detach().unwrap();
    assert_eq!(
        stream_get_contents(&resource, None, -1).unwrap().unwrap(),
        "bc"
    );
    fclose(&resource).unwrap();
}

/// A chunked, gzip-encoded response of `encoded` in one chunk, without
/// the last chunk when `complete` is false.
fn chunked_gzip(encoded: &[u8], complete: bool) -> Vec<u8> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Encoding: gzip\r\n\r\n{:x}\r\n",
        encoded.len()
    );
    let end: &[u8] = if complete { b"\r\n0\r\n\r\n" } else { b"\r\n" };
    [head.as_bytes(), encoded, end].concat()
}

#[test]
fn test_decodes_chunked_transfer_before_gzip_content() {
    let encoded = gzencode(b"decoded");
    let server = serve_raw(&chunked_gzip(&encoded, true));
    let handler = default_handler();
    let options = arr([("decode_content", Value::Bool(true))]);
    let response = send(&handler, &request("GET", &url(&server), &[]), &options);

    assert!(!response.has_header(b"Transfer-Encoding"));
    assert!(!response.has_header(b"Content-Encoding"));
    assert_eq!(
        response.get_header_line(b"x-encoded-content-encoding"),
        "gzip"
    );
    assert_eq!(contents(&response), "decoded");
}

#[test]
fn test_rejects_truncated_chunked_gzip_content() {
    let encoded = gzencode("hello world\n".repeat(200).as_bytes());
    let truncated = &encoded[..encoded.len() / 2];
    let server = serve_raw(&chunked_gzip(truncated, false));
    let handler = default_handler();

    let options = arr([("decode_content", Value::Bool(true))]);
    let result = run(&handler, &request("GET", &url(&server), &[]), &options);
    let message = "Response body ended before the chunked body was complete";
    expect_thrown(result, RESPONSE_TRANSFER_EXCEPTION, message);
}

/// `validChunkedBodyProvider()`, each buffered and streamed.
#[rstest]
#[case::single_chunk("5\r\nhello\r\n0\r\n\r\n".to_owned(), "hello")]
#[case::uppercase_hex("A\r\n0123456789\r\n0\r\n\r\n".to_owned(), "0123456789")]
#[case::seventeen_digit_chunk_size("00000000000000005\r\nhello\r\n0\r\n\r\n".to_owned(), "hello")]
#[case::zero_padded_last_chunk("5\r\nhello\r\n000\r\n\r\n".to_owned(), "hello")]
#[case::only_last_chunk("0\r\n\r\n".to_owned(), "")]
#[case::chunk_extensions(
    "5;a=b\r\nhello\r\n6 ; c=\"d;e\"\r\n world\r\n0;z\r\n\r\n".to_owned(),
    "hello world"
)]
#[case::text_after_chunk_size("5x\r\nhello\r\n0\r\n\r\n".to_owned(), "hello")]
#[case::long_chunk_extension(format!("5;{}\r\nhello\r\n0\r\n\r\n", "a".repeat(20000)), "hello")]
#[case::bare_lf_line_endings("5\nhello\n6\n world\n0\n\n".to_owned(), "hello world")]
#[case::repeated_cr_after_chunk_data("5\r\nhello\r\r\n0\r\n\r\n".to_owned(), "hello")]
#[case::trailer_fields("5\r\nhello\r\n0\r\nX-A: 1\r\nX-B: 2\r\n\r\n".to_owned(), "hello")]
#[case::trailer_field_with_bare_lf("5\r\nhello\r\n0\r\nX-A: 1\n\n".to_owned(), "hello")]
#[case::trailer_field_with_leading_whitespace(
    "5\r\nhello\r\n0\r\n \tX-A: 1\r\n\r\n".to_owned(),
    "hello"
)]
#[case::longest_trailer_field(format!("5\r\nhello\r\n0\r\nX-A: {}\r\n\r\n", "a".repeat(4088)), "hello")]
#[case::bytes_after_the_final_crlf(
    "5\r\nhello\r\n0\r\n\r\n5\r\nworld\r\n0\r\n\r\n".to_owned(),
    "hello"
)]
fn test_decodes_chunked_response_bodies(
    #[case] wire_body: String,
    #[case] expected_body: &str,
    #[values(false, true)] stream: bool,
) {
    let server = serve_raw(&raw(CHUNKED_HEAD, wire_body.as_bytes()));
    let handler = default_handler();
    let options = arr([("stream", Value::Bool(stream))]);
    let response = send(&handler, &request("GET", &url(&server), &[]), &options);

    assert!(!response.has_header(b"Transfer-Encoding"));
    assert_eq!(contents(&response), expected_body);
}

const ENDED: &str = "Response body ended before the chunked body was complete";
const SIZE: &str = "Invalid chunked response body: invalid chunk size";
const DATA: &str = "Invalid chunked response body: missing CRLF after chunk data";
const TRAILER: &str = "Invalid chunked response body: invalid trailer section";

/// `invalidChunkedBodyProvider()`.
#[expect(clippy::too_many_lines, reason = "the cases of one provider")]
fn invalid_chunked_bodies() -> Vec<(&'static str, Vec<u8>, &'static str)> {
    let long_trailer = format!("5\r\nhello\r\n0\r\nX-A: {}\r\n\r\n", "a".repeat(4089));
    let long_section = format!(
        "5\r\nhello\r\n0\r\n{}\r\n",
        format!("X-A: {}\r\n", "a".repeat(4000)).repeat(77)
    );
    let largest = format!("{:x}\r\nhello", i64::MAX);
    let cases: Vec<(&str, String, &str)> = vec![
        ("empty body", String::new(), ENDED),
        ("missing last chunk", "5\r\nhello\r\n".into(), ENDED),
        ("ends in chunk data", "5\r\nhel".into(), ENDED),
        (
            "ends before CRLF after chunk data",
            "5\r\nhello".into(),
            ENDED,
        ),
        ("ends in chunk size", "5\r\nhello\r\n6".into(), ENDED),
        (
            "ends in chunk extension",
            "5\r\nhello\r\n6;a\r".into(),
            ENDED,
        ),
        ("ends after last chunk", "5\r\nhello\r\n0\r\n".into(), ENDED),
        ("ends in final CRLF", "5\r\nhello\r\n0\r\n\r".into(), ENDED),
        (
            "ends in trailer section",
            "5\r\nhello\r\n0\r\nX-A: 1\r\n".into(),
            ENDED,
        ),
        (
            "bare CR ends chunk size",
            "5\rhello\r\n0\r\n\r\n".into(),
            ENDED,
        ),
        ("largest chunk size", largest, ENDED),
        (
            "non-hex chunk size",
            "zz\r\nhello\r\n0\r\n\r\n".into(),
            SIZE,
        ),
        ("empty chunk size", "\r\nhello\r\n0\r\n\r\n".into(), SIZE),
        ("signed chunk size", "+5\r\nhello\r\n0\r\n\r\n".into(), SIZE),
        (
            "negative chunk size",
            "-5\r\nhello\r\n0\r\n\r\n".into(),
            SIZE,
        ),
        (
            "space before chunk size",
            " 5\r\nhello\r\n0\r\n\r\n".into(),
            SIZE,
        ),
        (
            "invalid later chunk size",
            "5\r\nhello\r\nzz\r\n world\r\n0\r\n\r\n".into(),
            SIZE,
        ),
        (
            "eighteen digit chunk size",
            "000000000000000005\r\nhello\r\n0\r\n\r\n".into(),
            SIZE,
        ),
        (
            "chunk size above the signed 64-bit range",
            "8000000000000000\r\nhello\r\n0\r\n\r\n".into(),
            SIZE,
        ),
        (
            "seventeen significant digits",
            "10000000000000000\r\nhello\r\n0\r\n\r\n".into(),
            SIZE,
        ),
        (
            "chunk data longer than its size",
            "5\r\nhello!\r\n0\r\n\r\n".into(),
            DATA,
        ),
        (
            "text instead of CRLF after chunk data",
            "5\r\nhelloXX0\r\n\r\n".into(),
            DATA,
        ),
        (
            "CR then text after chunk data",
            "5\r\nhello\rX\n0\r\n\r\n".into(),
            DATA,
        ),
        (
            "trailer field without colon",
            "5\r\nhello\r\n0\r\nbogus\r\n\r\n".into(),
            TRAILER,
        ),
        (
            "trailer field with NUL",
            "5\r\nhello\r\n0\r\nX-A: a\0b\r\n\r\n".into(),
            TRAILER,
        ),
        (
            "folded trailer field",
            "5\r\nhello\r\n0\r\nX-A: a\r\n b\r\n\r\n".into(),
            TRAILER,
        ),
        (
            "bare CR in trailer field",
            "5\r\nhello\r\n0\r\nX-A: a\rb\r\n\r\n".into(),
            TRAILER,
        ),
        ("trailer field too long", long_trailer, TRAILER),
        ("trailer section too long", long_section, TRAILER),
        (
            "text after final CR",
            "5\r\nhello\r\n0\r\n\rX".into(),
            TRAILER,
        ),
        (
            "second CR in final CRLF",
            "5\r\nhello\r\n0\r\n\r\r\n".into(),
            TRAILER,
        ),
        (
            "zero chunk followed by data",
            "0\r\nhello\r\n\r\n".into(),
            TRAILER,
        ),
    ];
    cases
        .into_iter()
        .map(|(name, body, message)| (name, body.into_bytes(), message))
        .collect()
}

#[test]
fn test_rejects_invalid_buffered_chunked_response_bodies() {
    for (name, wire_body, expected_message) in invalid_chunked_bodies() {
        let server = serve_raw(&raw(CHUNKED_HEAD, &wire_body));
        let handler = default_handler();

        let result = run(
            &handler,
            &request("GET", &url(&server), &[]),
            &PhpArray::new(),
        );
        let e = expect_thrown(result, RESPONSE_TRANSFER_EXCEPTION, "");
        assert_eq!(thrown_message(&e), expected_message, "{name}");
        let response = transfer_exception(&e).get_response().unwrap();
        assert_eq!(response.get_status_code(), 200, "{name}");
    }
}

#[test]
fn test_throws_when_reading_invalid_streamed_chunked_response_bodies() {
    for (name, wire_body, expected_message) in invalid_chunked_bodies() {
        let server = serve_raw(&raw(CHUNKED_HEAD, &wire_body));
        let handler = default_handler();
        let response = send(&handler, &request("GET", &url(&server), &[]), &streamed());
        let body = body(&response);

        let failure = loop {
            assert!(!body.eof(), "{name}: expected RuntimeException");
            if let Err(thrown) = body.read(8192) {
                break from_thrown(thrown);
            }
        };
        assert!(instance_of(&failure, "RuntimeException"), "{name}");
        assert!(!instance_of(&failure, TIMEOUT_EXCEPTION), "{name}");
        assert_eq!(thrown_message(&failure), expected_message, "{name}");
    }
}

/// `acceptedTransferEncodingProvider()`.
#[rstest]
#[case::mixed_case_chunked("Transfer-Encoding: ChUnKeD", "3\r\nabc\r\n0\r\n\r\n", "abc", "")]
#[case::empty_list_elements("Transfer-Encoding: , chunked,", "3\r\nabc\r\n0\r\n\r\n", "abc", "")]
#[case::identity_before_chunked(
    "Transfer-Encoding: identity, chunked",
    "3\r\nabc\r\n0\r\n\r\n",
    "abc",
    ""
)]
#[case::repeated_chunked(
    "Transfer-Encoding: chunked, chunked",
    "3\r\nabc\r\n0\r\n\r\n",
    "abc",
    ""
)]
#[case::split_identity_and_chunked(
    "Transfer-Encoding: identity\r\nTransfer-Encoding: chunked",
    "3\r\nabc\r\n0\r\n\r\n",
    "abc",
    ""
)]
#[case::identity_only("Transfer-Encoding: identity", "abc", "abc", "identity")]
#[case::empty_list("Transfer-Encoding: ,", "abc", "abc", ",")]
fn test_accepts_response_transfer_encodings(
    #[case] transfer_encoding_headers: &str,
    #[case] wire_body: &str,
    #[case] expected_body: &str,
    #[case] expected_header: &str,
) {
    let head = format!("HTTP/1.1 200 OK\r\n{transfer_encoding_headers}\r\n\r\n");
    let server = serve_raw(&raw(&head, wire_body.as_bytes()));
    let handler = default_handler();
    let response = send(
        &handler,
        &request("GET", &url(&server), &[]),
        &PhpArray::new(),
    );

    assert_eq!(
        response.get_header_line(b"Transfer-Encoding"),
        expected_header
    );
    assert_eq!(contents(&response), expected_body);
}

const UNSUPPORTED_GZIP: &str =
    "Invalid Transfer-Encoding response header: unsupported transfer coding \"gzip\"";
const NOT_FINAL: &str =
    "Invalid Transfer-Encoding response header: chunked is not the final transfer coding";

/// The wire body of `rejectedTransferEncodingProvider()`.
#[derive(Clone, Copy, Debug)]
enum Wire {
    /// `gzencode('abc')` in one chunk.
    ChunkedGzip,
    /// `gzencode('abc')`.
    Gzip,
    /// `3\r\nabc\r\n0\r\n\r\n`.
    Chunked,
    /// `gzencode("3\r\nabc\r\n0\r\n\r\n")`.
    GzipOfChunked,
}

impl Wire {
    fn bytes(self) -> Vec<u8> {
        let chunked = b"3\r\nabc\r\n0\r\n\r\n";
        match self {
            Self::ChunkedGzip => {
                let gzip = gzencode(b"abc");
                [
                    format!("{:x}\r\n", gzip.len()).as_bytes(),
                    &gzip,
                    b"\r\n0\r\n\r\n",
                ]
                .concat()
            }
            Self::Gzip => gzencode(b"abc"),
            Self::Chunked => chunked.to_vec(),
            Self::GzipOfChunked => gzencode(chunked),
        }
    }
}

/// `rejectedTransferEncodingProvider()`, each buffered and streamed.
#[rstest]
#[case::coding_before_chunked(
    "Transfer-Encoding: gzip, chunked",
    Wire::ChunkedGzip,
    UNSUPPORTED_GZIP
)]
#[case::split_coding_before_chunked(
    "Transfer-Encoding: gzip\r\nTransfer-Encoding: chunked",
    Wire::ChunkedGzip,
    UNSUPPORTED_GZIP
)]
#[case::coding_without_chunked("Transfer-Encoding: gzip", Wire::Gzip, UNSUPPORTED_GZIP)]
#[case::chunked_prefix(
    "Transfer-Encoding: chunkedx",
    Wire::Chunked,
    "Invalid Transfer-Encoding response header: unsupported transfer coding \"chunkedx\""
)]
#[case::chunked_parameter(
    "Transfer-Encoding: chunked;q=1",
    Wire::Chunked,
    "Invalid Transfer-Encoding response header: unsupported transfer coding \"chunked;q=1\""
)]
#[case::quoted_chunked(
    "Transfer-Encoding: \"chunked\"",
    Wire::Chunked,
    "Invalid Transfer-Encoding response header: unsupported transfer coding \"\"chunked\"\""
)]
#[case::coding_after_chunked("Transfer-Encoding: chunked, gzip", Wire::GzipOfChunked, NOT_FINAL)]
#[case::identity_after_chunked("Transfer-Encoding: chunked, identity", Wire::Chunked, NOT_FINAL)]
#[case::split_coding_after_chunked(
    "Transfer-Encoding: chunked\r\nTransfer-Encoding: gzip",
    Wire::GzipOfChunked,
    UNSUPPORTED_GZIP
)]
fn test_rejects_unsupported_response_transfer_encodings(
    #[case] transfer_encoding_headers: &str,
    #[case] wire_body: Wire,
    #[case] expected_message: &str,
    #[values(false, true)] stream: bool,
) {
    let head = format!("HTTP/1.1 200 OK\r\n{transfer_encoding_headers}\r\n\r\n");
    let server = serve_raw(&raw(&head, &wire_body.bytes()));
    let handler = default_handler();
    let on_headers_called = Arc::new(AtomicBool::new(false));
    let called = Arc::clone(&on_headers_called);

    let options = arr([
        ("stream", Value::Bool(stream)),
        (
            "on_headers",
            callable(move |_| {
                called.store(true, Ordering::SeqCst);
                Ok(Value::Null)
            }),
        ),
    ]);
    let result = run(&handler, &request("GET", &url(&server), &[]), &options);
    let e = expect_thrown(result, RESPONSE_TRANSFER_EXCEPTION, "");
    assert_eq!(thrown_message(&e), expected_message);
    let response = transfer_exception(&e).get_response().unwrap();
    assert_eq!(response.get_body().to_php_string().unwrap(), "");

    assert!(!on_headers_called.load(Ordering::SeqCst));
}

#[test]
fn test_rejects_chunked_response_with_content_length_over_the_wire() {
    let server = serve_raw(
        b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n",
    );
    let handler = default_handler();

    let result = run(
        &handler,
        &request("GET", &url(&server), &[]),
        &PhpArray::new(),
    );
    let e = expect_thrown(result, RESPONSE_TRANSFER_EXCEPTION, "");
    assert_eq!(
        thrown_message(&e),
        "A response must not contain both Content-Length and Transfer-Encoding"
    );
    let response = transfer_exception(&e).get_response().unwrap();
    assert_eq!(response.get_header_line(b"Content-Length"), "3");
    assert_eq!(response.get_header_line(b"Transfer-Encoding"), "chunked");
}

/// `createResponse()` of `rawbytes` that declares 10 bytes.
fn assert_short_raw_body_throws(encoding: &str, decode: bool) {
    let request = request("GET", URL, &[]);
    let content_encoding = format!("Content-Encoding: {encoding}");
    let headers = [
        "HTTP/1.1 200 OK",
        content_encoding.as_str(),
        "Content-Length: 10",
    ];

    let options = arr([("decode_content", Value::Bool(decode))]);
    let result = create_response_of(&request, &options, stream_of("rawbytes"), &headers);
    let e = expect_thrown(result, RESPONSE_TRANSFER_EXCEPTION, "");
    assert_eq!(
        transfer_exception(&e)
            .get_response()
            .unwrap()
            .get_status_code(),
        200
    );
}

#[test]
fn test_short_raw_body_with_unsupported_encoding_and_decode_on_throws() {
    assert_short_raw_body_throws("br", true);
}

#[test]
fn test_short_raw_body_with_gzip_encoding_and_decode_off_throws() {
    assert_short_raw_body_throws("gzip", false);
}
