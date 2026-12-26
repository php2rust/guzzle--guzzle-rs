//! Port of tests/Exception/ResponseExceptionTest.php.
//!
//! Upstream: guzzlehttp/guzzle tests/Exception/ResponseExceptionTest.php

use php2rs_compatibility_tools::value::Value;
use php2rs_guzzle_guzzle::exception::{
    INVALID_ARGUMENT_EXCEPTION, NETWORK_EXCEPTION_INTERFACE, REQUEST_EXCEPTION,
    REQUEST_EXCEPTION_INTERFACE, ResponseClass, TransferException, instance_of,
};

use crate::support::{
    exception, get, is, message, response, response_with_body, same_object, same_request,
    same_response,
};

#[test]
fn test_carries_request_and_response() {
    let req = get("/");
    let res = response(418);
    let prev = exception();
    let e = TransferException::response(
        ResponseClass::Response,
        "foo",
        req.clone(),
        res.clone(),
        Some(prev.clone()),
    );

    assert!(is(&e, REQUEST_EXCEPTION));
    assert!(is(&e, REQUEST_EXCEPTION_INTERFACE));
    assert!(!is(&e, NETWORK_EXCEPTION_INTERFACE));
    assert!(same_request(&req, e.get_request()));
    assert!(same_response(&res, e.get_response()));
    assert_eq!("foo", message(&e));
    assert_eq!(418, e.get_code());
    assert!(same_object(&prev, e.get_previous()));
}

#[test]
fn test_can_create_copy_with_updated_response() {
    let req = get("/");
    let res = response_with_body(418, "original");
    let new_res = response_with_body(418, "updated");
    let prev = exception();
    let e = TransferException::response(
        ResponseClass::Response,
        "foo",
        req.clone(),
        res.clone(),
        Some(prev.clone()),
    );

    let new = e.with_response(new_res.clone(), None).unwrap();

    assert!(!same_response(&res, new.get_response()));
    assert!(same_request(&req, new.get_request()));
    assert!(same_response(&new_res, new.get_response()));
    assert!(same_response(&res, e.get_response()));
    assert_eq!("foo", message(&new));
    assert_eq!(418, new.get_code());
    assert!(same_object(&prev, new.get_previous()));
}

#[test]
fn test_can_create_copy_with_updated_response_and_previous_exception() {
    let e = TransferException::response(
        ResponseClass::Response,
        "foo",
        get("/"),
        response(418),
        None,
    );
    let new_res = response(418);
    let prev = exception();

    let new = e
        .with_response(new_res.clone(), Some(prev.clone()))
        .unwrap();

    assert!(same_response(&new_res, new.get_response()));
    assert_eq!(418, new.get_code());
    assert!(same_object(&prev, new.get_previous()));
}

#[test]
fn test_cannot_create_copy_with_different_status_code() {
    let e = TransferException::response(
        ResponseClass::Response,
        "foo",
        get("/"),
        response(418),
        None,
    );

    let Err(thrown) = e.with_response(response(200), None) else {
        panic!("no exception thrown");
    };
    assert!(instance_of(&thrown, INVALID_ARGUMENT_EXCEPTION));
    let Value::Object(o) = &thrown else {
        panic!("not an object");
    };
    assert_eq!(
        Value::from("Cannot replace response with a different status code."),
        o.call_method("getMessage", &[]).unwrap().unwrap()
    );
}
