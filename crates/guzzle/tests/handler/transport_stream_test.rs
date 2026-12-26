//! Upstream: guzzlehttp/guzzle tests/Handler/TransportStreamTest.php

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use php2rs_compatibility_tools::value::{PhpString, Value};
use php2rs_guzzle_guzzle::handler::transport_stream::TransportStream;
use psr_http_message::StreamInterface as _;

use crate::body_streams::stream;

#[test]
fn test_reads_no_more_than_php_has_buffered() {
    let lengths = Arc::new(Mutex::new(Vec::new()));
    let unread = Arc::new(AtomicI64::new(3));
    let methods = FnMethods::new()
        .read({
            let lengths = Arc::clone(&lengths);
            move |length| {
                lengths.lock().unwrap().push(length);
                Ok(PhpString::default())
            }
        })
        .get_metadata({
            let unread = Arc::clone(&unread);
            move |key| {
                Ok(match key {
                    Some(b"unread_bytes") => Value::Int(unread.load(Ordering::Relaxed)),
                    _ => Value::Null,
                })
            }
        });
    let stream = TransportStream::new(FnStream::decorate(&stream(b""), methods), 0);
    stream.read(8192).unwrap();
    unread.store(0, Ordering::Relaxed);
    stream.read(8192).unwrap();
    assert_eq!(*lengths.lock().unwrap(), [3, 8192]);
}

#[test]
fn test_reports_positions_from_the_start_of_the_body() {
    let source = stream(b"HTTP/1.1 200 OK\r\n\r\nhello");
    source.read(19).unwrap();
    let stream = TransportStream::new(source, 19);
    assert_eq!(stream.tell().unwrap(), 0);
    assert_eq!(stream.get_contents().unwrap().to_string(), "hello");
    assert_eq!(stream.tell().unwrap(), 5);
}

#[test]
fn test_detaching_a_clone_leaves_the_body_readable() {
    let body = TransportStream::new(stream(b"hello"), 0);
    body.detach_clone().unwrap();
    assert_eq!(body.get_contents().unwrap(), "hello");
}
