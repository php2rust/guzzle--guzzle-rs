//! Upstream: guzzlehttp/guzzle tests/Handler/DeclaredLengthStreamTest.php

use guzzle_psr7::exception::{self, TIMEOUT_EXCEPTION};
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::utils::copy_to_stream;
use php2rs_guzzle_guzzle::handler::declared_length_stream::DeclaredLengthStream;
use php2rs_guzzle_guzzle::handler::transport_stream::TransportStream;
use psr_http_message::Stream as PsrStream;

use crate::body_streams::{
    Pieces, assert_failure, assert_not_timed_out, stream, timed_out_metadata, timeout,
};

const SHORT: &str = "Response body ended before the declared Content-Length was reached";

#[track_caller]
fn read(stream: &PsrStream, length: i64) -> String {
    stream.read(length).unwrap().to_string()
}

#[test]
fn test_ends_at_declared_length() {
    let source = stream(b"abcdef");
    let stream: PsrStream = DeclaredLengthStream::new(source.clone(), 3);
    assert_eq!(read(&stream, 2), "ab");
    assert_eq!(read(&stream, 2), "c");
    assert!(stream.eof());
    assert_eq!(read(&stream, 1), "");
    assert_eq!(source.tell().unwrap(), 3);
    assert!(!stream.is_seekable());
}

#[test]
fn test_zero_declared_length_never_reads_the_source() {
    let source = FnStream::new(FnMethods::new().read(|_| {
        Err(exception::new(
            "LogicException",
            "The source must not be read",
        ))
    }));
    let stream: PsrStream = DeclaredLengthStream::new(source, 0);
    assert!(stream.eof());
    assert_eq!(read(&stream, 8192), "");
}

#[test]
fn test_short_source_fails_every_later_read() {
    let stream: PsrStream = DeclaredLengthStream::new(stream(b"abc"), 5);
    assert_eq!(read(&stream, 8192), "abc");
    assert!(!stream.eof());
    let failure = assert_failure(stream.read(8192), SHORT);
    assert!(!stream.eof());
    assert_eq!(stream.read(8192), Err(failure));
}

#[test]
fn test_short_source_failure_is_not_reported_as_timeout() {
    let methods = Pieces::default()
        .methods()
        .get_metadata(timed_out_metadata(true));
    let short: PsrStream = DeclaredLengthStream::new(FnStream::new(methods), 5);
    assert_failure(copy_to_stream(&*short, &*stream(b""), -1), SHORT);
    assert_not_timed_out(&short);
}

#[test]
fn test_source_timeout_can_be_retried() {
    let reads = Pieces::with([
        Ok("ab".into()),
        Err(timeout()),
        Ok("".into()),
        Ok("cd".into()),
    ]);
    let stream: PsrStream = DeclaredLengthStream::new(FnStream::new(reads.methods()), 4);
    assert_eq!(read(&stream, 4), "ab");
    assert_eq!(stream.read(4).unwrap_err().class, TIMEOUT_EXCEPTION);
    assert!(!stream.eof());
    assert_eq!(read(&stream, 4), "");
    assert!(!stream.eof());
    assert_eq!(read(&stream, 4), "cd");
    assert!(stream.eof());
}

#[test]
fn test_detaching_a_clone_leaves_the_body_readable() {
    let body: PsrStream = DeclaredLengthStream::new(TransportStream::new(stream(b"hello"), 0), 5);
    body.detach_clone().unwrap();
    assert_eq!(body.get_contents().unwrap(), "hello");
}
