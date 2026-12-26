//! Upstream: guzzlehttp/guzzle tests/ClientTest.php
//!
//! No transport is ported yet: a test that only looks at the configuration
//! of a client made without a handler gives it a `MockHandler`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use guzzle_promises::State;
use guzzle_psr7::multipart_stream::MultipartStream;
use guzzle_psr7::utils::{StreamSource, stream_for, stream_to_value, try_fopen};
use guzzle_psr7::{Request, Uri, uri_resolver};
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Value, json};
use php2rs_guzzle_guzzle::cookie::CookieJar;
use php2rs_guzzle_guzzle::exception::{CLIENT_EXCEPTION, INVALID_ARGUMENT_EXCEPTION};
use php2rs_guzzle_guzzle::handler::MockHandler;
use php2rs_guzzle_guzzle::idn::{IDNA_DEFAULT, IDNA_NONTRANSITIONAL_TO_ASCII};
use php2rs_guzzle_guzzle::middleware::{self, Container};
use php2rs_guzzle_guzzle::php::{
    self, as_request, as_response, as_uri, callable, request_value, uri_value,
};
use php2rs_guzzle_guzzle::{Client, HandlerStack};
use psr_http_message::{MessageInterface, RequestInterface};
use rstest::rstest;
use symfony_deprecation_contracts::collect;

use crate::support::{
    Environment, arr, expect_thrown, get, header_line, list, mock, new_request, previous_class,
    res, res_with, same_object, status, std_class, strings, throwable, thrown_message, uri_of,
    with_environments,
};

const URI: &str = "http://foo.com";
/// `Server::$url`.
const SERVER_URL: &str = "http://127.0.0.1:8126/";
/// `__FILE__`.
const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/client_test.rs");

fn s(value: &str) -> Value {
    Value::from(value)
}

fn empty() -> Value {
    Value::Array(PhpArray::new())
}

/// `[$key => $value]`.
fn map(key: &str, value: Value) -> Value {
    Value::Array(arr([(key, value)]))
}

fn items<const N: usize>(values: [Value; N]) -> Value {
    Value::Array(PhpArray::list(values))
}

/// `new Client(['handler' => new MockHandler([new Response(), ...])])` with
/// the other options, and the handler.
fn client_with<const N: usize>(config: [(&str, Value); N]) -> (Client, Arc<MockHandler>) {
    let mock = mock(&[res(200), res(200), res(200)]);
    let mut config = arr(config);
    config.insert("handler", Value::Object(Arc::clone(&mock) as _));
    (Client::new(config).unwrap(), mock)
}

fn client() -> (Client, Arc<MockHandler>) {
    client_with([])
}

/// `new Client(['handler' => HandlerStack::create($mock), ...])`.
fn stack_client<const N: usize>(
    queue: &[Value],
    config: [(&str, Value); N],
) -> (Client, Arc<MockHandler>) {
    let mock = mock(queue);
    let stack = HandlerStack::create(Some(Value::Object(Arc::clone(&mock) as _))).unwrap();
    let mut config = arr(config);
    config.insert("handler", Value::Object(stack));
    (Client::new(config).unwrap(), mock)
}

/// `new Client(['handler' => new MockHandler(), ...])`.
fn new_client<const N: usize>(config: [(&str, Value); N]) -> Result<Client, Value> {
    let mut config = arr(config);
    config.insert("handler", Value::Object(mock(&[])));
    Client::new(config)
}

/// The configuration of a client.
#[track_caller]
fn config(client: &Client) -> PhpArray {
    let Value::Array(config) = client.get_config(None) else {
        panic!("not an array");
    };
    config
}

/// `$client->get($uri, $options)`.
fn get_uri<const N: usize>(
    client: &Client,
    uri: &str,
    options: [(&str, Value); N],
) -> Result<Value, Value> {
    client.request(b"GET", &s(uri), arr(options))
}

fn post<const N: usize>(client: &Client, options: [(&str, Value); N]) -> Result<Value, Value> {
    client.request(b"POST", &s(URI), arr(options))
}

/// `$client->send(new Request('PUT', 'http://foo.com'), $options)`.
fn put<const N: usize>(client: &Client, options: [(&str, Value); N]) -> Result<Value, Value> {
    client.send(&new_request("PUT", URI, &[], None), arr(options))
}

/// `$mock->getLastRequest()`.
#[track_caller]
fn last(mock: &MockHandler) -> Request {
    as_request(&mock.get_last_request().unwrap())
        .unwrap()
        .clone()
}

#[track_caller]
fn last_uri(mock: &MockHandler) -> String {
    uri_of(&mock.get_last_request().unwrap())
}

/// `$mock->getLastRequest()->getHeaderLine($name)`.
#[track_caller]
fn last_header(mock: &MockHandler, name: &str) -> String {
    header_line(&mock.get_last_request().unwrap(), name)
}

/// `(string) $mock->getLastRequest()->getBody()`.
#[track_caller]
fn last_body(mock: &MockHandler) -> String {
    last(mock).get_body().to_php_string().unwrap().to_string()
}

/// `$mock->getLastRequest()->getUri()->getQuery()`.
#[track_caller]
fn last_query(mock: &MockHandler) -> String {
    last(mock).get_uri().get_query().to_string()
}

/// `$mock->getLastOptions()[$name]`.
fn last_option(mock: &MockHandler, name: &str) -> Option<Value> {
    mock.get_last_options().get(&Key::from(name)).cloned()
}

#[test]
fn test_send_async_rejects_when_handler_throws_throwable() {
    let previous = throwable("Error", "handler failed");
    let thrown = previous.clone();
    let handler = callable(move |_| Err(thrown.clone()));
    let client = Client::new(arr([("handler", handler)])).unwrap();
    let promise = client
        .send_async(&get("http://example.com"), PhpArray::new())
        .unwrap();
    assert_eq!(promise.get_state(), State::Rejected);
    let e = expect_thrown(promise.wait(true), "Error", "handler failed");
    assert!(same_object(&previous, Some(&e)));
}

#[test]
fn test_can_send_synchronously() {
    let (client, _) = client();
    let response = client.send(&get("http://example.com"), PhpArray::new());
    assert_eq!(status(&response.unwrap()), 200);
}

#[test]
fn test_rejects_empty_protocol_version_request_option() {
    let (client, _) = client();
    expect_thrown(
        get_uri(&client, "http://example.com", [("version", s(""))]),
        "InvalidArgumentException",
        "HTTP protocol version must not be empty.",
    );
}

#[rstest]
#[case("HTTP/1.1")]
#[case("1.1 ")]
#[case(" 1.1")]
#[case("1.")]
#[case(".1")]
#[case("1.1.1")]
#[case("foo")]
fn test_rejects_malformed_protocol_version_request_option(#[case] version: &str) {
    let (client, _) = client();
    expect_thrown(
        get_uri(&client, "http://example.com", [("version", s(version))]),
        "InvalidArgumentException",
        "HTTP protocol version must be a valid HTTP version number.",
    );
}

#[test]
fn test_client_has_options() {
    let client = new_client([
        ("base_uri", s(URI)),
        ("timeout", Value::Int(2)),
        ("headers", map("bar", s("baz"))),
    ])
    .unwrap();
    let base_uri = client.get_config(Some("base_uri"));
    assert_eq!(
        as_uri(&base_uri).unwrap().to_php_string().to_string(),
        "http://foo.com"
    );
    assert_ne!(client.get_config(Some("handler")), Value::Null);
    assert_eq!(client.get_config(Some("timeout")), Value::Int(2));
    let protocols = client.get_config(Some("protocols"));
    assert_eq!(protocols, list(&["http", "https"]));
}

/// The option is not in the configuration of a client with a custom
/// handler.
#[track_caller]
fn assert_option_dropped(option: &str, value: Value) {
    let client = new_client([(option, value)]).unwrap();
    assert_eq!(client.get_config(Some(option)), Value::Null);
}

#[test]
fn test_handler_prefer_transport_sharing_can_be_used_with_custom_handler() {
    assert_option_dropped("transport_sharing", s("handler_prefer"));
}

#[test]
fn test_persistent_prefer_transport_sharing_can_be_used_with_custom_handler() {
    assert_option_dropped("transport_sharing", s("persistent_prefer"));
}

#[rstest]
#[case::handler_require(
    "handler_require",
    "Configure the \"transport_sharing\" option on CurlHandler, CurlMultiHandler, or StreamHandler when providing a custom handler."
)]
#[case::persistent_require(
    "persistent_require",
    "Configure the \"transport_sharing\" option on CurlHandler or CurlMultiHandler when providing a custom handler."
)]
fn test_required_transport_sharing_cannot_be_used_with_custom_handler(
    #[case] transport_sharing: &str,
    #[case] expected_advice: &str,
) {
    expect_thrown(
        new_client([("transport_sharing", s(transport_sharing))]),
        "InvalidArgumentException",
        expected_advice,
    );
}

#[rstest]
#[case::max_host_connections("max_host_connections")]
#[case::max_total_connections("max_total_connections")]
fn test_connection_cap_client_options_cannot_be_used_with_custom_handler(#[case] option: &str) {
    expect_thrown(
        new_client([(option, Value::Int(1))]),
        INVALID_ARGUMENT_EXCEPTION,
        "Configure the options on the CurlMultiHandler constructor for numeric enforcement, or on the StreamHandler constructor to reject enabled response streaming, when providing a custom handler.",
    );
}

#[test]
fn test_max_idle_handles_client_option_cannot_be_used_with_custom_handler() {
    expect_thrown(
        new_client([("max_idle_handles", Value::Int(4))]),
        INVALID_ARGUMENT_EXCEPTION,
        "The \"max_idle_handles\" client option requires Guzzle to create the default handler. Configure the option on the CurlHandler or CurlMultiHandler constructor when providing a custom handler.",
    );
}

#[test]
fn test_null_connection_cap_client_options_can_be_used_with_custom_handler() {
    assert_option_dropped("max_host_connections", Value::Null);
    assert_option_dropped("max_total_connections", Value::Null);
}

#[test]
fn test_null_max_idle_handles_client_option_can_be_used_with_custom_handler() {
    let client = new_client([("max_idle_handles", Value::Null)]).unwrap();
    assert!(!config(&client).contains_key(&Key::from("max_idle_handles")));
}

/// Upstream's test fakes an old curl, which this crate cannot do yet: its
/// row stays pending.
#[rstest]
fn rejects_invalid_connection_cap_client_options(
    #[values("max_host_connections", "max_total_connections")] option: &str,
    #[values(Value::Int(0), Value::Int(-1), Value::Float(1.0), s("1"))] value: Value,
) {
    expect_thrown(
        Client::new(arr([(option, value)])),
        INVALID_ARGUMENT_EXCEPTION,
        &format!("{option} must be a positive integer."),
    );
}

/// Upstream's test fakes an old curl, which this crate cannot do yet: its
/// row stays pending.
#[rstest]
#[case::negative(Value::Int(-1))]
#[case::float(Value::Float(1.0))]
#[case::string(s("1"))]
fn rejects_invalid_max_idle_handles_client_option(#[case] value: Value) {
    expect_thrown(
        Client::new(arr([("max_idle_handles", value)])),
        INVALID_ARGUMENT_EXCEPTION,
        "max_idle_handles must be a non-negative integer.",
    );
}

#[test]
fn test_transport_sharing_null_can_be_used_with_custom_handler() {
    assert_option_dropped("transport_sharing", Value::Null);
}

#[test]
fn test_transport_sharing_none_can_be_used_with_custom_handler() {
    assert_option_dropped("transport_sharing", s("none"));
}

#[rstest]
#[case::bool_true(Value::Bool(true))]
#[case::bool_false(Value::Bool(false))]
#[case::array(empty())]
#[case::string(s("dns"))]
fn test_transport_sharing_rejects_invalid_values(#[case] transport_sharing: Value) {
    expect_thrown(
        Client::new(arr([("transport_sharing", transport_sharing)])),
        "InvalidArgumentException",
        "transport_sharing",
    );
}

#[test]
fn test_can_merge_on_base_uri() {
    let (client, mock) = client_with([("base_uri", s("http://foo.com/bar/"))]);
    get_uri(&client, "baz", []).unwrap();
    assert_eq!(last_uri(&mock), "http://foo.com/bar/baz");
}

#[test]
fn test_can_merge_on_base_uri_with_request() {
    let (client, mock) = client_with([("base_uri", s("http://foo.com/bar/"))]);
    let uri = uri_value(Uri::new(b"baz").unwrap());
    client.request(b"GET", &uri, PhpArray::new()).unwrap();
    assert_eq!(last_uri(&mock), "http://foo.com/bar/baz");

    let options = arr([("base_uri", s("http://example.com/foo/"))]);
    client.request(b"GET", &uri, options).unwrap();
    assert_eq!(last_uri(&mock), "http://example.com/foo/baz");
}

#[test]
fn test_can_use_relative_uri_with_send() {
    let (client, mock) = client_with([("base_uri", s("http://bar.com"))]);
    let base_uri = client.get_config(Some("base_uri"));
    assert_eq!(
        as_uri(&base_uri).unwrap().to_php_string().to_string(),
        "http://bar.com"
    );
    client.send(&get("/baz"), PhpArray::new()).unwrap();
    assert_eq!(last_uri(&mock), "http://bar.com/baz");
}

#[rstest]
#[case::scheme("https://example.com:8080/path")]
#[case::network_path_reference("//example.com:8080/path")]
#[case::query_after_the_digits("example.com:8080?page=2")]
#[case::six_digits("tel:123456")]
fn test_uri_that_does_not_start_with_a_host_and_port_does_not_raise_deprecations(
    #[case] uri: &str,
) {
    let (client, _) = client_with([("base_uri", s("https://example.com/api/"))]);
    let (result, deprecations) = collect(|| get_uri(&client, uri, []));
    result.unwrap();
    assert_eq!(deprecations.len(), 0);
}

#[test]
fn test_invalid_json_throws_guzzle_exception_with_native_cause() {
    let (client, _) = client();
    let json = Value::String(PhpString::from(b"\x99".as_slice()));
    let result = post(&client, [("json", json)]);
    let e = expect_thrown(result, INVALID_ARGUMENT_EXCEPTION, "");
    assert!(thrown_message(&e).starts_with("json_encode error: "));
    assert_eq!(previous_class(&e).as_deref(), Some("JsonException"));
}

#[rstest]
#[case::json("json", map("foo", s("bar")))]
#[case::form_params("form_params", map("foo", s("bar")))]
#[case::multipart("multipart", multipart([part("foo", s("bar"))]))]
fn test_array_body_is_rejected_before_derived_body_options(
    #[case] option: &str,
    #[case] value: Value,
) {
    let (client, _) = client();
    expect_thrown(
        post(&client, [(option, value), ("body", list(&["invalid"]))]),
        "InvalidArgumentException",
        "Passing in the \"body\" request option as an array",
    );
}

/// The message for a factory that is a `stdClass`.
fn factory_message(option: &str, interface: &str) -> String {
    format!("{option} must be an instance of Psr\\Http\\Message\\{interface}")
}

#[track_caller]
fn assert_client_factory_rejected(option: &str, interface: &str) {
    expect_thrown(
        new_client([(option, std_class())]),
        "InvalidArgumentException",
        &factory_message(option, interface),
    );
}

#[test]
fn test_invalid_request_factory_is_rejected() {
    assert_client_factory_rejected("request_factory", "RequestFactoryInterface");
}

#[test]
fn test_invalid_uri_factory_is_rejected() {
    assert_client_factory_rejected("uri_factory", "UriFactoryInterface");
}

#[test]
fn test_invalid_stream_factory_is_rejected() {
    assert_client_factory_rejected("stream_factory", "StreamFactoryInterface");
}

#[test]
fn test_invalid_response_factory_is_rejected() {
    assert_client_factory_rejected("response_factory", "ResponseFactoryInterface");
}

#[track_caller]
fn assert_request_factory_rejected(option: &str, interface: &str) {
    let (client, _) = client();
    expect_thrown(
        get_uri(&client, "http://example.com", [(option, std_class())]),
        "InvalidArgumentException",
        &factory_message(option, interface),
    );
}

#[test]
fn test_invalid_per_request_request_factory_is_rejected() {
    assert_request_factory_rejected("request_factory", "RequestFactoryInterface");
}

#[test]
fn test_invalid_per_request_uri_factory_is_rejected() {
    assert_request_factory_rejected("uri_factory", "UriFactoryInterface");
}

#[test]
fn test_invalid_per_request_stream_factory_is_rejected() {
    let (client, _) = client();
    expect_thrown(
        post(
            &client,
            [("body", s("payload")), ("stream_factory", std_class())],
        ),
        "InvalidArgumentException",
        &factory_message("stream_factory", "StreamFactoryInterface"),
    );
}

#[test]
fn test_invalid_per_request_response_factory_is_rejected() {
    assert_request_factory_rejected("response_factory", "ResponseFactoryInterface");
}

#[test]
fn test_invalid_per_request_stream_factory_is_rejected_for_bodyless_request() {
    assert_request_factory_rejected("stream_factory", "StreamFactoryInterface");
}

#[track_caller]
fn assert_send_factory_rejected(option: &str, interface: &str) {
    let (client, _) = client();
    expect_thrown(
        client.send(&get("http://example.com"), arr([(option, std_class())])),
        "InvalidArgumentException",
        &factory_message(option, interface),
    );
}

#[test]
fn test_send_rejects_invalid_per_request_stream_factory() {
    assert_send_factory_rejected("stream_factory", "StreamFactoryInterface");
}

#[test]
fn test_send_rejects_invalid_per_request_response_factory() {
    assert_send_factory_rejected("response_factory", "ResponseFactoryInterface");
}

#[test]
fn test_merges_default_options_and_does_not_overwrite_ua() {
    let headers = map("User-agent", s("foo"));
    let client = new_client([("headers", headers.clone())]).unwrap();
    assert_eq!(client.get_config(Some("headers")), headers);
    let redirects = client.get_config(Some("allow_redirects"));
    assert!(matches!(redirects, Value::Array(_)));
    for option in ["http_errors", "decode_content", "verify"] {
        assert_eq!(client.get_config(Some(option)), Value::Bool(true));
    }
}

#[test]
fn test_does_not_overwrite_header_with_default() {
    let (client, mock) = client_with([("headers", map("User-agent", s("foo")))]);
    let headers = map("User-Agent", s("bar"));
    get_uri(&client, "http://example.com", [("headers", headers)]).unwrap();
    assert_eq!(last_header(&mock, "User-Agent"), "bar");
}

#[test]
fn test_does_not_overwrite_header_with_default_in_request() {
    let (client, mock) = client_with([("headers", map("User-agent", s("foo")))]);
    let request = new_request("GET", SERVER_URL, &[("User-Agent", "bar")], None);
    client.send(&request, PhpArray::new()).unwrap();
    assert_eq!(last_header(&mock, "User-Agent"), "bar");
}

#[test]
fn test_does_overwrite_header_with_set_request_option() {
    let (client, mock) = client_with([("headers", map("User-agent", s("foo")))]);
    let request = new_request("GET", SERVER_URL, &[("User-Agent", "bar")], None);
    let options = arr([("headers", map("User-Agent", s("YO")))]);
    client.send(&request, options).unwrap();
    assert_eq!(last_header(&mock, "User-Agent"), "YO");
}

#[test]
fn test_can_unset_request_option_with_null() {
    let (client, mock) = client_with([("headers", map("foo", s("bar")))]);
    get_uri(&client, "http://example.com", [("headers", Value::Null)]).unwrap();
    assert!(!last(&mock).has_header(b"foo"));
}

#[test]
fn test_allow_redirects_can_be_true() {
    let (client, mock) = stack_client(&[res_with(200, &[], "foo")], []);
    get_uri(&client, URI, [("allow_redirects", Value::Bool(true))]).unwrap();
    let redirects = last_option(&mock, "allow_redirects");
    assert!(matches!(redirects, Some(Value::Array(_))));
}

#[test]
fn test_validates_allow_redirects() {
    let (client, _) = stack_client(&[res_with(200, &[], "foo")], []);
    expect_thrown(
        get_uri(&client, URI, [("allow_redirects", s("foo"))]),
        "InvalidArgumentException",
        "Passing string to request option \"allow_redirects\" is invalid; expected bool|array.",
    );
}

#[test]
fn test_throws_http_errors_by_default() {
    let (client, _) = stack_client(&[res(404)], []);
    expect_thrown(get_uri(&client, URI, []), CLIENT_EXCEPTION, "");
}

#[test]
fn test_validates_cookies() {
    let (client, _) = stack_client(&[res_with(200, &[], "foo")], []);
    expect_thrown(
        get_uri(&client, URI, [("cookies", s("foo"))]),
        "InvalidArgumentException",
        "Passing string to request option \"cookies\" is invalid; expected false|CookieJarInterface.",
    );
}

#[test]
fn test_rejects_per_request_handler_option() {
    let (client, _) = stack_client(&[res_with(200, &[], "foo")], []);
    let handler = Value::Object(mock(&[res(200)]));
    expect_thrown(
        get_uri(&client, URI, [("handler", handler)]),
        INVALID_ARGUMENT_EXCEPTION,
        "The \"handler\" request option is not supported",
    );
}

/// Responses that set a cookie, then do nothing.
fn cookie_responses() -> [Value; 2] {
    [res_with(200, &[("Set-Cookie", "foo=bar")], ""), res(200)]
}

#[test]
fn test_set_cookie_to_true_uses_shared_jar() {
    let (client, mock) = stack_client(&cookie_responses(), [("cookies", Value::Bool(true))]);
    get_uri(&client, URI, []).unwrap();
    get_uri(&client, URI, []).unwrap();
    assert_eq!(last_header(&mock, "Cookie"), "foo=bar");
}

#[test]
fn test_set_cookie_to_jar() {
    let (client, mock) = stack_client(&cookie_responses(), []);
    let jar = Value::new_object(CookieJar::default());
    get_uri(&client, URI, [("cookies", jar.clone())]).unwrap();
    get_uri(&client, URI, [("cookies", jar)]).unwrap();
    assert_eq!(last_header(&mock, "Cookie"), "foo=bar");
}

#[test]
fn test_can_disable_content_decoding() {
    let (client, mock) = client();
    get_uri(&client, URI, [("decode_content", Value::Bool(false))]).unwrap();
    assert!(!last(&mock).has_header(b"Accept-Encoding"));
    let option = last_option(&mock, "decode_content");
    assert_eq!(option, Some(Value::Bool(false)));
}

#[track_caller]
fn assert_content_decoding(value: &str) {
    let (client, mock) = client();
    get_uri(&client, URI, [("decode_content", s(value))]).unwrap();
    assert_eq!(last_header(&mock, "Accept-Encoding"), value);
    assert_eq!(last_option(&mock, "decode_content"), Some(s(value)));
}

#[test]
fn test_can_set_content_decoding_to_value() {
    assert_content_decoding("gzip");
}

#[test]
fn test_can_set_content_decoding_to_zero_string() {
    assert_content_decoding("0");
}

#[test]
fn test_validates_headers() {
    let (client, _) = client();
    let result = get_uri(&client, URI, [("headers", s("foo"))]);
    expect_thrown(result, "InvalidArgumentException", "");
}

#[test]
fn test_rejects_invalid_default_headers() {
    expect_thrown(
        new_client([("headers", s("foo"))]),
        INVALID_ARGUMENT_EXCEPTION,
        "Passing string to request option \"headers\" is invalid; expected array<array-key, string|non-empty-array<array-key, string>>|null.",
    );
}

/// `["X-\u{009B}\xFF" => false]`.
fn unsafe_header() -> Value {
    let mut headers = PhpArray::new();
    let name = PhpString::from(b"X-\xC2\x9B\xFF".as_slice());
    headers.insert(Key::from(name), Value::Bool(false));
    Value::Array(headers)
}

/// `[['name' => 'foo', 'contents' => 'bar', 'headers' => $headers]]`.
fn multipart_with_headers(headers: Value) -> Value {
    let mut part = part("foo", s("bar"));
    part.insert("headers", headers);
    multipart([part])
}

#[rstest]
#[case::allow_redirects(
    "allow_redirects",
    s("true"),
    r#"Passing string to request option "allow_redirects" is invalid; expected bool|array."#
)]
#[case::allow_redirects_protocols(
    "allow_redirects",
    map("protocols", empty()),
    r#"Passing array to request option "allow_redirects.protocols" is invalid; expected non-empty-array<array-key, "http"|"https">."#
)]
#[case::allow_redirects_protocols_unsupported_value(
    "allow_redirects",
    map("protocols", list(&["ftp"])),
    r#"Passing string to request option "allow_redirects.protocols.0" is invalid; expected "http"|"https"."#
)]
#[case::allow_redirects_protocols_value(
    "allow_redirects",
    map("protocols", items([Value::Bool(false)])),
    r#"Passing bool to request option "allow_redirects.protocols.0" is invalid; expected string."#
)]
#[case::auth(
    "auth",
    Value::Bool(true),
    r#"Passing bool to request option "auth" is invalid; expected array{0: string, 1: string, 2?: string|null}|string|false|null."#
)]
#[case::body(
    "body",
    std_class(),
    r#"Passing stdClass to request option "body" is invalid; expected resource|string|null|StreamInterface|callable&object|Iterator|Stringable."#
)]
#[case::body_int(
    "body",
    Value::Int(1),
    r#"Passing int to request option "body" is invalid; expected resource|string|null|StreamInterface|callable&object|Iterator|Stringable."#
)]
#[case::cert_password(
    "cert",
    items([s("cert.pem"), std_class()]),
    r#"Passing stdClass to request option "cert.1" is invalid; expected string|null."#
)]
#[case::cert_type(
    "cert_type",
    Value::Bool(false),
    r#"Passing bool to request option "cert_type" is invalid; expected string."#
)]
#[case::connect_timeout(
    "connect_timeout",
    s("1"),
    r#"Passing string to request option "connect_timeout" is invalid; expected int|float."#
)]
#[case::crypto_groups(
    "crypto_groups",
    s("X25519MLKEM768"),
    r#"Passing string to request option "crypto_groups" is invalid; expected non-empty-array<array-key, string>."#
)]
#[case::crypto_method(
    "crypto_method",
    s("1"),
    r#"Passing string to request option "crypto_method" is invalid; expected int."#
)]
#[case::crypto_method_max(
    "crypto_method_max",
    s("1"),
    r#"Passing string to request option "crypto_method_max" is invalid; expected int."#
)]
#[case::debug(
    "debug",
    s("debug"),
    r#"Passing string to request option "debug" is invalid; expected bool|resource."#
)]
#[case::decode_content(
    "decode_content",
    Value::Int(1),
    r#"Passing int to request option "decode_content" is invalid; expected bool|string."#
)]
#[case::delay(
    "delay",
    s("1"),
    r#"Passing string to request option "delay" is invalid; expected finite int|float greater than or equal to 0."#
)]
#[case::delay_negative(
    "delay",
    Value::Int(-1),
    r#"Passing int to request option "delay" is invalid; expected finite int|float greater than or equal to 0."#
)]
#[case::delay_infinity(
    "delay",
    Value::Float(f64::INFINITY),
    r#"Passing float to request option "delay" is invalid; expected finite int|float greater than or equal to 0."#
)]
#[case::delay_nan(
    "delay",
    Value::Float(f64::NAN),
    r#"Passing float to request option "delay" is invalid; expected finite int|float greater than or equal to 0."#
)]
#[case::expect(
    "expect",
    Value::Float(1.5),
    r#"Passing float to request option "expect" is invalid; expected bool|int."#
)]
#[case::form_param_value(
    "form_params",
    map("foo", std_class()),
    r#"Passing stdClass to request option "form_params.foo" is invalid; expected string|int|float|bool|null|array."#
)]
#[case::force_ip_resolve(
    "force_ip_resolve",
    Value::Bool(false),
    r#"Passing bool to request option "force_ip_resolve" is invalid; expected "v4"|"v6"."#
)]
#[case::force_ip_resolve_unsupported_value(
    "force_ip_resolve",
    s("v5"),
    r#"Passing string to request option "force_ip_resolve" is invalid; expected "v4"|"v6"."#
)]
#[case::force_ip_resolve_wrong_case(
    "force_ip_resolve",
    s("V4"),
    r#"Passing string to request option "force_ip_resolve" is invalid; expected "v4"|"v6"."#
)]
#[case::header_value(
    "headers",
    map("X-Test", empty()),
    r#"Passing array to request option "headers.X-Test" is invalid; expected string|non-empty-array<array-key, string>."#
)]
#[case::unsafe_header_name(
    "headers",
    unsafe_header(),
    r#"Passing bool to request option "headers.X-\xC2\x9B\xFF" is invalid; expected string|non-empty-array<array-key, string>."#
)]
#[case::multipart_contents(
    "multipart",
    items([map("name", s("foo"))]),
    r#"Passing array to request option "multipart.0" is invalid; expected array{name: string|int, contents: mixed, headers?: array<array-key, string>, filename?: string}."#
)]
#[case::multipart_header_value(
    "multipart",
    multipart_with_headers(map("X-Test", Value::Bool(false))),
    r#"Passing bool to request option "multipart.0.headers.X-Test" is invalid; expected string."#
)]
#[case::http_errors(
    "http_errors",
    s("false"),
    r#"Passing string to request option "http_errors" is invalid; expected bool."#
)]
#[case::on_headers(
    "on_headers",
    s("not a callable"),
    r#"Passing string to request option "on_headers" is invalid; expected callable."#
)]
#[case::on_stats(
    "on_stats",
    s("not a callable"),
    r#"Passing string to request option "on_stats" is invalid; expected callable."#
)]
#[case::on_trailers(
    "on_trailers",
    s("not a callable"),
    r#"Passing string to request option "on_trailers" is invalid; expected callable."#
)]
#[case::progress(
    "progress",
    s("not a callable"),
    r#"Passing string to request option "progress" is invalid; expected callable."#
)]
#[case::protocols(
    "protocols",
    empty(),
    r#"Passing array to request option "protocols" is invalid; expected non-empty-array<array-key, "http"|"https">."#
)]
#[case::protocol_unsupported_value(
    "protocols",
    list(&["ftp"]),
    r#"Passing string to request option "protocols.0" is invalid; expected "http"|"https"."#
)]
#[case::protocol_wrong_case(
    "protocols",
    list(&["HTTP"]),
    r#"Passing string to request option "protocols.0" is invalid; expected "http"|"https"."#
)]
#[case::protocol_value(
    "protocols",
    items([Value::Bool(false)]),
    r#"Passing bool to request option "protocols.0" is invalid; expected string."#
)]
#[case::proxy_no_value(
    "proxy",
    map("no", items([Value::Bool(false)])),
    r#"Passing bool to request option "proxy.no.0" is invalid; expected string."#
)]
#[case::proxy_tls(
    "proxy_tls",
    s("/path/to/ca.pem"),
    r#"Passing string to request option "proxy_tls" is invalid; expected array{verify?: bool|string}."#
)]
#[case::proxy_tls_verify(
    "proxy_tls",
    map("verify", Value::Int(1)),
    r#"Passing int to request option "proxy_tls.verify" is invalid; expected bool|string."#
)]
#[case::retries(
    "retries",
    s("1"),
    r#"Passing string to request option "retries" is invalid; expected int."#
)]
#[case::sink(
    "sink",
    Value::Int(123),
    r#"Passing int to request option "sink" is invalid; expected resource|string|StreamInterface."#
)]
#[case::ssl_key_password(
    "ssl_key",
    items([s("key.pem"), std_class()]),
    r#"Passing stdClass to request option "ssl_key.1" is invalid; expected string|null."#
)]
#[case::ssl_key_type(
    "ssl_key_type",
    Value::Bool(false),
    r#"Passing bool to request option "ssl_key_type" is invalid; expected string."#
)]
#[case::stream(
    "stream",
    s("1"),
    r#"Passing string to request option "stream" is invalid; expected bool."#
)]
#[case::stream_context(
    "stream_context",
    s("context"),
    r#"Passing string to request option "stream_context" is invalid; expected array<array-key, mixed>."#
)]
#[case::timeout(
    "timeout",
    s("1"),
    r#"Passing string to request option "timeout" is invalid; expected int|float."#
)]
#[case::verify(
    "verify",
    Value::Int(1),
    r#"Passing int to request option "verify" is invalid; expected bool|string."#
)]
#[case::version(
    "version",
    Value::Bool(true),
    r#"Passing bool to request option "version" is invalid; expected string|int|float."#
)]
#[case::curl(
    "curl",
    s("curl"),
    r#"Passing string to request option "curl" is invalid; expected array<int|string, mixed>."#
)]
#[case::multiplex(
    "multiplex",
    Value::Bool(true),
    r#"The "multiplex" option must be null or a GuzzleHttp\Multiplexing::* constant; received bool."#
)]
fn test_rejects_invalid_request_option_types(
    #[case] option: &str,
    #[case] value: Value,
    #[case] expected_message: &str,
) {
    let (client, _) = client();
    expect_thrown(
        post(&client, [(option, value)]),
        INVALID_ARGUMENT_EXCEPTION,
        expected_message,
    );
}

#[rstest]
#[case::none("none")]
#[case::eager("eager")]
#[case::wait("wait")]
#[case::require_eager("require_eager")]
#[case::require_wait("require_wait")]
fn test_accepts_valid_multiplex_option(#[case] multiplex: &str) {
    let (client, mock) = client();
    get_uri(&client, URI, [("multiplex", s(multiplex))]).unwrap();
    assert_eq!(last_option(&mock, "multiplex"), Some(s(multiplex)));
}

#[test]
fn test_client_multiplex_none_flows_to_custom_handlers_as_a_default_request_option() {
    let (client, mock) = client_with([("multiplex", s("none"))]);
    let response = get_uri(&client, URI, []).unwrap();
    assert_eq!(status(&response), 200);
    assert_eq!(last_option(&mock, "multiplex"), Some(s("none")));
}

#[test]
fn test_rejects_invalid_synchronous_request_option() {
    let (client, _) = client();
    expect_thrown(
        client.send_async(&get(URI), arr([("synchronous", s("1"))])),
        INVALID_ARGUMENT_EXCEPTION,
        "Passing string to request option \"synchronous\" is invalid; expected bool.",
    );
}

#[test]
fn test_adds_body() {
    let (client, mock) = client();
    put(&client, [("body", s("foo"))]).unwrap();
    assert_eq!(last_body(&mock), "foo");
}

#[test]
fn test_validates_query() {
    let (client, _) = client();
    let result = put(&client, [("query", Value::Bool(false))]);
    expect_thrown(result, "InvalidArgumentException", "");
}

#[track_caller]
fn assert_query(query: Value, expected: &str) {
    let (client, mock) = client();
    put(&client, [("query", query)]).unwrap();
    assert_eq!(last_query(&mock), expected);
}

#[test]
fn test_query_can_be_string() {
    assert_query(s("foo"), "foo");
}

#[test]
fn test_query_can_be_array() {
    assert_query(map("foo", s("bar baz")), "foo=bar%20baz");
}

#[test]
fn test_properly_builds_query() {
    let query = strings(&[("foo", "bar"), ("john", "doe")]);
    assert_query(Value::Array(query), "foo=bar&john=doe");
}

/// Sends the JSON of `value` with the header options.
#[track_caller]
fn assert_json<const N: usize>(
    value: Value,
    headers: [(&str, Value); N],
    body: &str,
    content_type: &str,
) -> Request {
    let (client, mock) = client();
    let mut options = arr(headers);
    options.insert("json", value);
    let request = new_request("PUT", URI, &[], None);
    client.send(&request, options).unwrap();
    assert_eq!(last_body(&mock), body);
    assert_eq!(last_header(&mock, "Content-Type"), content_type);
    last(&mock)
}

const JSON_TYPE: &str = "application/json";

#[test]
fn test_can_add_json_data() {
    let last = assert_json(map("foo", s("bar")), [], r#"{"foo":"bar"}"#, JSON_TYPE);
    assert!(!last.has_header(b"Accept"));
}

#[test]
fn test_can_add_json_data_with_accept_header() {
    let accept = "application/vnd.api+json";
    let headers = [("headers", map("Accept", s(accept)))];
    let last = assert_json(map("foo", s("bar")), headers, r#"{"foo":"bar"}"#, JSON_TYPE);
    assert_eq!(last.get_header_line(b"Accept").to_string(), accept);
}

#[test]
fn test_can_add_json_data_without_overwriting_content_type() {
    let headers = [("headers", map("content-type", s("foo")))];
    assert_json(s("a"), headers, "\"a\"", "foo");
}

#[test]
fn test_can_add_json_data_with_null_header() {
    assert_json(s("a"), [("headers", Value::Null)], "\"a\"", JSON_TYPE);
}

/// The `auth` option adds no `Authorization` header.
#[track_caller]
fn assert_no_authorization<const N: usize>(config: [(&str, Value); N], auth: Value) {
    let (client, mock) = client_with(config);
    get_uri(&client, URI, [("auth", auth)]).unwrap();
    assert!(!last(&mock).has_header(b"Authorization"));
}

#[test]
fn test_auth_can_be_disabled_with_null() {
    assert_no_authorization([], Value::Null);
}

#[test]
fn test_auth_can_be_null() {
    assert_no_authorization([("auth", list(&["a", "b"]))], Value::Null);
}

#[test]
fn test_auth_can_be_disabled_with_false() {
    assert_no_authorization([], Value::Bool(false));
}

#[test]
fn test_empty_auth_array_is_ignored() {
    assert_no_authorization([], empty());
}

#[test]
fn test_auth_can_be_custom_string_for_handlers() {
    let (client, mock) = client();
    get_uri(&client, URI, [("auth", s("custom"))]).unwrap();
    assert_eq!(last_option(&mock, "auth"), Some(s("custom")));
}

#[track_caller]
fn assert_basic_auth(auth: Value) {
    let (client, mock) = stack_client(&[res(200)], []);
    get_uri(&client, URI, [("auth", auth)]).unwrap();
    assert_eq!(last_header(&mock, "Authorization"), "Basic YTpi");
}

#[test]
fn test_auth_can_be_array_for_basic_auth() {
    assert_basic_auth(list(&["a", "b"]));
}

#[test]
fn test_auth_can_be_array_for_explicit_basic_auth() {
    assert_basic_auth(list(&["a", "b", "basic"]));
}

#[test]
fn test_auth_can_use_null_type_for_default_basic_auth() {
    assert_basic_auth(items([s("a"), s("b"), Value::Null]));
}

#[test]
fn test_auth_can_be_array_for_digest_auth() {
    let (client, mock) = client();
    let auth = list(&["a", "b", "digest"]);
    get_uri(&client, URI, [("auth", auth.clone())]).unwrap();
    assert_eq!(last_option(&mock, "auth"), Some(auth));
    assert_eq!(last_option(&mock, "curl"), None);
}

/// The default middleware leaves the `auth` type to others.
#[track_caller]
fn assert_auth_passes_through(auth_type: &str) -> Arc<MockHandler> {
    let (client, mock) = stack_client(&[res(200)], []);
    let auth = list(&["a", "b", auth_type]);
    get_uri(&client, URI, [("auth", auth.clone())]).unwrap();
    assert_eq!(last_option(&mock, "auth"), Some(auth));
    assert!(!last(&mock).has_header(b"Authorization"));
    mock
}

#[test]
fn test_unknown_array_auth_type_passes_through_for_custom_middleware() {
    assert_auth_passes_through("custom");
}

#[test]
fn test_legacy_ntlm_auth_type_passes_through_for_custom_middleware() {
    let mock = assert_auth_passes_through("ntlm");
    assert_eq!(last_option(&mock, "curl"), None);
}

#[rstest]
#[case(list(&["user"]))]
#[case(items([list(&["user"]), s("pass")]))]
#[case(items([s("user"), list(&["pass"])]))]
#[case(items([s("user"), s("pass"), Value::Int(1)]))]
#[case(items([s("user"), s("pass"), empty()]))]
fn test_validates_auth_option_array(#[case] auth: Value) {
    let (client, _) = client();
    let result = get_uri(&client, URI, [("auth", auth)]);
    expect_thrown(result, INVALID_ARGUMENT_EXCEPTION, "");
}

#[test]
fn test_can_add_form_params() {
    let (client, mock) = client();
    let form_params = Value::Array(arr([("foo", s("bar bam")), ("baz", map("boo", s("qux")))]));
    post(&client, [("form_params", form_params)]).unwrap();
    assert_eq!(
        last_header(&mock, "Content-Type"),
        "application/x-www-form-urlencoded"
    );
    assert_eq!(last_body(&mock), "foo=bar+bam&baz%5Bboo%5D=qux");
}

#[test]
fn test_form_params_accept_scalar_and_null_values() {
    let (client, mock) = client();
    let form_params = Value::Array(arr([
        ("int", Value::Int(1)),
        ("float", Value::Float(1.5)),
        ("true", Value::Bool(true)),
        ("false", Value::Bool(false)),
        ("null", Value::Null),
        ("nested", map("value", Value::Int(2))),
    ]));
    post(&client, [("form_params", form_params)]).unwrap();
    assert_eq!(
        last_body(&mock),
        "int=1&float=1.5&true=1&false=0&nested%5Bvalue%5D=2"
    );
}

#[rstest]
#[case::nan(f64::NAN)]
#[case::inf(f64::INFINITY)]
#[case::negative_inf(f64::NEG_INFINITY)]
fn test_form_params_reject_non_finite_floats(#[case] value: f64) {
    let (client, _) = client();
    let score = map("score", Value::Float(value));
    expect_thrown(
        post(&client, [("form_params", score)]),
        "InvalidArgumentException",
        "Passing a non-finite float to request option \"form_params.score\" is invalid; non-finite floats are not supported.",
    );
}

#[rstest]
#[case::nan(f64::NAN)]
#[case::inf(f64::INFINITY)]
#[case::negative_inf(f64::NEG_INFINITY)]
fn test_query_rejects_non_finite_floats(#[case] value: f64) {
    let (client, _) = client();
    let score = map("score", Value::Float(value));
    expect_thrown(
        get_uri(&client, URI, [("query", score)]),
        "InvalidArgumentException",
        "Passing a non-finite float to request option \"query.score\" is invalid; non-finite floats are not supported.",
    );
}

#[test]
fn test_tls_passphrase_options_accept_null_password_slot() {
    let (client, mock) = client();
    let pair = items([s(FILE), Value::Null]);
    get_uri(
        &client,
        URI,
        [("cert", pair.clone()), ("ssl_key", pair.clone())],
    )
    .unwrap();
    assert_eq!(last_option(&mock, "cert"), Some(pair.clone()));
    assert_eq!(last_option(&mock, "ssl_key"), Some(pair));
}

#[test]
fn test_ensures_that_form_params_and_multipart_are_exclusive() {
    let handler = callable(|_| Ok(Value::Null));
    let client = Client::new(arr([("handler", handler)])).unwrap();
    let result = post(
        &client,
        [
            ("form_params", map("foo", s("bar bam"))),
            ("multipart", empty()),
        ],
    );
    expect_thrown(result, "InvalidArgumentException", "");
}

/// `['name' => $name, 'contents' => $contents]`.
fn part(name: &str, contents: Value) -> PhpArray {
    arr([("name", s(name)), ("contents", contents)])
}

fn multipart<const N: usize>(parts: [PhpArray; N]) -> Value {
    Value::Array(PhpArray::list(parts.map(Value::Array)))
}

#[test]
fn test_can_send_multipart() {
    let (client, mock) = client();
    let file = Value::Resource(try_fopen(FILE.as_bytes(), b"r").unwrap());
    let parts = multipart([part("foo", s("bar")), part("test", file)]);
    post(&client, [("multipart", parts)]).unwrap();
    let content_type = last_header(&mock, "Content-Type");
    assert!(content_type.contains("multipart/form-data; boundary="));
    let body = last_body(&mock);
    for text in [
        "Content-Disposition: form-data; name=\"foo\"\r\n",
        "bar",
        "Content-Disposition: form-data; name=\"test\"; filename=\"client_test.rs\"",
    ] {
        assert!(body.contains(text), "{text}");
    }
}

#[test]
fn test_preserves_existing_multipart_content_type_header() {
    let (client, mock) = client();
    let content_type = "multipart/form-data; boundary=provided";
    let body = MultipartStream::new(&PhpArray::new(), Some(b"abc:def")).unwrap();
    let headers = [("Content-Type", content_type)];
    let request = new_request("POST", URI, &headers, Some(StreamSource::Stream(body)));
    client.send(&request, PhpArray::new()).unwrap();
    assert_eq!(last_header(&mock, "Content-Type"), content_type);
}

/// The proxy variables, the JSON of `getConfig()['proxy']`.
const PROXY_ENVIRONMENTS: [(Environment<'_>, &str); 6] = [
    (&[], "null"),
    (&[("HTTP_PROXY", "127.0.0.1")], r#"{"http":"127.0.0.1"}"#),
    (
        &[
            ("HTTP_PROXY", "127.0.0.1"),
            ("HTTPS_PROXY", "127.0.0.2"),
            ("NO_PROXY", " 127.0.0.3 , 127.0.0.4 , [::1]:8080 "),
        ],
        r#"{"http":"127.0.0.1","https":"127.0.0.2","no":["127.0.0.3","127.0.0.4","[::1]:8080"]}"#,
    ),
    (
        &[("HTTP_PROXY", ""), ("HTTPS_PROXY", ""), ("NO_PROXY", "0")],
        r#"{"no":["0"]}"#,
    ),
    (
        &[
            ("HTTP_PROXY", ""),
            ("HTTPS_PROXY", ""),
            ("NO_PROXY", " , , "),
        ],
        "null",
    ),
    (
        &[
            ("HTTP_PROXY", ""),
            ("HTTPS_PROXY", ""),
            ("NO_PROXY", "exa mple.com, foo.com"),
        ],
        r#"{"no":["exa","mple.com","foo.com"]}"#,
    ),
];

#[test]
fn test_uses_proxy_environment_variables() {
    with_environments(
        "client_test::test_uses_proxy_environment_variables",
        &["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY"],
        &PROXY_ENVIRONMENTS,
        |expected| {
            let client = new_client([]).unwrap();
            let has_proxy = config(&client).contains_key(&Key::from("proxy"));
            assert_eq!(has_proxy, *expected != "null");
            let proxy = client.get_config(Some("proxy"));
            let Ok(json::Encoded {
                json: Some(proxy), ..
            }) = json::encode(&proxy, 0, 512)
            else {
                panic!("not encoded");
            };
            assert_eq!(proxy, *expected);
        },
    );
}

#[test]
fn test_null_proxy_values_are_accepted() {
    let (client, mock) = client();
    let proxy = Value::Array(arr([
        ("http", Value::Null),
        ("https", Value::Null),
        ("no", Value::Null),
    ]));
    get_uri(&client, URI, [("proxy", proxy.clone())]).unwrap();
    assert_eq!(last_option(&mock, "proxy"), Some(proxy));
}

#[test]
fn test_request_sends_with_sync() {
    let (client, mock) = client();
    get_uri(&client, URI, []).unwrap();
    assert_eq!(last_option(&mock, "synchronous"), Some(Value::Bool(true)));
}

#[test]
fn test_send_sends_with_sync() {
    let (client, mock) = client();
    client.send(&get(URI), PhpArray::new()).unwrap();
    assert_eq!(last_option(&mock, "synchronous"), Some(Value::Bool(true)));
}

#[track_caller]
fn assert_headers_rejected(headers: &[&str]) {
    let (client, _) = client();
    let result = client.send(&get(URI), arr([("headers", list(headers))]));
    expect_thrown(result, INVALID_ARGUMENT_EXCEPTION, "");
}

#[test]
fn test_send_with_invalid_header() {
    assert_headers_rejected(&["X-Foo: Bar"]);
}

#[test]
fn test_send_with_invalid_headers() {
    assert_headers_rejected(&["X-Foo: Bar", "X-Test: Fail"]);
}

/// `$mock->getLastRequest()->getHeader($name)`.
#[track_caller]
fn assert_header(mock: &MockHandler, name: &str, value: &str) {
    let expected = [PhpString::from(value)];
    assert_eq!(last(mock).get_header(name.as_bytes()), expected);
}

#[test]
fn test_default_headers_handle_numeric_header_names() {
    let (client, mock) = client_with([("headers", map("0", s("default")))]);
    let request = new_request("GET", URI, &[("0", "request")], None);
    client.send(&request, PhpArray::new()).unwrap();
    assert_header(&mock, "0", "request");
}

#[test]
fn test_request_headers_handle_numeric_header_names() {
    let (client, mock) = client();
    let headers = Value::Array(strings(&[("X-Foo", "bar"), ("0", "zero")]));
    client.send(&get(URI), arr([("headers", headers)])).unwrap();
    assert_header(&mock, "X-Foo", "bar");
    assert_header(&mock, "0", "zero");
}

#[track_caller]
fn assert_host_preserved(base_uri: &str) {
    let (client, mock) = client_with([("base_uri", s(base_uri))]);
    let request = new_request("GET", "/test", &[("Host", "foo.com")], None);
    client.send(&request, PhpArray::new()).unwrap();
    assert_header(&mock, "Host", "foo.com");
}

#[test]
fn test_send_sends_with_ip_address_and_port_and_host_header_in_request_the_host_should_be_preserved()
 {
    assert_host_preserved("http://127.0.0.1:8585");
}

#[test]
fn test_send_sends_with_domain_and_host_header_in_request_the_host_should_be_preserved() {
    assert_host_preserved("http://foo2.com");
}

#[test]
fn test_validates_sink() {
    let (client, _) = client();
    let result = get_uri(&client, "http://test.com", [("sink", Value::Bool(true))]);
    expect_thrown(result, "InvalidArgumentException", "");
}

#[test]
fn test_http_default_scheme_if_uri_has_none() {
    let (client, mock) = client();
    get_uri(&client, "//example.org/test", []).unwrap();
    assert_eq!(last_uri(&mock), "http://example.org/test");
}

#[rstest]
#[case::relative_path("baz")]
#[case::host_like_relative_path("gstatic.com/generate_204")]
#[case::path_starting_with_colon_slash_slash("://gstatic.com/generate_204")]
#[case::absolute_path("/generate_204")]
fn test_mock_handler_receives_partial_uri(#[case] uri: &str) {
    let (client, mock) = client();
    get_uri(&client, uri, []).unwrap();
    assert_eq!(last_uri(&mock), uri);
}

#[test]
fn test_mock_handler_receives_partial_request_uri() {
    let (client, mock) = client();
    client.send(&get("/baz"), PhpArray::new()).unwrap();
    assert_eq!(last_uri(&mock), "/baz");
}

#[test]
fn test_middleware_can_rewrite_partial_uri_before_handler() {
    let mock = mock(&[res(200)]);
    let stack = HandlerStack::create(Some(Value::Object(Arc::clone(&mock) as _))).unwrap();
    let middleware = callable(|arguments| {
        let handler = arguments[0].clone();
        Ok(callable(move |arguments| {
            let request = as_request(&arguments[0]).unwrap();
            let base = Uri::new(b"https://example.com/base/").unwrap();
            let uri = uri_resolver::resolve(&base, &request.get_uri()).unwrap();
            let request = request_value(request.with_uri(uri, false).unwrap());
            php::call(&handler, &[request, arguments[1].clone()])
        }))
    });
    stack.push(middleware, "");
    let client = Client::new(arr([("handler", Value::Object(stack))])).unwrap();
    get_uri(&client, "some/path", []).unwrap();
    assert_eq!(last_uri(&mock), "https://example.com/base/some/path");
}

#[rstest]
#[case(s("1.0"), "1.0")]
#[case(Value::Float(1.0), "1.0")]
#[case(s("1.1"), "1.1")]
#[case(Value::Float(1.1), "1.1")]
#[case(s("2"), "2")]
#[case(Value::Int(2), "2")]
#[case(Value::Float(2.0), "2.0")]
#[case(s("3"), "3")]
#[case(Value::Float(3.0), "3.0")]
fn test_normalizes_version_option(#[case] version: Value, #[case] expected: &str) {
    let (client, mock) = client();
    let uri = "http://example.com";
    get_uri(&client, uri, [("version", version.clone())]).unwrap();
    let sent = last(&mock).get_protocol_version().to_string();
    assert_eq!(sent, expected);

    client.send(&get(uri), arr([("version", version)])).unwrap();
    let sent = last(&mock).get_protocol_version().to_string();
    assert_eq!(sent, expected);
}

#[test]
fn test_handler_is_callable() {
    let result = Client::new(arr([("handler", s("not_cllable"))]));
    expect_thrown(result, "InvalidArgumentException", "");
}

const RESPONSE_BODY: &str = "{ \"package\": \"guzzle\" }";

/// The response with the JSON body to a request with a JSON body.
#[track_caller]
fn json_response(method: &str) -> Value {
    let mock = mock(&[res_with(200, &[("Content-Type", JSON_TYPE)], RESPONSE_BODY)]);
    let client = Client::new(arr([("handler", Value::Object(mock))])).unwrap();
    let request = new_request(method, URI, &[], None);
    let options = arr([("json", map("a", s("b")))]);
    client.send(&request, options).unwrap()
}

#[test]
fn test_response_body_as_string() {
    let response = json_response("GET");
    let body = as_response(&response).unwrap().get_body();
    assert_eq!(body.to_php_string().unwrap().to_string(), RESPONSE_BODY);
}

#[test]
fn test_response_content() {
    let response = json_response("POST");
    let body = as_response(&response).unwrap().get_body();
    assert_eq!(body.get_contents().unwrap().to_string(), RESPONSE_BODY);
}

#[test]
fn test_idn_support_default_value() {
    let (client, _) = client();
    let idn_conversion = client.get_config(Some("idn_conversion"));
    assert_eq!(idn_conversion, Value::Bool(false));
}

#[test]
fn test_idn_stays_the_same_when_conversion_is_disabled() {
    let (client, mock) = client();
    let off = Value::Bool(false);
    let uri = "https://яндекс.рф/images";
    get_uri(&client, uri, [("idn_conversion", off.clone())]).unwrap();
    assert_eq!(last_uri(&mock), uri);
    assert_eq!(last_header(&mock, "Host"), "яндекс.рф");

    let base_uri = s("https://яндекс.рф");
    let options = [("base_uri", base_uri), ("idn_conversion", off)];
    get_uri(&client, "/images", options).unwrap();
    assert_eq!(last_uri(&mock), uri);
}

#[test]
fn test_idn_is_translated_to_ascii_when_conversion_is_enabled() {
    let (client, mock) = client();
    let options = [("idn_conversion", Value::Bool(true))];
    get_uri(&client, "https://яндекс.рф/images", options).unwrap();
    assert_eq!(last_uri(&mock), "https://xn--d1acpjx3f.xn--p1ai/images");
    assert_eq!(last_header(&mock, "Host"), "xn--d1acpjx3f.xn--p1ai");
}

#[test]
fn test_idn_is_translated_to_ascii_with_the_given_options() {
    let (client, mock) = client();
    let conversion = |options| ("idn_conversion", Value::Int(options));
    get_uri(&client, "https://faß.de/", [conversion(IDNA_DEFAULT)]).unwrap();
    assert_eq!(last_uri(&mock), "https://fass.de/");

    let nontransitional = conversion(IDNA_NONTRANSITIONAL_TO_ASCII);
    get_uri(&client, "https://faß.de/", [nontransitional]).unwrap();
    assert_eq!(last_uri(&mock), "https://xn--fa-hia.de/");

    let options = [("base_uri", s("https://faß.de")), conversion(IDNA_DEFAULT)];
    get_uri(&client, "/", options).unwrap();
    assert_eq!(last_uri(&mock), "https://fass.de/");
}

#[test]
fn test_idn_is_translated_to_ascii_when_psr7_does_not_convert_it() {
    let (client, mock) = client();
    // Soft hyphens are dropped, and psr7 converts at most 1024 characters.
    let uri = format!("https://{}яндекс.рф/images", "\u{AD}".repeat(1024));
    get_uri(&client, &uri, [("idn_conversion", Value::Bool(true))]).unwrap();
    assert_eq!(last_uri(&mock), "https://xn--d1acpjx3f.xn--p1ai/images");
}

#[test]
fn test_idn_conversion_does_not_raise_deprecations() {
    let (client, mock) = client();
    let on = ("idn_conversion", Value::Bool(true));
    let ((), deprecations) = collect(|| {
        get_uri(&client, "https://яндекс.рф/images", [on.clone()]).unwrap();
        let options = [("base_uri", s("https://яндекс.рф")), on.clone()];
        get_uri(&client, "/images", options).unwrap();
    });
    assert_eq!(last_uri(&mock), "https://xn--d1acpjx3f.xn--p1ai/images");
    assert_eq!(deprecations.len(), 0);
}

#[test]
fn test_exception_on_invalid_idn() {
    let (client, _) = client();
    let options = [("idn_conversion", Value::Bool(true))];
    expect_thrown(
        get_uri(&client, "https://-яндекс.рф/images", options),
        INVALID_ARGUMENT_EXCEPTION,
        "IDN conversion failed",
    );
}

#[test]
fn test_idn_base_uri() {
    let (client, mock) = client_with([
        ("base_uri", s("http://яндекс.рф")),
        ("idn_conversion", Value::Bool(true)),
    ]);
    let base_uri = client.get_config(Some("base_uri"));
    let base_uri = as_uri(&base_uri).unwrap().to_php_string();
    assert_eq!(base_uri.to_string(), "http://яндекс.рф");
    client.send(&get("/baz"), PhpArray::new()).unwrap();
    assert_eq!(last_uri(&mock), "http://xn--d1acpjx3f.xn--p1ai/baz");
    assert_eq!(last_header(&mock, "Host"), "xn--d1acpjx3f.xn--p1ai");
}

#[test]
fn test_regenerates_an_automatic_host_header_after_idn_conversion() {
    let (client, mock) = client();
    let options = arr([("idn_conversion", Value::Bool(true))]);
    client
        .send(&get("https://яндекс.рф/images"), options)
        .unwrap();
    assert_eq!(last_uri(&mock), "https://xn--d1acpjx3f.xn--p1ai/images");
    assert_eq!(last_header(&mock, "Host"), "xn--d1acpjx3f.xn--p1ai");
}

#[test]
fn test_preserves_an_explicit_host_header_across_idn_conversion() {
    let (client, mock) = client();
    let request =
        get("https://яндекс.рф/").with_header(b"Host", PhpString::from("other.example").into());
    let options = arr([("idn_conversion", Value::Bool(true))]);
    client.send(&request.unwrap(), options).unwrap();
    let host = last(&mock).get_uri().get_host().to_string();
    assert_eq!(host, "xn--d1acpjx3f.xn--p1ai");
    assert_eq!(last_header(&mock, "Host"), "other.example");
}

#[test]
fn test_idn_with_redirect() {
    let mock = mock(&[
        res_with(302, &[("Location", "http://www.tést.com/whatever")], ""),
        res(200),
    ]);
    let stack = HandlerStack::create(Some(Value::Object(Arc::clone(&mock) as _))).unwrap();
    let requests = Container::default();
    stack.push(middleware::history(Arc::clone(&requests)), "");
    let client = Client::new(arr([("handler", Value::Object(stack))])).unwrap();

    let on = Value::Bool(true);
    let redirects = arr([("referer", on.clone()), ("track_redirects", on.clone())]);
    let options = [
        ("allow_redirects", Value::Array(redirects)),
        ("idn_conversion", on),
    ];
    get_uri(&client, "https://яндекс.рф/images", options).unwrap();

    assert_eq!(last_uri(&mock), "http://www.xn--tst-bma.com/whatever");
    assert_eq!(last_header(&mock, "Host"), "www.xn--tst-bma.com");

    let requests = requests.lock().unwrap().clone();
    let Some(Value::Array(first)) = requests.get(&Key::from(0)) else {
        panic!("no history");
    };
    let request = first.get(&Key::from("request")).unwrap();
    assert_eq!(uri_of(request), "https://xn--d1acpjx3f.xn--p1ai/images");
    assert_eq!(header_line(request, "Host"), "xn--d1acpjx3f.xn--p1ai");
}

#[test]
fn test_idn_conversion_rejects_invalid_value() {
    let (client, _) = client();
    expect_thrown(
        get_uri(&client, "https://example.com", [("idn_conversion", s("0"))]),
        INVALID_ARGUMENT_EXCEPTION,
        "idn_conversion must be true, false, null, or an integer IDNA_* bitmask",
    );
}

#[test]
fn test_mock_handler_accepts_a_noncanonical_host() {
    let (client, mock) = client();
    let off = Value::Bool(false);
    get_uri(&client, "http://e\u{200B}vil.test/", [("http_errors", off)]).unwrap();
    let host = last(&mock).get_uri().get_host().to_string();
    assert_eq!(host, "e\u{200B}vil.test");
}

/// Closures as bodies go through guzzle-psr7's streams.
#[test]
fn callable_body_is_read_until_false() {
    let (client, mock) = client();
    let called = AtomicBool::new(false);
    let body = callable(move |_| {
        if called.swap(true, Ordering::Relaxed) {
            return Ok(Value::Bool(false));
        }
        Ok(s("payload"))
    });
    post(&client, [("body", body)]).unwrap();
    assert_eq!(last_body(&mock), "payload");
}

#[test]
fn stream_body_is_kept() {
    let (client, mock) = client();
    let stream = stream_for("payload".into(), &PhpArray::new()).unwrap();
    post(&client, [("body", stream_to_value(Arc::clone(&stream)))]).unwrap();
    assert!(Arc::ptr_eq(&stream, &last(&mock).get_body()));
}
