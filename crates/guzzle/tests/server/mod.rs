//! The HTTP server of the handler tests: what `GuzzleHttp\Server\Server`
//! and its node.js script (guzzlehttp/test-server) are for upstream.
//!
//! It answers with queued responses and records the requests. Every test
//! starts its own server on a free port, so there is no `flush()` between
//! tests, and the queue and the recorded requests are in this process
//! instead of behind `/guzzle-server/requests` and `/responses`. What goes
//! over the wire is what node.js sends: `server_test.rs` compares it with
//! recorded answers of the real script.
//!
//! Upstream: none

mod connection;
pub mod digest;
mod message;

use std::collections::{HashSet, VecDeque};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use guzzle_psr7::uri::Uri;
use guzzle_psr7::{Request, Response};
use php_value::{PhpArray, Value};
use psr_http_message::{MessageInterface as _, RequestInterface as _, ResponseInterface as _};

use self::connection::Connection;
pub use self::message::{Received, latin1};

/// A response header with its values: one line for every value.
pub type Header = (String, Vec<String>);

/// A response in the queue.
#[derive(Debug, Clone)]
pub enum Queued {
    /// Written with the framing of node's HTTP server.
    Response {
        status: i64,
        reason: String,
        headers: Vec<Header>,
        body: Vec<u8>,
    },
    /// Written as it is; then the connection closes.
    Raw(Vec<Part>),
}

/// A part of a raw response.
#[derive(Debug, Clone)]
pub enum Part {
    Bytes(Vec<u8>),
    /// Waits this many milliseconds.
    Delay(u64),
    /// Waits until the client closes the connection.
    UntilClosed,
}

#[expect(
    clippy::fallible_impl_from,
    reason = "test helper: a body that cannot be read is a test failure"
)]
impl From<&Response> for Queued {
    fn from(response: &Response) -> Self {
        let headers = response.get_headers();
        let headers = headers.iter().map(|(name, values)| {
            let values: Vec<_> = values.iter().map(ToString::to_string).collect();
            (name.to_string(), vec![values.join(" ,")])
        });
        Self::Response {
            status: response.get_status_code(),
            reason: response.get_reason_phrase().to_string(),
            headers: headers.collect(),
            body: response.get_body().to_php_string().unwrap().to_vec(),
        }
    }
}

/// What the connections share.
#[derive(Default)]
struct State {
    queue: Mutex<VecDeque<Queued>>,
    received: Mutex<Vec<Received>>,
    nonces: Mutex<HashSet<String>>,
    sockets: Mutex<Vec<TcpStream>>,
    stopped: AtomicBool,
}

impl State {
    /// Records the request and takes its response. Without responses the
    /// request is not recorded, unless its URL has `/guzzle-server` in it.
    fn serve(&self, url: &str, request: &Received) -> Option<Queued> {
        let mut queue = self.queue.lock().unwrap();
        if queue.is_empty() && !url.contains("/guzzle-server") {
            return None;
        }
        self.received.lock().unwrap().push(request.clone());
        queue.pop_front()
    }
}

/// `GuzzleHttp\Server\Server`, running until it is dropped.
pub struct Server {
    address: SocketAddr,
    state: Arc<State>,
}

impl Server {
    /// `Server::start()`, on a free port.
    pub fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let state = Arc::<State>::default();
        let shared = Arc::clone(&state);
        thread::spawn(move || {
            for stream in listener.incoming() {
                if shared.stopped.load(Ordering::Acquire) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                if let Ok(socket) = stream.try_clone() {
                    shared.sockets.lock().unwrap().push(socket);
                }
                let state = Arc::clone(&shared);
                thread::spawn(move || Connection::new(stream, state).run());
            }
        });
        Self { address, state }
    }

    /// `Server::$port`.
    pub const fn port(&self) -> u16 {
        self.address.port()
    }

    /// Replaces the queue, as every `Server::enqueue*()` does.
    pub fn queue(&self, responses: impl IntoIterator<Item = Queued>) {
        *self.state.queue.lock().unwrap() = responses.into_iter().collect();
    }

    /// `Server::enqueue($responses)`.
    pub fn enqueue(&self, responses: &[Response]) {
        self.queue(responses.iter().map(Queued::from));
    }

    /// `Server::flush()`: forgets the received requests.
    pub fn flush(&self) {
        self.state.received.lock().unwrap().clear();
    }

    /// The requests as node.js sees them.
    pub fn requests(&self) -> Vec<Received> {
        self.state.received.lock().unwrap().clone()
    }

    /// `Server::received()`.
    pub fn received(&self) -> Vec<Request> {
        self.requests().iter().map(to_request).collect()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.state.stopped.store(true, Ordering::Release);
        // Wakes the thread that accepts connections.
        drop(TcpStream::connect(self.address));
        for socket in self.state.sockets.lock().unwrap().drain(..) {
            // It may be closed already.
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

/// The PSR-7 request that `Server::received()` makes of a recorded one.
fn to_request(received: &Received) -> Request {
    let mut headers = PhpArray::new();
    for (name, values) in &received.headers {
        let values = values.iter().map(|value| Value::from(value.as_str()));
        headers.insert(name.as_str(), Value::Array(PhpArray::list(values)));
    }
    let query = received.query_string.as_ref();
    let query = query.map_or_else(String::new, |query| format!("?{query}"));
    let uri = format!("{}{query}", received.uri);
    let request = Request::new(
        received.http_method.as_bytes(),
        uri.as_str(),
        &headers,
        Some(received.body.as_str().into()),
        received.version.as_bytes(),
    )
    .unwrap();
    let mut uri = request.get_uri().with_scheme(b"http").unwrap();
    let host = request.get_header_line(b"host").to_string();
    if let Ok(origin) = Uri::new(format!("http://{host}").as_bytes())
        && !host.is_empty()
    {
        uri = uri.with_host(origin.get_host().as_bytes()).unwrap();
        if let Some(port) = origin.get_port() {
            uri = uri.with_port(Some(port)).unwrap();
        }
    }
    request.with_uri(uri, false)
}
