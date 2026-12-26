//! Upstream: guzzlehttp/guzzle tests/Handler/InflateBodyStreamTest.php

use guzzle_psr7::exception;
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::stream_wrapper::StreamWrapper;
use php2rs_compatibility_tools::value::error_handler::silence;
use php2rs_compatibility_tools::value::stream::{
    Resource, feof, fread, stream_get_contents, stream_get_meta_data, take_warnings,
};
use php2rs_compatibility_tools::value::{Key, Thrown};
use php2rs_guzzle_guzzle::handler::inflate_body_stream::InflateBodyStream;
use psr_http_message::Stream as PsrStream;
use rstest::rstest;

use crate::body_streams::{
    Pieces, assert_failure, assert_not_timed_out, stream, timed_out_metadata, timeout,
};

const INVALID: &str = "Unable to decode the response body: invalid gzip or deflate data";
const TRAILING: &str =
    "Unable to decode the response body: unexpected data after the compressed stream";

// What PHP 8.4.27 gives for `$decoded = str_repeat('payload-', 2000)`.

/// `gzencode($decoded)`.
const GZIP: &str = "1f8b0800000000000003edc5b10900300800b08b7a94d051d0d5ef3dc46449c764c57f6ddbb66ddbb66ddbb66ddbb66ddbb66ddbb66ddbb66ddb3efd029cedcb7f803e0000";
/// `gzcompress($decoded)`.
const ZLIB: &str = "789cedc5b10900300800b08b7a94d051d0d5ef3dc46449c764c57f6ddbb66ddbb66ddbb66ddbb66ddbb66ddbb66ddbb66ddb3efd02be652519";
/// `gzdeflate($decoded)`.
const RAW: &str = "edc5b10900300800b08b7a94d051d0d5ef3dc46449c764c57f6ddbb66ddbb66ddbb66ddbb66ddbb66ddbb66ddbb66ddb3efd02";
/// `gzencode('second')`.
const SECOND: &str = "1f8b08000000000000032b4e4dcecf4b010069111fb606000000";
/// `gzencode('decoded')`.
const DECODED: &str = "1f8b08000000000000034b494dce4f494d0100f69af01a07000000";
/// `deflate_add(deflate_init(ZLIB_ENCODING_GZIP), 'first', ZLIB_SYNC_FLUSH)`.
const FIRST: &str = "1f8b08000000000000034acb2c2a2e01000000ffff";
/// And then `deflate_add($context, 'second', ZLIB_FINISH)`.
const FINISH: &str = "2b4e4dcecf4b0100fffb641d0b000000";

/// `hex2bin($hex)`.
fn hex(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

/// The bytes followed by others.
fn join(encoded: &str, after: &[u8]) -> Vec<u8> {
    [&hex(encoded), after].concat()
}

fn decoded() -> String {
    "payload-".repeat(2000)
}

/// `self::pieces($pieces)`.
fn source(pieces: &Pieces) -> PsrStream {
    let methods = pieces
        .methods()
        .is_readable(|| Ok(true))
        .is_writable(|| Ok(false))
        .is_seekable(|| Ok(false));
    FnStream::new(methods)
}

fn inflated(pieces: Vec<Vec<u8>>, deflate: bool) -> PsrStream {
    InflateBodyStream::new(source(&Pieces::of(pieces)), deflate)
}

#[track_caller]
fn read(stream: &PsrStream, length: i64) -> String {
    stream.read(length).unwrap().to_string()
}

#[test]
fn test_returns_decoded_bytes_without_waiting_for_more_encoded_bytes() {
    let first = hex(FIRST);
    let pieces = Pieces::of([&first[..1], &first[1..], &hex(FINISH)]);
    let stream: PsrStream = InflateBodyStream::new(source(&pieces), false);
    assert_eq!(read(&stream, 8192), "first");
    assert_eq!(pieces.reads(), 2);
    assert_eq!(stream.tell().unwrap(), 5);
    assert_eq!(read(&stream, 8192), "second");
    assert_eq!(read(&stream, 8192), "");
    assert!(stream.eof());
}

#[rstest]
#[case::gzip(hex(GZIP), &decoded())]
#[case::zlib(hex(ZLIB), &decoded())]
#[case::empty(Vec::new(), "")]
#[case::truncated_trailer(hex(&GZIP[..GZIP.len() - 16]), &decoded())]
fn test_decodes_compressed_stream(#[case] encoded: Vec<u8>, #[case] decoded: &str) {
    let source = stream(&encoded);
    let stream: PsrStream = InflateBodyStream::new(source.clone(), false);
    assert_eq!(stream.to_php_string().unwrap().to_string(), decoded);
    assert!(stream.eof());
    assert!(source.eof());
}

#[rstest]
#[case::raw_deflate(vec![hex(RAW)], &decoded())]
#[case::raw_deflate_with_4_trailing_bytes(vec![join(RAW, b"1234")], &decoded())]
#[case::raw_deflate_with_4_trailing_bytes_in_later_reads(
    vec![join(RAW, b"1"), b"23".to_vec(), b"4".to_vec()],
    &decoded()
)]
// Raw deflate whose first two bytes form a valid zlib header.
#[case::raw_deflate_with_a_zlib_like_start(vec![hex("780100feff41010000ffff")], "A")]
#[case::zlib(vec![hex(ZLIB)], &decoded())]
#[case::gzip(vec![hex(GZIP)], &decoded())]
fn test_decodes_body_labelled_deflate(#[case] pieces: Vec<Vec<u8>>, #[case] decoded: &str) {
    let stream = inflated(pieces, true);
    assert_eq!(stream.to_php_string().unwrap().to_string(), decoded);
    assert!(stream.eof());
}

#[rstest]
#[case::second_gzip_member(vec![join(GZIP, &hex(SECOND))], false)]
#[case::trailing_garbage(vec![join(GZIP, b"trailing")], false)]
#[case::trailing_crlf(vec![join(GZIP, b"\r\n")], false)]
#[case::trailing_crlf_in_a_later_read(vec![hex(GZIP), b"\r\n".to_vec()], false)]
#[case::trailing_crlf_after_a_stream_split_across_reads(
    vec![hex(&GZIP[..20]), join(&GZIP[20..], b"\r\n")],
    false
)]
#[case::gzip_labelled_deflate_with_trailing_crlf(vec![join(GZIP, b"\r\n")], true)]
#[case::zlib_labelled_deflate_with_trailing_crlf(vec![join(ZLIB, b"\r\n")], true)]
#[case::raw_deflate_with_5_trailing_bytes(vec![join(RAW, b"12345")], true)]
#[case::raw_deflate_with_5_trailing_bytes_in_later_reads(
    vec![join(RAW, b"12"), b"3".to_vec(), b"45".to_vec()],
    true
)]
fn test_rejects_data_after_compressed_stream(#[case] pieces: Vec<Vec<u8>>, #[case] deflate: bool) {
    let stream = inflated(pieces, deflate);
    let mut body = String::new();
    let failure = loop {
        assert!(!stream.eof());
        match stream.read(8192) {
            Ok(data) => body += &data.to_string(),
            Err(e) => break e,
        }
    };
    assert_failure(Err::<(), _>(failure), TRAILING);
    assert_eq!(body, decoded());
    assert!(!stream.eof());
}

/// `$gzip` with its checksum changed.
fn bad_checksum() -> Vec<u8> {
    let mut gzip = hex(GZIP);
    let checksum = gzip.len() - 8;
    gzip[checksum] ^= 0xff;
    gzip
}

/// `$zlib` in two reads, with the checksum of the second changed.
fn bad_adler() -> Vec<Vec<u8>> {
    let mut zlib = hex(ZLIB);
    let mut adler = zlib.split_off(zlib.len() - 4);
    adler[0] ^= 0xff;
    vec![zlib, adler]
}

#[rstest]
#[case::raw_deflate(vec![hex(RAW)], false)]
#[case::not_compressed(vec![decoded().into_bytes()], false)]
#[case::not_compressed_labelled_deflate(vec![decoded().into_bytes()], true)]
#[case::bad_checksum(vec![bad_checksum()], false)]
#[case::zlib_labelled_deflate_with_bad_checksum_in_a_later_read(bad_adler(), true)]
fn test_rejects_invalid_compressed_data(#[case] pieces: Vec<Vec<u8>>, #[case] deflate: bool) {
    let stream = inflated(pieces, deflate);
    let failure = assert_failure(stream.get_contents(), INVALID);
    assert_eq!(take_warnings(), Vec::<String>::new());
    assert!(!stream.eof());
    assert_eq!(stream.read(1), Err(failure));
}

#[test]
fn test_decoding_failure_is_not_reported_as_timeout() {
    let source = source(&Pieces::of(["not compressed", "more"]));
    let source: PsrStream = FnStream::decorate(
        &source,
        FnMethods::new().get_metadata(timed_out_metadata(true)),
    );
    let stream: PsrStream = InflateBodyStream::new(source, false);
    assert_failure(stream.get_contents(), INVALID);
    assert_not_timed_out(&stream);
}

#[rstest]
#[case::timeout(timeout())]
#[case::framing(exception::runtime("Chunked response body ended before the final chunk"))]
fn test_propagates_source_exceptions_unchanged(#[case] exception: Thrown) {
    let gzip = hex(DECODED);
    let pieces = Pieces::with([
        Ok(gzip[..1].into()),
        Err(exception.clone()),
        Ok(gzip[1..].into()),
    ]);
    let stream: PsrStream = InflateBodyStream::new(source(&pieces), false);
    assert_eq!(stream.read(8192), Err(exception));
    assert_eq!(stream.get_contents().unwrap().to_string(), "decoded");
}

#[test]
fn test_is_read_only_and_not_seekable() {
    let stream: PsrStream = InflateBodyStream::new(stream(&hex(DECODED)), false);
    assert_eq!(stream.get_size(), Ok(None));
    assert!(!stream.is_writable());
    assert!(!stream.is_seekable());
    assert_failure(stream.rewind(), "Stream is not seekable");
}

/// The resource of `(new InflateBodyStream(...))->detach()`.
fn detached() -> (PsrStream, Resource) {
    let body: PsrStream = InflateBodyStream::new(stream(&hex(DECODED)), false);
    assert_eq!(read(&body, 2), "de");
    let resource = body.detach().unwrap();
    (body, resource)
}

#[test]
fn test_detach_returns_resource_yielding_decoded_bytes() {
    let (body, resource) = detached();
    let rest = stream_get_contents(&resource, None, -1).unwrap();
    assert_eq!(rest, Some("coded".into()));
    assert!(body.detach().is_none());
    assert!(!body.is_readable());
    assert_failure(body.read(1), "Stream is detached");
}

/// `stream_cast()` of the wrapper gives what a detached copy of its stream
/// does.
#[test]
fn test_detached_resource_cannot_be_cast_to_a_descriptor() {
    let (_, resource) = detached();
    let meta = stream_get_meta_data(&resource).unwrap();
    let wrapper = meta.get(&Key::from("wrapper_data")).unwrap();
    let wrapper = wrapper.as_object().unwrap();
    let wrapper = wrapper.downcast_ref::<StreamWrapper>().unwrap();
    assert!(wrapper.stream().detach_clone().unwrap().is_none());
    let rest = stream_get_contents(&resource, None, -1).unwrap();
    assert_eq!(rest, Some("coded".into()));
}

#[test]
fn test_resource_reports_decoding_failure_instead_of_ending_cleanly() {
    let body: PsrStream = InflateBodyStream::new(stream(b"not compressed"), false);
    let resource = StreamWrapper::get_resource(body).unwrap();
    assert_eq!(silence(|| fread(&resource, 8192)).unwrap(), None);
    assert!(!feof(&resource).unwrap());
}
