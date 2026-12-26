//! The resource that `detach()` of an unread `ChunkedBodyStream` gives.
//!
//! Upstream gives the transport with PHP's `dechunk` filter on it. The port
//! has no stream filters, so this resource reads through Guzzle's decoder,
//! and has the metadata of the transport.
//!
//! Upstream: none

use guzzle_psr7::exception::TIMEOUT_EXCEPTION;
use php2rs_compatibility_tools::value::stream::{CustomStream, Resource, find_gets, find_line};
use php2rs_compatibility_tools::value::{PhpArray, Thrown, Value};
use psr_http_message::Stream as PsrStream;

/// How much PHP asks a stream for.
const CHUNK: i64 = 8192;

/// `body` as a PHP resource.
pub(super) fn dechunked_resource(body: PsrStream) -> Resource {
    Resource::custom(DechunkedResource {
        body,
        buffer: Vec::new(),
        position: 0,
    })
}

struct DechunkedResource {
    body: PsrStream,
    /// PHP's read buffer.
    buffer: Vec<u8>,
    position: usize,
}

impl DechunkedResource {
    /// Reads more of the body; `false` at its end or after a timeout, which
    /// PHP tells only in the metadata.
    fn fill(&mut self) -> Result<bool, Thrown> {
        if self.body.eof() {
            return Ok(false);
        }
        let data = match self.body.read(CHUNK) {
            Err(thrown) if thrown.class == TIMEOUT_EXCEPTION => return Ok(false),
            data => data?,
        };
        self.buffer.extend_from_slice(data.as_bytes());
        Ok(!data.as_bytes().is_empty())
    }

    /// Takes the next `length` bytes of the buffer.
    fn take(&mut self, length: usize) -> Vec<u8> {
        self.position += length;
        self.buffer.drain(..length).collect()
    }
}

impl CustomStream for DechunkedResource {
    fn read(&mut self, length: usize) -> Result<Option<Vec<u8>>, Thrown> {
        if self.buffer.is_empty() {
            self.fill()?;
        }
        Ok(Some(self.take(length.min(self.buffer.len()))))
    }

    fn write(&mut self, _: &[u8]) -> Result<Option<i64>, Thrown> {
        Ok(None)
    }

    fn eof(&mut self) -> Result<bool, Thrown> {
        Ok(self.buffer.is_empty() && self.body.eof())
    }

    fn tell(&mut self) -> Option<i64> {
        i64::try_from(self.position).ok()
    }

    fn seek(&mut self, _: i64, _: i64) -> Result<i64, Thrown> {
        Ok(-1)
    }

    fn contents(&mut self, length: Option<usize>) -> Result<Option<Vec<u8>>, Thrown> {
        let length = length.unwrap_or(usize::MAX);
        while self.buffer.len() < length && self.fill()? {}
        Ok(Some(self.take(length.min(self.buffer.len()))))
    }

    fn meta_data(&mut self) -> PhpArray {
        match self.body.get_metadata(None) {
            Value::Array(meta_data) => meta_data,
            _ => PhpArray::new(),
        }
    }

    fn flush(&mut self) -> Result<bool, Thrown> {
        Ok(true)
    }

    fn stat(&mut self) -> Result<Option<PhpArray>, Thrown> {
        Ok(None)
    }

    fn line(&mut self, length: usize, ending: &[u8]) -> Result<Option<Vec<u8>>, Thrown> {
        let (line, ending) = loop {
            if let Some(found) = find_line(&self.buffer, length, ending) {
                break found;
            }
            if !self.fill()? {
                break (self.buffer.len(), 0);
            }
        };
        if line + ending == 0 {
            return Ok(None);
        }
        let mut data = self.take(line + ending);
        data.truncate(line);
        Ok(Some(data))
    }

    fn gets(&mut self, max: Option<usize>) -> Result<Option<Vec<u8>>, Thrown> {
        let length = loop {
            if let Some(length) = find_gets(&self.buffer, max) {
                break length;
            }
            if !self.fill()? {
                break self.buffer.len();
            }
        };
        Ok((length > 0).then(|| self.take(length)))
    }

    fn close(&mut self) {
        let _ = self.body.close();
    }
}
