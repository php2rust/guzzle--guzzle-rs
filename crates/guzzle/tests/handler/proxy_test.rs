//! Upstream: guzzlehttp/guzzle tests/Handler/ProxyTest.php

use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::handler::proxy::{wrap_streaming, wrap_sync};
use php2rs_guzzle_guzzle::php;

use crate::support::{Calls, arr, mock, req};

/// Which handler gets a request with the options: how often the first one
/// and the second one were called.
#[track_caller]
fn calls_of(wrap: fn(Value, Value) -> Value, options: PhpArray) -> [usize; 2] {
    let calls = [Calls::new(), Calls::new()];
    let [m1, m2] = calls
        .each_ref()
        .map(|calls| Value::Object(mock(&[calls.returning(Value::Null)])));
    let handler = wrap(m1, m2);
    php::call(&handler, &[req("http://foo.com"), Value::Array(options)]).unwrap();
    calls.map(|calls| calls.count())
}

#[test]
fn test_sends_to_non_sync() {
    assert_eq!(calls_of(wrap_sync, PhpArray::new()), [1, 0]);
}

#[test]
fn test_sends_to_sync() {
    let options = arr([("synchronous", Value::Bool(true))]);
    assert_eq!(calls_of(wrap_sync, options), [0, 1]);
}

#[test]
fn test_sends_to_streaming() {
    assert_eq!(calls_of(wrap_streaming, PhpArray::new()), [1, 0]);
}

#[test]
fn test_sends_to_non_streaming() {
    let options = arr([("stream", Value::Bool(true))]);
    assert_eq!(calls_of(wrap_streaming, options), [0, 1]);
}
