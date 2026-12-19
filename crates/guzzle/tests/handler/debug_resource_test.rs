//! Upstream: guzzlehttp/guzzle tests/Handler/DebugResourceTest.php

use guzzle::handler::debug_resource;
use php_value::stream::is_resource;

#[test]
fn test_returns_debug_resource() {
    assert!(is_resource(&debug_resource::from(None)));
}
