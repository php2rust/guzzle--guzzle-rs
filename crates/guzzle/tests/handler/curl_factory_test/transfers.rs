//! Requests and responses as the server and the caller see them.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use guzzle_psr7::utils::{stream_to_value, try_fopen};
use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::curl::constants::{
    CURL_HTTP_VERSION_1_0, CURLHEADER_SEPARATE, CURLOPT_CUSTOMREQUEST, CURLOPT_ENCODING,
    CURLOPT_FILE, CURLOPT_HEADEROPT, CURLOPT_HTTP_VERSION, CURLOPT_HTTPHEADER, CURLOPT_INFILE,
    CURLOPT_LOW_SPEED_LIMIT, CURLOPT_NOBODY, CURLOPT_POSTFIELDS, CURLOPT_PROXYHEADER,
    CURLOPT_READFUNCTION, CURLOPT_UPLOAD,
};
use php2rs_compatibility_tools::value::stream::{Resource, rewind, stream_get_contents};
use php2rs_compatibility_tools::value::{Object, PhpArray, Value};
use php2rs_guzzle_guzzle::handler::CurlHandler;
use php2rs_guzzle_guzzle::handler::curl_functions::{Capture, capture};
use php2rs_guzzle_guzzle::php::as_response;
use php2rs_guzzle_guzzle::{Client, HandlerStack, exception};
use psr_http_message::{MessageInterface as _, RequestInterface as _, ResponseInterface as _};

use super::proxy::{proxy, proxy_array};
use super::proxy_env::with_proxy_environment;
use super::retry::stream;
use super::sink::{decode_server, gzip};
use super::{REQUEST_EXCEPTION, curl, raw, server_url, with_curl, with_curl_multi};
use crate::server::Server;
use crate::support::{
    Calls, TempFile, arr, expect_thrown, get, list, new_request, new_response, previous_class,
    response, strings,
};

const CREDENTIALS: &str = "Basic dXNlcm5hbWU6cGFzc3dvcmQ=";
const ORIGIN: &str = "http://www.example.com";

/// A server with these responses.
fn server_with(responses: &[Response]) -> Server {
    let server = Server::start();
    server.enqueue(responses);
    server
}

/// The response of a `CurlMultiHandler`.
#[track_caller]
fn respond(request: &Request, options: &PhpArray) -> Response {
    let answer = with_curl_multi(request, options).unwrap();
    as_response(&answer).unwrap().clone()
}

/// The first request that the server got.
#[track_caller]
fn first(server: &Server) -> Request {
    server.received().swap_remove(0)
}

fn body_of(response: &Response) -> String {
    response.get_body().to_php_string().unwrap().to_string()
}

#[track_caller]
fn assert_absent(options: &[i64]) {
    for &option in options {
        assert_eq!(curl(option), None, "{option}");
    }
}

#[test]
fn test_can_add_custom_curl_options() {
    let server = server_with(&[response(200)]);
    respond(
        &get(&server_url(&server)),
        &raw(CURLOPT_LOW_SPEED_LIMIT, 10),
    );
    assert_eq!(curl(CURLOPT_LOW_SPEED_LIMIT), Some(Value::Int(10)));
}

#[test]
fn test_sends_head_requests() {
    let server = server_with(&[response(200)]);
    let request = new_request("HEAD", &server_url(&server), &[], None);
    respond(&request, &PhpArray::new());
    assert_eq!(curl(CURLOPT_NOBODY), Some(Value::Bool(true)));
    assert_absent(&[
        CURLOPT_CUSTOMREQUEST,
        CURLOPT_READFUNCTION,
        CURLOPT_FILE,
        CURLOPT_INFILE,
    ]);
    assert_eq!(first(&server).get_method().to_string(), "HEAD");
}

#[test]
fn test_head_requests_with_a_body_do_not_wait_for_a_response_body() {
    let headers = [("Content-Length", "16")];
    let server = server_with(&[new_response(200, &headers, "Body of response")]);
    let headers = [("Content-Length", "5")];
    let request = new_request("HEAD", &server_url(&server), &headers, Some("hello".into()));
    let answer = respond(&request, &arr([("timeout", Value::Int(5))]));
    assert_eq!(curl(CURLOPT_NOBODY), Some(Value::Bool(true)));
    assert_absent(&[CURLOPT_CUSTOMREQUEST, CURLOPT_UPLOAD, CURLOPT_POSTFIELDS]);
    assert_eq!(answer.get_status_code(), 200);
    assert_eq!(answer.get_header_line(b"Content-Length").to_string(), "16");
    assert_eq!(body_of(&answer), "");

    let received = first(&server);
    assert_eq!(received.get_method().to_string(), "HEAD");
    assert!(!received.has_header(b"Content-Length"));
    assert!(!received.has_header(b"Transfer-Encoding"));
    assert_eq!(received.get_body().to_php_string().unwrap().to_string(), "");
}

#[test]
fn test_head_requests_preserve_zero_content_length() {
    let server = server_with(&[response(200)]);
    let headers = [("Content-Length", "0")];
    let request = new_request("HEAD", &server_url(&server), &headers, None);
    respond(&request, &PhpArray::new());
    assert_eq!(curl(CURLOPT_NOBODY), Some(Value::Bool(true)));
    let received = first(&server);
    assert_eq!(received.get_method().to_string(), "HEAD");
    assert_eq!(received.get_header_line(b"Content-Length").to_string(), "0");
    assert_eq!(received.get_body().to_php_string().unwrap().to_string(), "");
}

#[test]
fn test_uses_proxy() {
    let headers = [("Foo", "Bar"), ("Baz", "bam"), ("Content-Length", "2")];
    let server = server_with(&[new_response(200, &headers, "hi")]);
    let request = Request::new(b"GET", ORIGIN, &PhpArray::new(), None, b"1.0").unwrap();
    let answer = respond(&request, &proxy(&server_url(&server)));
    assert_eq!(answer.get_status_code(), 200);
    assert_eq!(answer.get_header_line(b"Foo").to_string(), "Bar");
    assert_eq!(answer.get_header_line(b"Content-Length").to_string(), "2");
    assert_eq!(body_of(&answer), "hi");
}

/// The request that the server got, sent with this `Proxy-Authorization`
/// by a `CurlHandler`.
#[track_caller]
fn receive_authorization(uri: Option<&str>, value: &str, user: Option<&str>) -> Request {
    let server = server_with(&[response(200)]);
    let own = server_url(&server);
    let request = new_request(
        "GET",
        uri.unwrap_or(&own),
        &[("Proxy-Authorization", value)],
        None,
    );
    let proxy_url = user.map_or_else(String::new, |user| {
        format!("http://{user}127.0.0.1:{}/", server.port())
    });
    with_curl(&request, &proxy(&proxy_url)).unwrap();
    first(&server)
}

#[test]
fn test_direct_curl_request_does_not_send_proxy_authorization_to_origin() {
    let received = receive_authorization(None, CREDENTIALS, None);
    assert!(!received.has_header(b"Proxy-Authorization"));
}

/// The test server stands in as the proxy.
#[test]
fn test_proxy_authorization_is_sent_to_plain_http_proxy_on_the_wire() {
    let received = receive_authorization(Some(ORIGIN), CREDENTIALS, Some(""));
    let line = received.get_header_line(b"Proxy-Authorization");
    assert_eq!(line.to_string(), CREDENTIALS);
}

#[test]
fn test_empty_proxy_authorization_suppresses_proxy_url_credentials_on_the_wire() {
    let received = receive_authorization(Some(ORIGIN), "", Some("username:password@"));
    assert!(received.has_header(b"Proxy-Authorization"));
    let line = received.get_header_line(b"Proxy-Authorization");
    assert_eq!(line.to_string(), "");
}

/// `['Proxy-Authorization' => 'Basic ...']`.
fn authorization() -> Value {
    Value::Array(strings(&[("Proxy-Authorization", CREDENTIALS)]))
}

/// The credentials are only in the headers for the proxy.
#[track_caller]
fn assert_separated() {
    let line = Value::from(format!("Proxy-Authorization: {CREDENTIALS}"));
    let has_line = |option| match curl(option) {
        Some(Value::Array(lines)) => lines.values().any(|value| *value == line),
        _ => false,
    };
    assert!(!has_line(CURLOPT_HTTPHEADER));
    assert!(has_line(CURLOPT_PROXYHEADER));
}

/// `new CurlHandler()` as an object, with a new `$_SERVER`.
fn curl_handler() -> Value {
    capture(Capture::default());
    let handler: Object = CurlHandler::new(&PhpArray::new()).unwrap();
    Value::Object(handler)
}

#[test]
fn test_client_default_proxy_authorization_header_is_not_sent_to_origin() {
    let test = "transfers::test_client_default_proxy_authorization_header_is_not_sent_to_origin";
    with_proxy_environment(test, &[], || {
        let server = server_with(&[response(200)]);
        let config = arr([("handler", curl_handler()), ("headers", authorization())]);
        let client = Client::new(config).unwrap();
        let uri = Value::from(server_url(&server));
        client.request(b"GET", &uri, proxy("")).unwrap();
        assert_separated();
        assert!(!first(&server).has_header(b"Proxy-Authorization"));
    });
}

#[test]
fn test_redirect_from_proxy_to_direct_route_does_not_disclose_proxy_authorization() {
    let test =
        "transfers::test_redirect_from_proxy_to_direct_route_does_not_disclose_proxy_authorization";
    with_proxy_environment(test, &[], || {
        let server = Server::start();
        let url = server_url(&server);
        let moved = new_response(301, &[("Location", &url)], "");
        server.enqueue(&[moved, response(200)]);

        let stack = HandlerStack::create(Some(curl_handler())).unwrap();
        let client = Client::new(arr([("handler", Value::Object(stack))])).unwrap();
        let mut options = proxy_array(&[("http", &url)], Some(list(&["127.0.0.1"])));
        options.insert("headers", authorization());
        client.request(b"GET", &ORIGIN.into(), options).unwrap();

        let received = server.received();
        assert_eq!(received.len(), 2);
        let line = received[0].get_header_line(b"Proxy-Authorization");
        assert_eq!(line.to_string(), CREDENTIALS);
        assert!(!received[1].has_header(b"Proxy-Authorization"));
        // Also the direct request has them set for a proxy only
        assert_separated();
        assert_eq!(
            curl(CURLOPT_HEADEROPT),
            Some(Value::Int(CURLHEADER_SEPARATE))
        );
    });
}

/// `stream_get_contents($stream)` from the start.
#[track_caller]
fn contents(sink: &Resource) -> String {
    assert!(rewind(sink).unwrap());
    let contents = stream_get_contents(sink, None, -1).unwrap().unwrap();
    contents.to_string()
}

#[test]
fn test_emits_debug_info_to_stream() {
    let debug = try_fopen(b"php://temp", b"r+").unwrap();
    let server = server_with(&[response(200)]);
    let request = new_request("HEAD", &server_url(&server), &[], None);
    respond(&request, &arr([("debug", Value::Resource(debug.clone()))]));
    let output = contents(&debug).replace('\r', "");
    assert!(output.contains("> HEAD / HTTP/1.1"), "{output}");
    assert!(output.contains("< HTTP/1.1 200"), "{output}");
}

#[test]
fn test_emits_progress_to_function() {
    let server = server_with(&[response(200)]);
    let calls = Calls::new();
    let request = new_request("HEAD", &server_url(&server), &[], None);
    respond(&request, &arr([("progress", calls.returning(Value::Null))]));
    assert!(calls.count() > 0);
    for arguments in calls.all() {
        assert_eq!(arguments.len(), 4);
    }
}

/// Sends a request with `Accept-Encoding` to a server with a compressed
/// response: what the server got, and the response.
#[track_caller]
fn decode(method: &str, accept: Option<&str>, options: &PhpArray) -> (Request, Response) {
    let server = decode_server();
    let headers = accept.map(|value| ("Accept-Encoding", value));
    let request = new_request(method, &server_url(&server), headers.as_slice(), None);
    let answer = respond(&request, options);
    (first(&server), answer)
}

fn decoding() -> PhpArray {
    arr([("decode_content", Value::Bool(true))])
}

/// `!$response->hasHeader('content-length')`, or it is this.
#[track_caller]
fn assert_length(response: &Response, expected: usize) {
    if response.has_header(b"content-length") {
        let line = response.get_header_line(b"content-length");
        assert_eq!(line.to_string(), expected.to_string());
    }
}

#[test]
fn test_decodes_gzipped_responses() {
    let (sent, answer) = decode("GET", None, &decoding());
    assert_eq!(body_of(&answer), "test");
    assert_eq!(curl(CURLOPT_ENCODING), Some(Value::from("")));
    assert!(!sent.has_header(b"Accept-Encoding"));
}

#[test]
fn test_reports_original_size_and_content_encoding_after_decoding() {
    let (_, answer) = decode("GET", None, &decoding());
    let line = |name: &str| answer.get_header_line(name.as_bytes()).to_string();
    assert_eq!(line("x-encoded-content-encoding"), "gzip");
    assert_eq!(
        line("x-encoded-content-length"),
        gzip("test").len().to_string()
    );
}

#[test]
fn test_decodes_gzipped_responses_with_header() {
    let (sent, answer) = decode("GET", Some("gzip"), &decoding());
    assert_eq!(curl(CURLOPT_ENCODING), Some(Value::from("gzip")));
    assert_eq!(sent.get_header_line(b"Accept-Encoding").to_string(), "gzip");
    assert_eq!(body_of(&answer), "test");
    assert!(!answer.has_header(b"content-encoding"));
    assert_length(&answer, 4);
}

#[test]
fn test_decodes_gzipped_responses_with_zero_header() {
    let (sent, answer) = decode("GET", Some("0"), &decoding());
    assert_eq!(curl(CURLOPT_ENCODING), Some(Value::from("0")));
    assert_eq!(sent.get_header_line(b"Accept-Encoding").to_string(), "0");
    assert_eq!(body_of(&answer), "test");
}

#[test]
fn test_decodes_gzipped_responses_with_header_for_head_request() {
    let (sent, answer) = decode("HEAD", Some("gzip"), &decoding());
    assert_eq!(curl(CURLOPT_ENCODING), Some(Value::from("gzip")));
    assert_eq!(sent.get_header_line(b"Accept-Encoding").to_string(), "gzip");
    // The encoded size
    assert_length(&answer, gzip("test").len());
}

#[test]
fn test_does_not_force_decode() {
    let options = arr([("decode_content", Value::Bool(false))]);
    let (sent, answer) = decode("GET", None, &options);
    assert!(!sent.has_header(b"Accept-Encoding"));
    assert_eq!(
        answer.get_body().to_php_string().unwrap().as_bytes(),
        gzip("test")
    );
}

#[test]
fn test_protocol_version() {
    let server = server_with(&[response(200)]);
    let uri = server_url(&server);
    let request = Request::new(b"GET", uri.as_str(), &PhpArray::new(), None, b"1.0").unwrap();
    respond(&request, &PhpArray::new());
    let expected = Some(Value::Int(CURL_HTTP_VERSION_1_0));
    assert_eq!(curl(CURLOPT_HTTP_VERSION), expected);
}

/// Saves a compressed response to `sink`.
#[track_caller]
fn save_to(sink: Value) {
    let mut options = decoding();
    options.insert("sink", sink);
    decode("GET", None, &options);
}

#[test]
fn test_saves_to_stream() {
    let sink = try_fopen(b"php://memory", b"r+").unwrap();
    save_to(Value::Resource(sink.clone()));
    assert_eq!(contents(&sink), "test");
}

#[test]
fn test_saves_to_guzzle_stream() {
    let sink = stream("");
    save_to(stream_to_value(sink.clone()));
    assert_eq!(sink.to_php_string().unwrap().to_string(), "test");
}

#[test]
fn test_saves_to_file_on_disk() {
    let file = TempFile::new();
    save_to(Value::from(file.path()));
    assert_eq!(file.read(), "test");
}

#[test]
fn test_does_not_add_multiple_content_length_headers() {
    let server = decode_server();
    let headers = [("Content-Length", "3")];
    let request = new_request("PUT", &server_url(&server), &headers, Some("foo".into()));
    respond(&request, &PhpArray::new());
    let sent = first(&server);
    assert_eq!(sent.get_header_line(b"Content-Length").to_string(), "3");
    assert!(!sent.has_header(b"Transfer-Encoding"));
    assert_eq!(sent.get_body().to_php_string().unwrap().to_string(), "foo");
}

#[test]
fn test_sends_post_with_no_body_or_default_content_type() {
    let server = server_with(&[response(200)]);
    let request = new_request("POST", &server_url(&server), &[], None);
    respond(&request, &PhpArray::new());
    let received = first(&server);
    assert_eq!(received.get_method().to_string(), "POST");
    assert!(!received.has_header(b"content-type"));
    assert_eq!(received.get_header_line(b"content-length").to_string(), "0");
}

#[test]
fn test_handles_100_continue() {
    let headers = [("Test", "Hello"), ("Content-Length", "4")];
    let server = server_with(&[new_response(200, &headers, "test")]);
    let headers = [("Expect", "100-Continue")];
    let request = new_request("PUT", &server_url(&server), &headers, Some("test".into()));
    let answer = respond(&request, &PhpArray::new());
    assert_eq!(answer.get_status_code(), 200);
    assert_eq!(answer.get_reason_phrase().to_string(), "OK");
    assert_eq!(answer.get_header_line(b"Test").to_string(), "Hello");
    assert_eq!(answer.get_header_line(b"Content-Length").to_string(), "4");
    assert_eq!(body_of(&answer), "test");
}

#[test]
fn test_body_eof_on_windows() {
    let body = "x".repeat(4097);
    let server = server_with(&[new_response(200, &[("Content-Length", "4097")], &body)]);
    let answer = respond(&get(&server_url(&server)), &PhpArray::new());
    let body = answer.get_body();
    let mut length = 0;
    while !body.eof() {
        length += body.read(4096).unwrap().as_bytes().len();
    }
    assert_eq!(length, 4097);
}

#[test]
fn test_handles_garbage_http_server_gracefully() {
    let server = Server::start();
    let request = get(&format!("{}guzzle-server/garbage", server_url(&server)));
    let result = with_curl_multi(&request, &PhpArray::new());
    let message = "cURL error 1: Received HTTP/0.9 when not allowed";
    expect_thrown(result, REQUEST_EXCEPTION, message);
}

#[test]
fn test_handles_invalid_status_code_gracefully() {
    let server = Server::start();
    let request = get(&format!("{}guzzle-server/bad-status", server_url(&server)));
    let result = with_curl_multi(&request, &PhpArray::new());
    let message = "An error was encountered while creating the response";
    let thrown = expect_thrown(result, REQUEST_EXCEPTION, message);
    let class = "GuzzleHttp\\Exception\\ResponseException";
    assert!(!exception::instance_of(&thrown, class));
    assert!(previous_class(&thrown).is_some());
}
