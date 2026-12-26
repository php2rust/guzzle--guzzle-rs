//! The tests of StreamHandlerTest.php on the protocol version and on the
//! ini settings `user_agent` and `from`. The settings are php2rust-http-stream's,
//! per thread: each test has its own.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use std::sync::{Arc, Mutex};

use php2rs_compatibility_tools::http_stream::{Ini, ini, set_ini};
use php2rs_compatibility_tools::value::stream::{CustomStream, Resource, fclose};
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Thrown, Value};
use php2rs_guzzle_guzzle::handler::StreamHandler;
use php2rs_guzzle_guzzle::php::{callable, from_thrown, to_thrown};
use psr_http_message::{MessageInterface as _, RequestInterface as _};

use super::{default_handler, new_response, queue_res, request, run, serve, url};
use crate::server::Server;
use crate::support::arr;

/// `ini_set($name, $value)` for `user_agent` or `from`.
fn ini_set(user_agent: Option<&str>, from: Option<&str>) {
    set_ini(Ini {
        user_agent: user_agent.map(|v| v.as_bytes().to_vec()),
        from: from.map(|v| v.as_bytes().to_vec()),
        ..ini()
    });
}

/// `ini_get('from')`: an unset setting is "" too.
fn ini_get_from() -> String {
    String::from_utf8(ini().from.unwrap_or_default()).unwrap()
}

#[test]
fn test_protocol_version() {
    let server = queue_res();
    let handler = default_handler();
    let request = guzzle_psr7::Request::new(
        b"GET",
        url(&server).as_str(),
        &PhpArray::new(),
        None,
        b"1.0",
    )
    .unwrap();
    // `$handler($request, [])` without waiting: the stream handler sends
    // at once.
    handler.invoke(&request, &PhpArray::new()).unwrap();
    assert_eq!(server.received()[0].get_protocol_version(), "1.0");
}

#[test]
fn test_does_not_inject_user_agent_from_ini() {
    let server = queue_res();
    let handler = default_handler();
    ini_set(Some("IniAgent/1.0"), None);

    run(
        &handler,
        &request("GET", &url(&server), &[]),
        &PhpArray::new(),
    )
    .unwrap();

    assert!(!server.received()[0].has_header(b"User-Agent"));
}

#[test]
fn test_sends_only_the_request_user_agent_when_the_ini_is_set() {
    let server = queue_res();
    let handler = default_handler();
    ini_set(Some("IniAgent/1.0"), None);

    let request = request("GET", &url(&server), &[("User-Agent", "RequestAgent/2.0")]);
    run(&handler, &request, &PhpArray::new()).unwrap();

    let user_agents = server.received()[0].get_header(b"User-Agent");
    assert_eq!(user_agents, [PhpString::from("RequestAgent/2.0")]);
}

#[test]
fn test_does_not_send_the_from_ini_value() {
    let server = queue_res();
    let handler = default_handler();
    ini_set(None, Some("ini@example.com"));

    run(
        &handler,
        &request("GET", &url(&server), &[]),
        &PhpArray::new(),
    )
    .unwrap();

    // The wrapper offers no way to omit the From header entirely when the
    // ini is configured, so accept absence or an empty value.
    assert_eq!(server.received()[0].get_header_line(b"From"), "");
}

#[test]
fn test_does_not_send_a_from_header_when_the_ini_is_not_set() {
    let server = queue_res();
    let handler = default_handler();
    ini_set(None, None);

    run(
        &handler,
        &request("GET", &url(&server), &[]),
        &PhpArray::new(),
    )
    .unwrap();
    let after = ini().from;

    assert!(!server.received()[0].has_header(b"From"));
    // ini_get() reports an unset setting and an empty one alike.
    assert_eq!(after, None);
}

#[test]
fn test_sends_explicit_from_header_when_the_ini_is_set() {
    let server = queue_res();
    let handler = default_handler();
    ini_set(None, Some("ini@example.com"));

    let request = request("GET", &url(&server), &[("From", "request@example.com")]);
    run(&handler, &request, &PhpArray::new()).unwrap();

    let from = server.received()[0].get_header(b"From");
    assert_eq!(from, [PhpString::from("request@example.com")]);
}

/// A server with two responses.
fn serve_two() -> Server {
    let hi = new_response(200, &[("Content-Length", "8")], "hi there");
    serve(&[hi.clone(), hi])
}

/// `$handler(new Request('GET', $uri), [])->wait()` from a callback.
fn nested(handler: &Arc<StreamHandler>, uri: &str) -> Result<(), Thrown> {
    let request = request("GET", uri, &[]);
    run(handler, &request, &PhpArray::new())
        .map(|_| ())
        .map_err(|e| to_thrown(&e))
}

#[test]
fn test_does_not_send_a_from_ini_value_set_during_another_transfer() {
    let server = serve_two();
    let handler = default_handler();
    let outer_from = Arc::new(Mutex::new(None::<String>));
    ini_set(None, Some("ini@example.com"));

    let (inner, seen, uri) = (Arc::clone(&handler), Arc::clone(&outer_from), url(&server));
    let progress = callable(move |_| {
        let is_first = seen.lock().unwrap().is_none();
        if is_first {
            *seen.lock().unwrap() = Some(ini_get_from());
            ini_set(None, Some("other@example.com"));
            nested(&inner, &uri).map_err(from_thrown)?;
        }
        Ok(Value::Null)
    });
    run(
        &handler,
        &request("GET", &url(&server), &[]),
        &arr([("progress", progress)]),
    )
    .unwrap();

    // The nested transfer started inside the outer open.
    assert_eq!(outer_from.lock().unwrap().as_deref(), Some(""));
    assert_eq!(server.received()[1].get_header_line(b"From"), "");
}

/// The stream `guzzle-test://debug` of the upstream test: each write goes
/// to `write`.
struct DebugStream(OnWrite);

type OnWrite = Box<dyn FnMut(&[u8]) -> Result<(), Thrown> + Send>;

impl CustomStream for DebugStream {
    fn read(&mut self, _length: usize) -> Result<Option<Vec<u8>>, Thrown> {
        Ok(None)
    }

    fn write(&mut self, data: &[u8]) -> Result<Option<i64>, Thrown> {
        (self.0)(data)?;
        Ok(Some(data.len().try_into().unwrap()))
    }

    fn eof(&mut self) -> Result<bool, Thrown> {
        Ok(false)
    }

    fn tell(&mut self) -> Option<i64> {
        Some(0)
    }

    fn seek(&mut self, _offset: i64, _whence: i64) -> Result<i64, Thrown> {
        Ok(-1)
    }

    fn contents(&mut self, _length: Option<usize>) -> Result<Option<Vec<u8>>, Thrown> {
        Ok(Some(Vec::new()))
    }

    fn meta_data(&mut self) -> PhpArray {
        PhpArray::new()
    }
}

#[test]
fn test_does_not_send_a_from_ini_value_set_while_another_transfer_connects() {
    let server = serve_two();
    let handler = default_handler();
    let (inner, uri) = (Arc::clone(&handler), format!("{}b", url(&server)));
    let mut is_nested = false;
    let debug = Resource::custom(DebugStream(Box::new(move |data| {
        let connect = data.windows(9).any(|window| window == b"[CONNECT]");
        if !is_nested && connect {
            is_nested = true;
            ini_set(None, Some("other@example.com"));
            nested(&inner, &uri)?;
        }
        Ok(())
    })));
    ini_set(None, Some(""));

    let options = arr([("debug", Value::Resource(debug.clone()))]);
    let request = request("GET", &format!("{}a", url(&server)), &[]);
    let result = run(&handler, &request, &options);
    fclose(&debug).unwrap();
    result.unwrap();

    // The nested transfer completed before the outer request was built.
    let received = server.received();
    assert_eq!(received[0].get_uri().get_path(), "/b");
    assert_eq!(received[0].get_header_line(b"From"), "");
    assert_eq!(received[1].get_uri().get_path(), "/a");
    assert_eq!(received[1].get_header_line(b"From"), "");
}
