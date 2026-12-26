//! Upstream: guzzlehttp/guzzle tests/RedirectMiddlewareTest.php

mod factories;

use std::sync::Arc;

use guzzle_promises::exception::Throws;
use guzzle_psr7::no_seek_stream::NoSeekStream;
use guzzle_psr7::utils::{StreamSource, stream_for};
use php2rs_compatibility_tools::value::object::StdClass;
use php2rs_compatibility_tools::value::{Key, PhpArray, Value};
use php2rs_guzzle_guzzle::exception::{
    BAD_RESPONSE_EXCEPTION, INVALID_ARGUMENT_EXCEPTION, TOO_MANY_REDIRECTS_EXCEPTION, instance_of,
};
use php2rs_guzzle_guzzle::handler::MockHandler;
use php2rs_guzzle_guzzle::php::{as_request, as_response, as_uri, callable, request_value};
use php2rs_guzzle_guzzle::redirect_middleware::{
    HISTORY_HEADER, RedirectMiddleware, STATUS_HISTORY_HEADER,
};
use php2rs_guzzle_guzzle::{Client, HandlerStack, middleware};
use psr_http_message::{MessageInterface, RequestInterface};
use rstest::rstest;

use crate::support::{
    Calls, arr, expect_thrown, get, header_line, list, mock, new_request, new_response, req, res,
    res_with, response, send, stack_of, status, thrown_message, transfer_exception, uri_of,
};

/// `CURLOPT_HTTPAUTH` and `CURLOPT_USERPWD`.
const CURL_AUTH_OPTIONS: [i64; 2] = [107, 10_005];
/// `CURLAUTH_NTLM`.
const CURLAUTH_NTLM: i64 = 8;

/// `new Response($status, ['Location' => $location])`.
fn redirect(status: i64, location: &str) -> Value {
    res_with(status, &[("Location", location)], "")
}

/// The options with `allow_redirects` set to these settings.
fn allow<const N: usize>(settings: [(&str, Value); N]) -> PhpArray {
    arr([("allow_redirects", Value::Array(arr(settings)))])
}

const fn max(max: i64) -> (&'static str, Value) {
    ("max", Value::Int(max))
}

/// Sends the request through a stack with `redirect()` only: the mock
/// handler, and the response or what was thrown.
fn follow(queue: &[Value], request: Value, options: PhpArray) -> (Arc<MockHandler>, Throws<Value>) {
    let mock = mock(queue);
    let stack = stack_of(
        Value::Object(Arc::clone(&mock) as _),
        &[middleware::redirect()],
    );
    let handler = stack.resolve().unwrap();
    let result = send(&handler, request, options).and_then(|promise| promise.wait(true));
    (mock, result)
}

fn last_request(mock: &MockHandler) -> Value {
    mock.get_last_request().unwrap()
}

/// `$client->get($uri, $options)` with the default middleware, and a
/// closure that checks the redirected request and its options.
fn client_get(
    uri: &str,
    location: &str,
    options: PhpArray,
    check: impl Fn(&Value, &PhpArray) + Send + Sync + 'static,
) {
    let checked = Calls::new();
    let second = checked.closure(move |arguments| {
        let Value::Array(options) = &arguments[1] else {
            panic!("no options");
        };
        check(&arguments[0], options);
        Ok(res(200))
    });
    let handler = mock(&[redirect(302, location), second]);
    let stack = HandlerStack::create(Some(Value::Object(handler))).unwrap();
    let client = Client::new(arr([("handler", Value::Object(stack))])).unwrap();
    client.request(b"GET", &Value::from(uri), options).unwrap();
    assert_eq!(checked.count(), 1);
}

/// `new RedirectMiddleware(static function (): void {})`.
fn middleware_of_nothing() -> RedirectMiddleware {
    RedirectMiddleware::new(callable(|_| Ok(Value::Null)))
}

/// The options of the tests that call `modifyRequest()`.
fn modify_options(protocols: Value) -> PhpArray {
    allow([
        ("protocols", protocols),
        ("strict", Value::Bool(false)),
        ("referer", Value::Bool(false)),
    ])
}

#[test]
fn test_ignores_non_redirects() {
    let (_, response) = follow(&[res(200)], req("http://example.com"), PhpArray::new());
    assert_eq!(status(&response.unwrap()), 200);
}

#[test]
fn test_ignores_when_no_location() {
    let (_, response) = follow(&[res(301)], req("http://example.com"), allow([max(3)]));
    assert_eq!(status(&response.unwrap()), 301);
}

#[test]
fn test_redirects_with_absolute_uri() {
    let queue = [redirect(302, "http://test.com"), res(200)];
    let (mock, response) = follow(&queue, req("http://example.com?a=b"), allow([max(2)]));
    assert_eq!(status(&response.unwrap()), 200);
    assert_eq!(uri_of(&last_request(&mock)), "http://test.com");
}

#[test]
fn test_redirect_rejects_invalid_idn_conversion_option() {
    let mut options = allow([max(2)]);
    options.insert("idn_conversion", Value::from("0"));
    let queue = [redirect(302, "http://www.tést.com/whatever"), res(200)];
    let (_, result) = follow(&queue, req("http://example.com"), options);
    expect_thrown(
        result,
        INVALID_ARGUMENT_EXCEPTION,
        "idn_conversion must be true, false, null, or an integer IDNA_* bitmask",
    );
}

#[test]
fn test_redirects_with_relative_uri() {
    let queue = [redirect(302, "/foo"), res(200)];
    let (mock, response) = follow(&queue, req("http://example.com?a=b"), allow([max(2)]));
    assert_eq!(status(&response.unwrap()), 200);
    assert_eq!(uri_of(&last_request(&mock)), "http://example.com/foo");
}

#[test]
fn test_invalid_stream_factory_option_for_redirect_body_reset_is_rejected() {
    let mut options = modify_options(list(&["http", "https"]));
    options.insert("stream_factory", StdClass::object(PhpArray::new()));
    let request = new_request("POST", "http://example.com/", &[], Some("payload".into()));
    let response = new_response(302, &[("Location", "http://example.com/redirected")], "");
    expect_thrown(
        middleware_of_nothing().modify_request(&request, &options, &response),
        INVALID_ARGUMENT_EXCEPTION,
        "stream_factory must be an instance of Psr\\Http\\Message\\StreamFactoryInterface",
    );
}

#[test]
fn test_redirect_protocol_matching_is_strict() {
    let options = modify_options(Value::Array(PhpArray::list([Value::Bool(true)])));
    let response = new_response(302, &[("Location", "http://example.com/redirected")], "");
    expect_thrown(
        middleware_of_nothing().modify_request(&get("http://example.com/"), &options, &response),
        BAD_RESPONSE_EXCEPTION,
        "does not use one of the allowed redirect protocols",
    );
}

#[test]
fn test_non_seekable_body_is_not_rewound_when_redirect_discards_body() {
    let body = NoSeekStream::new(stream_for("a=b".into(), &PhpArray::new()).unwrap());
    let body: psr_http_message::Stream = body;
    body.get_contents().unwrap();
    let request = new_request(
        "POST",
        "http://example.com",
        &[],
        Some(StreamSource::Stream(body)),
    );
    let queue = [redirect(303, "http://example.com/foo"), res(200)];
    let (mock, response) = follow(&queue, request_value(request), allow([max(2)]));
    assert_eq!(status(&response.unwrap()), 200);
    assert_bodiless_get(&last_request(&mock));
}

/// The redirected request is a GET without a body.
#[track_caller]
fn assert_bodiless_get(request: &Value) {
    let request = as_request(request).unwrap();
    assert_eq!(request.get_method().as_bytes(), b"GET");
    assert_eq!(request.get_body().to_php_string().unwrap().as_bytes(), b"");
}

#[test]
fn test_limits_to_max_redirects() {
    let queue = [301, 302, 303, 307].map(|status| redirect(status, "http://test.com"));
    let (_, result) = follow(&queue, req("http://example.com"), allow([max(3)]));
    expect_thrown(
        result,
        TOO_MANY_REDIRECTS_EXCEPTION,
        "Will not follow more than 3 redirects",
    );
}

#[rstest]
#[case::status_300(300)]
#[case::status_304(304)]
#[case::status_305(305)]
#[case::status_306(306)]
fn test_does_not_follow_non_redirect_status_with_location(#[case] status_code: i64) {
    let calls = Calls::new();
    let options = allow([
        max(2),
        ("track_redirects", Value::Bool(true)),
        ("on_redirect", calls.returning(Value::Null)),
    ]);
    let queue = [redirect(status_code, "http://example.com/next")];
    let (_, response) = follow(&queue, req("http://example.com"), options);
    let response = response.unwrap();
    assert_eq!(status(&response), status_code);
    assert_eq!(calls.count(), 0);
    let history = as_response(&response)
        .unwrap()
        .get_header(HISTORY_HEADER.as_bytes());
    assert_eq!(history.len(), 0);
}

#[rstest]
#[case::status_301(301)]
#[case::status_302(302)]
#[case::status_303(303)]
#[case::status_307(307)]
#[case::status_308(308)]
fn test_follows_redirect_status_with_location(#[case] status_code: i64) {
    let queue = [redirect(status_code, "http://example.com/next"), res(200)];
    let (mock, response) = follow(&queue, req("http://example.com"), allow([max(2)]));
    assert_eq!(status(&response.unwrap()), 200);
    assert_eq!(uri_of(&last_request(&mock)), "http://example.com/next");
}

#[test]
fn test_too_many_redirects_exception_has_response() {
    let queue = [301, 302].map(|status| redirect(status, "http://test.com"));
    let (_, result) = follow(&queue, req("http://example.com"), allow([max(1)]));
    let e = expect_thrown(result, TOO_MANY_REDIRECTS_EXCEPTION, "");
    let response = transfer_exception(&e).get_response().unwrap();
    assert_eq!(
        psr_http_message::ResponseInterface::get_status_code(response),
        302
    );
}

#[test]
fn test_ensures_protocol_is_valid() {
    let location = "ftp://user:password@test.com/path?token=secret#private";
    let queue = [redirect(301, location)];
    let (_, result) = follow(&queue, req("http://example.com"), allow([max(3)]));
    expect_thrown(
        result,
        BAD_RESPONSE_EXCEPTION,
        "Redirect URI, ftp://***@test.com/path, does not use one of the allowed redirect protocols: http, https",
    );
}

#[test]
fn test_rejects_malformed_redirect_uri() {
    let location = "http://user:password@example.com:99999/path?token=secret#private";
    let queue = [redirect(302, location)];
    let (_, result) = follow(&queue, req("http://example.com"), allow([max(3)]));
    let e = expect_thrown(result, BAD_RESPONSE_EXCEPTION, "");
    assert_eq!(
        thrown_message(&e),
        "Redirect URI, http://***@example.com:99999/path, is invalid."
    );
    let e = transfer_exception(&e);
    assert_eq!(e.get_code(), 302);
    let previous = e.get_previous().unwrap();
    assert!(instance_of(previous, "InvalidArgumentException"));
}

#[test]
fn test_rejects_invalid_uri_factory_option_for_redirects() {
    let mut options = allow([max(2)]);
    options.insert("uri_factory", StdClass::object(PhpArray::new()));
    let queue = [redirect(302, "http://test.com/foo")];
    let (_, result) = follow(&queue, req("http://example.com"), options);
    expect_thrown(
        result,
        INVALID_ARGUMENT_EXCEPTION,
        "uri_factory must be an instance of Psr\\Http\\Message\\UriFactoryInterface",
    );
}

#[test]
fn test_rejects_invalid_allow_redirects_option() {
    let options = arr([("allow_redirects", Value::from("yes"))]);
    expect_thrown(
        middleware_of_nothing().invoke(&req("http://example.com"), &options),
        INVALID_ARGUMENT_EXCEPTION,
        "allow_redirects must be true, false, or array",
    );
}

/// Follows a redirect with the `referer` setting: the new request.
fn with_referer(uri: &str, location: &str) -> Value {
    let queue = [redirect(302, location), res(200)];
    let options = allow([max(2), ("referer", Value::Bool(true))]);
    let (mock, response) = follow(&queue, req(uri), options);
    response.unwrap();
    last_request(&mock)
}

#[track_caller]
fn assert_no_referer(request: &Value) {
    assert!(!as_request(request).unwrap().has_header(b"Referer"));
}

#[test]
fn test_reduces_referer_to_origin_on_cross_origin_redirect() {
    let request = with_referer("http://example.com?a=b#secret", "http://test.com");
    assert_eq!(header_line(&request, "Referer"), "http://example.com/");
}

#[test]
fn test_reduces_referer_to_origin_and_clears_user_info_on_cross_origin_redirect() {
    let request = with_referer("http://foo:bar@example.com?a=b", "http://test.com");
    assert_eq!(header_line(&request, "Referer"), "http://example.com/");
}

#[test]
fn test_adds_full_referer_header_on_same_origin_redirect() {
    let request = with_referer(
        "http://example.com/path?a=b#secret",
        "http://example.com/other",
    );
    assert_eq!(
        header_line(&request, "Referer"),
        "http://example.com/path?a=b"
    );
}

#[test]
fn test_reduces_referer_to_origin_on_cross_port_redirect() {
    let request = with_referer(
        "http://example.com:8080/path?a=b",
        "http://example.com:9090/",
    );
    assert_eq!(header_line(&request, "Referer"), "http://example.com:8080/");
}

#[test]
fn test_does_not_add_referer_when_scheme_changes_on_upgrade() {
    assert_no_referer(&with_referer(
        "http://example.com/path?a=b",
        "https://example.com/",
    ));
}

/// Follows redirects with the `track_redirects` setting: a header of the
/// response.
fn tracked(queue: &[Value], header: &str) -> Vec<String> {
    let options = allow([("track_redirects", Value::Bool(true))]);
    let (_, response) = follow(queue, req("http://example.com?a=b"), options);
    as_response(&response.unwrap())
        .unwrap()
        .get_header(header.as_bytes())
        .iter()
        .map(ToString::to_string)
        .collect()
}

#[test]
fn test_adds_guzzle_redirect_header() {
    let history = tracked(
        &[
            redirect(302, "http://example.com"),
            redirect(302, "http://example.com/foo"),
            redirect(302, "http://example.com/bar"),
            res(200),
        ],
        HISTORY_HEADER,
    );
    assert_eq!(
        history,
        [
            "http://example.com",
            "http://example.com/foo",
            "http://example.com/bar"
        ]
    );
}

#[test]
fn test_adds_guzzle_redirect_status_header() {
    let history = tracked(
        &[
            redirect(301, "http://example.com"),
            redirect(302, "http://example.com/foo"),
            redirect(301, "http://example.com/bar"),
            redirect(302, "http://example.com/baz"),
            res(200),
        ],
        STATUS_HISTORY_HEADER,
    );
    assert_eq!(history, ["301", "302", "301", "302"]);
}

#[test]
fn test_does_not_add_referer_when_going_from_https_to_http() {
    assert_no_referer(&with_referer("https://example.com?a=b", "http://test.com"));
}

#[test]
fn test_invokes_on_redirect_for_redirects() {
    let calls = Calls::new();
    let options = allow([max(2), ("on_redirect", calls.returning(Value::Null))]);
    let queue = [redirect(302, "http://test.com"), res(200)];
    let (_, response) = follow(&queue, req("http://example.com?a=b"), options);
    response.unwrap();
    assert_eq!(calls.count(), 1);
    let request = calls.argument(0, 0);
    assert_eq!(
        as_request(&request).unwrap().get_method().as_bytes(),
        b"GET"
    );
    assert_eq!(status(&calls.argument(0, 1)), 302);
    let uri = calls.argument(0, 2);
    let uri = as_uri(&uri).unwrap().to_php_string();
    assert_eq!(uri.as_bytes(), b"http://test.com");
}

#[test]
fn test_does_not_reapply_delay_on_redirect() {
    let seen = Calls::new();
    let queue = [
        seen.returning(redirect(302, "http://test.com")),
        seen.returning(res(200)),
    ];
    let options = arr([
        ("delay", Value::Int(1)),
        ("allow_redirects", Value::Bool(true)),
    ]);
    let (_, response) = follow(&queue, req("http://example.com"), options);
    assert_eq!(status(&response.unwrap()), 200);
    assert_eq!(seen.count(), 2);
    let delay = |call| {
        let Value::Array(options) = seen.argument(call, 1) else {
            panic!("no options");
        };
        options.get(&Key::from("delay")).cloned()
    };
    assert_eq!(delay(0), Some(Value::Int(1)));
    assert_eq!(delay(1), None);
}

/// Follows a redirect with the `curl` options of NTLM authentication,
/// which must be kept or removed.
fn assert_curl_auth(uri: &str, location: &str, kept: bool) {
    let mut curl = PhpArray::new();
    let [http_auth, user_pwd] = CURL_AUTH_OPTIONS;
    curl.insert(Key::Int(http_auth), Value::Int(CURLAUTH_NTLM));
    curl.insert(Key::Int(user_pwd), Value::from("testuser:testpass"));
    let options = arr([("curl", Value::Array(curl))]);
    client_get(uri, location, options, move |_, options| {
        let Some(Value::Array(curl)) = options.get(&Key::from("curl")) else {
            panic!("no curl options");
        };
        for option in CURL_AUTH_OPTIONS {
            assert_eq!(curl.contains_key(&Key::Int(option)), kept, "{option}");
        }
    });
}

#[test]
fn test_remove_curl_authorization_options_on_redirect_cross_host() {
    assert_curl_auth("http://example.com?a=b", "http://test.com", false);
}

#[test]
fn test_remove_curl_authorization_options_on_redirect_cross_port() {
    assert_curl_auth("http://example.com?a=b", "http://example.com:81/", false);
}

#[test]
fn test_remove_curl_authorization_options_on_redirect_cross_scheme() {
    assert_curl_auth("https://example.com?a=b", "http://example.com?a=b", false);
}

#[test]
fn test_remove_curl_authorization_options_on_redirect_cross_scheme_same_port() {
    assert_curl_auth(
        "https://example.com?a=b",
        "http://example.com:80?a=b",
        false,
    );
}

#[test]
fn test_not_remove_curl_authorization_options_on_redirect() {
    assert_curl_auth("http://example.com?a=b", "http://example.com/2", true);
}

#[rstest]
#[case("http://example.com/123", "http://example.com/", false)]
#[case("http://example.com/123", "http://example.com:80/", false)]
#[case("http://example.com:80/123", "http://example.com/", false)]
#[case("http://example.com:80/123", "http://example.com:80/", false)]
#[case("http://example.com/123", "https://example.com/", true)]
#[case("http://example.com/123", "http://www.example.com/", true)]
#[case("http://example.com/123", "http://example.com:81/", true)]
#[case("http://example.com:80/123", "http://example.com:81/", true)]
#[case("https://example.com/123", "https://example.com/", false)]
#[case("https://example.com/123", "https://example.com:443/", false)]
#[case("https://example.com:443/123", "https://example.com/", false)]
#[case("https://example.com:443/123", "https://example.com:443/", false)]
#[case("https://example.com/123", "http://example.com/", true)]
#[case("https://example.com/123", "https://www.example.com/", true)]
#[case("https://example.com/123", "https://example.com:444/", true)]
#[case("https://example.com:443/123", "https://example.com:444/", true)]
fn test_auth_option_treatment_on_redirect(
    #[case] original_uri: &str,
    #[case] target_uri: &str,
    #[case] is_cross_origin: bool,
) {
    let options = arr([("auth", Value::from("custom"))]);
    client_get(original_uri, target_uri, options, move |_, options| {
        let expected = (!is_cross_origin).then(|| Value::from("custom"));
        assert_eq!(options.get(&Key::from("auth")).cloned(), expected);
    });
}

#[rstest]
#[case("http://example.com/123", "http://example.com/", false)]
#[case("http://example.com/123", "http://example.com:80/", false)]
#[case("http://example.com:80/123", "http://example.com/", false)]
#[case("http://example.com:80/123", "http://example.com:80/", false)]
#[case("http://example.com/123", "https://example.com/", true)]
#[case("http://example.com/123", "http://www.example.com/", true)]
#[case("http://example.com/123", "http://example.com:81/", true)]
#[case("http://example.com:80/123", "http://example.com:81/", true)]
#[case("https://example.com/123", "https://example.com/", false)]
#[case("https://example.com/123", "https://example.com:443/", false)]
#[case("https://example.com:443/123", "https://example.com/", false)]
#[case("https://example.com:443/123", "https://example.com:443/", false)]
#[case("https://example.com/123", "http://example.com/", true)]
#[case("https://example.com/123", "https://www.example.com/", true)]
#[case("https://example.com/123", "https://example.com:444/", true)]
#[case("https://example.com:443/123", "https://example.com:444/", true)]
fn test_headers_treatment_on_redirect(
    #[case] original_uri: &str,
    #[case] target_uri: &str,
    #[case] is_cross_origin: bool,
) {
    let options = arr([
        ("auth", list(&["testuser", "testpass"])),
        (
            "headers",
            Value::Array(arr([("Cookie", Value::from("foo=bar"))])),
        ),
    ]);
    client_get(original_uri, target_uri, options, move |request, _| {
        let request = as_request(request).unwrap();
        assert_eq!(request.has_header(b"Authorization"), !is_cross_origin);
        assert_eq!(request.has_header(b"Cookie"), !is_cross_origin);
    });
}

#[test]
fn test_not_remove_authorization_header_on_redirect() {
    let options = arr([("auth", list(&["testuser", "testpass"]))]);
    client_get(
        "http://example.com?a=b",
        "http://example.com/2",
        options,
        |request, _| {
            assert!(as_request(request).unwrap().has_header(b"Authorization"));
        },
    );
}

/// `new Request('QUERY', 'http://example.com', $headers, $body)`.
fn query(headers: &[(&str, &str)], body: &str) -> Value {
    request_value(new_request(
        "QUERY",
        "http://example.com",
        headers,
        Some(body.into()),
    ))
}

#[track_caller]
fn assert_query(request: &Value, body: &str) {
    let request = as_request(request).unwrap();
    assert_eq!(request.get_method().as_bytes(), b"QUERY");
    assert_eq!(
        request.get_body().to_php_string().unwrap().as_bytes(),
        body.as_bytes()
    );
}

#[rstest]
#[case::status_301(301)]
#[case::status_302(302)]
#[case::status_307(307)]
#[case::status_308(308)]
fn test_preserves_query_method_and_body_on_redirect(#[case] status_code: i64) {
    let body = "{\"q\":\"foo\"}";
    let request = query(
        &[
            ("Content-Length", "11"),
            ("Content-Type", "application/json"),
        ],
        body,
    );
    let queue = [redirect(status_code, "http://example.com/foo"), res(200)];
    let (mock, response) = follow(&queue, request, allow([max(2)]));
    assert_eq!(status(&response.unwrap()), 200);
    let last_request = last_request(&mock);
    assert_query(&last_request, body);
    assert_eq!(uri_of(&last_request), "http://example.com/foo");
    assert_eq!(header_line(&last_request, "Content-Length"), "11");
    assert_eq!(
        header_line(&last_request, "Content-Type"),
        "application/json"
    );
}

#[rstest]
#[case::status_301(301)]
#[case::status_302(302)]
fn test_preserves_query_method_and_body_on_strict_redirect(#[case] status_code: i64) {
    let queue = [redirect(status_code, "http://example.com/foo"), res(200)];
    let options = allow([max(2), ("strict", Value::Bool(true))]);
    let (mock, response) = follow(&queue, query(&[("Content-Length", "3")], "a=b"), options);
    assert_eq!(status(&response.unwrap()), 200);
    let last_request = last_request(&mock);
    assert_query(&last_request, "a=b");
    assert_eq!(header_line(&last_request, "Content-Length"), "3");
}

#[test]
fn test_downgrades_query_to_bodiless_get_on_see_other() {
    let request = query(&[("Content-Type", "application/json")], "{\"q\":\"foo\"}");
    let queue = [
        redirect(303, "http://example.com/stored-query/42"),
        res(200),
    ];
    let (mock, response) = follow(&queue, request, allow([max(2)]));
    assert_eq!(status(&response.unwrap()), 200);
    let last_request = last_request(&mock);
    assert_bodiless_get(&last_request);
    assert_eq!(uri_of(&last_request), "http://example.com/stored-query/42");
}

#[test]
fn test_downgrades_query_to_bodiless_get_on_see_other_with_strict_redirects() {
    let queue = [redirect(303, "http://example.com/foo"), res(200)];
    let options = allow([max(2), ("strict", Value::Bool(true))]);
    let (mock, response) = follow(&queue, query(&[], "a=b"), options);
    assert_eq!(status(&response.unwrap()), 200);
    assert_bodiless_get(&last_request(&mock));
}

#[test]
fn test_preserved_query_redirect_does_not_use_stream_factory() {
    let mut options = allow([max(2)]);
    options.insert("stream_factory", StdClass::object(PhpArray::new()));
    let queue = [redirect(302, "http://example.com/foo"), res(200)];
    let (mock, response) = follow(&queue, query(&[], "a=b"), options);
    assert_eq!(status(&response.unwrap()), 200);
    assert_query(&last_request(&mock), "a=b");
}

#[test]
fn test_query_redirect_is_not_followed_on_not_modified() {
    let calls = Calls::new();
    let options = allow([max(2), ("on_redirect", calls.returning(Value::Null))]);
    let queue = [redirect(304, "http://example.com/foo")];
    let (_, response) = follow(&queue, query(&[], "a=b"), options);
    assert_eq!(status(&response.unwrap()), 304);
    assert_eq!(calls.count(), 0);
}

#[test]
fn test_cross_origin_query_redirect_strips_credentials_but_preserves_body() {
    let checked = Calls::new();
    let second = checked.closure(|arguments| {
        assert_query(&arguments[0], "secret=query");
        let request = as_request(&arguments[0]).unwrap();
        assert!(!request.has_header(b"Authorization"));
        assert!(!request.has_header(b"Cookie"));
        let Value::Array(options) = &arguments[1] else {
            panic!("no options");
        };
        assert!(!options.contains_key(&Key::from("auth")));
        Ok(res(200))
    });
    let handler = mock(&[redirect(302, "https://other.example/search"), second]);
    let stack = HandlerStack::create(Some(Value::Object(handler))).unwrap();
    let client = Client::new(arr([("handler", Value::Object(stack))])).unwrap();
    let request = new_request(
        "QUERY",
        "https://example.com/search",
        &[("Authorization", "Bearer token"), ("Cookie", "session=abc")],
        Some("secret=query".into()),
    );
    client
        .send(&request, arr([("auth", Value::from("custom"))]))
        .unwrap();
    assert_eq!(checked.count(), 1);
}

#[rstest]
#[case::query("query")]
#[case::mixed("Query")]
#[case::alternating("QuErY")]
fn test_does_not_preserve_non_canonical_query_method_on_non_strict_redirect(#[case] method: &str) {
    let request = new_request(method, "http://example.com", &[], Some("a=b".into()));
    assert_eq!(request.get_method().as_bytes(), method.as_bytes());
    let options = modify_options(list(&["http", "https"]));
    let response = new_response(302, &[("Location", "http://example.com/foo")], "");
    let modified = middleware_of_nothing()
        .modify_request(&request, &options, &response)
        .unwrap();
    assert_bodiless_get(&request_value(modified));
}

#[rstest]
#[case("DELETE", "GET")]
#[case("GET", "GET")]
#[case("get", "GET")]
#[case("gEt", "GET")]
#[case("HEAD", "HEAD")]
#[case("head", "GET")]
#[case("Head", "GET")]
#[case("OPTIONS", "OPTIONS")]
#[case("options", "GET")]
#[case("OpTiOnS", "GET")]
#[case("PATCH", "GET")]
#[case("patch", "GET")]
#[case("POST", "GET")]
#[case("post", "GET")]
#[case("PUT", "GET")]
#[case("put", "GET")]
fn test_modify_request_follow_request_method_and_body(
    #[case] method: &str,
    #[case] expected: &str,
) {
    let request = new_request(method, "http://example.com/", &[], None);
    assert_eq!(request.get_method().as_bytes(), method.as_bytes());
    let options = allow([
        ("protocols", list(&["http", "https"])),
        ("strict", Value::Bool(false)),
        ("referer", Value::Null),
    ]);
    let modified = middleware_of_nothing()
        .modify_request(&request, &options, &response(200))
        .unwrap();
    assert_eq!(modified.get_method().as_bytes(), expected.as_bytes());
    assert_eq!(modified.get_body().get_size(), Ok(Some(0)));
}
