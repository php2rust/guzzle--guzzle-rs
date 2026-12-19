//! Upstream: guzzlehttp/guzzle tests/Handler/ClockTest.php

use guzzle::handler::clock;

#[test]
fn test_now() {
    assert!(clock::now() > 0.0);
}
