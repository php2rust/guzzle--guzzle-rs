//! StreamHandlerTest.php, whose tests are spread over the files of this
//! directory, and its helpers.
//!
//! Upstream: none

mod basics;
mod errors;

use std::sync::Arc;

use guzzle::handler::StreamHandler;
use guzzle::php::as_response;
use guzzle_promises::exception::Throws;
use guzzle_psr7::utils::StreamSource;
use guzzle_psr7::{Request, Response};
use php_value::{PhpArray, Value};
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
