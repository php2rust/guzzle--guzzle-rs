//! Upstream: guzzlehttp/guzzle tests/RetryMiddlewareTest.php

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use guzzle_promises::create::promise_for;
use php2rs_compatibility_tools::value::{Key, PhpArray, Value};
use php2rs_guzzle_guzzle::exception::{INVALID_ARGUMENT_EXCEPTION, instance_of};
use php2rs_guzzle_guzzle::php::{self, as_request, as_response, callable};
use php2rs_guzzle_guzzle::{Client, middleware};

use crate::support::{Calls, arr, expect_thrown, get, mock, req, res, send, status, throwable};

const URI: &str = "http://test.com";

/// `new Client(['handler' => Middleware::retry($decider, $delay)($h)])`.
fn client(decider: Value, delay: Option<Value>, queue: &[Value]) -> Client {
    let middleware = middleware::retry(decider, delay);
    let handler = php::call(&middleware, &[Value::Object(mock(queue))]).unwrap();
    Client::new(arr([("handler", handler)])).unwrap()
}

/// `fn (int $retries): bool => $retries < $limit`.
fn fewer_than(limit: i64) -> Value {
    callable(move |arguments| {
        Ok(Value::Bool(
            matches!(arguments[0], Value::Int(retries) if retries < limit),
        ))
    })
}

#[test]
fn test_retries_when_decider_returns_true() {
    let calls = Calls::new();
    let counted = calls.clone();
    let decider = calls.closure(move |_| Ok(Value::Bool(counted.count() < 3)));
    let delays = Calls::new();
    let counted = delays.clone();
    let delay = delays.closure(move |arguments| {
        assert_eq!(
            arguments[0],
            Value::Int(i64::try_from(counted.count()).unwrap())
        );
        assert!(as_response(&arguments[1]).is_some());
        assert!(as_request(&arguments[2]).is_some());
        Ok(Value::Int(1))
    });
    let client = client(decider, Some(delay), &[res(200), res(201), res(202)]);
    let promise = client.send_async(&get(URI), PhpArray::new()).unwrap();
    promise.wait(true).unwrap();
    assert_eq!(calls.count(), 3);
    assert_eq!(delays.count(), 2);
    assert_eq!(status(&promise.wait(true).unwrap()), 202);
}

/// Sends a request that is retried once: the calls of the delay closure.
fn delay_calls() -> Calls {
    let delays = Calls::new();
    let delay = delays.returning(Value::Int(1));
    let client = client(fewer_than(1), Some(delay), &[res(200), res(201)]);
    let response = client.send(&get(URI), PhpArray::new()).unwrap();
    assert_eq!(status(&response), 201);
    delays
}

#[test]
fn test_retries_with_one_argument_delay_callable() {
    let delays = delay_calls();
    assert_eq!(delays.count(), 1);
    assert_eq!(delays.argument(0, 0), Value::Int(1));
}

#[test]
fn test_retries_with_two_argument_delay_callable_receives_response() {
    let delays = delay_calls();
    assert_eq!(delays.argument(0, 0), Value::Int(1));
    assert_eq!(status(&delays.argument(0, 1)), 200);
}

#[test]
fn test_retries_with_variadic_delay_callable_receives_context() {
    let delays = delay_calls();
    assert_eq!(delays.all()[0].len(), 3);
    assert_eq!(delays.argument(0, 0), Value::Int(1));
    assert!(as_response(&delays.argument(0, 1)).is_some());
    assert!(as_request(&delays.argument(0, 2)).is_some());
}

#[test]
fn test_does_not_retry_when_decider_returns_false() {
    let client = client(callable(|_| Ok(Value::Bool(false))), None, &[res(200)]);
    let promise = client.send_async(&get(URI), PhpArray::new()).unwrap();
    assert_eq!(status(&promise.wait(true).unwrap()), 200);
}

#[test]
fn test_rejects_non_integer_retries_option() {
    let client = client(callable(|_| Ok(Value::Bool(false))), None, &[res(200)]);
    expect_thrown(
        client.send(&get(URI), arr([("retries", Value::from("0"))])),
        INVALID_ARGUMENT_EXCEPTION,
        "Passing string to request option \"retries\" is invalid; expected int.",
    );
}

#[test]
fn test_can_retry_exceptions() {
    let calls = Calls::new();
    let decider =
        calls.closure(|arguments| Ok(Value::Bool(instance_of(&arguments[3], "Exception"))));
    let client = client(decider, None, &[throwable("Exception", ""), res(201)]);
    let promise = client.send_async(&get(URI), PhpArray::new()).unwrap();
    assert_eq!(status(&promise.wait(true).unwrap()), 201);
    assert_eq!(calls.count(), 2);
    assert_eq!(calls.argument(0, 0), Value::Int(0));
    assert_eq!(calls.argument(0, 2), Value::Null);
    assert!(instance_of(&calls.argument(0, 3), "Exception"));
    assert_eq!(calls.argument(1, 0), Value::Int(1));
    assert!(as_response(&calls.argument(1, 2)).is_some());
    assert_eq!(calls.argument(1, 3), Value::Null);
}

#[test]
fn test_uses_default_exponential_delay() {
    let responses = Mutex::new(VecDeque::from([res(500), res(500), res(200)]));
    let delays = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&delays);
    let handler = callable(move |arguments| {
        if let Value::Array(options) = &arguments[1]
            && let Some(delay) = options.get(&Key::from("delay"))
        {
            seen.lock().unwrap().push(delay.clone());
        }
        let response = responses.lock().unwrap().pop_front().unwrap();
        Ok(promise_for(response).to_value())
    });
    let retry = middleware::retry(fewer_than(2), None);
    let handler = php::call(&retry, &[handler]).unwrap();
    let promise = send(&handler, req(URI), PhpArray::new()).unwrap();
    assert_eq!(status(&promise.wait(true).unwrap()), 200);
    assert_eq!(
        *delays.lock().unwrap(),
        [Value::Int(1000), Value::Int(2000)]
    );
}
