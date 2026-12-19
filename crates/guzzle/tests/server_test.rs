//! Compares the test server with `server.js` of guzzlehttp/test-server
//! 1.1.0: `data/node_server.json` holds what that script answers to the
//! same bytes with node 24. Texts are in Latin-1.
//!
//! Upstream: none

use std::io::{ErrorKind, Read as _, Write as _};
use std::net::TcpStream;
use std::thread;
use std::time::Duration;

use md5::{Digest as _, Md5};
use psr_http_message::{MessageInterface as _, RequestInterface as _};
use serde_json::{Value as Json, json};

use crate::server::{Part, Queued, Received, Server, latin1};
use crate::support::new_response;

/// The bytes of a Latin-1 text.
fn bytes(text: &str) -> Vec<u8> {
    text.chars().map(|c| u8::try_from(c).unwrap()).collect()
}

fn text(json: &Json) -> String {
    json.as_str()
        .map_or_else(|| json.to_string(), ToOwned::to_owned)
}

fn texts(json: &Json) -> Vec<String> {
    json.as_array()
        .map_or_else(|| vec![text(json)], |list| list.iter().map(text).collect())
}

fn part(json: &Json) -> Part {
    json.as_u64()
        .map_or_else(|| Part::Bytes(bytes(&text(json))), Part::Delay)
}

/// A response of the fixture.
fn queued(response: &Json) -> Queued {
    let body = bytes(response["body"].as_str().unwrap_or_default());
    if response["raw"] == true {
        let parts = response["parts"].as_array();
        return Queued::Raw(parts.map_or_else(
            || vec![Part::Bytes(body)],
            |parts| parts.iter().map(part).collect(),
        ));
    }
    let headers = response["headers"].as_object().into_iter().flatten();
    Queued::Response {
        status: text(&response["status"]).parse().unwrap(),
        reason: response["reason"].as_str().unwrap_or("OK").to_owned(),
        headers: headers
            .map(|(name, values)| (name.clone(), texts(values)))
            .collect(),
        body,
    }
}

fn md5(text: &str) -> String {
    format!("{:x}", Md5::digest(text))
}

/// A request with the credentials for the last challenge.
fn authorized(request: &Json, received: &str) -> String {
    let (_, nonce) = received.rsplit_once("nonce=\"").unwrap();
    let (nonce, _) = nonce.split_once('"').unwrap();
    let (method, url) = (text(&request["method"]), text(&request["url"]));
    let path = request["path"].as_str().unwrap_or(&url);
    let ha1 = md5("me:Digest Test:test");
    let ha2 = md5(&format!("{method}:{url}"));
    let proof = request["qop"].as_str().map_or_else(
        || format!("response=\"{}\"", md5(&format!("{ha1}:{nonce}:{ha2}"))),
        |qop| {
            let response = md5(&format!("{ha1}:{nonce}:00000001:abc:{qop}:{ha2}"));
            format!("qop={qop}, nc=00000001, cnonce=\"abc\", response=\"{response}\"")
        },
    );
    format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Digest username=\"me\", realm=\"Digest Test\", nonce=\"{nonce}\", uri=\"{url}\", algorithm=MD5, {proof}\r\n\r\n"
    )
}

/// Reads until the server closes the connection (`true`) or sends nothing
/// for this time.
fn read(stream: &mut TcpStream, idle: Duration, received: &mut String) -> bool {
    stream.set_read_timeout(Some(idle)).unwrap();
    let mut buffer = [0; 8192];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => return true,
            Ok(length) => received.push_str(&latin1(&buffer[..length])),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return false;
            }
            Err(e) => panic!("{e}"),
        }
    }
}

/// The text with `*` for what is between every `start` and the next `end`.
fn mask(text: &str, start: &str, end: &str) -> String {
    let mut parts = text.split(start);
    let mut masked = parts.next().unwrap().to_owned();
    for part in parts {
        let (_, rest) = part.split_once(end).unwrap();
        masked.extend([start, "*", end, rest]);
    }
    masked
}

/// A recorded request as the JSON of the script.
fn request_json(request: &Received) -> Json {
    let headers = request.headers.iter().map(|(name, values)| {
        let value = match values.as_slice() {
            [digest] if digest.starts_with("Digest ") => json!("*"),
            [value] if name != "set-cookie" => json!(value),
            values => json!(values),
        };
        (name.clone(), value)
    });
    json!({
        "http_method": request.http_method,
        "uri": request.uri,
        "query_string": request.query_string,
        "headers": Json::Object(headers.collect()),
        "version": request.version,
        "body": request.body,
    })
}

fn compare(name: &str, exchange: &Json) {
    let server = Server::start();
    let responses = exchange["responses"].as_array().unwrap();
    server.queue(responses.iter().map(queued));
    let stalls = name == "control: stall-brief";
    let idle = Duration::from_millis(if stalls { 2500 } else { 700 });
    let mut stream = TcpStream::connect(("127.0.0.1", server.port())).unwrap();
    let mut received = String::new();
    let mut closed = false;
    for step in exchange["send"].as_array().unwrap() {
        let request = step
            .as_str()
            .map_or_else(|| authorized(step, &received), ToOwned::to_owned);
        stream.write_all(&bytes(&request)).unwrap();
        closed = read(&mut stream, idle, &mut received);
    }
    if !received.contains("Date: today") {
        received = mask(&received, "Date: ", "\r\n");
    }
    received = mask(&received, "nonce=\"", "\"");
    assert_eq!(Json::from(received), exchange["received"], "{name}");
    assert_eq!(Json::from(closed), exchange["closed"], "{name}");
    let requests: Vec<_> = server.requests().iter().map(request_json).collect();
    assert_eq!(Json::from(requests), exchange["requests"], "{name}");
}

#[test]
fn answers_as_node() {
    let recorded: Json = serde_json::from_str(include_str!("data/node_server.json")).unwrap();
    thread::scope(|scope| {
        for (name, exchange) in recorded.as_object().unwrap() {
            scope.spawn(move || compare(name, exchange));
        }
    });
}

/// `Server::enqueue()`, `Server::received()` and `Server::flush()`.
#[test]
fn gives_the_received_requests() {
    let server = Server::start();
    server.enqueue(&[new_response(201, &[("X-Foo", "bar")], "hi")]);
    let mut stream = TcpStream::connect(("127.0.0.1", server.port())).unwrap();
    stream
        .write_all(
            b"POST /a?b=c HTTP/1.1\r\nHost: example.com:81\r\nConnection: close\r\nContent-Length: 3\r\n\r\nabc",
        )
        .unwrap();
    let mut received = String::new();
    assert!(read(&mut stream, Duration::from_secs(5), &mut received));
    assert!(received.starts_with("HTTP/1.1 201 Created\r\nX-Foo: bar\r\n"));
    let requests = server.received();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.get_method().to_string(), "POST");
    let uri = request.get_uri().to_php_string().to_string();
    assert_eq!(uri, "http://example.com:81/a?b=c");
    assert_eq!(request.get_body().to_php_string().to_string(), "abc");
    server.flush();
    assert_eq!(server.received().len(), 0);
}
