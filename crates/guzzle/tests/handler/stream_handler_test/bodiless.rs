//! The tests of StreamHandlerTest.php on responses without a body and on
//! interim responses.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use php2rs_compatibility_tools::value::stream::{
    fclose, stream_get_contents, stream_get_meta_data,
};
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Thrown, Value};
use php2rs_guzzle_guzzle::exception::{REQUEST_EXCEPTION, SERVER_EXCEPTION, instance_of};
use php2rs_guzzle_guzzle::php::as_response;
use php2rs_guzzle_guzzle::{Client, HandlerStack};
use psr_http_message::{
    MessageInterface as _, RequestInterface as _, ResponseInterface as _, Stream,
};
use rstest::rstest;

use super::{
    body, contents, create_response_of, default_handler, new_response, request, run, send, serve,
    serve_raw, stream_of, url,
};
use crate::server::{Part, Queued, Server};
use crate::support::{Calls, TempFile, arr, expect_thrown, thrown_message, transfer_exception};

const URL: &str = "http://127.0.0.1:8126/";

#[test]
fn test_does_not_drain_when_head_request() {
    // Say the content-length is 8, but return no response.
    let server = serve(&[new_response(
        200,
        &[("Foo", "Bar"), ("Content-Length", "8")],
        "",
    )]);
    let handler = default_handler();
    let response = send(
        &handler,
        &request("HEAD", &url(&server), &[]),
        &PhpArray::new(),
    );
    assert_eq!(response.get_header_line(b"Content-Length"), "8");
    let stream = body(&response).detach().unwrap();
    let meta = stream_get_meta_data(&stream).unwrap();
    assert_ne!(
        meta.get(&Key::from("wrapper_type")),
        Some(&Value::from("http"))
    );
    assert_eq!(stream_get_contents(&stream, None, -1).unwrap().unwrap(), "");
    fclose(&stream).unwrap();
}

/// `noContentStatusProvider()`.
#[rstest]
#[case::no_content(204)]
#[case::not_modified(304)]
fn test_no_content_status_with_content_length_has_empty_body(#[case] status: i64) {
    let server = serve(&[new_response(status, &[("Content-Length", "8")], "")]);
    let handler = default_handler();
    let response = send(
        &handler,
        &request("GET", &url(&server), &[]),
        &PhpArray::new(),
    );

    assert_eq!(response.get_status_code(), status);
    assert_eq!(response.get_header_line(b"Content-Length"), "8");
    assert_eq!(contents(&response), "");
}

/// `noContentSinkProvider()`.
#[rstest]
#[case::head_200("HEAD", 200)]
#[case::get_204("GET", 204)]
#[case::get_304("GET", 304)]
fn test_no_content_response_does_not_create_string_sink_file(
    #[case] method: &str,
    #[case] status: i64,
) {
    let server = serve(&[new_response(status, &[("Content-Length", "8")], "")]);
    let file = TempFile::new();
    fs::remove_file(file.path()).unwrap();

    let handler = default_handler();
    let options = arr([("sink", Value::from(file.path()))]);
    let response = send(&handler, &request(method, &url(&server), &[]), &options);

    assert_eq!(response.get_status_code(), status);
    assert_eq!(contents(&response), "");
    assert!(!Path::new(file.path()).exists());
}

/// A flag that a closure sets.
fn flag() -> (Arc<AtomicBool>, Arc<AtomicBool>) {
    let flag = Arc::new(AtomicBool::new(false));
    (Arc::clone(&flag), flag)
}

/// `noContentReadProvider()`.
#[rstest]
#[case::head_200_rogue_body("HEAD", &["HTTP/1.1 200 OK", "Content-Length: 9"], "roguebody", 200, "9")]
#[case::get_100("GET", &["HTTP/1.1 100 Continue"], "roguebody", 100, "")]
#[case::get_101("GET", &["HTTP/1.1 101 Switching Protocols"], "roguebody", 101, "")]
#[case::get_204("GET", &["HTTP/1.1 204 No Content", "Content-Length: 8"], "roguebody", 204, "8")]
#[case::get_304("GET", &["HTTP/1.1 304 Not Modified", "Content-Length: 8"], "roguebody", 304, "8")]
#[case::connect_200("CONNECT", &["HTTP/1.1 200 OK", "Content-Length: 3"], "roguebody", 200, "3")]
#[case::get_204_chunked_rogue_bytes(
    "GET",
    &["HTTP/1.1 204 No Content", "Transfer-Encoding: chunked"],
    "0\r\n\r\nrogue",
    204,
    ""
)]
#[case::get_204_chunked_then_another_coding(
    "GET",
    &["HTTP/1.1 204 No Content", "Transfer-Encoding: chunked, gzip"],
    "roguebody",
    204,
    ""
)]
fn test_no_content_response_skips_drain_and_closes_source_unread(
    #[case] method: &str,
    #[case] headers: &[&str],
    #[case] source_bytes: &str,
    #[case] status: i64,
    #[case] content_length: &str,
) {
    let request = request(method, URL, &[]);

    let (read, was_read) = flag();
    let (closed, was_closed) = flag();
    let source: Stream = FnStream::decorate(
        &stream_of(source_bytes),
        FnMethods::new()
            .read(move |_| {
                read.store(true, Ordering::SeqCst);
                Ok(PhpString::default())
            })
            .close(move || {
                closed.store(true, Ordering::SeqCst);
                Ok(())
            }),
    );

    let response = create_response_of(&request, &PhpArray::new(), source, headers).unwrap();
    let response = as_response(&response).unwrap();

    assert_eq!(response.get_status_code(), status);
    assert_eq!(response.get_header_line(b"Content-Length"), content_length);
    assert!(!response.has_header(b"Transfer-Encoding"));
    assert_eq!(contents(response), "");
    assert!(!was_read.load(Ordering::SeqCst));
    assert!(was_closed.load(Ordering::SeqCst));
}

#[test]
fn test_ignores_source_close_failure_for_no_content_response() {
    let request = request("GET", URL, &[]);

    let headers = ["HTTP/1.1 204 No Content", "Content-Length: 8"];

    let (closed, close_called) = flag();
    let source: Stream = FnStream::decorate(
        &stream_of(""),
        FnMethods::new().close(move || {
            if closed.swap(true, Ordering::SeqCst) {
                Ok(())
            } else {
                Err(Thrown::new("RuntimeException", "close failed", 0))
            }
        }),
    );

    let response = create_response_of(&request, &PhpArray::new(), source, &headers).unwrap();
    let response = as_response(&response).unwrap();

    assert_eq!(response.get_status_code(), 204);
    assert_eq!(contents(response), "");
    assert!(close_called.load(Ordering::SeqCst));
}

#[test]
fn test_rogue_head_response_body_bytes_over_the_wire_are_ignored() {
    let server = serve_raw(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello");
    let handler = default_handler();
    let response = send(
        &handler,
        &request("HEAD", &url(&server), &[]),
        &PhpArray::new(),
    );

    assert_eq!(response.get_status_code(), 200);
    assert_eq!(response.get_header_line(b"Content-Length"), "5");
    assert_eq!(contents(&response), "");
    assert_eq!(server.received()[0].get_method(), "HEAD");
}

#[test]
fn test_rogue204_trailing_bytes_are_not_read_into_the_body() {
    let server = serve_raw(b"HTTP/1.1 204 No Content\r\nContent-Length: 5\r\n\r\nhello");
    let handler = default_handler();
    let response = send(
        &handler,
        &request("GET", &url(&server), &[]),
        &PhpArray::new(),
    );

    assert_eq!(response.get_status_code(), 204);
    assert_eq!(contents(&response), "");
}

const CONTINUE: &str = "HTTP/1.1 100 Continue\r\n\r\n";
const PROCESSING: &str = "HTTP/1.1 102 Processing\r\n\r\n";
const EARLY_HINTS: &str = "HTTP/1.1 103 Early Hints\r\nLink: </style.css>; rel=preload\r\n\r\n";
const OK_HELLO: &str = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";

/// The responses of `interimResponsesProvider()`.
#[derive(Clone, Copy, Debug)]
enum Interim {
    Two103,
    Continue103,
    Two103BlankLine,
    Two103BareLineFeeds,
    Two103LongHeaderLine,
    Four102,
    Two100Chunked,
}

impl Interim {
    fn bytes(self) -> String {
        let hints = EARLY_HINTS.repeat(2);
        match self {
            Self::Two103 => format!("{hints}{OK_HELLO}"),
            Self::Continue103 => format!("{CONTINUE}{EARLY_HINTS}{OK_HELLO}"),
            Self::Two103BlankLine => format!("{hints}\r\n{OK_HELLO}"),
            Self::Two103BareLineFeeds => {
                format!("{hints}HTTP/1.1 200 OK\nContent-Length: 5\n\nhello")
            }
            Self::Two103LongHeaderLine => format!(
                "{hints}HTTP/1.1 200 OK\r\nX-Foo: {}\r\nContent-Length: 5\r\n\r\nhello",
                "a".repeat(10000)
            ),
            Self::Four102 => format!("{}{OK_HELLO}", PROCESSING.repeat(4)),
            Self::Two100Chunked => format!(
                "{}HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n",
                CONTINUE.repeat(2)
            ),
        }
    }
}

/// `interimResponsesProvider()`, each buffered and streamed.
#[rstest]
#[case::two_103(Interim::Two103)]
#[case::continue_then_103(Interim::Continue103)]
#[case::two_103_then_a_blank_line(Interim::Two103BlankLine)]
#[case::two_103_bare_line_feeds(Interim::Two103BareLineFeeds)]
#[case::two_103_long_header_line(Interim::Two103LongHeaderLine)]
#[case::four_102(Interim::Four102)]
#[case::two_100_chunked(Interim::Two100Chunked)]
fn test_returns_final_response_after_several_interim_responses(
    #[case] bytes: Interim,
    #[values(false, true)] stream: bool,
) {
    let server = serve_raw(bytes.bytes().as_bytes());
    let handler = default_handler();
    let statuses = Calls::new();
    let options = arr([
        ("stream", Value::Bool(stream)),
        ("on_headers", statuses.returning(Value::Null)),
    ]);
    let response = send(&handler, &request("GET", &url(&server), &[]), &options);

    assert_eq!(response.get_status_code(), 200);
    assert_eq!(response.get_reason_phrase(), "OK");
    assert!(!response.has_header(b"Link"));
    assert_eq!(body(&response).tell().unwrap(), 0);
    assert_eq!(contents(&response), "hello");
    let seen: Vec<i64> = statuses
        .all()
        .iter()
        .map(|arguments| as_response(&arguments[0]).unwrap().get_status_code())
        .collect();
    assert_eq!(seen, [200]);
}

#[test]
fn test_http_errors_apply_to_final_response_after_several_interim_responses() {
    let server = serve_raw(
        b"HTTP/1.1 103 Early Hints\r\n\r\nHTTP/1.1 103 Early Hints\r\n\r\nHTTP/1.1 500 Internal \
          Server Error\r\nContent-Length: 5\r\n\r\nerror",
    );
    let handler = Value::Object(default_handler() as _);
    let stack = HandlerStack::create(Some(handler)).unwrap();
    let client = Client::new(arr([("handler", Value::Object(stack))])).unwrap();

    let result = client.send(&request("GET", &url(&server), &[]), PhpArray::new());
    let e = expect_thrown(result, SERVER_EXCEPTION, "");
    let response = transfer_exception(&e).get_response().unwrap();
    assert_eq!(response.get_status_code(), 500);
    assert_eq!(contents(response), "error");
}

#[test]
fn test_switching_protocols_response_stays_final_after_interim_responses() {
    let server = serve_raw(
        b"HTTP/1.1 103 Early Hints\r\n\r\nHTTP/1.1 103 Early Hints\r\n\r\nHTTP/1.1 101 Switching \
          Protocols\r\nUpgrade: test\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello",
    );
    let handler = default_handler();
    let response = send(
        &handler,
        &request("GET", &url(&server), &[]),
        &PhpArray::new(),
    );

    assert_eq!(response.get_status_code(), 101);
    assert_eq!(response.get_header_line(b"Upgrade"), "test");
    assert_eq!(contents(&response), "");
}

#[test]
fn test_unfolds_response_header_lines_after_several_interim_responses() {
    let server = serve_raw(
        b"HTTP/1.1 103 Early Hints\r\n\r\nHTTP/1.1 103 Early Hints\r\n\r\nHTTP/1.1 200 OK\r\nX-Foo: \
          bar\r\n Set-Cookie: a=b\r\n \r\n\tbaz\r\nContent-Length: 5\r\n\r\nhello",
    );
    let handler = default_handler();
    let response = send(
        &handler,
        &request("GET", &url(&server), &[]),
        &PhpArray::new(),
    );

    let expected = vec![
        (
            PhpString::from("X-Foo"),
            vec![PhpString::from("bar Set-Cookie: a=b baz")],
        ),
        (
            PhpString::from("Content-Length"),
            vec![PhpString::from("5")],
        ),
    ];
    assert_eq!(response.get_headers(), expected);
    assert_eq!(contents(&response), "hello");
}

/// php-value has no `auto_detect_line_endings` setting, which PHP 8.1
/// deprecated: the response is read as with the setting off, which the
/// test expects either way.
#[test]
fn test_ignores_line_ending_detection_after_several_interim_responses() {
    let server = Server::start();
    server.queue([Queued::Raw(vec![
        Part::Bytes(
            b"HTTP/1.1 103 Early Hints\r\n\r\nHTTP/1.1 103 Early Hints\r\n\r\nHTTP/1.1 200 OK\r"
                .to_vec(),
        ),
        Part::Delay(100),
        Part::Bytes(b"\nContent-Length: 5\r\n\r\nhello".to_vec()),
    ])]);
    let handler = default_handler();

    let response = send(
        &handler,
        &request("GET", &url(&server), &[]),
        &PhpArray::new(),
    );

    assert_eq!(response.get_status_code(), 200);
    assert_eq!(contents(&response), "hello");
}

/// `malformedHeaderLinesProvider()`.
#[rstest]
#[case::line_of_carriage_returns("HTTP/1.1 200 OK\r\nFoo: Bar\r\n\r\r\nBaz: Qux\r\n\r\n")]
#[case::line_before_the_status_line("junk\r\nHTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello")]
fn test_rejects_malformed_header_line_after_several_interim_responses(#[case] rest: &str) {
    let early_hints = "HTTP/1.1 103 Early Hints\r\n\r\n";
    let server = serve_raw(format!("{early_hints}{early_hints}{rest}").as_bytes());
    let handler = default_handler();

    let result = run(
        &handler,
        &request("GET", &url(&server), &[]),
        &PhpArray::new(),
    );
    let e = expect_thrown(result, REQUEST_EXCEPTION, "");
    assert_eq!(
        thrown_message(&e),
        "An error was encountered while creating the response"
    );
    let previous = transfer_exception(&e).get_previous().unwrap();
    assert!(instance_of(previous, "RuntimeException"));
    assert_eq!(thrown_message(previous), "HTTP header line is invalid");
}
