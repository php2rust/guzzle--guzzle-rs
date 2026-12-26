//! Upstream: guzzlehttp/guzzle tests/Handler/ClockTest.php

use php2rs_guzzle_guzzle::handler::clock;

#[test]
fn test_now() {
    assert!(clock::now() > 0.0);
}
