//! The tests of ClientTest.php on the PSR-17 factory options.
//!
//! The requests of the port are always guzzle-psr7's `Request`. Where
//! upstream looks at the class of a request, these tests look at the calls
//! of the factory.
//!
//! Upstream: guzzlehttp/guzzle tests/ClientTest.php

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use guzzle_psr7::multipart_stream::boundary_of;
use guzzle_psr7::utils::{stream_for, stream_to_value, try_fopen};
use guzzle_psr7::{HttpFactory, Request, Uri};
use php2rs_compatibility_tools::value::object::{ArrayIterator, StringableObject};
use php2rs_compatibility_tools::value::stream::{fwrite, rewind};
use php2rs_compatibility_tools::value::{PhpArray, PhpObject, PhpString, Thrown, Value};
use php2rs_guzzle_guzzle::exception::INVALID_ARGUMENT_EXCEPTION;
use php2rs_guzzle_guzzle::handler::MockHandler;
use php2rs_guzzle_guzzle::php::{as_uri, callable, request_value, uri_value};
use php2rs_guzzle_guzzle::request_options::{
    REQUEST_FACTORY, RESPONSE_FACTORY, STREAM_FACTORY, URI_FACTORY,
};
use psr_http_message::{MessageInterface as _, RequestInterface as _};

use super::{
    client_with, get_uri, items, last, last_body, last_header, last_option, last_uri, map, s,
};
use crate::factories::{ALTERNATE_URI, FACTORY_URI, FnFactory, SpyFactory, uri_class};
use crate::foreign_uri::ForeignUri;
use crate::support::{arr, expect_thrown, new_request, same_object};

const PATH: &str = "http://example.com/path";

/// The class of the URI of the last request.
#[track_caller]
fn last_uri_class(mock: &MockHandler) -> &'static str {
    uri_class(&last(mock).get_uri()).unwrap()
}

/// A client with a `stream_factory` posts the options to [`PATH`].
fn post_with_stream_factory(
    factory: &Arc<SpyFactory>,
    options: impl IntoIterator<Item = (&'static str, Value)>,
) -> Arc<MockHandler> {
    let (client, mock) = client_with([(STREAM_FACTORY, factory.value())]);
    client.request(b"POST", &s(PATH), arr(options)).unwrap();
    mock
}

/// The body of the last request is a stream that the factory made.
#[track_caller]
fn assert_factory_body(mock: &MockHandler, factory: &SpyFactory, body: &str) {
    assert!(factory.made_stream(&last(mock).get_body()));
    assert_eq!(last_body(mock), body);
}

/// The body is not from the factory, which was not called.
#[track_caller]
fn assert_other_body(mock: &MockHandler, factory: &SpyFactory, body: &str) {
    assert!(!factory.made_stream(&last(mock).get_body()));
    assert_eq!(last_body(mock), body);
    assert_eq!(factory.stream_calls().len(), 0);
}

#[test]
fn test_client_has_default_psr17_factories() {
    let (client, _) = client_with([]);
    for (option, interface) in [
        (REQUEST_FACTORY, "RequestFactoryInterface"),
        (URI_FACTORY, "UriFactoryInterface"),
        (STREAM_FACTORY, "StreamFactoryInterface"),
        (RESPONSE_FACTORY, "ResponseFactoryInterface"),
    ] {
        let Value::Object(factory) = client.get_config(Some(option)) else {
            panic!("{option}");
        };
        assert_eq!(factory.class(), HttpFactory::CLASS);
        assert!(factory.instance_of(&format!("Psr\\Http\\Message\\{interface}")));
    }
}

#[test]
fn test_request_uses_configured_request_and_uri_factories() {
    let factory = SpyFactory::new();
    let options = [REQUEST_FACTORY, URI_FACTORY].map(|option| (option, factory.value()));
    let (client, mock) = client_with(options);
    get_uri(&client, PATH, []).unwrap();
    assert_eq!(last_uri_class(&mock), FACTORY_URI);
    assert_eq!(last_uri(&mock), PATH);
    assert_eq!(factory.uri_calls(), [PATH]);
    assert_eq!(factory.request_calls(), ["GET"]);
    let given = factory.calls("createRequest")[0][1].clone();
    assert_eq!(uri_class(as_uri(&given).unwrap()), Some(FACTORY_URI));
}

#[test]
fn test_request_preserves_method_casing_with_configured_request_factory() {
    let factory = SpyFactory::new();
    let (client, mock) = client_with([(REQUEST_FACTORY, factory.value())]);
    client.request(b"gEt", &s(PATH), PhpArray::new()).unwrap();
    assert_eq!(factory.request_calls(), ["gEt"]);
    assert_eq!(last(&mock).get_method(), "gEt");
}

#[test]
fn test_request_uses_default_protocol_version_with_configured_request_factory() {
    let factory = FnFactory::value("RequestFactoryInterface", |arguments| {
        let uri = Arc::clone(as_uri(&arguments[1]).unwrap());
        Request::new(b"GET", uri, &PhpArray::new(), None, b"2.0").map(request_value)
    });
    let (client, mock) = client_with([(REQUEST_FACTORY, factory)]);
    get_uri(&client, PATH, []).unwrap();
    assert_eq!(last(&mock).get_protocol_version(), "1.1");
}

#[test]
fn test_request_applies_headers_body_query_and_version_after_factory_creation() {
    let factory = SpyFactory::new();
    let options = [REQUEST_FACTORY, URI_FACTORY].map(|option| (option, factory.value()));
    let (client, mock) = client_with(options);
    let options = arr([
        ("headers", map("X-Test", s("1"))),
        ("body", s("payload")),
        ("query", map("a", s("b"))),
        ("version", s("2")),
    ]);
    client.request(b"POST", &s(PATH), options).unwrap();
    assert_eq!(factory.request_calls(), ["POST"]);
    assert_eq!(last_header(&mock, "X-Test"), "1");
    assert_eq!(last_body(&mock), "payload");
    assert_eq!(last(&mock).get_uri().get_query(), "a=b");
    assert_eq!(last(&mock).get_protocol_version(), "2");
}

#[test]
fn test_per_request_factories_override_client_factories() {
    let of_client = SpyFactory::new();
    let of_request = SpyFactory::with_uri_class(ALTERNATE_URI);
    let options = |factory: &Arc<SpyFactory>| {
        [REQUEST_FACTORY, URI_FACTORY].map(|option| (option, factory.value()))
    };
    let (client, mock) = client_with(options(&of_client));
    get_uri(&client, PATH, options(&of_request)).unwrap();
    assert_eq!(of_request.request_calls(), ["GET"]);
    assert_eq!(last_uri_class(&mock), ALTERNATE_URI);
    assert_eq!(of_client.request_calls().len(), 0);
    assert_eq!(of_client.uri_calls().len(), 0);
}

#[test]
fn test_null_per_request_request_factory_falls_back_to_default_factory() {
    let factory = SpyFactory::new();
    let options = [REQUEST_FACTORY, URI_FACTORY].map(|option| (option, factory.value()));
    let (client, mock) = client_with(options);
    get_uri(&client, PATH, [(REQUEST_FACTORY, Value::Null)]).unwrap();
    assert_eq!(last_uri_class(&mock), FACTORY_URI);
    assert_eq!(factory.request_calls().len(), 0);
}

#[test]
fn test_null_per_request_uri_factory_falls_back_to_default_factory() {
    let factory = SpyFactory::new();
    let options = [REQUEST_FACTORY, URI_FACTORY].map(|option| (option, factory.value()));
    let (client, mock) = client_with(options);
    get_uri(&client, PATH, [(URI_FACTORY, Value::Null)]).unwrap();
    assert_eq!(factory.request_calls(), ["GET"]);
    assert_eq!(last_uri_class(&mock), Uri::CLASS);
    assert_eq!(factory.uri_calls().len(), 0);
}

#[test]
fn test_null_per_request_uri_factory_falls_back_to_default_factory_when_resolving_client_base_uri()
{
    let factory = SpyFactory::new();
    let (client, mock) = client_with([
        ("base_uri", s("http://example.com/base/")),
        (REQUEST_FACTORY, factory.value()),
        (URI_FACTORY, factory.value()),
    ]);
    get_uri(&client, "relative", [(URI_FACTORY, Value::Null)]).unwrap();
    assert_eq!(factory.request_calls(), ["GET"]);
    assert_eq!(last_uri_class(&mock), Uri::CLASS);
    assert_eq!(last_uri(&mock), "http://example.com/base/relative");
    assert_eq!(factory.uri_calls(), ["http://example.com/base/"]);
}

#[test]
fn test_string_base_uri_uses_configured_uri_factory() {
    let factory = SpyFactory::new();
    let (client, mock) = client_with([
        ("base_uri", s("http://example.com/base/")),
        (REQUEST_FACTORY, factory.value()),
        (URI_FACTORY, factory.value()),
    ]);
    let base_uri = client.get_config(Some("base_uri"));
    assert_eq!(uri_class(as_uri(&base_uri).unwrap()), Some(FACTORY_URI));

    get_uri(&client, "relative", []).unwrap();
    assert_eq!(last_uri_class(&mock), FACTORY_URI);
    let uri = "http://example.com/base/relative";
    assert_eq!(last_uri(&mock), uri);
    let calls = ["http://example.com/base/", "relative", uri];
    assert_eq!(factory.uri_calls(), calls);
}

#[test]
fn test_per_request_uri_factory_controls_resolved_uri_with_client_base_uri_string() {
    let factory = SpyFactory::new();
    let (client, mock) = client_with([("base_uri", s("http://example.com/base/"))]);
    let options = [REQUEST_FACTORY, URI_FACTORY].map(|option| (option, factory.value()));
    get_uri(&client, "relative", options).unwrap();
    assert_eq!(factory.request_calls(), ["GET"]);
    assert_eq!(last_uri_class(&mock), FACTORY_URI);
    let uri = "http://example.com/base/relative";
    assert_eq!(last_uri(&mock), uri);
    assert_eq!(factory.uri_calls(), ["relative", uri]);
}

#[test]
fn test_per_request_base_uri_uses_per_request_uri_factory() {
    let of_client = SpyFactory::new();
    let of_request = SpyFactory::with_uri_class(ALTERNATE_URI);
    let (client, mock) = client_with([
        ("base_uri", s("http://client.example/base/")),
        (REQUEST_FACTORY, of_client.value()),
        (URI_FACTORY, of_client.value()),
    ]);
    let base_uri = "http://request.example/base/";
    let options = [
        ("base_uri", s(base_uri)),
        (REQUEST_FACTORY, of_request.value()),
        (URI_FACTORY, of_request.value()),
    ];
    get_uri(&client, "relative", options).unwrap();
    assert_eq!(last_uri_class(&mock), ALTERNATE_URI);
    let uri = "http://request.example/base/relative";
    assert_eq!(last_uri(&mock), uri);
    assert_eq!(of_client.uri_calls(), ["http://client.example/base/"]);
    assert_eq!(of_request.uri_calls(), ["relative", base_uri, uri]);
}

#[test]
fn test_idn_is_given_to_another_uri_factory_as_written() {
    let factory = SpyFactory::new();
    let (client, _) = client_with([(URI_FACTORY, factory.value())]);
    let uri = "https://яндекс.рф/images";
    get_uri(&client, uri, [("idn_conversion", Value::Bool(true))]).unwrap();
    let ascii = "https://xn--d1acpjx3f.xn--p1ai/images";
    assert_eq!(factory.uri_calls(), [uri, ascii]);
}

#[test]
fn test_rejects_an_invalid_host_before_parsing_a_uri_string_again() {
    let factory = FnFactory::value("UriFactoryInterface", |arguments| {
        let first = arguments[0] == s("//127.0.0.1:6379:80/x");
        let (string, scheme, host, port) = if first {
            ("//127.0.0.1:6379:80/x", "", "127.0.0.1:6379", 80)
        } else {
            ("http://127.0.0.1:6379/x", "http", "127.0.0.1", 6379)
        };
        Ok(uri_value(Arc::new(ForeignUri {
            string: PhpString::from(string),
            scheme: PhpString::from(scheme),
            host: PhpString::from(host),
            port: Some(port),
            path: PhpString::from("/x"),
        })))
    });
    let (client, _) = client_with([(URI_FACTORY, factory)]);
    expect_thrown(
        get_uri(&client, "//127.0.0.1:6379:80/x", []),
        INVALID_ARGUMENT_EXCEPTION,
        "Invalid host: 127.0.0.1:6379",
    );
}

#[test]
fn test_send_does_not_use_request_factory() {
    let factory = SpyFactory::new();
    let options = [REQUEST_FACTORY, URI_FACTORY].map(|option| (option, factory.value()));
    let (client, mock) = client_with(options);
    let request = new_request("GET", PATH, &[], None);
    client.send(&request, PhpArray::new()).unwrap();
    assert_eq!(last_uri_class(&mock), Uri::CLASS);
    assert_eq!(factory.request_calls().len(), 0);
    assert_eq!(factory.uri_calls().len(), 0);
}

/// `new ClientTestRequest($method, new ClientTestUri($uri))`.
fn request_of_subclass(method: &[u8], uri: &str) -> Request {
    let uri = Uri::subclass(FACTORY_URI, uri.as_bytes()).unwrap();
    Request::new(
        method,
        uri as psr_http_message::Uri,
        &PhpArray::new(),
        None,
        b"1.1",
    )
    .unwrap()
}

#[test]
fn test_send_preserves_custom_request_when_applying_request_options() {
    let (client, mock) = client_with([]);
    let options = arr([
        ("headers", map("X-Test", s("1"))),
        ("body", s("payload")),
        ("query", map("a", s("b"))),
        ("version", Value::Float(1.0)),
    ]);
    let request = request_of_subclass(b"POST", "http://foo.com/path");
    client.send(&request, options).unwrap();
    assert_eq!(last_uri_class(&mock), FACTORY_URI);
    assert_eq!(last_uri(&mock), "http://foo.com/path?a=b");
    assert_eq!(last_header(&mock, "X-Test"), "1");
    assert_eq!(last_body(&mock), "payload");
    assert_eq!(last(&mock).get_protocol_version(), "1.0");
}

#[test]
fn test_send_preserves_custom_uri_when_merging_base_uri() {
    let base_uri = Uri::subclass(FACTORY_URI, b"http://foo.com/base/").unwrap();
    let (client, mock) = client_with([("base_uri", uri_value(base_uri))]);
    let request = request_of_subclass(b"GET", "relative");
    client.send(&request, PhpArray::new()).unwrap();
    assert_eq!(last_uri_class(&mock), FACTORY_URI);
    assert_eq!(last_uri(&mock), "http://foo.com/base/relative");
}

#[test]
fn test_body_uses_configured_stream_factory() {
    let factory = SpyFactory::new();
    let mock = post_with_stream_factory(&factory, [("body", s("payload"))]);
    assert_factory_body(&mock, &factory, "payload");
    assert_eq!(factory.stream_calls(), ["payload"]);
}

#[test]
fn test_stringable_body_uses_configured_stream_factory() {
    let factory = SpyFactory::new();
    let body = StringableObject::object("class@anonymous", "payload");
    let mock = post_with_stream_factory(&factory, [("body", body)]);
    assert_factory_body(&mock, &factory, "payload");
    assert_eq!(factory.stream_calls(), ["payload"]);
}

/// An object with `__toString()` and `__invoke()`.
#[derive(Debug, Default)]
struct StringableCallable {
    called: AtomicBool,
}

impl PhpObject for StringableCallable {
    fn class(&self) -> &'static str {
        "class@anonymous"
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn to_php_string(&self) -> Option<PhpString> {
        Some("stringable".into())
    }

    fn methods(&self) -> Vec<String> {
        vec!["__toString".to_owned(), "__invoke".to_owned()]
    }

    fn call_method(&self, name: &str, _: &[Value]) -> Option<Result<Value, Thrown>> {
        (name == "__invoke").then(|| {
            let called = self.called.swap(true, Ordering::Relaxed);
            Ok(if called {
                Value::Bool(false)
            } else {
                s("callable")
            })
        })
    }
}

#[test]
fn test_stringable_callable_body_uses_configured_stream_factory() {
    let factory = SpyFactory::new();
    let body = Arc::new(StringableCallable::default());
    let option = Value::Object(Arc::clone(&body) as _);
    let mock = post_with_stream_factory(&factory, [("body", option)]);
    assert!(!body.called.load(Ordering::Relaxed));
    assert_factory_body(&mock, &factory, "stringable");
    assert_eq!(factory.stream_calls(), ["stringable"]);
}

#[test]
fn test_resource_body_uses_configured_stream_factory() {
    let factory = SpyFactory::new();
    let resource = try_fopen(b"php://temp", b"r+").unwrap();
    fwrite(&resource, b"payload").unwrap();
    assert!(rewind(&resource).unwrap());
    let mock = post_with_stream_factory(&factory, [("body", Value::Resource(resource))]);
    assert_factory_body(&mock, &factory, "payload");
    assert_eq!(factory.stream_resource_calls(), 1);
}

#[test]
fn test_stream_body_is_preserved_with_configured_stream_factory() {
    let factory = SpyFactory::new();
    let stream = stream_for("payload".into(), &PhpArray::new()).unwrap();
    let body = stream_to_value(Arc::clone(&stream));
    let mock = post_with_stream_factory(&factory, [("body", body)]);
    assert!(Arc::ptr_eq(&stream, &last(&mock).get_body()));
    assert_eq!(factory.stream_calls().len(), 0);
    assert_eq!(factory.stream_resource_calls(), 0);
}

#[test]
fn test_iterator_body_falls_back_to_guzzle_stream_handling() {
    let factory = SpyFactory::new();
    let values = PhpArray::list([s("pay"), s("load")]);
    let body = Value::new_object(ArrayIterator::new(values));
    let mock = post_with_stream_factory(&factory, [("body", body)]);
    assert_other_body(&mock, &factory, "payload");
}

#[test]
fn test_callable_body_falls_back_to_guzzle_stream_handling() {
    let factory = SpyFactory::new();
    let called = AtomicBool::new(false);
    let body = callable(move |_| {
        let called = called.swap(true, Ordering::Relaxed);
        Ok(if called {
            Value::Bool(false)
        } else {
            s("payload")
        })
    });
    let mock = post_with_stream_factory(&factory, [("body", body)]);
    assert_other_body(&mock, &factory, "payload");
}

#[test]
fn test_adds_iterator_body() {
    let (client, mock) = client_with([]);
    let values = PhpArray::list([s("foo"), s("bar")]);
    let body = Value::new_object(ArrayIterator::new(values));
    super::put(&client, [("body", body)]).unwrap();
    assert_eq!(last_body(&mock), "foobar");
}

#[test]
fn test_json_uses_configured_stream_factory() {
    let factory = SpyFactory::new();
    let mock = post_with_stream_factory(&factory, [("json", map("foo", s("bar")))]);
    let json = r#"{"foo":"bar"}"#;
    assert_factory_body(&mock, &factory, json);
    assert_eq!(last_header(&mock, "Content-Type"), "application/json");
    assert_eq!(factory.stream_calls(), [json]);
}

#[test]
fn test_form_params_use_configured_stream_factory() {
    let factory = SpyFactory::new();
    let mock = post_with_stream_factory(&factory, [("form_params", map("foo", s("bar baz")))]);
    assert_factory_body(&mock, &factory, "foo=bar+baz");
    let content_type = last_header(&mock, "Content-Type");
    assert_eq!(content_type, "application/x-www-form-urlencoded");
    assert_eq!(factory.stream_calls(), ["foo=bar+baz"]);
}

#[test]
fn test_multipart_body_does_not_use_configured_stream_factory_for_aggregate_body() {
    let factory = SpyFactory::new();
    let part = Value::Array(arr([("name", s("foo")), ("contents", s("bar"))]));
    let mock = post_with_stream_factory(&factory, [("multipart", items([part]))]);
    assert!(boundary_of(&last(&mock).get_body()).is_some());
    assert_eq!(factory.stream_calls().len(), 0);
}

#[test]
fn test_per_request_stream_factory_overrides_client_stream_factory() {
    let of_client = SpyFactory::new();
    let of_request = SpyFactory::new();
    let options = [("body", s("payload")), (STREAM_FACTORY, of_request.value())];
    let mock = post_with_stream_factory(&of_client, options);
    assert_eq!(of_client.stream_calls().len(), 0);
    assert_eq!(of_request.stream_calls(), ["payload"]);
    assert_factory_body(&mock, &of_request, "payload");
}

#[test]
fn test_null_per_request_stream_factory_falls_back_to_default_factory() {
    let factory = SpyFactory::new();
    let options = [("body", s("payload")), (STREAM_FACTORY, Value::Null)];
    let mock = post_with_stream_factory(&factory, options);
    assert_other_body(&mock, &factory, "payload");
}

#[test]
fn test_send_uses_configured_stream_factory_for_body_option() {
    let factory = SpyFactory::new();
    let options = [REQUEST_FACTORY, URI_FACTORY, STREAM_FACTORY];
    let (client, mock) = client_with(options.map(|option| (option, factory.value())));
    let request = new_request("POST", PATH, &[], None);
    client
        .send(&request, arr([("body", s("payload"))]))
        .unwrap();
    assert_factory_body(&mock, &factory, "payload");
    assert_eq!(factory.request_calls().len(), 0);
    assert_eq!(factory.uri_calls().len(), 0);
    assert_eq!(factory.stream_calls(), ["payload"]);
}

#[test]
fn test_response_factory_is_forwarded_to_handler() {
    let factory = SpyFactory::new().value();
    let (client, mock) = client_with([(RESPONSE_FACTORY, factory.clone())]);
    get_uri(&client, PATH, []).unwrap();
    assert!(same_object(
        &factory,
        last_option(&mock, RESPONSE_FACTORY).as_ref()
    ));
}

#[test]
fn test_per_request_response_factory_overrides_client_response_factory() {
    let factory = SpyFactory::new().value();
    let (client, mock) = client_with([(RESPONSE_FACTORY, SpyFactory::new().value())]);
    get_uri(&client, PATH, [(RESPONSE_FACTORY, factory.clone())]).unwrap();
    assert!(same_object(
        &factory,
        last_option(&mock, RESPONSE_FACTORY).as_ref()
    ));
}

#[test]
fn test_null_per_request_response_factory_removes_client_default_before_handler() {
    let (client, mock) = client_with([(RESPONSE_FACTORY, SpyFactory::new().value())]);
    get_uri(&client, PATH, [(RESPONSE_FACTORY, Value::Null)]).unwrap();
    assert_eq!(last_option(&mock, RESPONSE_FACTORY), None);
}
