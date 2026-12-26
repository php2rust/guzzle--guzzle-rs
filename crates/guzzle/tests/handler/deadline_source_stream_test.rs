//! Tests of the deadline stream, which upstream only tests through its
//! stream handler.
//!
//! Upstream: none

use guzzle_psr7::exception::TIMEOUT_EXCEPTION;
use php2rs_guzzle_guzzle::handler::clock;
use php2rs_guzzle_guzzle::handler::deadline_source_stream::DeadlineSourceStream;
use psr_http_message::{Stream as PsrStream, StreamInterface as _};
use rstest::rstest;

use crate::body_streams::Pieces;

/// A transport that has no data yet for the first reads.
fn slow(empty_reads: usize, data: &str) -> PsrStream {
    let mut pieces = vec![""; empty_reads];
    pieces.push(data);
    Pieces::of(pieces).transport(false)
}

#[test]
fn polls_until_data_arrives_or_the_body_ends() {
    let deadline = clock::now() + 30.0;
    let stream = DeadlineSourceStream::new(slow(2, "data"), deadline, None);
    assert_eq!(stream.read(8192).unwrap().to_string(), "data");
    assert_eq!(stream.read(8192).unwrap().to_string(), "");
    assert!(stream.eof());
}

#[rstest]
#[case::deadline_passed(-1.0, None)]
#[case::deadline_while_waiting(0.02, None)]
#[case::idle_timeout(30.0, Some(0.02))]
fn times_out(#[case] seconds: f64, #[case] read_timeout: Option<f64>) {
    let deadline = clock::now() + seconds;
    let stream = DeadlineSourceStream::new(slow(100, "data"), deadline, read_timeout);
    let e = stream.read(8192).unwrap_err();
    assert_eq!(e.class, TIMEOUT_EXCEPTION);
    assert_eq!(
        e.message.to_string(),
        "Unable to read from stream: timed out"
    );
}
