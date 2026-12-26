//! Port of BodySummarizer.php and BodySummarizerInterface.php: the start
//! of a message body, for exception messages.
//!
//! Upstream: guzzlehttp/guzzle src/BodySummarizer.php src/BodySummarizerInterface.php

use guzzle_psr7::message;
use php2rs_compatibility_tools::value::{PhpString, Value};
use psr_http_message::MessageInterface;

use crate::php::catch_exception;

/// `GuzzleHttp\BodySummarizerInterface`.
pub trait BodySummarizerInterface: Send + Sync {
    /// `summarize($message)`: the summary, `None` when there is none. An
    /// `\Error` the body throws is thrown on.
    fn summarize(&self, message: &dyn MessageInterface) -> Result<Option<PhpString>, Value>;
}

/// `GuzzleHttp\BodySummarizer`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BodySummarizer {
    truncate_at: Option<i64>,
}

impl BodySummarizer {
    /// `new BodySummarizer($truncateAt)`.
    pub const fn new(truncate_at: Option<i64>) -> Self {
        Self { truncate_at }
    }
}

impl BodySummarizerInterface for BodySummarizer {
    /// `Message::bodySummary()`, or `None` when it throws an
    /// `\Exception`.
    fn summarize(&self, message: &dyn MessageInterface) -> Result<Option<PhpString>, Value> {
        match message::body_summary(message, self.truncate_at) {
            Ok(summary) => Ok(summary),
            Err(thrown) => catch_exception(thrown).map(|_| None),
        }
    }
}
