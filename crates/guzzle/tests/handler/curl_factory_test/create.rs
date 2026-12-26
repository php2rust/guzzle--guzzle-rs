//! Creating, releasing and closing.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use std::sync::Arc;

use guzzle_psr7::Request;
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::no_seek_stream::NoSeekStream;
use guzzle_psr7::pump_stream::PumpStream;
use guzzle_psr7::utils::{stream_for, stream_to_value};
use php2rs_compatibility_tools::curl::constants::{
    CURL_PREREQFUNC_ABORT, CURL_PREREQFUNC_OK, CURL_VERSION_SSL, CURLOPT_CERTINFO,
    CURLOPT_CONNECTTIMEOUT_MS, CURLOPT_CUSTOMREQUEST, CURLOPT_FORBID_REUSE, CURLOPT_HEADER,
    CURLOPT_HEADERFUNCTION, CURLOPT_HTTPHEADER, CURLOPT_LOW_SPEED_LIMIT, CURLOPT_NOBODY,
    CURLOPT_PATH_AS_IS, CURLOPT_POSTFIELDS, CURLOPT_PREREQFUNCTION, CURLOPT_PROGRESSFUNCTION,
    CURLOPT_PROTOCOLS, CURLOPT_PROTOCOLS_STR, CURLOPT_PROXY, CURLOPT_READFUNCTION,
    CURLOPT_RETURNTRANSFER, CURLOPT_SSL_OPTIONS, CURLOPT_SUPPRESS_CONNECT_HEADERS, CURLOPT_UPLOAD,
    CURLOPT_URL, CURLOPT_WRITEFUNCTION, CURLOPT_XFERINFOFUNCTION, CURLPROTO_HTTPS,
    CURLSSLOPT_ALLOW_BEAST,
};
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Thrown, Value};
use php2rs_guzzle_guzzle::handler::CurlHandler;
use php2rs_guzzle_guzzle::handler::curl_factory::{
    CurlFactory, CurlFactoryInterface as _, FactoryObject,
};
use php2rs_guzzle_guzzle::handler::curl_functions::{Capture, capture};
use php2rs_guzzle_guzzle::php::callable;
use psr_http_message::{RequestInterface as _, Stream};
use rstest::rstest;

use super::{
    REQUEST_EXCEPTION, URL, assert_invalid, assert_refused, create, create_on, create_request_on,
    curl, curl_version, factory, raw, try_create,
};
use crate::server::Server;
use crate::support::{
    Calls, arr, expect_thrown, get, list, new_request, strings, transfer_exception,
};

/// Whether `$_SERVER['_curl'][CURLOPT_HTTPHEADER]` has a line.
#[track_caller]
fn has_header(line: &str) -> bool {
    let Some(Value::Array(lines)) = curl(CURLOPT_HTTPHEADER) else {
        panic!("no CURLOPT_HTTPHEADER");
    };
    lines.values().any(|value| *value == Value::from(line))
}

#[track_caller]
fn assert_protocols(expected: &str) {
    assert_eq!(curl(CURLOPT_PROTOCOLS_STR), Some(Value::from(expected)));
    assert_eq!(curl(CURLOPT_PROTOCOLS), None);
}

#[test]
fn test_creates_curl_handle() {
    let stream = stream_for("".into(), &PhpArray::new()).unwrap();
    let body = stream_for("testing".into(), &PhpArray::new()).unwrap();
    let headers = strings(&[("Hi", " 123"), ("Content-Length", "7")]);
    let request =
        Request::new(b"PUT", URL.as_bytes(), &headers, Some(body.into()), b"1.1").unwrap();
    let options = arr([("sink", stream_to_value(stream.clone()))]);

    let easy = factory(3).create(&request, &options).unwrap();

    let sink = easy.lock().sink.clone().unwrap();
    assert!(Arc::ptr_eq(&sink, &stream));
    assert!(easy.lock().handle.is_some());
    assert_eq!(curl(CURLOPT_CUSTOMREQUEST), Some(Value::from("PUT")));
    assert_eq!(curl(CURLOPT_URL), Some(Value::from(URL)));
    // Sends via post fields when the request is small enough
    assert_eq!(curl(CURLOPT_POSTFIELDS), Some(Value::from("testing")));
    assert!(!curl(CURLOPT_RETURNTRANSFER).unwrap().is_truthy());
    assert!(!curl(CURLOPT_HEADER).unwrap().is_truthy());
    assert_eq!(curl(CURLOPT_CONNECTTIMEOUT_MS), Some(Value::Int(60_000)));
    let function = curl(CURLOPT_HEADERFUNCTION).unwrap();
    assert_eq!(function.debug_type(), "Closure");
    assert_protocols("http,https");
    assert!(has_header("Expect:"));
    assert!(has_header("Accept:"));
    assert!(has_header("Content-Type:"));
    assert!(has_header("Hi: 123"));
    assert!(has_header("Host: 127.0.0.1:8126"));
}

/// The `proxy` option of the tunnel tests.
fn proxy() -> PhpArray {
    strings(&[("proxy", "http://127.0.0.1:8125")])
}

#[test]
fn test_suppresses_proxy_connect_headers_for_tunneled_requests() {
    let factory = factory(3);
    let easy = factory
        .create(&get("https://example.com"), &proxy())
        .unwrap();
    factory.release(&easy).unwrap();
    let suppressed = curl(CURLOPT_SUPPRESS_CONNECT_HEADERS);
    assert_eq!(suppressed, Some(Value::Bool(true)));
}

#[test]
fn test_does_not_suppress_connect_headers_without_proxy_tunnel() {
    let factory = factory(3);
    let easy = factory
        .create(&get("http://example.com"), &proxy())
        .unwrap();
    factory.release(&easy).unwrap();
    assert_eq!(curl(CURLOPT_SUPPRESS_CONNECT_HEADERS), None);
}

#[test]
fn test_rejects_tunneled_proxy_requests_on_unsupported_curl() {
    let result = create_on(&factory(3), "7.53.0", "https://example.com", &proxy());
    expect_thrown(
        result,
        REQUEST_EXCEPTION,
        "Tunneling requests through an HTTP proxy is not supported by the installed libcurl; \
         libcurl 7.54.0 or newer is required.",
    );
}

#[test]
fn test_allows_tunneled_proxy_at_libcurl754() {
    let factory = factory(3);
    let easy = create_on(&factory, "7.54.0", "https://example.com", &proxy()).unwrap();
    factory.release(&easy).unwrap();
    let address = Some(Value::from("http://127.0.0.1:8125"));
    assert_eq!(curl(CURLOPT_PROXY), address);
    let suppressed = curl(CURLOPT_SUPPRESS_CONNECT_HEADERS);
    assert_eq!(suppressed, Some(Value::Bool(true)));
}

#[test]
fn test_close_clears_idle_handles() {
    let factory = factory(3);
    let easy = factory.create(&get(URL), &PhpArray::new()).unwrap();
    factory.release(&easy).unwrap();
    assert_eq!(factory.idle_handles(), 1);
    factory.close().unwrap();
    assert_eq!(factory.idle_handles(), 0);
}

#[test]
fn test_release_clears_callbacks_before_discarding_handle() {
    let factory = factory(0);
    let progress = arr([("progress", callable(|_| Ok(Value::Null)))]);
    let easy = factory.create(&get(URL), &progress).unwrap();
    assert!(curl(CURLOPT_HEADERFUNCTION).is_some());

    factory.release(&easy).unwrap();

    for option in [
        CURLOPT_HEADERFUNCTION,
        CURLOPT_READFUNCTION,
        CURLOPT_WRITEFUNCTION,
        CURLOPT_PROGRESSFUNCTION,
        CURLOPT_XFERINFOFUNCTION,
    ] {
        assert_eq!(curl(option), None, "{option}");
    }
    assert_eq!(factory.idle_handles(), 0);
}

#[test]
fn test_stale_handle_cleanup_does_not_drop_captured_options() {
    let stale_factory = factory(1);
    let stale = stale_factory.create(&get(URL), &PhpArray::new()).unwrap();
    stale_factory.release(&stale).unwrap();

    let factory = CurlFactory::new(1);
    let easy = factory.create(&get(URL), &PhpArray::new()).unwrap();
    assert!(curl(CURLOPT_HEADERFUNCTION).is_some());
    // The stale factory clears the callbacks on its idle handle
    drop(stale_factory);
    assert!(curl(CURLOPT_HEADERFUNCTION).is_some());
    factory.release(&easy).unwrap();
}

#[test]
fn test_close_is_idempotent() {
    let factory = factory(3);
    factory.close().unwrap();
    factory.close().unwrap();
    assert_eq!(factory.idle_handles(), 0);
}

const CLOSED: &str = "Cannot use the cURL factory after it has been closed.";

#[test]
fn test_create_after_close_throws() {
    let factory = factory(3);
    factory.close().unwrap();
    let result = factory.create(&get(URL), &PhpArray::new());
    expect_thrown(result, "BadMethodCallException", CLOSED);
}

#[test]
fn test_release_after_close_throws() {
    let factory = factory(3);
    let easy = factory.create(&get(URL), &PhpArray::new()).unwrap();
    factory.close().unwrap();
    let result = factory.release(&easy);
    expect_thrown(result, "BadMethodCallException", CLOSED);
}

#[test]
fn test_head_requests_with_an_unknown_body_size_use_nobody() {
    let body = PumpStream::new(Box::new(|_| Ok(None)), &PhpArray::new());
    let headers = strings(&[("Transfer-Encoding", "chunked"), ("Expect", "100-continue")]);
    let body = Some(body.unwrap().into());
    let request = Request::new(b"HEAD", URL.as_bytes(), &headers, body, b"1.1").unwrap();
    let factory = factory(1);
    let easy = factory.create(&request, &PhpArray::new()).unwrap();

    assert_eq!(curl(CURLOPT_NOBODY), Some(Value::Bool(true)));
    assert_eq!(curl(CURLOPT_CUSTOMREQUEST), None);
    assert_eq!(curl(CURLOPT_UPLOAD), None);
    assert_eq!(curl(CURLOPT_READFUNCTION), None);
    assert!(!has_header("Transfer-Encoding: chunked"));
    assert!(!has_header("Expect: 100-continue"));
    factory.release(&easy).unwrap();
}

#[test]
fn test_head_requests_never_probe_the_body_size() {
    let body = stream_for("hello".into(), &PhpArray::new()).unwrap();
    let size = || {
        let message = "The body must not be probed for HEAD requests.";
        Err(Thrown::new("RuntimeException", message, 0))
    };
    let methods = FnMethods::new().get_size(size);
    let body: Stream = FnStream::decorate(&body, methods);
    let headers = strings(&[("Expect", "100-Continue")]);
    let request =
        Request::new(b"HEAD", URL.as_bytes(), &headers, Some(body.into()), b"1.1").unwrap();
    curl_version("8.17.0", CURL_VERSION_SSL);
    let factory = factory(1);
    let easy = factory.create(&request, &PhpArray::new()).unwrap();

    assert_eq!(curl(CURLOPT_NOBODY), Some(Value::Bool(true)));
    assert_eq!(curl(CURLOPT_CUSTOMREQUEST), None);
    super::headers::receive(&easy, &["HTTP/1.1 200 OK\r\n", "\r\n"]);
    assert_eq!(curl(CURLOPT_FORBID_REUSE), None);
    factory.release(&easy).unwrap();
}

#[test]
fn test_allows_certinfo_curl_option() {
    create(URL, &raw(CURLOPT_CERTINFO, true));
    assert_eq!(curl(CURLOPT_CERTINFO), Some(Value::Bool(true)));
}

#[test]
fn test_allows_prereq_function_curl_option() {
    let callback = callable(|_| Ok(Value::Int(CURL_PREREQFUNC_OK)));
    create(URL, &raw(CURLOPT_PREREQFUNCTION, callback.clone()));
    let set = curl(CURLOPT_PREREQFUNCTION).unwrap();
    assert!(set.identical(&callback));
}

#[test]
fn test_prereq_function_abort_uses_existing_curl_error_path() {
    let server = Server::start();
    let calls = Calls::new();
    let callback = calls.returning(Value::Int(CURL_PREREQFUNC_ABORT));
    let factory = FactoryObject::value(Arc::new(factory(1)));
    let handler = CurlHandler::new(&arr([("handle_factory", factory)])).unwrap();
    let request = get(&format!("http://127.0.0.1:{}/", server.port()));
    let promise = handler.invoke(&request, &raw(CURLOPT_PREREQFUNCTION, callback));
    expect_thrown(promise.unwrap().wait(true), REQUEST_EXCEPTION, "cURL error");
    assert_eq!(calls.count(), 1);
}

#[test]
fn test_allows_ssl_options_curl_option_on_fixed_curl_version() {
    let options = raw(CURLOPT_SSL_OPTIONS, CURLSSLOPT_ALLOW_BEAST);
    create_on(&factory(1), "7.83.1", URL, &options).unwrap();
    let set = curl(CURLOPT_SSL_OPTIONS);
    assert_eq!(set, Some(Value::Int(CURLSSLOPT_ALLOW_BEAST)));
}

#[test]
fn test_rejects_ssl_options_curl_option_on_affected_curl_version() {
    assert_rejected_before_body(
        "7.83.0",
        &raw(CURLOPT_SSL_OPTIONS, CURLSSLOPT_ALLOW_BEAST),
        "The CURLOPT_SSL_OPTIONS cURL option requires libcurl 7.83.1 or newer.",
    );
}

/// The factory rejects a PUT request before it reads the body, which it
/// could not rewind.
#[track_caller]
fn assert_rejected_before_body(version: &str, options: &PhpArray, message: &str) {
    let body = stream_for("abc".into(), &PhpArray::new()).unwrap();
    let body: Stream = NoSeekStream::new(body);
    let source = Some(Arc::clone(&body).into());
    let request = Request::new(b"PUT", URL.as_bytes(), &PhpArray::new(), source, b"1.1").unwrap();
    let easy = create_request_on(&factory(1), version, &request, options);
    let e = expect_thrown(easy, REQUEST_EXCEPTION, message);
    assert_eq!(
        transfer_exception(&e).get_request().get_method().as_bytes(),
        b"PUT"
    );
    assert_eq!(body.tell().unwrap(), 0);
}

#[test]
fn test_allows_path_as_is_curl_option_on_fixed_curl_version() {
    let options = raw(CURLOPT_PATH_AS_IS, true);
    create_on(&factory(1), "7.84.0", URL, &options).unwrap();
    assert_eq!(curl(CURLOPT_PATH_AS_IS), Some(Value::Bool(true)));
}

#[test]
fn test_rejects_path_as_is_curl_option_on_affected_curl_version() {
    assert_rejected_before_body(
        "7.83.1",
        &raw(CURLOPT_PATH_AS_IS, true),
        "The CURLOPT_PATH_AS_IS cURL option requires libcurl 7.84.0 or newer.",
    );
}

/// `['protocols' => $protocols]`.
fn protocols(protocols: &[&str]) -> PhpArray {
    arr([("protocols", list(protocols))])
}

#[test]
fn test_protocols_option_can_restrict_curl_protocols() {
    create("https://example.com", &protocols(&["https"]));
    assert_protocols("https");
}

#[test]
fn test_protocols_option_falls_back_to_curl_protocols_when_runtime_does_not_support_protocols_str()
{
    let options = protocols(&["https"]);
    create_on(&factory(3), "7.84.0", "https://example.com", &options).unwrap();
    assert_eq!(curl(CURLOPT_PROTOCOLS), Some(Value::Int(CURLPROTO_HTTPS)));
    assert_eq!(curl(CURLOPT_PROTOCOLS_STR), None);
}

#[test]
fn test_protocols_option_uses_protocols_str_when_runtime_supports_it() {
    let options = protocols(&["https"]);
    create_on(&factory(3), "7.85.0", "https://example.com", &options).unwrap();
    assert_protocols("https");
}

#[test]
fn test_sends_method_with_every_token_character() {
    let method = "aZ09!#$%&'*+-.^_`|~";
    let request = new_request(method, URL, &[], None);
    let _easy = factory(3).create(&request, &PhpArray::new()).unwrap();
    assert_text(CURLOPT_CUSTOMREQUEST, method);
}

const NOT_ALLOWED: &str = "not allowed by the protocols request option";

#[test]
fn test_protocols_option_rejects_disallowed_curl_scheme() {
    assert_refused("http://example.com", &protocols(&["https"]), NOT_ALLOWED);
}

#[test]
fn test_rejects_unsupported_scheme() {
    let message = "The scheme 'ftp' is not supported.";
    assert_refused("ftp://example.com", &PhpArray::new(), message);
}

#[test]
fn test_rejects_unsupported_scheme_before_missing_host() {
    let message = "The scheme 'file' is not supported.";
    assert_refused("file:///etc/passwd", &PhpArray::new(), message);
}

#[test]
fn test_protocols_option_rejects_before_missing_host() {
    assert_refused("http:/generate_204", &protocols(&["https"]), NOT_ALLOWED);
}

#[rstest]
#[case::relative_path("baz")]
#[case::host_like_relative_path("gstatic.com/generate_204")]
#[case::path_starting_with_colon_slash_slash("://gstatic.com/generate_204")]
#[case::absolute_path("/generate_204")]
#[case::scheme_without_host("https:/generate_204")]
fn test_rejects_request_uri_missing_scheme_or_host(#[case] uri: &str) {
    assert_refused(uri, &PhpArray::new(), "URI must include a scheme and host");
}

#[rstest]
#[case::empty(list(&[]))]
#[case::non_array(Value::from("https"))]
#[case::non_string(Value::Array(PhpArray::list([Value::Int(123)])))]
#[case::unsupported(list(&["ftp"]))]
fn test_protocols_option_rejects_invalid_values(#[case] protocols: Value) {
    let result = try_create("http://example.com", &arr([("protocols", protocols)]));
    expect_thrown(result, "InvalidArgumentException", "protocols");
}

#[test]
fn test_throws_when_curl_option_cannot_be_applied() {
    let factory = factory(3);
    capture(Capture {
        setopt_fail: Some(CURLOPT_LOW_SPEED_LIMIT),
        ..Default::default()
    });
    let result = factory.create(&get(URL), &raw(CURLOPT_LOW_SPEED_LIMIT, 10));
    let message = "Unable to set cURL option CURLOPT_LOW_SPEED_LIMIT";
    expect_thrown(result, "InvalidArgumentException", message);
}

#[test]
fn test_throws_when_curl_option_name_is_invalid() {
    let options = arr([("not-a-curl-option", Value::Bool(true))]);
    let message = "Invalid cURL option \"not-a-curl-option\".";
    assert_invalid(URL, &arr([("curl", Value::Array(options))]), &[message]);
}

/// A string as PHP compares it with `assertEquals()`.
#[track_caller]
pub(super) fn assert_text(option: i64, expected: &str) {
    assert_eq!(curl(option), Some(Value::String(PhpString::from(expected))));
}
