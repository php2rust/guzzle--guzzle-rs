//! Port of Handler/DeadlineSourceStream.php: every read of a buffered
//! response's transport observes the deadline of the `timeout` option.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/DeadlineSourceStream.php

#[expect(
    clippy::disallowed_types,
    reason = "a PSR-7 stream is a shared handle (psr_http_message::Stream)"
)]
use std::sync::Arc;

use guzzle_psr7::exception::{self, TIMEOUT_EXCEPTION};
use guzzle_psr7::stream_decorator_trait::StreamDecoratorTrait;
use php2rs_compatibility_tools::value::stream::Resource;
use php2rs_compatibility_tools::value::{PhpString, Thrown, Value};
use psr_http_message::{Stream as PsrStream, StreamInterface, Whence};

use super::clock;
use super::stream_methods::decorated;

/// Seconds between two reads of a transport that has no data.
const POLL_INTERVAL: f64 = 0.05;

/// `GuzzleHttp\Handler\DeadlineSourceStream`.
///
/// The transport must be in
/// non-blocking mode: reads return the bytes that are available and poll
/// briefly for more, so that the deadline is checked between packets.
pub struct DeadlineSourceStream {
    stream: PsrStream,
    deadline: f64,
    read_timeout: Option<f64>,
}

impl DeadlineSourceStream {
    /// `new DeadlineSourceStream($stream, $deadline, $readTimeout)`: a
    /// deadline on the clock of [`clock::now`] and an idle timeout per
    /// read, in seconds.
    #[expect(
        clippy::disallowed_types,
        reason = "a PSR-7 stream is a shared handle (psr_http_message::Stream)"
    )]
    pub fn new(stream: PsrStream, deadline: f64, read_timeout: Option<f64>) -> Arc<Self> {
        Arc::new(Self {
            stream,
            deadline,
            read_timeout,
        })
    }
}

fn timed_out() -> Thrown {
    exception::new(TIMEOUT_EXCEPTION, "Unable to read from stream: timed out")
}

impl StreamDecoratorTrait for DeadlineSourceStream {
    fn stream(&self) -> Result<PsrStream, Thrown> {
        Ok(self.stream.clone())
    }
}

impl StreamInterface for DeadlineSourceStream {
    decorated!(
        to_php_string,
        close,
        detach,
        detach_clone,
        get_size,
        tell,
        eof,
        is_seekable,
        seek,
        is_writable,
        write,
        is_readable,
        get_contents,
        get_metadata,
    );

    fn read(&self, length: i64) -> Result<PhpString, Thrown> {
        let mut idle_start = None;
        loop {
            let remaining = self.deadline - clock::now();
            if remaining <= 0.0 {
                return Err(timed_out());
            }
            let data = self.stream.read(length)?;
            if !data.as_bytes().is_empty() || self.stream.eof() {
                return Ok(data);
            }
            let now = clock::now();
            let idle = now - *idle_start.get_or_insert(now);
            let mut wait = remaining.min(POLL_INTERVAL);
            if let Some(read_timeout) = self.read_timeout {
                if idle >= read_timeout {
                    return Err(timed_out());
                }
                wait = wait.min(read_timeout - idle);
            }
            #[expect(clippy::cast_possible_truncation, reason = "PHP's (int) cast")]
            clock::sleep((wait * 1e6).ceil() as i64);
        }
    }
}
