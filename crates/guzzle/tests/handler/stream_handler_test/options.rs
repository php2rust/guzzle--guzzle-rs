//! The tests of StreamHandlerTest.php on `debug`, `progress`,
//! `stream_context`, the default request headers, `delay` and the
//! callable options.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::uri::Uri;
use guzzle_psr7::utils::stream_for;
use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::value as php_value;
use php2rs_compatibility_tools::value::stream::{
    Resource, fclose, fopen, fseek, stream_context_get_options, stream_get_contents,
};
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Value};
use php2rs_guzzle_guzzle::exception::{
    CONNECT_EXCEPTION, NetworkClass, TransferException, instance_of,
};
use php2rs_guzzle_guzzle::handler::clock;
use php2rs_guzzle_guzzle::handler::transfer_byte_counter::progress_value_to_int;
use php2rs_guzzle_guzzle::php::{callable, from_thrown};
use psr_http_message::{MessageInterface as _, ResponseInterface as _, Stream};

use super::{
    REQUEST_EXCEPTION, body, contents, default_handler, new_response, queue_res, request,
    request_with_body, run, send, serve, url,
};
use crate::server::Server;
use crate::support::{
    Calls, arr, expect_thrown, same_object, same_request, thrown_message, transfer_exception,
};

/// `getSendResult($opts)`: a streamed GET to the server.
fn get_send_result(server: &Server, mut options: PhpArray) -> Response {
    options.insert("stream", Value::Bool(true));
    send(
        &default_handler(),
        &request("GET", &url(server), &[]),
        &options,
    )
}

/// `fopen('php://temp', 'w+')`.
fn temp() -> Resource {
    fopen(b"php://temp", b"w+").unwrap().unwrap()
}

/// `fseek($f, 0); stream_get_contents($f)`.
fn written(resource: &Resource) -> String {
    fseek(resource, 0, 0).unwrap();
    let contents = stream_get_contents(resource, None, -1).unwrap().unwrap();
    String::from_utf8(contents.as_bytes().to_vec()).unwrap()
}

/// `<GET http://127.0.0.1:8126/>`, for the test server's address.
fn prefix(server: &Server) -> String {
    format!("<GET {}>", url(server))
}

#[test]
fn test_debug_attribute_writes_to_stream() {
    let server = queue_res();
    let f = temp();
    get_send_result(&server, arr([("debug", Value::Resource(f.clone()))]));
    let contents = written(&f);
    let prefix = prefix(&server);
    assert!(
        contents.contains(&format!("{prefix} [CONNECT]")),
        "{contents}"
    );
    assert!(
        contents.contains(&format!("{prefix} [FILE_SIZE_IS]")),
        "{contents}"
    );
    assert!(
        contents.contains(&format!("{prefix} [PROGRESS]")),
        "{contents}"
    );
}

#[test]
fn test_debug_attribute_writes_stream_info_to_buffer() {
    let called = Calls::new();
    let server = queue_res();
    let buffer = fopen(b"php://temp", b"r+").unwrap().unwrap();
    get_send_result(
        &server,
        arr([
            ("progress", called.returning(Value::Null)),
            ("debug", Value::Resource(buffer.clone())),
        ]),
    );
    let contents = written(&buffer);
    let prefix = prefix(&server);
    assert!(
        contents.contains(&format!("{prefix} [CONNECT]")),
        "{contents}"
    );
    let size = format!("{prefix} [FILE_SIZE_IS] message: \"Content-Length: 8\"");
    assert!(contents.contains(&size), "{contents}");
    assert!(
        contents.contains(&format!("{prefix} [PROGRESS] bytes_max: \"8\"")),
        "{contents}"
    );
    assert!(called.count() > 0);
}

#[test]
fn test_debug_attribute_redacts_request_uri_credentials() {
    let server = queue_res();
    let f = temp();
    let handler = default_handler();
    let uri = Uri::new(format!("{}?foo=bar", url(&server)).as_bytes()).unwrap();
    let uri = uri.with_user_info(b"user", Some(b"secret")).unwrap();
    let request = Request::new(b"GET", uri, &PhpArray::new(), None, b"1.1").unwrap();
    run(
        &handler,
        &request,
        &arr([("debug", Value::Resource(f.clone()))]),
    )
    .unwrap();
    let contents = written(&f);
    let expected = format!(
        "<GET http://***@127.0.0.1:{}/?foo=bar> [CONNECT]",
        server.port()
    );
    assert!(contents.contains(&expected), "{contents}");
    assert!(!contents.contains("secret"));
}

#[test]
fn test_emits_progress_information() {
    let called = Calls::new();
    let server = queue_res();
    get_send_result(&server, arr([("progress", called.returning(Value::Null))]));
    assert!(called.count() > 0);
    assert!(php_value::compare::loose_equals(
        &Value::Int(8),
        &called.argument(0, 0)
    ));
    assert!(php_value::compare::loose_equals(
        &Value::Int(0),
        &called.argument(0, 1)
    ));
}

#[test]
fn test_emits_integer_progress_information() {
    let called = Calls::new();
    let server = queue_res();
    get_send_result(&server, arr([("progress", called.returning(Value::Null))]));
    assert!(called.count() > 0);
    assert_eq!(called.argument(0, 0), Value::Int(8));
    assert_eq!(called.argument(0, 1), Value::Int(0));
    assert_eq!(called.argument(0, 2), Value::Int(0));
    assert_eq!(called.argument(0, 3), Value::Int(0));
}

#[test]
fn test_progress_return_value_does_not_abort_transfer() {
    let server = queue_res();

    let progress = callable(|_| Ok(Value::Bool(true)));
    let response = get_send_result(&server, arr([("progress", progress)]));

    assert_eq!(response.get_status_code(), 200);
    assert_eq!(contents(&response), "hi there");
}

#[test]
fn test_preserves_transfer_exception_thrown_by_progress_callback() {
    let server = queue_res();
    let handler = default_handler();
    let nested_request = request("GET", "http://nested.example", &[]);
    let nested = TransferException::network(
        NetworkClass::Connect,
        "Aborted by the progress callback",
        nested_request,
        None,
    )
    .into_value();

    let thrown = nested.clone();
    let progress = callable(move |_| Err(thrown.clone()));
    let result = run(
        &handler,
        &request("GET", &url(&server), &[]),
        &arr([("progress", progress)]),
    );
    let e = expect_thrown(result, CONNECT_EXCEPTION, "");
    assert!(same_object(&nested, Some(&e)));
}

#[test]
fn test_progress_overflow_value_throws() {
    let e = from_thrown(progress_value_to_int(&Value::Float(f64::INFINITY)).unwrap_err());
    assert!(instance_of(&e, "OverflowException"));
    assert_eq!(
        thrown_message(&e),
        "Progress byte count exceeds the maximum integer size supported on this platform"
    );
}

#[test]
fn test_emits_progress_information_and_debug_information() {
    let called = Calls::new();
    let server = queue_res();
    let buffer = fopen(b"php://memory", b"w+").unwrap().unwrap();
    get_send_result(
        &server,
        arr([
            ("debug", Value::Resource(buffer.clone())),
            ("progress", called.returning(Value::Null)),
        ]),
    );
    assert!(called.count() > 0);
    assert!(php_value::compare::loose_equals(
        &Value::Int(8),
        &called.argument(0, 0)
    ));
    assert!(php_value::compare::loose_equals(
        &Value::Int(0),
        &called.argument(0, 1)
    ));
    assert_ne!("", written(&buffer));
    fclose(&buffer).unwrap();
}

fn options_of(entries: &[(&str, Value)]) -> Value {
    Value::Array(arr(entries.iter().cloned()))
}

#[test]
fn test_performs_shallow_merge_of_custom_context_options() {
    let server = queue_res();
    let stream_context = arr([
        (
            "http",
            options_of(&[("request_fulluri", Value::Bool(true))]),
        ),
        (
            "socket",
            options_of(&[("bindto", Value::from("127.0.0.1:0"))]),
        ),
        ("ssl", options_of(&[("ciphers", Value::from("DEFAULT"))])),
    ]);
    let res = get_send_result(
        &server,
        arr([("stream_context", Value::Array(stream_context))]),
    );
    let options = stream_context_get_options(&body(&res).detach().unwrap()).unwrap();
    let get = |wrapper: &str, name: &str| match options.get(&Key::from(wrapper)) {
        Some(Value::Array(options)) => options.get(&Key::from(name)).cloned(),
        _ => None,
    };
    assert_eq!(get("http", "request_fulluri"), Some(Value::Bool(true)));
    assert_eq!(get("socket", "bindto"), Some(Value::from("127.0.0.1:0")));
    assert_eq!(get("ssl", "ciphers"), Some(Value::from("DEFAULT")));
}

#[test]
fn test_excludes_uri_fragment_from_full_request_uri() {
    let server = queue_res();
    let handler = default_handler();
    let request = request("GET", &format!("{}foo?baz=bar#fragment", url(&server)), &[]);
    let options = arr([
        ("stream", Value::Bool(true)),
        (
            "stream_context",
            options_of(&[(
                "http",
                options_of(&[("request_fulluri", Value::Bool(true))]),
            )]),
        ),
    ]);
    let response = send(&handler, &request, &options);
    let uri = body(&response).get_metadata(Some(b"uri"));
    assert_eq!(uri, Value::from(format!("{}foo?baz=bar", url(&server))));
}

#[test]
fn test_rejects_unsupported_stream_context_options() {
    let server = queue_res();
    let mut stream_context = arr([
        (
            "http",
            options_of(&[
                ("ignore_errors", Value::Bool(true)),
                ("unknown_option", Value::Bool(true)),
            ]),
        ),
        (
            "ssl",
            options_of(&[("SNI_server_name", Value::from("example.com"))]),
        ),
        ("custom", options_of(&[("foo", Value::Bool(true))])),
    ]);
    let mut odd = PhpArray::new();
    odd.insert(PhpString::from(&b"f\xFFoo"[..]), Value::Bool(true));
    stream_context.insert(PhpString::from(&b"cus\x00tom"[..]), Value::Array(odd));

    let options = arr([
        ("stream", Value::Bool(true)),
        ("stream_context", Value::Array(stream_context)),
    ]);
    let result = run(
        &default_handler(),
        &request("GET", &url(&server), &[]),
        &options,
    );
    let e = expect_thrown(result, "InvalidArgumentException", "");
    let message = thrown_message(&e);
    for part in [
        "stream_context.http.unknown_option",
        "stream_context.http.ignore_errors",
        "stream_context.ssl.SNI_server_name",
        "stream_context.custom.foo",
        "stream_context.cus\\x00tom.f\\xFFoo",
    ] {
        assert!(message.contains(part), "{part}: {message}");
    }
}

#[test]
fn test_ensures_that_stream_context_is_an_array() {
    let server = queue_res();
    let options = arr([
        ("stream", Value::Bool(true)),
        ("stream_context", Value::from("foo")),
    ]);
    let result = run(
        &default_handler(),
        &request("GET", &url(&server), &[]),
        &options,
    );
    expect_thrown(
        result,
        "InvalidArgumentException",
        "stream_context must be an array",
    );
}

#[test]
fn test_does_not_add_content_type_by_default() {
    let server = queue_res();
    let handler = default_handler();
    let request = request_with_body(
        "PUT",
        &url(&server),
        &arr([("Content-Length", Value::from("3"))]),
        "foo",
    );
    run(&handler, &request, &PhpArray::new()).unwrap();
    let req = &server.received()[0];
    assert_eq!(req.get_header_line(b"Content-Type"), "");
    assert_eq!(req.get_header_line(b"Content-Length"), "3");
}

#[test]
fn test_adds_content_length_by_default() {
    let server = queue_res();
    let handler = default_handler();
    let request = request_with_body("PUT", &url(&server), &PhpArray::new(), "foo");
    run(&handler, &request, &PhpArray::new()).unwrap();
    assert_eq!(server.received()[0].get_header_line(b"Content-Length"), "3");
}

/// `FnStream::decorate($stream, ['getSize' => fn () => null])`.
fn unknown_size(source: &Stream) -> Stream {
    FnStream::decorate(source, FnMethods::new().get_size(|| Ok(None)))
}

fn stream_of_text(text: &str) -> Stream {
    stream_for(text.into(), &PhpArray::new()).unwrap()
}

#[test]
fn test_finalizes_provisional_chunked_body_with_exact_content_length() {
    let server = queue_res();
    let body = unknown_size(&stream_of_text("foo"));
    let handler = default_handler();

    let headers = arr([("Transfer-Encoding", Value::from("chunked"))]);
    run(
        &handler,
        &request_with_body("PUT", &url(&server), &headers, body),
        &PhpArray::new(),
    )
    .unwrap();

    let request = &server.received()[0];
    assert_eq!(request.get_header_line(b"Content-Length"), "3");
    assert!(!request.has_header(b"Transfer-Encoding"));
    assert_eq!(request.get_body().to_php_string().unwrap(), "foo");
}

#[test]
fn test_sends_only_explicit_content_length_from_unknown_body() {
    let server = queue_res();
    let source = stream_of_text("abcdef");
    let body = unknown_size(&source);
    let handler = default_handler();

    let headers = arr([("Content-Length", Value::from("3"))]);
    run(
        &handler,
        &request_with_body("PUT", &url(&server), &headers, body),
        &PhpArray::new(),
    )
    .unwrap();

    let request = &server.received()[0];
    assert_eq!(request.get_header_line(b"Content-Length"), "3");
    assert_eq!(request.get_body().to_php_string().unwrap(), "abc");
    assert_eq!(source.get_contents().unwrap(), "def");
}

#[test]
fn test_rejects_short_unknown_body_before_opening_stream_transport() {
    let server = Server::start();
    let body = unknown_size(&stream_of_text("ab"));
    let handler = default_handler();

    let headers = arr([("Content-Length", Value::from("3"))]);
    let request = request_with_body("PUT", &url(&server), &headers, body);
    let e = expect_thrown(
        run(&handler, &request, &PhpArray::new()),
        REQUEST_EXCEPTION,
        "",
    );
    assert_eq!(
        thrown_message(&e),
        "Request body ended before the declared Content-Length was reached"
    );

    assert!(server.received().is_empty());
}

#[test]
fn test_rejects_mismatched_head_request_body_before_opening_stream_transport() {
    let server = Server::start();
    let handler = default_handler();
    let headers = arr([("Content-Length", Value::from("1"))]);
    let request = request_with_body("HEAD", &url(&server), &headers, "abc");

    let e = expect_thrown(
        run(&handler, &request, &PhpArray::new()),
        REQUEST_EXCEPTION,
        "",
    );
    let exception = transfer_exception(&e);
    assert!(same_request(&request, exception.get_request()));
    assert_eq!(
        thrown_message(&e),
        "Content-Length does not match the request body size"
    );

    assert!(server.received().is_empty());
}

#[test]
fn test_rejects_unknown_http10_body_without_opening_stream_transport() {
    let server = Server::start();
    let body = unknown_size(&stream_of_text("abc"));
    let handler = default_handler();

    let request = Request::new(
        b"PUT",
        url(&server).as_str(),
        &PhpArray::new(),
        Some(body.into()),
        b"1.0",
    )
    .unwrap();
    let result = run(&handler, &request, &PhpArray::new());
    let message = "An unknown-size HTTP/1.0 request body requires Content-Length";
    expect_thrown(result, REQUEST_EXCEPTION, message);
    assert!(server.received().is_empty());
}

/// `testAddsContentLengthForPUTEvenWhenEmpty()`,
/// `testAddsContentLengthForPOSTEvenWhenEmpty()` and
/// `testDontAddContentLengthForGETEvenWhenEmpty()`.
#[rstest::rstest]
#[case::test_adds_content_length_for_put_even_when_empty("PUT", "0")]
#[case::test_adds_content_length_for_post_even_when_empty("POST", "0")]
#[case::test_dont_add_content_length_for_get_even_when_empty("GET", "")]
fn test_content_length_when_empty(#[case] method: &str, #[case] expected: &str) {
    let server = queue_res();
    let handler = default_handler();
    let request = request_with_body(method, &url(&server), &PhpArray::new(), "");
    run(&handler, &request, &PhpArray::new()).unwrap();
    assert_eq!(
        server.received()[0].get_header_line(b"Content-Length"),
        expected
    );
}

#[test]
fn test_supports100_continue() {
    let response = new_response(200, &[("Test", "Hello"), ("Content-Length", "4")], "test");
    let server = serve(&[response]);
    let headers = arr([("Expect", Value::from("100-Continue"))]);
    let request = request_with_body("PUT", &url(&server), &headers, "test");
    let response = send(&default_handler(), &request, &PhpArray::new());
    assert_eq!(response.get_status_code(), 200);
    assert_eq!(response.get_header_line(b"Test"), "Hello");
    assert_eq!(response.get_header_line(b"Content-Length"), "4");
    assert_eq!(contents(&response), "test");
    assert!(!server.received()[0].has_header(b"Expect"));
}

#[test]
fn test_does_sleep() {
    let server = serve(&[new_response(200, &[], "")]);
    let a = default_handler();
    let request = request("GET", &url(&server), &[]);
    let s = clock::now();
    run(&a, &request, &arr([("delay", Value::Float(0.1))])).unwrap();
    assert!(clock::now() - s > 0.0001);
}

#[test]
fn test_ensures_on_headers_is_callable() {
    let server = Server::start();
    let req = request("GET", &url(&server), &[]);
    let handler = default_handler();

    let result = run(
        &handler,
        &req,
        &arr([("on_headers", Value::from("error!"))]),
    );
    expect_thrown(result, "InvalidArgumentException", "");
}

#[test]
fn test_ensures_progress_is_callable() {
    let req = request("GET", "http://example.com", &[]);
    let handler = default_handler();

    let result = run(&handler, &req, &arr([("progress", Value::from("error!"))]));
    expect_thrown(
        result,
        "InvalidArgumentException",
        "progress client option must be callable",
    );
}
