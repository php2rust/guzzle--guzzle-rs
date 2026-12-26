//! Port of Handler/EncodedBodyStream.php: counts the encoded bytes of a
//! response beneath a stream that decodes them.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/EncodedBodyStream.php

use std::sync::{Arc, Mutex};

use guzzle_psr7::exception;
use guzzle_psr7::stream_decorator_trait::StreamDecoratorTrait;
use php2rs_compatibility_tools::value::stream::Resource;
use php2rs_compatibility_tools::value::{PhpString, Thrown, Value};
use psr_http_message::{Stream as PsrStream, StreamInterface, Whence};

use super::header_processor::content_length_to_int;
use super::stream_methods::decorated;
use super::transfer_byte_counter::add_body_length;
use crate::php::lock;

/// `GuzzleHttp\Handler\EncodedBodyStream`: a positive `Content-Length`
/// bounds the reads, so that a decoder cannot take bytes past the response
/// message.
pub struct EncodedBodyStream {
    stream: PsrStream,
    limit: Option<i64>,
    bytes_read: Mutex<i64>,
}

impl EncodedBodyStream {
    /// `new EncodedBodyStream($stream, $declaredLength)`.
    #[expect(
        clippy::disallowed_types,
        reason = "a PSR-7 stream is a shared handle (psr_http_message::Stream)"
    )]
    pub fn new(stream: PsrStream, declared_length: &[u8]) -> Arc<Self> {
        Arc::new(Self {
            stream,
            limit: content_length_to_int(Some(declared_length)).filter(|&limit| limit > 0),
            bytes_read: Mutex::new(0),
        })
    }

    /// `getBytesRead()`.
    pub fn get_bytes_read(&self) -> i64 {
        *lock(&self.bytes_read)
    }
}

impl StreamDecoratorTrait for EncodedBodyStream {
    fn stream(&self) -> Result<PsrStream, Thrown> {
        Ok(self.stream.clone())
    }
}

impl StreamInterface for EncodedBodyStream {
    decorated!(
        to_php_string,
        close,
        detach,
        detach_clone,
        get_size,
        tell,
        is_writable,
        write,
        is_readable,
        get_contents,
        get_metadata,
    );

    fn eof(&self) -> bool {
        self.limit
            .is_some_and(|limit| self.get_bytes_read() >= limit)
            || self.stream.eof()
    }

    fn is_seekable(&self) -> bool {
        false
    }

    fn seek(&self, _: i64, _: Whence) -> Result<(), Thrown> {
        Err(exception::runtime(
            "Cannot seek a stream while tracking encoded response bytes",
        ))
    }

    fn read(&self, mut length: i64) -> Result<PhpString, Thrown> {
        if length < 0 {
            return Err(exception::runtime("Length parameter cannot be negative"));
        }
        let mut bytes_read = lock(&self.bytes_read);
        if let Some(limit) = self.limit {
            let remaining = limit - *bytes_read;
            if remaining == 0 {
                return Ok(PhpString::default());
            }
            length = length.min(remaining);
        }
        let data = self.stream.read(length)?;
        *bytes_read = add_body_length(*bytes_read, data.as_bytes().len())?;
        drop(bytes_read);
        Ok(data)
    }
}
