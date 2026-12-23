//! The first tests of StreamHandlerTest.php: construction, request checks
//! and connection failures.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use guzzle::exception::{
    CONNECT_EXCEPTION, NETWORK_EXCEPTION, NETWORK_EXCEPTION_INTERFACE, NETWORK_TIMEOUT_EXCEPTION,
    REQUEST_EXCEPTION_INTERFACE, RESPONSE_EXCEPTION, TRANSFER_EXCEPTION, instance_of,
};
use guzzle::handler::stream_handler::{get_default_context, resolve_host};
use guzzle::php::{callable, to_thrown};
use guzzle_psr7::Request;
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::utils::{StreamSource, stream_for};
use php_value::stream::stream_context_get_options;
use php_value::{Key, PhpArray, Value};
use psr_http_message::{MessageInterface as _, RequestInterface as _, UriInterface as _};
use rstest::rstest;

use super::{
    INVALID_ARGUMENT, REQUEST_EXCEPTION, assert_request_exception, body, contents, default_handler,
    handler, queue_res, request, request_with_body, run, send, serve_raw, url,
};
use crate::support::{
    arr, expect_thrown, same_object, same_request, throwable, thrown_message, transfer_exception,
};

#[test]
fn test_returns_response_for_successful_request() {
    let server = queue_res();
    let handler = default_handler();
    let response = send(
        &handler,
        &request("GET", &url(&server), &[("Foo", "Bar")]),
        &PhpArray::new(),
    );
    assert_eq!(response.get_status_code(), 200);
    assert_eq!(response.get_reason_phrase(), "OK");
    assert_eq!(response.get_header_line(b"Foo"), "Bar");
    assert_eq!(response.get_header_line(b"Content-Length"), "8");
    assert_eq!(contents(&response), "hi there");
    let sent = &server.received()[0];
    assert_eq!(sent.get_method(), "GET");
    assert_eq!(sent.get_uri().get_host(), "127.0.0.1");
    assert_eq!(sent.get_uri().get_port(), Some(i64::from(server.port())));
    assert_eq!(sent.get_uri().get_path(), "/");
    assert_eq!(
        sent.get_header_line(b"Host"),
        format!("127.0.0.1:{}", server.port()).as_str()
    );
    assert_eq!(sent.get_header_line(b"foo"), "Bar");
}

#[test]
fn test_rejects_unknown_constructor_option() {
    let options = arr([("unknown", Value::Bool(true))]);
    let message = "Invalid StreamHandler constructor option \"unknown\".";
    expect_thrown(
        guzzle::handler::StreamHandler::new(&options),
        INVALID_ARGUMENT,
        message,
    );
}

/// `connectionCapOptionProvider()`.
#[rstest]
#[case::max_host_connections("max_host_connections")]
#[case::max_total_connections("max_total_connections")]
fn test_rejects_stream_requests_when_connection_caps_are_configured(#[case] option: &str) {
    let handler = handler(&arr([(option, Value::Int(5))]));
    let message = "Enabling the \"stream\" request option on a stream handler configured with the \
                   \"max_host_connections\" or \"max_total_connections\" option is not supported \
                   because streamed connections cannot be capped.";
    let request = request("GET", "http://localhost/", &[]);
    let options = arr([("stream", Value::Bool(true))]);
    expect_thrown(
        handler.invoke(&request, &options),
        INVALID_ARGUMENT,
        message,
    );
}

#[test]
fn test_rejects_on_trailers_request_option() {
    let handler = default_handler();
    let message = "Passing the \"on_trailers\" request option to the stream handler is not \
                   supported because the stream handler cannot observe trailers.";
    let options = arr([("on_trailers", callable(|_| Ok(Value::Null)))]);
    let request = request("GET", "http://localhost/", &[]);
    expect_thrown(
        handler.invoke(&request, &options),
        INVALID_ARGUMENT,
        message,
    );
}

fn capped() -> PhpArray {
    arr([
        ("max_host_connections", Value::Int(1)),
        ("max_total_connections", Value::Int(1)),
    ])
}

#[test]
fn test_allows_buffered_requests_when_connection_caps_are_configured() {
    let server = queue_res();
    let handler = handler(&capped());

    let response = send(
        &handler,
        &request("GET", &url(&server), &[]),
        &PhpArray::new(),
    );

    assert_eq!(response.get_status_code(), 200);
}

#[test]
fn test_allows_disabled_streaming_when_connection_caps_are_configured() {
    let server = queue_res();
    let handler = handler(&capped());

    let options = arr([("stream", Value::Bool(false))]);
    let response = send(&handler, &request("GET", &url(&server), &[]), &options);

    assert_eq!(response.get_status_code(), 200);
    assert!(body(&response).is_seekable());
}

#[test]
fn test_treats_null_connection_caps_as_unset() {
    let server = queue_res();
    let handler = handler(&arr([
        ("max_host_connections", Value::Null),
        ("max_total_connections", Value::Null),
    ]));

    let options = arr([("stream", Value::Bool(true))]);
    let response = send(&handler, &request("GET", &url(&server), &[]), &options);

    assert_eq!(response.get_status_code(), 200);
}

/// `invalidConnectionCapOptionProvider()`.
#[rstest]
#[case::max_host_connections_zero("max_host_connections", Value::Int(0))]
#[case::max_host_connections_negative("max_host_connections", Value::Int(-1))]
#[case::max_host_connections_float("max_host_connections", Value::Float(1.0))]
#[case::max_host_connections_string("max_host_connections", Value::from("1"))]
#[case::max_total_connections_zero("max_total_connections", Value::Int(0))]
#[case::max_total_connections_negative("max_total_connections", Value::Int(-1))]
#[case::max_total_connections_float("max_total_connections", Value::Float(1.0))]
#[case::max_total_connections_string("max_total_connections", Value::from("1"))]
fn test_rejects_invalid_connection_cap_options(#[case] option: &str, #[case] value: Value) {
    let message = format!("{option} must be a positive integer.");
    let handler = guzzle::handler::StreamHandler::new(&arr([(option, value)]));
    expect_thrown(handler, INVALID_ARGUMENT, &message);
}

#[test]
fn test_sends_method_with_every_token_character() {
    let server = crate::server::Server::start();
    let handler = default_handler();
    let method = "aZ09!#$%&'*+-.^_`|~";
    let options = arr([("stream", Value::Bool(true))]);
    let response = send(&handler, &request(method, &url(&server), &[]), &options);
    let resource = body(&response).detach().unwrap();
    let opts = stream_context_get_options(&resource).unwrap();

    let Some(Value::Array(http)) = opts.get(&Key::from("http")) else {
        panic!("{opts:?}");
    };
    assert_eq!(http.get(&Key::from("method")), Some(&Value::from(method)));
}

/// `invalidRequestContentLengthProvider()`.
#[rstest]
#[case::empty(&[""])]
#[case::empty_comma_member(&["3,"])]
#[case::non_digit(&["abc"])]
#[case::partial_numeric(&["3abc"])]
#[case::signed(&["-1"])]
#[case::decimal(&["3.0"])]
#[case::conflicting_comma(&["3, 5"])]
#[case::conflicting_duplicate(&["3", "5"])]
fn test_rejects_invalid_request_content_length(#[case] content_length: &[&str]) {
    let server = crate::server::Server::start();
    let handler = default_handler();
    let value = match content_length {
        [one] => Value::from(*one),
        many => Value::Array(PhpArray::list(many.iter().map(|v| Value::from(*v)))),
    };
    let headers = arr([("Content-Length", value)]);
    let request = Request::new(b"GET", url(&server).as_str(), &headers, None, b"1.1").unwrap();

    assert_request_exception(
        &handler,
        &request,
        &PhpArray::new(),
        "Invalid Content-Length request header",
    );
}

/// `forceIpResolveIpLiteralProvider()`.
#[rstest]
#[case("[::1]", "v4")]
#[case("[::1]", "v6")]
#[case("[2001:db8::1]", "v4")]
#[case("[2001:db8::1]", "v6")]
#[case("127.0.0.1", "v4")]
#[case("127.0.0.1", "v6")]
fn test_resolve_host_does_not_resolve_ip_literals(
    #[case] host: &str,
    #[case] force_ip_resolve: &str,
) {
    let request = request("GET", &format!("http://{host}/"), &[]);

    let options = arr([("force_ip_resolve", Value::from(force_ip_resolve))]);
    let uri = resolve_host(&request, &options).unwrap();

    assert_eq!(uri.get_host(), host);
}

/// `numericIpv4HostProvider()`.
#[rstest]
#[case::dotted_quad("127.0.0.1", "127.0.0.1")]
#[case::two_parts("127.1", "127.0.0.1")]
#[case::one_part("2130706433", "127.0.0.1")]
#[case::hexadecimal("0x7f000001", "127.0.0.1")]
#[case::octal("0177.0.0.1", "127.0.0.1")]
#[case::leading_zeros("127.000.000.001", "127.0.0.1")]
#[case::name("example.com", "example.com")]
#[case::numeric_label("foo.1", "foo.1")]
#[case::octet_out_of_range("127.0.0.256", "127.0.0.256")]
#[case::five_parts("1.2.3.4.5", "1.2.3.4.5")]
#[case::invalid_octal_digit("08", "08")]
#[case::ipv6_literal("[::1]", "[::1]")]
fn test_resolve_host_folds_numeric_ipv4_hosts(#[case] host: &str, #[case] expected: &str) {
    let request = request("GET", &format!("http://{host}/"), &[]);

    let uri = resolve_host(&request, &PhpArray::new()).unwrap();

    assert_eq!(uri.get_host(), expected);
}

#[test]
fn test_resolve_host_does_not_look_up_folded_numeric_ipv4_hosts() {
    let request = request("GET", "http://127.1/", &[]);

    let uri = resolve_host(&request, &arr([("force_ip_resolve", Value::from("v4"))])).unwrap();

    assert_eq!(uri.get_host(), "127.0.0.1");
}

/// `numericIpv4PeerNameProvider()`.
#[rstest]
#[case::dotted_quad("127.0.0.1", "127.0.0.1")]
#[case::numeric_shorthand("0177.0.0.1", "127.0.0.1")]
#[case::two_parts("127.1", "127.0.0.1")]
#[case::one_part("2130706433", "127.0.0.1")]
#[case::name("example.com", "example.com")]
#[case::ipv6_literal("[::1]", "[::1]")]
fn test_default_context_folds_numeric_ipv4_peer_name(#[case] host: &str, #[case] expected: &str) {
    let request = request("GET", &format!("https://{host}/"), &[]);

    let context = get_default_context(&request, b"").unwrap();

    let Some(Value::Array(ssl)) = context.get(&Key::from("ssl")) else {
        panic!("{context:?}");
    };
    assert_eq!(
        ssl.get(&Key::from("peer_name")),
        Some(&Value::from(expected))
    );
}

/// `on_stats` that records whether it was called.
fn on_stats_flag() -> (Arc<AtomicBool>, PhpArray) {
    let called = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&called);
    let on_stats = callable(move |_| {
        flag.store(true, Ordering::SeqCst);
        Ok(Value::Null)
    });
    (called, arr([("on_stats", on_stats)]))
}

#[test]
fn test_prepare_request_failure_does_not_invoke_on_stats() {
    let server = crate::server::Server::start();
    let handler = default_handler();
    let (called, options) = on_stats_flag();
    let request = request("GET", &url(&server), &[("Content-Length", "abc")]);

    let message = "Invalid Content-Length request header: value is not a non-negative decimal \
                   integer";
    let e = assert_request_exception(&handler, &request, &options, message);
    assert!(same_request(&request, transfer_exception(&e).get_request()));
    assert_eq!(thrown_message(&e), message);

    assert!(!called.load(Ordering::SeqCst));
}

/// A body whose `getSize()` throws `previous`.
fn body_whose_size_throws(previous: &Value) -> StreamSource {
    let previous = previous.clone();
    let data = stream_for(StreamSource::from("data"), &PhpArray::new()).unwrap();
    let methods = FnMethods::new().get_size(move || Err(to_thrown(&previous)));
    StreamSource::from(FnStream::decorate(&data, methods) as psr_http_message::Stream)
}

#[test]
fn test_request_body_get_size_timeout_rejects_as_request_exception_without_stats() {
    let server = crate::server::Server::start();
    let handler = default_handler();
    let (called, options) = on_stats_flag();
    let previous = throwable(
        "GuzzleHttp\\Psr7\\Exception\\TimeoutException",
        "Unable to determine stream size: timed out",
    );
    let body = body_whose_size_throws(&previous);
    let request = request_with_body("PUT", &url(&server), &PhpArray::new(), body);

    let message = "Timed out while determining the request body size";
    let e = assert_request_exception(&handler, &request, &options, message);
    let exception = transfer_exception(&e);
    assert!(same_request(&request, exception.get_request()));
    assert_eq!(thrown_message(&e), message);
    assert!(same_object(&previous, exception.get_previous()));
    assert!(instance_of(&e, REQUEST_EXCEPTION_INTERFACE));
    assert!(!instance_of(&e, RESPONSE_EXCEPTION));
    assert!(!instance_of(&e, NETWORK_EXCEPTION_INTERFACE));

    assert!(!called.load(Ordering::SeqCst));
}

#[test]
fn test_request_body_get_size_failure_uses_fallback_message_when_message_empty() {
    let server = crate::server::Server::start();
    let handler = default_handler();
    let previous = throwable("RuntimeException", "");
    let body = body_whose_size_throws(&previous);
    let request = request_with_body("PUT", &url(&server), &PhpArray::new(), body);

    let message = "Failed to determine the request body size";
    let e = assert_request_exception(&handler, &request, &PhpArray::new(), message);
    let exception = transfer_exception(&e);
    assert!(same_request(&request, exception.get_request()));
    assert_eq!(thrown_message(&e), message);
    assert!(same_object(&previous, exception.get_previous()));
}

#[test]
fn test_rejects_invalid_request_content_length_before_adding_empty_body_default() {
    let server = crate::server::Server::start();
    let handler = default_handler();
    let request = request("PUT", &url(&server), &[("Content-Length", "abc")]);

    let message = "Invalid Content-Length request header";
    assert_request_exception(&handler, &request, &PhpArray::new(), message);
}

#[test]
fn test_adds_error_to_response() {
    let handler = default_handler();

    let request = request("GET", "http://localhost:123", &[]);
    let result = run(&handler, &request, &arr([("timeout", Value::Float(0.01))]));
    expect_thrown(result, CONNECT_EXCEPTION, "");
}

/// `resolverWordProvider()`.
#[rstest]
#[case::function_name("getaddrinfo")]
#[case::message_prefix("php_network_getaddresses:")]
fn test_url_text_does_not_make_unanswered_request_connect_exception(#[case] path: &str) {
    let server = serve_raw(b"");
    let handler = default_handler();
    let request = request("GET", &format!("{}{path}", url(&server)), &[]);

    let e = expect_thrown(
        run(&handler, &request, &PhpArray::new()),
        TRANSFER_EXCEPTION,
        "",
    );
    assert!(same_request(&request, transfer_exception(&e).get_request()));
    assert!(thrown_message(&e).contains("HTTP request failed!"));
    assert!(!instance_of(&e, CONNECT_EXCEPTION));
}

/// The message and the previous message hold none of the secrets.
#[track_caller]
fn assert_redacted(e: &Value, secrets: &[&str]) {
    let previous = transfer_exception(e).get_previous().unwrap();
    assert!(instance_of(previous, "RuntimeException"));
    for secret in secrets {
        assert!(!thrown_message(e).contains(secret), "{}", thrown_message(e));
        assert!(
            !thrown_message(previous).contains(secret),
            "{}",
            thrown_message(previous)
        );
    }
}

#[test]
fn test_does_not_leak_request_uri_credentials_in_connection_error_message() {
    let handler = default_handler();
    let request = request(
        "GET",
        "http://STREAM_USER:STREAM_PASSWORD@localhost:123/path?token=STREAM_QUERY#STREAM_FRAGMENT",
        &[],
    );
    let result = run(&handler, &request, &arr([("timeout", Value::Float(0.01))]));

    let e = expect_thrown(result, CONNECT_EXCEPTION, "");
    assert!(same_request(&request, transfer_exception(&e).get_request()));
    let secrets = [
        "STREAM_USER",
        "STREAM_PASSWORD",
        "STREAM_QUERY",
        "STREAM_FRAGMENT",
    ];
    assert_redacted(&e, &secrets);
}

/// `rewrittenQueryProvider()`. php-value has no `html_errors` setting:
/// its messages are those of `html_errors=0`, and the HTML-escaped form
/// is redacted all the same.
#[rstest]
#[case::at_sign_in_query(
    "http://localhost:123/path?email=user@example.org&token=STREAM_QUERY",
    "0"
)]
#[case::html_errors("http://localhost:123/path?name=o'neil&token=STREAM_QUERY", "1")]
fn test_does_not_leak_request_uri_query_in_connection_error_message_when_php_rewrites_url(
    #[case] uri: &str,
    #[case] _html_errors: &str,
) {
    let handler = default_handler();

    let result = run(
        &handler,
        &request("GET", uri, &[]),
        &arr([("timeout", Value::Float(0.01))]),
    );

    let e = expect_thrown(result, CONNECT_EXCEPTION, "");
    assert_redacted(&e, &["STREAM_QUERY"]);
}

/// `emptyReplyOptionsProvider()`.
#[rstest]
#[case::timeout_not_reached(arr([("timeout", Value::Int(10))]))]
#[case::timeouts_disabled(arr([("timeout", Value::Int(0)), ("read_timeout", Value::Int(0))]))]
fn test_empty_reply_is_network_exception(#[case] options: PhpArray) {
    let server = serve_raw(b"");
    let handler = default_handler();
    let request = request("GET", &url(&server), &[]);

    let e = expect_thrown(run(&handler, &request, &options), NETWORK_EXCEPTION, "");
    assert!(same_request(&request, transfer_exception(&e).get_request()));
    assert!(thrown_message(&e).contains("HTTP request failed!"));
    assert!(!instance_of(&e, CONNECT_EXCEPTION));
    assert!(!instance_of(&e, NETWORK_TIMEOUT_EXCEPTION));
}
