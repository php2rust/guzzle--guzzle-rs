//! Port of guzzlehttp/guzzle 8.7.0: the parts that symfony/http-client's
//! `GuzzleHttpHandler` uses.
//!
//! Ported now: the exceptions and `TransferStats`. The other classes are
//! pending (see `parity/classes/`). Requests and responses are the
//! `guzzle-psr7` types; exceptions are PHP objects (php-value
//! [`Value`](php_value::Value)s), as promises are rejected with them.
//!
//! guzzlehttp/guzzle copyright (c) 2011-2016 Michael Dowling, Jeremy Lindblom,
//! Graham Campbell, Márk Sági-Kazár, Tobias Schultze, Tobias Nyholm and
//! George Mponos; MIT.
//!
//! Upstream: none

#![forbid(unsafe_code)]

pub mod exception;
pub mod transfer_stats;

pub use transfer_stats::TransferStats;
