//! Port of Handler/InflateBodyStream.php: inflates a gzip or deflate
//! encoded response body as the encoded bytes arrive.
//!
//! zlib is flate2 over zlib-rs, as in guzzle-psr7.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/InflateBodyStream.php

use std::mem;
use std::sync::{Arc, Mutex};

use flate2::{Decompress, FlushDecompress, Status};
use guzzle_psr7::stream_wrapper::StreamWrapper;
use guzzle_psr7::{exception, utils};
use php2rs_compatibility_tools::value::stream::Resource;
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Thrown, Value};
use psr_http_message::{Stream as PsrStream, StreamInterface, Whence};

use super::stream_methods::metadata_after_failure;
use super::transfer_byte_counter::add_body_length;
use crate::php::lock;

const CHUNK_SIZE: i64 = 8192;

/// How much one call of zlib may give.
const OUTPUT_SIZE: usize = 0x8000;

const INVALID_DATA: &str = "Unable to decode the response body: invalid gzip or deflate data";
const TRAILING_DATA: &str =
    "Unable to decode the response body: unexpected data after the compressed stream";

/// A format of compressed data (`ZLIB_ENCODING_*`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Raw,
    Gzip,
    Deflate,
}

/// What one `inflate_add()` call gives.
struct Inflated {
    decoded: Vec<u8>,
    consumed: usize,
    finished: bool,
}

/// `inflate_add($context, $encoded)`; `None` for invalid data.
fn inflate_add(context: &mut Decompress, encoded: &[u8]) -> Option<Inflated> {
    let mut decoded = Vec::new();
    let mut output = vec![0; OUTPUT_SIZE];
    let mut consumed = 0;
    loop {
        let (total_in, total_out) = (context.total_in(), context.total_out());
        let status = context
            .decompress(&encoded[consumed..], &mut output, FlushDecompress::Sync)
            .ok()?;
        consumed += usize::try_from(context.total_in() - total_in).ok()?;
        let produced = usize::try_from(context.total_out() - total_out).ok()?;
        decoded.extend_from_slice(&output[..produced]);
        let finished = status == Status::StreamEnd;
        // zlib leaves room in the output once it has used the input up.
        if finished || produced < OUTPUT_SIZE {
            return Some(Inflated {
                decoded,
                consumed,
                finished,
            });
        }
    }
}

/// The `InflateContext`: an object, which a copy of the body shares.
#[expect(
    clippy::disallowed_types,
    reason = "PHP's clone copies the handle of the object"
)]
type Context = Arc<Mutex<Decompress>>;

/// The decoder of the body.
#[derive(Clone, Default)]
struct Decoder {
    /// How many unknown bytes may follow raw deflate data; `None` when the
    /// body is not labelled "deflate" and cannot be raw.
    raw_allowance: Option<usize>,
    context: Option<Context>,
    /// The first byte, while the second is awaited.
    header: Vec<u8>,
    buffer: Vec<u8>,
    offset: usize,
    finished: bool,
    trailing_allowance: usize,
    error: Option<Thrown>,
}

impl Decoder {
    /// Remembers the failure, which every later read gives.
    fn fail(&mut self, message: &str) -> Thrown {
        self.error.insert(exception::runtime(message)).clone()
    }

    const fn is_drained(&self) -> bool {
        self.offset == self.buffer.len()
    }

    /// Decodes the next piece of the body into the buffer.
    fn push(&mut self, encoded: &[u8]) -> Result<(), Thrown> {
        if !self.finished {
            self.buffer = self.inflate(encoded)?;
            self.offset = 0;
            return Ok(());
        }
        if self.allow_trailing(encoded.len()) {
            return Ok(());
        }
        Err(self.fail(TRAILING_DATA))
    }

    fn inflate(&mut self, encoded: &[u8]) -> Result<Vec<u8>, Thrown> {
        if let Some(context) = &self.context {
            let inflated = inflate_add(&mut lock(context), encoded);
            return self.take_inflated(inflated, encoded.len());
        }
        self.header.extend_from_slice(encoded);
        if self.header.len() < 2 {
            return Ok(Vec::new());
        }
        let encoded = mem::take(&mut self.header);
        // zlib picks the format this way for the window bits 15 + 32.
        let encoding = if encoded.starts_with(b"\x1f\x8b") {
            Encoding::Gzip
        } else {
            Encoding::Deflate
        };
        let mut inflated = self.start(encoding, &encoded);
        // Like libcurl, decode deflate data that zlib rejects in the first
        // call as raw deflate, which may be followed by up to 4 unknown
        // bytes such as the checksum of a zlib stream missing its header.
        if inflated.is_none()
            && encoding == Encoding::Deflate
            && let Some(allowance) = self.raw_allowance
        {
            self.trailing_allowance = allowance;
            inflated = self.start(Encoding::Raw, &encoded);
        }
        self.take_inflated(inflated, encoded.len())
    }

    /// Decodes the first bytes in this format.
    fn start(&mut self, encoding: Encoding, encoded: &[u8]) -> Option<Inflated> {
        let mut context = match encoding {
            Encoding::Raw => Decompress::new(false),
            Encoding::Gzip => Decompress::new_gzip(15),
            Encoding::Deflate => Decompress::new(true),
        };
        let inflated = inflate_add(&mut context, encoded);
        self.context = Some(Context::new(Mutex::new(context)));
        inflated
    }

    fn take_inflated(
        &mut self,
        inflated: Option<Inflated>,
        encoded: usize,
    ) -> Result<Vec<u8>, Thrown> {
        let Some(inflated) = inflated else {
            return Err(self.fail(INVALID_DATA));
        };
        self.finished = inflated.finished;
        if self.finished && !self.allow_trailing(encoded - inflated.consumed) {
            // Thrown only after the bytes decoded so far have been read.
            self.fail(TRAILING_DATA);
        }
        Ok(inflated.decoded)
    }

    const fn allow_trailing(&mut self, length: usize) -> bool {
        if length > self.trailing_allowance {
            return false;
        }
        self.trailing_allowance -= length;
        true
    }
}

#[derive(Clone)]
struct State {
    stream: Option<PsrStream>,
    decoder: Decoder,
    position: i64,
    /// Whether `detach()` may hand the decoder over.
    detachable: bool,
}

impl State {
    fn attached(&self) -> Result<PsrStream, Thrown> {
        self.stream
            .clone()
            .ok_or_else(|| exception::runtime("Stream is detached"))
    }

    /// The resource `detach()` gives: it keeps yielding decoded bytes. Its
    /// decoder cannot be detached again, so casting the resource to a
    /// descriptor fails.
    #[expect(
        clippy::disallowed_types,
        reason = "a PSR-7 stream is a shared handle (psr_http_message::Stream)"
    )]
    fn hand_over(&self) -> Option<Resource> {
        if self.stream.is_none() || !self.detachable {
            return None;
        }
        let stream = InflateBodyStream {
            state: Mutex::new(Self {
                detachable: false,
                ..self.clone()
            }),
        };
        StreamWrapper::get_resource(Arc::new(stream)).ok()
    }

    /// `release()`: gives the stream, which the body no longer has.
    fn release(&mut self) -> Option<PsrStream> {
        self.decoder.context = None;
        self.decoder.buffer = Vec::new();
        self.decoder.offset = 0;
        self.stream.take()
    }
}

/// `GuzzleHttp\Handler\InflateBodyStream`.
///
/// A read returns the bytes decoded so far instead of waiting to fill the
/// requested length, and invalid compressed data always fails the read. As
/// with libcurl, data after the compressed stream, beyond up to 4 bytes
/// after raw deflate data, fails the read that follows the last decoded
/// byte.
pub struct InflateBodyStream {
    state: Mutex<State>,
}

impl InflateBodyStream {
    /// `new InflateBodyStream($stream, $deflate)`; `deflate` is whether the
    /// body is labelled "deflate", which also accepts raw deflate data.
    #[expect(
        clippy::disallowed_types,
        reason = "a PSR-7 stream is a shared handle (psr_http_message::Stream)"
    )]
    pub fn new(stream: PsrStream, deflate: bool) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                stream: Some(stream),
                decoder: Decoder {
                    raw_allowance: deflate.then_some(4),
                    ..Decoder::default()
                },
                position: 0,
                detachable: true,
            }),
        })
    }
}

impl StreamInterface for InflateBodyStream {
    fn to_php_string(&self) -> Result<PhpString, Thrown> {
        self.get_contents()
    }

    fn close(&self) -> Result<(), Thrown> {
        let stream = lock(&self.state).release();
        stream.map_or(Ok(()), |stream| stream.close())
    }

    fn detach(&self) -> Option<Resource> {
        let mut state = lock(&self.state);
        let resource = state.hand_over();
        state.release();
        drop(state);
        resource
    }

    /// The copy hands a decoder over, and this body goes on with the same
    /// zlib context.
    fn detach_clone(&self) -> Result<Option<Resource>, Thrown> {
        Ok(lock(&self.state).hand_over())
    }

    fn get_size(&self) -> Result<Option<i64>, Thrown> {
        Ok(None)
    }

    fn tell(&self) -> Result<i64, Thrown> {
        let state = lock(&self.state);
        state.attached()?;
        Ok(state.position)
    }

    /// A failed body never ends, so that readers see the failure instead of
    /// a clean end of the stream.
    fn eof(&self) -> bool {
        let state = lock(&self.state);
        let drained = state.decoder.error.is_none() && state.decoder.is_drained();
        let stream = state.stream.clone();
        drop(state);
        stream.is_none_or(|stream| drained && stream.eof())
    }

    fn is_seekable(&self) -> bool {
        false
    }

    fn seek(&self, _: i64, _: Whence) -> Result<(), Thrown> {
        Err(exception::runtime("Stream is not seekable"))
    }

    fn is_writable(&self) -> bool {
        false
    }

    fn write(&self, _: &[u8]) -> Result<i64, Thrown> {
        Err(exception::runtime("Cannot write to a non-writable stream"))
    }

    fn is_readable(&self) -> bool {
        let stream = lock(&self.state).stream.clone();
        stream.is_some_and(|stream| stream.is_readable())
    }

    fn read(&self, length: i64) -> Result<PhpString, Thrown> {
        let mut state = lock(&self.state);
        let stream = state.attached()?;
        let Ok(length) = usize::try_from(length) else {
            return Err(exception::runtime("Length parameter cannot be negative"));
        };
        if length == 0 {
            return Ok(PhpString::default());
        }
        while state.decoder.is_drained() {
            if let Some(error) = &state.decoder.error {
                return Err(error.clone());
            }
            let encoded = stream.read(CHUNK_SIZE)?;
            if encoded.as_bytes().is_empty() {
                return Ok(PhpString::default());
            }
            state.decoder.push(encoded.as_bytes())?;
        }
        let rest = &state.decoder.buffer[state.decoder.offset..];
        let data = PhpString::from(&rest[..length.min(rest.len())]);
        let read = data.as_bytes().len();
        state.decoder.offset += read;
        state.position = add_body_length(state.position, read)?;
        drop(state);
        Ok(data)
    }

    fn get_contents(&self) -> Result<PhpString, Thrown> {
        utils::copy_to_string(self, -1)
    }

    fn get_metadata(&self, key: Option<&[u8]>) -> Value {
        let state = lock(&self.state);
        let failed = state.decoder.error.is_some();
        let stream = state.stream.clone();
        drop(state);
        match (stream, key) {
            (Some(stream), key) => metadata_after_failure(&stream, key, failed),
            (None, None) => Value::Array(PhpArray::new()),
            (None, Some(_)) => Value::Null,
        }
    }
}
