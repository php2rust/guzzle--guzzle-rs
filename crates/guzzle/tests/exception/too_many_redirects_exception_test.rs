//! Port of tests/Exception/TooManyRedirectsExceptionTest.php.
//!
//! Upstream: guzzlehttp/guzzle tests/Exception/TooManyRedirectsExceptionTest.php

use php2rs_guzzle_guzzle::exception::{
    NETWORK_EXCEPTION_INTERFACE, REQUEST_EXCEPTION, REQUEST_EXCEPTION_INTERFACE,
    RESPONSE_EXCEPTION, ResponseClass, TransferException,
};

use crate::support::{
    exception, get, is, message, response, same_object, same_request, same_response,
};

#[test]
fn test_has_request_and_response() {
    let req = get("/");
    let res = response(302);
    let prev = exception();
    let e = TransferException::response(
        ResponseClass::TooManyRedirects,
        "foo",
        req.clone(),
        res.clone(),
        Some(prev.clone()),
    );
    assert!(is(&e, RESPONSE_EXCEPTION));
    assert!(is(&e, REQUEST_EXCEPTION));
    assert!(is(&e, REQUEST_EXCEPTION_INTERFACE));
    assert!(!is(&e, NETWORK_EXCEPTION_INTERFACE));
    assert!(same_request(&req, e.get_request()));
    assert!(same_response(&res, e.get_response()));
    assert_eq!("foo", message(&e));
    assert!(same_object(&prev, e.get_previous()));
}
