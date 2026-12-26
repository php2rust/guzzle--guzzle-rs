//! The tests of StreamHandlerTest.php on `decode_content`.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::utils::stream_for;
use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::value::stream::{fopen, fwrite, rewind};
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Value};
use php2rs_guzzle_guzzle::exception::{
    RESPONSE_EXCEPTION, RESPONSE_TRANSFER_EXCEPTION, instance_of,
};
use php2rs_guzzle_guzzle::handler::clock;
use php2rs_guzzle_guzzle::handler::stream_handler::Transport;
use php2rs_guzzle_guzzle::php::{as_response, callable, from_thrown};
use psr_http_message::{MessageInterface as _, ResponseInterface as _, Stream};
use rstest::rstest;

use super::{
    binary_response, body, contents, create_response, create_response_of, default_handler,
    gzcompress, gzdeflate, gzencode, raw, request, run, send, serve, serve_raw, url,
};
use crate::server::Server;
use crate::support::{arr, expect_thrown, thrown_message, transfer_exception};

fn decode() -> PhpArray {
    arr([("decode_content", Value::Bool(true))])
}

/// A server with a response of `content` in `coding`.
fn serve_encoded(coding: &str, content: &[u8]) -> Server {
    let length = content.len().to_string();
    serve(&[binary_response(
        200,
        &[("Content-Encoding", coding), ("Content-Length", &length)],
        content,
    )])
}

/// `Psr7\Utils::streamFor($bytes)`.
fn stream_of_bytes(bytes: &[u8]) -> Stream {
    stream_for(bytes.into(), &PhpArray::new()).unwrap()
}

/// `createResponse()` that fulfills: its response.
#[track_caller]
fn respond(options: &PhpArray, stream: Transport, headers: &[&str]) -> Response {
    let request = request("GET", "http://example.com", &[]);
    let response = create_response(&request, options, stream, headers);
    let response = response.unwrap().wait(true).unwrap();
    as_response(&response).unwrap().clone()
}

/// A `php://temp` resource with `data`, rewound.
fn temp_resource(data: &[u8]) -> Transport {
    let resource = fopen(b"php://temp", b"r+").unwrap().unwrap();
    fwrite(&resource, data).unwrap();
    rewind(&resource).unwrap();
    Transport::Resource(resource)
}

/// The length of `bytes` as a header value.
fn length_of(bytes: &[u8]) -> String {
    bytes.len().to_string()
}

#[test]
fn test_automatically_decompress_gzip() {
    let server = serve_encoded("gzip", &gzencode(b"test"));
    let handler = default_handler();
    let response = send(&handler, &request("GET", &url(&server), &[]), &decode());
    assert_eq!(contents(&response), "test");
    assert!(!response.has_header(b"content-encoding"));
    assert!(
        !response.has_header(b"content-length")
            || response.get_header_line(b"content-length").to_string()
                == body(&response).get_size().unwrap().unwrap().to_string()
    );
}

/// `contentCodingCaseProvider()`.
#[rstest]
#[case::upper_gzip("GZIP", gzencode(b"test"))]
#[case::mixed_gzip("Gzip", gzencode(b"test"))]
#[case::lower_x_gzip("x-gzip", gzencode(b"test"))]
#[case::upper_x_gzip("X-GZIP", gzencode(b"test"))]
#[case::upper_deflate("DEFLATE", gzcompress(b"test"))]
#[case::upper_raw_deflate("DEFLATE", gzdeflate(b"test"))]
fn test_automatically_decompresses_content_codings_case_insensitively(
    #[case] coding: &str,
    #[case] content: Vec<u8>,
) {
    let server = serve_encoded(coding, &content);
    let handler = default_handler();
    let response = send(&handler, &request("GET", &url(&server), &[]), &decode());
    assert_eq!(contents(&response), "test");
    assert!(!response.has_header(b"content-encoding"));
    assert_eq!(
        response.get_header(b"x-encoded-content-encoding"),
        [PhpString::from(coding)]
    );
}

/// `undecodedContentCodingProvider()`.
#[rstest]
#[case::br("br")]
#[case::list("gzip, identity")]
fn test_leaves_other_content_codings_encoded(#[case] coding: &str) {
    let content = gzencode(b"test");
    let server = serve_encoded(coding, &content);
    let handler = default_handler();
    let response = send(&handler, &request("GET", &url(&server), &[]), &decode());
    assert_eq!(
        body(&response).to_php_string().unwrap().as_bytes(),
        content.as_slice()
    );
    assert_eq!(response.get_header_line(b"content-encoding"), coding);
    assert!(!response.has_header(b"x-encoded-content-encoding"));
}

/// `streamOptionProvider()`.
#[rstest]
#[case::buffered(false)]
#[case::streamed(true)]
fn test_decoded_gzip_larger_than_encoded_returns_full_body_and_drops_content_length(
    #[case] stream: bool,
) {
    let decoded = "A".repeat(1000);
    let gzip = gzencode(decoded.as_bytes());

    let length = format!("Content-Length: {}", gzip.len());
    let headers = ["HTTP/1.1 200 OK", "Content-Encoding: gzip", length.as_str()];

    let options = arr([
        ("decode_content", Value::Bool(true)),
        ("stream", Value::Bool(stream)),
    ]);
    let response = respond(&options, temp_resource(&gzip), &headers);

    assert_eq!(response.get_status_code(), 200);
    assert_eq!(contents(&response), decoded);
    assert!(!response.has_header(b"Content-Length"));
    assert_eq!(
        response.get_header_line(b"x-encoded-content-length"),
        length_of(&gzip).as_str()
    );
}

#[test]
fn test_streamed_decoded_response_rejects_short_encoded_content_length() {
    let gzip = gzencode(b"decoded");
    let declared_length = (gzip.len() + 1).to_string();

    let length = format!("Content-Length: {declared_length}");
    let headers = ["HTTP/1.1 200 OK", "Content-Encoding: gzip", length.as_str()];

    let options = arr([
        ("decode_content", Value::Bool(true)),
        ("stream", Value::Bool(true)),
    ]);
    let response = respond(
        &options,
        Transport::Stream(stream_of_bytes(&gzip)),
        &headers,
    );

    assert!(!response.has_header(b"Content-Length"));
    assert_eq!(
        response.get_header_line(b"x-encoded-content-length"),
        declared_length.as_str()
    );

    let e = from_thrown(body(&response).get_contents().unwrap_err());
    assert!(instance_of(&e, "RuntimeException"));
    assert_eq!(
        thrown_message(&e),
        "Response body ended before the declared Content-Length was reached"
    );
}

/// `new Request('GET', $uri, [], null, $version)`.
fn request_in(uri: &str, version: &str) -> Request {
    Request::new(b"GET", uri, &PhpArray::new(), None, version.as_bytes()).unwrap()
}

fn streamed_gzip_options() -> PhpArray {
    arr([
        ("decode_content", Value::Bool(true)),
        ("stream", Value::Bool(true)),
        ("read_timeout", Value::Int(10)),
    ])
}

/// `streamedGzipProtocolVersionProvider()`. The test server only uses
/// chunked transfer coding for HTTP/1.1.
#[rstest]
#[case::close_delimited("1.0")]
#[case::chunked("1.1")]
fn test_reads_streamed_gzip_response_as_it_arrives(#[case] protocol_version: &str) {
    let server = Server::start();
    let uri = format!("{}guzzle-server/drip-timeout-gzip", url(&server));
    let request = request_in(&uri, protocol_version);
    let response = send(&default_handler(), &request, &streamed_gzip_options());
    let body = body(&response);
    let expected = "hi there ... this gzip body arrives slowly\n".repeat(64);

    let first = body.read(8192).unwrap();
    assert_ne!(first, "");
    assert!(first.len() < expected.len());
    let rest = body.get_contents().unwrap();
    assert_eq!(format!("{first}{rest}"), expected);
    body.close().unwrap();
}

#[rstest]
#[case::close_delimited("1.0")]
#[case::chunked("1.1")]
fn test_reads_streamed_gzip_bytes_that_arrived_with_the_headers(#[case] protocol_version: &str) {
    let server = Server::start();
    let uri = format!("{}guzzle-server/read-timeout-gzip", url(&server));
    let request = request_in(&uri, protocol_version);
    let response = send(&default_handler(), &request, &streamed_gzip_options());
    let body = body(&response);

    // The server sends the headers and half of the body together, then
    // stalls for 60 seconds.
    let start = clock::now();
    let first = body.read(8192).unwrap();
    assert!(clock::now() - start < 5.0);
    assert_ne!(first, "");
    let expected = "hi there ... this gzip body never finishes\n".repeat(64);
    assert!(expected.as_bytes().starts_with(first.as_bytes()));
    body.close().unwrap();
}

/// The bodies of `invalidCompressedBodyProvider()`.
#[derive(Clone, Copy, Debug)]
enum Invalid {
    RawDeflate,
    NotCompressed,
    BadChecksum,
}

impl Invalid {
    fn bytes(self) -> Vec<u8> {
        let decoded = "payload-".repeat(100);
        match self {
            Self::RawDeflate => gzdeflate(decoded.as_bytes()),
            Self::NotCompressed => decoded.into_bytes(),
            Self::BadChecksum => {
                let mut gzip = gzencode(decoded.as_bytes());
                let at = gzip.len() - 8;
                gzip[at] ^= 0xff;
                gzip
            }
        }
    }
}

/// A raw response of `body` in `coding`, with its length.
fn serve_coded_raw(coding: &str, body: &[u8]) -> Server {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Encoding: {coding}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    serve_raw(&raw(&head, body))
}

const INVALID_DATA: &str = "Unable to decode the response body: invalid gzip or deflate data";

/// `invalidCompressedBodyProvider()`.
#[rstest]
#[case::raw_deflate(Invalid::RawDeflate)]
#[case::not_compressed(Invalid::NotCompressed)]
#[case::bad_checksum(Invalid::BadChecksum)]
fn test_rejects_invalid_compressed_response_body(#[case] body: Invalid) {
    let server = serve_coded_raw("gzip", &body.bytes());

    let result = run(
        &default_handler(),
        &request("GET", &url(&server), &[]),
        &decode(),
    );
    let e = expect_thrown(result, RESPONSE_TRANSFER_EXCEPTION, "");
    assert_eq!(thrown_message(&e), INVALID_DATA);
    let response = transfer_exception(&e).get_response().unwrap();
    assert_eq!(
        response.get_header_line(b"x-encoded-content-encoding"),
        "gzip"
    );
}

#[rstest]
#[case::raw_deflate(Invalid::RawDeflate)]
#[case::not_compressed(Invalid::NotCompressed)]
#[case::bad_checksum(Invalid::BadChecksum)]
fn test_fails_reading_invalid_compressed_streamed_body(#[case] body: Invalid) {
    let server = serve_coded_raw("gzip", &body.bytes());
    let on_headers = Arc::new(AtomicBool::new(false));
    let called = Arc::clone(&on_headers);

    let options = arr([
        ("decode_content", Value::Bool(true)),
        ("stream", Value::Bool(true)),
        (
            "on_headers",
            callable(move |_| {
                called.store(true, Ordering::SeqCst);
                Ok(Value::Null)
            }),
        ),
    ]);
    let response = send(
        &default_handler(),
        &request("GET", &url(&server), &[]),
        &options,
    );

    assert!(on_headers.load(Ordering::SeqCst));
    let e = from_thrown(super::body(&response).get_contents().unwrap_err());
    assert!(instance_of(&e, "RuntimeException"));
    assert_eq!(thrown_message(&e), INVALID_DATA);
}

#[test]
fn test_rejects_data_after_compressed_response_body() {
    let decoded = "payload-".repeat(100);
    let body = [gzencode(decoded.as_bytes()), gzencode(b"second")].concat();
    let server = serve_coded_raw("gzip", &body);

    let result = run(
        &default_handler(),
        &request("GET", &url(&server), &[]),
        &decode(),
    );
    let e = expect_thrown(result, RESPONSE_TRANSFER_EXCEPTION, "");
    assert_eq!(
        thrown_message(&e),
        "Unable to decode the response body: unexpected data after the compressed stream"
    );

    let body = transfer_exception(&e).get_response().unwrap().get_body();
    body.rewind().unwrap();
    assert_eq!(body.to_php_string().unwrap(), decoded.as_str());
}

#[test]
fn test_decodes_raw_deflate_response_body_labelled_deflate() {
    let decoded = "payload-".repeat(100);
    let server = serve_coded_raw("deflate", &gzdeflate(decoded.as_bytes()));

    let response = send(
        &default_handler(),
        &request("GET", &url(&server), &[]),
        &decode(),
    );

    assert_eq!(contents(&response), decoded);
}

#[test]
fn test_decoded_response_stops_at_encoded_content_length() {
    let gzip = gzencode(b"decoded");

    let source = stream_of_bytes(&[gzip.as_slice(), b"trailing bytes"].concat());
    let non_closing_source: Stream = FnStream::decorate(&source, FnMethods::new().close(|| Ok(())));

    let length = format!("Content-Length: {}", gzip.len());
    let headers = ["HTTP/1.1 200 OK", "Content-Encoding: gzip", length.as_str()];

    let response = respond(&decode(), Transport::Stream(non_closing_source), &headers);

    assert_eq!(contents(&response), "decoded");
    assert_eq!(source.tell().unwrap(), i64::try_from(gzip.len()).unwrap());
}

/// `decodedContentEncodingProvider()`.
#[rstest]
#[case::gzip("gzip", gzencode("payload-".repeat(100).as_bytes()))]
#[case::deflate("deflate", gzcompress("payload-".repeat(100).as_bytes()))]
fn test_rejects_decoded_response_when_encoded_body_is_short(
    #[case] encoding: &str,
    #[case] encoded: Vec<u8>,
) {
    let decoded = "payload-".repeat(100);
    let request = request("GET", "http://example.com", &[]);

    let content_encoding = format!("Content-Encoding: {encoding}");
    let length = format!("Content-Length: {}", encoded.len());
    let headers = [
        "HTTP/1.1 200 OK",
        content_encoding.as_str(),
        length.as_str(),
    ];

    let short = stream_of_bytes(&encoded[..encoded.len() - 1]);
    let result = create_response_of(&request, &decode(), short, &headers);
    let e = expect_thrown(result, RESPONSE_TRANSFER_EXCEPTION, "");
    assert_eq!(
        thrown_message(&e),
        "Response body ended before the declared Content-Length was reached"
    );
    let response = transfer_exception(&e).get_response().unwrap();
    assert!(!response.has_header(b"Content-Length"));
    let encoded_length = length_of(&encoded);
    assert_eq!(
        response.get_header_line(b"x-encoded-content-length"),
        encoded_length.as_str()
    );

    let body = response.get_body();
    body.rewind().unwrap();
    assert_eq!(body.to_php_string().unwrap(), decoded.as_str());
}

#[test]
fn test_rejects_decoded_conflicting_mixed_case_content_lengths() {
    let gzip = gzencode(b"decoded");
    let request = request("GET", "http://example.com", &[]);
    let encoded_length = length_of(&gzip);
    let other_length = (gzip.len() + 1).to_string();

    let first = format!("Content-Length: {encoded_length}");
    let second = format!("content-length: {other_length}");
    let headers = [
        "HTTP/1.1 200 OK",
        "Content-Encoding: gzip",
        first.as_str(),
        second.as_str(),
    ];

    let result = create_response_of(&request, &decode(), stream_of_bytes(&gzip), &headers);
    let e = expect_thrown(result, RESPONSE_TRANSFER_EXCEPTION, "");
    assert_eq!(
        thrown_message(&e),
        "Invalid Content-Length response header: values conflict"
    );
    let response = transfer_exception(&e).get_response().unwrap();
    assert_eq!(response.get_header_line(b"Content-Encoding"), "gzip");
    assert_eq!(
        response.get_header(b"Content-Length"),
        [
            PhpString::from(encoded_length),
            PhpString::from(other_length)
        ]
    );
    assert!(!response.has_header(b"x-encoded-content-length"));
}

#[test]
fn test_unrepresentable_decoded_content_length_creates_response_exception() {
    let gzip = gzencode(b"decoded");
    let request = request("GET", "http://example.com", &[]);

    let headers = [
        "HTTP/1.1 200 OK",
        "Content-Encoding: gzip",
        "Content-Length: 99999999999999999999999999",
    ];

    let result = create_response_of(&request, &decode(), stream_of_bytes(&gzip), &headers);
    let e = expect_thrown(result, RESPONSE_EXCEPTION, "");
    // assertResponseContentLengthPlatformException()
    assert!(!instance_of(&e, RESPONSE_TRANSFER_EXCEPTION));
    assert_eq!(
        thrown_message(&e),
        "Content-Length exceeds the maximum integer size supported on this platform"
    );
    let previous = transfer_exception(&e).get_previous().unwrap();
    assert!(instance_of(previous, "OverflowException"));
}

#[test]
fn test_automatically_decompress_gzip_head() {
    let content = gzencode(b"test");
    let server = serve_encoded("gzip", &content);
    let response = send(
        &default_handler(),
        &request("HEAD", &url(&server), &[]),
        &decode(),
    );

    // Verify that the content-length is removed after decoding.
    assert!(
        !response.has_header(b"content-length")
            || response.get_header_line(b"content-length") == length_of(&content).as_str()
    );
}

#[test]
fn test_reports_original_size_and_content_encoding_after_decoding() {
    let content = gzencode(b"test");
    let server = serve_encoded("gzip", &content);
    let response = send(
        &default_handler(),
        &request("GET", &url(&server), &[]),
        &decode(),
    );

    assert_eq!(
        response.get_header_line(b"x-encoded-content-encoding"),
        "gzip"
    );
    let encoded_length = length_of(&content);
    assert_eq!(
        response.get_header_line(b"x-encoded-content-length"),
        encoded_length.as_str()
    );
}

#[test]
fn test_zero_string_decode_content_reports_original_size_and_content_encoding_after_decoding() {
    let gzip = gzencode(b"test");

    let length = format!("Content-Length: {}", gzip.len());
    let headers = ["HTTP/1.1 200 OK", "Content-Encoding: gzip", length.as_str()];

    let options = arr([("decode_content", Value::from("0"))]);
    let response = respond(&options, temp_resource(&gzip), &headers);

    assert_eq!(contents(&response), "test");
    assert_eq!(
        response.get_header_line(b"x-encoded-content-encoding"),
        "gzip"
    );
    assert_eq!(
        response.get_header_line(b"x-encoded-content-length"),
        length_of(&gzip).as_str()
    );
}

#[test]
fn test_does_not_force_gzip_decode() {
    let content = gzencode(b"test");
    let server = serve_encoded("gzip", &content);
    let options = arr([("decode_content", Value::Bool(false))]);
    let response = send(
        &default_handler(),
        &request("GET", &url(&server), &[]),
        &options,
    );
    assert_eq!(
        body(&response).to_php_string().unwrap().as_bytes(),
        content.as_slice()
    );
    assert_eq!(response.get_header_line(b"content-encoding"), "gzip");
    assert_eq!(
        response.get_header_line(b"content-length"),
        length_of(&content).as_str()
    );
}
