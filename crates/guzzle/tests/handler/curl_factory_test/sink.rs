//! Sinks that the caller owns.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use std::io::Write as _;

use flate2::Compression;
use flate2::write::GzEncoder;
use guzzle_psr7::utils::try_fopen;
use php2rs_compatibility_tools::value::stream::{Resource, is_resource};
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::handler::CurlHandler;
use php2rs_guzzle_guzzle::php::as_response;
use psr_http_message::MessageInterface as _;

use crate::server::{Queued, Server};
use crate::support::{TempFile, arr, get, status};

/// `gzencode($text)`.
pub(super) fn gzip(text: &str) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(text.as_bytes()).unwrap();
    encoder.finish().unwrap()
}

/// `$this->addDecodeResponse()`.
pub(super) fn decode_server() -> Server {
    let body = gzip("test");
    let headers = vec![
        ("Content-Length".to_owned(), vec![body.len().to_string()]),
        ("Content-Encoding".to_owned(), vec!["gzip".to_owned()]),
    ];
    let server = Server::start();
    server.queue([Queued::Response {
        status: 200,
        reason: "OK".to_owned(),
        headers,
        body,
    }]);
    server
}

/// The response whose body is in `sink`.
#[track_caller]
fn save_to(sink: &Resource) -> Value {
    let server = decode_server();
    let options = arr([
        ("decode_content", Value::Bool(true)),
        ("sink", Value::Resource(sink.clone())),
    ]);
    let handler = CurlHandler::new(&PhpArray::new()).unwrap();
    let request = get(&format!("http://127.0.0.1:{}/", server.port()));
    handler
        .invoke(&request, &options)
        .unwrap()
        .wait(true)
        .unwrap()
}

/// The caller's file is open and has the body.
#[track_caller]
fn assert_contents(sink: &Resource, file: &TempFile) {
    assert!(is_resource(&Value::Resource(sink.clone())));
    assert_eq!(file.read(), "test");
}

/// `\tmpfile()`.
fn temporary() -> (TempFile, Resource) {
    let file = TempFile::new();
    let sink = try_fopen(file.name(), b"w+").unwrap();
    (file, sink)
}

#[test]
fn test_does_not_close_resource_sink_when_response_is_destroyed() {
    let (file, sink) = temporary();
    let response = save_to(&sink);
    assert_eq!(status(&response), 200);
    drop(response);
    assert_contents(&sink, &file);
}

#[test]
fn test_does_not_close_resource_sink_when_response_body_is_closed() {
    let (file, sink) = temporary();
    let response = save_to(&sink);
    as_response(&response).unwrap().get_body().close().unwrap();
    assert_contents(&sink, &file);
}
