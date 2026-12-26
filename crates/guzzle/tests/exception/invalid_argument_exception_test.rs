//! Port of tests/Exception/InvalidArgumentExceptionTest.php.
//!
//! Upstream: guzzlehttp/guzzle tests/Exception/InvalidArgumentExceptionTest.php

use php2rs_compatibility_tools::value::Value;
use php2rs_guzzle_guzzle::exception::{
    CLIENT_EXCEPTION_INTERFACE, GUZZLE_EXCEPTION, instance_of, invalid_argument,
};

use crate::support::{exception, same_object};

fn call(e: &Value, method: &str) -> Value {
    let Value::Object(o) = e else {
        panic!("not an object");
    };
    o.call_method(method, &[]).unwrap().unwrap()
}

#[test]
fn test_is_guzzle_exception() {
    let prev = exception();
    let e = invalid_argument("foo", 123, Some(prev.clone()));

    assert!(instance_of(&e, "\\InvalidArgumentException"));
    assert!(instance_of(&e, GUZZLE_EXCEPTION));
    assert!(instance_of(&e, CLIENT_EXCEPTION_INTERFACE));
    assert_eq!(Value::from("foo"), call(&e, "getMessage"));
    assert_eq!(Value::Int(123), call(&e, "getCode"));
    assert!(same_object(&prev, Some(&call(&e, "getPrevious"))));
}
