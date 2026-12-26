//! The tests of StreamHandlerTest.php on `stream`, `sink` and bodies that
//! stop at Content-Length.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use std::fs;

use php2rs_compatibility_tools::value as php_value;
use php2rs_compatibility_tools::value::stream::{
    fclose, fread, is_resource, rewind, stream_get_contents, stream_get_meta_data, tmpfile,
};
use php2rs_compatibility_tools::value::{Key, PhpArray, Value};
use psr_http_message::{MessageInterface as _, RequestInterface as _, ResponseInterface as _};

use super::{
    body, default_handler, new_response, queue_res, request, request_with_body, send, serve, url,
};
use crate::support::{TempFile, arr, strings};

/// `stream_get_meta_data($stream)[$key]`.
#[track_caller]
fn meta(stream: &php_value::stream::Resource, key: &str) -> Value {
    stream_get_meta_data(stream)
        .unwrap()
        .get(&Key::from(key))
        .cloned()
        .unwrap()
}

/// `stream_get_contents($stream)`.
#[track_caller]
fn read_all(stream: &php_value::stream::Resource) -> String {
    stream_get_contents(stream, None, -1)
        .unwrap()
        .unwrap()
        .to_string()
}

#[test]
fn test_stream_attribute_keeps_stream_open() {
    let server = queue_res();
    let handler = default_handler();
    let request = request_with_body(
        "PUT",
        &format!("{}foo?baz=bar", url(&server)),
        &strings(&[("Foo", "Bar")]),
        "test",
    );
    let response = send(&handler, &request, &arr([("stream", Value::Bool(true))]));
    assert_eq!(response.get_status_code(), 200);
    assert_eq!(response.get_reason_phrase(), "OK");
    assert_eq!(response.get_header_line(b"Content-Length"), "8");
    let stream = body(&response).detach().unwrap();
    assert!(is_resource(&Value::Resource(stream.clone())));
    assert_eq!(meta(&stream, "wrapper_type"), Value::from("http"));
    assert_eq!(read_all(&stream), "hi there");
    fclose(&stream).unwrap();
    let sent = &server.received()[0];
    assert_eq!(sent.get_method(), "PUT");
    let uri = format!("http://127.0.0.1:{}/foo?baz=bar", server.port());
    assert_eq!(sent.get_uri().to_php_string(), uri.as_str());
    assert_eq!(sent.get_header_line(b"Foo"), "Bar");
    assert_eq!(sent.get_body().to_php_string().unwrap(), "test");
}

#[test]
fn test_drains_response_into_temp_stream() {
    let server = queue_res();
    let handler = default_handler();
    let response = send(
        &handler,
        &request("GET", &url(&server), &[]),
        &PhpArray::new(),
    );
    let stream = body(&response).detach().unwrap();
    assert_eq!(meta(&stream, "uri"), Value::from("php://temp"));
    assert_eq!(fread(&stream, 2).unwrap().unwrap(), "hi");
    fclose(&stream).unwrap();
}

#[test]
fn test_drains_response_into_save_to_body() {
    let r = php_value::stream::fopen(b"php://temp", b"r+")
        .unwrap()
        .unwrap();
    let server = queue_res();
    let handler = default_handler();
    let options = arr([("sink", Value::Resource(r.clone()))]);
    let response = send(&handler, &request("GET", &url(&server), &[]), &options);
    let body = body(&response).detach().unwrap();
    assert_eq!(meta(&body, "uri"), Value::from("php://temp"));
    assert_eq!(fread(&body, 2).unwrap().unwrap(), "hi");
    assert_eq!(read_all(&r), " there");
    fclose(&r).unwrap();
}

#[test]
fn test_does_not_close_resource_sink_when_response_is_destroyed() {
    let stream = {
        let stream = tmpfile().unwrap();

        let server = queue_res();
        let handler = default_handler();
        let options = arr([("sink", Value::Resource(stream.clone()))]);
        let response = send(&handler, &request("GET", &url(&server), &[]), &options);

        assert_eq!(response.get_status_code(), 200);

        stream
    };

    assert!(is_resource(&Value::Resource(stream.clone())));
    rewind(&stream).unwrap();
    assert_eq!(read_all(&stream), "hi there");
    fclose(&stream).unwrap();
}

#[test]
fn test_does_not_close_resource_sink_when_response_body_is_closed() {
    let stream = tmpfile().unwrap();

    let server = queue_res();
    let handler = default_handler();
    let options = arr([("sink", Value::Resource(stream.clone()))]);
    let response = send(&handler, &request("GET", &url(&server), &[]), &options);

    body(&response).close().unwrap();

    assert!(is_resource(&Value::Resource(stream.clone())));
    rewind(&stream).unwrap();
    assert_eq!(read_all(&stream), "hi there");
    fclose(&stream).unwrap();
}

/// A `sink` path: the body is that file, open for reading.
fn assert_drains_into_path(file: &TempFile) {
    let server = queue_res();
    let handler = default_handler();
    let options = arr([("sink", Value::from(file.path()))]);
    let response = send(&handler, &request("GET", &url(&server), &[]), &options);
    let body = body(&response);
    assert_eq!(body.get_metadata(Some(b"uri")), Value::from(file.path()));
    assert_eq!(body.read(2).unwrap(), "hi");
    body.close().unwrap();
}

#[test]
fn test_drains_response_into_save_to_body_at_path() {
    let file = TempFile::new();
    assert_drains_into_path(&file);
}

#[test]
fn test_drains_response_into_save_to_body_at_non_existent_path() {
    let file = TempFile::new();
    fs::remove_file(file.path()).unwrap();
    assert_drains_into_path(&file);
}

#[test]
fn test_drains_response_and_reads_only_content_length_bytes() {
    let server = serve(&[new_response(
        200,
        &[("Foo", "Bar"), ("Content-Length", "8")],
        "hi there... This has way too much data!",
    )]);
    let handler = default_handler();
    let response = send(
        &handler,
        &request("GET", &url(&server), &[]),
        &PhpArray::new(),
    );
    let stream = body(&response).detach().unwrap();
    assert_eq!(read_all(&stream), "hi there");
    fclose(&stream).unwrap();
}
