//! StreamHandlerTest.php, whose tests are spread over the files of this
//! directory, and its helpers.
//!
//! Upstream: none

mod addresses;
mod basics;
mod bodies;
mod bodiless;
mod chunked;
mod deadlines;
mod decoding;
mod errors;
mod factories;
mod failures;
mod framing;
mod hosts;
mod ini;
mod options;
mod progress;
mod proxy;
mod sharing;
mod sinks;
mod tls;
mod tls_transfers;
mod transport;

use std::io::Write as _;
use std::sync::Arc;

use flate2::Compression;
use flate2::write::{DeflateEncoder, GzEncoder, ZlibEncoder};
use guzzle_promises::PromiseRef;
use guzzle_promises::exception::Throws;
use guzzle_psr7::utils::{StreamSource, stream_for};
use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::value::stream::stream_context_get_options;
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Value, base64};
use php2rs_guzzle_guzzle::handler::stream_handler::{Transport, create_response_for};
use php2rs_guzzle_guzzle::handler::{StreamHandler, clock};
use php2rs_guzzle_guzzle::php::as_response;
use psr_http_message::{MessageInterface as _, Stream};

use crate::server::{Part, Queued, Server};
use crate::support::{expect_thrown, strings};

const REQUEST_EXCEPTION: &str = "GuzzleHttp\\Exception\\RequestException";
const INVALID_ARGUMENT: &str = "GuzzleHttp\\Exception\\InvalidArgumentException";

/// `new StreamHandler($options)`.
#[track_caller]
fn handler(options: &PhpArray) -> Arc<StreamHandler> {
    StreamHandler::new(options).unwrap()
}

/// `new StreamHandler()`.
fn default_handler() -> Arc<StreamHandler> {
    handler(&PhpArray::new())
}

/// `Server::$url`.
fn url(server: &Server) -> String {
    format!("http://127.0.0.1:{}/", server.port())
}

/// `new Request($method, $uri, $headers)`.
#[track_caller]
fn request(method: &str, uri: &str, headers: &[(&str, &str)]) -> Request {
    Request::new(method.as_bytes(), uri, &strings(headers), None, b"1.1").unwrap()
}

/// `new Request($method, $uri, $headers, $body)`.
#[track_caller]
fn request_with_body(
    method: &str,
    uri: &str,
    headers: &PhpArray,
    body: impl Into<StreamSource>,
) -> Request {
    Request::new(method.as_bytes(), uri, headers, Some(body.into()), b"1.1").unwrap()
}

/// `new Response($status, $headers, $body)`.
#[track_caller]
fn new_response(status: i64, headers: &[(&str, &str)], body: &str) -> Response {
    Response::new(status, &strings(headers), Some(body.into()), b"1.1", None).unwrap()
}

/// `queueRes()`: a server with one response, `hi there`.
fn queue_res() -> Server {
    let server = Server::start();
    server.enqueue(&[new_response(
        200,
        &[("Foo", "Bar"), ("Content-Length", "8")],
        "hi there",
    )]);
    server
}

/// A server with one response.
fn serve(responses: &[Response]) -> Server {
    let server = Server::start();
    server.enqueue(responses);
    server
}

/// `Server::enqueueRawBytes($bytes)`: a server that writes the bytes and
/// closes the connection.
fn serve_raw(bytes: &[u8]) -> Server {
    let server = Server::start();
    server.queue([Queued::Raw(vec![Part::Bytes(bytes.to_vec())])]);
    server
}

/// `$handler($request, $options)->wait()`.
fn run(handler: &StreamHandler, request: &Request, options: &PhpArray) -> Throws<Value> {
    handler.invoke(request, options)?.wait(true)
}

/// `$handler($request, $options)->wait()` that fulfills.
#[track_caller]
fn send(handler: &StreamHandler, request: &Request, options: &PhpArray) -> Response {
    let response = run(handler, request, options).unwrap();
    as_response(&response).unwrap().clone()
}

/// `$response->getBody()`.
fn body(response: &Response) -> Stream {
    response.get_body()
}

/// `(string) $response->getBody()`.
fn contents(response: &Response) -> String {
    body(response).to_php_string().unwrap().to_string()
}

/// `$handler($request, $options)` throws a `RequestException`.
#[track_caller]
fn assert_request_exception(
    handler: &StreamHandler,
    request: &Request,
    options: &PhpArray,
    message: &str,
) -> Value {
    expect_thrown(handler.invoke(request, options), REQUEST_EXCEPTION, message)
}

/// `Psr7\Utils::streamFor($data)`.
#[track_caller]
fn stream_of(data: &str) -> Stream {
    stream_for(StreamSource::from(data), &PhpArray::new()).unwrap()
}

/// `invokeStreamHandlerCreateResponse($handler, $request, $options,
/// $stream, $headers)`: `createResponse()` from offset 0, started now and
/// without a deadline.
fn create_response(
    request: &Request,
    options: &PhpArray,
    stream: Transport,
    headers: &[&str],
) -> Throws<PromiseRef> {
    let headers: Vec<PhpString> = headers.iter().map(|line| PhpString::from(*line)).collect();
    create_response_for(
        (request, options),
        stream,
        (0, &headers),
        (Some(clock::now()), None),
    )
}

/// `createResponse()` of a PSR-7 stream, waited for.
fn create_response_of(
    request: &Request,
    options: &PhpArray,
    stream: Stream,
    headers: &[&str],
) -> Throws<Value> {
    create_response(request, options, Transport::Stream(stream), headers)?.wait(true)
}

/// `gzencode($data)`.
fn gzencode(data: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// `gzdeflate($data)`: raw deflate.
fn gzdeflate(data: &[u8]) -> Vec<u8> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// The bytes of a raw response: the head, then the body.
fn raw(head: &str, body: &[u8]) -> Vec<u8> {
    [head.as_bytes(), body].concat()
}

/// `gzcompress($data)`: zlib.
fn gzcompress(data: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// `new Response($status, $headers, $body)` of bytes.
#[track_caller]
fn binary_response(status: i64, headers: &[(&str, &str)], body: &[u8]) -> Response {
    Response::new(status, &strings(headers), Some(body.into()), b"1.1", None).unwrap()
}

/// `'Basic '.base64_encode($credentials)`.
fn basic(credentials: &str) -> String {
    format!("Basic {}", base64::encode(credentials.as_bytes()))
}

/// The `$wrapper` options of the context of a response's stream.
#[track_caller]
fn context_options(response: &Value, wrapper: &str) -> PhpArray {
    let response = as_response(response).unwrap();
    let options = stream_context_get_options(&body(response).detach().unwrap()).unwrap();
    wrapper_options(&options, wrapper)
}

/// `$context[$wrapper]`.
#[track_caller]
fn wrapper_options(context: &PhpArray, wrapper: &str) -> PhpArray {
    match context.get(&Key::from(wrapper)) {
        Some(Value::Array(options)) => options.clone(),
        other => panic!("{wrapper}: {other:?}"),
    }
}

/// `$options[$name]`.
#[track_caller]
fn option(options: &PhpArray, name: &str) -> Value {
    options
        .get(&Key::from(name))
        .cloned()
        .unwrap_or_else(|| panic!("{name}: {options:?}"))
}
