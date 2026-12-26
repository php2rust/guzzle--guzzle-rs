//! Upstream: guzzlehttp/guzzle tests/UtilsTest.php
//!
//! The default handler factory belongs to the process: the tests that set
//! it hold [`DefaultFactory`], so that they run one after the other.

use std::sync::{Arc, MutexGuard};

use guzzle_promises::exception::Throws;
use guzzle_psr7::Request;
use php2rs_compatibility_tools::curl::constants::{
    CURL_LOCK_DATA_DNS, CURL_LOCK_DATA_SSL_SESSION, CURL_VERSION_HTTP2, CURL_VERSION_SSL,
    CURLSHOPT_SHARE,
};
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::exception::INVALID_ARGUMENT_EXCEPTION;
use php2rs_guzzle_guzzle::handler::curl_factory::{CurlFactory, CurlFactoryInterface as _};
use php2rs_guzzle_guzzle::handler::curl_functions::{Capture, capture, captured};
use php2rs_guzzle_guzzle::handler::proxy::handlers;
use php2rs_guzzle_guzzle::handler::{CurlHandler, CurlMultiHandler, StreamHandler};
use php2rs_guzzle_guzzle::php::{self, callable, request_value};
use php2rs_guzzle_guzzle::utils::{
    choose_handler, default_user_agent, set_default_handler_factory,
};
use php2rs_guzzle_guzzle::{Client, HandlerStack, multiplexing, transport_sharing};
use rstest::rstest;

use crate::support::{
    Calls, arr, curl_version_info, default_handler, expect_thrown, get, mock, req, res,
    same_object, send, status,
};

/// Takes the factory for one test and resets it at the end, as upstream's
/// `finally`.
struct DefaultFactory(#[expect(dead_code, reason = "held")] MutexGuard<'static, ()>);

impl DefaultFactory {
    fn set(factory: Value) -> Self {
        let guard = default_handler();
        set_default_handler_factory(Some(factory));
        Self(guard)
    }
}

impl Drop for DefaultFactory {
    fn drop(&mut self) {
        set_default_handler_factory(None);
    }
}

#[rstest]
#[case::transport_sharing(
    ("transport_sharing", Value::from("invalid")),
    "The \"transport_sharing\" option must be null or a GuzzleHttp\\TransportSharing::* constant; received string."
)]
#[case::max_host_connections(
    ("max_host_connections", Value::Int(0)),
    "max_host_connections must be a positive integer."
)]
#[case::max_idle_handles(
    ("max_idle_handles", Value::Int(-1)),
    "max_idle_handles must be a non-negative integer."
)]
#[case::max_total_connections(
    ("max_total_connections", Value::from("1")),
    "max_total_connections must be a positive integer."
)]
fn test_choose_handler_validates_handler_options_before_calling_the_default_handler_factory(
    #[case] option: (&str, Value),
    #[case] message: &str,
) {
    let _factory = DefaultFactory::set(callable(|_| {
        panic!("The default handler factory should not be called.")
    }));
    expect_thrown(
        choose_handler(&arr([option])),
        INVALID_ARGUMENT_EXCEPTION,
        message,
    );
}

#[test]
fn test_choose_handler_rejects_a_non_callable_from_the_default_handler_factory() {
    let _factory = DefaultFactory::set(callable(|_| Ok(Value::from("not callable"))));
    expect_thrown(choose_handler(&PhpArray::new()), "TypeError", "");
}

#[test]
fn test_explicit_handlers_bypass_the_default_handler_factory() {
    let calls = Calls::new();
    let _factory = DefaultFactory::set(calls.returning(Value::Object(mock(&[]))));
    let handler = mock(&[]);
    HandlerStack::create(Some(Value::Object(Arc::clone(&handler) as _))).unwrap();
    Client::new(arr([("handler", Value::Object(handler))])).unwrap();
    assert_eq!(calls.count(), 0);
}

#[test]
fn test_clients_keep_the_handler_created_by_the_default_handler_factory() {
    let received = Calls::new();
    let answers = |code: i64| received.closure(move |_| Ok(Value::Object(mock(&[res(code)]))));
    let _factory = DefaultFactory::set(answers(201));
    let first = Client::new(PhpArray::new()).unwrap();

    set_default_handler_factory(Some(answers(202)));
    let options = arr([("max_idle_handles", Value::Int(4))]);
    let second = Client::new(options.clone()).unwrap();

    set_default_handler_factory(None);

    let options: Vec<_> = [PhpArray::new(), options].map(Value::Array).into();
    let received: Vec<_> = received.all().iter().map(|a| a[0].clone()).collect();
    assert_eq!(received, options);
    let get = |client: &Client| {
        let uri = Value::from("http://example.com");
        status(&client.request(b"GET", &uri, PhpArray::new()).unwrap())
    };
    assert_eq!(get(&first), 201);
    assert_eq!(get(&second), 202);
}

/// A handler, from the built-in choice.
#[track_caller]
fn choose<const N: usize>(options: [(&str, Value); N]) -> Throws<Value> {
    let _handler = default_handler();
    choose_handler(&arr(options))
}

fn sharing(mode: &str) -> (&'static str, Value) {
    ("transport_sharing", Value::from(mode))
}

/// `assertIsCallable($handler)`: it is a closure or a handler.
#[track_caller]
fn assert_is_callable(handler: &Value) {
    let Value::Object(handler) = handler else {
        panic!("{handler:?}");
    };
    assert_eq!(handler.methods(), ["__invoke"]);
}

/// The handler made one share handle, for the DNS cache and TLS sessions.
#[track_caller]
fn assert_shares_dns_and_tls_sessions() {
    let captured = captured();
    assert_eq!(captured.share_init_count, 1);
    let locks = [CURL_LOCK_DATA_DNS, CURL_LOCK_DATA_SSL_SESSION];
    assert_eq!(captured.share, locks.map(|lock| (CURLSHOPT_SHARE, lock)));
}

const CAPS_REJECT_STREAMS: &str = "Enabling the \"stream\" request option on a stream handler configured with the \"max_host_connections\" or \"max_total_connections\" option is not supported because streamed connections cannot be capped.";

/// `$handler(new Request('GET', 'http://localhost/'), ['stream' => true])`.
#[track_caller]
fn assert_rejects_streams(handler: &Value) {
    let options = arr([("stream", Value::Bool(true))]);
    expect_thrown(
        send(handler, req("http://localhost/"), options),
        INVALID_ARGUMENT_EXCEPTION,
        CAPS_REJECT_STREAMS,
    );
}

#[test]
fn test_choose_handler() {
    assert_is_callable(&choose([]).unwrap());
}

#[test]
fn test_choose_handler_accepts_preferred_transport_sharing() {
    curl_version_info("8.6.0", CURL_VERSION_SSL);
    capture(Capture::default());
    let handler = choose([sharing(transport_sharing::HANDLER_PREFER)]).unwrap();
    assert_is_callable(&handler);
    assert_shares_dns_and_tls_sessions();
}

#[test]
fn test_choose_handler_accepts_required_transport_sharing() {
    curl_version_info("8.6.0", CURL_VERSION_SSL);
    capture(Capture::default());
    let handler = choose([sharing(transport_sharing::HANDLER_REQUIRE)]).unwrap();
    assert_is_callable(&handler);
    assert_shares_dns_and_tls_sessions();
}

#[test]
fn test_choose_handler_rejects_required_transport_sharing_when_curl_cannot_share_ssl_sessions_without_stream_fallback()
 {
    curl_version_info("8.5.0", CURL_VERSION_SSL);
    expect_thrown(
        choose([sharing(transport_sharing::HANDLER_REQUIRE)]),
        "RuntimeException",
        "Required transport sharing requires",
    );
}

#[test]
fn test_choose_handler_accepts_persistent_prefer_transport_sharing() {
    curl_version_info("8.12.0", CURL_VERSION_SSL);
    assert_is_callable(&choose([sharing(transport_sharing::PERSISTENT_PREFER)]).unwrap());
}

#[rstest]
fn test_choose_handler_rejects_connection_caps_with_required_persistent_transport_sharing(
    #[values("max_host_connections", "max_total_connections")] option: &str,
) {
    curl_version_info("8.21.0", CURL_VERSION_SSL);
    expect_thrown(
        choose([
            sharing(transport_sharing::PERSISTENT_REQUIRE),
            (option, Value::Int(1)),
        ]),
        INVALID_ARGUMENT_EXCEPTION,
        "persistent transport sharing",
    );
}

#[test]
fn test_choose_handler_degrades_persistent_prefer_transport_sharing_with_connection_caps() {
    curl_version_info("8.12.0", CURL_VERSION_SSL);
    capture(Capture::default());
    let handler = choose([
        sharing(transport_sharing::PERSISTENT_PREFER),
        ("max_host_connections", Value::Int(1)),
    ]);
    assert_is_callable(&handler.unwrap());
    assert_shares_dns_and_tls_sessions();
}

#[rstest]
fn test_choose_handler_rejects_stream_requests_when_connection_caps_are_configured(
    #[values("max_host_connections", "max_total_connections")] option: &str,
) {
    assert_rejects_streams(&choose([(option, Value::Int(1))]).unwrap());
}

#[test]
fn test_choose_handler_forwards_multiplex_none_to_the_curl_multi_handler() {
    curl_version_info("8.14.0", CURL_VERSION_SSL | CURL_VERSION_HTTP2);
    let handler = choose([("multiplex", Value::from(multiplexing::NONE))]).unwrap();

    // An asynchronous required request reaches the CurlMultiHandler, whose
    // conflict message proves the option was forwarded.
    let request = Request::new(
        b"GET",
        "https://example.com",
        &PhpArray::new(),
        None,
        b"2.0",
    );
    let options = arr([("multiplex", Value::from(multiplexing::REQUIRE_EAGER))]);
    expect_thrown(
        send(&handler, request_value(request.unwrap()), options),
        INVALID_ARGUMENT_EXCEPTION,
        "The \"multiplex\" request option cannot be combined with a CurlMultiHandler whose \"multiplex\" option is Multiplexing::NONE; remove the handler option or set the request option to \"eager\".",
    );
}

/// The factory keeps no handle.
#[track_caller]
fn assert_keeps_no_handle(factory: &CurlFactory) {
    let request = get("http://example.com");
    let easy = factory.create(&request, &PhpArray::new()).unwrap();
    factory.release(&easy).unwrap();
    assert_eq!(factory.idle_handles(), 0);
}

#[test]
fn test_choose_handler_forwards_max_idle_handles_to_both_curl_handlers() {
    let handler = choose([("max_idle_handles", Value::Int(0))]).unwrap();
    // The handler for streams is around the two cURL handlers.
    let (curl, _) = handlers(&handler).unwrap();
    let (default, sync) = handlers(curl).unwrap();
    let default = default.as_object().unwrap();
    let default = default.downcast_ref::<CurlMultiHandler>().unwrap();
    let sync = sync.as_object().unwrap();
    let sync = sync.downcast_ref::<CurlHandler>().unwrap();
    assert_keeps_no_handle(sync.own_factory().unwrap());
    assert_keeps_no_handle(default.own_factory().unwrap());
}

/// `assertInstanceOf(StreamHandler::class, $handler)`.
#[track_caller]
fn assert_is_stream_handler(handler: &Value) {
    let class = handler
        .as_object()
        .map(|handler| handler.class().to_owned());
    assert_eq!(class.as_deref(), Some(StreamHandler::CLASS));
}

#[test]
fn test_choose_handler_falls_back_to_the_stream_handler_with_max_idle_handles() {
    curl_version_info("7.29.0", 0);
    assert_is_stream_handler(&choose([("max_idle_handles", Value::Int(4))]).unwrap());
}

#[test]
fn test_choose_handler_accepts_disabled_transport_sharing() {
    capture(Capture::default());
    assert_is_callable(&choose([sharing(transport_sharing::NONE)]).unwrap());
    assert_eq!(captured().share_init_count, 0);
}

#[test]
fn test_choose_handler_uses_the_default_handler_factory() {
    let handler = Value::Object(mock(&[]));
    let received = Calls::new();
    let _factory = DefaultFactory::set(received.returning(handler.clone()));
    let handler_options = arr([
        ("max_idle_handles", Value::Int(4)),
        ("multiplex", Value::from(multiplexing::NONE)),
    ]);

    for options in [&PhpArray::new(), &handler_options] {
        let chosen = choose_handler(options).unwrap();
        assert!(same_object(&handler, Some(&chosen)));
    }
    let options: Vec<_> = received.all().iter().map(|call| call[0].clone()).collect();
    let expected = [PhpArray::new(), handler_options].map(Value::Array);
    assert_eq!(options, expected);

    set_default_handler_factory(None);

    let chosen = choose_handler(&PhpArray::new()).unwrap();
    assert!(!same_object(&handler, Some(&chosen)));
    assert_eq!(received.count(), 2);
}

#[test]
fn test_choose_handler_defers_environment_checks_to_the_built_in_handler_callable() {
    curl_version_info("8.21.0", CURL_VERSION_SSL);
    let handler = Value::Object(mock(&[]));
    let received = Calls::new();
    let _factory = DefaultFactory::set(received.returning(handler.clone()));

    let chosen = choose_handler(&arr([
        sharing(transport_sharing::PERSISTENT_REQUIRE),
        ("max_host_connections", Value::Int(1)),
    ]));
    assert!(same_object(&handler, Some(&chosen.unwrap())));

    let built_in = received.argument(0, 1);
    expect_thrown(
        php::call(&built_in, &[]),
        INVALID_ARGUMENT_EXCEPTION,
        "persistent transport sharing",
    );
}

#[test]
fn test_choose_handler_passes_a_built_in_handler_callable_to_the_default_handler_factory() {
    curl_version_info("7.29.0", 0);
    let made = Calls::new();
    let handlers = made.clone();
    let _factory = DefaultFactory::set(callable(move |arguments| {
        let built_in = || php::call(&arguments[1], &[]);
        let pair = [built_in()?, built_in()?];
        handlers.record(&pair);
        Ok(pair[0].clone())
    }));

    let handler = choose_handler(&arr([("max_host_connections", Value::Int(1))])).unwrap();

    let [first, second] = [made.argument(0, 0), made.argument(0, 1)];
    assert_is_stream_handler(&first);
    assert_is_stream_handler(&second);
    assert!(!same_object(&first, Some(&second)));
    assert_rejects_streams(&handler);
}

#[test]
fn test_default_user_agent() {
    assert_eq!(default_user_agent(), "GuzzleHttp/8");
}
