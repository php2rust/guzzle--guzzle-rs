//! Upstream: guzzlehttp/guzzle tests/Handler/ChunkedBodyStreamTest.php

use guzzle_psr7::exception::TIMEOUT_EXCEPTION;
use guzzle_psr7::utils::{StreamSource, copy_to_string, stream_for, try_fopen};
use php2rs_compatibility_tools::value::stream::{
    fclose, fwrite, is_resource, rewind, stream_get_contents,
};
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::handler::chunked_body_stream::ChunkedBodyStream;
use psr_http_message::Stream as PsrStream;
use rstest::rstest;

use crate::body_streams::{Pieces, assert_failure, assert_not_timed_out, stream, timeout};

const MISSING_CRLF: &str = "Invalid chunked response body: missing CRLF after chunk data";

fn chunked(pieces: &Pieces) -> PsrStream {
    ChunkedBodyStream::new(pieces.transport(false))
}

/// `$stream->read($length)`.
#[track_caller]
fn read(stream: &PsrStream, length: i64) -> String {
    stream.read(length).unwrap().to_string()
}

#[rstest]
#[case::several_chunks("3\r\nabc\r\nA\r\n0123456789\r\n1\r\nd\r\n0\r\n\r\n", "abc0123456789d")]
#[case::many_small_chunks(
    &("1\r\na\r\n2\nbc\n".repeat(1000) + "0\r\n\r\n"),
    &"abc".repeat(1000)
)]
#[case::zero_padded_chunk_sizes(
    "00000003\r\nabc\r\n0000000000000000A\r\n0123456789\r\n0\r\n\r\n",
    "abc0123456789"
)]
#[case::chunk_extensions("3;name=\"a;b\"\r\nabc\r\n0;last\r\n\r\n", "abc")]
#[case::bare_lf_line_endings("3\nabc\n0\n\n", "abc")]
#[case::repeated_cr_after_chunk_data("3\r\nabc\r\r\n1\r\nd\r\n0\r\n\r\n", "abcd")]
#[case::trailer_fields("3\r\nabc\r\n0\r\nExpires: never\r\nX-Checksum: 1\r\n\r\n", "abc")]
fn test_decodes_body_however_the_transport_splits_it(#[case] wire: &str, #[case] expected: &str) {
    for piece_length in [wire.len(), 3, 1] {
        for read_length in [5, 8192] {
            let stream = chunked(&Pieces::of(wire.as_bytes().chunks(piece_length)));
            let mut body = String::new();
            while !stream.eof() {
                body += &read(&stream, read_length);
            }
            assert_eq!(body, expected);
            assert_eq!(usize::try_from(stream.tell().unwrap()), Ok(expected.len()));
        }
    }
}

#[test]
fn test_decodes_every_buffered_chunk_in_one_read() {
    let pieces = Pieces::of(["1\r\na\r\n1\r\nb\r\n1\r\nc\r\n0\r\n\r\n"]);
    let stream = chunked(&pieces);
    assert_eq!(read(&stream, 8192), "abc");
    assert!(stream.eof());
    assert_eq!(pieces.reads(), 1);
}

#[test]
fn test_ends_at_last_chunk_without_reading_further() {
    let pieces = Pieces::of(["3\r\nabc\r\n0\r\nX-Checksum: 1\r\n\r\n"]);
    let stream = chunked(&pieces);
    assert_eq!(read(&stream, 3), "abc");
    assert!(stream.eof());
    assert_eq!(read(&stream, 8192), "");
    assert_eq!(pieces.reads(), 1);
}

#[test]
fn test_resumes_after_transport_timeout_in_every_state() {
    let wire = b"3;x\r\nabc\r\n0\r\nX-Checksum: 1\r\n\r\n";
    let pieces = wire
        .chunks(1)
        .flat_map(|byte| [Err(timeout()), Ok(byte.into())]);
    let stream = chunked(&Pieces::with(pieces));
    let mut body = String::new();
    let mut timeouts = 0;
    while !stream.eof() {
        match stream.read(8192) {
            Ok(data) => body += &data.to_string(),
            Err(e) => {
                assert_eq!(e.class, TIMEOUT_EXCEPTION);
                timeouts += 1;
            }
        }
    }
    assert_eq!(body, "abc");
    assert_eq!(timeouts, wire.len());
}

#[test]
fn test_returns_decoded_bytes_before_framing_failure() {
    let stream = chunked(&Pieces::of(["3\r\nabcX\r\n0\r\n\r\n"]));
    assert_eq!(read(&stream, 8192), "abc");
    assert!(!stream.eof());
    for _ in 0..2 {
        assert_failure(stream.read(8192), MISSING_CRLF);
    }
}

#[rstest]
#[case::malformed("3\r\nabcX\r\n0\r\n\r\n", MISSING_CRLF)]
#[case::truncated("3\r\nab", "Response body ended before the chunked body was complete")]
fn test_reports_failure_rather_than_stale_timeout(#[case] wire: &str, #[case] message: &str) {
    let stream: PsrStream = ChunkedBodyStream::new(Pieces::of([wire]).transport(true));
    assert_failure(copy_to_string(&*stream, -1), message);
    assert!(!stream.eof());
    assert_not_timed_out(&stream);
}

#[test]
fn test_discards_buffered_bytes_on_close() {
    let body = ChunkedBodyStream::new(stream(b"3\r\nabc\r\n0\r\n\r\n")) as PsrStream;
    assert_eq!(read(&body, 1), "a");
    body.close().unwrap();
    assert_failure(body.read(1), "Stream is detached");
}

#[test]
fn test_detaches_completed_body_transport() {
    let resource = try_fopen(b"php://temp", b"r+").unwrap();
    fwrite(&resource, b"3\r\nabc\r\n0\r\n\r\n").unwrap();
    rewind(&resource).unwrap();
    let source = StreamSource::Value(Value::Resource(resource.clone()));
    let body: PsrStream = ChunkedBodyStream::new(stream_for(source, &PhpArray::new()).unwrap());
    assert_eq!(body.get_contents().unwrap().to_string(), "abc");

    let detached = body.detach().unwrap();
    assert!(resource.same(&detached));
    fclose(&detached).unwrap();
}

/// Recorded with the upstream class and PHP 8.4.27: the sizes libcurl
/// refuses.
#[rstest]
#[case("x\r\n")]
#[case("\r\n")]
#[case("8000000000000000\r\n")]
#[case("000000000000000001\r\n")]
fn refuses_invalid_sizes(#[case] wire: &str) {
    let stream = chunked(&Pieces::of([wire]));
    assert_failure(
        stream.read(1),
        "Invalid chunked response body: invalid chunk size",
    );
}

/// Recorded likewise: the trailer section keeps libcurl's limits and needs
/// field lines.
#[rstest]
#[case("0\r\nnocolon\r\n\r\n".to_owned())]
#[case("0\r\na:\0\r\n\r\n".to_owned())]
#[case("0\r\na: b\rc".to_owned())]
#[case(format!("0\r\na:{}", "b".repeat(4092)))]
#[case(format!("0\r\n{}", format!("a:{}\r\n", "b".repeat(4000)).repeat(77)))]
fn refuses_invalid_trailers(#[case] wire: String) {
    let stream = chunked(&Pieces::of(wire.as_bytes().chunks(8192)));
    assert_failure(
        stream.read(1),
        "Invalid chunked response body: invalid trailer section",
    );
}

/// `StreamWrapper::getResource($stream)` cannot be cast to a descriptor:
/// the wrapper would detach a copy of the body.
#[test]
fn test_casting_wrapped_body_leaves_it_readable() {
    let body = ChunkedBodyStream::new(stream(b"3\r\nabc\r\n0\r\n\r\n")) as PsrStream;
    assert!(body.detach_clone().unwrap().is_none());
    assert_eq!(body.get_contents().unwrap(), "abc");
}

#[test]
fn test_detaches_failed_body_once() {
    let body = chunked(&Pieces::of(["3\r\nabcX\r\n0\r\n\r\n"]));
    assert_eq!(read(&body, 8192), "abc");
    assert_failure(body.read(8192), MISSING_CRLF);

    let detached = body.detach().unwrap();
    assert!(is_resource(&Value::Resource(detached)));
    assert!(body.detach().is_none());
}

#[test]
fn test_detaches_partially_read_body_with_guzzle_decoding() {
    let body = chunked(&Pieces::of(["3\r\nabc\r\n", "0\r\n\r\n"]));
    assert_eq!(read(&body, 2), "ab");

    let detached = body.detach().unwrap();

    assert_eq!(
        stream_get_contents(&detached, None, -1).unwrap(),
        Some("c".into())
    );
    assert!(body.detach().is_none());
    assert!(!body.is_readable());
    assert_failure(body.read(1), "Stream is detached");
}

/// Guzzle's decoder is behind the resource in this port, not PHP's filter
/// on the transport, so it is not the same resource.
#[test]
fn test_detaches_unread_body_with_php_decoding() {
    let body = ChunkedBodyStream::new(stream(b"3\r\nabc\r\n0\r\n\r\n")) as PsrStream;

    let detached = body.detach().unwrap();

    assert_eq!(
        stream_get_contents(&detached, None, -1).unwrap(),
        Some("abc".into())
    );
    fclose(&detached).unwrap();
}
