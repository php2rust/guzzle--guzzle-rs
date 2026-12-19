//! Port of Multiplexing.php: the values of the `multiplex` option.
//!
//! Upstream: guzzlehttp/guzzle src/Multiplexing.php

/// `Multiplexing::NONE`.
pub const NONE: &str = "none";
/// `Multiplexing::EAGER`.
pub const EAGER: &str = "eager";
/// `Multiplexing::WAIT`.
pub const WAIT: &str = "wait";
/// `Multiplexing::REQUIRE_EAGER`.
pub const REQUIRE_EAGER: &str = "require_eager";
/// `Multiplexing::REQUIRE_WAIT`.
pub const REQUIRE_WAIT: &str = "require_wait";
