//! Upstream: guzzlehttp/guzzle tests/Handler/EasyHandleTest.php

use guzzle_psr7::Response;
use php2rs_compatibility_tools::value::{PhpArray, PhpObject, PhpString, Thrown, Value};
use php2rs_guzzle_guzzle::exception::{
    RESPONSE_EXCEPTION, RESPONSE_TRANSFER_EXCEPTION, instance_of,
};
use php2rs_guzzle_guzzle::handler::easy_handle::EasyHandle;
use psr_http_message::{MessageInterface as _, ResponseInterface as _};
use rstest::rstest;

use crate::factories::SpyFactory;
use crate::support::{
    arr, expect_thrown, get, new_request, response_with_body, std_class, transfer_exception,
};

/// `self::createEasyHandle()` with its sink and headers.
fn easy_handle(sink: &str, headers: &[&str]) -> EasyHandle {
    let sink = response_with_body(200, sink).get_body();
    let mut easy = EasyHandle::new(get("http://example.com"));
    easy.sink = Some(sink);
    set_headers(&mut easy, headers);
    easy
}

fn set_headers(easy: &mut EasyHandle, headers: &[&str]) {
    easy.headers = headers.iter().copied().map(PhpString::from).collect();
}

/// The response of `createResponse()`.
#[track_caller]
fn created(easy: &mut EasyHandle) -> Response {
    easy.create_response().unwrap();
    easy.response.clone().unwrap()
}

#[track_caller]
fn assert_header(response: &Response, name: &str, value: &str) {
    let line = response.get_header_line(name.as_bytes());
    assert_eq!(line.to_string_lossy(), value, "{name}");
}

#[test]
fn test_ensures_handle_exists() {
    let easy = easy_handle("", &[]);
    let message = "The EasyHandle has been released";
    expect_thrown(easy.handle(), "BadMethodCallException", message);
}

#[test]
fn test_effective_proxy_defaults_to_null() {
    assert_eq!(easy_handle("", &[]).effective_proxy, None);
}

#[test]
fn test_create_response_ignores_interim1xx_responses() {
    let headers = [
        "HTTP/1.1 103 Early Hints",
        "Link: </style.css>; rel=preload",
    ];
    let mut easy = easy_handle("", &headers);
    easy.create_response().unwrap();
    assert!(easy.response.is_none());

    set_headers(&mut easy, &["HTTP/1.1 200 OK", "Content-Length: 0"]);
    assert_eq!(created(&mut easy).get_status_code(), 200);
}

#[test]
fn test_create_response_ignores100_continue() {
    let mut easy = easy_handle("", &["HTTP/1.1 100 Continue"]);
    easy.create_response().unwrap();
    assert!(easy.response.is_none());
}

const SWITCHING: &str = "HTTP/1.1 101 Switching Protocols";

#[test]
fn test_create_response_preserves101_switching_protocols() {
    let headers = [SWITCHING, "Upgrade: websocket", "Connection: Upgrade"];
    let mut easy = easy_handle("", &headers);
    assert_eq!(created(&mut easy).get_status_code(), 101);
}

#[rstest]
#[case::lower_value("Upgrade: h2c")]
#[case::upper_value("upgrade: H2C")]
fn test_create_response_ignores101_of_cleartext_http2_upgrade(#[case] upgrade: &str) {
    let mut easy = easy_handle("", &[SWITCHING, "Connection: Upgrade", upgrade]);
    easy.requests_http2_upgrade = true;
    easy.create_response().unwrap();
    assert!(easy.response.is_none());
}

#[rstest]
#[case::websocket(&["Connection: Upgrade", "Upgrade: websocket"])]
#[case::no_fields(&[])]
fn test_create_response_preserves101_of_other_upgrade_for_cleartext_http2_request(
    #[case] fields: &[&str],
) {
    let mut easy = easy_handle("", &[&[SWITCHING], fields].concat());
    easy.requests_http2_upgrade = true;
    assert_eq!(created(&mut easy).get_status_code(), 101);
}

#[test]
fn test_create_response_preserves101_of_h2c_upgrade_that_libcurl_did_not_request() {
    let mut easy = easy_handle("", &[SWITCHING, "Connection: Upgrade", "Upgrade: h2c"]);
    assert_eq!(created(&mut easy).get_status_code(), 101);
}

fn decode_content(value: Value) -> PhpArray {
    arr([("decode_content", value)])
}

#[test]
fn test_invalid_response_framing_skips_decoded_header_rewrites() {
    let headers = [
        "HTTP/1.1 200 OK",
        "Content-Encoding: gzip",
        "Content-Length: 7",
        "Transfer-Encoding: chunked",
    ];
    let mut easy = easy_handle("encoded", &headers);
    easy.options = decode_content(Value::Bool(true));

    let response = created(&mut easy);
    let thrown = easy.failures.response_header.clone().unwrap();
    let failure = transfer_exception(&thrown);
    assert_header(failure.get_response().unwrap(), "Content-Length", "7");
    assert_eq!(
        failure.get_message().to_string_lossy(),
        "A response must not contain both Content-Length and Transfer-Encoding"
    );
    let previous = failure.get_previous().unwrap();
    assert!(instance_of(previous, "RuntimeException"));
    assert!(instance_of(&thrown, RESPONSE_TRANSFER_EXCEPTION));
    assert_header(&response, "Content-Encoding", "gzip");
    assert_header(&response, "Content-Length", "7");
    assert_header(&response, "Transfer-Encoding", "chunked");
    assert!(!response.has_header(b"x-encoded-content-encoding"));
    assert!(!response.has_header(b"x-encoded-content-length"));
}

#[test]
fn test_create_response_stores_overflow_as_plain_response_exception() {
    let overflow = format!("{}0", i64::MAX);
    let length = format!("Content-Length: {overflow}");
    let mut easy = easy_handle("", &["HTTP/1.1 200 OK", &length]);

    let response = created(&mut easy);
    let failure = easy.failures.response_header.clone().unwrap();
    let previous = transfer_exception(&failure).get_previous().unwrap();
    assert!(instance_of(previous, "OverflowException"));
    assert!(instance_of(&failure, RESPONSE_EXCEPTION));
    assert!(!instance_of(&failure, RESPONSE_TRANSFER_EXCEPTION));
    assert_header(&response, "Content-Length", &overflow);
}

#[test]
fn test_bodiless_response_ignores_invalid_framing_and_clears_earlier_failure() {
    let mut easy = easy_handle("", &["HTTP/1.1 200 OK", "Content-Length: bad"]);
    easy.create_response().unwrap();
    let failure = easy.failures.response_header.clone().unwrap();
    assert!(instance_of(&failure, RESPONSE_TRANSFER_EXCEPTION));

    easy.request = new_request("HEAD", "http://example.com", &[], None);
    let headers = [
        "HTTP/1.1 200 OK",
        "Content-Length: bad",
        "Transfer-Encoding: chunked",
    ];
    set_headers(&mut easy, &headers);
    let response = created(&mut easy);
    assert!(easy.failures.response_header.is_none());
    assert_header(&response, "Content-Length", "bad");
    assert_header(&response, "Transfer-Encoding", "chunked");
}

#[test]
fn test_decoded_content_length_is_omitted_when_sink_has_content() {
    let headers = [
        "HTTP/1.1 200 OK",
        "Content-Encoding: gzip",
        "Content-Length: 3",
    ];
    let mut easy = easy_handle("previous", &headers);
    easy.options = decode_content(Value::Bool(true));

    let response = created(&mut easy);
    assert!(!response.has_header(b"Content-Encoding"));
    assert!(!response.has_header(b"Content-Length"));
    assert_header(&response, "x-encoded-content-encoding", "gzip");
    assert_header(&response, "x-encoded-content-length", "3");
}

#[test]
fn test_decoded_content_length_combines_mixed_case_fields() {
    let headers = [
        "HTTP/1.1 200 OK",
        "Content-Encoding: gzip",
        "Content-Length: 3",
        "content-length: 3",
    ];
    let mut easy = easy_handle("decoded", &headers);
    easy.options = decode_content(Value::Bool(true));

    let response = created(&mut easy);
    assert!(!response.has_header(b"Content-Length"));
    let lengths = response.get_header(b"x-encoded-content-length");
    assert_eq!(lengths, ["3", "3"].map(PhpString::from));
}

#[test]
fn test_decoded_content_encoding_combines_mixed_case_fields() {
    let headers = [
        "HTTP/1.1 200 OK",
        "Content-Encoding: gzip",
        "content-encoding: identity",
    ];
    let mut easy = easy_handle("decoded", &headers);
    easy.options = arr([("decode_content", Value::Bool(true))]);
    let response = created(&mut easy);
    assert!(!response.has_header(b"Content-Encoding"));
    let encodings = response.get_header(b"x-encoded-content-encoding");
    let expected = [PhpString::from("gzip"), PhpString::from("identity")];
    assert_eq!(encodings, expected);
}

#[test]
fn test_zero_string_decode_content_preserves_encoded_headers() {
    let headers = [
        "HTTP/1.1 200 OK",
        "Content-Encoding: gzip",
        "Content-Length: 4",
    ];
    let mut easy = easy_handle("decoded", &headers);
    easy.options = decode_content(Value::from("0"));

    let response = created(&mut easy);
    assert_header(&response, "x-encoded-content-encoding", "gzip");
    assert_header(&response, "x-encoded-content-length", "4");
    assert!(!response.has_header(b"content-encoding"));
}

#[test]
fn test_create_response_preserves_mixed_case_duplicate_headers() {
    let headers = ["HTTP/1.1 200 OK", "Set-Cookie: a=1", "set-cookie: b=2"];
    let response = created(&mut easy_handle("", &headers));
    let cookies = response.get_header(b"Set-Cookie");
    assert_eq!(cookies, ["a=1", "b=2"].map(PhpString::from));
}

/// A `ResponseFactoryInterface` that throws.
#[derive(Debug)]
struct FailingFactory;

impl PhpObject for FailingFactory {
    fn class(&self) -> &'static str {
        "FailingFactory"
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn instance_of(&self, class: &str) -> bool {
        class == "Psr\\Http\\Message\\ResponseFactoryInterface"
    }

    fn call_method(&self, name: &str, _arguments: &[Value]) -> Option<Result<Value, Thrown>> {
        let thrown = || Err(Thrown::new("RuntimeException", "factory failed", 0));
        (name == "createResponse").then(thrown)
    }
}

#[test]
fn test_create_response_propagates_response_factory_exceptions() {
    let mut easy = easy_handle("", &["HTTP/1.1 200 OK"]);
    easy.options = arr([("response_factory", Value::new_object(FailingFactory))]);
    expect_thrown(easy.create_response(), "RuntimeException", "factory failed");
}

#[test]
fn test_create_response_rejects_invalid_response_factory() {
    let mut easy = easy_handle("", &["HTTP/1.1 200 OK"]);
    easy.options = arr([("response_factory", std_class())]);
    let message =
        "response_factory must be an instance of Psr\\Http\\Message\\ResponseFactoryInterface";
    expect_thrown(easy.create_response(), "InvalidArgumentException", message);
}

#[test]
fn test_create_response_is_built_via_configured_response_factory() {
    let factory = SpyFactory::new();
    let mut easy = easy_handle("hi", &["HTTP/1.1 200 OK", "Foo: Bar"]);
    easy.options = arr([("response_factory", factory.value())]);

    let response = created(&mut easy);

    assert_eq!(factory.response_calls(), [(200, "OK".to_owned())]);
    assert_eq!(response.get_status_code(), 200);
    assert_header(&response, "Foo", "Bar");
    assert_eq!(response.get_body().to_php_string().unwrap(), "hi");
}
