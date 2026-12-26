//! Upstream: guzzlehttp/guzzle tests/UtilsTest.php
//!
//! The default handler factory belongs to the process: the tests that set
//! it hold [`DefaultFactory`], so that they run one after the other.

use std::sync::{Arc, Mutex, MutexGuard};

use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::exception::INVALID_ARGUMENT_EXCEPTION;
use php2rs_guzzle_guzzle::php::callable;
use php2rs_guzzle_guzzle::utils::{
    choose_handler, default_user_agent, set_default_handler_factory,
};
use php2rs_guzzle_guzzle::{Client, HandlerStack};
use rstest::rstest;

use crate::support::{Calls, arr, expect_thrown, mock, res, status};

static FACTORY: Mutex<()> = Mutex::new(());

/// Takes the factory for one test and resets it at the end, as upstream's
/// `finally`.
struct DefaultFactory(#[expect(dead_code, reason = "held")] MutexGuard<'static, ()>);

impl DefaultFactory {
    fn set(factory: Value) -> Self {
        let guard = FACTORY.lock().unwrap();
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

#[test]
fn test_default_user_agent() {
    assert_eq!(default_user_agent(), "GuzzleHttp/8");
}
