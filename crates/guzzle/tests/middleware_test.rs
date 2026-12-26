//! Upstream: guzzlehttp/guzzle tests/MiddlewareTest.php

use std::sync::{Arc, Mutex};

use guzzle_promises::create::rejection_for;
use guzzle_promises::exception::Throws;
use guzzle_promises::{State, as_promise};
use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::value as php_value;
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Value};
use php2rs_guzzle_guzzle::body_summarizer::BodySummarizer;
use php2rs_guzzle_guzzle::cookie::{CookieJar, SetCookie, as_cookie_jar};
use php2rs_guzzle_guzzle::exception::{
    CLIENT_EXCEPTION, REQUEST_EXCEPTION, SERVER_EXCEPTION, TransferClass, TransferException,
    instance_of,
};
use php2rs_guzzle_guzzle::message_formatter::{MessageFormatter, MessageFormatterInterface};
use php2rs_guzzle_guzzle::php::{
    self, as_request, as_response, callable, request_value, response_value,
};
use php2rs_guzzle_guzzle::{HandlerStack, middleware};
use psr_http_message::{MessageInterface, RequestInterface, ResponseInterface};
use psr_log::{Context, LogLevel, LoggerInterface};

use crate::support::{
    arr, expect_thrown, get, header_line, mock, new_request, req, res, res_with, send, status,
    strings,
};

/// `$m($h)`.
fn apply(middleware: &Value, handler: Value) -> Value {
    php::call(middleware, &[handler]).unwrap()
}

#[test]
fn test_adds_cookies_to_requests() {
    let jar = Value::new_object(CookieJar::default());
    let mock = mock(&[callable(|_| {
        let cookie = SetCookie::new(&strings(&[
            ("Name", "name"),
            ("Value", "value"),
            ("Domain", "foo.com"),
        ]))?;
        let cookie = cookie.to_php_string().to_string();
        Ok(res_with(200, &[("Set-Cookie", &cookie)], ""))
    })]);
    let handler = apply(&middleware::cookies(), Value::Object(mock));
    let options = arr([("cookies", jar.clone())]);
    let promise = send(&handler, req("http://foo.com"), options).unwrap();
    promise.wait(true).unwrap();
    assert_eq!(as_cookie_jar(&jar).unwrap().count(), 1);
}

/// Sends a request through `httpErrors()`: what the promise throws.
fn assert_http_error(
    summarizer: Option<middleware::SharedSummarizer>,
    response: Value,
    class: &str,
    message: &str,
) {
    let handler = apply(
        &middleware::http_errors(summarizer),
        Value::Object(mock(&[response])),
    );
    let options = arr([("http_errors", Value::Bool(true))]);
    let promise = send(&handler, req("http://foo.com"), options).unwrap();
    assert_eq!(promise.get_state(), State::Pending);
    expect_thrown(promise.wait(true), class, message);
}

#[test]
fn test_throws_exception_on_http_client_error() {
    assert_http_error(
        None,
        res_with(400, &[], &"a".repeat(1000)),
        CLIENT_EXCEPTION,
        &format!(
            "Client error: `GET http://foo.com` resulted in a `400 Bad Request` response: {} (truncated...)",
            "a".repeat(120)
        ),
    );
}

#[test]
fn test_throws_exception_on_http_client_error_long_body() {
    assert_http_error(
        Some(Arc::new(BodySummarizer::new(Some(200)))),
        res_with(404, &[], &"b".repeat(1000)),
        CLIENT_EXCEPTION,
        &format!(
            "Client error: `GET http://foo.com` resulted in a `404 Not Found` response: {} (truncated...)",
            "b".repeat(200)
        ),
    );
}

#[test]
fn test_throws_exception_on_http_server_error() {
    assert_http_error(
        None,
        res_with(500, &[], "Oh no!"),
        SERVER_EXCEPTION,
        "GET http://foo.com` resulted in a `500 Internal Server Error` response: Oh no!",
    );
}

#[test]
fn test_tracks_history() {
    let container = Arc::new(Mutex::new(PhpArray::new()));
    let handler = apply(
        &middleware::history(Arc::clone(&container)),
        Value::Object(mock(&[res(200), res(201)])),
    );
    let transfer = |method: &str, foo: &str| {
        let request = request_value(new_request(method, "http://foo.com", &[], None));
        let headers = Value::Array(strings(&[("foo", foo)]));
        send(&handler, request, arr([("headers", headers)])).unwrap()
    };
    let promises = [transfer("GET", "bar"), transfer("HEAD", "baz")];
    for promise in promises {
        promise.wait(true).unwrap();
    }

    let container = container.lock().unwrap().clone();
    let transactions: Vec<_> = container
        .values()
        .map(|transaction| {
            let of = |name: &str| match transaction {
                Value::Array(transaction) => transaction.get(&Key::from(name)).cloned().unwrap(),
                other => panic!("{other:?}"),
            };
            let method = as_request(&of("request")).unwrap().get_method().to_string();
            let Value::Array(options) = of("options") else {
                panic!("no options");
            };
            let headers = options.get(&Key::from("headers")).cloned().unwrap();
            (status(&of("response")), method, headers)
        })
        .collect();
    let transaction = |code: i64, method: &str, foo: &str| {
        let headers = Value::Array(strings(&[("foo", foo)]));
        (code, method.to_owned(), headers)
    };
    let expected = [
        transaction(200, "GET", "bar"),
        transaction(201, "HEAD", "baz"),
    ];
    assert_eq!(transactions, expected);
}

#[test]
fn test_tracks_history_for_failures() {
    let container = Arc::new(Mutex::new(PhpArray::new()));
    let request = get("http://foo.com");
    let error = TransferException::new(TransferClass::Request, "error", request.clone(), 0, None);
    let handler = apply(
        &middleware::history(Arc::clone(&container)),
        Value::Object(mock(&[error.into_value()])),
    );
    let promise = send(&handler, request_value(request), PhpArray::new()).unwrap();
    promise.wait(false).unwrap();
    let container = container.lock().unwrap().clone();
    assert_eq!(container.len(), 1);
    let Some(Value::Array(transaction)) = container.get(&Key::Int(0)) else {
        panic!("no transaction");
    };
    let request = transaction.get(&Key::from("request")).unwrap();
    assert_eq!(as_request(request).unwrap().get_method().as_bytes(), b"GET");
    let error = transaction.get(&Key::from("error")).unwrap();
    assert!(instance_of(error, REQUEST_EXCEPTION));
}

#[test]
fn test_taps_before_and_after() {
    let calls = Arc::new(Mutex::new(String::new()));
    let record = |text: &'static str| {
        let calls = Arc::clone(&calls);
        callable(move |_| {
            calls.lock().unwrap().push_str(text);
            Ok(Value::Null)
        })
    };
    let two = record("2");
    let middleware = callable(move |arguments| {
        let (handler, two) = (arguments[0].clone(), two.clone());
        Ok(callable(move |arguments| {
            php::call(&two, &[])?;
            php::call(&handler, arguments)
        }))
    });
    let tap = middleware::tap(Some(record("1")), Some(record("3")));
    let stack = HandlerStack::new(Some(Value::Object(mock(&[res(200)]))));
    stack.push(tap, "");
    stack.push(middleware, "");
    let composed = stack.resolve().unwrap();
    let promise = send(&composed, req("http://foo.com"), PhpArray::new()).unwrap();
    assert_eq!(*calls.lock().unwrap(), "123");
    assert_eq!(status(&promise.wait(true).unwrap()), 200);
}

#[test]
fn test_maps_request() {
    let mock = mock(&[callable(|arguments| {
        assert_eq!(header_line(&arguments[0], "Bar"), "foo");
        Ok(res(200))
    })]);
    let stack = HandlerStack::new(Some(Value::Object(mock)));
    let map = middleware::map_request(callable(|arguments| {
        let request = as_request(&arguments[0]).unwrap();
        Ok(request_value(
            request
                .with_header(b"Bar", php_value::PhpString::from("foo").into())
                .unwrap(),
        ))
    }));
    stack.push(map, "");
    let composed = stack.resolve().unwrap();
    let request = request_value(new_request("PUT", "http://www.google.com", &[], None));
    let options = Value::Array(PhpArray::new());
    let promise = php::call(&composed, &[request, options]).unwrap();
    assert!(as_promise(&promise).is_some());
}

#[test]
fn test_maps_response() {
    let stack = HandlerStack::new(Some(Value::Object(mock(&[res(200)]))));
    let map = middleware::map_response(callable(|arguments| {
        let response = as_response(&arguments[0]).unwrap();
        Ok(response_value(
            response
                .with_header(b"Bar", php_value::PhpString::from("foo").into())
                .unwrap(),
        ))
    }));
    stack.push(map, "");
    let composed = stack.resolve().unwrap();
    let request = request_value(new_request("PUT", "http://www.google.com", &[], None));
    let promise = send(&composed, request, PhpArray::new()).unwrap();
    promise.wait(true).unwrap();
    assert_eq!(header_line(&promise.wait(true).unwrap(), "Bar"), "foo");
}

/// `TestLogger`: the records with their level.
#[derive(Default)]
struct TestLogger(Mutex<Vec<(LogLevel, String)>>);

impl LoggerInterface for TestLogger {
    fn log(&self, level: LogLevel, message: &str, _context: Context) {
        self.0.lock().unwrap().push((level, message.to_owned()));
    }
}

/// Sends `PUT http://www.google.com` through `log()`, and `httpErrors()` if
/// asked, to a handler that answers with `answer`: the only record.
#[track_caller]
fn logged(
    answer: Value,
    formatter: impl MessageFormatterInterface + Send + Sync + 'static,
    level: LogLevel,
    http_errors: bool,
) -> (LogLevel, String) {
    let logger = Arc::new(TestLogger::default());
    let stack = HandlerStack::new(Some(Value::Object(mock(&[answer]))));
    stack.push(
        middleware::log(logger.clone(), Arc::new(formatter), level),
        "",
    );
    if http_errors {
        stack.push(middleware::http_errors(None), "");
    }
    let composed = stack.resolve().unwrap();
    let request = request_value(new_request("PUT", "http://www.google.com", &[], None));
    let options = arr([("http_errors", Value::Bool(http_errors))]);
    let promise = send(&composed, request, options).unwrap();
    promise.wait(false).unwrap();
    let mut records = logger.0.lock().unwrap().clone();
    assert_eq!(records.len(), 1);
    records.remove(0)
}

#[track_caller]
fn assert_contains(message: &str, part: &str) {
    assert!(message.contains(part), "{message}");
}

#[test]
fn test_logs_requests_and_responses() {
    let (_, message) = logged(res(200), MessageFormatter::default(), LogLevel::Info, false);
    assert_contains(&message, "\"PUT / HTTP/1.1\" 200");
}

#[test]
fn test_logs_requests_and_responses_custom_level() {
    let formatter = MessageFormatter::default();
    let (level, message) = logged(res(200), formatter, LogLevel::Debug, false);
    assert_contains(&message, "\"PUT / HTTP/1.1\" 200");
    assert_eq!(level, LogLevel::Debug);
}

/// Formats the method and the status.
struct MethodAndStatus;

impl MessageFormatterInterface for MethodAndStatus {
    fn format(
        &self,
        request: &Request,
        response: Option<&Response>,
        _error: Option<&Value>,
    ) -> Throws<PhpString> {
        let status = response.map_or_else(
            || "NULL".to_owned(),
            |response| response.get_status_code().to_string(),
        );
        Ok(format!("{} {status}", request.get_method()).into())
    }
}

#[test]
fn test_logs_with_custom_message_formatter_interface() {
    let (_, message) = logged(res(201), MethodAndStatus, LogLevel::Info, false);
    assert_eq!(message, "PUT 201");
}

#[test]
fn test_logs_requests_and_errors() {
    let formatter = MessageFormatter::new(Some(b"{code} {error}"));
    let (_, message) = logged(res(404), formatter, LogLevel::Info, true);
    assert_contains(&message, "PUT http://www.google.com");
    assert_contains(&message, "404 Not Found");
}

#[test]
fn test_logs_with_string_error() {
    let formatter = MessageFormatter::new(Some(b"{error}"));
    let answer = rejection_for(Value::from("some problem")).to_value();
    let (_, message) = logged(answer, formatter, LogLevel::Info, false);
    assert_contains(&message, "some problem");
}
