//! Port of Handler/DeclaredLengthStream.php: ends a streamed response body
//! at its declared `Content-Length`.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/DeclaredLengthStream.php

use std::sync::{Arc, Mutex};

use guzzle_psr7::exception;
use guzzle_psr7::stream_decorator_trait::StreamDecoratorTrait;
use php2rs_compatibility_tools::value::stream::Resource;
use php2rs_compatibility_tools::value::{PhpString, Thrown, Value};
use psr_http_message::{Stream as PsrStream, StreamInterface, Whence};

use super::stream_methods::{decorated, metadata_after_failure};
use crate::php::lock;

struct State {
    remaining: i64,
    failure: Option<Thrown>,
}

/// `GuzzleHttp\Handler\DeclaredLengthStream`: reads never take bytes past
/// the response message, and a transport that ends before the declared
/// length fails the read.
pub struct DeclaredLengthStream {
    stream: PsrStream,
    state: Mutex<State>,
}

impl DeclaredLengthStream {
    /// `new DeclaredLengthStream($stream, $declaredLength)`.
    #[expect(
        clippy::disallowed_types,
        reason = "a PSR-7 stream is a shared handle (psr_http_message::Stream)"
    )]
    pub fn new(stream: PsrStream, declared_length: i64) -> Arc<Self> {
        Arc::new(Self {
            stream,
            state: Mutex::new(State {
                remaining: declared_length,
                failure: None,
            }),
        })
    }
}

impl StreamDecoratorTrait for DeclaredLengthStream {
    fn stream(&self) -> Result<PsrStream, Thrown> {
        Ok(self.stream.clone())
    }
}

impl StreamInterface for DeclaredLengthStream {
    decorated!(
        to_php_string,
        close,
        detach,
        get_size,
        tell,
        is_writable,
        write,
        is_readable,
        get_contents,
    );

    /// A copy has its own copy of the transport, so detaching it leaves
    /// this body readable.
    fn detach_clone(&self) -> Result<Option<Resource>, Thrown> {
        self.stream.detach_clone()
    }

    fn eof(&self) -> bool {
        lock(&self.state).remaining == 0
    }

    fn is_seekable(&self) -> bool {
        false
    }

    fn seek(&self, _: i64, _: Whence) -> Result<(), Thrown> {
        Err(exception::runtime(
            "Cannot seek a response body bounded by its declared Content-Length",
        ))
    }

    fn read(&self, length: i64) -> Result<PhpString, Thrown> {
        if length < 0 {
            return Err(exception::runtime("Length parameter cannot be negative"));
        }
        let mut state = lock(&self.state);
        if let Some(failure) = &state.failure {
            return Err(failure.clone());
        }
        if length == 0 || state.remaining == 0 {
            return Ok(PhpString::default());
        }
        let data = self.stream.read(length.min(state.remaining))?;
        if data.as_bytes().is_empty() && self.stream.eof() {
            let failure = exception::runtime(
                "Response body ended before the declared Content-Length was reached",
            );
            state.failure = Some(failure.clone());
            return Err(failure);
        }
        state.remaining -= i64::try_from(data.as_bytes().len()).unwrap_or(i64::MAX);
        drop(state);
        Ok(data)
    }

    fn get_metadata(&self, key: Option<&[u8]>) -> Value {
        let failed = lock(&self.state).failure.is_some();
        metadata_after_failure(&self.stream, key, failed)
    }
}
