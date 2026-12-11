//! Port of tests/Exception/RequestExceptionTest.php.
//!
//! Only `testHasRequest` is ported: the other tests call
//! `RequestException::create()`, which is pending.
//!
//! Upstream: guzzlehttp/guzzle tests/Exception/RequestExceptionTest.php

use guzzle::exception::{
    NETWORK_EXCEPTION_INTERFACE, REQUEST_EXCEPTION_INTERFACE, TransferClass, TransferException,
};

use crate::support::{get, is, message, same_request};

#[test]
fn test_has_request() {
    let req = get("/");
    let e = TransferException::new(TransferClass::Request, "foo", req.clone(), 0, None);
    assert!(is(&e, REQUEST_EXCEPTION_INTERFACE));
    assert!(!is(&e, NETWORK_EXCEPTION_INTERFACE));
    assert!(same_request(&req, e.get_request()));
    assert_eq!("foo", message(&e));
    assert_eq!(0, e.get_code());
}
