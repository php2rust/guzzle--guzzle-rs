//! Streams that give recorded reads, for the response body streams.
//!
//! Upstream: none

use std::collections::VecDeque;
use std::fmt::Debug;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use guzzle_psr7::exception::{self, TIMEOUT_EXCEPTION};
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::utils::{StreamSource, stream_for};
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Thrown, Value};
use psr_http_message::Stream as PsrStream;

use crate::support::arr;

/// `Utils::streamFor($string)`.
pub fn stream(contents: &[u8]) -> PsrStream {
    let source = StreamSource::Value(Value::String(contents.into()));
    stream_for(source, &PhpArray::new()).unwrap()
}

/// `new TimeoutException('Unable to read from stream: timed out')`.
pub fn timeout() -> Thrown {
    exception::new(TIMEOUT_EXCEPTION, "Unable to read from stream: timed out")
}

/// The reads of a transport, in order: data or an exception. A read after
/// the last one gives nothing.
#[derive(Clone, Default)]
pub struct Pieces {
    pieces: Arc<Mutex<VecDeque<Result<PhpString, Thrown>>>>,
    reads: Arc<AtomicUsize>,
}

impl Pieces {
    /// The pieces of a transport that only gives data.
    pub fn of<T: AsRef<[u8]>>(pieces: impl IntoIterator<Item = T>) -> Self {
        Self::with(pieces.into_iter().map(|p| Ok(p.as_ref().into())))
    }

    /// The pieces of a transport.
    pub fn with(pieces: impl IntoIterator<Item = Result<PhpString, Thrown>>) -> Self {
        Self {
            pieces: Arc::new(Mutex::new(pieces.into_iter().collect())),
            reads: Arc::default(),
        }
    }

    /// How often the transport was read.
    pub fn reads(&self) -> usize {
        self.reads.load(Ordering::Relaxed)
    }

    /// The methods `read` and `eof` of the transport.
    pub fn methods(&self) -> FnMethods {
        let (read, eof) = (self.clone(), self.clone());
        FnMethods::new()
            .read(move |_| {
                read.reads.fetch_add(1, Ordering::Relaxed);
                let piece = read.pieces.lock().unwrap().pop_front();
                piece.unwrap_or_else(|| Ok(PhpString::default()))
            })
            .eof(move || Ok(eof.pieces.lock().unwrap().is_empty()))
    }

    /// `FnStream::decorate(Utils::streamFor(''), ...)` with the reads and a
    /// `timed_out` flag in the metadata.
    pub fn transport(&self, timed_out: bool) -> PsrStream {
        let methods = self.methods().get_metadata(timed_out_metadata(timed_out));
        FnStream::decorate(&stream(b""), methods)
    }
}

/// A `getMetadata()` that only knows the key `timed_out`.
pub fn timed_out_metadata(
    timed_out: bool,
) -> impl Fn(Option<&[u8]>) -> Result<Value, Thrown> + Send + Sync + 'static {
    move |key| {
        let timed_out = Value::Bool(timed_out);
        Ok(match key {
            None => Value::Array(arr([("timed_out", timed_out)])),
            Some(b"timed_out") => timed_out,
            Some(_) => Value::Null,
        })
    }
}

/// `assertFalse($stream->getMetadata('timed_out'))` and
/// `assertFalse($stream->getMetadata()['timed_out'])`.
#[track_caller]
pub fn assert_not_timed_out(stream: &PsrStream) {
    assert_eq!(stream.get_metadata(Some(b"timed_out")), Value::Bool(false));
    let expected = arr([("timed_out", Value::Bool(false))]);
    assert_eq!(stream.get_metadata(None), Value::Array(expected));
}

/// A `\RuntimeException`, and no timeout, with this message.
#[track_caller]
pub fn assert_failure<T: Debug>(result: Result<T, Thrown>, message: &str) -> Thrown {
    let failure = result.unwrap_err();
    assert_eq!(failure.class, "RuntimeException");
    assert_eq!(failure.message.to_string(), message);
    failure
}
