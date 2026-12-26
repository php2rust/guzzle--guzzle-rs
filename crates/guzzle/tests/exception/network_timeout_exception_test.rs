//! Port of tests/Exception/NetworkTimeoutExceptionTest.php.
//!
//! Upstream: guzzlehttp/guzzle tests/Exception/NetworkTimeoutExceptionTest.php

use php2rs_guzzle_guzzle::exception::{
    CONNECT_EXCEPTION, CONNECT_TIMEOUT_EXCEPTION, NETWORK_EXCEPTION, NETWORK_EXCEPTION_INTERFACE,
    NetworkClass, REQUEST_EXCEPTION_INTERFACE, TransferException,
};

use crate::support::{exception, get, is, message, same_object, same_request};

#[test]
fn test_has_request() {
    let req = get("/");
    let prev = exception();
    let e = TransferException::network(
        NetworkClass::NetworkTimeout,
        "foo",
        req.clone(),
        Some(prev.clone()),
    );
    assert!(is(&e, NETWORK_EXCEPTION));
    assert!(is(&e, NETWORK_EXCEPTION_INTERFACE));
    assert!(!is(&e, CONNECT_EXCEPTION));
    assert!(!is(&e, CONNECT_TIMEOUT_EXCEPTION));
    assert!(!is(&e, REQUEST_EXCEPTION_INTERFACE));
    assert!(same_request(&req, e.get_request()));
    assert_eq!("foo", message(&e));
    assert!(same_object(&prev, e.get_previous()));
}
