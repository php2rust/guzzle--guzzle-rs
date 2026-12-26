//! The tests of StreamHandlerTest.php on the transport of a rejected
//! response and on the options that set up a transfer.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use guzzle_promises::exception::Throws;
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::utils::{StreamSource, stream_for, try_fopen};
use php2rs_compatibility_tools::value::stream::{feof, fgets, is_resource, stream_get_meta_data};
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Thrown, Value};
use php2rs_guzzle_guzzle::exception::{RESPONSE_EXCEPTION, instance_of};
use php2rs_guzzle_guzzle::handler::stream_handler::{
    Notifications, Transport, apply_handler_options, apply_proxy,
};
use php2rs_guzzle_guzzle::php::{as_response, callable};
use psr_http_message::{
    MessageInterface as _, RequestInterface as _, ResponseInterface as _, Stream,
};
use rstest::rstest;

use super::proxy::with_proxy_environment;
use super::{
    INVALID_ARGUMENT, REQUEST_EXCEPTION, body, context_options, create_response,
    create_response_of, default_handler, gzencode, new_response, option, queue_res, request, run,
    send, serve, stream_of, url,
};
use crate::foreign_uri::ForeignUri;
use crate::server::Server;
use crate::support::{
    arr, expect_thrown, same_object, same_request, throwable, thrown_message, transfer_exception,
};

/// `__DIR__`.
const DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/handler/stream_handler_test"
);

/// `getSendResult($opts)`: a streamed GET to the server.
fn get_send_result(server: &Server, mut options: PhpArray) -> Throws<Value> {
    options.insert("stream", Value::Bool(true));
    run(
        &default_handler(),
        &request("GET", &url(server), &[]),
        &options,
    )
}

/// `applyProxy($uri, [], $proxy)`, which throws.
#[track_caller]
fn proxy_failure(uri: &str, proxy: &str, class: &str, message: &str) {
    let mut context = PhpArray::new();
    let result = apply_proxy(&request("GET", uri, &[]), &mut context, &Value::from(proxy));
    expect_thrown(result, class, message);
}

#[rstest]
#[case::buffered(PhpArray::new())]
#[case::streamed(arr([("stream", Value::Bool(true))]))]
fn test_attempts_source_close_when_on_headers_fails(#[case] mut options: PhpArray) {
    let request = request("GET", "http://127.0.0.1:8126/", &[]);
    let close_called = Arc::new(AtomicBool::new(false));
    let called = Arc::clone(&close_called);
    let source: Stream = FnStream::decorate(
        &stream_of("ab"),
        FnMethods::new().close(move || {
            called.store(true, Ordering::SeqCst);
            Err(Thrown::new("RuntimeException", "close failed", 0))
        }),
    );
    let callback_failure = throwable("RuntimeException", "rejected");
    let thrown = callback_failure.clone();
    options.insert("on_headers", callable(move |_| Err(thrown.clone())));

    let headers = ["HTTP/1.1 200 OK", "Content-Length: 2"];
    let result = create_response_of(&request, &options, source, &headers);
    let e = expect_thrown(result, RESPONSE_EXCEPTION, "");
    assert_eq!(
        thrown_message(&e),
        "An error was encountered during the on_headers event"
    );
    let exception = transfer_exception(&e);
    assert!(same_object(&callback_failure, exception.get_previous()));
    let body = exception.get_response().unwrap().get_body();
    assert_eq!(body.to_php_string().unwrap(), "");

    assert!(close_called.load(Ordering::SeqCst));
}

#[test]
fn test_can_set_verify_to_dir() {
    let server = queue_res();
    let res = get_send_result(&server, arr([("verify", Value::from(DIR))])).unwrap();
    let ssl = context_options(&res, "ssl");
    assert_eq!(option(&ssl, "capath"), Value::from(DIR));
    assert_eq!(ssl.get(&Key::from("cafile")), None);
}

#[test]
fn test_closes_transport_when_response_headers_are_rejected() {
    let request = request("GET", "http://127.0.0.1:8126/", &[]);
    let transport = try_fopen(b"php://temp", b"r+").unwrap();

    let result = create_response(
        &request,
        &PhpArray::new(),
        Transport::Resource(transport.clone()),
        &["HTTP/1.1 200 OK", "junk"],
    )
    .and_then(|promise| promise.wait(true));
    let e = expect_thrown(result, REQUEST_EXCEPTION, "");
    assert_eq!(
        thrown_message(&e),
        "An error was encountered while creating the response"
    );

    assert!(!is_resource(&Value::Resource(transport)));
}

#[test]
fn test_debug_attribute_ignores_empty_value() {
    // The notification callback of the context parameters.
    let mut params = Notifications::default();
    apply_handler_options(
        &request("GET", "http://127.0.0.1:8126/", &[]),
        &mut PhpArray::new(),
        &arr([("debug", Value::Int(0))]),
        &mut params,
        &Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    assert!(params.is_empty());
}

#[test]
fn test_decoded_content_encoding_combines_mixed_case_fields() {
    let request = request("GET", "http://example.com", &[]);
    let headers = [
        "HTTP/1.1 200 OK",
        "Content-Encoding: identity",
        "content-encoding: gzip",
    ];
    let encoded = StreamSource::from(gzencode(b"test").as_slice());
    let source = stream_for(encoded, &PhpArray::new()).unwrap();

    let options = arr([("decode_content", Value::Bool(true))]);
    let response = create_response_of(&request, &options, source, &headers).unwrap();
    let response = as_response(&response).unwrap();

    assert_eq!(response.get_body().to_php_string().unwrap(), "test");
    assert!(!response.has_header(b"Content-Encoding"));
    assert_eq!(
        response.get_header(b"x-encoded-content-encoding"),
        [PhpString::from("identity"), PhpString::from("gzip")]
    );
}

#[test]
fn test_does_not_classify_missing_ssl_key_by_its_path() {
    let server = queue_res();
    let key = Value::from("/does/not/exist/Connection refused");
    let result = get_send_result(&server, arr([("ssl_key", key)]));
    let e = expect_thrown(result, REQUEST_EXCEPTION, "");
    assert_eq!(
        thrown_message(&e),
        "SSL private key not found: /does/not/exist/Connection refused"
    );
    let previous = transfer_exception(&e).get_previous().unwrap();
    assert!(instance_of(previous, "RuntimeException"));
}

#[test]
fn test_does_not_transfer_a_foreign_uri_host_with_an_authority_delimiter() {
    let server = serve(&[new_response(200, &[], "")]);
    let uri = ForeignUri {
        scheme: PhpString::from("http"),
        host: PhpString::from("blocked.example.com@127.0.0.1"),
        port: Some(server.port().into()),
        ..ForeignUri::default()
    };
    let request = request("GET", &url(&server), &[])
        .with_uri(Arc::new(uri), true)
        .unwrap();

    let result = run(&default_handler(), &request, &PhpArray::new());
    expect_thrown(result, REQUEST_EXCEPTION, "must be a valid RFC 3986 host");

    assert_eq!(server.received().len(), 0);
}

#[test]
fn test_honors_read_timeout() {
    let server = Server::start();
    let uri = format!("{}guzzle-server/read-timeout", url(&server));
    let options = arr([
        ("read_timeout", Value::Float(1.5)),
        ("stream", Value::Bool(true)),
    ]);
    let response = send(&default_handler(), &request("GET", &uri, &[]), &options);
    assert_eq!(response.get_status_code(), 200);
    assert_eq!(response.get_reason_phrase(), "OK");
    let body = body(&response).detach().unwrap();
    let line = fgets(&body, None).unwrap();
    assert_eq!(line, Some(PhpString::from("sleeping 60 seconds ...\n")));
    assert_eq!(fgets(&body, None).unwrap(), None);
    let meta_data = stream_get_meta_data(&body).unwrap();
    assert_eq!(option(&meta_data, "timed_out"), Value::Bool(true));
    assert!(!feof(&body).unwrap());
}

#[test]
fn test_proxy_tls_leaves_verify_alone_without_tls_proxy() {
    let server = queue_res();
    let proxy_tls = Value::Array(arr([("verify", Value::Bool(false))]));
    let options = arr([
        ("proxy", Value::from(url(&server))),
        ("proxy_tls", proxy_tls),
    ]);
    let res = get_send_result(&server, options).unwrap();

    let ssl = context_options(&res, "ssl");
    assert_eq!(option(&ssl, "verify_peer"), Value::Bool(true));
}

#[test]
fn test_rejects_credentials_in_raw_transport_proxy() {
    proxy_failure(
        "http://example.com",
        "tcp://user:pass@proxy.example.com:8125",
        INVALID_ARGUMENT,
        "The \"tcp\" proxy transport does not support credentials in the proxy URL.",
    );
}

#[test]
fn test_rejects_https_requests_through_environment_tls_transport_proxy() {
    with_proxy_environment(
        "transport::test_rejects_https_requests_through_environment_tls_transport_proxy",
        &[("HTTPS_PROXY", "tlsv1.2://127.0.0.1:1")],
        || {
            let request = request("GET", "https://127.0.0.1:8125/", &[]);

            let result = run(&default_handler(), &request, &PhpArray::new());
            let e = expect_thrown(result, REQUEST_EXCEPTION, "");
            assert_eq!(
                thrown_message(&e),
                "HTTPS requests through the \"tlsv1.2\" proxy transport are not supported by \
                 the stream handler."
            );
            assert!(same_request(&request, transfer_exception(&e).get_request()));
        },
    );
}

#[test]
fn test_rejects_https_requests_through_tls_transport_proxy() {
    proxy_failure(
        "https://example.com",
        "tls://127.0.0.1:8125",
        REQUEST_EXCEPTION,
        "HTTPS requests through the \"tls\" proxy transport are not supported by the stream \
         handler.",
    );
}

#[test]
fn test_validates_proxy_tls() {
    let server = queue_res();
    let proxy_tls = Value::Array(arr([("cert", Value::from(DIR))]));
    expect_thrown(
        get_send_result(&server, arr([("proxy_tls", proxy_tls)])),
        INVALID_ARGUMENT,
        "Invalid proxy_tls request option: unknown key provided",
    );
}
