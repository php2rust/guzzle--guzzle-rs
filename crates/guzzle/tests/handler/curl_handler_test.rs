//! Upstream: guzzlehttp/guzzle tests/Handler/CurlHandlerTest.php

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use guzzle_promises::exception::Throws;
use guzzle_psr7::utils::{stream_for, stream_to_value, try_fopen};
use guzzle_psr7::{HttpFactory, Request};
use php2rs_compatibility_tools::curl::constants::{
    CURL_LOCK_DATA_DNS, CURL_LOCK_DATA_SSL_SESSION, CURLOPT_SHARE, CURLSHOPT_SHARE,
};
use php2rs_compatibility_tools::value::stream::{fclose, is_resource};
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpObject, PhpString, Thrown, Value};
use php2rs_guzzle_guzzle::handler::curl_factory::{
    CurlFactory, CurlFactoryInterface, FactoryObject,
};
use php2rs_guzzle_guzzle::handler::curl_functions::{Capture, capture, captured};
use php2rs_guzzle_guzzle::handler::easy_handle::EasyRef;
use php2rs_guzzle_guzzle::handler::{CurlHandler, clock};
use php2rs_guzzle_guzzle::php::as_response;
use php2rs_guzzle_guzzle::{multiplexing, transport_sharing};
use psr_http_factory::StreamFactoryInterface;
use psr_http_message::{
    MessageInterface as _, RequestInterface as _, ResponseInterface as _, Stream,
};
use rstest::rstest;

use crate::factories::SpyFactory;
use crate::foreign_uri::ForeignUri;
use crate::server::{Part, Queued, Server};
use crate::support::{
    TempFile, arr, assert_never_unserialized, expect_thrown, get, list, new_response, response,
    response_with_body, server_url, status, strings, throwable, thrown_message,
};
use crate::tls_server::TlsServer;

const REQUEST_EXCEPTION: &str = "GuzzleHttp\\Exception\\RequestException";
const CONNECT_EXCEPTION: &str = "GuzzleHttp\\Exception\\ConnectException";
const INVALID_ARGUMENT: &str = "GuzzleHttp\\Exception\\InvalidArgumentException";

fn handler(options: &PhpArray) -> Arc<CurlHandler> {
    CurlHandler::new(options).unwrap()
}

fn default_handler() -> Arc<CurlHandler> {
    handler(&PhpArray::new())
}

/// `new CurlHandler($options)` throws.
#[track_caller]
fn assert_rejected(options: &PhpArray, message: &str) {
    expect_thrown(CurlHandler::new(options), INVALID_ARGUMENT, message);
}

/// A server with an answer to one request.
fn server() -> Server {
    let server = Server::start();
    server.enqueue(&[response(200)]);
    server
}

/// `Server::$url`.
fn url(server: &Server) -> String {
    format!("http://127.0.0.1:{}/", server.port())
}

/// `$handler($request, $options)->wait()`.
fn run(handler: &CurlHandler, request: &Request, options: &PhpArray) -> Throws<Value> {
    handler.invoke(request, options)?.wait(true)
}

/// A request in a HTTP version.
fn request(server: &Server, version: &[u8]) -> Request {
    let url = url(server);
    Request::new(b"GET", url.as_bytes(), &PhpArray::new(), None, version).unwrap()
}

fn custom_factory() -> Value {
    FactoryObject::value(Arc::new(CurlFactory::new(0)))
}

#[track_caller]
fn assert_multiplex_none_is_allowed(options: &PhpArray, version: &[u8]) {
    let server = server();
    let none = arr([("multiplex", Value::from(multiplexing::NONE))]);
    let response = run(&handler(options), &request(&server, version), &none);
    assert_eq!(status(&response.unwrap()), 200);
}

#[test]
fn test_allows_multiplex_none_requests() {
    assert_multiplex_none_is_allowed(&PhpArray::new(), b"1.1");
}

#[test]
fn test_allows_multiplex_none_requests_for_http2() {
    assert_multiplex_none_is_allowed(&PhpArray::new(), b"2.0");
}

#[test]
fn test_allows_multiplex_none_requests_with_persistent_transport_sharing() {
    let options = strings(&[("transport_sharing", transport_sharing::PERSISTENT_PREFER)]);
    assert_multiplex_none_is_allowed(&options, b"1.1");
}

fn short_timeouts() -> PhpArray {
    arr([
        ("timeout", Value::Float(0.001)),
        ("connect_timeout", Value::Float(0.001)),
    ])
}

#[test]
fn test_creates_curl_errors() {
    let result = run(
        &default_handler(),
        &get("http://localhost:123"),
        &short_timeouts(),
    );
    let class = "GuzzleHttp\\Exception\\NetworkException";
    expect_thrown(result, class, "cURL");
}

#[test]
fn test_redacts_user_info_in_errors() {
    let request = get("http://my_user:secretPass@localhost:123");
    let result = run(&default_handler(), &request, &short_timeouts());
    let message = thrown_message(&result.unwrap_err());
    assert!(!message.contains("secretPass"), "{message}");
}

/// `GuzzleHttp\Tests\StrictReadableResourceStreamFactory`, as far as the
/// handlers use it.
#[derive(Debug, Default)]
struct StrictReadableResourceStreamFactory {
    calls: AtomicUsize,
}

impl PhpObject for StrictReadableResourceStreamFactory {
    fn class(&self) -> &'static str {
        "GuzzleHttp\\Tests\\StrictReadableResourceStreamFactory"
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn instance_of(&self, class: &str) -> bool {
        class == "Psr\\Http\\Message\\StreamFactoryInterface"
    }

    fn call_method(&self, name: &str, arguments: &[Value]) -> Option<Result<Value, Thrown>> {
        let [Value::Resource(resource)] = arguments else {
            return None;
        };
        if name != "createStreamFromResource" {
            return None;
        }
        self.calls.fetch_add(1, Ordering::Relaxed);
        let stream = HttpFactory::new().create_stream_from_resource(resource.clone());
        Some(stream.map(stream_to_value))
    }
}

#[test]
fn test_caller_owned_write_only_resource_sink_does_not_use_stream_factory() {
    let file = TempFile::new();
    let server = Server::start();
    server.enqueue(&[response_with_body(200, "hi there")]);
    let factory = Arc::new(StrictReadableResourceStreamFactory::default());
    let sink = try_fopen(file.name(), b"w").unwrap();
    let options = arr([
        ("sink", Value::Resource(sink.clone())),
        (
            "stream_factory",
            Value::Object(Arc::<StrictReadableResourceStreamFactory>::clone(&factory)),
        ),
    ]);

    let response = run(&default_handler(), &get(&url(&server)), &options).unwrap();

    assert_eq!(status(&response), 200);
    assert_eq!(factory.calls.load(Ordering::Relaxed), 0);
    body(&response).close().unwrap();
    assert!(is_resource(&Value::Resource(sink.clone())));
    fclose(&sink).unwrap();
    assert_eq!(file.read(), "hi there");
}

/// `$response->getBody()`.
fn body(response: &Value) -> Stream {
    as_response(response).unwrap().get_body()
}

#[test]
fn test_reuses_handles() {
    let server = Server::start();
    server.enqueue(&[response(200), response(200)]);
    let handler = default_handler();
    let request = get(&url(&server));
    for _ in 0..2 {
        let promise = handler.invoke(&request, &PhpArray::new()).unwrap();
        let promise = promise.to_value();
        let class = promise.as_object().unwrap().class();
        assert_eq!(class, "GuzzleHttp\\Promise\\FulfilledPromise");
    }
}

#[rstest]
#[case::default(PhpArray::new(), 3)]
#[case::null(arr([("max_idle_handles", Value::Null)]), 3)]
#[case::disabled(arr([("max_idle_handles", Value::Int(0))]), 0)]
#[case::increased(arr([("max_idle_handles", Value::Int(4))]), 4)]
#[case::shared(
    arr([
        ("max_idle_handles", Value::Int(4)),
        ("transport_sharing", Value::from(transport_sharing::HANDLER_PREFER)),
    ]),
    4
)]
fn test_max_idle_handles_controls_retention(#[case] options: PhpArray, #[case] expected: usize) {
    let handler = handler(&options);
    let factory = handler.own_factory().unwrap();
    let request = get("http://127.0.0.1:8126/");
    let handles: Vec<_> = (0..=expected)
        .map(|_| factory.create(&request, &PhpArray::new()).unwrap())
        .collect();
    for easy in &handles {
        factory.release(easy).unwrap();
    }
    assert_eq!(factory.idle_handles(), expected);
}

#[test]
fn test_close_prevents_reuse() {
    let handler = default_handler();
    handler.close().unwrap();
    expect_thrown(
        handler.invoke(&get("http://127.0.0.1:8126/"), &PhpArray::new()),
        "BadMethodCallException",
        "Cannot use the cURL handler after it has been closed.",
    );
}

#[test]
fn test_rejects_unknown_constructor_option() {
    assert_rejected(
        &arr([("unknown", Value::Bool(true))]),
        "Invalid CurlHandler constructor option \"unknown\".",
    );
}

#[rstest]
#[case::negative(Value::Int(-1))]
#[case::float(Value::Float(1.0))]
#[case::string(Value::from("1"))]
fn test_rejects_invalid_max_idle_handles(#[case] value: Value) {
    assert_rejected(
        &arr([("max_idle_handles", value)]),
        "max_idle_handles must be a non-negative integer.",
    );
}

#[test]
fn test_close_closes_internally_created_factory() {
    let handler = default_handler();
    handler.close().unwrap();
    let factory = handler.own_factory().unwrap();
    expect_thrown(
        factory.create(&get("http://127.0.0.1:8126/"), &PhpArray::new()),
        "BadMethodCallException",
        "Cannot use the cURL factory after it has been closed.",
    );
}

/// A factory whose every call is recorded and throws.
#[derive(Debug, Default)]
struct UnusedFactory {
    calls: Mutex<Vec<&'static str>>,
}

impl UnusedFactory {
    fn refuse(&self, call: &'static str) -> Value {
        self.calls.lock().unwrap().push(call);
        throwable("BadMethodCallException", "Unexpected call.")
    }
}

impl CurlFactoryInterface for UnusedFactory {
    fn create(&self, _: &Request, _: &PhpArray) -> Throws<EasyRef> {
        Err(self.refuse("create"))
    }

    fn release(&self, _: &EasyRef) -> Throws<()> {
        Err(self.refuse("release"))
    }
}

/// A handler with an [`UnusedFactory`].
fn with_unused_factory() -> (Arc<UnusedFactory>, Arc<CurlHandler>) {
    let factory = Arc::new(UnusedFactory::default());
    let value = FactoryObject::value(Arc::<UnusedFactory>::clone(&factory));
    (factory, handler(&arr([("handle_factory", value)])))
}

/// The trait has no `close()`, so the handler cannot call it: the factory
/// is still the handler's and has not been used.
#[test]
fn test_close_does_not_close_injected_factory() {
    let (factory, handler) = with_unused_factory();
    handler.close().unwrap();
    assert!(handler.own_factory().is_none());
    assert_eq!(*factory.calls.lock().unwrap(), [""; 0]);
}

#[test]
fn test_does_sleep() {
    let server = server();
    let start = clock::now();
    let options = arr([("delay", Value::Float(0.1))]);
    run(&default_handler(), &get(&url(&server)), &options).unwrap();
    assert!(clock::now() - start > 0.0001);
}

/// A request of a handler with `sharing` has a share handle for DNS and TLS
/// sessions (`assertHandlerShareWasCreated()`).
#[track_caller]
fn assert_share_is_applied(sharing: &str) {
    capture(Capture::default());
    let server = server();
    let handler = handler(&strings(&[("transport_sharing", sharing)]));
    run(&handler, &get(&url(&server)), &PhpArray::new()).unwrap();

    let captured = captured();
    assert!(captured.options.contains_key(&Key::Int(CURLOPT_SHARE)));
    assert_eq!(captured.share_init_count, 1);
    let locks = [CURL_LOCK_DATA_DNS, CURL_LOCK_DATA_SSL_SESSION];
    assert_eq!(captured.share, locks.map(|lock| (CURLSHOPT_SHARE, lock)));
}

#[test]
fn test_transport_sharing_option_applies_curl_share() {
    assert_share_is_applied(transport_sharing::HANDLER_PREFER);
}

#[test]
fn test_persistent_prefer_transport_sharing_option_applies_curl_share() {
    assert_share_is_applied(transport_sharing::PERSISTENT_PREFER);
}

#[test]
fn test_transport_sharing_passes_share_state_to_factory() {
    let sharing = transport_sharing::HANDLER_PREFER;
    let handler = handler(&strings(&[("transport_sharing", sharing)]));
    assert!(!handler.own_factory().unwrap().has_opaque_share());
}

/// The options of a handler with a custom factory and another option.
fn with_custom_factory(name: &str, value: Value) -> PhpArray {
    arr([("handle_factory", custom_factory()), (name, value)])
}

#[rstest]
#[case::handler_prefer(transport_sharing::HANDLER_PREFER)]
#[case::persistent_prefer(transport_sharing::PERSISTENT_PREFER)]
fn test_preferred_transport_sharing_can_be_used_with_custom_factory(#[case] sharing: &str) {
    let handler = handler(&with_custom_factory("transport_sharing", sharing.into()));
    assert_eq!(handler.class(), CurlHandler::CLASS);
}

#[rstest]
#[case::handler_require(transport_sharing::HANDLER_REQUIRE)]
#[case::persistent_require(transport_sharing::PERSISTENT_REQUIRE)]
fn test_required_transport_sharing_cannot_be_used_with_custom_factory(#[case] sharing: &str) {
    let options = with_custom_factory("transport_sharing", sharing.into());
    expect_thrown(
        CurlHandler::new(&options),
        "InvalidArgumentException",
        "handle_factory",
    );
}

#[test]
fn test_disabled_transport_sharing_can_be_used_with_custom_factory() {
    let none = Value::from(transport_sharing::NONE);
    let handler = handler(&with_custom_factory("transport_sharing", none));
    assert_eq!(handler.class(), CurlHandler::CLASS);
}

#[test]
fn test_max_idle_handles_cannot_be_used_with_custom_factory() {
    assert_rejected(
        &with_custom_factory("max_idle_handles", Value::Int(4)),
        "The \"max_idle_handles\" CurlHandler option cannot be combined with a custom \
         \"handle_factory\". Configure idle handle retention on the factory instead.",
    );
}

#[test]
fn test_null_max_idle_handles_can_be_used_with_custom_factory() {
    let handler = handler(&with_custom_factory("max_idle_handles", Value::Null));
    assert_eq!(handler.class(), CurlHandler::CLASS);
}

#[test]
fn test_close_releases_share_handle_state() {
    let sharing = transport_sharing::HANDLER_PREFER;
    let handler = handler(&strings(&[("transport_sharing", sharing)]));
    assert!(handler.share_handle_state().is_some());
    handler.close().unwrap();
    assert!(handler.share_handle_state().is_none());
}

#[test]
fn test_uses_content_length_when_over_in_memory_size() {
    let server = server();
    let stream = stream_for(".".repeat(1_000_000).as_str().into(), &PhpArray::new()).unwrap();
    let request = Request::new(
        b"PUT",
        url(&server).as_bytes(),
        &strings(&[("Content-Length", "1000000")]),
        Some(stream.into()),
        b"1.1",
    );
    run(&default_handler(), &request.unwrap(), &PhpArray::new()).unwrap();
    let received = &server.received()[0];
    assert_eq!(
        received.get_header_line(b"Content-Length").as_bytes(),
        b"1000000"
    );
    assert!(!received.has_header(b"Transfer-Encoding"));
}

/// The bundled libcurl is newer than 8.14: it rejects the header before
/// Guzzle sees it.
#[rstest]
#[case::coding_before_chunked("gzip, chunked")]
#[case::coding_after_chunked("chunked, gzip")]
fn test_rejects_unsupported_response_transfer_encodings(#[case] transfer_encoding: &str) {
    let server = Server::start();
    let head = format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: {transfer_encoding}\r\n\r\n");
    let answer = format!("{head}3\r\nabc\r\n0\r\n\r\n");
    server.queue([Queued::Raw(vec![Part::Bytes(answer.into_bytes())])]);
    let result = run(&default_handler(), &get(&url(&server)), &PhpArray::new());
    let thrown = expect_thrown(result, REQUEST_EXCEPTION, "cURL error 61: ");
    assert!(thrown_message(&thrown).starts_with("cURL error 61: "));
}

/// The handler rejects the request with `message` and does not connect.
#[track_caller]
fn assert_not_transferred(server: &Server, request: &Request, message: &str) {
    let result = run(&default_handler(), request, &PhpArray::new());
    expect_thrown(result, REQUEST_EXCEPTION, message);
    assert_eq!(server.received().len(), 0);
}

#[test]
fn test_does_not_transfer_a_noncanonical_uri_host() {
    let server = server();
    let request = get(&format!("http://127.0.0.%31:{}/", server.port()));
    assert_not_transferred(&server, &request, "must not contain a percent escape");
}

#[test]
fn test_does_not_transfer_a_non_printable_ascii_uri_host() {
    let server = server();
    let host = "\u{FF11}\u{FF12}\u{FF17}\u{3002}\u{FF10}\u{3002}\u{FF10}\u{3002}\u{FF11}";
    let request = get(&format!("http://{host}:{}/", server.port()));
    let message = "must contain only printable ASCII characters";
    assert_not_transferred(&server, &request, message);
}

#[rstest]
#[case::loopback("127.0.0.1.")]
#[case::shortened("127.1.")]
#[case::integer("2130706433.")]
#[case::hexadecimal("0x7f000001.")]
#[case::octal("0177.0.0.1.")]
#[case::zero_padded("127.000.000.001.")]
#[case::zero_padded_octet("127.0.0.01.")]
fn test_does_not_transfer_a_numeric_ipv4_uri_host_with_a_trailing_root_dot(#[case] host: &str) {
    let server = server();
    let request = get(&format!("http://{host}:{}/", server.port()));
    let message = "must not be written as one to four decimal, octal or hexadecimal parts";
    assert_not_transferred(&server, &request, message);
}

#[test]
fn test_rejects_a_noncanonical_host_header_without_connecting() {
    let server = server();
    let request = get(&url(&server));
    let request = request.with_header(b"Host", "e\u{200B}vil.test".into());
    assert_not_transferred(&server, &request.unwrap(), "The request Host header");
}

#[test]
fn test_rejects_a_noncanonical_uri_host_with_a_custom_handle_factory() {
    let (factory, handler) = with_unused_factory();
    expect_thrown(
        handler.invoke(&get("http://%65vil.test:1/"), &PhpArray::new()),
        REQUEST_EXCEPTION,
        "must not contain a percent escape",
    );
    assert_eq!(*factory.calls.lock().unwrap(), [""; 0]);
}

#[test]
fn test_rejects_a_foreign_uri_host_with_an_authority_delimiter_without_connecting() {
    let server = server();
    let uri = ForeignUri {
        scheme: PhpString::from("http"),
        host: PhpString::from("blocked.example.com@127.0.0.1"),
        port: Some(server.port().into()),
        ..ForeignUri::default()
    };
    let request = get(&url(&server)).with_uri(Arc::new(uri), true).unwrap();
    assert_not_transferred(&server, &request, "must be a valid RFC 3986 host");
}

#[test]
fn test_rejects_a_noncanonical_host_before_an_unsupported_scheme() {
    expect_thrown(
        default_handler().invoke(&get("file://e\u{200B}vil.test/x"), &PhpArray::new()),
        REQUEST_EXCEPTION,
        "must contain only printable ASCII characters",
    );
}

#[test]
fn test_still_transfers_a_noncanonical_numeric_host() {
    let server = server();
    let host = format!("127.1:{}", server.port());
    let request = get(&format!("http://{host}/"));
    let response = run(&default_handler(), &request, &PhpArray::new()).unwrap();
    assert_eq!(status(&response), 200);
    let received = &server.received()[0];
    assert_eq!(
        received.get_header_line(b"Host").as_bytes(),
        host.as_bytes()
    );
}

#[test]
fn test_proxy_tls_verifies_an_https_proxy() {
    let server = TlsServer::start();
    let handler = default_handler();
    let request = get("http://example.com/");
    let path = Value::from(server.certificate.path());
    let options = |option: &str, value: Value| {
        arr([
            (
                "proxy",
                Value::from(format!("https://{}", server.address())),
            ),
            ("timeout", Value::Int(10)),
            (option, value),
        ])
    };

    let proxy_tls = Value::Array(arr([("verify", path.clone())]));
    let response = run(&handler, &request, &options("proxy_tls", proxy_tls)).unwrap();
    let body = as_response(&response).unwrap().get_body();
    assert_eq!(body.to_php_string().unwrap().as_bytes(), b"ok");

    // `verify` is for the origin only.
    expect_thrown(
        run(&handler, &request, &options("verify", path)),
        CONNECT_EXCEPTION,
        "cURL error 60",
    );
}

/// libcurl of the test must have TLS 1.3 groups, which `crypto_groups`
/// needs.
#[test]
fn test_crypto_groups_fail_the_handshake_without_a_common_group() {
    let server = TlsServer::with_p256_only();
    let handler = default_handler();
    let request = get(&format!("https://{}/", server.address()));
    let options = |groups: &[&str]| {
        arr([
            ("timeout", Value::Int(10)),
            ("verify", Value::Bool(false)),
            ("crypto_groups", list(groups)),
        ])
    };
    let both = options(&["secp384r1", "secp256r1"]);
    let response = run(&handler, &request, &both).unwrap();
    let body = as_response(&response).unwrap().get_body();
    assert_eq!(body.to_php_string().unwrap(), "ok");
    let result = run(&handler, &request, &options(&["secp384r1"]));
    expect_thrown(result, CONNECT_EXCEPTION, "cURL error 35");
}

#[test]
fn test_response_message_and_body_are_built_via_configured_factories() {
    let server = Server::start();
    server.enqueue(&[new_response(200, &[("Foo", "Bar")], "hi there")]);
    let factory = SpyFactory::new();
    let options = arr([
        ("stream_factory", factory.value()),
        ("response_factory", factory.value()),
    ]);
    let request = get(&server_url(&server));
    let response = run(&default_handler(), &request, &options).unwrap();
    let response = as_response(&response).unwrap();
    assert_eq!(factory.response_calls(), [(200, "OK".to_owned())]);
    assert!(factory.made_stream(&response.get_body()));
    assert_eq!(response.get_status_code(), 200);
    assert_eq!(response.get_header_line(b"Foo"), "Bar");
    assert_eq!(response.get_body().to_php_string().unwrap(), "hi there");
    assert!(factory.stream_resource_calls() >= 1);
}

#[test]
fn test_rejects_native_php_unserialization() {
    assert_never_unserialized(CurlHandler::CLASS);
}
