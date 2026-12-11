//! The tests of guzzlehttp/guzzle, one binary.
//!
//! Upstream: none

#![expect(clippy::unwrap_used, reason = "tests")]
#![expect(
    clippy::disallowed_types,
    reason = "PHP objects and PSR-7 URIs and streams are Arc handles: the tests compare them"
)]

mod support;

mod exception;
mod transfer_stats_test;
