//! Port of tests/Exception/ConnectTimeoutExceptionTest.php.
//!
//! Upstream: guzzlehttp/guzzle tests/Exception/ConnectTimeoutExceptionTest.php

use php2rs_guzzle_guzzle::exception::{
    CONNECT_EXCEPTION, NETWORK_EXCEPTION, NETWORK_EXCEPTION_INTERFACE, NETWORK_TIMEOUT_EXCEPTION,
    NetworkClass, REQUEST_EXCEPTION_INTERFACE, TransferException,
};

use crate::support::{exception, get, is, message, same_object, same_request};

#[test]
fn test_has_request() {
    let req = get("/");
    let prev = exception();
    let e = TransferException::network(
        NetworkClass::ConnectTimeout,
        "foo",
        req.clone(),
        Some(prev.clone()),
    );
    assert!(is(&e, CONNECT_EXCEPTION));
    assert!(is(&e, NETWORK_EXCEPTION));
    assert!(is(&e, NETWORK_EXCEPTION_INTERFACE));
    assert!(!is(&e, NETWORK_TIMEOUT_EXCEPTION));
    assert!(!is(&e, REQUEST_EXCEPTION_INTERFACE));
    assert!(same_request(&req, e.get_request()));
    assert_eq!("foo", message(&e));
    assert!(same_object(&prev, e.get_previous()));
}
