//! Port of TransportSharing.php: the values of the `transport_sharing`
//! client option.
//!
//! Upstream: guzzlehttp/guzzle src/TransportSharing.php

/// `TransportSharing::NONE`.
pub const NONE: &str = "none";
/// `TransportSharing::HANDLER_PREFER`.
pub const HANDLER_PREFER: &str = "handler_prefer";
/// `TransportSharing::HANDLER_REQUIRE`.
pub const HANDLER_REQUIRE: &str = "handler_require";
/// `TransportSharing::PERSISTENT_PREFER`.
pub const PERSISTENT_PREFER: &str = "persistent_prefer";
/// `TransportSharing::PERSISTENT_REQUIRE`.
pub const PERSISTENT_REQUIRE: &str = "persistent_require";
