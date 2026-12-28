//! Sending a request again when libcurl could not.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use guzzle_promises::PromiseRef;
use guzzle_promises::create::promise_for;
use guzzle_promises::exception::Throws;
use guzzle_psr7::Request;
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::no_seek_stream::NoSeekStream;
use guzzle_psr7::utils::stream_for;
use php2rs_compatibility_tools::curl::constants::{
    CURLAUTH_ANY, CURLAUTH_DIGEST, CURLE_ABORTED_BY_CALLBACK, CURLE_TOO_MANY_REDIRECTS,
    CURLINFO_REDIRECT_TIME, CURLOPT_FOLLOWLOCATION, CURLOPT_HTTPAUTH, CURLOPT_MAXREDIRS,
    CURLOPT_READFUNCTION, CURLOPT_RETURNTRANSFER, CURLOPT_USERPWD,
};
use php2rs_compatibility_tools::curl::{
    CurlHandle, curl_exec, curl_getinfo, curl_init, curl_setopt,
};
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Value};
use php2rs_guzzle_guzzle::handler::curl_factory::{self, CurlFactory, CurlFactoryInterface as _};
use php2rs_guzzle_guzzle::handler::easy_handle::EasyRef;
use php2rs_guzzle_guzzle::handler::{CurlHandler, MockHandler};
use php2rs_guzzle_guzzle::php::{self, as_request, request_value};
use php2rs_guzzle_guzzle::transfer_stats::as_transfer_stats;
use psr_http_message::{MessageInterface as _, Stream};
use rstest::rstest;

use super::headers::receive;
use super::progress::call_progress;
use super::{REQUEST_EXCEPTION, URL, curl, factory, finish, no_retry, raw, raw_options};
use crate::server::Server;
use crate::support::{
    Calls, arr, expect_thrown, get, mock as mock_handler, new_response, response, same_response,
    status, strings, throwable, thrown_message, transfer_exception,
};

const RESPONSE_EXCEPTION: &str = "GuzzleHttp\\Exception\\ResponseException";
/// libcurl's `CURL_READFUNC_ABORT`.
pub(super) const ABORT: i64 = 0x1000_0000;
/// libcurl's `CURLE_SEND_FAIL_REWIND`.
pub(super) const FAILED_REWIND: i64 = 65;

/// `Utils::streamFor($contents)`.
pub(super) fn stream(contents: &str) -> Stream {
    stream_for(contents.into(), &PhpArray::new()).unwrap()
}

/// A stream that does not know its size.
pub(super) fn unsized_stream(contents: &str, methods: FnMethods) -> Stream {
    FnStream::decorate(&stream(contents), methods.get_size(|| Ok(None)))
}

/// `new Request('PUT', Server::$url, $headers, $body)`.
pub(super) fn put(headers: &[(&str, &str)], body: Stream) -> Request {
    let headers = strings(headers);
    Request::new(b"PUT", URL.as_bytes(), &headers, Some(body.into()), b"1.1").unwrap()
}

pub(super) fn put_test(headers: &[(&str, &str)]) -> Request {
    put(headers, stream("test"))
}

/// `$factory->create($request, [])`.
#[track_caller]
pub(super) fn easy_of(factory: &CurlFactory, request: &Request) -> EasyRef {
    factory.create(request, &PhpArray::new()).unwrap()
}

/// Finishes with a handler that answers 200: the status, and whether the
/// request was sent again.
#[track_caller]
fn finish_with_retry(factory: &CurlFactory, easy: &EasyRef) -> (i64, bool) {
    let is_called = Cell::new(false);
    let retry = |_: &Request, _: &PhpArray| -> Throws<PromiseRef> {
        is_called.set(true);
        Ok(promise_for(php::response_value(response(200))))
    };
    let result = finish(&retry, easy, factory).unwrap();
    (status(&result), is_called.get())
}

/// `$read($easy->handle, null, $length)`.
#[track_caller]
pub(super) fn read(easy: &EasyRef, length: i64) -> Value {
    let callback = curl(CURLOPT_READFUNCTION).unwrap();
    let handle = easy.lock().handle().unwrap().to_value();
    php::call(&callback, &[handle, Value::Null, Value::Int(length)]).unwrap()
}

/// `self::createRedirectedHandle()`: libcurl moves the redirect time when it
/// restarts a request, so a handle that followed a redirect stands in for
/// a restarted one.
fn redirected_handle() -> CurlHandle {
    let server = Server::start();
    let url = format!("http://127.0.0.1:{}/", server.port());
    let redirect = new_response(302, &[("Location", &url)], "");
    server.enqueue(&[redirect, response(200)]);
    let handle = curl_init(Some(&PhpString::from(url.as_str()))).unwrap();
    for option in [CURLOPT_FOLLOWLOCATION, CURLOPT_RETURNTRANSFER] {
        assert!(curl_setopt(&handle, option, &Value::Bool(true)).unwrap());
    }
    curl_exec(&handle).unwrap();
    let time = curl_getinfo(&handle, Some(CURLINFO_REDIRECT_TIME));
    assert!(matches!(time, Value::Float(time) if time > 0.0));
    handle
}

/// The easy handle gets a handle that has restarted its request.
pub(super) fn restart(easy: &EasyRef) {
    let handle = redirected_handle();
    easy.lock().handle = Some(handle);
}

#[test]
fn test_fails_when_cannot_rewind_retry_after_no_response() {
    let body = stream("abc");
    body.read(1).unwrap();
    let request = put(&[], NoSeekStream::new(body));
    let factory = factory(1);
    let easy = easy_of(&factory, &request);
    let message = "but attempting to rewind the request body failed";
    expect_thrown(
        finish(&no_retry, &easy, &factory),
        REQUEST_EXCEPTION,
        message,
    );
}

/// A body at offset 1 that notes when it is rewound.
fn rewindable(rewound: &Arc<AtomicBool>) -> Stream {
    let rewound = Arc::clone(rewound);
    let methods = FnMethods::new().tell(|| Ok(1)).rewind(move || {
        rewound.store(true, Ordering::Relaxed);
        Ok(())
    });
    unsized_stream("test", methods)
}

#[test]
fn test_retries_when_body_can_be_rewound() {
    let rewound = Arc::<AtomicBool>::default();
    let factory = factory(1);
    let easy = easy_of(&factory, &put(&[], rewindable(&rewound)));
    assert_eq!(finish_with_retry(&factory, &easy), (200, true));
    assert!(rewound.load(Ordering::Relaxed));
}

#[test]
fn test_retries_when_curl_resends_body_without_rewinding() {
    let body = unsized_stream("test", FnMethods::new());
    let factory = factory(1);
    let easy = easy_of(&factory, &put(&[], Arc::clone(&body)));
    assert_eq!(read(&easy, 2), Value::from("te"));
    restart(&easy);
    assert_eq!(read(&easy, 2), Value::Int(ABORT));
    assert_eq!(call_progress(&easy, [0.0; 4]), Value::Int(1));

    easy.lock().errno = CURLE_ABORTED_BY_CALLBACK;
    assert_eq!(finish_with_retry(&factory, &easy), (200, true));
    assert_eq!(body.tell().unwrap(), 0);
}

/// The transfer ends with the response in the exception and is not retried.
#[track_caller]
fn assert_response_exception(
    factory: &CurlFactory,
    easy: &EasyRef,
    expected: &guzzle_psr7::Response,
    messages: &[&str],
) -> String {
    let thrown = expect_thrown(finish(&no_retry, easy, factory), RESPONSE_EXCEPTION, "");
    let actual = transfer_exception(&thrown).get_response();
    assert!(same_response(expected, actual));
    let message = thrown_message(&thrown);
    for text in messages {
        assert!(message.contains(text), "{message}");
    }
    message
}

const SAME_CHALLENGE: &str =
    "The request was not retried because a retry replays the same challenge";

#[test]
fn test_fails_with_challenge_when_curl_resends_body_without_rewinding_after_interim_response() {
    let factory = factory(1);
    let body = unsized_stream("test", FnMethods::new());
    let easy = easy_of(&factory, &put(&[], body));
    assert_eq!(read(&easy, 2), Value::from("te"));
    receive(
        &easy,
        &[
            "HTTP/1.1 401 Unauthorized\r\n",
            "WWW-Authenticate: Basic realm=\"fixture\"\r\n",
            "\r\n",
        ],
    );
    let challenge = easy.lock().response.clone().unwrap();
    // The request that libcurl sends again draws interim responses of its
    // own before the body is read again
    restart(&easy);
    receive(
        &easy,
        &[
            "HTTP/1.1 103 Early Hints\r\n",
            "\r\n",
            "HTTP/1.1 100 Continue\r\n",
            "\r\n",
        ],
    );
    assert!(easy.lock().response.is_none());
    assert_eq!(read(&easy, 2), Value::Int(ABORT));

    easy.lock().errno = CURLE_ABORTED_BY_CALLBACK;
    let messages = ["cURL error 65", SAME_CHALLENGE];
    assert_response_exception(&factory, &easy, &challenge, &messages);
}

#[test]
fn test_allows_curl_to_resend_body_when_no_bytes_were_read() {
    let factory = factory(1);
    let easy = easy_of(&factory, &put(&[], unsized_stream("", FnMethods::new())));
    assert_eq!(read(&easy, 2), Value::from(""));
    restart(&easy);
    assert_eq!(read(&easy, 2), Value::from(""));
    assert!(!easy.lock().body_rewind_skipped);
}

#[test]
fn test_stops_curl_resending_body_that_was_read_to_its_declared_length() {
    let factory = factory(1);
    let body = unsized_stream("test", FnMethods::new());
    let easy = easy_of(&factory, &put(&[("Content-Length", "4")], body));
    assert_eq!(read(&easy, 4), Value::from("test"));
    restart(&easy);
    assert_eq!(read(&easy, 4), Value::Int(ABORT));
    assert!(easy.lock().body_rewind_skipped);
}

#[test]
fn test_holds_the_easy_handle_out_of_the_pool_until_the_retry_is_dispatched() {
    let factory = factory(1);
    let easy = easy_of(&factory, &get(URL));
    let is_held = Cell::new(false);
    let retry = |_: &Request, _: &PhpArray| -> Throws<PromiseRef> {
        is_held.set(easy.lock().handle.is_some());
        Ok(promise_for(php::response_value(response(200))))
    };
    let result = finish(&retry, &easy, &factory).unwrap();
    assert!(is_held.get());
    assert!(easy.lock().handle.is_none());
    assert_eq!(status(&result), 200);
}

/// Every attempt ends without a response and with `errno`; the third is the
/// last one.
#[track_caller]
fn assert_three_attempts(errno: i64) {
    let mock = Arc::<OnceLock<Arc<MockHandler>>>::default();
    let calls = Calls::new();
    let attempt = {
        let mock = Arc::clone(&mock);
        let factory = factory(1);
        calls.closure(move |arguments| {
            let [request, Value::Array(options)] = arguments else {
                panic!("not a handler's arguments");
            };
            let easy = factory.create(as_request(request).unwrap(), options)?;
            easy.lock().errno = errno;
            let mock = mock.get().unwrap();
            let retry = |request: &Request, options: &PhpArray| {
                mock.invoke(&request_value(request.clone()), options)
            };
            Ok(curl_factory::finish(&retry, &easy, &factory)?.to_value())
        })
    };
    let queue = [attempt.clone(), attempt.clone(), attempt];
    let mock = mock.get_or_init(|| mock_handler(&queue));
    let request = put(&[], unsized_stream("test", FnMethods::new()));
    let promise = mock
        .invoke(&request_value(request), &PhpArray::new())
        .unwrap();
    let result = promise.wait(true);
    assert_eq!(calls.count(), 3);
    let message = "The cURL request was retried 3 times";
    expect_thrown(result, REQUEST_EXCEPTION, message);
}

#[test]
fn test_fails_when_retry_more_than_three_times() {
    assert_three_attempts(0);
}

#[test]
fn test_retries_when_curl_reports_failed_rewind_errno() {
    let rewound = Arc::<AtomicBool>::default();
    let factory = factory(1);
    let easy = easy_of(&factory, &put(&[], rewindable(&rewound)));
    // Making the handle has rewound the body too
    rewound.store(false, Ordering::Relaxed);
    easy.lock().errno = FAILED_REWIND;
    assert_eq!(finish_with_retry(&factory, &easy), (200, true));
    assert!(rewound.load(Ordering::Relaxed));
}

#[test]
fn test_fails_after_three_retries_on_failed_rewind_errno() {
    assert_three_attempts(FAILED_REWIND);
}

#[test]
fn test_retries_failed_rewind_after_cleartext_http2_upgrade101() {
    let body = Some(stream("test").into());
    let request = Request::new(b"PUT", URL.as_bytes(), &PhpArray::new(), body, b"2.0").unwrap();
    let factory = factory(1);
    let easy = easy_of(&factory, &request);
    receive(
        &easy,
        &[
            "HTTP/1.1 101 Switching Protocols\r\n",
            "Upgrade: h2c\r\n",
            "\r\n",
        ],
    );
    // libcurl fails to rewind when it restarts the request after the
    // upgrade
    easy.lock().errno = FAILED_REWIND;
    assert_eq!(finish_with_retry(&factory, &easy), (200, true));
}

/// libcurl could not rewind the body after a response.
#[track_caller]
fn assert_rewind_not_retried(response: &guzzle_psr7::Response, message: &str) -> String {
    let factory = factory(1);
    let easy = easy_of(&factory, &put_test(&[]));
    {
        let mut easy = easy.lock();
        easy.errno = FAILED_REWIND;
        easy.response = Some(response.clone());
    }
    assert_response_exception(&factory, &easy, response, &["cURL error 65", message])
}

#[test]
fn test_does_not_retry_failed_rewind_when_challenge_response_was_received() {
    let challenge = [("WWW-Authenticate", "Digest realm=\"fixture\"")];
    assert_rewind_not_retried(&new_response(401, &challenge, ""), SAME_CHALLENGE);
}

#[test]
fn test_does_not_retry_failed_rewind_when_expectation_failed_response_was_received() {
    let message = assert_rewind_not_retried(
        &response(417),
        "The request was not retried because a retry replays the same response",
    );
    assert!(!message.contains("authentication challenge"), "{message}");
}

#[test]
fn test_streamed_upload_fails_fast_on_challenge_rewind() {
    let server = Server::start();
    let length = [("Content-Length", "1000000")];
    let url = format!(
        "http://127.0.0.1:{}/secure/by-digest/qop-auth/echo",
        server.port()
    );
    let body = Some(stream(&"a".repeat(1_000_000)).into());
    let request = Request::new(b"PUT", url.as_bytes(), &strings(&length), body, b"1.1").unwrap();
    let stats = Calls::new();
    let mut options = raw_options(vec![
        (CURLOPT_HTTPAUTH, CURLAUTH_ANY.into()),
        (CURLOPT_USERPWD, "me:test".into()),
    ]);
    options.insert("on_stats", stats.returning(Value::Null));

    let handler = CurlHandler::new(&PhpArray::new()).unwrap();
    let result = handler.invoke(&request, &options).unwrap().wait(true);

    let thrown = expect_thrown(result, RESPONSE_EXCEPTION, SAME_CHALLENGE);
    let response = transfer_exception(&thrown).get_response().unwrap();
    assert_eq!(
        psr_http_message::ResponseInterface::get_status_code(response),
        401
    );
    // The transfer failed on the first attempt, and no request passed the
    // digest firewall
    assert_eq!(stats.count(), 1);
    assert_eq!(server.requests().len(), 0);
}

const EXPECT: [(&str, &str); 1] = [("Expect", "100-Continue")];

#[test]
fn test_refuses_replay_of_expect_continue_request() {
    easy_of(&factory(1), &put_test(&EXPECT));
    assert_eq!(curl(CURLOPT_MAXREDIRS), Some(Value::Int(0)));
}

#[rstest]
#[case::no_expectation(&[], PhpArray::new())]
#[case::challenge_response_authentication(&EXPECT, raw(CURLOPT_HTTPAUTH, CURLAUTH_DIGEST))]
fn test_keeps_replay_of_request(#[case] headers: &[(&str, &str)], #[case] options: PhpArray) {
    factory(1).create(&put_test(headers), &options).unwrap();
    assert_eq!(curl(CURLOPT_MAXREDIRS), None);
}

#[test]
fn test_returns_expectation_failed_response_when_replay_was_refused() {
    let factory = factory(1);
    let stats = Calls::new();
    let options = arr([("on_stats", stats.returning(Value::Null))]);
    let easy = factory.create(&put_test(&EXPECT), &options).unwrap();
    let headers = [
        ("Content-Length", "5"),
        ("Content-Encoding", "gzip"),
        ("X-Foo", "bar"),
    ];
    // libcurl refuses to send the request again after a 417 response whose
    // body it discarded
    {
        let mut easy = easy.lock();
        easy.errno = CURLE_TOO_MANY_REDIRECTS;
        easy.response = Some(new_response(417, &headers, ""));
    }
    let result = finish(&no_retry, &easy, &factory).unwrap();

    assert_eq!(status(&result), 417);
    let response = php::as_response(&result).unwrap();
    let left = vec![(PhpString::from("X-Foo"), vec![PhpString::from("bar")])];
    assert_eq!(response.get_headers(), left);
    let stats = stats.argument(0, 0);
    let stats = as_transfer_stats(&stats).unwrap();
    assert!(same_response(response, stats.get_response()));
    assert_eq!(stats.get_handler_error_data(), &Value::Int(0));
}

#[test]
fn test_keeps_redirect_limit_error_when_response_is_not_expectation_failed() {
    let factory = factory(1);
    let challenge = [("WWW-Authenticate", "Digest realm=\"fixture\"")];
    let response = new_response(401, &challenge, "");
    let easy = easy_of(&factory, &put_test(&EXPECT));
    {
        let mut easy = easy.lock();
        easy.errno = CURLE_TOO_MANY_REDIRECTS;
        easy.response = Some(response.clone());
    }
    assert_response_exception(&factory, &easy, &response, &["cURL error 47"]);
}

#[test]
fn test_keeps_progress_failure_when_replay_was_refused() {
    let factory = factory(1);
    let easy = easy_of(&factory, &put_test(&EXPECT));
    {
        let mut easy = easy.lock();
        easy.errno = CURLE_TOO_MANY_REDIRECTS;
        easy.response = Some(response(417));
        easy.failures.progress = Some(throwable("RuntimeException", "progress failed"));
    }
    let message = "An error was encountered during the progress event";
    expect_thrown(
        finish(&no_retry, &easy, &factory),
        RESPONSE_EXCEPTION,
        message,
    );
}

#[test]
fn test_does_not_reapply_delay_on_failed_rewind_retry() {
    let factory = factory(1);
    let request = put(&[], stream("test"));
    let easy = factory
        .create(&request, &arr([("delay", Value::Int(1))]))
        .unwrap();
    easy.lock().errno = 65;
    let has_delay = Cell::new(None);
    let retry = |_: &Request, options: &PhpArray| -> Throws<PromiseRef> {
        has_delay.set(Some(options.contains_key(&Key::from("delay"))));
        Ok(promise_for(php::response_value(response(200))))
    };

    assert_eq!(status(&finish(&retry, &easy, &factory).unwrap()), 200);
    assert_eq!(has_delay.get(), Some(false));
}
