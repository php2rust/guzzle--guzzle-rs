//! Port of Handler/TransportStream.php: the stream that wraps a response
//! transport, so that a read never waits on the network while PHP still
//! holds bytes it has already received.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/TransportStream.php

#[expect(
    clippy::disallowed_types,
    reason = "a PSR-7 stream is a shared handle (psr_http_message::Stream)"
)]
use std::sync::Arc;

use guzzle_psr7::stream_decorator_trait::StreamDecoratorTrait;
use php2rs_compatibility_tools::value::stream::Resource;
use php2rs_compatibility_tools::value::{PhpString, Thrown, Value};
use psr_http_message::{Stream as PsrStream, StreamInterface, Whence};

use super::stream_methods::decorated;

/// `GuzzleHttp\Handler\TransportStream`.
pub struct TransportStream {
    stream: PsrStream,
    offset: i64,
}

impl TransportStream {
    /// `new TransportStream($stream, $offset)`: positions count from the
    /// offset, the transport's position at the start of the body.
    #[expect(
        clippy::disallowed_types,
        reason = "a PSR-7 stream is a shared handle (psr_http_message::Stream)"
    )]
    pub fn new(stream: PsrStream, offset: i64) -> Arc<Self> {
        Arc::new(Self { stream, offset })
    }
}

impl StreamDecoratorTrait for TransportStream {
    fn stream(&self) -> Result<PsrStream, Thrown> {
        Ok(self.stream.clone())
    }
}

impl StreamInterface for TransportStream {
    decorated!(
        to_php_string,
        close,
        detach,
        get_size,
        eof,
        is_seekable,
        seek,
        is_writable,
        write,
        is_readable,
        get_contents,
        get_metadata,
    );

    /// A copy has its own copy of the transport, so detaching it leaves
    /// this body readable.
    fn detach_clone(&self) -> Result<Option<Resource>, Thrown> {
        self.stream.detach_clone()
    }

    fn tell(&self) -> Result<i64, Thrown> {
        Ok(self.stream.tell()? - self.offset)
    }

    /// Reads at most the bytes PHP has buffered, if it has any.
    fn read(&self, length: i64) -> Result<PhpString, Thrown> {
        let length = match self.stream.get_metadata(Some(b"unread_bytes")) {
            Value::Int(buffered) if buffered > 0 => length.min(buffered),
            _ => length,
        };
        self.stream.read(length)
    }
}
