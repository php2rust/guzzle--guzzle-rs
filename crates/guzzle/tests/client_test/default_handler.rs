//! The tests of ClientTest.php that use the default handler.
//!
//! Upstream: guzzlehttp/guzzle tests/ClientTest.php

use guzzle_psr7::Request;
use guzzle_psr7::multipart_stream::MultipartStream;
use guzzle_psr7::utils::try_fopen;
use php2rs_compatibility_tools::curl::constants::{
    CURL_LOCK_DATA_DNS, CURL_LOCK_DATA_SSL_SESSION, CURL_VERSION_HTTP2, CURL_VERSION_SSL,
    CURLMOPT_MAX_HOST_CONNECTIONS, CURLMOPT_MAX_TOTAL_CONNECTIONS, CURLOPT_ENCODING,
    CURLSHOPT_SHARE,
};
use php2rs_compatibility_tools::value::{Key, PhpArray, Value};
use php2rs_guzzle_guzzle::exception::{INVALID_ARGUMENT_EXCEPTION, REQUEST_EXCEPTION};
use php2rs_guzzle_guzzle::handler::curl_functions::{Capture, capture, captured};
use php2rs_guzzle_guzzle::handler::{CurlHandler, curl_version};
use php2rs_guzzle_guzzle::php::{as_request, callable, request_value};
use php2rs_guzzle_guzzle::{HandlerStack, middleware, multiplexing, transport_sharing};
use psr_http_message::{MessageInterface as _, RequestInterface as _};
use rstest::rstest;

use super::{client, client_with, get_uri, last_body, last_header, last_option, part, s};
use crate::server::Server;
use crate::support::{
    arr, curl_version_info, default_client, expect_thrown, response, server_url, status,
    try_default_client,
};

const INVALID_ARGUMENT: &str = INVALID_ARGUMENT_EXCEPTION;
const CAPS_REJECT_STREAMS: &str = "Enabling the \"stream\" request option on a stream handler configured with the \"max_host_connections\" or \"max_total_connections\" option is not supported because streamed connections cannot be capped.";

/// A server with one response, and its URL.
fn server() -> (Server, String) {
    let server = Server::start();
    server.enqueue(&[response(200)]);
    let url = server_url(&server);
    (server, url)
}

#[test]
fn test_uses_default_handler() {
    let client = default_client([]);
    let (_server, url) = server();
    assert_eq!(status(&get_uri(&client, &url, []).unwrap()), 200);
}

#[test]
fn test_can_send_async_get_requests() {
    let client = default_client([]);
    let (server, url) = server();
    let query = Value::Array(arr([("test", s("foo"))]));
    let promise = client.get_async(&s(&url), arr([("query", query)])).unwrap();
    assert_eq!(status(&promise.wait(true).unwrap()), 200);
    let received = server.received();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].get_uri().get_query(), "test=foo");
}

#[test]
fn test_adds_accept_encodingby_curl() {
    let mut curl = PhpArray::new();
    curl.insert(Key::Int(CURLOPT_ENCODING), s(""));
    let curl = Value::Array(curl);
    let client = default_client([("curl", curl.clone())]);
    let (server, url) = server();
    get_uri(&client, &url, []).unwrap();
    assert!(server.received()[0].has_header(b"Accept-Encoding"));

    let (client, mock) = client_with([("curl", curl.clone())]);
    get_uri(&client, "http://foo.com", []).unwrap();
    assert_eq!(last_option(&mock, "curl"), Some(curl));
}

/// `assertHandlerShareWasCreated()`.
#[track_caller]
fn assert_handler_share_was_created() {
    let captured = captured();
    let mut locks = vec![(CURLSHOPT_SHARE, CURL_LOCK_DATA_DNS)];
    if curl_version::supports_ssl_session_sharing() {
        locks.push((CURLSHOPT_SHARE, CURL_LOCK_DATA_SSL_SESSION));
    }
    assert_eq!(captured.share_init_count, 1);
    assert_eq!(captured.share, locks);
}

#[test]
fn test_transport_sharing_is_disabled_by_default() {
    capture(Capture::default());
    default_client([]);
    assert_eq!(captured().share_init_count, 0);
}

#[test]
fn test_handler_prefer_transport_sharing_creates_default_share_handle() {
    capture(Capture::default());
    default_client([("transport_sharing", s(transport_sharing::HANDLER_PREFER))]);
    assert_handler_share_was_created();
}

/// As on PHP 8.4, which has no `curl_share_init_persistent()`.
#[test]
fn test_persistent_prefer_transport_sharing_creates_default_share_handle() {
    capture(Capture::default());
    default_client([("transport_sharing", s(transport_sharing::PERSISTENT_PREFER))]);
    assert_handler_share_was_created();
}

#[test]
fn test_persistent_require_transport_sharing_fails_when_persistent_sharing_is_unavailable() {
    let sharing = s(transport_sharing::PERSISTENT_REQUIRE);
    let client = try_default_client([("transport_sharing", sharing)]);
    expect_thrown(client, INVALID_ARGUMENT, "");
}

#[rstest]
fn test_connection_cap_client_options_cannot_be_used_with_required_persistent_transport_sharing(
    #[values("max_host_connections", "max_total_connections")] option: &str,
) {
    curl_version_info("8.21.0", CURL_VERSION_SSL);
    let sharing = s(transport_sharing::PERSISTENT_REQUIRE);
    let client = try_default_client([("transport_sharing", sharing), (option, Value::Int(1))]);
    expect_thrown(client, INVALID_ARGUMENT, "persistent transport sharing");
}

#[rstest]
fn test_rejects_invalid_connection_cap_client_options_when_curl_cannot_apply_them(
    #[values("max_host_connections", "max_total_connections")] option: &str,
    #[values(Value::Int(0), Value::Int(-1), Value::Float(1.0), s("1"))] value: Value,
) {
    curl_version_info("7.29.0", 0);
    let message = format!("{option} must be a positive integer.");
    expect_thrown(
        try_default_client([(option, value)]),
        INVALID_ARGUMENT,
        &message,
    );
}

#[rstest]
#[case::negative(Value::Int(-1))]
#[case::float(Value::Float(1.0))]
#[case::string(s("1"))]
fn test_rejects_invalid_max_idle_handles_client_option_when_curl_is_unavailable(
    #[case] value: Value,
) {
    curl_version_info("7.29.0", 0);
    let client = try_default_client([("max_idle_handles", value)]);
    let message = "max_idle_handles must be a non-negative integer.";
    expect_thrown(client, INVALID_ARGUMENT, message);
}

/// `$_SERVER['_curl_multi']` after a request with the default handler.
#[track_caller]
fn multi_options_after<const N: usize>(config: [(&str, Value); N], is_async: bool) -> [Value; 2] {
    capture(Capture::default());
    let (_server, url) = server();
    let client = default_client(config);
    let response = if is_async {
        let wait = arr([("multiplex", s(multiplexing::WAIT))]);
        let promise = client.get_async(&s(&url), wait).unwrap();
        promise.wait(true)
    } else {
        client.get(&s(&url), PhpArray::new())
    };
    assert_eq!(status(&response.unwrap()), 200);
    let options = captured().multi_options;
    [
        CURLMOPT_MAX_HOST_CONNECTIONS,
        CURLMOPT_MAX_TOTAL_CONNECTIONS,
    ]
    .map(|option| {
        options
            .get(&Key::Int(option))
            .cloned()
            .unwrap_or(Value::Null)
    })
}

const fn caps() -> [(&'static str, Value); 2] {
    [
        ("max_host_connections", Value::Int(1)),
        ("max_total_connections", Value::Int(3)),
    ]
}

#[test]
fn test_connection_caps_apply_to_default_curl_multi_handler() {
    let options = multi_options_after(caps(), true);
    assert_eq!(options, [Value::Int(1), Value::Int(3)]);
}

#[test]
fn test_connection_caps_apply_to_sync_requests() {
    let options = multi_options_after(caps(), false);
    assert_eq!(options, [Value::Int(1), Value::Int(3)]);
}

#[test]
fn test_connection_caps_compose_with_transport_sharing() {
    curl_version_info("8.6.0", CURL_VERSION_SSL);
    let sharing = s(transport_sharing::HANDLER_PREFER);
    let config = [
        ("transport_sharing", sharing),
        ("max_host_connections", Value::Int(1)),
    ];
    assert_eq!(multi_options_after(config, true)[0], Value::Int(1));
    assert_handler_share_was_created();
}

#[test]
fn test_connection_caps_degrade_persistent_prefer_transport_sharing_to_handler_sharing() {
    curl_version_info("8.21.0", CURL_VERSION_SSL);
    let sharing = s(transport_sharing::PERSISTENT_PREFER);
    let config = [
        ("transport_sharing", sharing),
        ("max_host_connections", Value::Int(1)),
    ];
    assert_eq!(multi_options_after(config, true)[0], Value::Int(1));
    assert_handler_share_was_created();
}

#[rstest]
fn test_connection_caps_reject_stream_requests(
    #[values("max_host_connections", "max_total_connections")] option: &str,
) {
    let client = default_client([(option, Value::Int(1))]);
    let result = get_uri(
        &client,
        "http://localhost/",
        [("stream", Value::Bool(true))],
    );
    expect_thrown(result, INVALID_ARGUMENT, CAPS_REJECT_STREAMS);
}

#[test]
fn test_connection_caps_reject_stream_requests_with_a_rejected_promise() {
    let client = default_client([("max_total_connections", Value::Int(1))]);
    let options = arr([("stream", Value::Bool(true))]);
    let promise = client.get_async(&s("http://localhost/"), options).unwrap();
    expect_thrown(promise.wait(true), INVALID_ARGUMENT, CAPS_REJECT_STREAMS);
}

#[test]
fn test_connection_caps_reject_stream_requests_when_curl_cannot_apply_them() {
    curl_version_info("7.29.0", 0);
    let client = default_client([("max_host_connections", Value::Int(1))]);
    let result = get_uri(
        &client,
        "http://localhost/",
        [("stream", Value::Bool(true))],
    );
    expect_thrown(result, INVALID_ARGUMENT, CAPS_REJECT_STREAMS);
}

#[test]
fn test_forwards_client_multiplex_none_to_the_default_handler() {
    curl_version_info("8.14.0", CURL_VERSION_SSL | CURL_VERSION_HTTP2);
    let client = default_client([("multiplex", s(multiplexing::NONE))]);
    // Asynchronous and explicitly versioned: synchronous requests never
    // reach the CurlMultiHandler on the default stack, and a
    // default-version required request is rejected inside the factory
    // before the handler conflict fires. The conflict message proves the
    // constructor forwarded NONE to the default handler.
    let options = arr([
        ("multiplex", s(multiplexing::REQUIRE_EAGER)),
        ("version", s("2.0")),
    ]);
    let promise = client.request_async(b"GET", &s("https://example.com"), options);
    let message = "The \"multiplex\" request option cannot be combined with a CurlMultiHandler whose \"multiplex\" option is Multiplexing::NONE; remove the handler option or set the request option to \"eager\".";
    expect_thrown(promise.unwrap().wait(true), INVALID_ARGUMENT, message);
}

#[test]
fn test_multiplex_none_expect_conflict_through_the_default_stack() {
    let (_server, url) = server();
    let client = default_client([]);
    let options = arr([
        ("multiplex", s(multiplexing::NONE)),
        ("body", s(&"a".repeat(1024 * 1024 + 1))),
    ]);
    // prepare_body adds "Expect: 100-Continue" for bodies over 1 MiB, which
    // conflicts with the request-level guarantee on the multi handler.
    let promise = client.request_async(b"PUT", &s(&url), options.clone());
    let result = promise.unwrap().wait(true);
    expect_thrown(result, INVALID_ARGUMENT, "Expect: 100-continue");

    // Suppressing the header with the "expect" request option resolves the
    // conflict.
    let mut options = options;
    options.insert("expect", Value::Bool(false));
    let promise = client.request_async(b"PUT", &s(&url), options).unwrap();
    assert_eq!(status(&promise.wait(true).unwrap()), 200);
}

#[test]
fn test_multiplex_none_forks_by_call_style_on_the_default_stack() {
    assert!(curl_version::supports_http2() && curl_version::supports_multiplex());
    let (_server, url) = server();
    let client = default_client([]);
    let options = arr([("multiplex", s(multiplexing::NONE)), ("version", s("2"))]);
    // Synchronous requests run on the CurlHandler path, which satisfies the
    // guarantee for any protocol version.
    let response = client.request(b"GET", &s(&url), options.clone());
    assert_eq!(status(&response.unwrap()), 200);

    // The identical asynchronous call runs on the CurlMultiHandler and is
    // rejected.
    let promise = client.request_async(b"GET", &s(&url), options).unwrap();
    let message = "The \"multiplex\" request option can only be Multiplexing::NONE for an HTTP/1.x request on a CurlMultiHandler that permits multiplexing";
    expect_thrown(promise.wait(true), INVALID_ARGUMENT, message);
}

#[test]
fn test_rejects_a_noncanonical_host_introduced_by_middleware() {
    let handler = Value::Object(CurlHandler::new(&PhpArray::new()).unwrap());
    let stack = HandlerStack::create(Some(handler)).unwrap();
    let map = callable(|arguments| {
        let request = as_request(&arguments[0]).unwrap();
        let uri = request
            .get_uri()
            .with_host("e\u{200B}vil.test".as_bytes())
            .unwrap();
        Ok(request_value(request.with_uri(uri, false).unwrap()))
    });
    stack.push(middleware::map_request(map), "");
    let client = default_client([("handler", Value::Object(stack))]);
    expect_thrown(
        get_uri(&client, "http://example.com:1/", []),
        REQUEST_EXCEPTION,
        "must contain only printable ASCII characters",
    );
}

/// The port has no `arg_separator.output` setting: the separator is always
/// `&`, as upstream asks for.
#[test]
fn test_form_params_encoded_properly() {
    let (client, mock) = client();
    let params = arr([
        ("foo", s("bar bam")),
        ("baz", Value::Array(arr([("boo", s("qux"))]))),
    ]);
    super::post(&client, [("form_params", Value::Array(params))]).unwrap();
    assert_eq!(last_body(&mock), "foo=bar+bam&baz%5Bboo%5D=qux");
}

/// `new Request('POST', 'http://foo.com', [], new MultipartStream($elements,
/// $boundary))`, sent.
#[track_caller]
fn send_multipart(elements: &PhpArray, boundary: Option<&str>) -> [String; 2] {
    let (client, mock) = client();
    let stream = MultipartStream::new(elements, boundary.map(str::as_bytes)).unwrap();
    let body = Some((stream as psr_http_message::Stream).into());
    let request = Request::new(b"POST", "http://foo.com", &PhpArray::new(), body, b"1.1");
    client.send(&request.unwrap(), PhpArray::new()).unwrap();
    [last_header(&mock, "Content-Type"), last_body(&mock)]
}

#[test]
fn test_can_send_multipart_with_explicit_body() {
    let file = try_fopen(super::FILE.as_bytes(), b"r").unwrap();
    let elements = [part("foo", s("bar")), part("test", Value::Resource(file))];
    let elements = PhpArray::list(elements.map(Value::Array));
    let [content_type, body] = send_multipart(&elements, None);
    assert!(content_type.contains("multipart/form-data; boundary="));
    for text in [
        "Content-Disposition: form-data; name=\"foo\"\r\n",
        "bar",
        "Content-Disposition: form-data; name=\"test\"; filename=\"client_test.rs\"",
    ] {
        assert!(body.contains(text), "{text}");
    }
}

#[rstest]
#[case::colon("abc:def")]
#[case::slash("abc/def")]
#[case::parentheses("abc(def)")]
#[case::space("abc def")]
#[case::question_mark("abc?def")]
#[case::equals("abc=def")]
#[case::comma("abc,def")]
fn test_quotes_multipart_boundary_parameter_when_required(#[case] boundary: &str) {
    let [content_type, _] = send_multipart(&PhpArray::new(), Some(boundary));
    let expected = format!("multipart/form-data; boundary=\"{boundary}\"");
    assert_eq!(content_type, expected);
}

#[rstest]
#[case::letters_and_digits("abc123")]
#[case::hyphen_and_underscore("abc-def_123")]
#[case::apostrophe("abc'def")]
#[case::plus("abc+def")]
#[case::period("abc.def")]
fn test_leaves_multipart_boundary_parameter_unquoted_when_possible(#[case] boundary: &str) {
    let [content_type, _] = send_multipart(&PhpArray::new(), Some(boundary));
    assert_eq!(
        content_type,
        format!("multipart/form-data; boundary={boundary}")
    );
}
