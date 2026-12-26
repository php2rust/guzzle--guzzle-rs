//! The part of StreamHandler.php that makes the response: `createResponse()`,
//! the sink, content decoding and `drain()`.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/StreamHandler.php

#[expect(clippy::disallowed_types, reason = "the stream decorators are shared")]
use std::sync::Arc;

use guzzle_promises::PromiseRef;
use guzzle_promises::create::{promise_for, rejection_for};
use guzzle_promises::exception::Throws;
use guzzle_psr7::exception::TIMEOUT_EXCEPTION;
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::lazy_open_stream::LazyOpenStream;
use guzzle_psr7::utils::{
    StreamSource, ascii_to_lower, caseless_equals, copy_to_stream, stream_for, stream_from_value,
    try_fopen,
};
use guzzle_psr7::{HttpFactory, Request, Response};
use php2rs_compatibility_tools::value::stream::{Resource, fclose, stream_set_blocking};
use php2rs_compatibility_tools::value::{Key, Object, PhpArray, PhpString, Thrown, Value};
use psr_http_factory::{ResponseFactoryInterface, StreamFactoryInterface};
use psr_http_message::{MessageInterface as _, RequestInterface as _, Stream as PsrStream};

use super::context::PROGRESS_CALLBACK_EXCEPTION;
use super::open::Opened;
use super::{DEFAULT_IDLE_TIMEOUT_MS, Failure, Stats, Step};
use crate::exception::{
    RESPONSE_EXCEPTION, ResponseClass, TransferClass, TransferException, instance_of,
    invalid_argument,
};
use crate::handler::chunked_body_stream::ChunkedBodyStream;
use crate::handler::deadline_source_stream::DeadlineSourceStream;
use crate::handler::declared_length_stream::DeclaredLengthStream;
use crate::handler::encoded_body_stream::EncodedBodyStream;
use crate::handler::header_processor::{
    self, assert_content_length_within_platform_limit, content_length_to_int,
    normalize_header_keys, parse_transfer_encoding, remove_header, response_can_have_body,
    validate_response_framing,
};
use crate::handler::inflate_body_stream::InflateBodyStream;
use crate::handler::transport_stream::TransportStream;
use crate::handler::{clock, timeout};
use crate::php::{
    as_response, call, empty, error, from_thrown, get, isset, request_value, response_value,
    to_thrown,
};
use crate::request_options::{RESPONSE_FACTORY, STREAM_FACTORY};

/// What `createResponse()` reads the body from: the stream resource, or
/// any stream that the stream factory takes.
#[derive(Clone)]
pub enum Transport {
    /// The resource of `fopen()`.
    Resource(Resource),
    /// A PSR-7 stream, which `HttpFactory::createStreamFromResource()`
    /// takes as it is.
    Stream(PsrStream),
}

/// `createResponse($request, $options, $stream, $offset, $hdrs,
/// $startTime, $deadline)` of an opened stream.
pub(super) fn create_response(stats: &Stats<'_>, opened: Opened, offset: i64) -> Step<PromiseRef> {
    let transport = Transport::Resource(opened.resource);
    respond(stats, transport, offset, &opened.headers, opened.deadline)
}

/// `createResponse()`, for the tests that reach it by reflection.
///
/// # Errors
///
/// What `createResponse()` throws instead of rejecting.
#[doc(hidden)]
pub fn create_response_for(
    (request, options): (&Request, &PhpArray),
    transport: Transport,
    (offset, headers): (i64, &[PhpString]),
    (start_time, deadline): (Option<f64>, Option<f64>),
) -> Throws<PromiseRef> {
    let stats = Stats {
        options,
        request,
        start_time,
    };
    respond(&stats, transport, offset, headers, deadline)
        .map_err(|(Failure::Stats(e) | Failure::Thrown(e))| e)
}

/// The response's parts, before the body.
#[expect(clippy::struct_excessive_bools, reason = "upstream's variables")]
struct Head {
    version: PhpString,
    status: i64,
    reason: PhpString,
    headers: PhpArray,
    can_have_body: bool,
    declared_length: Option<PhpString>,
    chunked: bool,
    framing_failure: Option<Value>,
}

/// `createResponse()`.
#[expect(clippy::too_many_lines, reason = "upstream's method, in its order")]
#[expect(
    clippy::disallowed_types,
    reason = "two streams are the same object when they are one Arc"
)]
fn respond(
    stats: &Stats<'_>,
    transport: Transport,
    offset: i64,
    lines: &[PhpString],
    deadline: Option<f64>,
) -> Step<PromiseRef> {
    let mut head = match read_head(stats, lines)? {
        Ok(head) => head,
        Err(previous) => {
            // An open connection would outlive the exception.
            match &transport {
                Transport::Resource(resource) => {
                    let _ = fclose(resource);
                }
                Transport::Stream(stream) => {
                    let _ = stream.close();
                }
            }
            return reject_response_creation(stats, previous);
        }
    };
    if head.chunked {
        remove_header(b"Transfer-Encoding", &mut head.headers);
    } else if !head.can_have_body {
        head.headers = remove_chunked_transfer_coding(&head.headers);
    }
    let options = stats.options;
    let is_streamed = !empty(options, "stream");

    let stream_factory = StreamFactory::require(options)?;
    let response_factory = require_response_factory(options)?;

    // The deadline source goes right on the transport, under framing and
    // decoding, so every read from the transport sees the deadline.
    let resource = match &transport {
        Transport::Resource(resource) => Some(resource.clone()),
        Transport::Stream(_) => None,
    };
    let mut stream = stream_factory.create_stream_from_resource(transport)?;
    if head.framing_failure.is_none()
        && !is_streamed
        && let (Some(deadline), Some(resource)) = (deadline, &resource)
    {
        stream = create_deadline_source(stream, resource, deadline, options)?;
    }
    if head.chunked || is_streamed {
        stream = TransportStream::new(stream, offset);
    }
    if head.chunked {
        stream = ChunkedBodyStream::new(stream);
    } else if is_streamed
        && let Some(length) =
            content_length_to_int(head.declared_length.as_ref().map(PhpString::as_bytes))
    {
        stream = DeclaredLengthStream::new(stream, length);
    }

    let mut encoded_body = None;
    if head.framing_failure.is_none() {
        let headers;
        (stream, headers, encoded_body) = check_decode(
            options,
            head.headers.clone(),
            stream,
            head.declared_length.as_ref(),
        );
        head.headers = headers;
    }

    let sink = if head.framing_failure.is_some() || !head.can_have_body {
        stream_factory.create_stream(b"")?
    } else {
        create_sink(&stream, options)?
    };

    let response = match build_response(&response_factory, &head, &sink) {
        Ok(response) => response,
        Err(previous) => {
            // A failing close must not hide the rejection.
            let _ = stream.close();
            return reject_response_creation(stats, previous);
        }
    };
    let request = stats.request;

    if let Some(failure) = head.framing_failure {
        // A failing close must not hide the rejection.
        let _ = stream.close();
        let class = if instance_of(&failure, "OverflowException") {
            ResponseClass::Response
        } else {
            ResponseClass::ResponseTransfer
        };
        let message = to_thrown(&failure).message;
        let reason = response_exception(class, message, request, &response, Some(failure));
        return reject(stats, &response, reason);
    }

    // The header phase of fopen() can only bound the gaps between packets,
    // so a head that trickled in past the deadline is rejected here. The
    // transport is closed, so a streamed response cannot keep it open.
    if deadline.is_some_and(|deadline| clock::now() >= deadline) {
        let _ = stream.close();
        let message = "Timed out while receiving the response headers";
        let reason = response_exception(
            ResponseClass::ResponseTimeout,
            message,
            request,
            &response,
            None,
        );
        return reject(stats, &response, reason);
    }

    if let Some(on_headers) = get(options, "on_headers").filter(|_| isset(options, "on_headers")) {
        let arguments = [
            response_value(response.clone()),
            request_value(request.clone()),
        ];
        if let Err(e) = call(on_headers, &arguments) {
            // A failing close must not hide what the callback threw.
            let _ = stream.close();
            // A streamed body is the transport, which cannot be read now.
            let mut response = response;
            if Arc::ptr_eq(&sink, &stream) {
                let empty_body = stream_factory.create_stream(b"")?;
                response = response.with_body(empty_body).map_err(from_thrown)?;
            }
            let message = "An error was encountered during the on_headers event";
            let reason = response_exception(
                ResponseClass::Response,
                message,
                request,
                &response,
                Some(e),
            );
            return reject(stats, &response, reason);
        }
    }

    if !head.can_have_body {
        // RFC 9110 and RFC 9112 section 6.3: what follows the head of such
        // a response is not its body; the transport goes at once.
        let _ = stream.close();
    } else if !Arc::ptr_eq(&sink, &stream) {
        let declared = head.declared_length.as_ref();
        if let Err(e) = drain(
            request,
            &response,
            (&stream, &sink),
            declared,
            encoded_body.as_deref(),
        ) {
            if !instance_of(&e, RESPONSE_EXCEPTION) {
                return Err(e.into());
            }
            let e = progress_failure(&e).map_or(e, |previous| {
                let message = "An error was encountered during the progress event";
                let class = ResponseClass::Response;
                response_exception(class, message, request, &response, previous)
            });
            return reject(stats, &response, e);
        }
    }

    stats.invoke(Some(&response), None)?;
    Ok(promise_for(response_value(response)))
}

/// What a `progress` callback threw, when it is behind `exception`: PSR-7
/// wraps what a read throws.
fn progress_failure(exception: &Value) -> Option<Option<Value>> {
    let mut previous = to_thrown(exception).previous;
    while let Some(thrown) = previous {
        if thrown.class == PROGRESS_CALLBACK_EXCEPTION {
            return Some(thrown.previous.map(|thrown| from_thrown(*thrown)));
        }
        previous = thrown.previous;
    }
    None
}

/// The head of the response, or what `parseHeaders()` threw; the framing
/// checks keep their `RuntimeException`.
fn read_head(stats: &Stats<'_>, lines: &[PhpString]) -> Step<Result<Head, Value>> {
    let parsed = match header_processor::parse_headers(lines) {
        Ok(parsed) => parsed,
        Err(previous) => return Ok(Err(previous)),
    };
    let method = stats.request.get_method();
    let method = method.as_bytes();
    let can_have_body = response_can_have_body(method, parsed.status);
    let mut head = Head {
        version: parsed.version,
        status: parsed.status,
        reason: parsed.reason.unwrap_or_default(),
        headers: parsed.headers,
        can_have_body,
        declared_length: None,
        chunked: false,
        framing_failure: None,
    };
    let checked = (|| {
        head.declared_length = validate_response_framing(method, head.status, &head.headers)?;
        head.chunked = can_have_body && parse_transfer_encoding(&head.headers)?;
        if empty(stats.options, "stream") {
            let length = head.declared_length.as_ref().map(PhpString::as_bytes);
            assert_content_length_within_platform_limit(length)?;
        }
        Ok::<(), Value>(())
    })();
    match checked {
        Ok(()) => {}
        Err(e) if instance_of(&e, "RuntimeException") => head.framing_failure = Some(e),
        Err(e) => return Err(e.into()),
    }
    Ok(Ok(head))
}

/// The response of the factory, with the head and the sink.
fn build_response(factory: &ResponseFactory, head: &Head, sink: &PsrStream) -> Throws<Response> {
    let mut response = factory.create_response(head.status, &head.reason)?;
    response = response
        .with_protocol_version(head.version.as_bytes())
        .map_err(from_thrown)?;
    for (name, values) in head.headers.iter() {
        response = response
            .with_added_header_value(&name.bytes(), values)
            .map_err(from_thrown)?;
    }
    response
        .with_body(PsrStream::clone(sink))
        .map_err(from_thrown)
}

fn response_exception(
    class: ResponseClass,
    message: impl Into<PhpString>,
    request: &Request,
    response: &Response,
    previous: Option<Value>,
) -> Value {
    TransferException::response(class, message, request.clone(), response.clone(), previous)
        .into_value()
}

/// Reports `reason` to `on_stats` and rejects with it.
fn reject(stats: &Stats<'_>, response: &Response, reason: Value) -> Step<PromiseRef> {
    stats.invoke(Some(response), Some(&reason))?;
    Ok(rejection_for(reason))
}

/// `rejectResponseCreation($options, $request, $startTime, $previous)`.
fn reject_response_creation(stats: &Stats<'_>, previous: Value) -> Step<PromiseRef> {
    let message = "An error was encountered while creating the response";
    let reason = TransferException::new(
        TransferClass::Request,
        message,
        stats.request.clone(),
        0,
        Some(previous),
    )
    .into_value();
    stats.invoke(None, Some(&reason))?;
    Ok(rejection_for(reason))
}

/// The `stream_factory` option: Guzzle's `HttpFactory` without one.
enum StreamFactory {
    Default(HttpFactory),
    Given(Object),
}

impl StreamFactory {
    /// `requireStreamFactory($options[STREAM_FACTORY] ?? new HttpFactory())`.
    fn require(options: &PhpArray) -> Throws<Self> {
        let interface = "Psr\\Http\\Message\\StreamFactoryInterface";
        match get(options, STREAM_FACTORY) {
            None | Some(Value::Null) => Ok(Self::Default(HttpFactory::new())),
            Some(Value::Object(factory)) if factory.instance_of(interface) => {
                Ok(Self::Given(factory.clone()))
            }
            Some(_) => {
                let message = format!("{STREAM_FACTORY} must be an instance of {interface}");
                Err(invalid_argument(message, 0, None))
            }
        }
    }

    /// `createStreamFromResource($resource)`.
    fn create_stream_from_resource(&self, transport: Transport) -> Throws<PsrStream> {
        match (self, transport) {
            (Self::Default(_), Transport::Stream(stream)) => Ok(stream),
            (Self::Default(factory), Transport::Resource(resource)) => factory
                .create_stream_from_resource(resource)
                .map_err(from_thrown),
            (Self::Given(factory), Transport::Resource(resource)) => {
                let stream =
                    factory.call_method("createStreamFromResource", &[Value::Resource(resource)]);
                as_stream(stream)
            }
            (Self::Given(_), Transport::Stream(_)) => {
                let message = "a stream factory object takes only resources here";
                Err(error("LogicException", message))
            }
        }
    }

    /// `createStream($content)`.
    fn create_stream(&self, content: &[u8]) -> Throws<PsrStream> {
        match self {
            Self::Default(factory) => factory.create_stream(content).map_err(from_thrown),
            Self::Given(factory) => {
                let content = Value::from(PhpString::from(content));
                as_stream(factory.call_method("createStream", &[content]))
            }
        }
    }
}

fn as_stream(stream: Option<Result<Value, Thrown>>) -> Throws<PsrStream> {
    let stream = stream.transpose().map_err(from_thrown)?;
    stream.as_ref().and_then(stream_from_value).ok_or_else(|| {
        let message = "only guzzle-psr7's streams are supported as streams";
        error("LogicException", message)
    })
}

/// The `response_factory` option: Guzzle's `HttpFactory` without one.
enum ResponseFactory {
    Default(HttpFactory),
    Given(Object),
}

impl ResponseFactory {
    /// `createResponse($status, $reason)`.
    fn create_response(&self, status: i64, reason: &PhpString) -> Throws<Response> {
        let factory = match self {
            Self::Default(factory) => {
                return factory
                    .create_response(status, Some(reason.as_bytes()))
                    .map_err(from_thrown);
            }
            Self::Given(factory) => factory,
        };
        let arguments = [Value::Int(status), Value::String(reason.clone())];
        let response = factory.call_method("createResponse", &arguments);
        let response = response.transpose().map_err(from_thrown)?;
        response
            .as_ref()
            .and_then(as_response)
            .cloned()
            .ok_or_else(|| {
                let message = "only guzzle-psr7's Response is supported as a response";
                error("LogicException", message)
            })
    }
}

/// `requireResponseFactory($options[RESPONSE_FACTORY] ?? new HttpFactory())`.
fn require_response_factory(options: &PhpArray) -> Throws<ResponseFactory> {
    let interface = "Psr\\Http\\Message\\ResponseFactoryInterface";
    match get(options, RESPONSE_FACTORY) {
        None | Some(Value::Null) => Ok(ResponseFactory::Default(HttpFactory::new())),
        Some(Value::Object(factory)) if factory.instance_of(interface) => {
            Ok(ResponseFactory::Given(factory.clone()))
        }
        Some(_) => {
            let message = format!("{RESPONSE_FACTORY} must be an instance of {interface}");
            Err(invalid_argument(message, 0, None))
        }
    }
}

/// `createSink($stream, $options)`.
fn create_sink(stream: &PsrStream, options: &PhpArray) -> Throws<PsrStream> {
    if !empty(options, "stream") {
        return Ok(PsrStream::clone(stream));
    }
    let stream_factory = StreamFactory::require(options)?;
    let sink = get(options, "sink").filter(|_| isset(options, "sink"));
    match sink {
        None => {
            let resource = try_fopen(b"php://temp", b"r+").map_err(from_thrown)?;
            stream_factory.create_stream_from_resource(Transport::Resource(resource))
        }
        Some(Value::Resource(resource)) => {
            let source = StreamSource::from(Value::Resource(resource.clone()));
            let stream = stream_for(source, &PhpArray::new()).map_err(from_thrown)?;
            Ok(stream_for_resource_sink(&stream))
        }
        Some(Value::String(file)) => Ok(LazyOpenStream::new(file.as_bytes(), b"w+")),
        Some(sink) => stream_from_value(sink).map_or_else(
            || stream_for(StreamSource::from(sink.clone()), &PhpArray::new()).map_err(from_thrown),
            Ok,
        ),
    }
}

/// `streamForResourceSink($stream)`: closing the body detaches the wrapper
/// and leaves the caller's resource open.
fn stream_for_resource_sink(stream: &PsrStream) -> PsrStream {
    let detached = PsrStream::clone(stream);
    let close = move || {
        let _ = detached.detach();
        Ok(())
    };
    FnStream::decorate(stream, FnMethods::new().close(close))
}

/// `removeChunkedTransferCoding($headers)`: the `Transfer-Encoding` values
/// that start with `chunked` go from a response without a body, as PHP's
/// wrapper did.
fn remove_chunked_transfer_coding(headers: &PhpArray) -> PhpArray {
    let mut headers = headers.clone();
    let names: Vec<Key> = headers
        .keys()
        .filter(|name| caseless_equals(&name.bytes(), b"Transfer-Encoding"))
        .cloned()
        .collect();
    for name in names {
        let Some(Value::Array(values)) = headers.get(&name) else {
            continue;
        };
        let remaining: Vec<Value> = values
            .values()
            .filter(|value| {
                let value = value.to_php_string().unwrap_or_default();
                let start = &value.as_bytes()[..value.len().min(7)];
                !caseless_equals(start, b"chunked")
            })
            .cloned()
            .collect();
        if remaining.is_empty() {
            headers.remove(&name);
        } else {
            headers.insert(name, Value::Array(PhpArray::list(remaining)));
        }
    }
    headers
}

/// `checkDecode($options, $headers, $stream, $declaredLength)`: a gzip or
/// deflate body is inflated when `decode_content` asks for it.
#[expect(
    clippy::disallowed_types,
    reason = "the response and the drain share the encoded body"
)]
fn check_decode(
    options: &PhpArray,
    mut headers: PhpArray,
    mut stream: PsrStream,
    declared_length: Option<&PhpString>,
) -> (PsrStream, PhpArray, Option<Arc<EncodedBodyStream>>) {
    let decode = get(options, "decode_content").filter(|_| isset(options, "decode_content"));
    if decode.is_none_or(|decode| matches!(decode, Value::Bool(false))) {
        return (stream, headers, None);
    }
    let normalized = normalize_header_keys(&headers);
    let Some(name) = normalized
        .get(&Key::from("content-encoding"))
        .and_then(Key::from_value)
    else {
        return (stream, headers, None);
    };
    let encoding = match headers.get(&name) {
        Some(Value::Array(values)) => values.values().next().cloned().unwrap_or_default(),
        Some(value) => value.clone(),
        None => Value::Null,
    };
    let coding = ascii_to_lower(&encoding.to_php_string().unwrap_or_default());
    if ![b"gzip".as_slice(), b"x-gzip", b"deflate"].contains(&coding.as_slice()) {
        return (stream, headers, None);
    }

    let declared =
        declared_length.filter(|declared| empty(options, "stream") && declared.as_bytes() != b"0");
    let encoded_body =
        declared.map(|declared| EncodedBodyStream::new(stream.clone(), declared.as_bytes()));
    if let Some(encoded) = &encoded_body {
        stream = encoded.clone();
    }
    stream = InflateBodyStream::new(stream, coding == b"deflate");
    let original = remove_header(b"Content-Encoding", &mut headers);
    let original = PhpArray::list(original.into_iter().map(Value::String));
    headers.insert("x-encoded-content-encoding", Value::Array(original));

    // The decoded length is unknown until the body is inflated: the
    // original length stays for inspection, Content-Length goes.
    let encoded_length = remove_header(b"Content-Length", &mut headers);
    if !encoded_length.is_empty() {
        let values = PhpArray::list(encoded_length.into_iter().map(Value::String));
        headers.insert("x-encoded-content-length", Value::Array(values));
    }
    (stream, headers, encoded_body)
}

/// `drain($request, $response, $source, $sink, $declaredLength,
/// $encodedBody)`: copies the body into the sink.
fn drain(
    request: &Request,
    response: &Response,
    (source, sink): (&PsrStream, &PsrStream),
    declared: Option<&PhpString>,
    encoded_body: Option<&EncodedBodyStream>,
) -> Throws<PsrStream> {
    let drained = copy_body(request, response, (source, sink), declared, encoded_body);
    // Best effort, once the body is there.
    let _ = source.close();
    drained
}

fn copy_body(
    request: &Request,
    response: &Response,
    (source, sink): (&PsrStream, &PsrStream),
    declared: Option<&PhpString>,
    encoded_body: Option<&EncodedBodyStream>,
) -> Throws<PsrStream> {
    // Buffered transfers refused lengths they cannot hold before.
    let declared_length = content_length_to_int(declared.map(PhpString::as_bytes));
    let copy_limit = match encoded_body {
        None => declared_length.unwrap_or(-1),
        Some(_) => -1,
    };

    // With a Content-Length, reading stops there, also from servers that
    // do not close the connection.
    let target = create_response_sink(request, response, sink);
    let copied = match copy_to_stream(&**source, &*target, copy_limit).map_err(from_thrown) {
        Ok(copied) => copied,
        Err(e) if instance_of(&e, RESPONSE_EXCEPTION) => return Err(e),
        Err(e) if instance_of(&e, TIMEOUT_EXCEPTION) => {
            let message = "Timed out while transferring the response body";
            let class = ResponseClass::ResponseTimeout;
            return Err(response_exception(
                class,
                message,
                request,
                response,
                Some(e),
            ));
        }
        Err(e) if instance_of(&e, "OverflowException") => {
            let message = to_thrown(&e).message;
            return Err(response_exception(
                ResponseClass::Response,
                message,
                request,
                response,
                Some(e),
            ));
        }
        Err(e) if instance_of(&e, "Exception") => {
            let message = non_empty(&e, "Failed while transferring the response body");
            let class = ResponseClass::ResponseTransfer;
            return Err(response_exception(
                class,
                message,
                request,
                response,
                Some(e),
            ));
        }
        Err(e) => return Err(e),
    };

    let received = encoded_body.map_or(copied, EncodedBodyStream::get_bytes_read);
    if declared_length.is_some_and(|declared| received < declared) {
        let message = "Response body ended before the declared Content-Length was reached";
        let class = ResponseClass::ResponseTransfer;
        return Err(response_exception(class, message, request, response, None));
    }

    if sink.is_seekable()
        && let Err(e) = sink.rewind().map_err(from_thrown)
    {
        if !instance_of(&e, "Exception") {
            return Err(e);
        }
        let message = non_empty(&e, "Failed to rewind the response body");
        return Err(response_exception(
            ResponseClass::Response,
            message,
            request,
            response,
            Some(e),
        ));
    }
    Ok(PsrStream::clone(sink))
}

/// The message of `exception`, or `default` when it is empty.
fn non_empty(exception: &Value, default: &str) -> PhpString {
    let message = to_thrown(exception).message;
    if message.is_empty() {
        PhpString::from(default)
    } else {
        message
    }
}

/// `createResponseSink($request, $response, $sink)`: a failed write of the
/// sink is a `ResponseException`, never a timeout of the transport.
fn create_response_sink(request: &Request, response: &Response, sink: &PsrStream) -> PsrStream {
    let (request, response, target) = (request.clone(), response.clone(), PsrStream::clone(sink));
    let write = move |data: &[u8]| {
        let failure = |message: PhpString, previous| {
            let class = ResponseClass::Response;
            to_thrown(&response_exception(
                class, message, &request, &response, previous,
            ))
        };
        let written = match target.write(data) {
            Ok(written) => written,
            Err(thrown) => {
                let e = from_thrown(thrown);
                if instance_of(&e, TIMEOUT_EXCEPTION) {
                    let message = PhpString::from("Timed out while writing the response body");
                    return Err(failure(message, Some(e)));
                }
                if !instance_of(&e, "Exception") {
                    return Err(to_thrown(&e));
                }
                let message = non_empty(&e, "Failed to write the response body");
                return Err(failure(message, Some(e)));
            }
        };
        if written <= 0 {
            return Err(failure(PhpString::from("Unable to write to stream"), None));
        }
        Ok(written)
    };
    let metadata_sink = PsrStream::clone(sink);
    let get_metadata = move |key: Option<&[u8]>| {
        // timed_out stays false, so that Utils::writeAll() cannot take a
        // failed write of the sink for a timeout of the transport.
        if key == Some(b"timed_out".as_slice()) {
            return Ok(Value::Bool(false));
        }
        Ok(metadata_sink.get_metadata(key))
    };
    FnStream::decorate(
        sink,
        FnMethods::new()
            .close(|| Ok(()))
            .write(write)
            .get_metadata(get_metadata),
    )
}

/// `createDeadlineSource($stream, $resource, $deadline, $options)`: each
/// read of a buffered body waits what is left of the `timeout` option, and
/// at most the `read_timeout` idle time. The transport stops blocking, so
/// a stalled server cannot hold a read past the deadline.
fn create_deadline_source(
    stream: PsrStream,
    resource: &Resource,
    deadline: f64,
    options: &PhpArray,
) -> Throws<PsrStream> {
    let idle_timeout = match get(options, "read_timeout").filter(|_| isset(options, "read_timeout"))
    {
        Some(value) => timeout::to_milliseconds(value, "read_timeout")?,
        None => DEFAULT_IDLE_TIMEOUT_MS,
    };
    stream_set_blocking(resource, false).map_err(from_thrown)?;
    #[expect(clippy::cast_precision_loss, reason = "PHP's int / int")]
    let read_timeout = (idle_timeout > 0).then(|| idle_timeout as f64 / 1000.0);
    Ok(DeadlineSourceStream::new(stream, deadline, read_timeout))
}
