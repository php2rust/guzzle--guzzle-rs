//! The tests of RedirectMiddlewareTest.php on `uri_factory`,
//! `stream_factory` and request bodies that cannot be rewound.
//!
//! Upstream: guzzlehttp/guzzle tests/RedirectMiddlewareTest.php

use std::sync::{Arc, Mutex};

use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::utils::{StreamSource, stream_for};
use guzzle_psr7::{Request, Response, Uri};
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Thrown, Value};
use php2rs_guzzle_guzzle::exception::{BAD_RESPONSE_EXCEPTION, RESPONSE_EXCEPTION, instance_of};
use php2rs_guzzle_guzzle::handler::MockHandler;
use php2rs_guzzle_guzzle::php::{as_request, as_uri, request_value, to_thrown, uri_value};
use php2rs_guzzle_guzzle::redirect_middleware::RedirectMiddleware;
use php2rs_guzzle_guzzle::{Client, HandlerStack};
use psr_http_message::{
    MessageInterface as _, RequestInterface as _, ResponseInterface as _, Stream, Uri as PsrUri,
};
use rstest::rstest;
use symfony_deprecation_contracts::{Deprecation, with_handler};

use super::{allow, follow, last_request, max, redirect};
use crate::factories::{FACTORY_URI, FnFactory, SpyFactory, uri_class};
use crate::foreign_uri::ForeignUri;
use crate::support::{
    Calls, arr, expect_thrown, get, list, mock, new_request, new_response, req, res, same_object,
    same_request, status, throwable, thrown_message, transfer_exception, uri_of,
};

/// `$mock->getLastRequest()->getUri() instanceof RedirectTestUri`.
#[track_caller]
fn has_factory_uri(mock: &MockHandler) -> bool {
    let request = last_request(mock);
    uri_class(&as_request(&request).unwrap().get_uri()) == Some(FACTORY_URI)
}

/// The last request has a URI of the factory class: `uri`.
#[track_caller]
fn assert_factory_uri(mock: &MockHandler, uri: &str) {
    assert!(has_factory_uri(mock));
    assert_eq!(uri_of(&last_request(mock)), uri);
}

/// A redirect to `location` with the factory: the mock handler and the
/// calls of the factory.
#[track_caller]
fn follow_with_factory(uri: &str, location: &str) -> (Arc<MockHandler>, Vec<String>) {
    let factory = SpyFactory::new();
    let mut options = allow([max(2)]);
    options.insert("uri_factory", factory.value());
    let (mock, response) = follow(&[redirect(302, location), res(200)], req(uri), options);
    response.unwrap();
    (mock, factory.uri_calls())
}

#[test]
fn test_absolute_redirect_uses_configured_uri_factory() {
    let (mock, calls) = follow_with_factory("http://example.com", "http://test.com/foo");
    assert_eq!(calls, ["http://test.com/foo"]);
    assert_factory_uri(&mock, "http://test.com/foo");
}

#[test]
fn test_protocol_relative_redirect_uses_configured_uri_factory() {
    let (mock, calls) = follow_with_factory("http://example.com/base?a=b", "//test.com/foo");
    assert_eq!(calls, ["//test.com/foo"]);
    assert_factory_uri(&mock, "http://test.com/foo");
}

#[test]
fn test_relative_redirect_uses_configured_uri_factory() {
    let (mock, calls) = follow_with_factory("http://example.com?a=b", "/foo");
    assert_eq!(calls, ["/foo", "http://example.com/foo"]);
    assert_factory_uri(&mock, "http://example.com/foo");
}

/// `new class implements UriFactoryInterface` that always makes `uri`.
fn foreign_uri_factory(uri: ForeignUri) -> Value {
    FnFactory::value("UriFactoryInterface", move |_| {
        Ok(uri_value(Arc::new(uri.clone())))
    })
}

#[rstest]
#[case::default_uri_factory(Value::Null)]
#[case::uri_factory_of_another_implementation(foreign_uri_factory(ForeignUri {
    string: PhpString::from("http://www.tést.com/whatever"),
    scheme: PhpString::from("http"),
    host: PhpString::from("www.tést.com"),
    path: PhpString::from("/whatever"),
    port: None,
}))]
fn test_location_with_non_ascii_host_does_not_raise_deprecations(#[case] uri_factory: Value) {
    let deprecations = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&deprecations);
    let mut options = allow([max(2)]);
    options.insert("uri_factory", uri_factory);
    let queue = [redirect(302, "http://www.tést.com/whatever"), res(200)];

    let (mock, response) = with_handler(
        move |deprecation: &Deprecation| seen.lock().unwrap().push(format!("{deprecation:?}")),
        || follow(&queue, req("http://example.com"), options),
    );
    response.unwrap();

    let request = last_request(&mock);
    let host = as_request(&request).unwrap().get_uri().get_host();
    assert_eq!(host, "www.tést.com");
    assert_eq!(*deprecations.lock().unwrap(), [""; 0]);
}

/// `$client->send(new Request('GET', 'http://example.com'), $options)`
/// with a redirect to `http://test.com/foo` and the factory of the client.
#[track_caller]
fn send_with_client(factory: &Arc<SpyFactory>, options: PhpArray) -> Arc<MockHandler> {
    let mock = mock(&[redirect(302, "http://test.com/foo"), res(200)]);
    let stack = HandlerStack::create(Some(Value::Object(Arc::clone(&mock) as _))).unwrap();
    let config = [
        ("handler", Value::Object(stack)),
        ("uri_factory", factory.value()),
    ];
    let client = Client::new(arr(config)).unwrap();
    client.send(&get("http://example.com"), options).unwrap();
    mock
}

#[test]
fn test_send_uses_client_uri_factory_for_redirects() {
    let factory = SpyFactory::new();
    let mock = send_with_client(&factory, PhpArray::new());
    assert_eq!(factory.uri_calls(), ["http://test.com/foo"]);
    assert_factory_uri(&mock, "http://test.com/foo");
}

#[test]
fn test_per_request_uri_factory_overrides_client_uri_factory_for_redirects() {
    let [of_client, of_request] = [SpyFactory::new(), SpyFactory::new()];
    let mock = send_with_client(&of_client, arr([("uri_factory", of_request.value())]));
    assert_eq!(of_client.uri_calls(), [""; 0]);
    assert_eq!(of_request.uri_calls(), ["http://test.com/foo"]);
    assert_factory_uri(&mock, "http://test.com/foo");
}

#[test]
fn test_null_per_request_uri_factory_falls_back_for_redirects() {
    let factory = SpyFactory::new();
    let mock = send_with_client(&factory, arr([("uri_factory", Value::Null)]));
    assert_eq!(factory.uri_calls(), [""; 0]);
    assert!(!has_factory_uri(&mock));
    assert_eq!(uri_of(&last_request(&mock)), "http://test.com/foo");
}

#[test]
fn test_on_redirect_receives_uri_from_configured_factory() {
    let called = Calls::new();
    let on_redirect = called.returning(Value::Null);
    send_with_client(&SpyFactory::new(), allow([("on_redirect", on_redirect)]));

    assert_eq!(called.count(), 1);
    let [request, response, uri] = &called.all()[0][..] else {
        panic!("three arguments");
    };
    assert_eq!(status(response), 302);
    assert_eq!(as_request(request).unwrap().get_method(), "GET");
    let uri = as_uri(uri).unwrap();
    assert_eq!(uri_class(uri), Some(FACTORY_URI));
    assert_eq!(uri.to_php_string(), "http://test.com/foo");
}

/// `new RedirectTestUri('http://example.com?a=b')` in a request.
fn request_with_test_uri() -> Request {
    let uri = Uri::subclass(FACTORY_URI, b"http://example.com?a=b").unwrap();
    Request::new(b"GET", uri as PsrUri, &PhpArray::new(), None, b"1.1").unwrap()
}

/// The port has one class of requests, so only the class of the URI is
/// compared.
#[test]
fn test_relative_redirect_preserves_custom_request_and_uri_implementations() {
    let queue = [redirect(302, "/foo"), res(200)];
    let request = request_value(request_with_test_uri());
    let (mock, response) = follow(&queue, request, allow([max(2)]));
    assert_eq!(status(&response.unwrap()), 200);
    assert_factory_uri(&mock, "http://example.com/foo");
}

#[test]
fn test_send_preserves_custom_uri_implementation_for_relative_redirects_with_default_uri_factory() {
    let mock = mock(&[redirect(302, "/foo"), res(200)]);
    let stack = HandlerStack::create(Some(Value::Object(Arc::clone(&mock) as _))).unwrap();
    let client = Client::new(arr([("handler", Value::Object(stack))])).unwrap();
    client
        .send(&request_with_test_uri(), PhpArray::new())
        .unwrap();
    assert_factory_uri(&mock, "http://example.com/foo");
}

#[rstest]
#[case::content_length("Content-Length", "7")]
#[case::transfer_encoding("Transfer-Encoding", "chunked")]
fn test_redirect_body_reset_uses_configured_stream_factory(
    #[case] header_name: &str,
    #[case] header_value: &str,
) {
    let redirect_middleware = RedirectMiddleware::new(Calls::new().returning(Value::Null));
    let factory = SpyFactory::new();
    let request = new_request(
        "POST",
        "http://example.com/",
        &[(header_name, header_value)],
        Some("payload".into()),
    );
    let mut options = allow([
        ("protocols", list(&["http", "https"])),
        ("strict", Value::Bool(false)),
        ("referer", Value::Bool(false)),
    ]);
    options.insert("stream_factory", factory.value());
    let location = [("Location", "http://example.com/redirected")];
    let response: Response = new_response(302, &location, "");

    let modified = redirect_middleware
        .modify_request(&request, &options, &response)
        .unwrap();

    assert_eq!(modified.get_method(), "GET");
    assert!(factory.made_stream(&modified.get_body()));
    assert_eq!(modified.get_body().to_php_string().unwrap(), "");
    assert!(!modified.has_header(b"Content-Length"));
    assert!(!modified.has_header(b"Transfer-Encoding"));
    assert_eq!(factory.stream_calls(), [""]);
}

/// A redirect of a request whose body cannot be rewound fails.
#[track_caller]
fn assert_body_rewind_failure(method: &str, code: i64) {
    let previous = throwable("RuntimeException", "cannot rewind");
    let thrown = previous.clone();
    let data = stream_for("data".into(), &PhpArray::new()).unwrap();
    let body: Stream = FnStream::decorate(
        &data,
        FnMethods::new()
            .tell(|| Ok(4))
            .rewind(move || Err(to_thrown(&thrown))),
    );
    let body = Some(StreamSource::Stream(body));
    let request = new_request(method, "http://example.com", &[], body);
    let queue = [redirect(code, "http://example.com/redirected")];

    let (_, result) = follow(&queue, request_value(request.clone()), allow([max(2)]));
    let e = expect_thrown(result, RESPONSE_EXCEPTION, "");
    assert!(!instance_of(&e, BAD_RESPONSE_EXCEPTION));
    let exception = transfer_exception(&e);
    assert!(same_request(&request, exception.get_request()));
    assert_eq!(exception.get_response().unwrap().get_status_code(), code);
    assert_eq!(
        thrown_message(&e),
        "Redirect failed because the request body could not be rewound"
    );
    assert!(same_object(&previous, exception.get_previous()));
}

#[test]
fn test_preserved_query_redirect_body_rewind_failure_throws_response_exception() {
    assert_body_rewind_failure("QUERY", 302);
}

#[test]
fn test_redirect_request_body_rewind_failure_throws_response_exception() {
    assert_body_rewind_failure("POST", 307);
}

/// The `BadResponseException` of a redirect to `location` with this
/// factory: its message and the one of the `InvalidArgumentException`
/// before it.
#[track_caller]
fn bad_redirect(location: &str, uri_factory: Value) -> [PhpString; 2] {
    let mut options = allow([max(2)]);
    options.insert("uri_factory", uri_factory);
    let queue = [redirect(302, location)];
    let (_, result) = follow(&queue, req("http://example.com"), options);
    let e = expect_thrown(result, BAD_RESPONSE_EXCEPTION, "");
    let exception = transfer_exception(&e);
    assert_eq!(exception.get_response().unwrap().get_status_code(), 302);
    let previous = exception.get_previous().unwrap();
    assert!(instance_of(previous, "InvalidArgumentException"));
    [&e, previous].map(|e| to_thrown(e).message)
}

#[test]
fn test_wraps_hosts_rejected_by_psr7_for_redirects() {
    let factory = foreign_uri_factory(ForeignUri {
        string: PhpString::from("http://bad host.example"),
        scheme: PhpString::from("http"),
        host: PhpString::from("bad host.example"),
        ..ForeignUri::default()
    });
    let location = "http://user:password@bad host.example/path?token=secret#private";
    let [message, previous] = bad_redirect(location, factory);
    assert_eq!(previous, "Invalid host: bad host.example");
    assert_eq!(
        message,
        "Redirect URI, http://***@bad host.example/path, is invalid."
    );
}

#[test]
fn test_wraps_uri_factory_exceptions_for_redirects() {
    let failure = PhpString::from(&b"Factory could not create \xFF URI."[..]);
    let thrown = failure.clone();
    let factory = FnFactory::value("UriFactoryInterface", move |_| {
        Err(Thrown::new("InvalidArgumentException", thrown.clone(), 0))
    });
    let [message, previous] = bad_redirect("http://test.com/\u{9B}foo", factory);
    assert_eq!(previous, failure);
    assert_eq!(
        message,
        "Redirect URI, http://test.com/\\x9Bfoo, is invalid."
    );
}
