//! Port of tests/Exception/NetworkExceptionTest.php.
//!
//! Upstream: guzzlehttp/guzzle tests/Exception/NetworkExceptionTest.php

use php2rs_guzzle_guzzle::exception::{
    GUZZLE_EXCEPTION, NETWORK_EXCEPTION_INTERFACE, NetworkClass, REQUEST_EXCEPTION_INTERFACE,
    TRANSFER_EXCEPTION, TransferException,
};

use crate::support::{exception, get, is, message, same_object, same_request};

#[test]
fn test_has_request() {
    let req = get("/");
    let prev = exception();
    let e = TransferException::network(
        NetworkClass::Network,
        "foo",
        req.clone(),
        Some(prev.clone()),
    );
    assert!(is(&e, TRANSFER_EXCEPTION));
    assert!(is(&e, GUZZLE_EXCEPTION));
    assert!(is(&e, NETWORK_EXCEPTION_INTERFACE));
    assert!(!is(&e, REQUEST_EXCEPTION_INTERFACE));
    assert!(same_request(&req, e.get_request()));
    assert_eq!("foo", message(&e));
    assert!(same_object(&prev, e.get_previous()));
}
