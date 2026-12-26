//! Upstream: guzzlehttp/guzzle tests/Handler/EncodedBodyStreamTest.php

use php2rs_guzzle_guzzle::handler::encoded_body_stream::EncodedBodyStream;
use psr_http_message::StreamInterface as _;

use crate::body_streams::{assert_failure, stream};

#[test]
fn test_limits_and_counts_encoded_body_reads() {
    let source = stream(b"abcdef");
    let stream = EncodedBodyStream::new(source.clone(), b"3");
    let read = |length| stream.read(length).unwrap().to_string();
    assert_eq!(read(2), "ab");
    assert_eq!(read(2), "c");
    assert_eq!(stream.get_bytes_read(), 3);
    assert_eq!(source.tell().unwrap(), 3);
    assert!(!stream.is_seekable());
    assert!(stream.eof());
    assert_eq!(read(1), "");
    assert_failure(
        stream.rewind(),
        "Cannot seek a stream while tracking encoded response bytes",
    );
}
