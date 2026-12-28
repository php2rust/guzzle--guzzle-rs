//! The tests of StreamHandlerTest.php on `on_stats`, `transport_sharing`
//! and the options the stream handler rejects. The tests that need PHP
//! 8.6's OpenSSL session API stay pending.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::utils::{stream_for, stream_to_value};
use php2rs_compatibility_tools::value::{Key, PhpArray, Thrown, Value};
use php2rs_guzzle_guzzle::exception::{CONNECT_EXCEPTION, INVALID_ARGUMENT_EXCEPTION, instance_of};
use php2rs_guzzle_guzzle::handler::StreamHandler;
use php2rs_guzzle_guzzle::php::{as_response, callable};
use php2rs_guzzle_guzzle::transfer_stats::as_transfer_stats;
use php2rs_guzzle_guzzle::transport_sharing;
use psr_http_message::{MessageInterface as _, RequestInterface as _, ResponseInterface as _};
use rstest::rstest;

use super::{default_handler, handler, new_response, request, request_with_body, run, serve, url};
use crate::factories::FnFactory;
use crate::server::Server;
use crate::support::{Calls, arr, expect_thrown, same_object, throwable};

/// A server with `new Response(200)`.
fn serve_200() -> Server {
    serve(&[new_response(200, &[], "")])
}

/// `$response->getStatusCode()` of a fulfilled transfer.
#[track_caller]
fn status(result: &Value) -> i64 {
    as_response(result).unwrap().get_status_code()
}

#[test]
fn test_invokes_on_stats_on_success() {
    let server = serve_200();
    let req = request("GET", &url(&server), &[]);
    let got_stats = Calls::new();
    let handler = default_handler();
    let options = arr([("on_stats", got_stats.returning(Value::Null))]);
    let response = run(&handler, &req, &options).unwrap();
    assert_eq!(status(&response), 200);
    let got_stats = got_stats.argument(0, 0);
    let got_stats = as_transfer_stats(&got_stats).unwrap();
    assert_eq!(got_stats.get_response().unwrap().get_status_code(), 200);
    assert_eq!(
        got_stats.get_effective_uri().to_php_string(),
        url(&server).as_str()
    );
    assert_eq!(
        got_stats.get_request().get_uri().to_php_string(),
        url(&server).as_str()
    );
    assert!(got_stats.get_transfer_time().unwrap() > 0.0);
}

/// An `on_stats` that counts its calls, checks `hasResponse()` and throws
/// `previous`.
fn on_stats_throwing(called: &Calls, previous: &Value) -> Value {
    let previous = previous.clone();
    called.closure(move |arguments| {
        assert!(as_transfer_stats(&arguments[0]).unwrap().has_response());
        Err(previous.clone())
    })
}

#[test]
fn test_on_stats_exception_escapes_on_success_without_wrapping() {
    let server = serve_200();
    let req = request("GET", &url(&server), &[]);
    let handler = default_handler();
    let previous = throwable("RuntimeException", "stats failed");
    let called = Calls::new();

    let options = arr([("on_stats", on_stats_throwing(&called, &previous))]);
    let e = run(&handler, &req, &options).unwrap_err();
    assert!(same_object(&previous, Some(&e)));
    assert_eq!(called.count(), 1);
}

#[test]
fn test_on_stats_exception_escapes_when_on_headers_fails() {
    let server = serve(&[new_response(200, &[("X-Foo", "bar")], "abc 123")]);
    let req = request("GET", &url(&server), &[]);
    let handler = default_handler();
    let previous = throwable("RuntimeException", "stats failed");
    let called = Calls::new();

    let headers_failed = throwable("RuntimeException", "headers failed");
    let options = arr([
        ("on_headers", callable(move |_| Err(headers_failed.clone()))),
        ("on_stats", on_stats_throwing(&called, &previous)),
    ]);
    let e = run(&handler, &req, &options).unwrap_err();
    assert!(same_object(&previous, Some(&e)));
    assert_eq!(called.count(), 1);
}

#[test]
fn test_on_stats_exception_escapes_when_response_factory_fails() {
    let server = serve_200();
    let req = request("GET", &url(&server), &[]);
    let factory = FnFactory::value("ResponseFactoryInterface", |_| {
        Err(Thrown::new("RuntimeException", "factory failed", 0))
    });
    let previous = throwable("RuntimeException", "stats failed");
    let failure = previous.clone();
    let called = Calls::new();
    let on_stats = called.closure(move |arguments| {
        assert!(!as_transfer_stats(&arguments[0]).unwrap().has_response());
        Err(failure.clone())
    });

    let options = arr([("response_factory", factory), ("on_stats", on_stats)]);
    let e = run(&default_handler(), &req, &options).unwrap_err();
    assert!(same_object(&previous, Some(&e)));
    assert_eq!(called.count(), 1);
}

#[test]
fn test_does_not_retain_on_stats_error() {
    let server = serve_200();
    let req = request("GET", &url(&server), &[]);
    let handler = default_handler();
    let reference = Arc::new(Mutex::new(None));
    let stored = Arc::clone(&reference);
    let on_stats = callable(move |_| {
        let failure = throwable("Error", "stats failed");
        if let Value::Object(object) = &failure {
            *stored.lock().unwrap() = Some(Arc::downgrade(object));
        }
        Err(failure)
    });

    let e = run(&handler, &req, &arr([("on_stats", on_stats)])).unwrap_err();
    let reference = reference.lock().unwrap().take().unwrap();
    assert!(reference.upgrade().is_some());
    drop(e);
    assert!(reference.upgrade().is_none());
}

#[test]
fn test_nested_request_during_stream_cleanup_preserves_stats_failure() {
    let ok = || new_response(200, &[], "");
    let server = serve(&[ok(), ok()]);
    let request = request("GET", &url(&server), &[]);
    let nested_failure = throwable("RuntimeException", "nested stats failed");
    let nested_caught = Arc::new(Mutex::new(None));

    let factory = {
        let (request, failure) = (request.clone(), nested_failure.clone());
        let caught = Arc::clone(&nested_caught);
        FnFactory::value("StreamFactoryInterface", move |arguments| {
            let stream = stream_for(arguments[0].clone().into(), &PhpArray::new())?;
            let source = Arc::clone(&stream);
            let (request, failure) = (request.clone(), failure.clone());
            let caught = Arc::clone(&caught);
            let close = move || {
                source.close()?;
                let failure = failure.clone();
                let on_stats = callable(move |_| Err(failure.clone()));
                let result = run(&default_handler(), &request, &arr([("on_stats", on_stats)]));
                *caught.lock().unwrap() = result.err();
                Ok(())
            };
            Ok(stream_to_value(FnStream::decorate(
                &stream,
                FnMethods::new().close(close),
            )))
        })
    };
    let failure = throwable("RuntimeException", "stats failed");
    let thrown = failure.clone();
    // Not `Calls`, which would keep the stream of the response.
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let on_stats = callable(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
        Err(thrown.clone())
    });
    let options = arr([
        ("stream", Value::Bool(true)),
        ("stream_factory", factory),
        ("on_stats", on_stats),
    ]);

    let e = run(&default_handler(), &request, &options).unwrap_err();
    assert!(same_object(&failure, Some(&e)));
    let nested_caught = nested_caught.lock().unwrap().take();
    assert!(same_object(&nested_failure, nested_caught.as_ref()));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn test_invokes_on_stats_on_error() {
    let req = request("GET", "http://127.0.0.1:123", &[]);
    let got_stats = Calls::new();
    let handler = default_handler();
    let options = arr([
        ("connect_timeout", Value::Float(0.001)),
        ("timeout", Value::Float(0.001)),
        ("on_stats", got_stats.returning(Value::Null)),
    ]);
    // `$promise->wait(false)`.
    let _ = run(&handler, &req, &options);
    let got_stats = got_stats.argument(0, 0);
    let got_stats = as_transfer_stats(&got_stats).unwrap();
    assert!(!got_stats.has_response());
    assert_eq!(
        got_stats.get_effective_uri().to_php_string(),
        "http://127.0.0.1:123"
    );
    assert_eq!(
        got_stats.get_request().get_uri().to_php_string(),
        "http://127.0.0.1:123"
    );
    assert!(got_stats.get_transfer_time().is_some());
    assert!(instance_of(
        got_stats.get_handler_error_data(),
        CONNECT_EXCEPTION
    ));
}

#[test]
fn test_stream_ignores_zero_timeout() {
    let server = serve_200();
    let req = request("GET", &url(&server), &[]);
    let handler = default_handler();
    let options = arr([
        ("connect_timeout", Value::Int(10)),
        ("timeout", Value::Int(0)),
    ]);
    let response = run(&handler, &req, &options).unwrap();
    assert_eq!(status(&response), 200);
}

/// `new StreamHandler(['transport_sharing' => $value])`.
fn with_sharing(value: Value) -> PhpArray {
    arr([("transport_sharing", value)])
}

/// A GET with `new StreamHandler(['transport_sharing' => $value])`.
fn get_with_sharing(server: &Server, value: Value) -> Value {
    let handler = handler(&with_sharing(value));
    run(
        &handler,
        &request("GET", &url(server), &[]),
        &PhpArray::new(),
    )
    .unwrap()
}

#[test]
fn test_stream_accepts_disabled_transport_sharing_constructor_option() {
    let server = serve_200();

    let response = get_with_sharing(&server, Value::from(transport_sharing::NONE));

    assert_eq!(status(&response), 200);
}

#[test]
fn test_stream_accepts_null_transport_sharing_constructor_option() {
    let server = serve_200();

    let response = get_with_sharing(&server, Value::Null);

    assert_eq!(status(&response), 200);
}

#[test]
fn test_stream_accepts_preferred_transport_sharing_constructor_option() {
    let ok = new_response(200, &[], "");
    let server = serve(&[ok.clone(), ok]);

    let response = get_with_sharing(&server, Value::from(transport_sharing::HANDLER_PREFER));

    assert_eq!(status(&response), 200);

    let response = get_with_sharing(&server, Value::from(transport_sharing::PERSISTENT_PREFER));

    assert_eq!(status(&response), 200);
}

/// `$handler(new Request('GET', Server::$url), [])` with
/// `new StreamHandler(['transport_sharing' => $value])`: PHP checks the
/// option when the handler is called.
fn call_with_sharing(value: &str) -> Result<Value, Value> {
    let server = Server::start();
    let handler = StreamHandler::new(&with_sharing(Value::from(value)))?;
    run(
        &handler,
        &request("GET", &url(&server), &[]),
        &PhpArray::new(),
    )
}

#[test]
fn test_stream_rejects_persistent_required_transport_sharing_option() {
    let result = call_with_sharing(transport_sharing::PERSISTENT_REQUIRE);
    expect_thrown(result, "InvalidArgumentException", "transport_sharing");
}

#[test]
fn test_stream_handler_required_transport_sharing_depends_on_session_support() {
    // Without the OpenSSL session API the stream handler shares nothing, so
    // a hard requirement cannot be satisfied.
    let result = call_with_sharing(transport_sharing::HANDLER_REQUIRE);
    expect_thrown(result, "InvalidArgumentException", "transport_sharing");
}

/// `['http' => [], 'ssl' => ['peer_name' => 'example.com',
/// 'peer_fingerprint' => ['sha256' => ['nested']]]]`, and the fingerprint.
fn nested_fingerprint_context() -> (PhpArray, Value) {
    let fingerprint = Value::Array(arr([(
        "sha256",
        Value::Array(PhpArray::list([Value::from("nested")])),
    )]));
    let ssl = arr([
        ("peer_name", Value::from("example.com")),
        ("peer_fingerprint", fingerprint.clone()),
    ]);
    let context = arr([
        ("http", Value::Array(PhpArray::new())),
        ("ssl", Value::Array(ssl)),
    ]);
    (context, fingerprint)
}

/// `invokeTlsSessionResumption($handler, $request, $context, $custom)`.
fn invoke_tls_session_resumption(sharing: &str) -> (Result<(), Value>, PhpArray, Value) {
    let handler = handler(&with_sharing(Value::from(sharing)));
    let (context, fingerprint) = nested_fingerprint_context();
    let custom = arr([("peer_fingerprint", fingerprint.clone())]);
    let request = request("GET", "https://example.com/", &[]);
    let result = handler.apply_tls_session_resumption(&request, &context, &custom);
    (result, context, fingerprint)
}

#[test]
fn test_stream_handler_preferred_transport_sharing_skips_invalid_peer_fingerprint() {
    let (commit, context, fingerprint) =
        invoke_tls_session_resumption(transport_sharing::HANDLER_PREFER);

    // No session is committed.
    commit.unwrap();
    let Some(Value::Array(ssl)) = context.get(&Key::from("ssl")) else {
        panic!()
    };
    assert_eq!(ssl.get(&Key::from("peer_fingerprint")), Some(&fingerprint));
    assert!(!ssl.contains_key(&Key::from("session_data")));
    assert!(!ssl.contains_key(&Key::from("session_new_cb")));
}

#[test]
fn test_stream_handler_required_transport_sharing_rejects_invalid_peer_fingerprint() {
    let (result, _, _) = invoke_tls_session_resumption(transport_sharing::HANDLER_REQUIRE);
    let message = "The \"transport_sharing\" option requires stream handler TLS session \
                   sharing, but the SSL context option \"peer_fingerprint\" must be a string \
                   or a non-empty, flat array with string algorithm names and string \
                   fingerprints.";
    expect_thrown(result, INVALID_ARGUMENT_EXCEPTION, message);
}

/// `requestTransportSharingOptionProvider()`.
#[rstest]
#[case::null(Value::Null)]
#[case::none(Value::from(transport_sharing::NONE))]
#[case::handler_prefer(Value::from(transport_sharing::HANDLER_PREFER))]
#[case::handler_require(Value::from(transport_sharing::HANDLER_REQUIRE))]
#[case::persistent_prefer(Value::from(transport_sharing::PERSISTENT_PREFER))]
#[case::persistent_require(Value::from(transport_sharing::PERSISTENT_REQUIRE))]
#[case::invalid(Value::from("invalid"))]
fn test_stream_ignores_request_level_transport_sharing_option(#[case] transport_sharing: Value) {
    let server = serve_200();

    let handler = default_handler();
    let options = arr([("transport_sharing", transport_sharing)]);
    let response = run(&handler, &request("GET", &url(&server), &[]), &options).unwrap();

    assert_eq!(status(&response), 200);
}

/// `CURLOPT_LOW_SPEED_LIMIT`.
const CURLOPT_LOW_SPEED_LIMIT: i64 = 19;

#[test]
fn test_stream_rejects_curl_option() {
    let server = Server::start();
    let handler = default_handler();

    let mut curl = PhpArray::new();
    curl.insert(CURLOPT_LOW_SPEED_LIMIT, Value::Int(10));
    let options = arr([("curl", Value::Array(curl))]);
    let result = run(&handler, &request("GET", &url(&server), &[]), &options);
    expect_thrown(result, "InvalidArgumentException", "curl");
}

#[test]
fn test_stream_handler_does_not_reject_digest_auth_option() {
    let server = serve_200();

    let handler = default_handler();

    let auth = PhpArray::list(["user", "pass", "digest"].map(Value::from));
    let options = arr([("auth", Value::Array(auth))]);
    let response = run(&handler, &request("GET", &url(&server), &[]), &options).unwrap();

    assert_eq!(status(&response), 200);
    assert!(!server.received()[0].has_header(b"Authorization"));
}

#[test]
fn test_stream_rejects_expect_option_when_header_is_present() {
    let server = Server::start();
    let handler = default_handler();
    let headers = arr([("Expect", Value::from("100-Continue"))]);
    let request = request_with_body("PUT", &url(&server), &headers, "test");

    let result = run(&handler, &request, &arr([("expect", Value::Bool(true))]));
    expect_thrown(result, "InvalidArgumentException", "expect");
}
