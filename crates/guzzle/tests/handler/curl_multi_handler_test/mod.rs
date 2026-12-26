//! CurlMultiHandlerTest.php, whose tests are spread over the files of this
//! directory, and its helpers.
//!
//! Upstream: none

mod cancel;
mod close;
mod close_in_callback;
mod host;
mod multiplex;
mod nested;
mod options;
mod proxy_tunnel;
mod settle;
mod share;
mod wait;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use guzzle_promises::{PromiseRef, State};
use php2rs_compatibility_tools::curl::constants::{
    CURL_PREREQFUNC_OK, CURL_VERSION_SSL, CURLOPT_PREREQFUNCTION,
};
use php2rs_compatibility_tools::value::{Key, PhpArray, Value};
use php2rs_guzzle_guzzle::handler::curl_functions::{Capture, capture, captured};
use php2rs_guzzle_guzzle::handler::curl_version::{VersionInfo, set_version_info};
use php2rs_guzzle_guzzle::handler::{CurlMultiHandler, clock};
use php2rs_guzzle_guzzle::php::callable;
use psr_http_message::RequestInterface as _;

use crate::server::{Part, Queued, Server};
use crate::support::{arr, expect_thrown, get, new_response, response, status, transfer_exception};

type Handler = Arc<CurlMultiHandler>;

/// `Server::$url`, for a request that is not sent.
const URL: &str = "http://127.0.0.1:8126/";
const REQUEST_EXCEPTION: &str = "GuzzleHttp\\Exception\\RequestException";
const RESPONSE_EXCEPTION: &str = "GuzzleHttp\\Exception\\ResponseException";
const INVALID_ARGUMENT: &str = "GuzzleHttp\\Exception\\InvalidArgumentException";
const HANDLER_CLOSED: &str = "GuzzleHttp\\Exception\\HandlerClosedException";
const CANCELLATION: &str = "GuzzleHttp\\Promise\\CancellationException";
const CLOSED: &str = "The cURL multi handler was closed before the transfer completed.";
const USE_AFTER_CLOSE: &str = "Cannot use the cURL multi handler after it has been closed.";

/// `new CurlMultiHandler($options)`, with a new `$_SERVER`.
#[track_caller]
fn handler(options: &PhpArray) -> Handler {
    capture(Capture::default());
    CurlMultiHandler::new(options).unwrap()
}

fn default_handler() -> Handler {
    handler(&PhpArray::new())
}

/// `new CurlMultiHandler(['select_timeout' => $seconds])`.
fn selecting(seconds: i64) -> Handler {
    handler(&arr([("select_timeout", Value::Int(seconds))]))
}

/// `new CurlMultiHandler($options)` throws.
#[track_caller]
fn assert_rejected(options: &PhpArray, messages: &[&str]) {
    capture(Capture::default());
    for message in messages {
        expect_thrown(CurlMultiHandler::new(options), INVALID_ARGUMENT, message);
    }
}

/// Changes what `$_SERVER` makes the curl functions do.
fn change_capture(change: impl FnOnce(&mut Capture)) {
    let mut capture_now = captured();
    change(&mut capture_now);
    capture(capture_now);
}

/// `$_SERVER['_curl'][$option]`.
fn curl(option: i64) -> Option<Value> {
    captured().options.get(&Key::Int(option)).cloned()
}

/// `$_SERVER['_curl_multi'][$option]`.
fn curl_multi(option: i64) -> Option<Value> {
    captured().multi_options.get(&Key::Int(option)).cloned()
}

/// `self::setCurlVersionInfo([...])`, until the end of the test.
fn curl_version(version: &str, features: i64) {
    set_version_info(Some(Some(VersionInfo {
        version: version.to_owned(),
        features: features | CURL_VERSION_SSL,
        ssl_version: String::new(),
    })));
}

/// A server that answers this many requests.
fn server(responses: usize) -> Server {
    let server = Server::start();
    server.enqueue(&vec![response(200); responses]);
    server
}

/// `new Response(200, ['Content-Length' => '1048576'], ...)`, which takes
/// libcurl more than one step.
fn large_response() -> guzzle_psr7::Response {
    new_response(
        200,
        &[("Content-Length", "1048576")],
        &"x".repeat(1_048_576),
    )
}

/// `Server::$url`.
fn url(server: &Server) -> String {
    format!("http://127.0.0.1:{}/", server.port())
}

/// A URL whose response never ends.
fn read_timeout_url(server: &Server) -> String {
    format!("{}guzzle-server/read-timeout", url(server))
}

/// `$handler(new Request('GET', $uri), $options)`.
#[track_caller]
fn send(handler: &CurlMultiHandler, uri: &str, options: &PhpArray) -> PromiseRef {
    handler.invoke(&get(uri), options).unwrap()
}

/// `$handler(new Request('GET', $uri), [])`.
#[track_caller]
fn send_plain(handler: &CurlMultiHandler, uri: &str) -> PromiseRef {
    send(handler, uri, &PhpArray::new())
}

/// `$handler(new Request('GET', Server::$url), ['delay' => $delay])`.
#[track_caller]
fn send_delayed(handler: &CurlMultiHandler, uri: &str, milliseconds: i64) -> PromiseRef {
    send(handler, uri, &delay(milliseconds))
}

fn delay(milliseconds: i64) -> PhpArray {
    arr([("delay", Value::Int(milliseconds))])
}

fn is_pending(promise: &PromiseRef) -> bool {
    promise.get_state() == State::Pending
}

fn is_rejected(promise: &PromiseRef) -> bool {
    promise.get_state() == State::Rejected
}

fn is_fulfilled(promise: &PromiseRef) -> bool {
    promise.get_state() == State::Fulfilled
}

/// `$promise->wait()` throws a `HandlerClosedException` of a request to
/// `$uri`.
#[track_caller]
fn assert_closed(promise: &PromiseRef, uri: &str) {
    assert!(is_rejected(promise));
    let thrown = expect_thrown(promise.wait(true), HANDLER_CLOSED, CLOSED);
    let request = transfer_exception(&thrown).get_request().get_uri();
    assert_eq!(request.to_php_string().to_string(), uri);
}

/// `$handler->tick()` throws.
#[track_caller]
fn assert_unusable(handler: &CurlMultiHandler) {
    expect_thrown(handler.tick(), "BadMethodCallException", USE_AFTER_CLOSE);
}

/// `self::tickUntilSettled($handler, $promise)`.
#[track_caller]
fn tick_until_settled(handler: &CurlMultiHandler, promise: &PromiseRef) {
    tick_until(handler, || !is_pending(promise));
}

/// Ticks for 5 seconds at most.
#[track_caller]
fn tick_until(handler: &CurlMultiHandler, is_done: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_done() {
        assert!(start.elapsed() < Duration::from_secs(5), "timed out");
        handler.tick().unwrap();
    }
}

/// `self::driveUntilActiveTransferCount($handler, $count)`.
#[track_caller]
fn drive_until_active(handler: &CurlMultiHandler, count: i64) {
    let start = Instant::now();
    loop {
        handler.tick_in_queue().unwrap();
        clock::sleep(5000);
        let active = handler.state().active;
        if active == count {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{active} transfers"
        );
    }
}

/// Asserts that a wait is not held up by an unrelated transfer.
#[track_caller]
fn assert_prompt(start: Instant) {
    let elapsed = start.elapsed();
    assert!(elapsed < Duration::from_millis(2500), "{elapsed:?}");
}

/// The number of the only request of the handler.
#[track_caller]
fn only_id(handler: &CurlMultiHandler) -> i64 {
    let state = handler.state();
    assert_eq!(state.handles.len(), 1);
    state.handles[0].easy.lock().handle().unwrap().id()
}

/// `['timeout' => 5, $name => $callback]`.
fn limited(name: &str, callback: Value) -> PhpArray {
    arr([("timeout", Value::Int(5)), (name, callback)])
}

/// [`large_response()`], whose last byte never comes: the transfer lasts
/// until the test cancels it or closes the handler.
fn endless_response() -> Queued {
    let mut bytes = b"HTTP/1.1 200 OK\r\nContent-Length: 1048576\r\n\r\n".to_vec();
    bytes.extend(vec![b'x'; 1_048_575]);
    Queued::Raw(vec![Part::Bytes(bytes), Part::UntilClosed])
}

/// A server with large responses that do not end, and then small ones.
fn large_server(large: usize, small: usize) -> Server {
    let server = Server::start();
    let mut responses = vec![endless_response(); large];
    responses.extend(vec![Queued::from(&response(200)); small]);
    server.queue(responses);
    server
}

/// `['timeout' => 5, 'progress' => ...]`, called once the response has
/// begun. Only then is libcurl 8.22 certain to report the progress of a
/// transfer that is taken out, without which upstream skips its tests.
fn on_download(f: impl Fn() + Send + Sync + 'static) -> PhpArray {
    let progress = callable(move |arguments| {
        if arguments.get(1).is_some_and(Value::is_truthy) {
            f();
        }
        Ok(Value::Null)
    });
    limited("progress", progress)
}

/// `progress` and a raw `CURLOPT_PREREQFUNCTION`.
fn with_callbacks() -> PhpArray {
    let mut curl = PhpArray::new();
    let prereq = callable(|_| Ok(Value::Int(CURL_PREREQFUNC_OK)));
    curl.insert(CURLOPT_PREREQFUNCTION, prereq);
    arr([("progress", call(|| {})), ("curl", Value::Array(curl))])
}

/// Which of these options are in `$_SERVER['_curl']`.
fn are_set<const N: usize>(options: [i64; N]) -> [bool; N] {
    options.map(|option| curl(option).is_some())
}

/// `$promise->wait()` is a response with status 200.
#[track_caller]
fn assert_ok(promise: &PromiseRef) {
    assert_eq!(status(&promise.wait(true).unwrap()), 200);
}

/// The handler has no requests left.
#[track_caller]
fn assert_no_requests(handler: &CurlMultiHandler) {
    let state = handler.state();
    assert_eq!(state.handles.len(), 0);
    assert_eq!(state.delays.len(), 0);
    assert_eq!(state.deferred_adds.len(), 0);
}

fn has_multi_handle(handler: &CurlMultiHandler) -> bool {
    handler.state().multi_handle.is_some()
}

/// A PHP closure that ignores its arguments and returns nothing.
fn call(f: impl Fn() + Send + Sync + 'static) -> Value {
    callable(move |_| {
        f();
        Ok(Value::Null)
    })
}

/// A variable that closures share, `null` at first (`use (&$variable)`).
struct Slot<T>(Arc<Mutex<Option<T>>>);

impl<T> Clone for Slot<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T: Clone> Slot<T> {
    fn new() -> Self {
        Self(Arc::default())
    }

    fn set(&self, value: T) {
        let previous = self.0.lock().unwrap().replace(value);
        drop(previous);
    }

    fn is_set(&self) -> bool {
        self.0.lock().unwrap().is_some()
    }

    /// The value, which has been set.
    #[track_caller]
    fn get(&self) -> T {
        let value = self.0.lock().unwrap().clone();
        value.unwrap()
    }

    /// Sets it unless it is set: whether it did.
    fn set_once(&self, value: T) -> bool {
        let is_new = !self.is_set();
        if is_new {
            self.set(value);
        }
        is_new
    }
}
