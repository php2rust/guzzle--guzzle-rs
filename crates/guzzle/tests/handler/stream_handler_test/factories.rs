//! The tests of StreamHandlerTest.php on `stream_factory` and
//! `response_factory`.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use std::sync::Arc;
use std::sync::atomic::Ordering;

use guzzle_psr7::HttpFactory;
use guzzle_psr7::utils::{stream_for, stream_to_value, try_fopen};
use php2rs_compatibility_tools::value::stream::{
    Resource, fclose, fwrite, is_resource, rewind, stream_get_meta_data,
};
use php2rs_compatibility_tools::value::{Key, PhpArray, Thrown, Value};
use php2rs_guzzle_guzzle::handler::stream_handler::Transport;
use php2rs_guzzle_guzzle::php::{as_response, to_thrown};
use psr_http_factory::StreamFactoryInterface as _;
use psr_http_message::{MessageInterface as _, ResponseInterface as _};
use rstest::rstest;

use super::failures::source_whose_first_close_throws;
use super::{
    REQUEST_EXCEPTION, body, contents, create_response, create_response_of, default_handler,
    gzencode, new_response, queue_res, request, send, serve, url,
};
use crate::factories::{FnFactory, SpyFactory};
use crate::support::{
    Calls, TempFile, arr, expect_thrown, same_object, throwable, thrown_message, transfer_exception,
};

/// `Utils::tryFopen('php://temp', 'r+')` with `data`.
fn temp_with(data: &[u8]) -> Resource {
    let resource = try_fopen(b"php://temp", b"r+").unwrap();
    fwrite(&resource, data).unwrap();
    assert!(rewind(&resource).unwrap());
    resource
}

/// The options with the factory for streams and responses.
fn both_factories<const N: usize>(
    factory: &Arc<SpyFactory>,
    others: [(&'static str, Value); N],
) -> PhpArray {
    let mut options = arr(others);
    options.insert("stream_factory", factory.value());
    options.insert("response_factory", factory.value());
    options
}

#[test]
fn test_response_body_is_built_via_stream_factory() {
    let server = queue_res();
    let factory = SpyFactory::new();
    let request = request("GET", &url(&server), &[]);
    let options = both_factories(&factory, []);
    let response = send(&default_handler(), &request, &options);
    assert_eq!(factory.response_calls().len(), 1);
    assert!(factory.made_stream(&body(&response)));
    assert_eq!(contents(&response), "hi there");
    assert!(factory.stream_resource_calls() >= 1);
}

#[test]
fn test_stream_option_body_is_built_via_stream_factory() {
    let server = queue_res();
    let factory = SpyFactory::new();
    let request = request("GET", &url(&server), &[]);
    let options = both_factories(&factory, [("stream", Value::Bool(true))]);
    let response = send(&default_handler(), &request, &options);
    assert_eq!(contents(&response), "hi there");
    // The stream option short-circuits sink creation, so only the body
    // source is wrapped by the stream factory, beneath Guzzle's decorators.
    assert_eq!(factory.stream_resource_calls(), 1);
}

#[rstest]
#[case::head_200("HEAD", 200)]
#[case::get_204("GET", 204)]
#[case::get_304("GET", 304)]
fn test_stream_option_yields_empty_factory_stream_for_no_content_response(
    #[case] method: &str,
    #[case] status: i64,
) {
    let server = serve(&[new_response(status, &[("Content-Length", "8")], "")]);
    let factory = SpyFactory::new();
    let options = arr([
        ("stream", Value::Bool(true)),
        ("stream_factory", factory.value()),
    ]);
    let request = request(method, &url(&server), &[]);
    let response = send(&default_handler(), &request, &options);
    assert_eq!(response.get_status_code(), status);
    assert!(factory.made_stream(&body(&response)));
    assert_eq!(factory.stream_calls().len(), 1);
    assert_eq!(contents(&response), "");
    let stream = body(&response).detach().unwrap();
    assert!(is_resource(&Value::Resource(stream.clone())));
    let meta = stream_get_meta_data(&stream).unwrap();
    let wrapper = meta.get(&Key::from("wrapper_type")).cloned();
    assert_ne!(wrapper, Some(Value::from("http")));
    fclose(&stream).unwrap();
}

#[test]
fn test_response_message_is_built_via_response_factory() {
    let factory = SpyFactory::new();
    let request = request("GET", "http://example.com", &[]);
    let options = arr([("response_factory", factory.value())]);
    let source = stream_for("body".into(), &PhpArray::new()).unwrap();
    let headers = ["HTTP/1.1 201 Created", "Foo: Bar"];
    let response = create_response_of(&request, &options, source, &headers).unwrap();
    let response = as_response(&response).unwrap();
    assert_eq!(factory.response_calls(), [(201, "Created".to_owned())]);
    assert_eq!(response.get_status_code(), 201);
    assert_eq!(response.get_reason_phrase(), "Created");
    assert_eq!(response.get_header_line(b"Foo"), "Bar");
    assert_eq!(response.get_protocol_version(), "1.1");
    assert_eq!(contents(response), "body");
}

/// The body of a streamed response from a resource with `data`, and how
/// often the factory wrapped a resource.
fn streamed_from_resource(data: &[u8], decode: bool, headers: &[&str]) -> (String, usize) {
    let factory = SpyFactory::new();
    let mut options = arr([
        ("stream", Value::Bool(true)),
        ("stream_factory", factory.value()),
    ]);
    if decode {
        options.insert("decode_content", Value::Bool(true));
    }
    let request = request("GET", "http://example.com", &[]);
    let transport = Transport::Resource(temp_with(data));
    let response = create_response(&request, &options, transport, headers);
    let response = response.unwrap().wait(true).unwrap();
    let body = contents(as_response(&response).unwrap());
    (body, factory.stream_resource_calls())
}

#[test]
fn test_gzip_decode_routes_body_source_through_stream_factory() {
    // The transport resource is wrapped via the stream factory once, up
    // front; the decode path then layers its decoder over that stream.
    let headers = ["HTTP/1.1 200 OK", "Content-Encoding: gzip"];
    let decoded = streamed_from_resource(&gzencode(b"decoded"), true, &headers);
    assert_eq!(decoded, ("decoded".to_owned(), 1));

    // A non-decoded streamed body source is wrapped exactly the same way.
    let plain = streamed_from_resource(b"plain", false, &["HTTP/1.1 200 OK"]);
    assert_eq!(plain, ("plain".to_owned(), 1));
}

#[test]
fn test_caller_resource_sink_is_not_closed_when_body_closes_with_custom_stream_factory() {
    let server = queue_res();
    let factory = SpyFactory::new();
    let sink = temp_with(b"");
    let options = both_factories(&factory, [("sink", Value::Resource(sink.clone()))]);
    let request = request("GET", &url(&server), &[]);
    let response = send(&default_handler(), &request, &options);
    assert_eq!(contents(&response), "hi there");
    assert!(factory.stream_resource_calls() >= 1);

    // Closing the response body must detach the caller's resource without
    // closing it (the FnStream close => detach contract).
    body(&response).close().unwrap();
    assert!(is_resource(&Value::Resource(sink.clone())));
    fclose(&sink).unwrap();
}

#[test]
fn test_caller_owned_write_only_resource_sink_does_not_use_stream_factory() {
    // StrictReadableResourceStreamFactory
    let calls = Calls::new();
    let recorded = calls.clone();
    let factory = FnFactory::value("StreamFactoryInterface", move |arguments| {
        let Value::Resource(resource) = &arguments[0] else {
            panic!("{arguments:?}");
        };
        recorded.record(arguments);
        let meta = stream_get_meta_data(resource).unwrap();
        let mode = meta.get(&Key::from("mode")).and_then(Value::to_php_string);
        let mode = mode.unwrap_or_default().to_string();
        if !mode.contains(['r', '+']) {
            let message = "resource is not readable";
            return Err(Thrown::new("RuntimeException", message, 0));
        }
        let stream = HttpFactory::new().create_stream_from_resource(resource.clone());
        stream.map(stream_to_value)
    });
    let server = queue_res();
    let file = TempFile::new();
    let sink = try_fopen(file.name(), b"w").unwrap();
    let options = arr([
        ("sink", Value::Resource(sink.clone())),
        ("stream_factory", factory),
    ]);
    let request = request("GET", &url(&server), &[]);
    let response = send(&default_handler(), &request, &options);
    assert_eq!(response.get_status_code(), 200);
    // Only the transport resource should go through the factory; the
    // caller-owned write-only sink must keep Guzzle's resource wrapper.
    assert_eq!(calls.count(), 1);
    body(&response).close().unwrap();
    assert!(is_resource(&Value::Resource(sink.clone())));
    fclose(&sink).unwrap();
    assert_eq!(file.read(), "hi there");
}

#[test]
fn test_file_path_sink_uses_lazy_open_stream_with_custom_stream_factory() {
    let server = queue_res();
    let factory = SpyFactory::new();
    let file = TempFile::new();
    let options = both_factories(&factory, [("sink", Value::from(file.path()))]);
    let request = request("GET", &url(&server), &[]);
    let response = send(&default_handler(), &request, &options);
    // String path sinks keep lazy open semantics and must not be routed
    // through the stream factory.
    let body = body(&response);
    assert!(!factory.made_stream(&body));
    assert_eq!(body.get_metadata(Some(b"uri")), Value::from(file.path()));
    assert_eq!(contents(&response), "hi there");
    body.close().unwrap();
}

#[test]
fn test_attempts_source_close_when_response_factory_fails() {
    let request = request("GET", "http://127.0.0.1:8126/", &[]);
    let factory_failure = throwable("RuntimeException", "factory failed");
    let close_failure = throwable("RuntimeException", "close failed");
    let (source, close_called) = source_whose_first_close_throws(&close_failure);
    let failure = to_thrown(&factory_failure);
    let factory = FnFactory::value("ResponseFactoryInterface", move |_| Err(failure.clone()));
    let options = arr([("response_factory", factory)]);
    let result = create_response_of(&request, &options, source, &["HTTP/1.1 200 OK"]);
    let e = expect_thrown(result, REQUEST_EXCEPTION, "");
    let message = "An error was encountered while creating the response";
    assert_eq!(thrown_message(&e), message);
    let previous = transfer_exception(&e).get_previous();
    assert!(same_object(&factory_failure, previous));
    assert!(close_called.load(Ordering::SeqCst));
}
