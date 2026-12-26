//! Port of tests/Exception/HandlerClosedExceptionTest.php.
//!
//! Upstream: guzzlehttp/guzzle tests/Exception/HandlerClosedExceptionTest.php

use php2rs_guzzle_guzzle::exception::{
    CLIENT_EXCEPTION_INTERFACE, GUZZLE_EXCEPTION, NETWORK_EXCEPTION_INTERFACE,
    REQUEST_EXCEPTION_INTERFACE, TRANSFER_EXCEPTION, TransferClass, TransferException,
};

use crate::support::{exception, get, is, message, same_object, same_request};

#[test]
fn test_has_request() {
    let req = get("/");
    let prev = exception();
    let e = TransferException::new(
        TransferClass::HandlerClosed,
        "foo",
        req.clone(),
        123,
        Some(prev.clone()),
    );
    assert!(is(&e, TRANSFER_EXCEPTION));
    assert!(is(&e, GUZZLE_EXCEPTION));
    assert!(is(&e, CLIENT_EXCEPTION_INTERFACE));
    assert!(!is(&e, NETWORK_EXCEPTION_INTERFACE));
    assert!(!is(&e, REQUEST_EXCEPTION_INTERFACE));
    assert!(same_request(&req, e.get_request()));
    assert_eq!("foo", message(&e));
    assert_eq!(123, e.get_code());
    assert!(same_object(&prev, e.get_previous()));
}
