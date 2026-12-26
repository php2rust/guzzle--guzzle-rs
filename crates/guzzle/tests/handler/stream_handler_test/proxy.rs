//! The tests of StreamHandlerTest.php on `proxy` and the proxy
//! environment variables.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use guzzle_promises::exception::Throws;
use guzzle_psr7::Request;
use php2rs_compatibility_tools::value::stream::stream_context_get_options;
use php2rs_compatibility_tools::value::url::parse_url;
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Value, base64};
use php2rs_guzzle_guzzle::exception::{CONNECT_EXCEPTION, CONNECT_TIMEOUT_EXCEPTION, instance_of};
use php2rs_guzzle_guzzle::handler::stream_handler::{apply_proxy, get_default_context};
use php2rs_guzzle_guzzle::php::{as_response, from_thrown, response_value};
use psr_http_message::{MessageInterface as _, ResponseInterface as _};
use rstest::rstest;

use super::{
    INVALID_ARGUMENT, REQUEST_EXCEPTION, basic, body, contents, context_options, default_handler,
    option, queue_res, request, run, send, url,
};
use crate::server::Server;
use crate::support::{
    Environment, arr, expect_thrown, same_request, std_class, thrown_message, transfer_exception,
    with_environments,
};

/// The proxy variables that `withProxyEnvironment()` clears.
const PROXY_NAMES: [&str; 8] = [
    "http_proxy",
    "HTTP_PROXY",
    "https_proxy",
    "HTTPS_PROXY",
    "all_proxy",
    "ALL_PROXY",
    "no_proxy",
    "NO_PROXY",
];

/// `getSendResult($opts)`: a streamed GET to the server.
fn get_send_result(server: &Server, mut options: PhpArray) -> Throws<Value> {
    let handler = default_handler();
    options.insert("stream", Value::Bool(true));
    run(&handler, &request("GET", &url(server), &[]), &options)
}

/// The `http` options of the context of a response's stream.
#[track_caller]
fn http_options(response: &Value) -> PhpArray {
    let response = as_response(response).unwrap();
    let options = stream_context_get_options(&body(response).detach().unwrap()).unwrap();
    match options.get(&Key::from("http")) {
        Some(Value::Array(http)) => http.clone(),
        other => panic!("{other:?}"),
    }
}

/// `$context['http'][$name]`.
fn http_option(context: &PhpArray, name: &str) -> Option<Value> {
    match context.get(&Key::from("http")) {
        Some(Value::Array(http)) => http.get(&Key::from(name)).cloned(),
        _ => None,
    }
}

/// `$context['http'][$name]` as a string.
#[track_caller]
fn http_string(context: &PhpArray, name: &str) -> String {
    http_option(context, name)
        .unwrap()
        .to_php_string()
        .unwrap()
        .to_string()
}

/// `applyProxy($uri, $context, $value)`.
fn try_apply_proxy(uri: &str, value: &Value) -> Throws<PhpArray> {
    let request = request("GET", uri, &[]);
    let mut context = PhpArray::new();
    apply_proxy(&request, &mut context, value)?;
    Ok(context)
}

#[test]
fn test_adds_proxy() {
    let server = queue_res();
    let result = get_send_result(&server, arr([("proxy", Value::from("127.0.0.1:8125"))]));
    let e = expect_thrown(result, CONNECT_EXCEPTION, "");
    assert!(thrown_message(&e).to_lowercase().contains("refused"));
}

#[test]
fn test_stream_open_failure_keeps_the_caller_request_instance() {
    let handler = default_handler();
    let request = request("GET", "http://127.0.0.1:8125/", &[]);

    let e = expect_thrown(
        run(&handler, &request, &PhpArray::new()),
        CONNECT_EXCEPTION,
        "",
    );
    assert!(same_request(&request, transfer_exception(&e).get_request()));
}

#[test]
fn test_classifies_collapsed_https_proxy_failure_by_message_fallback() {
    let server = Server::start();
    let handler = default_handler();

    // The HTTP wrapper normally collapses the semantic proxy error to
    // OpenFailed. Its message fallback must retain the classification.
    let options = arr([
        ("proxy", Value::from(format!("127.0.0.1:{}", server.port()))),
        ("timeout", Value::Int(5)),
    ]);
    let result = run(
        &handler,
        &request("GET", "https://example.com/", &[]),
        &options,
    );
    let e = expect_thrown(result, CONNECT_EXCEPTION, "");
    assert!(thrown_message(&e).contains("Cannot connect to HTTPS server through proxy"));
    assert!(!instance_of(&e, CONNECT_TIMEOUT_EXCEPTION));
}

#[test]
fn test_adds_proxy_by_protocol() {
    let server = queue_res();
    let url = url(&server);
    let res = get_send_result(
        &server,
        arr([(
            "proxy",
            Value::Array(arr([("http", Value::from(url.as_str()))])),
        )]),
    );
    let opts = http_options(&res.unwrap());

    let expected = parse_url(url.as_bytes()).unwrap();
    let proxy = opts
        .get(&Key::from("proxy"))
        .unwrap()
        .to_php_string()
        .unwrap();
    let actual = parse_url(proxy.as_bytes()).unwrap();
    assert_eq!(expected.host, actual.host);
    assert_eq!(expected.port, actual.port);
}

#[test]
fn test_adds_proxy_but_honors_no_proxy() {
    let server = queue_res();
    let proxy = arr([
        ("http", Value::from(url(&server))),
        ("no", Value::Array(PhpArray::list([Value::from("*")]))),
    ]);
    let res = get_send_result(&server, arr([("proxy", Value::Array(proxy))]));
    let opts = http_options(&res.unwrap());
    assert!(!opts.contains_key(&Key::from("proxy")));
}

#[test]
fn test_honors_no_proxy_without_scheme_specific_proxy() {
    let server = queue_res();
    let proxy = arr([("no", Value::Array(PhpArray::list([Value::from("*")])))]);
    let res = get_send_result(&server, arr([("proxy", Value::Array(proxy))]));
    let opts = http_options(&res.unwrap());
    assert!(!opts.contains_key(&Key::from("proxy")));
}

/// The proxies of `invalidProxyOptionProvider()`.
#[derive(Clone, Copy, Debug)]
enum InvalidProxy {
    Object,
    HttpObject,
    NoObject,
    NoListOfObject,
    OnlyNoListOfObject,
}

impl InvalidProxy {
    fn value(self) -> Value {
        let http = ("http", Value::from("http://proxy.example.com:8125"));
        let objects = || Value::Array(PhpArray::list([std_class()]));
        match self {
            Self::Object => std_class(),
            Self::HttpObject => Value::Array(arr([("http", std_class())])),
            Self::NoObject => Value::Array(arr([http, ("no", std_class())])),
            Self::NoListOfObject => Value::Array(arr([http, ("no", objects())])),
            Self::OnlyNoListOfObject => Value::Array(arr([("no", objects())])),
        }
    }
}

/// `invalidProxyOptionProvider()`.
#[rstest]
#[case(InvalidProxy::Object)]
#[case(InvalidProxy::HttpObject)]
#[case(InvalidProxy::NoObject)]
#[case(InvalidProxy::NoListOfObject)]
#[case(InvalidProxy::OnlyNoListOfObject)]
fn test_ensures_proxy_option_shape_is_valid(#[case] proxy: InvalidProxy) {
    let server = queue_res();
    let result = get_send_result(&server, arr([("proxy", proxy.value())]));
    expect_thrown(result, "InvalidArgumentException", "");
}

#[test]
fn test_adds_proxy_but_honors_string_no_proxy() {
    let server = queue_res();
    let url = url(&server);
    let host = String::from_utf8(parse_url(url.as_bytes()).unwrap().host.unwrap()).unwrap();

    let proxy = arr([
        ("http", Value::from(url.as_str())),
        ("no", Value::from(format!("example.com, {host}"))),
    ]);
    let res = get_send_result(&server, arr([("proxy", Value::Array(proxy))]));
    let opts = http_options(&res.unwrap());

    assert!(!opts.contains_key(&Key::from("proxy")));
}

const HTTPS: &str = "HTTPS proxies are not supported by the stream handler.";
const SOCKS: &str = "SOCKS proxies are not supported by the stream handler.";

/// `rejectedProxySchemeProvider()`: a proxy string, or a proxy for
/// `http` when the case name ends in `_for_http`.
#[rstest]
#[case("https://proxy.example.com:3128", false, HTTPS)]
#[case("HTTPS://proxy.example.com:3128", false, HTTPS)]
#[case("socks4://proxy.example.com:1080", false, SOCKS)]
#[case("socks4a://proxy.example.com:1080", false, SOCKS)]
#[case("socks5://proxy.example.com:1080", false, SOCKS)]
#[case("socks5h://proxy.example.com:1080", false, SOCKS)]
#[case("socks5://proxy.example.com:1080", true, SOCKS)]
#[case(
    "ftp://proxy.example.com:21",
    false,
    "The \"ftp\" proxy scheme is not supported by the stream handler."
)]
#[case(
    "ws://proxy.example.com:80",
    false,
    "The \"ws\" proxy scheme is not supported by the stream handler."
)]
#[case(
    "gopher://proxy.example.com:70",
    false,
    "The \"gopher\" proxy scheme is not supported by the stream handler."
)]
#[case(
    "socks6://proxy.example.com:1080",
    false,
    "The \"socks6\" proxy scheme is not supported by the stream handler."
)]
#[case(
    "htps://proxy.example.com:3128",
    false,
    "The \"htps\" proxy scheme is not supported by the stream handler."
)]
#[case(
    "tlsx://proxy.example.com:8125",
    false,
    "The \"tlsx\" proxy scheme is not supported by the stream handler."
)]
#[case(
    "tlsfoo://proxy.example.com:8125",
    false,
    "The \"tlsfoo\" proxy scheme is not supported by the stream handler."
)]
#[case(
    "udp://127.0.0.1:8125",
    false,
    "The \"udp\" proxy scheme is not supported by the stream handler."
)]
#[case(
    "ftp://proxy.example.com:21",
    true,
    "The \"ftp\" proxy scheme is not supported by the stream handler."
)]
fn test_rejects_unsupported_proxy_schemes(
    #[case] proxy: &str,
    #[case] for_http: bool,
    #[case] message: &str,
) {
    let value = if for_http {
        Value::Array(arr([("http", Value::from(proxy))]))
    } else {
        Value::from(proxy)
    };
    expect_thrown(
        try_apply_proxy("http://example.com", &value),
        INVALID_ARGUMENT,
        message,
    );
}

#[test]
fn test_passes_raw_transport_proxy_schemes_through() {
    for proxy in [
        "tcp://127.0.0.1:8125",
        "ssl://127.0.0.1:8125",
        "tls://127.0.0.1:8125",
    ] {
        let result = try_apply_proxy("http://example.com", &Value::from(proxy)).unwrap();

        assert_eq!(http_string(&result, "proxy"), proxy);
    }

    let proxy = "tcp://127.0.0.1:8125";
    let result = try_apply_proxy("https://example.com", &Value::from(proxy)).unwrap();

    assert_eq!(http_string(&result, "proxy"), proxy);
}

#[test]
fn test_rejects_build_unavailable_raw_transport_proxy_with_request_exception() {
    // A recognized TLS-family transport the build's stream_get_transports()
    // does not provide is build-specific, so it throws RequestException
    // rather than the InvalidArgumentException used for a scheme invalid
    // everywhere.
    let result = try_apply_proxy(
        "http://example.com",
        &Value::from("tlsv1.9://proxy.example.com:443"),
    );
    expect_thrown(
        result,
        REQUEST_EXCEPTION,
        "proxy transport is not available in this PHP build",
    );
}

/// `withProxyEnvironment($env, $test)`: the test runs in a process of its
/// own with only these proxy variables.
#[track_caller]
pub fn with_proxy_environment(test: &str, env: Environment<'_>, check: impl Fn()) {
    let name = format!("handler::stream_handler_test::{test}");
    with_environments(&name, &PROXY_NAMES, &[(env, ())], |()| check());
}

#[test]
fn test_resolves_proxy_from_environment_without_proxy_option() {
    with_proxy_environment(
        "proxy::test_resolves_proxy_from_environment_without_proxy_option",
        &[("http_proxy", "http://127.0.0.1:8125")],
        || {
            let server = queue_res();
            let handler = default_handler();
            let result = run(
                &handler,
                &request("GET", &url(&server), &[]),
                &PhpArray::new(),
            );
            let e = expect_thrown(result, CONNECT_EXCEPTION, "");
            assert!(thrown_message(&e).to_lowercase().contains("refused"));
        },
    );
}

#[test]
fn test_resolves_lowercase_http_proxy_from_environment() {
    with_proxy_environment(
        "proxy::test_resolves_lowercase_http_proxy_from_environment",
        &[("http_proxy", "http://env.example.com:8125")],
        || {
            let context = try_apply_proxy("http://example.com", &Value::Null).unwrap();

            assert_eq!(http_string(&context, "proxy"), "tcp://env.example.com:8125");
        },
    );
}

#[test]
fn test_environment_no_proxy_wildcard_disables_proxy() {
    with_proxy_environment(
        "proxy::test_environment_no_proxy_wildcard_disables_proxy",
        &[
            ("http_proxy", "http://env.example.com:8125"),
            ("NO_PROXY", "*"),
        ],
        || {
            assert!(
                try_apply_proxy("http://example.com", &Value::Null)
                    .unwrap()
                    .is_empty()
            );
        },
    );
}

#[test]
fn test_explicit_proxy_option_beats_environment_proxy() {
    with_proxy_environment(
        "proxy::test_explicit_proxy_option_beats_environment_proxy",
        &[("http_proxy", "http://env.example.com:8125")],
        || {
            let option = Value::from("http://option.example.com:8125");
            let context = try_apply_proxy("http://example.com", &option).unwrap();

            assert_eq!(
                http_string(&context, "proxy"),
                "tcp://option.example.com:8125"
            );
        },
    );
}

#[test]
fn test_rejects_environment_https_proxy() {
    with_proxy_environment(
        "proxy::test_rejects_environment_https_proxy",
        &[("https_proxy", "https://env.example.com:8125")],
        || {
            let result = try_apply_proxy("https://example.com", &Value::Null);
            expect_thrown(result, INVALID_ARGUMENT, HTTPS);
        },
    );
}

#[test]
fn test_adds_proxy_authorization_header_for_environment_proxy_credentials() {
    with_proxy_environment(
        "proxy::test_adds_proxy_authorization_header_for_environment_proxy_credentials",
        &[("http_proxy", "http://user:pass@env.example.com:8125")],
        || {
            let context = try_apply_proxy("http://example.com", &Value::Null).unwrap();

            assert_eq!(http_string(&context, "proxy"), "tcp://env.example.com:8125");
            let expected = format!(
                "Proxy-Authorization: Basic {}",
                base64::encode(b"user:pass")
            );
            assert!(http_string(&context, "header").contains(&expected));
        },
    );
}

/// `buildContextWithProxy($request, $proxyValue)`: the context as `send()`
/// builds it, `getDefaultContext()` first, then `applyProxy()`.
fn build_context_with_proxy(request: &Request, proxy_value: &Value) -> Throws<PhpArray> {
    let body = request.get_body().to_php_string().map_err(from_thrown)?;
    let mut context = get_default_context(request, body.as_bytes())?;
    apply_proxy(request, &mut context, proxy_value)?;
    Ok(context)
}

#[test]
fn test_places_proxy_url_credentials_before_request_headers() {
    let request = request(
        "GET",
        "https://example.com",
        &[("Cookie", "pref=proxy-authorization:1")],
    );
    let proxy = Value::from("http://user:pass@proxy.example.com:8125");
    let context = build_context_with_proxy(&request, &proxy).unwrap();

    let header = http_string(&context, "header");
    let expected = format!(
        "Proxy-Authorization: Basic {}\r\n",
        base64::encode(b"user:pass")
    );
    assert!(header.starts_with(&expected), "{header}");
    assert!(header.contains("Cookie: pref=proxy-authorization:1"));
}

/// `malformedProxyUrlProvider()`.
#[rstest]
#[case::space_in_host("http://exa mple.com:3128")]
#[case::scheme_less_port_out_of_range("127.0.0.1:99999999")]
#[case::credentials_and_long_port("user:pass@127.0.0.1:000008125")]
#[case::long_port("127.0.0.1:008125")]
#[case::leading_space_before_the_scheme(" https://proxy.example.com:3128")]
#[case::leading_non_breaking_space("\u{00A0}https://proxy.example.com:3128")]
#[case::single_colon_socks5("socks5:127.0.0.1:1080")]
#[case::single_colon_http("http:127.0.0.1:8125")]
#[case::protocol_relative("//proxy.example.com:8125")]
fn test_rejects_malformed_proxy_url(#[case] proxy: &str) {
    let result = try_apply_proxy("http://example.com", &Value::from(proxy));
    expect_thrown(result, INVALID_ARGUMENT, "Invalid proxy URL");
}

#[test]
fn test_uses_proxy() {
    let server = queue_res();
    let handler = default_handler();
    let request = Request::new(
        b"GET",
        "http://www.example.com",
        &PhpArray::new(),
        None,
        b"1.0",
    )
    .unwrap();
    let response = send(
        &handler,
        &request,
        &arr([("proxy", Value::from(url(&server)))]),
    );
    assert_eq!(response.get_status_code(), 200);
    assert_eq!(response.get_reason_phrase(), "OK");
    assert_eq!(response.get_header_line(b"Foo"), "Bar");
    assert_eq!(response.get_header_line(b"Content-Length"), "8");
    assert_eq!(contents(&response), "hi there");
}

const PROXY_AUTHORIZATION: &str = "Basic dXNlcm5hbWU6cGFzc3dvcmQ=";
const PROXY_AUTHORIZATION_UNSUPPORTED: &str = "Proxy-Authorization request headers are not supported through the stream handler; configure credentials in the proxy URI or use a cURL handler.";

#[test]
fn test_direct_stream_context_omits_proxy_authorization_header() {
    with_proxy_environment(
        "proxy::test_direct_stream_context_omits_proxy_authorization_header",
        &[],
        || {
            let request = request(
                "GET",
                "http://example.com",
                &[("Proxy-Authorization", PROXY_AUTHORIZATION), ("Foo", "Bar")],
            );
            let context = build_context_with_proxy(&request, &Value::from("")).unwrap();

            assert!(http_option(&context, "proxy").is_none());
            let header = http_string(&context, "header");
            assert!(!header.contains("Proxy-Authorization"));
            assert!(header.contains("Foo: Bar"));
        },
    );
}

#[test]
fn test_option_bypassed_stream_context_omits_proxy_authorization_header() {
    let request = request(
        "GET",
        "http://example.com",
        &[("Proxy-Authorization", PROXY_AUTHORIZATION)],
    );
    let proxy = arr([
        ("http", Value::from("http://proxy.example.com:8125")),
        (
            "no",
            Value::Array(PhpArray::list([Value::from("example.com")])),
        ),
    ]);
    let context = build_context_with_proxy(&request, &Value::Array(proxy)).unwrap();

    assert!(http_option(&context, "proxy").is_none());
    assert!(!http_string(&context, "header").contains("Proxy-Authorization"));
}

#[test]
fn test_environment_no_proxy_stream_context_omits_proxy_authorization_header() {
    with_proxy_environment(
        "proxy::test_environment_no_proxy_stream_context_omits_proxy_authorization_header",
        &[
            ("http_proxy", "http://env.example.com:8125"),
            ("NO_PROXY", "example.com"),
        ],
        || {
            let request = request(
                "GET",
                "http://example.com",
                &[("Proxy-Authorization", PROXY_AUTHORIZATION)],
            );
            let context = build_context_with_proxy(&request, &Value::Null).unwrap();

            assert!(http_option(&context, "proxy").is_none());
            assert!(!http_string(&context, "header").contains("Proxy-Authorization"));
        },
    );
}

#[test]
fn test_rejects_proxy_authorization_header_when_stream_proxy_is_selected() {
    let request = request(
        "GET",
        "http://example.com",
        &[("Proxy-Authorization", PROXY_AUTHORIZATION)],
    );
    let result = build_context_with_proxy(&request, &Value::from("http://proxy.example.com:8125"));
    expect_thrown(
        result,
        "InvalidArgumentException",
        PROXY_AUTHORIZATION_UNSUPPORTED,
    );
}

#[test]
fn test_rejects_empty_proxy_authorization_header_when_stream_proxy_is_selected() {
    let request = request("GET", "http://example.com", &[("Proxy-Authorization", "")]);
    let proxy = Value::from("http://user:pass@proxy.example.com:8125");
    let result = build_context_with_proxy(&request, &proxy);
    expect_thrown(
        result,
        "InvalidArgumentException",
        PROXY_AUTHORIZATION_UNSUPPORTED,
    );
}

/// `unsupportedStreamProxySchemePrecedenceProvider()`.
#[rstest]
#[case("socks5://proxy.example.com:1080", SOCKS)]
#[case("https://proxy.example.com:3128", HTTPS)]
fn test_unsupported_stream_proxy_scheme_rejection_precedes_proxy_authorization_rejection(
    #[case] proxy: &str,
    #[case] message: &str,
) {
    let request = request(
        "GET",
        "http://example.com",
        &[("Proxy-Authorization", PROXY_AUTHORIZATION)],
    );
    let result = build_context_with_proxy(&request, &Value::from(proxy));
    expect_thrown(result, INVALID_ARGUMENT, message);
}

#[test]
fn test_direct_stream_request_does_not_send_proxy_authorization_to_origin() {
    with_proxy_environment(
        "proxy::test_direct_stream_request_does_not_send_proxy_authorization_to_origin",
        &[],
        || {
            let server = queue_res();
            let handler = default_handler();
            let request = request(
                "GET",
                &url(&server),
                &[("Proxy-Authorization", PROXY_AUTHORIZATION)],
            );
            let response = send(&handler, &request, &arr([("proxy", Value::from(""))]));

            assert_eq!(response.get_status_code(), 200);
            assert!(!server.received()[0].has_header(b"Proxy-Authorization"));
        },
    );
}

/// `proxiedUriCredentialsProvider()`.
#[rstest]
#[case::authorization_header(&[("Authorization", "Bearer token")], "user:pass", "Bearer token".to_owned())]
#[case::empty_authorization_header(&[("Authorization", "")], "user:pass", String::new())]
#[case::no_authorization_header(&[], "user:pass", basic("user:pass"))]
#[case::user_only(&[], "user", basic("user:"))]
#[case::plus_sign_and_percent_encoded_colon(&[], "us+er:pa%3Ass", basic("us+er:pa:ss"))]
fn test_proxied_stream_request_sends_uri_credentials_only_without_authorization_header(
    #[case] headers: &[(&str, &str)],
    #[case] user_info: &str,
    #[case] authorization: String,
) {
    let server = queue_res();
    let handler = default_handler();
    let request = request(
        "GET",
        &format!("http://{user_info}@www.example.com/"),
        headers,
    );
    let proxy = format!("http://proxyuser:proxypass@127.0.0.1:{}", server.port());
    let options = arr([("proxy", Value::from(proxy)), ("stream", Value::Bool(true))]);
    let response = send(&handler, &request, &options);

    let metadata = body(&response).get_metadata(Some(b"uri"));
    assert_eq!(metadata.to_php_string().unwrap(), "http://www.example.com/");
    let received = server.received()[0].get_header(b"Authorization");
    assert_eq!(received, [PhpString::from(authorization)]);
    // The test server keeps only the first one.
    let context = context_options(&response_value(response), "http");
    let header = option(&context, "header");
    let header = header.to_php_string().unwrap().to_string();
    assert_eq!(header.matches("\r\nAuthorization:").count(), 1);
}

/// `selectedStreamProxyAuthorizationProvider()`.
#[rstest]
#[case::non_empty(PROXY_AUTHORIZATION)]
#[case::empty("")]
fn test_selected_stream_proxy_rejects_proxy_authorization_before_stream_creation(
    #[case] header_value: &str,
) {
    let server = Server::start();
    let handler = default_handler();

    let request = request(
        "GET",
        "http://www.example.com",
        &[("Proxy-Authorization", header_value)],
    );
    let result = run(
        &handler,
        &request,
        &arr([("proxy", Value::from(url(&server)))]),
    );
    let e = expect_thrown(result, "InvalidArgumentException", "");
    assert_eq!(thrown_message(&e), PROXY_AUTHORIZATION_UNSUPPORTED);

    assert!(server.received().is_empty());
}
