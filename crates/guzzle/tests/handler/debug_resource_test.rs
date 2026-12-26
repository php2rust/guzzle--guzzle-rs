//! Upstream: guzzlehttp/guzzle tests/Handler/DebugResourceTest.php

use php2rs_compatibility_tools::value::stream::is_resource;
use php2rs_guzzle_guzzle::handler::debug_resource;

#[test]
fn test_returns_debug_resource() {
    assert!(is_resource(&debug_resource::from(None)));
}
