//! Reading the response: header blocks, trailers and the callbacks.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use std::sync::Arc;

use guzzle_promises::exception::Throws;
use guzzle_psr7::Request;
use guzzle_psr7::exception::TIMEOUT_EXCEPTION;
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::utils::{stream_for, stream_to_value};
use php2rs_compatibility_tools::curl::constants::{
    CURL_VERSION_HTTP2, CURL_VERSION_HTTP3, CURL_VERSION_SSL, CURLAUTH_DIGEST,
    CURLE_ABORTED_BY_CALLBACK, CURLE_OPERATION_TIMEOUTED, CURLE_WRITE_ERROR, CURLOPT_HTTPAUTH,
    CURLOPT_USERPWD,
};
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Value};
use php2rs_guzzle_guzzle::exception;
use php2rs_guzzle_guzzle::handler::CurlHandler;
use php2rs_guzzle_guzzle::handler::curl_factory::CurlFactoryInterface as _;
use php2rs_guzzle_guzzle::handler::easy_handle::EasyRef;
use php2rs_guzzle_guzzle::php::{self, as_request, as_response, callable};
use php2rs_guzzle_guzzle::transfer_stats::as_transfer_stats;
use psr_http_message::{MessageInterface as _, ResponseInterface};
use rstest::rstest;

use super::headers::receive;
use super::proxy::proxy;
use super::retry::{FAILED_REWIND, easy_of, put_test, restart};
use super::{
    CurlFactory, REQUEST_EXCEPTION, URL, assert_invalid, curl_version, factory, finish, no_retry,
    raw_options,
};
use crate::server::{Part, Queued, Server};
use crate::support::{
    Calls, arr, expect_thrown, get, list, new_response, previous_class, response, same_object,
    same_request, same_response, status, strings, throwable, transfer_exception,
};

const RESPONSE_EXCEPTION: &str = "GuzzleHttp\\Exception\\ResponseException";
const TRANSFER_EXCEPTION: &str = "GuzzleHttp\\Exception\\TransferException";
const NETWORK_TIMEOUT: &str = "GuzzleHttp\\Exception\\NetworkTimeoutException";
const CREATE_FAILED: &str = "An error was encountered while creating the response";
const ON_HEADERS_FAILED: &str = "An error was encountered during the on_headers event";
const CUT_OFF: &str =
    "cURL error 0: The connection closed before a complete response header block was received";

const OK: &str = "HTTP/1.1 200 OK\r\n";
const UNAUTHORIZED: &str = "HTTP/1.1 401 Unauthorized\r\n";
const NEGOTIATE: &str = "WWW-Authenticate: Negotiate\r\n";
const CHALLENGE: [&str; 3] = [UNAUTHORIZED, NEGOTIATE, "\r\n"];
const SWITCH_TO_H2C: [&str; 3] = [
    "HTTP/1.1 101 Switching Protocols\r\n",
    "Upgrade: h2c\r\n",
    "\r\n",
];

/// The handle of `new Request('GET', Server::$url)`.
#[track_caller]
fn easy_get(factory: &CurlFactory, options: &PhpArray) -> EasyRef {
    factory.create(&get(URL), options).unwrap()
}

/// The easy handle after these lines.
#[track_caller]
fn received(options: &PhpArray, lines: &[&str]) -> EasyRef {
    let easy = easy_get(&factory(1), options);
    receive(&easy, lines);
    easy
}

/// The status of `$easy->response`.
fn status_of(easy: &EasyRef) -> Option<i64> {
    let easy = easy.lock();
    easy.response
        .as_ref()
        .map(ResponseInterface::get_status_code)
}

#[track_caller]
fn assert_headers(easy: &EasyRef, expected: &[&str]) {
    let expected: Vec<_> = expected.iter().copied().map(PhpString::from).collect();
    assert_eq!(easy.lock().headers, expected);
}

#[track_caller]
fn assert_trailers(easy: &EasyRef, expected: &[&str]) {
    let expected: Vec<_> = expected.iter().copied().map(PhpString::from).collect();
    assert_eq!(easy.lock().trailers, expected);
}

/// The statuses that `on_headers` was called with.
fn statuses(calls: &Calls) -> Vec<i64> {
    let calls = calls.all();
    calls
        .iter()
        .map(|arguments| status(&arguments[0]))
        .collect()
}

/// `['on_headers' => ...]` with a callback that returns nothing.
fn on_headers(calls: &Calls) -> PhpArray {
    arr([("on_headers", calls.returning(Value::Null))])
}

/// `$header($easy->handle, "\r\n")`, whose result ends the transfer.
#[track_caller]
fn refuse(easy: &EasyRef, header: &Value) {
    let handle = easy.lock().handle().unwrap().to_value();
    let result = php::call(header, &[handle, Value::from("\r\n")]).unwrap();
    assert_eq!(result, Value::Int(-1));
}

fn url(server: &Server) -> String {
    format!("http://127.0.0.1:{}/", server.port())
}

/// `(new CurlHandler())($request, $options)->wait()`.
fn run(request: &Request, options: &PhpArray) -> Throws<Value> {
    let handler = CurlHandler::new(&PhpArray::new())?;
    handler.invoke(request, options)?.wait(true)
}

#[test]
fn test_rejects_promise_when_create_response_fails() {
    let server = Server::start();
    server.queue([Queued::Response {
        status: 999,
        reason: "Incorrect".to_owned(),
        headers: vec![("X-Foo".to_owned(), vec!["bar".to_owned()])],
        body: b"abc 123".to_vec(),
    }]);
    let called = Calls::new();
    let stats = Calls::new();
    let mut options = on_headers(&called);
    options.insert("on_stats", stats.returning(Value::Null));

    let result = run(&get(&url(&server)), &options);

    let thrown = expect_thrown(result, REQUEST_EXCEPTION, CREATE_FAILED);
    assert_eq!(called.count(), 0);
    assert!(!exception::instance_of(&thrown, RESPONSE_EXCEPTION));
    let previous = transfer_exception(&thrown).get_previous().unwrap();
    assert!(exception::instance_of(previous, "RuntimeException"));
    let stats = stats.argument(0, 0);
    let stats = as_transfer_stats(&stats).unwrap();
    assert!(!stats.has_response());
    for key in ["http_code", "header_size", "content_type"] {
        assert_eq!(stats.get_handler_stats().get(&key.into()), None, "{key}");
    }
}

#[test]
fn test_create_response_failure_does_not_expose_stale_curl_response() {
    let factory = factory(1);
    let easy = easy_get(&factory, &PhpArray::new());
    let message = "Status code must be an integer value between 1xx and 5xx.";
    let failure = throwable("InvalidArgumentException", message);
    {
        let mut easy = easy.lock();
        easy.response = Some(response(100));
        easy.errno = CURLE_WRITE_ERROR;
        easy.failures.create_response = Some(failure.clone());
    }
    let result = finish(&no_retry, &easy, &factory);
    let thrown = expect_thrown(result, REQUEST_EXCEPTION, CREATE_FAILED);
    assert!(!exception::instance_of(&thrown, RESPONSE_EXCEPTION));
    assert!(same_object(
        &failure,
        transfer_exception(&thrown).get_previous()
    ));
}

#[rstest]
#[case("on_headers")]
fn test_ensures_on_headers_is_callable(#[case] option: &str) {
    assert_option_is_callable(option);
}

#[rstest]
#[case("on_trailers")]
fn test_ensures_on_trailers_is_callable(#[case] option: &str) {
    assert_option_is_callable(option);
}

#[track_caller]
fn assert_option_is_callable(option: &str) {
    let result = run(&get(URL), &strings(&[(option, "error!")]));
    expect_thrown(result, "InvalidArgumentException", "");
}

#[test]
fn test_ignores_interim1xx_and_invokes_on_headers_once_for_final_response() {
    let calls = Calls::new();
    let factory = factory(1);
    let easy = easy_get(&factory, &on_headers(&calls));
    receive(
        &easy,
        &[
            "HTTP/1.1 103 Early Hints\r\n",
            "Link: </style.css>; rel=preload\r\n",
            "\r\n",
        ],
    );
    assert_eq!(status_of(&easy), None);
    assert_eq!(calls.count(), 0);
    receive(&easy, &[OK, "Content-Length: 0\r\n", "\r\n"]);
    assert_eq!(status_of(&easy), Some(200));
    assert_eq!(statuses(&calls), [200]);
}

#[test]
fn test_keeps101_and_invokes_on_headers() {
    let calls = Calls::new();
    let lines = [
        "HTTP/1.1 101 Switching Protocols\r\n",
        "Upgrade: websocket\r\n",
        "\r\n",
    ];
    let easy = received(&on_headers(&calls), &lines);
    assert_eq!(status_of(&easy), Some(101));
    assert_eq!(statuses(&calls), [101]);
}

/// `new Request('GET', $uri, [], null, $version)`.
fn request(uri: &str, version: &str) -> Request {
    let headers = PhpArray::new();
    Request::new(b"GET", uri, &headers, None, version.as_bytes()).unwrap()
}

#[test]
fn test_ignores_cleartext_http2_upgrade101_and_invokes_on_headers_for_the_response() {
    let calls = Calls::new();
    let factory = factory(1);
    let easy = factory
        .create(&request(URL, "2.0"), &on_headers(&calls))
        .unwrap();
    receive(&easy, &SWITCH_TO_H2C);
    assert_eq!(status_of(&easy), None);
    assert_eq!(calls.count(), 0);
    receive(&easy, &["HTTP/2 200 \r\n", "\r\n"]);
    assert_eq!(status_of(&easy), Some(200));
    assert_eq!(statuses(&calls), [200]);
}

#[test]
fn test_ignores_cleartext_http2_upgrade101_of_http3_request_through_proxy() {
    let features = CURL_VERSION_HTTP3 | CURL_VERSION_HTTP2 | CURL_VERSION_SSL;
    curl_version("7.88.0", features);
    let request = request("http://example.com", "3.0");
    let options = proxy("http://proxy.example.com:8080");
    let easy = factory(1).create(&request, &options).unwrap();
    receive(&easy, &SWITCH_TO_H2C);
    // libcurl asks for the upgrade to the HTTP/2 it falls back to
    assert_eq!(status_of(&easy), None);
}

#[rstest]
#[case::http_1_1_request("http://example.com", "1.1")]
#[case::https_request("https://example.com", "2.0")]
fn test_keeps101_of_h2c_upgrade_that_libcurl_does_not_request(
    #[case] uri: &str,
    #[case] version: &str,
) {
    let easy = easy_of(&factory(1), &request(uri, version));
    receive(&easy, &SWITCH_TO_H2C);
    assert_eq!(status_of(&easy), Some(101));
}

#[test]
fn test_unfolds_response_header_lines() {
    let lines = [OK, "X-Foo: bar\r\n", " Set-Cookie: a=b\r\n", "\r\n"];
    let easy = received(&PhpArray::new(), &lines);
    let headers = easy.lock().response.as_ref().unwrap().get_headers();
    let value = PhpString::from("bar Set-Cookie: a=b");
    assert_eq!(headers, [(PhpString::from("X-Foo"), vec![value])]);
}

const TRAILERS: [&str; 4] = [
    "X-Mixed-Case: Foo\r\n",
    "x-empty:\r\n",
    "x-dup: 1\r\n",
    "x-dup: 2\r\n",
];

#[rstest]
#[case::http_2_trailer_fields(
    &["HTTP/2 200 \r\n", "content-type: text/plain\r\n", "\r\n"],
    &["HTTP/2 200", "content-type: text/plain"]
)]
#[case::http_1_1_chunked_trailer_fields(
    &[OK, "Transfer-Encoding: chunked\r\n", "\r\n"],
    &["HTTP/1.1 200 OK", "Transfer-Encoding: chunked"]
)]
fn test_preserves_headers_when_trailer_fields_arrive(
    #[case] lines: &[&str],
    #[case] expected: &[&str],
) {
    let easy = received(&PhpArray::new(), &[lines, &TRAILERS].concat());
    assert_eq!(status_of(&easy), Some(200));
    assert_headers(&easy, expected);
}

const WITH_CHECKSUM: [&str; 4] = [OK, "Content-Length: 0\r\n", "\r\n", "x-checksum: abc\r\n"];

#[test]
fn test_blank_line_after_trailer_fields_is_a_no_op() {
    let calls = Calls::new();
    let factory = factory(1);
    let easy = easy_get(&factory, &on_headers(&calls));
    receive(&easy, &WITH_CHECKSUM);
    let created = easy.lock().response.clone().unwrap();
    receive(&easy, &["\r\n"]);
    {
        let easy = easy.lock();
        assert!(same_response(&created, easy.response.as_ref()));
        assert_eq!(easy.failures.create_response, None);
    }
    assert_eq!(calls.count(), 1);
    let result = finish(&no_retry, &easy, &factory).unwrap();
    assert_eq!(status(&result), 200);
}

#[test]
fn test_classifies_trailer_fields_after_interim1xx_response() {
    let calls = Calls::new();
    let interim = [
        "HTTP/1.1 103 Early Hints\r\n",
        "Link: </style.css>; rel=preload\r\n",
        "\r\n",
    ];
    let lines = [&interim[..], &WITH_CHECKSUM].concat();
    let easy = received(&on_headers(&calls), &lines);
    assert_eq!(statuses(&calls), [200]);
    assert_headers(&easy, &["HTTP/1.1 200 OK", "Content-Length: 0"]);
}

/// A response that the next one replaces, with a trailer field.
fn superseded() -> Vec<&'static str> {
    [&CHALLENGE[..], &["x-early: 1\r\n"], &WITH_CHECKSUM].concat()
}

#[test]
fn test_discards_intermediate_response_state_when_a_new_header_block_starts() {
    let easy = received(&PhpArray::new(), &superseded());
    assert_eq!(status_of(&easy), Some(200));
    assert_headers(&easy, &["HTTP/1.1 200 OK", "Content-Length: 0"]);
}

#[rstest]
#[case::well_formed(OK)]
#[case::lower_case("http/1.1 200 ok\r\n")]
#[case::no_version("HTTP/foo: bar\r\n")]
#[case::no_space_after_the_status_code("HTTP/1.1 200OK\r\n")]
fn test_does_not_return_earlier_response_when_next_header_block_is_cut_off(
    #[case] status_line: &str,
) {
    let factory = factory(1);
    let easy = easy_get(&factory, &PhpArray::new());
    receive(&easy, &CHALLENGE);
    receive(&easy, &[status_line]);
    expect_thrown(
        finish(&no_retry, &easy, &factory),
        TRANSFER_EXCEPTION,
        CUT_OFF,
    );
}

#[rstest]
#[case::switching_protocols(&SWITCH_TO_H2C)]
#[case::authentication_challenge(&CHALLENGE)]
#[case::authentication_challenge_with_a_trailer(&[UNAUTHORIZED, NEGOTIATE, "\r\n", "Foo: bar\r\n"])]
fn test_does_not_attach_earlier_response_when_next_header_block_times_out(
    #[case] earlier: &[&str],
) {
    let factory = factory(1);
    let easy = easy_get(&factory, &PhpArray::new());
    receive(&easy, earlier);
    receive(&easy, &[OK]);
    easy.lock().errno = CURLE_OPERATION_TIMEOUTED;
    expect_thrown(finish(&no_retry, &easy, &factory), NETWORK_TIMEOUT, "");
}

/// The rejection has the 401 response.
#[track_caller]
fn assert_challenge_attached(factory: &CurlFactory, easy: &EasyRef, message: &str) {
    let result = finish(&no_retry, easy, factory);
    let thrown = expect_thrown(result, RESPONSE_EXCEPTION, message);
    let response = transfer_exception(&thrown).get_response().unwrap();
    assert_eq!(response.get_status_code(), 401);
}

#[test]
fn test_attaches_earlier_response_when_body_rewind_fails_after_next_header_block_began() {
    let factory = factory(1);
    let easy = easy_of(&factory, &put_test(&[]));
    receive(&easy, &CHALLENGE);
    receive(&easy, &[OK]);
    easy.lock().errno = FAILED_REWIND;
    assert_challenge_attached(
        &factory,
        &easy,
        "The server issued an authentication challenge after the request body had already been \
         sent",
    );
}

#[rstest]
#[case::nothing(&[])]
#[case::a_blank_line(&["\r\n"])]
fn test_does_not_return_earlier_response_when_restarted_request_goes_unanswered(
    #[case] later: &[&str],
) {
    let factory = factory(1);
    let stats = Calls::new();
    let options = arr([("on_stats", stats.returning(Value::Null))]);
    let easy = easy_get(&factory, &options);
    receive(&easy, &CHALLENGE);
    restart(&easy);
    receive(&easy, later);
    expect_thrown(
        finish(&no_retry, &easy, &factory),
        TRANSFER_EXCEPTION,
        CUT_OFF,
    );
    let stats = stats.argument(0, 0);
    assert!(!as_transfer_stats(&stats).unwrap().has_response());
}

#[test]
fn test_does_not_attach_earlier_response_when_restarted_request_times_out() {
    let factory = factory(1);
    let easy = easy_get(&factory, &PhpArray::new());
    receive(&easy, &CHALLENGE);
    restart(&easy);
    easy.lock().errno = CURLE_OPERATION_TIMEOUTED;
    expect_thrown(finish(&no_retry, &easy, &factory), NETWORK_TIMEOUT, "");
}

#[test]
fn test_does_not_attach_challenge_when_authenticated_request_times_out() {
    let server = Server::start();
    server.queue([Queued::Raw(vec![Part::Delay(10_000)])]);
    let stats = Calls::new();
    let mut options = raw_options(vec![
        (CURLOPT_HTTPAUTH, CURLAUTH_DIGEST.into()),
        (CURLOPT_USERPWD, "me:test".into()),
    ]);
    options.insert("timeout", Value::Int(1));
    options.insert("on_stats", stats.returning(Value::Null));
    let uri = format!("{}secure/by-digest/qop-auth/", url(&server));
    expect_thrown(run(&get(&uri), &options), NETWORK_TIMEOUT, "");
    let stats = stats.argument(0, 0);
    assert!(!as_transfer_stats(&stats).unwrap().has_response());
    // The authenticated request passed the digest firewall
    assert_eq!(server.requests().len(), 1);
}

#[rstest]
#[case::curl_error_65(FAILED_REWIND, None)]
#[case::seek_failure(CURLE_ABORTED_BY_CALLBACK, Some("RuntimeException"))]
#[case::seek_timeout(CURLE_ABORTED_BY_CALLBACK, Some(TIMEOUT_EXCEPTION))]
fn test_attaches_earlier_response_when_body_rewind_fails_after_restart(
    #[case] errno: i64,
    #[case] failure: Option<&str>,
) {
    let factory = factory(1);
    let easy = easy_of(&factory, &put_test(&[]));
    receive(&easy, &CHALLENGE);
    restart(&easy);
    {
        let mut easy = easy.lock();
        easy.errno = errno;
        let exception = failure.map(|class| throwable(class, "while seeking"));
        if failure == Some(TIMEOUT_EXCEPTION) {
            easy.failures.body_rewind_timeout = exception;
        } else {
            easy.failures.body_rewind = exception;
        }
    }
    assert_challenge_attached(&factory, &easy, "");
}

#[test]
fn test_returns_later_response_when_restarted_request_is_answered() {
    let factory = factory(1);
    let easy = easy_get(&factory, &PhpArray::new());
    receive(&easy, &CHALLENGE);
    restart(&easy);
    receive(&easy, &[OK, "Content-Length: 0\r\n", "\r\n"]);
    let result = finish(&no_retry, &easy, &factory).unwrap();
    assert_eq!(status(&result), 200);
}

#[test]
fn test_attaches_later_response_when_on_headers_rejects_it_after_restart() {
    let factory = factory(1);
    let callback = callable(|arguments| {
        if status(&arguments[0]) == 200 {
            return Err(throwable("RuntimeException", "test"));
        }
        Ok(Value::Null)
    });
    let easy = easy_get(&factory, &arr([("on_headers", callback)]));
    receive(&easy, &CHALLENGE);
    restart(&easy);
    let header = receive(&easy, &[OK]);
    refuse(&easy, &header);
    easy.lock().errno = CURLE_WRITE_ERROR;
    let result = finish(&no_retry, &easy, &factory);
    let thrown = expect_thrown(result, RESPONSE_EXCEPTION, ON_HEADERS_FAILED);
    let response = transfer_exception(&thrown).get_response().unwrap();
    assert_eq!(response.get_status_code(), 200);
}

#[test]
fn test_returns_response_of_custom_handle_factory_after_restart() {
    let factory = factory(1);
    let easy = easy_get(&factory, &PhpArray::new());
    // The header callback of a custom factory does not note the redirect
    // time
    easy.lock().response = Some(response(200));
    restart(&easy);
    let result = finish(&no_retry, &easy, &factory).unwrap();
    assert_eq!(status(&result), 200);
}

/// `['on_trailers' => ...]` with a callback that returns nothing.
fn on_trailers(calls: &Calls) -> PhpArray {
    arr([("on_trailers", calls.returning(Value::Null))])
}

#[test]
fn test_does_not_start_fresh_header_block_for_indented_http_trailer_line() {
    let calls = Calls::new();
    let mut options = on_headers(&calls);
    options.insert("on_trailers", callable(|_| Ok(Value::Null)));
    let lines = [
        OK,
        "Content-Type: text/plain\r\n",
        "\r\n",
        " HTTP/1.1 204 No Content\r\n",
        "Foo: bar\r\n",
        "\r\n",
    ];
    let easy = received(&options, &lines);
    assert_eq!(easy.lock().failures.create_response, None);
    assert_eq!(calls.count(), 1);
    assert_headers(&easy, &["HTTP/1.1 200 OK", "Content-Type: text/plain"]);
    assert_eq!(status_of(&easy), Some(200));
    assert_trailers(&easy, &["Foo: bar"]);
}

#[test]
fn test_collects_trailer_fields_in_wire_order() {
    let lines = ["HTTP/2 200 \r\n", "content-type: text/plain\r\n", "\r\n"];
    let factory = factory(1);
    let easy = easy_get(&factory, &on_trailers(&Calls::new()));
    receive(&easy, &lines);
    assert_trailers(&easy, &[]);
    receive(&easy, &TRAILERS);
    receive(&easy, &["\r\n"]);
    let expected = ["X-Mixed-Case: Foo", "x-empty:", "x-dup: 1", "x-dup: 2"];
    assert_trailers(&easy, &expected);
}

#[test]
fn test_discards_malformed_trailer_lines() {
    let lines = [
        OK,
        "Transfer-Encoding: chunked\r\n",
        "\r\n",
        "X-Checksum: abc\r\n",
        ": pseudo\r\n",
        " Bad-Leading-Space: value\r\n",
        "Bad Name: value\r\n",
        "Bad\tName: value\r\n",
        "Bad/Name: value\r\n",
        "Bad\x01Name: value\r\n",
        "Bad: value\0\r\n",
        "Bad: value\rmore\r\n",
        "Bad: value\nmore\r\n",
        "Bad: value\x7F\r\n",
        " folded-continuation\r\n",
        "junk-no-colon\r\n",
        "X-Valid-After: ok\r\n",
        "\r\n",
    ];
    let easy = received(&on_trailers(&Calls::new()), &lines);
    assert_eq!(easy.lock().failures.create_response, None);
    assert_trailers(&easy, &["X-Checksum: abc", "X-Valid-After: ok"]);
}

#[test]
fn test_discards_intermediate_trailer_fields_when_a_new_header_block_starts() {
    let easy = received(&on_trailers(&Calls::new()), &superseded());
    assert_trailers(&easy, &["x-checksum: abc"]);
}

#[test]
fn test_trailers_stay_empty_for_responses_without_trailer_fields() {
    let lines = ["HTTP/2 200 \r\n", "x-status: 12\r\n", "\r\n"];
    let easy = received(&on_trailers(&Calls::new()), &lines);
    assert_trailers(&easy, &[]);
    let response = easy.lock().response.clone().unwrap();
    let line = response.get_header_line(b"x-status");
    assert_eq!(line, PhpString::from("12"));
}

/// A server that answers with `X-Foo: bar` and `abc 123`.
fn abc_server() -> Server {
    let server = Server::start();
    server.enqueue(&[new_response(200, &[("X-Foo", "bar")], "abc 123")]);
    server
}

/// A transfer whose `on_headers` throws `new $class('test')`.
#[track_caller]
fn fail_on_headers(request: &Request, class: &'static str, mut options: PhpArray) -> Value {
    let callback = callable(move |_| Err(throwable(class, "test")));
    options.insert("on_headers", callback);
    let result = run(request, &options);
    expect_thrown(result, REQUEST_EXCEPTION, ON_HEADERS_FAILED)
}

#[test]
fn test_rejects_promise_when_on_headers_fails() {
    let server = abc_server();
    fail_on_headers(&get(&url(&server)), "Exception", PhpArray::new());
}

#[test]
fn test_rejects_promise_when_on_headers_throws_throwable() {
    let server = abc_server();
    let thrown = fail_on_headers(&get(&url(&server)), "Error", PhpArray::new());
    assert_eq!(previous_class(&thrown).as_deref(), Some("Error"));
}

#[test]
fn test_invokes_on_stats_when_on_headers_fails() {
    let server = abc_server();
    let request = get(&url(&server));
    let stats = Calls::new();
    let options = arr([("on_stats", stats.returning(Value::Null))]);
    fail_on_headers(&request, "RuntimeException", options);
    let stats = stats.argument(0, 0);
    let stats = as_transfer_stats(&stats).unwrap();
    assert_eq!(stats.get_response().unwrap().get_status_code(), 200);
    assert!(same_request(&request, stats.get_request()));
    let effective = stats.get_effective_uri().to_php_string();
    assert_eq!(effective, PhpString::from(url(&server).as_str()));
    assert!(matches!(stats.get_handler_error_data(), Value::Int(_)));
}

#[test]
fn test_successfully_calls_on_headers_before_writing_to_sink() {
    let server = abc_server();
    let request = get(&url(&server));
    let calls = Calls::new();
    let inner = stream_for("".into(), &PhpArray::new()).unwrap();
    let sink = {
        let target = Arc::clone(&inner);
        let calls = calls.clone();
        let methods = FnMethods::new().write(move |data| {
            assert_eq!(calls.count(), 1);
            target.write(data)
        });
        FnStream::decorate(&inner, methods)
    };
    let mut options = on_headers(&calls);
    options.insert("sink", stream_to_value(sink));

    let result = run(&request, &options).unwrap();

    let foo = |response: &Value| {
        let response = as_response(response).unwrap();
        response.get_header_line(b"X-Foo").to_string()
    };
    assert_eq!(foo(&calls.argument(0, 0)), "bar");
    let given = calls.argument(0, 1);
    assert!(same_request(&request, as_request(&given).unwrap()));
    assert_eq!(status(&result), 200);
    assert_eq!(foo(&result), "bar");
    let body = as_response(&result)
        .unwrap()
        .get_body()
        .to_php_string()
        .unwrap();
    assert_eq!(body, PhpString::from("abc 123"));
}

#[test]
fn test_rejects_non_callable_on_trailers() {
    let options = arr([("on_trailers", Value::Bool(false))]);
    assert_invalid(
        "http://example.com",
        &options,
        &["on_trailers must be callable"],
    );
}

/// The arguments of `on_trailers` after a transfer with these lines, and
/// the response.
#[track_caller]
fn trailers_of(request: &Request, lines: &[&str]) -> (Vec<Value>, Value) {
    let calls = Calls::new();
    let factory = factory(1);
    let easy = factory.create(request, &on_trailers(&calls)).unwrap();
    receive(&easy, lines);
    let result = finish(&no_retry, &easy, &factory).unwrap();
    (calls.all().concat(), result)
}

#[test]
fn test_invokes_on_trailers_with_parsed_trailer_fields() {
    let request = get(URL);
    let lines = [
        OK,
        "Content-Length: 0\r\n",
        "\r\n",
        "x-dup: 1\r\n",
        "X-Mixed-Case: Foo\r\n",
        "x-dup: 2\r\n",
        "x-empty:\r\n",
    ];
    let (arguments, result) = trailers_of(&request, &lines);
    let [trailers, response, given] = &arguments[..] else {
        panic!("on_trailers got {arguments:?}");
    };
    let expected = arr([
        ("x-dup", list(&["1", "2"])),
        ("x-mixed-case", list(&["Foo"])),
        ("x-empty", list(&[""])),
    ]);
    assert_eq!(*trailers, Value::Array(expected));
    assert!(same_response(
        as_response(&result).unwrap(),
        as_response(response)
    ));
    assert!(same_request(&request, as_request(given).unwrap()));
}

#[test]
fn test_on_trailers_does_not_expose_malformed_trailer_fields() {
    let lines = [
        OK,
        "Content-Type: text/plain\r\n",
        "\r\n",
        "x-valid: ok\r\n",
        "Bad: value\0\r\n",
        " Bad-Leading-Space: value\r\n",
        "\r\n",
    ];
    let (arguments, _) = trailers_of(&get(URL), &lines);
    let expected = arr([("x-valid", list(&["ok"]))]);
    assert_eq!(arguments[0], Value::Array(expected));
}

#[test]
fn test_groups_trailer_field_names_case_insensitively() {
    let lines = [
        OK,
        "Content-Type: text/plain\r\n",
        "\r\n",
        "X-A: 1\r\n",
        "x-b: only\r\n",
        "x-a: 2\r\n",
        "X-A: 3\r\n",
        "X-Empty:\r\n",
        "\r\n",
    ];
    let (arguments, _) = trailers_of(&get(URL), &lines);
    let expected = arr([
        ("x-a", list(&["1", "2", "3"])),
        ("x-b", list(&["only"])),
        ("x-empty", list(&[""])),
    ]);
    assert_eq!(arguments[0], Value::Array(expected));
}

#[test]
fn test_does_not_retain_trailers_without_on_trailers_callback() {
    let lines = [
        OK,
        "Content-Type: text/plain\r\n",
        "\r\n",
        "Foo: bar\r\n",
        "\r\n",
    ];
    let easy = received(&PhpArray::new(), &lines);
    assert_trailers(&easy, &[]);
    assert_eq!(status_of(&easy), Some(200));
    let response = easy.lock().response.clone().unwrap();
    let line = response.get_header_line(b"Content-Type");
    assert_eq!(line, PhpString::from("text/plain"));
}

#[test]
fn test_treats_null_on_trailers_as_absent() {
    let options = arr([("on_trailers", Value::Null)]);
    let easy = received(&options, &[OK, "\r\n", "Foo: bar\r\n", "\r\n"]);
    assert_trailers(&easy, &[]);
}
