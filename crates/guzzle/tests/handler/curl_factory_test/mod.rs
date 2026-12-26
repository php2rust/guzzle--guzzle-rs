//! CurlFactoryTest.php, whose tests are spread over the files of this
//! directory, and its helpers.
//!
//! Upstream: none

mod body;
mod create;
mod errors;
mod failures;
mod headers;
mod http_version;
mod options;
mod progress;
mod proxy;
mod proxy_env;
mod redaction;
mod response;
mod retry;
mod reuse;
mod share;
mod sink;
mod stats;
mod through_handlers;
mod tls;
mod transfers;
mod tunnel;

use guzzle_promises::PromiseRef;
use guzzle_promises::exception::Throws;
use guzzle_psr7::Request;
use php2rs_compatibility_tools::curl::constants::CURL_VERSION_SSL;
use php2rs_compatibility_tools::value::{Key, PhpArray, Value};
use php2rs_guzzle_guzzle::handler::curl_factory::{
    self, CurlFactory, CurlFactoryInterface as _, Handler,
};
use php2rs_guzzle_guzzle::handler::curl_functions::{Capture, capture, captured};
use php2rs_guzzle_guzzle::handler::curl_version::{VersionInfo, set_version_info};
use php2rs_guzzle_guzzle::handler::easy_handle::EasyRef;
use php2rs_guzzle_guzzle::handler::{CurlHandler, CurlMultiHandler};

use crate::server::Server;
use crate::support::{arr, expect_thrown, get};

/// `Server::$url`, for a request that is not sent.
const URL: &str = "http://127.0.0.1:8126/";
const REQUEST_EXCEPTION: &str = "GuzzleHttp\\Exception\\RequestException";
const INVALID_ARGUMENT: &str = "GuzzleHttp\\Exception\\InvalidArgumentException";

/// `self::setCurlVersionInfo([...])`, until the end of the test.
fn curl_version(version: &str, features: i64) {
    set_version_info(Some(Some(VersionInfo {
        version: version.to_owned(),
        features,
        ssl_version: String::new(),
    })));
}

/// `new CurlFactory($maxHandles)`, with a new `$_SERVER['_curl']`.
fn factory(max_handles: usize) -> CurlFactory {
    capture(Capture::default());
    CurlFactory::new(max_handles)
}

/// `(new CurlFactory(3))->create(new Request('GET', $uri), $options)`.
fn try_create(uri: &str, options: &PhpArray) -> Throws<EasyRef> {
    factory(3).create(&get(uri), options)
}

#[track_caller]
fn create(uri: &str, options: &PhpArray) -> EasyRef {
    try_create(uri, options).unwrap()
}

/// `self::createOnFactory($factory, $version, $uri, $options)`.
fn create_on(
    factory: &CurlFactory,
    version: &str,
    uri: &str,
    options: &PhpArray,
) -> Throws<EasyRef> {
    create_request_on(factory, version, &get(uri), options)
}

/// `self::createRequestOnFactory($factory, $version, $request, $options)`.
fn create_request_on(
    factory: &CurlFactory,
    version: &str,
    request: &Request,
    options: &PhpArray,
) -> Throws<EasyRef> {
    curl_version(version, CURL_VERSION_SSL);
    let easy = factory.create(request, options);
    set_version_info(None);
    easy
}

/// `$_SERVER['_curl'][$option]`.
fn curl(option: i64) -> Option<Value> {
    captured().options.get(&Key::Int(option)).cloned()
}

/// The options `['curl' => [$option => $value]]`.
fn raw(option: i64, value: impl Into<Value>) -> PhpArray {
    raw_options(vec![(option, value.into())])
}

fn raw_options(options: Vec<(i64, Value)>) -> PhpArray {
    arr([("curl", Value::Array(conf(options)))])
}

/// An array of cURL options.
fn conf(options: Vec<(i64, Value)>) -> PhpArray {
    options
        .into_iter()
        .map(|(option, value)| (Key::Int(option), value))
        .collect()
}

/// `create()` throws an `InvalidArgumentException` with every text.
#[track_caller]
fn assert_invalid(uri: &str, options: &PhpArray, messages: &[&str]) {
    for message in messages {
        expect_thrown(try_create(uri, options), INVALID_ARGUMENT, message);
    }
}

/// `create()` throws a `RequestException`.
#[track_caller]
fn assert_refused(uri: &str, options: &PhpArray, message: &str) {
    expect_thrown(try_create(uri, options), REQUEST_EXCEPTION, message);
}

/// `CurlFactory::finish($handler, $easy, $factory)->wait()`.
fn finish(handler: Handler<'_>, easy: &EasyRef, factory: &CurlFactory) -> Throws<Value> {
    curl_factory::finish(handler, easy, factory)?.wait(true)
}

/// Sends a request and waits for its response.
type Transfer = fn(&Request, &PhpArray) -> Throws<Value>;

/// `(new CurlHandler())($request, $options)->wait()`.
fn with_curl(request: &Request, options: &PhpArray) -> Throws<Value> {
    capture(Capture::default());
    let handler = CurlHandler::new(&PhpArray::new())?;
    handler.invoke(request, options)?.wait(true)
}

/// `(new CurlMultiHandler())($request, $options)->wait()`.
fn with_curl_multi(request: &Request, options: &PhpArray) -> Throws<Value> {
    capture(Capture::default());
    let handler = CurlMultiHandler::new(&PhpArray::new())?;
    let result = handler.invoke(request, options);
    let result = result.and_then(|promise| promise.wait(true));
    handler.close()?;
    result
}

/// `Server::$url`.
fn server_url(server: &Server) -> String {
    format!("http://127.0.0.1:{}/", server.port())
}

/// The handler of a request that must not be sent again.
fn no_retry(_: &Request, _: &PhpArray) -> Throws<PromiseRef> {
    panic!("the request was sent again");
}
