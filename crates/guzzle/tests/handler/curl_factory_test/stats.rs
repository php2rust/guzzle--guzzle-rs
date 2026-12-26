//! When `on_trailers` and `on_stats` run, and what they see.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use std::sync::{Arc, Mutex};

use guzzle_promises::exception::Throws;
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::no_seek_stream::NoSeekStream;
use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::curl::constants::{
    CURLE_COULDNT_CONNECT, CURLE_PARTIAL_FILE, CURLOPT_PREREQFUNCTION, CURLOPT_USERPWD,
};
use php2rs_compatibility_tools::curl::curl_init;
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Thrown, Value};
use php2rs_guzzle_guzzle::exception;
use php2rs_guzzle_guzzle::handler::CurlHandler;
use php2rs_guzzle_guzzle::handler::curl_factory::{
    self, CurlFactory, CurlFactoryInterface, FactoryObject,
};
use php2rs_guzzle_guzzle::handler::curl_functions::{Capture, capture};
use php2rs_guzzle_guzzle::handler::easy_handle::{EasyHandle, EasyRef};
use php2rs_guzzle_guzzle::php::{as_response, callable, to_thrown};
use php2rs_guzzle_guzzle::transfer_stats::{TransferStats, as_transfer_stats};
use psr_http_message::{
    MessageInterface as _, RequestInterface as _, ResponseInterface as _, Stream, Whence,
};
use rstest::rstest;

use super::headers::receive;
use super::retry::{easy_of, put, stream};
use super::{URL, curl, factory, finish, no_retry, raw};
use crate::handler::recording::{Events, recording_factory};
use crate::server::Server;
use crate::support::{
    Calls, arr, expect_thrown, get, list, new_request, new_response, previous_class, response,
    same_object, same_request, same_response, status, throwable, transfer_exception,
};

const RESPONSE_EXCEPTION: &str = "GuzzleHttp\\Exception\\ResponseException";
const RESPONSE_TRANSFER: &str = "GuzzleHttp\\Exception\\ResponseTransferException";
const ON_TRAILERS_FAILED: &str = "An error was encountered during the on_trailers event";
const PARTIAL: [&str; 3] = ["HTTP/1.1 200 OK\r\n", "Content-Length: 3\r\n", "\r\n"];

/// A server that answers with `X-Foo: bar` and `abc 123`.
fn abc_server() -> Server {
    let server = Server::start();
    server.enqueue(&[new_response(200, &[("X-Foo", "bar")], "abc 123")]);
    server
}

fn url(server: &Server) -> String {
    format!("http://127.0.0.1:{}/", server.port())
}

/// `$handler(new Request('GET', Server::$url), $options)`, before
/// `->wait()`.
fn send(handler: &CurlHandler, uri: &str, options: &PhpArray) -> Throws<Value> {
    handler.invoke(&get(uri), options)?.wait(true)
}

fn new_handler() -> Arc<CurlHandler> {
    CurlHandler::new(&PhpArray::new()).unwrap()
}

/// `new CurlHandler(['handle_factory' => $factory])`.
fn handler_with(factory: Arc<dyn CurlFactoryInterface>) -> Arc<CurlHandler> {
    let options = arr([("handle_factory", FactoryObject::value(factory))]);
    CurlHandler::new(&options).unwrap()
}

#[test]
fn test_reused_handle_does_not_carry_trailers_into_next_transfer() {
    let factory = factory(1);
    let received = Calls::new();
    let options = arr([("on_trailers", received.returning(Value::Null))]);
    for trailers in [&["Foo: bar\r\n", "\r\n"][..], &[]] {
        let easy = factory.create(&get(URL), &options).unwrap();
        receive(&easy, &["HTTP/1.1 200 OK\r\n", "\r\n"]);
        receive(&easy, trailers);
        finish(&no_retry, &easy, &factory).unwrap();
    }
    let first = Value::Array(arr([("foo", list(&["bar"]))]));
    assert_eq!(received.count(), 2);
    assert_eq!(received.argument(0, 0), first);
    assert_eq!(received.argument(1, 0), Value::Array(PhpArray::new()));
}

#[test]
fn test_on_trailers_receives_rewound_response_body() {
    let server = abc_server();
    let calls = Calls::new();
    let callback = calls.closure(|arguments| {
        let body = as_response(&arguments[1]).unwrap().get_body();
        assert_eq!(body.tell().unwrap(), 0);
        assert_eq!(body.to_php_string().unwrap(), PhpString::from("abc 123"));
        Ok(Value::Null)
    });
    let options = arr([("on_trailers", callback)]);
    let response = send(&new_handler(), &url(&server), &options).unwrap();
    assert_eq!(status(&response), 200);
    assert_eq!(calls.count(), 1);
}

#[test]
fn test_invokes_on_trailers_once_with_empty_array_when_no_trailer_fields() {
    let server = abc_server();
    let calls = Calls::new();
    let options = arr([("on_trailers", calls.returning(Value::Null))]);
    let response = send(&new_handler(), &url(&server), &options).unwrap();
    assert_eq!(status(&response), 200);
    assert_eq!(calls.count(), 1);
    assert_eq!(calls.argument(0, 0), Value::Array(PhpArray::new()));
}

#[test]
fn test_invokes_on_trailers_after_on_headers_and_before_on_stats() {
    let server = abc_server();
    let events = Events::default();
    let names = ["on_headers", "on_trailers", "on_stats"];
    let options = arr(names.map(|name| (name, events.callback(name))));
    send(&new_handler(), &url(&server), &options).unwrap();
    events.assert(&names);
}

#[test]
fn test_releases_handle_before_on_trailers_and_on_stats_on_success() {
    let server = abc_server();
    let events = Events::default();
    let handler = handler_with(Arc::new(recording_factory(&events)));
    let names = ["on_trailers", "on_stats"];
    let options = arr(names.map(|name| (name, events.callback(name))));
    send(&handler, &url(&server), &options).unwrap();
    events.assert(&["release", "on_trailers", "on_stats"]);
}

/// The handler throws this exception itself, without a promise.
#[track_caller]
fn assert_throws(handler: &CurlHandler, uri: &str, options: &PhpArray, sentinel: &Value) {
    let Err(thrown) = handler.invoke(&get(uri), options) else {
        panic!("the handler returned a promise");
    };
    // An exception that crosses libcurl comes out as a copy
    assert_eq!(to_thrown(&thrown), to_thrown(sentinel));
}

#[test]
fn test_releases_handle_when_raw_callback_throws() {
    let server = Server::start();
    let events = Events::default();
    let sentinel = throwable("RuntimeException", "prereq failed");
    let handler = handler_with(Arc::new(recording_factory(&events)));
    let options = raw(CURLOPT_PREREQFUNCTION, events.throwing("prereq", &sentinel));
    assert_throws(&handler, &url(&server), &options, &sentinel);
    events.assert(&["prereq", "release"]);
}

#[test]
fn test_discards_handle_when_raw_callback_throws() {
    let server = Server::start();
    let sentinel = throwable("Error", "prereq failed");
    let factory = Arc::new(factory(3));
    let handler = handler_with(Arc::<CurlFactory>::clone(&factory));
    let callback = Events::default().throwing("prereq", &sentinel);
    let options = raw(CURLOPT_PREREQFUNCTION, callback);
    assert_throws(&handler, &url(&server), &options, &sentinel);
    assert_eq!(curl(CURLOPT_PREREQFUNCTION), None);
    assert_eq!(factory.idle_handles(), 0);

    server.enqueue(&[new_response(200, &[], "abc 123")]);
    let response = send(&handler, &url(&server), &PhpArray::new()).unwrap();
    assert_eq!(status(&response), 200);
    assert_eq!(factory.idle_handles(), 1);
}

#[test]
fn test_releases_handle_when_on_stats_throws_on_successful_transfer() {
    let server = abc_server();
    let events = Events::default();
    let sentinel = throwable("RuntimeException", "stats failed");
    let handler = handler_with(Arc::new(recording_factory(&events)));
    let options = arr([("on_stats", events.throwing("on_stats", &sentinel))]);
    let thrown = handler.invoke(&get(&url(&server)), &options).unwrap_err();
    assert!(same_object(&sentinel, Some(&thrown)));
    events.assert(&["release", "on_stats"]);
}

#[test]
fn test_releases_handle_when_on_stats_throws_on_error_transfer() {
    capture(Capture::default());
    let events = Events::default();
    let sentinel = throwable("RuntimeException", "stats failed");
    let factory = recording_factory(&events);
    let options = arr([("on_stats", events.throwing("on_stats", &sentinel))]);
    let easy = factory.create(&get(URL), &options).unwrap();
    receive(&easy, &PARTIAL);
    easy.lock().errno = CURLE_PARTIAL_FILE;
    let thrown = curl_factory::finish(&no_retry, &easy, &factory).unwrap_err();
    assert!(same_object(&sentinel, Some(&thrown)));
    events.assert(&["release", "on_stats"]);
}

#[test]
fn test_rejects_promise_when_on_trailers_throws_throwable() {
    let server = abc_server();
    let callback = callable(|_| Err(throwable("Error", "test")));
    let options = arr([("on_trailers", callback)]);
    let result = send(&new_handler(), &url(&server), &options);
    let thrown = expect_thrown(result, RESPONSE_EXCEPTION, ON_TRAILERS_FAILED);
    let response = transfer_exception(&thrown).get_response().unwrap();
    assert_eq!(response.get_status_code(), 200);
    assert_eq!(previous_class(&thrown).as_deref(), Some("Error"));
}

#[test]
fn test_invokes_on_stats_with_reason_when_on_trailers_fails() {
    let server = abc_server();
    let request = get(&url(&server));
    let stats = Calls::new();
    let options = arr([
        (
            "on_trailers",
            callable(|_| Err(throwable("RuntimeException", "test"))),
        ),
        ("on_stats", stats.returning(Value::Null)),
    ]);
    let result = new_handler().invoke(&request, &options).unwrap().wait(true);
    expect_thrown(result, RESPONSE_EXCEPTION, "");
    let stats = stats.argument(0, 0);
    let stats = as_transfer_stats(&stats).unwrap();
    assert!(stats.has_response());
    assert!(same_request(&request, stats.get_request()));
    assert!(exception::instance_of(
        stats.get_handler_error_data(),
        RESPONSE_EXCEPTION
    ));
}

#[test]
fn test_does_not_invoke_on_trailers_on_transfer_error() {
    let called = Calls::new();
    let factory = factory(1);
    let options = arr([("on_trailers", called.returning(Value::Null))]);
    let easy = factory.create(&get(URL), &options).unwrap();
    receive(&easy, &PARTIAL);
    easy.lock().errno = CURLE_PARTIAL_FILE;
    expect_thrown(finish(&no_retry, &easy, &factory), RESPONSE_TRANSFER, "");
    assert_eq!(called.count(), 0);
}

#[test]
fn test_does_not_invoke_on_trailers_when_on_headers_fails() {
    let server = abc_server();
    let called = Calls::new();
    let options = arr([
        (
            "on_headers",
            callable(|_| Err(throwable("Exception", "test"))),
        ),
        ("on_trailers", called.returning(Value::Null)),
    ]);
    let result = send(&new_handler(), &url(&server), &options);
    let message = "An error was encountered during the on_headers event";
    expect_thrown(result, RESPONSE_EXCEPTION, message);
    assert_eq!(called.count(), 0);
}

/// Sends a request: the result, and what `on_stats` got.
#[track_caller]
fn stats_of(request: &Request, mut options: PhpArray) -> (Throws<Value>, Value) {
    let stats = Calls::new();
    options.insert("on_stats", stats.returning(Value::Null));
    let result = new_handler().invoke(request, &options).unwrap().wait(true);
    assert_eq!(stats.count(), 1);
    (result, stats.argument(0, 0))
}

/// The URIs of the stats and its request are `$uri`.
#[track_caller]
fn assert_uris(stats: &TransferStats, uri: &str) {
    let uri = PhpString::from(uri);
    assert_eq!(stats.get_effective_uri().to_php_string(), uri);
    assert_eq!(stats.get_request().get_uri().to_php_string(), uri);
}

fn handler_stat(stats: &TransferStats, name: &str) -> Option<Value> {
    stats.get_handler_stats().get(&name.into()).cloned()
}

#[test]
fn test_invokes_on_stats_on_success() {
    let server = Server::start();
    server.enqueue(&[response(200)]);
    let (result, stats) = stats_of(&get(&url(&server)), PhpArray::new());
    assert_eq!(status(&result.unwrap()), 200);
    let stats = as_transfer_stats(&stats).unwrap();
    assert_eq!(stats.get_response().unwrap().get_status_code(), 200);
    assert_uris(stats, &url(&server));
    assert!(stats.get_transfer_time().unwrap() > 0.0);
    assert!(handler_stat(stats, "appconnect_time").is_some());
}

#[test]
fn test_invokes_on_stats_on_error() {
    let uri = "http://127.0.0.1:123";
    let options = arr([
        ("connect_timeout", Value::Float(0.001)),
        ("timeout", Value::Float(0.001)),
    ]);
    let (result, stats) = stats_of(&get(uri), options);
    assert!(result.is_err());
    let stats = as_transfer_stats(&stats).unwrap();
    assert!(!stats.has_response());
    assert_uris(stats, uri);
    assert!(stats.get_transfer_time().is_some());
    assert!(matches!(stats.get_handler_error_data(), Value::Int(_)));
    assert!(handler_stat(stats, "appconnect_time").is_some());
}

/// A server that redirects to `$location`.
fn redirecting(location: &str) -> Server {
    let server = Server::start();
    let headers = [("Location", location), ("Content-Length", "0")];
    server.enqueue(&[new_response(302, &headers, "")]);
    server
}

/// A text of `$stats->getHandlerStats()`.
#[track_caller]
fn stat_text(stats: &Value, name: &str) -> String {
    let stats = as_transfer_stats(stats).unwrap();
    let value = handler_stat(stats, name).unwrap();
    value.to_php_string().unwrap().to_string()
}

#[test]
fn test_redacts_credentials_in_on_stats_handler_stats_urls() {
    let server = redirecting("http://user:secret@example.com:bad/next");
    let uri = format!("http://user:secret@127.0.0.1:{}/", server.port());
    let (result, stats) = stats_of(&get(&uri), PhpArray::new());
    result.unwrap();
    let effective = stat_text(&stats, "url");
    assert!(!effective.contains("secret"), "{effective}");
    let redirect = stat_text(&stats, "redirect_url");
    assert_eq!(redirect, "http://***@example.com:bad/next");
}

#[test]
fn test_redacts_curl_option_credentials_in_on_stats_handler_stats_redirect_url() {
    let server = redirecting("/next");
    let options = raw(CURLOPT_USERPWD, "user:secret");
    let (result, stats) = stats_of(&get(&url(&server)), options);
    result.unwrap();
    let redirect = stat_text(&stats, "redirect_url");
    assert!(redirect.ends_with("/next"), "{redirect}");
    assert!(!redirect.contains("secret"), "{redirect}");
}

/// An easy handle whose `on_stats` checks that its handle is released, and
/// then does what `f` does.
struct Released {
    factory: Arc<CurlFactory>,
    easy: EasyRef,
    stats: Calls,
}

#[track_caller]
fn released(f: impl Fn(&TransferStats) -> Throws<Value> + Send + Sync + 'static) -> Released {
    let factory = Arc::new(factory(1));
    let easy = Arc::new(Mutex::new(None::<EasyRef>));
    let stats = Calls::new();
    let on_stats = {
        let (factory, easy) = (Arc::clone(&factory), Arc::clone(&easy));
        stats.closure(move |arguments| {
            let easy = easy.lock().unwrap().take().unwrap();
            assert_eq!(easy.lock().handle, None);
            assert_eq!(factory.idle_handles(), 1);
            f(as_transfer_stats(&arguments[0]).unwrap())
        })
    };
    let options = arr([("on_stats", on_stats)]);
    let created = factory.create(&get(URL), &options).unwrap();
    *easy.lock().unwrap() = Some(created.clone());
    Released {
        factory,
        easy: created,
        stats,
    }
}

impl Released {
    fn finish(&self) -> Throws<Value> {
        finish(&no_retry, &self.easy, &self.factory)
    }
}

#[test]
fn test_invokes_on_stats_after_success_handle_release() {
    let transfer = released(|stats| {
        assert!(stats.has_response());
        Ok(Value::Null)
    });
    transfer.easy.lock().response = Some(response(200));
    let result = transfer.finish().unwrap();
    assert_eq!(transfer.stats.count(), 1);
    assert_eq!(status(&result), 200);
}

#[test]
fn test_invokes_on_stats_after_error_handle_release() {
    let transfer = released(|stats| {
        assert!(!stats.has_response());
        let expected = Value::Int(CURLE_COULDNT_CONNECT);
        assert_eq!(*stats.get_handler_error_data(), expected);
        Ok(Value::Null)
    });
    transfer.easy.lock().errno = CURLE_COULDNT_CONNECT;
    assert!(transfer.finish().is_err());
    assert_eq!(transfer.stats.count(), 1);
}

/// `finish()` throws this exception itself, without a promise.
#[track_caller]
fn assert_stats_escape(transfer: &Released, sentinel: &Value) {
    let result = curl_factory::finish(&no_retry, &transfer.easy, &*transfer.factory);
    assert!(same_object(sentinel, Some(&result.unwrap_err())));
    assert_eq!(transfer.stats.count(), 1);
}

#[test]
fn test_on_stats_exception_escapes_after_handle_release() {
    let sentinel = throwable("RuntimeException", "stats failed");
    let thrown = sentinel.clone();
    let transfer = released(move |_| Err(thrown.clone()));
    transfer.easy.lock().response = Some(response(200));
    assert_stats_escape(&transfer, &sentinel);
}

/// A response whose body throws when it is rewound.
fn unrewindable(class: &'static str) -> Response {
    let methods = FnMethods::new()
        .is_seekable(|| Ok(true))
        .rewind(move || Err(Thrown::new(class, "rewind failed", 0)));
    let body: Stream = FnStream::decorate(&stream("abc"), methods);
    let headers = PhpArray::new();
    Response::new(200, &headers, Some(body.into()), b"1.1", None).unwrap()
}

/// The exception is a `ResponseException` for the failed rewind.
#[track_caller]
fn assert_rewind_failure(thrown: &Value, class: &str) {
    assert!(exception::instance_of(thrown, RESPONSE_EXCEPTION));
    let others = [
        RESPONSE_TRANSFER,
        "GuzzleHttp\\Exception\\ResponseTimeoutException",
        "Psr\\Http\\Client\\NetworkExceptionInterface",
    ];
    for other in others {
        assert!(!exception::instance_of(thrown, other), "{other}");
    }
    let previous = transfer_exception(thrown).get_previous().map(to_thrown);
    assert_eq!(previous, Some(Thrown::new(class, "rewind failed", 0)));
}

#[test]
fn test_surfaces_seekable_body_rewind_failure_as_response_exception() {
    let transfer = released(|_| Ok(Value::Null));
    let response = unrewindable("Exception");
    let request = {
        let mut easy = transfer.easy.lock();
        easy.response = Some(response.clone());
        easy.request.clone()
    };
    let thrown = expect_thrown(transfer.finish(), RESPONSE_EXCEPTION, "");
    assert_rewind_failure(&thrown, "Exception");
    let exception = transfer_exception(&thrown);
    assert!(same_request(&request, exception.get_request()));
    assert!(same_response(&response, exception.get_response()));
    let stats = transfer.stats.argument(0, 0);
    let stats = as_transfer_stats(&stats).unwrap();
    assert!(same_response(&response, stats.get_response()));
    assert!(same_object(&thrown, Some(stats.get_handler_error_data())));
}

#[test]
fn test_seekable_body_rewind_error_propagates() {
    let factory = factory(1);
    let easy = easy_of(&factory, &get(URL));
    easy.lock().response = Some(unrewindable("Error"));
    expect_thrown(finish(&no_retry, &easy, &factory), "Error", "rewind failed");
}

#[test]
fn test_on_stats_exception_escapes_on_seekable_body_rewind_failure_after_handle_release() {
    let sentinel = throwable("RuntimeException", "stats failed");
    let response = unrewindable("RuntimeException");
    let (thrown, expected) = (sentinel.clone(), response.clone());
    let transfer = released(move |stats| {
        assert!(same_response(&expected, stats.get_response()));
        assert_rewind_failure(stats.get_handler_error_data(), "RuntimeException");
        Err(thrown.clone())
    });
    transfer.easy.lock().response = Some(response);
    assert_stats_escape(&transfer, &sentinel);
}

const MEBIBYTE: i64 = 1024 * 1024;

/// A body of 2 MiB at offset 1 MiB.
fn half_read() -> Stream {
    let body = stream(&"x".repeat(2 * 1024 * 1024));
    body.seek(MEBIBYTE, Whence::Set).unwrap();
    assert_eq!(body.tell().unwrap(), MEBIBYTE);
    body
}

#[rstest]
#[case("2097152", 0)]
fn test_rewinds_body_if_possible(#[case] length: &str, #[case] position: i64) {
    assert_position(&half_read(), length, position);
}

#[rstest]
#[case("1048576", MEBIBYTE)]
fn test_does_not_rewind_unseekable_body(#[case] length: &str, #[case] position: i64) {
    let body: Stream = NoSeekStream::new(half_read());
    assert_position(&body, length, position);
}

/// Where the body is after `create()`.
#[track_caller]
fn assert_position(body: &Stream, length: &str, position: i64) {
    let request = put(&[("Content-Length", length)], Arc::clone(body));
    easy_of(&factory(1), &request);
    assert_eq!(body.tell().unwrap(), position);
}

#[test]
fn test_release() {
    let factory = factory(1);
    let mut easy = EasyHandle::new(new_request("GET", URL, &[], None));
    easy.handle = Some(curl_init(None).unwrap());
    factory.release(&EasyRef::new(easy)).unwrap();
}
