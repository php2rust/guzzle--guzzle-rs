//! Port of tests/Exception/BadResponseExceptionTest.php.
//!
//! Upstream: guzzlehttp/guzzle tests/Exception/BadResponseExceptionTest.php

use php2rs_guzzle_guzzle::exception::{RESPONSE_EXCEPTION, ResponseClass, TransferException};

use crate::support::{
    exception, get, is, message, response, same_object, same_request, same_response,
};

#[test]
fn test_has_request_and_response() {
    let req = get("/");
    let res = response(200);
    let prev = exception();
    let e = TransferException::response(
        ResponseClass::BadResponse,
        "foo",
        req.clone(),
        res.clone(),
        Some(prev.clone()),
    );
    assert!(is(&e, RESPONSE_EXCEPTION));
    assert!(same_request(&req, e.get_request()));
    assert!(same_response(&res, e.get_response()));
    assert_eq!("foo", message(&e));
    assert!(same_object(&prev, e.get_previous()));
}
