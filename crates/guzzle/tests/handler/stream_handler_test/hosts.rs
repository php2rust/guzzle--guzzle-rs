//! The tests of StreamHandlerTest.php on how the response is built, on
//! `protocols`, on proxy URLs and on request hosts.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use guzzle_psr7::Response;
use guzzle_psr7::utils::stream_for;
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Value, base64};
use php2rs_guzzle_guzzle::exception::{
    NETWORK_EXCEPTION_INTERFACE, TRANSFER_EXCEPTION, instance_of,
};
use php2rs_guzzle_guzzle::handler::stream_handler::{apply_proxy, parse_proxy};
use php2rs_guzzle_guzzle::php::as_response;
use php2rs_guzzle_guzzle::proxy_options::proxy_scheme;
use psr_http_message::{MessageInterface as _, ResponseInterface as _};
use rstest::rstest;

use super::{REQUEST_EXCEPTION, create_response_of, default_handler, request, run, serve, url};
use crate::server::Server;
use crate::support::{arr, expect_thrown, thrown_message};

/// `invokeStreamHandlerCreateResponse(..., Psr7\Utils::streamFor(''), $headers)->wait()`.
#[track_caller]
fn response_of(headers: &[&str]) -> Response {
    let request = request("GET", "http://example.com", &[]);
    let source = stream_for("".into(), &PhpArray::new()).unwrap();
    let response = create_response_of(&request, &PhpArray::new(), source, headers).unwrap();
    as_response(&response).unwrap().clone()
}

#[test]
fn test_response_preserves_mixed_case_duplicate_headers() {
    // Different-case duplicates are kept as separate keys by parseHeaders;
    // the response must merge them (withAddedHeader), not drop one.
    let headers = ["HTTP/1.1 200 OK", "Set-Cookie: a=1", "set-cookie: b=2"];

    let response = response_of(&headers);

    let cookies = response.get_header(b"Set-Cookie");
    assert_eq!(cookies, [PhpString::from("a=1"), PhpString::from("b=2")]);
    assert_eq!(response.get_header_line(b"Set-Cookie"), "a=1, b=2");
}

#[test]
fn test_response_applies_default_reason_phrase_for_absent_reason() {
    let ok = response_of(&["HTTP/1.1 200"]);
    assert_eq!(ok.get_reason_phrase(), "OK");

    let unknown_response = response_of(&["HTTP/1.1 599"]);
    assert_eq!(unknown_response.get_status_code(), 599);
    assert_eq!(unknown_response.get_reason_phrase(), "");
}

#[test]
fn test_response_preserves_protocol_version() {
    let response = response_of(&["HTTP/1.0 200 OK"]);

    assert_eq!(response.get_protocol_version(), "1.0");
}

#[test]
fn test_protocols_option_rejects_disallowed_stream_scheme() {
    let server = Server::start();
    let handler = default_handler();

    let options = arr([
        ("stream", Value::Bool(true)),
        (
            "protocols",
            Value::Array(PhpArray::list([Value::from("https")])),
        ),
    ]);
    let result = run(&handler, &request("GET", &url(&server), &[]), &options);
    expect_thrown(
        result,
        REQUEST_EXCEPTION,
        "not allowed by the protocols request option",
    );
}

/// `'Basic '.base64_encode($credentials)`.
fn basic(credentials: &str) -> String {
    format!("Basic {}", base64::encode(credentials.as_bytes()))
}

/// `proxyParseProvider()`.
#[rstest]
#[case::scheme_less_host("proxy.example.com:8125", "tcp://proxy.example.com:8125", None)]
#[case::scheme_less_credentials(
    "user:pass@proxy.example.com:8125",
    "tcp://proxy.example.com:8125",
    Some(basic("user:pass"))
)]
#[case::scheme_less_username_only(
    "user@proxy.example.com:8125",
    "tcp://proxy.example.com:8125",
    Some(basic("user:"))
)]
#[case::scheme_less_empty_password(
    "user:@proxy.example.com:8125",
    "tcp://proxy.example.com:8125",
    Some(basic("user:"))
)]
#[case::scheme_less_empty_userinfo("@proxy.example.com:8125", "tcp://proxy.example.com:8125", None)]
#[case::scheme_less_ipv6("[::1]:8125", "tcp://[::1]:8125", None)]
#[case::scheme_less_ipv6_credentials(
    "user:pass@[::1]:8125",
    "tcp://[::1]:8125",
    Some(basic("user:pass"))
)]
#[case::explicit_http_credentials(
    "http://user:pass@proxy.example.com:8125",
    "tcp://proxy.example.com:8125",
    Some(basic("user:pass"))
)]
#[case::uppercase_http_scheme(
    "HTTP://user:pass@proxy.example.com:8125",
    "tcp://proxy.example.com:8125",
    Some(basic("user:pass"))
)]
#[case::percent_encoded_credentials(
    "http://user%40example.org:p%40ss@proxy.example.com:8125",
    "tcp://proxy.example.com:8125",
    Some(basic("user@example.org:p@ss"))
)]
#[case::percent_encoded_colon_in_username_only(
    "http://user%3Aname@proxy.example.com:8125",
    "tcp://proxy.example.com:8125",
    Some(basic("user:name:"))
)]
#[case::percent_encoded_slash_and_percent_sign_decoded_once(
    "http://user:a%2Fb%2525@proxy.example.com:8125",
    "tcp://proxy.example.com:8125",
    Some(basic("user:a/b%25"))
)]
#[case::percent_encoded_space_and_literal_plus_sign(
    "http://user:a%20b+c@proxy.example.com:8125",
    "tcp://proxy.example.com:8125",
    Some(basic("user:a b+c"))
)]
#[case::raw_transport_unchanged(
    "ssl://proxy.example.com:8125",
    "ssl://proxy.example.com:8125",
    None
)]
#[case::scheme_less_host_without_port_defaults_to_1080(
    "proxy.example.com",
    "tcp://proxy.example.com:1080",
    None
)]
#[case::scheme_less_credentials_without_port_defaults_to_1080(
    "user:pass@proxy.example.com",
    "tcp://proxy.example.com:1080",
    Some(basic("user:pass"))
)]
#[case::explicit_http_without_port_defaults_to_1080(
    "http://proxy.example.com",
    "tcp://proxy.example.com:1080",
    None
)]
fn test_translates_proxy_for_stream_context(
    #[case] url: &str,
    #[case] proxy: &str,
    #[case] auth: Option<String>,
) {
    let scheme = proxy_scheme(url.as_bytes()).unwrap();
    let parsed = parse_proxy(url.as_bytes(), scheme.as_bytes());

    assert_eq!(parsed.proxy, proxy);
    assert_eq!(parsed.auth.map(|auth| auth.to_string()), auth);
}

/// `$context['http'][$name]`.
#[track_caller]
fn http_string(context: &PhpArray, name: &str) -> String {
    let Some(Value::Array(http)) = context.get(&Key::from("http")) else {
        panic!("{context:?}")
    };
    http.get(&Key::from(name))
        .unwrap()
        .to_php_string()
        .unwrap()
        .to_string()
}

#[test]
fn test_adds_proxy_authorization_header_for_scheme_less_credentials() {
    // `getProxyContext($proxy)`.
    let request = request("GET", "http://example.com", &[]);
    let mut context = arr([("http", Value::Array(PhpArray::new()))]);
    apply_proxy(
        &request,
        &mut context,
        &Value::from("user:pass@proxy.example.com:8125"),
    )
    .unwrap();

    assert_eq!(
        http_string(&context, "proxy"),
        "tcp://proxy.example.com:8125"
    );
    let expected = basic("user:pass");
    assert!(http_string(&context, "header").contains(&format!("Proxy-Authorization: {expected}")));
}

/// `$handler($request, [])->wait()`.
fn send_plain(request: &guzzle_psr7::Request) -> Result<Value, Value> {
    run(&default_handler(), request, &PhpArray::new())
}

#[test]
fn test_rejects_a_non_printable_ascii_uri_host_before_opening_a_stream() {
    let result = send_plain(&request("GET", "http://local\u{200B}host:1/", &[]));
    let e = expect_thrown(result, REQUEST_EXCEPTION, "");
    assert!(!instance_of(&e, NETWORK_EXCEPTION_INTERFACE));
    assert!(thrown_message(&e).contains("must contain only printable ASCII characters"));
}

#[test]
fn test_rejects_a_percent_encoded_uri_host_before_opening_a_stream() {
    let result = send_plain(&request("GET", "http://%65vil.test:1/", &[]));
    expect_thrown(
        result,
        REQUEST_EXCEPTION,
        "must not contain a percent escape",
    );
}

/// `(new Request('GET', $uri))->withHeader('Host', "e\u{200B}vil.test")`.
fn with_noncanonical_host(uri: &str) -> guzzle_psr7::Request {
    let host = PhpString::from("e\u{200B}vil.test");
    request("GET", uri, &[])
        .with_header(b"Host", host.into())
        .unwrap()
}

#[test]
fn test_rejects_a_noncanonical_host_header_before_opening_a_stream() {
    let result = send_plain(&with_noncanonical_host("http://example.com:1/"));
    expect_thrown(result, REQUEST_EXCEPTION, "The request Host header");
}

#[test]
fn test_rejects_non_http_schemes_before_a_noncanonical_host() {
    let result = send_plain(&request("GET", "file://e\u{200B}vil.test/x", &[]));
    expect_thrown(
        result,
        REQUEST_EXCEPTION,
        "The scheme 'file' is not supported.",
    );
}

#[test]
fn test_rejects_a_missing_host_before_a_noncanonical_host_header() {
    let result = send_plain(&with_noncanonical_host("http:/generate_204"));
    expect_thrown(
        result,
        REQUEST_EXCEPTION,
        "URI must include a scheme and host",
    );
}

#[test]
fn test_still_accepts_a_noncanonical_numeric_host() {
    // Numeric shorthand remains valid even where the platform resolver
    // cannot reach it, so assert only that validation did not reject it.
    let server = serve(&[super::new_response(200, &[], "")]);

    let uri = format!("http://127.1:{}/", server.port());
    let message = match send_plain(&request("GET", &uri, &[])) {
        Ok(_) => String::new(),
        Err(e) => {
            // Resolver failure and host rejection use sibling exception types.
            assert!(
                instance_of(&e, TRANSFER_EXCEPTION),
                "{}",
                thrown_message(&e)
            );
            thrown_message(&e)
        }
    };

    assert!(!message.contains("The request URI host"));
}
