//! Upstream: guzzlehttp/guzzle tests/DigestAuthIntegrationTest.php
//!
//! The clients use `CurlHandler`, as the choice of the default handler is
//! not ported.

use std::fs;
use std::sync::Arc;

use guzzle_psr7::utils::{StreamSource, stream_for, try_fopen};
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::exception::RESPONSE_EXCEPTION;
use php2rs_guzzle_guzzle::handler::CurlHandler;
use php2rs_guzzle_guzzle::php::{as_response, callable};
use php2rs_guzzle_guzzle::{Client, HandlerStack, middleware};
use psr_http_message::ResponseInterface as _;

use crate::server::Server;
use crate::support::{TempFile, arr, expect_thrown, list, new_response, throwable};

const CHALLENGE: &str = r#"Digest realm="test", nonce="abc", qop="auth""#;

/// `HandlerStack::create()`.
fn stack() -> Arc<HandlerStack> {
    let handler = CurlHandler::new(&PhpArray::new()).unwrap();
    HandlerStack::create(Some(Value::Object(handler))).unwrap()
}

/// `$client->get(Server::$url.$path, ['auth' => ['a', 'b', 'digest'], ...])`.
fn get<const N: usize>(
    stack: Arc<HandlerStack>,
    server: &Server,
    path: &str,
    options: [(&str, Value); N],
) -> Result<Value, Value> {
    let client = Client::new(arr([("handler", Value::Object(stack))])).unwrap();
    let mut options = arr(options);
    options.insert("auth", list(&["a", "b", "digest"]));
    let uri = format!("http://127.0.0.1:{}/{path}", server.port());
    client.request(b"GET", &Value::from(uri), options)
}

#[test]
fn test_digest_keeps_retried_response_body_out_of_sink() {
    let server = Server::start();
    server.enqueue(&[
        new_response(401, &[("WWW-Authenticate", CHALLENGE)], "challenge"),
        new_response(503, &[], "unavailable"),
        new_response(200, &[], "ok"),
    ]);
    let stack = stack();
    let decider = callable(|arguments| {
        let response = arguments.get(2).and_then(as_response);
        let retry = response.is_some_and(|response| response.get_status_code() == 503);
        Ok(Value::Bool(retry))
    });
    let no_delay = callable(|_| Ok(Value::Int(0)));
    stack.push(middleware::retry(decider, Some(no_delay)), "");
    let sink = try_fopen(b"php://temp", b"w+").unwrap();

    get(
        stack,
        &server,
        "digest-retry",
        [("sink", Value::Resource(sink.clone()))],
    )
    .unwrap();

    let source = StreamSource::Value(Value::Resource(sink));
    let sink = stream_for(source, &PhpArray::new()).unwrap();
    assert_eq!(sink.get_contents().unwrap().as_bytes(), b"ok");
}

#[test]
fn test_digest_keeps_sink_when_on_headers_rejects_final_response() {
    let server = Server::start();
    server.enqueue(&[
        new_response(401, &[("WWW-Authenticate", CHALLENGE)], "challenge"),
        new_response(200, &[], "ok"),
    ]);
    let sink = TempFile::new();
    fs::write(sink.path(), "earlier").unwrap();
    let on_headers = callable(|arguments| {
        if as_response(&arguments[0]).unwrap().get_status_code() == 200 {
            return Err(throwable("RuntimeException", "rejected"));
        }
        Ok(Value::Null)
    });

    let result = get(
        stack(),
        &server,
        "digest-on-headers",
        [
            ("sink", Value::from(sink.path())),
            ("on_headers", on_headers),
        ],
    );
    expect_thrown(result, RESPONSE_EXCEPTION, "");
    assert_eq!(sink.read(), "earlier");
}
