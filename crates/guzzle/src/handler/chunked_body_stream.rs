//! Port of Handler/ChunkedBodyStream.php: decodes the chunked transfer
//! coding of a response body, with the framing rules libcurl applies.
//!
//! `detach()` of an unread body gives a resource over the decoder, with the
//! metadata of the transport: the port has no `dechunk` filter to put on
//! the transport.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/ChunkedBodyStream.php

use std::sync::{Arc, Mutex};

use guzzle_psr7::exception;
use guzzle_psr7::stream_decorator_trait::StreamDecoratorTrait;
use guzzle_psr7::stream_wrapper::StreamWrapper;
use php2rs_compatibility_tools::value::stream::Resource;
use php2rs_compatibility_tools::value::{PhpString, Thrown, Value};
use psr_http_message::{Stream as PsrStream, StreamInterface, Whence};

use super::dechunked_resource::dechunked_resource;
use super::stream_methods::{decorated, metadata_after_failure};
use super::transfer_byte_counter::add_body_length;
use crate::php::lock;

const READ_SIZE: i64 = 8192;

const MAX_SIZE_DIGITS: usize = 17;

/// libcurl's limit of a trailer line.
const MAX_TRAILER_LINE_LENGTH: usize = 4093;

/// libcurl's limit of the header section.
const MAX_TRAILER_SECTION_LENGTH: usize = 307_200;

const INVALID_SIZE: &str = "Invalid chunked response body: invalid chunk size";
const INVALID_TRAILER: &str = "Invalid chunked response body: invalid trailer section";

/// What the decoder expects next.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Expect {
    #[default]
    Size,
    SizeLine,
    Data,
    DataEnd,
    Trailer,
    TrailerCr,
    FinalCr,
    Done,
}

/// The decoder: the bytes of the transport and the state of the framing.
#[derive(Clone, Default)]
struct Decoder {
    buffer: Vec<u8>,
    offset: usize,
    expect: Expect,
    digits: Vec<u8>,
    remaining: usize,
    line: Vec<u8>,
    trailer_length: usize,
    failure: Option<Thrown>,
}

/// The number of leading bytes that match (`strspn()`).
fn span(bytes: &[u8], matches: impl Fn(&u8) -> bool) -> usize {
    bytes.iter().take_while(|byte| matches(byte)).count()
}

/// `hexdec($digits)`, when it fits.
fn parse_hex(digits: &[u8]) -> Option<usize> {
    usize::from_str_radix(str::from_utf8(digits).ok()?, 16).ok()
}

impl Decoder {
    fn rest(&self) -> &[u8] {
        &self.buffer[self.offset..]
    }

    /// Takes what the transport gave.
    fn push(&mut self, data: &[u8]) {
        self.buffer.drain(..self.offset);
        self.offset = 0;
        self.buffer.extend_from_slice(data);
    }

    fn clear(&mut self) {
        self.buffer.clear();
        self.offset = 0;
    }

    /// `decode($length)`: up to `length` bytes from the buffer, and any
    /// framing after them, so the end of the body is noticed without
    /// another transport read.
    fn decode(&mut self, length: usize) -> Result<Vec<u8>, Thrown> {
        let mut data = Vec::new();
        if let Err(failure) = self.decode_into(&mut data, length) {
            self.failure = Some(failure.clone());
            if data.is_empty() {
                return Err(failure);
            }
        }
        Ok(data)
    }

    fn decode_into(&mut self, data: &mut Vec<u8>, length: usize) -> Result<(), Thrown> {
        while !self.rest().is_empty() {
            let wanted = length - data.len();
            match self.expect {
                Expect::Done => break,
                Expect::Data => {
                    let take = self.remaining.min(wanted).min(self.rest().len());
                    if take == 0 {
                        break;
                    }
                    data.extend_from_slice(&self.rest()[..take]);
                    self.offset += take;
                    self.remaining -= take;
                    if self.remaining == 0 {
                        self.expect = Expect::DataEnd;
                    }
                }
                Expect::Size => {
                    if !self.digits.is_empty() || !self.decode_chunks(data, wanted) {
                        self.decode_size()?;
                    }
                }
                Expect::SizeLine => self.skip_size_line(),
                Expect::DataEnd => self.decode_data_end()?,
                Expect::Trailer => self.decode_trailer()?,
                Expect::TrailerCr | Expect::FinalCr => self.decode_trailer_line_feed()?,
            }
        }
        Ok(())
    }

    /// `decodeChunks($length)`: decodes buffered chunks in bulk, and leaves
    /// the state at the first chunk that needs more care. `false` when it
    /// takes nothing.
    fn decode_chunks(&mut self, data: &mut Vec<u8>, mut length: usize) -> bool {
        let start = self.offset;
        loop {
            let rest = &self.buffer[self.offset..];
            // Up to seven digits, which fit any integer.
            let digits = span(&rest[..rest.len().min(8)], u8::is_ascii_hexdigit);
            if digits == 8 {
                break;
            }
            let (Some(size), Some(line_end)) = (
                parse_hex(&rest[..digits]),
                rest.iter().position(|&b| b == b'\n'),
            ) else {
                break;
            };
            self.offset += line_end + 1;
            if size == 0 {
                self.expect = Expect::Trailer;
                break;
            }
            let rest = &rest[line_end + 1..];
            if size > length || size > rest.len() {
                self.remaining = size;
                self.expect = Expect::Data;
                break;
            }
            let (chunk, after) = rest.split_at(size);
            data.extend_from_slice(chunk);
            length -= size;
            self.offset += size;
            if after.starts_with(b"\r\n") {
                self.offset += 2;
            } else if after.starts_with(b"\n") {
                self.offset += 1;
            } else {
                self.expect = Expect::DataEnd;
                break;
            }
        }
        self.offset != start
    }

    fn decode_size(&mut self) -> Result<(), Thrown> {
        let count = span(self.rest(), u8::is_ascii_hexdigit);
        self.digits
            .extend_from_slice(&self.buffer[self.offset..self.offset + count]);
        self.offset += count;
        if self.digits.len() > MAX_SIZE_DIGITS {
            return Err(exception::runtime(INVALID_SIZE));
        }
        if self.rest().is_empty() {
            return Ok(());
        }
        if self.digits.is_empty() {
            return Err(exception::runtime(INVALID_SIZE));
        }
        let significant = &self.digits[span(&self.digits, |&b| b == b'0')..];
        if significant.len() > 16 || (significant.len() == 16 && significant[0] > b'7') {
            return Err(exception::runtime(INVALID_SIZE));
        }
        self.remaining = parse_hex(&self.digits).ok_or_else(|| {
            exception::new(
                "OverflowException",
                "Chunk size exceeds the maximum integer size supported on this platform",
            )
        })?;
        self.digits.clear();
        self.expect = Expect::SizeLine;
        Ok(())
    }

    /// Chunk extensions, and anything else up to the line feed, are ignored
    /// the way libcurl ignores them.
    fn skip_size_line(&mut self) {
        let Some(end) = self.rest().iter().position(|&b| b == b'\n') else {
            self.offset = self.buffer.len();
            return;
        };
        self.offset += end + 1;
        self.expect = if self.remaining == 0 {
            Expect::Trailer
        } else {
            Expect::Data
        };
    }

    fn decode_data_end(&mut self) -> Result<(), Thrown> {
        self.offset += span(self.rest(), |&b| b == b'\r');
        match self.rest().first() {
            None => Ok(()),
            Some(b'\n') => {
                self.offset += 1;
                self.expect = Expect::Size;
                Ok(())
            }
            Some(_) => Err(exception::runtime(
                "Invalid chunked response body: missing CRLF after chunk data",
            )),
        }
    }

    /// The line feed after the carriage return of a trailer line.
    fn decode_trailer_line_feed(&mut self) -> Result<(), Thrown> {
        if self.rest().first() != Some(&b'\n') {
            return Err(exception::runtime(INVALID_TRAILER));
        }
        self.offset += 1;
        self.expect = if self.expect == Expect::FinalCr {
            Expect::Done
        } else {
            Expect::Trailer
        };
        Ok(())
    }

    fn decode_trailer(&mut self) -> Result<(), Thrown> {
        let count = span(self.rest(), |b| !b"\r\n".contains(b));
        self.line
            .extend_from_slice(&self.buffer[self.offset..self.offset + count]);
        self.offset += count;
        self.trailer_length += count;
        if self.line.len() > MAX_TRAILER_LINE_LENGTH
            || self.trailer_length > MAX_TRAILER_SECTION_LENGTH
        {
            return Err(exception::runtime(INVALID_TRAILER));
        }
        let Some(&end) = self.rest().first() else {
            return Ok(());
        };
        let carriage_return = end == b'\r';
        self.offset += 1;
        if self.line.is_empty() {
            self.expect = if carriage_return {
                Expect::FinalCr
            } else {
                Expect::Done
            };
            return Ok(());
        }
        if self.line.contains(&0) || !self.line.contains(&b':') {
            return Err(exception::runtime(INVALID_TRAILER));
        }
        self.line.clear();
        if carriage_return {
            self.expect = Expect::TrailerCr;
        }
        Ok(())
    }
}

#[derive(Clone)]
struct State {
    /// `None` once `detach()` has left the body without a transport.
    stream: Option<PsrStream>,
    decoder: Decoder,
    position: i64,
    /// Whether `detach()` may still take the transport.
    detachable: bool,
}

impl State {
    fn stream(&self) -> Result<PsrStream, Thrown> {
        self.stream
            .clone()
            .ok_or_else(|| exception::runtime("Stream is detached"))
    }

    /// `fill()`: adds what the transport has available, waiting for at
    /// least one byte.
    fn fill(&mut self) -> Result<bool, Thrown> {
        let stream = self.stream()?;
        let data = stream.read(READ_SIZE)?;
        if !data.as_bytes().is_empty() {
            self.decoder.push(data.as_bytes());
            return Ok(true);
        }
        if !stream.eof() {
            return Ok(false);
        }
        let failure =
            exception::runtime("Response body ended before the chunked body was complete");
        self.decoder.failure = Some(failure.clone());
        Err(failure)
    }
}

/// `GuzzleHttp\Handler\ChunkedBodyStream`.
///
/// Each read returns the decoded bytes that are already available, waiting
/// on the transport only when there are none. The body ends as soon as the
/// last chunk and the trailer section have been decoded. A body that ends
/// early or has malformed framing fails the read once the bytes decoded
/// before the fault have been returned, and every later read fails the same
/// way.
pub struct ChunkedBodyStream {
    state: Mutex<State>,
}

impl ChunkedBodyStream {
    /// `new ChunkedBodyStream($stream)`.
    #[expect(
        clippy::disallowed_types,
        reason = "a PSR-7 stream is a shared handle (psr_http_message::Stream)"
    )]
    pub fn new(stream: PsrStream) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                stream: Some(stream),
                decoder: Decoder::default(),
                position: 0,
                detachable: true,
            }),
        })
    }
}

impl StreamDecoratorTrait for ChunkedBodyStream {
    fn stream(&self) -> Result<PsrStream, Thrown> {
        lock(&self.state).stream()
    }
}

impl StreamInterface for ChunkedBodyStream {
    decorated!(to_php_string, is_readable, get_contents);

    fn close(&self) -> Result<(), Thrown> {
        {
            let mut state = lock(&self.state);
            state.decoder.clear();
            state.detachable = false;
        }
        self.decorated_close()
    }

    /// Hands the decoder over to a resource that keeps decoding the rest of
    /// the body.
    #[expect(
        clippy::disallowed_types,
        reason = "a PSR-7 stream is a shared handle (psr_http_message::Stream)"
    )]
    fn detach(&self) -> Option<Resource> {
        let mut state = lock(&self.state);
        if !state.detachable {
            return None;
        }
        if state.decoder.expect == Expect::Done {
            drop(state);
            return self.decorated_detach();
        }
        state.detachable = false;
        let unread = state.position == 0
            && state.decoder.expect == Expect::Size
            && state.decoder.rest().is_empty()
            && state.decoder.failure.is_none();
        let decoder = Self {
            state: Mutex::new(state.clone()),
        };
        state.decoder.clear();
        state.stream = None;
        drop(state);
        if unread {
            return Some(dechunked_resource(Arc::new(decoder)));
        }
        StreamWrapper::get_resource(Arc::new(decoder)).ok()
    }

    /// A copy shares the transport, so it cannot be detached.
    fn detach_clone(&self) -> Result<Option<Resource>, Thrown> {
        Ok(None)
    }

    fn get_size(&self) -> Result<Option<i64>, Thrown> {
        Ok(None)
    }

    fn tell(&self) -> Result<i64, Thrown> {
        Ok(lock(&self.state).position)
    }

    fn eof(&self) -> bool {
        lock(&self.state).decoder.expect == Expect::Done
    }

    fn is_seekable(&self) -> bool {
        false
    }

    fn seek(&self, _: i64, _: Whence) -> Result<(), Thrown> {
        Err(exception::runtime("Cannot seek a chunked response body"))
    }

    fn is_writable(&self) -> bool {
        false
    }

    fn write(&self, _: &[u8]) -> Result<i64, Thrown> {
        Err(exception::runtime(
            "Cannot write to a chunked response body",
        ))
    }

    fn read(&self, length: i64) -> Result<PhpString, Thrown> {
        let mut state = lock(&self.state);
        if let Some(failure) = &state.decoder.failure {
            return Err(failure.clone());
        }
        let Ok(length) = usize::try_from(length) else {
            return Err(exception::runtime("Length parameter cannot be negative"));
        };
        let data = loop {
            let data = state.decoder.decode(length)?;
            let ended = state.decoder.expect == Expect::Done;
            if !data.is_empty() || length == 0 || ended || !state.fill()? {
                break data;
            }
        };
        state.position = add_body_length(state.position, data.len())?;
        drop(state);
        Ok(PhpString::from(data))
    }

    fn get_metadata(&self, key: Option<&[u8]>) -> Value {
        let failed = lock(&self.state).decoder.failure.is_some();
        self.stream().map_or_else(
            |_| self.decorated_get_metadata(key),
            |stream| metadata_after_failure(&stream, key, failed),
        )
    }
}
