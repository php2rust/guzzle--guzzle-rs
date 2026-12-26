//! Port of tests/TransferStatsTest.php.
//!
//! Upstream: guzzlehttp/guzzle tests/TransferStatsTest.php

use std::sync::Arc;

use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::value::{Key, PhpArray, Value};
use php2rs_guzzle_guzzle::TransferStats;
use psr_http_message::RequestInterface;

use crate::support::{same_request, same_response};

#[test]
fn test_has_data() {
    let request = Request::new(b"GET", "http://foo.com", &PhpArray::new(), None, b"1.1").unwrap();
    let response = Response::ok();
    let mut handler_stats = PhpArray::new();
    handler_stats.insert(Key::from("foo"), Value::from("bar"));
    let stats = TransferStats::new(
        request.clone(),
        Some(response.clone()),
        Some(10.5),
        Value::Null,
        handler_stats.clone(),
    );
    assert!(same_request(&request, stats.get_request()));
    assert!(same_response(&response, stats.get_response()));
    assert!(stats.has_response());
    assert_eq!(&handler_stats, stats.get_handler_stats());
    assert_eq!(Value::from("bar"), stats.get_handler_stat(b"foo"));
    assert!(Arc::ptr_eq(&request.get_uri(), &stats.get_effective_uri()));
    assert_eq!(Some(10.5), stats.get_transfer_time());
    assert_eq!(&Value::Null, stats.get_handler_error_data());
}
