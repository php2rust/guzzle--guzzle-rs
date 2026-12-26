//! Port of tests/Exception/ResponseTimeoutExceptionTest.php.
//!
//! Upstream: guzzlehttp/guzzle tests/Exception/ResponseTimeoutExceptionTest.php

use php2rs_guzzle_guzzle::exception::{
    CONNECT_EXCEPTION, NETWORK_EXCEPTION_INTERFACE, REQUEST_EXCEPTION, REQUEST_EXCEPTION_INTERFACE,
    RESPONSE_EXCEPTION, RESPONSE_TRANSFER_EXCEPTION, ResponseClass, TransferException,
};

use crate::support::{
    exception, get, is, message, response, same_object, same_request, same_response,
};

#[test]
fn test_has_request_and_response() {
    let req = get("/");
    let res = response(504);
    let prev = exception();
    let e = TransferException::response(
        ResponseClass::ResponseTimeout,
        "foo",
        req.clone(),
        res.clone(),
        Some(prev.clone()),
    );
    assert!(is(&e, RESPONSE_EXCEPTION));
    assert!(is(&e, RESPONSE_TRANSFER_EXCEPTION));
    assert!(is(&e, REQUEST_EXCEPTION));
    assert!(is(&e, REQUEST_EXCEPTION_INTERFACE));
    assert!(!is(&e, CONNECT_EXCEPTION));
    assert!(!is(&e, NETWORK_EXCEPTION_INTERFACE));
    assert!(same_request(&req, e.get_request()));
    assert!(same_response(&res, e.get_response()));
    assert_eq!(504, e.get_code());
    assert_eq!("foo", message(&e));
    assert!(same_object(&prev, e.get_previous()));
}
