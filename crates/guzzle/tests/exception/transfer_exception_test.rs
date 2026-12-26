//! Port of tests/Exception/TransferExceptionTest.php.
//!
//! Upstream: guzzlehttp/guzzle tests/Exception/TransferExceptionTest.php

use php2rs_guzzle_guzzle::exception::{
    CLIENT_EXCEPTION_INTERFACE, GUZZLE_EXCEPTION, TransferClass, TransferException,
};

use crate::support::{exception, get, is, message, same_object, same_request};

#[test]
fn test_is_guzzle_exception() {
    let req = get("/");
    let prev = exception();
    let e = TransferException::new(
        TransferClass::Transfer,
        "foo",
        req.clone(),
        123,
        Some(prev.clone()),
    );
    assert!(is(&e, "RuntimeException"));
    assert!(is(&e, GUZZLE_EXCEPTION));
    assert!(is(&e, CLIENT_EXCEPTION_INTERFACE));
    assert!(same_request(&req, e.get_request()));
    assert_eq!("foo", message(&e));
    assert_eq!(123, e.get_code());
    assert!(same_object(&prev, e.get_previous()));
}
