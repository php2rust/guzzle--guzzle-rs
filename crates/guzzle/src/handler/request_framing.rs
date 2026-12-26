//! Port of Handler/RequestFraming.php: the framing of a request body (its
//! size and `Content-Length`) and reading it for a transport.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/RequestFraming.php

use guzzle_psr7::Request;
use guzzle_psr7::exception::TIMEOUT_EXCEPTION;
use guzzle_psr7::utils::caseless_equals;
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Thrown, Value};
use psr_http_message::{MessageInterface, RequestInterface};

use super::header_processor::{self, trim};
use crate::exception::{TransferClass, TransferException, instance_of};
use crate::non_serializable_trait::serialize_exception;
use crate::php::{catch_exception, from_thrown, to_thrown};

/// `new RequestException($message, $request, 0, $previous)` as a value.
fn request_exception(
    message: impl Into<PhpString>,
    request: &Request,
    previous: Option<Value>,
) -> Value {
    TransferException::new(
        TransferClass::Request,
        message,
        request.clone(),
        0,
        previous,
    )
    .into_value()
}

/// `GuzzleHttp\Handler\RequestFraming`: a request with its body framing.
#[derive(Clone)]
pub struct RequestFraming {
    /// The request, with its framing headers normalized.
    pub request: Request,
    /// The number of body bytes left to send, when it is known.
    pub body_size: Option<i64>,
    /// The `Content-Length` to send, when there is one.
    pub content_length: Option<i64>,
}

impl RequestFraming {
    /// `GuzzleHttp\Handler\RequestFraming`.
    pub const CLASS: &'static str = "GuzzleHttp\\Handler\\RequestFraming";

    /// `RequestFraming::analyze($request, $sendBody)`.
    pub fn analyze(request: &Request, send_body: bool) -> Result<Self, Value> {
        let length = header_processor::parse_content_length(&request.get_header(b"Content-Length"))
            .map_err(|e| {
                let message = to_thrown(&e).message;
                request_exception(
                    [
                        b"Invalid Content-Length request header: ".as_slice(),
                        message.as_bytes(),
                    ]
                    .concat(),
                    request,
                    Some(e),
                )
            })?;
        header_processor::assert_content_length_within_platform_limit(
            length.as_ref().map(PhpString::as_bytes),
        )
        .map_err(|e| request_exception(to_thrown(&e).message, request, Some(e)))?;
        let mut content_length =
            header_processor::content_length_to_int(length.as_ref().map(PhpString::as_bytes));
        let mut request = request.clone();
        if let Some(length) = &length {
            request = request
                .with_header(b"Content-Length", length.clone().into())
                .map_err(from_thrown)?;
        }
        if !send_body {
            return Ok(Self {
                request: request.without_header(b"Transfer-Encoding"),
                body_size: None,
                content_length,
            });
        }
        let transfer_encoding = request.get_header(b"Transfer-Encoding");
        if length.is_some() && !transfer_encoding.is_empty() {
            return Err(request_exception(
                "A request must not contain both Content-Length and Transfer-Encoding",
                &request,
                None,
            ));
        }
        if !transfer_encoding.is_empty() {
            let tokens: Vec<&[u8]> = transfer_encoding
                .iter()
                .flat_map(|v| v.as_bytes().split(|&b| b == b','))
                .map(|part| trim(part, b" \t"))
                .collect();
            if tokens.len() != 1
                || !caseless_equals(tokens[0], b"chunked")
                || request.get_protocol_version().as_bytes() != b"1.1"
            {
                return Err(request_exception(
                    "Unsupported Transfer-Encoding request header",
                    &request,
                    None,
                ));
            }
        }
        let body_size = Self::body_size(&request)?;
        if let (Some(size), Some(declared)) = (body_size, content_length)
            && size != declared
        {
            return Err(request_exception(
                "Content-Length does not match the request body size",
                &request,
                None,
            ));
        }
        if body_size.is_none()
            && content_length.is_none()
            && request.get_protocol_version().as_bytes() == b"1.0"
        {
            return Err(request_exception(
                "An unknown-size HTTP/1.0 request body requires Content-Length",
                &request,
                None,
            ));
        }
        if length.is_none()
            && let Some(size) = body_size
            && (size > 0 || matches!(request.get_method().as_bytes(), b"PUT" | b"POST"))
        {
            content_length = Some(size);
            request = request
                .with_header(b"Content-Length", size.to_string().into())
                .map_err(from_thrown)?;
        }
        Ok(Self {
            request: request.without_header(b"Transfer-Encoding"),
            body_size,
            content_length,
        })
    }

    /// `RequestFraming::bodySize($request)`: the bytes left in the body,
    /// `None` when unknown.
    pub fn body_size(request: &Request) -> Result<Option<i64>, Value> {
        let body = request.get_body();
        let failed = |thrown| {
            body_exception(
                request,
                thrown,
                "Timed out while determining the request body size",
                "Failed to determine the request body size",
            )
        };
        let Some(size) = body.get_size().map_err(failed)? else {
            return Ok(None);
        };
        if size < 0 {
            let message = "Request body size must not be negative";
            return Err(failed(Thrown::new("RuntimeException", message, 0)));
        }
        if body.is_seekable() {
            return Ok(Some(size));
        }
        let Ok(position) = body.tell() else {
            return Ok(None);
        };
        if position < 0 || position > size {
            return Err(request_exception(
                "The request body position is outside the stream size",
                request,
                None,
            ));
        }
        Ok(Some(size - position))
    }

    /// `materialize()`: the body to send, `Content-Length` bytes of it
    /// when the length is declared.
    pub fn materialize(&self) -> Result<PhpString, Value> {
        let body = self.request.get_body();
        let Some(content_length) = self.content_length else {
            return body.to_php_string().map_err(|thrown| {
                body_exception(
                    &self.request,
                    thrown,
                    "Timed out while reading the request body",
                    "Failed to read the request body",
                )
            });
        };
        if content_length == 0 {
            return Ok(PhpString::from(""));
        }
        if body.is_seekable() {
            body.rewind().map_err(|t| {
                body_exception(
                    &self.request,
                    t,
                    "Timed out while rewinding the request body",
                    "Failed to rewind the request body",
                )
            })?;
        }
        let mut contents = Vec::new();
        let mut remaining = content_length;
        while remaining > 0 {
            let limit = remaining.min(8192);
            let chunk = body.read(limit).map_err(|t| {
                body_exception(
                    &self.request,
                    t,
                    "Timed out while reading the request body",
                    "Failed to read the request body",
                )
            })?;
            if chunk.as_bytes().is_empty() {
                return Err(request_exception(
                    "Request body ended before the declared Content-Length was reached",
                    &self.request,
                    None,
                ));
            }
            let read = i64::try_from(chunk.as_bytes().len()).unwrap_or(i64::MAX);
            if read > limit {
                return Err(request_exception(
                    "Request body stream returned more bytes than requested",
                    &self.request,
                    None,
                ));
            }
            contents.extend_from_slice(chunk.as_bytes());
            remaining -= read;
        }
        Ok(PhpString::from(contents))
    }

    /// `__serialize()`: throws the `LogicException` of the trait.
    #[expect(clippy::unused_self, reason = "a method of the object in PHP")]
    pub fn serialize(&self) -> Result<PhpArray, Thrown> {
        Err(serialize_exception(Self::CLASS))
    }
}

/// The `RequestException` for an `\Exception` thrown by the body; an
/// `\Error` stays as it is.
fn body_exception(
    request: &Request,
    thrown: Thrown,
    timeout_message: &str,
    fallback_message: &str,
) -> Value {
    let message = thrown.message.clone();
    let exception = match catch_exception(thrown) {
        Ok(exception) => exception,
        Err(error) => return error,
    };
    let message = if instance_of(&exception, TIMEOUT_EXCEPTION) {
        PhpString::from(timeout_message)
    } else if message.is_empty() {
        PhpString::from(fallback_message)
    } else {
        message
    };
    request_exception(message, request, Some(exception))
}
