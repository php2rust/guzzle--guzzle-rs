//! Upstream: guzzlehttp/guzzle tests/AuthMiddlewareTest.php

use std::sync::{Arc, Mutex};
use std::{fs, slice};

use guzzle_promises::create::promise_for;
use guzzle_promises::exception::Throws;
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::no_seek_stream::NoSeekStream;
use guzzle_psr7::utils::{StreamSource, stream_for, stream_to_value, try_fopen};
use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::value::stream::Resource;
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Thrown, Value};
use php2rs_guzzle_guzzle::auth_middleware::{AuthMiddleware, digest_cache_key};
use php2rs_guzzle_guzzle::cookie::CookieJar;
use php2rs_guzzle_guzzle::exception::{
    CONNECT_EXCEPTION, INVALID_ARGUMENT_EXCEPTION, NetworkClass, RESPONSE_EXCEPTION,
    RESPONSE_TIMEOUT_EXCEPTION, ResponseClass, TransferException,
};
use php2rs_guzzle_guzzle::handler::MockHandler;
use php2rs_guzzle_guzzle::php::{as_request, as_response, callable, response_value, to_thrown};
use php2rs_guzzle_guzzle::{Client, HandlerStack, middleware};
use psr_http_message::{
    MessageInterface, RequestInterface, ResponseInterface, Stream as PsrStream, Whence,
};
use rstest::rstest;
use symfony_deprecation_contracts::collect;

use crate::factories::{FnFactory, SpyFactory};
use crate::foreign_uri::ForeignUri;
use crate::support::{
    Calls, TempFile, arr, expect_thrown, get, header_line, list, mock, new_request, new_response,
    res, res_with, same_object, stack_of, status, strings, throwable, thrown_message,
    transfer_exception,
};

const URI: &str = "http://example.com";
/// The challenge of most tests.
const CHALLENGE: &str = r#"Digest realm="test", nonce="abc", qop="auth""#;
const REWIND_MESSAGE: &str =
    "Digest authentication failed because the request body could not be rewound";

fn string_stream(body: &str) -> PsrStream {
    stream_for(body.into(), &PhpArray::new()).unwrap()
}

/// `new Response(401, ['WWW-Authenticate' => $challenge])`.
fn challenge(challenge: &str) -> Value {
    res_with(401, &[("WWW-Authenticate", challenge)], "")
}

/// `new Response(401, ['WWW-Authenticate' => ...], 'challenge')`.
fn challenge_with_body() -> Value {
    res_with(401, &[("WWW-Authenticate", CHALLENGE)], "challenge")
}

fn ok() -> Value {
    res_with(200, &[], "ok")
}

/// `handlerWithAuth($mock, $cnonceGenerator)`.
fn handler_with_auth(mock: Arc<MockHandler>, cnonce: Option<Value>) -> Value {
    let cnonce = cnonce.unwrap_or_else(|| callable(|_| Ok(Value::from("0a4f113b"))));
    let auth = callable(move |arguments| {
        let handler = arguments[0].clone();
        let cnonce = Some(cnonce.clone());
        Ok(Value::new_object(AuthMiddleware::new(
            handler, cnonce, true,
        )))
    });
    Value::Object(stack_of(Value::Object(mock), &[auth]))
}

/// A client with only the auth middleware, and its mock handler.
fn auth_client(queue: &[Value]) -> (Client, Arc<MockHandler>) {
    let mock = mock(queue);
    let handler = handler_with_auth(Arc::clone(&mock), None);
    (Client::new(arr([("handler", handler)])).unwrap(), mock)
}

/// A client with the default middleware, and its mock handler.
fn default_client(queue: &[Value]) -> (Client, Arc<MockHandler>) {
    let mock = mock(queue);
    let stack = HandlerStack::create(Some(Value::Object(Arc::clone(&mock) as _))).unwrap();
    let client = Client::new(arr([("handler", Value::Object(stack))])).unwrap();
    (client, mock)
}

/// `['auth' => ['a', 'b', 'digest']]` with the others added.
fn digest<const N: usize>(others: [(&str, Value); N]) -> PhpArray {
    let mut options = arr(others);
    options.insert("auth", list(&["a", "b", "digest"]));
    options
}

fn request(client: &Client, method: &str, uri: &str, options: PhpArray) -> Throws<Value> {
    client.request(method.as_bytes(), &Value::from(uri), options)
}

/// `$client->get($uri, ['auth' => ['a', 'b', 'digest']])`: the status.
#[track_caller]
fn get_status(client: &Client, uri: &str) -> i64 {
    status(&request(client, "GET", uri, digest([])).unwrap())
}

/// `$client->post('http://example.com', [...])` with the body `payload`.
fn post_payload(client: &Client) -> Throws<Value> {
    request(
        client,
        "POST",
        URI,
        digest([("body", Value::from("payload"))]),
    )
}

/// `new Request('POST', 'http://example.com', [], $body)`.
fn post_request(body: PsrStream) -> Request {
    new_request("POST", URI, &[], Some(StreamSource::Stream(body)))
}

/// `$record($response)`: a queue entry that records the request and the
/// options, then returns the response.
fn record(calls: &Calls, response: Value) -> Value {
    calls.returning(response)
}

/// A queue entry that also reads the body of the request, and records it
/// as a third argument.
fn record_body(calls: &Calls, response: Value) -> Value {
    let calls = calls.clone();
    callable(move |arguments| {
        let body = as_request(&arguments[0]).unwrap().get_body();
        let body = Value::String(body.get_contents().unwrap());
        calls.record(&[arguments[0].clone(), arguments[1].clone(), body]);
        Ok(response.clone())
    })
}

/// The bodies that the entries of `record_body()` read.
#[track_caller]
fn assert_bodies(calls: &Calls, expected: &[&str]) {
    let bodies: Vec<Value> = calls.all().iter().map(|call| call[2].clone()).collect();
    let expected: Vec<Value> = expected.iter().map(|body| Value::from(*body)).collect();
    assert_eq!(bodies, expected);
}

/// `$requests[$call]->getHeaderLine($name)`.
#[track_caller]
fn header(calls: &Calls, call: usize, name: &str) -> String {
    header_line(&calls.argument(call, 0), name)
}

#[track_caller]
fn has_header(calls: &Calls, call: usize, name: &str) -> bool {
    as_request(&calls.argument(call, 0))
        .unwrap()
        .has_header(name.as_bytes())
}

#[track_caller]
fn assert_unauthorized(calls: &Calls, call: usize) {
    assert!(!has_header(calls, call, "Authorization"));
}

/// The `Authorization` header of the request has this text.
#[track_caller]
fn assert_authorization(calls: &Calls, call: usize, text: &str) {
    let header = header(calls, call, "Authorization");
    assert!(header.contains(text), "{text}: {header}");
}

#[rstest]
#[case::implicit(&["a", "b"], "Basic YTpi")]
#[case::explicit(&["a", "b", "basic"], "Basic YTpi")]
#[case::mixed_case(&["a", "b", "BaSiC"], "Basic YTpi")]
#[case::null_type(&["a", "b", "null"], "Basic YTpi")]
#[case::password_colon(&["user", "pass:word"], "Basic dXNlcjpwYXNzOndvcmQ=")]
#[case::empty_components(&["", ""], "Basic Og==")]
#[case::username_space(&["a b", "c"], "Basic YSBiOmM=")]
#[case::non_ascii_password(&["user", "£"], "Basic dXNlcjrCow==")]
fn test_applies_basic_auth(#[case] auth: &[&str], #[case] expected: &str) {
    let auth = PhpArray::list(auth.iter().map(|value| match *value {
        "null" => Value::Null,
        value => Value::from(value),
    }));
    let (client, mock) = default_client(&[res(200)]);
    request(&client, "GET", URI, arr([("auth", Value::Array(auth))])).unwrap();
    let last_request = mock.get_last_request().unwrap();
    assert_eq!(header_line(&last_request, "Authorization"), expected);
    assert!(!mock.get_last_options().contains_key(&Key::from("auth")));
}

const CONTROL_MESSAGE: &str =
    "Basic authentication credentials must not contain ASCII control characters";

#[rstest]
#[case::username_colon(
    "bad:user",
    "password",
    "Basic authentication username must not contain a colon"
)]
#[case::username_nul("bad\0user", "password", CONTROL_MESSAGE)]
#[case::password_unit_separator("user", "bad\x1Fpassword", CONTROL_MESSAGE)]
#[case::password_delete("user", "bad\x7Fpassword", CONTROL_MESSAGE)]
fn test_rejects_invalid_basic_auth(
    #[case] username: &str,
    #[case] password: &str,
    #[case] message: &str,
) {
    let (client, _) = default_client(&[res(200)]);
    let options = arr([("auth", list(&[username, password]))]);
    let result = request(&client, "GET", URI, options);
    expect_thrown(result, INVALID_ARGUMENT_EXCEPTION, message);
}

#[test]
fn test_basic_auth_replaces_existing_authorization_header() {
    let (client, mock) = default_client(&[res(200)]);
    let headers = strings(&[("authorization", "Bearer token")]);
    let options = arr([
        ("auth", list(&["a", "b"])),
        ("headers", Value::Array(headers)),
    ]);
    request(&client, "GET", URI, options).unwrap();
    let last_request = mock.get_last_request().unwrap();
    assert_eq!(header_line(&last_request, "Authorization"), "Basic YTpi");
}

#[test]
fn test_custom_auth_string_passes_through() {
    let (client, mock) = default_client(&[res(200)]);
    request(&client, "GET", URI, arr([("auth", Value::from("custom"))])).unwrap();
    let last_request = mock.get_last_request().unwrap();
    assert!(
        !as_request(&last_request)
            .unwrap()
            .has_header(b"Authorization")
    );
    assert_eq!(
        mock.get_last_options().get(&Key::from("auth")),
        Some(&Value::from("custom"))
    );
}

#[test]
fn test_handles_digest_challenge() {
    let calls = Calls::new();
    let header = r#"Digest realm="testrealm@host.com", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093", qop="auth""#;
    let (client, _) = auth_client(&[record(&calls, challenge(header)), record(&calls, res(200))]);
    let options = arr([("auth", list(&["Mufasa", "Circle Of Life", "digest"]))]);
    let uri = "http://example.com/dir/index.html";
    let response = request(&client, "GET", uri, options).unwrap();
    assert_eq!(status(&response), 200);
    assert_eq!(calls.count(), 2);
    assert_unauthorized(&calls, 0);
    assert_authorization(&calls, 1, "Digest ");
    assert_authorization(&calls, 1, r#"response="6629fae49393a05397450978507c4ef1""#);
}

/// The challenge is the response: the request is not sent again.
#[track_caller]
fn assert_no_retry(header: &str, user: &str, cnonce: &'static str) {
    let mock = mock(&[challenge(header), res(200)]);
    let cnonce = callable(move |_| Ok(Value::from(cnonce)));
    let handler = handler_with_auth(Arc::clone(&mock), Some(cnonce));
    let client = Client::new(arr([("handler", handler)])).unwrap();
    let options = arr([
        ("auth", list(&[user, "b", "digest"])),
        ("http_errors", Value::Bool(false)),
    ]);
    let response = request(&client, "GET", URI, options).unwrap();
    assert_eq!(status(&response), 401);
    assert_eq!(mock.count(), 1);
}

#[test]
fn test_digest_auth_int_only_challenge_does_not_retry() {
    let header = r#"Digest realm="test", nonce="abc", qop="auth-int""#;
    assert_no_retry(header, "a", "0a4f113b");
}

#[test]
fn test_digest_unsafe_username_returns_challenge_without_retry() {
    assert_no_retry(CHALLENGE, "bad\x01user", "0a4f113b");
}

#[test]
fn test_digest_unsafe_cnonce_returns_challenge_without_retry() {
    assert_no_retry(CHALLENGE, "a", "bad\x7Fcnonce");
}

const NONCE_ONE: &str = r#"Digest realm="test", nonce="one", qop="auth""#;
const NONCE_TWO_STALE: &str = r#"Digest realm="test", nonce="two", qop="auth", stale=true"#;

#[test]
fn test_digest_stale_challenge_retries_once_more() {
    let calls = Calls::new();
    let mock = mock(&[
        record(&calls, challenge(NONCE_ONE)),
        record(&calls, challenge(NONCE_TWO_STALE)),
        record(&calls, res(200)),
    ]);
    let cnonces = Mutex::new(vec!["second", "first"]);
    let cnonce = callable(move |_| Ok(Value::from(cnonces.lock().unwrap().pop().unwrap_or(""))));
    let handler = handler_with_auth(mock, Some(cnonce));
    let client = Client::new(arr([("handler", handler)])).unwrap();
    assert_eq!(get_status(&client, URI), 200);
    assert_eq!(calls.count(), 3);
    assert_authorization(&calls, 1, r#"nonce="one""#);
    assert_authorization(&calls, 2, r#"nonce="two""#);
}

/// Sends `payload` with these headers to a server that challenges it.
#[track_caller]
fn probe(headers: &[(&str, &str)]) -> Calls {
    let calls = Calls::new();
    let (client, _) = auth_client(&[
        record_body(&calls, challenge(CHALLENGE)),
        record_body(&calls, res(200)),
    ]);
    let options = digest([
        ("body", Value::from("payload")),
        ("headers", Value::Array(strings(headers))),
    ]);
    let response = request(&client, "POST", URI, options).unwrap();
    assert_eq!(status(&response), 200);
    assert_bodies(&calls, &["", "payload"]);
    assert_eq!(header(&calls, 0, "Content-Length"), "0");
    calls
}

#[test]
fn test_digest_probe_omits_request_body_and_entity_headers() {
    let calls = probe(&[
        ("Content-Type", "application/json"),
        ("Expect", "100-Continue"),
        ("Transfer-Encoding", "chunked"),
    ]);
    assert!(!has_header(&calls, 0, "Expect"));
    assert!(!has_header(&calls, 0, "Transfer-Encoding"));
    assert_eq!(header(&calls, 0, "Content-Type"), "application/json");
    assert_eq!(header(&calls, 1, "Expect"), "100-Continue");
    assert_eq!(header(&calls, 1, "Transfer-Encoding"), "chunked");
    assert_eq!(header(&calls, 1, "Content-Type"), "application/json");
}

#[test]
fn test_digest_probe_strips_payload_descriptor_headers() {
    let descriptors = [
        ("Content-Encoding", "identity"),
        ("Trailer", "Expires"),
        ("Content-Range", "bytes 0-6/7"),
        ("Content-MD5", "ss+MO0G7pQE0Dqcshfs8Zw=="),
        ("Digest", "md5=ss+MO0G7pQE0Dqcshfs8Zw=="),
        ("Content-Digest", "md5=:ss+MO0G7pQE0Dqcshfs8Zw==:"),
        ("Repr-Digest", "md5=:ss+MO0G7pQE0Dqcshfs8Zw==:"),
    ];
    let calls = probe(&[&[("Content-Length", "7")], &descriptors[..]].concat());
    for (name, _) in descriptors {
        assert!(!has_header(&calls, 0, name), "{name}");
        assert!(has_header(&calls, 1, name), "{name}");
    }
    assert_eq!(header(&calls, 1, "Content-Length"), "7");
}

/// Sends a request with this body to a server that challenges it: the
/// probe has no body, the retry has `payload`.
#[track_caller]
fn assert_payload_sent(create: fn(&[Value]) -> (Client, Arc<MockHandler>), request: &Request) {
    let calls = Calls::new();
    let (client, _) = create(&[
        record_body(&calls, challenge(CHALLENGE)),
        record_body(&calls, res(200)),
    ]);
    let response = client.send(request, digest([])).unwrap();
    assert_eq!(status(&response), 200);
    assert_bodies(&calls, &["", "payload"]);
}

#[test]
fn test_digest_with_non_seekable_request_body_succeeds() {
    let body = NoSeekStream::new(string_stream("payload"));
    assert_payload_sent(auth_client, &post_request(body));
}

#[test]
fn test_digest_with_non_tellable_request_body_succeeds() {
    let methods = FnMethods::new().tell(|| Err(Thrown::new("RuntimeException", "cannot tell", 0)));
    let body = FnStream::decorate(&string_stream("payload"), methods);
    assert_payload_sent(default_client, &post_request(NoSeekStream::new(body)));
}

#[test]
fn test_digest_probe_rewinds_pre_positioned_seekable_body() {
    let body = string_stream("payload");
    body.seek(3, Whence::Set).unwrap();
    assert_payload_sent(auth_client, &post_request(body));
}

#[test]
fn test_digest_probe_strips_body_when_size_cannot_be_determined() {
    let methods = FnMethods::new()
        .get_size(|| Err(Thrown::new("RuntimeException", "cannot size", 0)))
        .tell(|| Err(Thrown::new("RuntimeException", "cannot tell", 0)));
    let body = FnStream::decorate(&string_stream("payload"), methods);
    assert_payload_sent(auth_client, &post_request(NoSeekStream::new(body)));
}

#[test]
fn test_digest_stale_retry_rewinds_and_resends_seekable_body() {
    let calls = Calls::new();
    let (client, _) = auth_client(&[
        record_body(&calls, challenge(NONCE_ONE)),
        record_body(&calls, challenge(NONCE_TWO_STALE)),
        record_body(&calls, res(200)),
    ]);
    assert_eq!(status(&post_payload(&client).unwrap()), 200);
    assert_bodies(&calls, &["", "payload", "payload"]);
}

#[rstest]
#[case::status_200_without_challenge(new_response(200, &[], "ok"))]
#[case::status_304_not_modified(new_response(304, &[], ""))]
#[case::status_302_without_location(new_response(302, &[], ""))]
#[case::status_300_with_location(new_response(300, &[("Location", "http://example.com/next")], ""))]
#[case::status_500_server_error(new_response(500, &[], "boom"))]
fn test_digest_unchallenged_body_withheld_probe_rejects(#[case] probe_response: Response) {
    let expected = probe_response.get_status_code();
    let (client, _) = auth_client(&[response_value(probe_response)]);
    let e = expect_thrown(post_payload(&client), RESPONSE_EXCEPTION, "");
    assert_response(&e, expected, None);
}

/// The status and the body of the response of the exception.
#[track_caller]
fn assert_response(e: &Value, status: i64, body: Option<&str>) {
    let response = transfer_exception(e).get_response().unwrap();
    assert_eq!(response.get_status_code(), status);
    if let Some(body) = body {
        assert_eq!(
            response.get_body().to_php_string().unwrap().to_string(),
            body
        );
    }
}

#[test]
fn test_digest_unchallenged_body_withheld_probe_rejects_after_restoring_sink() {
    let sink = TempFile::new();
    let (client, _) = auth_client(&[res_with(200, &[], "probe")]);
    let options = digest([
        ("body", Value::from("payload")),
        ("sink", Value::from(sink.path())),
    ]);
    let result = request(&client, "POST", URI, options);
    let e = expect_thrown(result, RESPONSE_EXCEPTION, "");
    assert_eq!(sink.read(), "probe");
    assert_response(&e, 200, Some("probe"));
}

#[test]
fn test_digest_unchallenged_probe_without_body_returns_response() {
    let (client, _) = auth_client(&[ok()]);
    let response = request(&client, "GET", URI, digest([])).unwrap();
    assert_eq!(status(&response), 200);
    assert_body(&response, "ok");
}

/// `(string) $response->getBody()`.
#[track_caller]
fn assert_body(response: &Value, body: &str) {
    let response = as_response(response).unwrap();
    assert_eq!(
        response.get_body().to_php_string().unwrap().to_string(),
        body
    );
}

#[test]
fn test_digest407_proxy_challenge_passes_through() {
    let header = r#"Digest realm="proxy", nonce="abc", qop="auth""#;
    let (client, _) = auth_client(&[res_with(407, &[("Proxy-Authenticate", header)], "")]);
    assert_eq!(status(&post_payload(&client).unwrap()), 407);
}

#[test]
fn test_digest_redirect_like_probe_response_passes_through() {
    let location = [("Location", "http://example.com/next")];
    let (client, _) = auth_client(&[res_with(302, &location, "")]);
    assert_eq!(status(&post_payload(&client).unwrap()), 302);
}

#[test]
fn test_digest_probe_connect_exception_passes_through() {
    let e = TransferException::network(NetworkClass::Connect, "connection failed", get(URI), None)
        .into_value();
    let (client, _) = auth_client(slice::from_ref(&e));
    let result = request(&client, "GET", URI, digest([]));
    let actual = expect_thrown(result, CONNECT_EXCEPTION, "");
    assert!(same_object(&e, Some(&actual)));
}

#[test]
fn test_digest_probe_omits_body_through_default_stack() {
    let calls = Calls::new();
    let (client, _) = default_client(&[
        record_body(&calls, challenge(CHALLENGE)),
        record_body(&calls, res(200)),
    ]);
    assert_eq!(status(&post_payload(&client).unwrap()), 200);
    assert_bodies(&calls, &["", "payload"]);
    assert_eq!(header(&calls, 0, "Content-Length"), "0");
    assert_eq!(header(&calls, 1, "Content-Length"), "7");
}

#[test]
fn test_digest_handshake_repeats_after_body_preserving_redirect() {
    let calls = Calls::new();
    let location = [("Location", "http://example.com/next")];
    let (client, _) = default_client(&[
        record_body(&calls, challenge(CHALLENGE)),
        record_body(&calls, res_with(307, &location, "")),
        record_body(&calls, challenge(CHALLENGE)),
        record_body(&calls, res(200)),
    ]);
    assert_eq!(status(&post_payload(&client).unwrap()), 200);
    assert_bodies(&calls, &["", "payload", "", "payload"]);
}

/// The probe is redirected with this status, the request to the new
/// location is challenged.
#[track_caller]
fn assert_probe_redirected(status_code: i64, methods: &[&str], bodies: &[&str]) {
    let calls = Calls::new();
    let location = [("Location", "http://example.com/next")];
    let (client, _) = default_client(&[
        record_body(&calls, res_with(status_code, &location, "")),
        record_body(&calls, challenge(CHALLENGE)),
        record_body(&calls, res(200)),
    ]);
    let options = digest([("body", Value::from("payload"))]);
    let response = request(&client, "POST", "http://example.com/start", options).unwrap();
    assert_eq!(status(&response), 200);
    let sent: Vec<(String, String)> = calls
        .all()
        .iter()
        .map(|call| {
            let request = as_request(&call[0]).unwrap();
            let path = request.get_uri().get_path().to_string();
            (request.get_method().to_string(), path)
        })
        .collect();
    let expected: Vec<(String, String)> = methods
        .iter()
        .zip(["/start", "/next", "/next"])
        .map(|(method, path)| ((*method).to_owned(), path.to_owned()))
        .collect();
    assert_eq!(sent, expected);
    assert_bodies(&calls, bodies);
    assert_eq!(header(&calls, 0, "Authorization"), "");
    assert_eq!(header(&calls, 1, "Authorization"), "");
    assert!(header(&calls, 2, "Authorization").starts_with("Digest "));
}

#[rstest]
#[case::status_307(307)]
#[case::status_308(308)]
fn test_digest_handshake_runs_after_body_withheld_probe_redirect(#[case] status_code: i64) {
    assert_probe_redirected(status_code, &["POST", "POST", "POST"], &["", "", "payload"]);
}

#[rstest]
#[case::status_301(301)]
#[case::status_302(302)]
#[case::status_303(303)]
fn test_digest_handshake_runs_after_method_rewriting_probe_redirect(#[case] status_code: i64) {
    assert_probe_redirected(status_code, &["POST", "GET", "GET"], &["", "", ""]);
}

#[test]
fn test_digest_get_with_body_probes_bodyless() {
    let body = Some(StreamSource::Stream(string_stream("payload")));
    assert_payload_sent(auth_client, &new_request("GET", URI, &[], body));
}

#[test]
fn test_digest_zero_size_non_tellable_request_body_succeeds() {
    let calls = Calls::new();
    let methods = FnMethods::new().tell(|| Err(Thrown::new("RuntimeException", "cannot tell", 0)));
    let body = FnStream::decorate(&string_stream(""), methods);
    let (client, _) = auth_client(&[
        record(&calls, challenge(CHALLENGE)),
        record(&calls, res(200)),
    ]);
    let response = client.send(&post_request(body), digest([])).unwrap();
    assert_eq!(status(&response), 200);
    assert_eq!(calls.count(), 2);
    assert!(header(&calls, 1, "Authorization").starts_with("Digest "));
}

/// A body at its end whose `rewind()` throws `$previous`.
fn unrewindable(previous: &Value) -> PsrStream {
    let thrown = to_thrown(previous);
    let methods = FnMethods::new()
        .tell(|| Ok(4))
        .rewind(move || Err(thrown.clone()));
    FnStream::decorate(&string_stream("data"), methods)
}

/// The exception of a body that cannot be rewound.
#[track_caller]
fn assert_rewind_failure(result: Throws<Value>, previous: &Value) -> Value {
    let e = expect_thrown(result, RESPONSE_EXCEPTION, "");
    assert_eq!(thrown_message(&e), REWIND_MESSAGE);
    assert!(same_object(previous, transfer_exception(&e).get_previous()));
    e
}

#[test]
fn test_digest_stale_retry_still_fails_when_consumed_body_cannot_rewind() {
    let calls = Calls::new();
    let previous = throwable("RuntimeException", "cannot rewind");
    let thrown = to_thrown(&previous);
    let methods = FnMethods::new()
        .is_seekable(|| Ok(false))
        .rewind(move || Err(thrown.clone()));
    let body = FnStream::decorate(&string_stream("payload"), methods);
    let (client, _) = auth_client(&[
        challenge(NONCE_ONE),
        record_body(&calls, challenge(NONCE_TWO_STALE)),
    ]);
    assert_rewind_failure(client.send(&post_request(body), digest([])), &previous);
    assert_bodies(&calls, &["payload"]);
}

#[test]
fn test_digest_body_rewind_failure_rejects() {
    let (client, _) = auth_client(&[challenge(CHALLENGE)]);
    let previous = throwable("RuntimeException", "cannot rewind");
    let request = post_request(unrewindable(&previous));
    assert_rewind_failure(client.send(&request, digest([])), &previous);
}

#[test]
fn test_digest_body_rewind_failure_restores_original_sink() {
    let sink = TempFile::new();
    let (client, _) = auth_client(&[challenge_with_body()]);
    let previous = throwable("RuntimeException", "cannot rewind");
    let request = post_request(unrewindable(&previous));
    let options = digest([("sink", Value::from(sink.path()))]);
    let e = assert_rewind_failure(client.send(&request, options), &previous);
    assert_eq!(sink.read(), "challenge");
    assert_response(&e, 401, Some("challenge"));
}

#[test]
fn test_digest_body_rewind_error_propagates() {
    let sink = TempFile::new();
    let (client, _) = auth_client(&[challenge_with_body()]);
    let previous = throwable("Error", "cannot rewind");
    let request = post_request(unrewindable(&previous));
    let options = digest([("sink", Value::from(sink.path()))]);
    let e = expect_thrown(client.send(&request, options), "Error", "");
    assert!(same_object(&previous, Some(&e)));
}

#[test]
fn test_digest_does_not_write_challenge_body_to_user_sink() {
    let sink = TempFile::new();
    let (client, _) = auth_client(&[challenge_with_body(), ok()]);
    let options = digest([("sink", Value::from(sink.path()))]);
    request(&client, "GET", URI, options).unwrap();
    assert_eq!(sink.read(), "ok");
}

#[test]
fn test_digest_preemptive_rejection_does_not_write_challenge_body_to_user_sink() {
    let sink = string_stream("");
    let two = r#"Digest realm="test", nonce="two", qop="auth""#;
    let (client, _) = auth_client(&[
        challenge(NONCE_ONE),
        res(200),
        res_with(401, &[("WWW-Authenticate", two)], "challenge"),
        ok(),
    ]);
    get_status(&client, URI);
    let options = digest([("sink", stream_to_value(Arc::clone(&sink)))]);
    request(&client, "GET", URI, options).unwrap();
    assert_eq!(sink.to_php_string().unwrap().as_bytes(), b"ok");
}

#[test]
fn test_digest_writes_sink_once_when_handler_forwards_to_client_with_digest_auth() {
    let sink = string_stream("");
    let mock = mock(&[challenge_with_body(), ok()]);
    let inner = digest([("handler", handler_with_auth(mock, None))]);
    let inner = Client::new(inner).unwrap();
    let handler = callable(move |arguments| {
        let Value::Array(options) = &arguments[1] else {
            unreachable!("the options are an array");
        };
        let mut options = options.clone();
        options.remove(&Key::from("handler"));
        let promise = inner.send_async(as_request(&arguments[0]).unwrap(), options)?;
        Ok(promise.to_value())
    });
    let stack = stack_of(handler, &[middleware::auth(true)]);
    let client = Client::new(arr([("handler", Value::Object(stack))])).unwrap();
    let options = digest([("sink", stream_to_value(Arc::clone(&sink)))]);
    request(&client, "GET", URI, options).unwrap();
    assert_eq!(sink.to_php_string().unwrap().as_bytes(), b"ok");
}

fn php_temp() -> Resource {
    try_fopen(b"php://temp", b"w+").unwrap()
}

/// `\rewind($sink); \stream_get_contents($sink)`.
#[track_caller]
fn assert_sink(sink: &Resource, contents: &str) {
    let source = StreamSource::Value(Value::Resource(sink.clone()));
    let stream = stream_for(source, &PhpArray::new()).unwrap();
    assert_eq!(stream.to_php_string().unwrap().to_string(), contents);
    stream.detach();
}

#[test]
fn test_digest_restored_resource_sink_detaches_on_close() {
    let sink = php_temp();
    let (client, _) = auth_client(&[challenge_with_body(), ok()]);
    let options = digest([("sink", Value::Resource(sink.clone()))]);
    let response = request(&client, "GET", URI, options).unwrap();
    assert_body(&response, "ok");
    as_response(&response).unwrap().get_body().close().unwrap();
    // assertIsResource($sink): it is still open.
    assert_sink(&sink, "ok");
}

#[test]
fn test_digest_challenge_body_does_not_reach_sink_when_stream_requested() {
    let sink = php_temp();
    let (client, _) = auth_client(&[challenge_with_body(), ok()]);
    let options = digest([
        ("sink", Value::Resource(sink.clone())),
        ("stream", Value::Bool(true)),
    ]);
    let response = request(&client, "GET", URI, options).unwrap();
    assert_body(&response, "ok");
    assert_sink(&sink, "ok");
}

#[test]
fn test_digest_challenge_body_does_not_reach_stream_sink_when_stream_requested() {
    let sink = string_stream("");
    let (client, _) = auth_client(&[challenge_with_body(), ok()]);
    let options = digest([
        ("sink", stream_to_value(Arc::clone(&sink))),
        ("stream", Value::Bool(true)),
    ]);
    let response = request(&client, "GET", URI, options).unwrap();
    assert_body(&response, "ok");
    sink.rewind().unwrap();
    assert_eq!(sink.get_contents().unwrap().as_bytes(), b"ok");
}

#[test]
fn test_digest_restore_drains_streamed_body_into_sink_when_handler_honors_stream() {
    let sink = php_temp();
    let body = StreamSource::Stream(NoSeekStream::new(string_stream("ok")));
    let live = Response::new(200, &PhpArray::new(), Some(body), b"1.1", None).unwrap();
    let responses = Mutex::new(vec![response_value(live), challenge_with_body()]);
    let handler = callable(move |_| {
        let response = responses.lock().unwrap().pop().unwrap();
        Ok(promise_for(response).to_value())
    });
    let stack = stack_of(handler, &[middleware::auth(true)]);
    let client = Client::new(arr([("handler", Value::Object(stack))])).unwrap();
    let options = digest([
        ("sink", Value::Resource(sink.clone())),
        ("stream", Value::Bool(true)),
    ]);
    let response = request(&client, "GET", URI, options).unwrap();
    assert_body(&response, "ok");
    assert_sink(&sink, "ok");
}

#[test]
fn test_digest_retries_do_not_reapply_delay() {
    let calls = Calls::new();
    let (client, _) = auth_client(&[
        record(&calls, challenge(NONCE_ONE)),
        record(&calls, challenge(NONCE_TWO_STALE)),
        record(&calls, res(200)),
    ]);
    let options = digest([("delay", Value::Int(1))]);
    let response = request(&client, "GET", URI, options).unwrap();
    assert_eq!(status(&response), 200);
    assert_eq!(calls.count(), 3);
    let delays: Vec<Option<Value>> = calls
        .all()
        .iter()
        .map(|call| match &call[1] {
            Value::Array(options) => options.get(&Key::from("delay")).cloned(),
            _ => None,
        })
        .collect();
    assert_eq!(delays, [Some(Value::Int(1)), None, None]);
}

#[test]
fn test_digest_sink_restore_failure_rejects_with_response_exception() {
    let directory = TempFile::new();
    let sink = format!("{}-missing/error.txt", directory.path());
    let (client, _) = auth_client(&[challenge(CHALLENGE), ok()]);
    let options = digest([("sink", Value::from(sink))]);
    let result = request(&client, "GET", URI, options);
    let e = expect_thrown(result, RESPONSE_EXCEPTION, "");
    assert_response(&e, 200, None);
}

#[test]
fn test_digest_sink_restore_error_propagates() {
    let previous = throwable("Error", "sink bug");
    let thrown = to_thrown(&previous);
    let methods = FnMethods::new().write(move |_| Err(thrown.clone()));
    let sink = FnStream::decorate(&string_stream(""), methods);
    let (client, _) = auth_client(&[ok()]);
    let options = digest([("sink", stream_to_value(sink))]);
    let e = expect_thrown(request(&client, "GET", URI, options), "Error", "");
    assert!(same_object(&previous, Some(&e)));
}

/// A queue entry that returns a `ResponseException` for the request.
fn response_failed() -> Value {
    callable(|arguments| {
        let e = TransferException::response(
            ResponseClass::Response,
            "response failed",
            as_request(&arguments[0]).unwrap().clone(),
            new_response(500, &[], "failed"),
            None,
        );
        Ok(e.into_value())
    })
}

/// The last response of the queue fails: the sink has its body.
#[track_caller]
fn assert_sink_restored(queue: &[Value]) -> Value {
    let sink = TempFile::new();
    let (client, _) = auth_client(queue);
    let options = digest([("sink", Value::from(sink.path()))]);
    let result = request(&client, "GET", URI, options);
    let e = expect_thrown(result, RESPONSE_EXCEPTION, "");
    assert_eq!(thrown_message(&e), "response failed");
    assert_eq!(sink.read(), "failed");
    assert_response(&e, 500, Some("failed"));
    e
}

#[test]
fn test_digest_restores_original_sink_on_response_exception() {
    assert_sink_restored(&[response_failed()]);
}

#[test]
fn test_digest_restores_original_sink_on_response_timeout_exception() {
    let sink = TempFile::new();
    let previous = throwable("RuntimeException", "timeout cause");
    let cause = previous.clone();
    let entry = callable(move |arguments| {
        let e = TransferException::response(
            ResponseClass::ResponseTimeout,
            "response timed out",
            as_request(&arguments[0]).unwrap().clone(),
            new_response(200, &[], "partial"),
            Some(cause.clone()),
        );
        Ok(e.into_value())
    });
    let (client, _) = auth_client(&[entry]);
    let options = digest([("sink", Value::from(sink.path()))]);
    let result = request(&client, "GET", URI, options);
    let e = expect_thrown(result, RESPONSE_TIMEOUT_EXCEPTION, "");
    assert_eq!(thrown_message(&e), "response timed out");
    assert!(same_object(
        &previous,
        transfer_exception(&e).get_previous()
    ));
    assert_eq!(sink.read(), "partial");
    assert_response(&e, 200, Some("partial"));
}

#[test]
fn test_digest_body_size_error_propagates() {
    let previous = throwable("Error", "size bug");
    let thrown = to_thrown(&previous);
    let methods = FnMethods::new().get_size(move || Err(thrown.clone()));
    let body = StreamSource::Stream(FnStream::decorate(&string_stream("partial"), methods));
    let response = Response::new(200, &PhpArray::new(), Some(body), b"1.1", None).unwrap();
    let class = ResponseClass::ResponseTimeout;
    let (client, _) = auth_client(&[failed_with(class, "response timed out", response)]);

    let options = digest([("sink", stream_to_value(string_stream("")))]);
    let e = request(&client, "GET", URI, options).unwrap_err();
    assert!(same_object(&previous, Some(&e)));
}

#[test]
fn test_digest_cache_key_canonicalizes_ipv6_host_and_host_header() {
    let canonical = digest_cache_key(&get("http://[2001:db8::1]:8080/"));
    assert!(canonical.is_some());

    let uri = ForeignUri {
        scheme: PhpString::from("http"),
        host: PhpString::from("[2001:0DB8:0:0:0:0:0:1]"),
        port: Some(8080),
        ..ForeignUri::default()
    };
    let request = get(URI).with_uri(Arc::new(uri), true).unwrap();
    let host = PhpString::from("[2001:0DB8:0:0:0:0:0:1]:8080");
    let request = request.with_header(b"Host", host.into()).unwrap();

    assert_eq!(digest_cache_key(&request), canonical);
    let other = digest_cache_key(&get("http://[2001:db8::2]:8080/"));
    assert_ne!(other, canonical);
}

/// The requests of `$client->post('http://example.com', ...)` with the
/// factory, for a queue of a challenge and a 200.
#[track_caller]
fn requests_with_stream_factory(
    client: impl Fn(&[Value]) -> (Client, Arc<MockHandler>),
    stream_factory: Value,
) -> [Request; 2] {
    let calls = Calls::new();
    let queue = [
        record(&calls, challenge(CHALLENGE)),
        record(&calls, res(200)),
    ];
    let (client, _) = client(&queue);
    let options = digest([
        ("body", Value::from("payload")),
        ("stream_factory", stream_factory),
    ]);
    let response = request(&client, "POST", URI, options).unwrap();
    assert_eq!(status(&response), 200);
    assert_eq!(calls.count(), 2);
    [0, 1].map(|call| as_request(&calls.argument(call, 0)).unwrap().clone())
}

#[test]
fn test_digest_probe_does_not_regain_expect_with_unknown_size_probe_stream() {
    let factory = FnFactory::value("StreamFactoryInterface", |arguments| {
        let content = arguments[0].to_php_string().unwrap().to_string();
        let methods = FnMethods::new().get_size(|| Ok(None));
        let stream = FnStream::decorate(&string_stream(&content), methods);
        Ok(stream_to_value(stream))
    });

    let [probe, request] = requests_with_stream_factory(default_client, factory);

    assert_eq!(probe.get_header_line(b"Content-Length"), "0");
    assert!(!probe.has_header(b"Expect"));
    assert!(!probe.has_header(b"Transfer-Encoding"));
    assert!(request.has_header(b"Expect"));
}

#[test]
fn test_digest_probe_uses_configured_stream_factory() {
    let factory = SpyFactory::new();

    let [probe, _] = requests_with_stream_factory(auth_client, factory.value());

    assert!(factory.made_stream(&probe.get_body()));
    assert_eq!(probe.get_body().to_php_string().unwrap(), "");
    assert_eq!(factory.stream_calls().len(), 2);
}

#[test]
fn test_digest_restores_original_sink_on_retry_response_exception() {
    let e = assert_sink_restored(&[challenge_with_body(), response_failed()]);
    let request = transfer_exception(&e).get_request();
    let authorization: PhpString = request.get_header_line(b"Authorization");
    assert!(authorization.as_bytes().starts_with(b"Digest "));
}

/// A queue entry that returns an exception of the class with the response.
fn failed_with(class: ResponseClass, message: &'static str, response: Response) -> Value {
    callable(move |arguments| {
        let request = as_request(&arguments[0]).unwrap().clone();
        let e = TransferException::response(class, message, request, response.clone(), None);
        Ok(e.into_value())
    })
}

#[test]
fn test_digest_keeps_sink_on_response_exception_without_body() {
    let sink = TempFile::new();
    fs::write(sink.path(), "earlier").unwrap();
    let failure = failed_with(
        ResponseClass::Response,
        "response failed",
        new_response(200, &[], ""),
    );
    let (client, _) = auth_client(&[challenge_with_body(), failure]);
    let options = digest([("sink", Value::from(sink.path()))]);
    let result = request(&client, "GET", URI, options);
    let e = expect_thrown(result, RESPONSE_EXCEPTION, "");
    assert_eq!(thrown_message(&e), "response failed");
    assert_eq!(sink.read(), "earlier");
}

/// The digest request fails with the `ResponseTimeoutException` of the
/// handler.
#[track_caller]
fn assert_times_out(response: Response, sink: Value) {
    let failure = failed_with(
        ResponseClass::ResponseTimeout,
        "response timed out",
        response,
    );
    let (client, _) = auth_client(&[failure]);
    let result = request(&client, "GET", URI, digest([("sink", sink)]));
    let e = expect_thrown(result, RESPONSE_TIMEOUT_EXCEPTION, "");
    assert_eq!(thrown_message(&e), "response timed out");
}

#[test]
fn test_digest_sink_failure_does_not_replace_response_exception_without_body() {
    let directory = TempFile::new();
    let sink = format!("{}-missing/error.txt", directory.path());
    assert_times_out(new_response(200, &[], ""), Value::from(sink));
}

#[test]
fn test_digest_unreadable_body_does_not_replace_response_exception() {
    let body = string_stream("partial");
    body.close().unwrap();
    let body = StreamSource::Stream(body);
    let response = Response::new(200, &PhpArray::new(), Some(body), b"1.1", None).unwrap();
    assert_times_out(response, stream_to_value(string_stream("")));
}

#[test]
fn test_cookies_from_digest_challenge_are_sent_on_retry() {
    let calls = Calls::new();
    let headers = [
        ("WWW-Authenticate", CHALLENGE),
        ("Set-Cookie", "foo=bar; Domain=example.com"),
    ];
    let (client, _) = default_client(&[res_with(401, &headers, ""), record(&calls, res(200))]);
    let options = digest([("cookies", Value::new_object(CookieJar::default()))]);
    let response = request(&client, "GET", URI, options).unwrap();
    assert_eq!(status(&response), 200);
    assert_eq!(header(&calls, 0, "Cookie"), "foo=bar");
}

/// A client whose requests are recorded, for these responses.
fn recording(responses: &[Value]) -> (Client, Calls) {
    let calls = Calls::new();
    let queue: Vec<Value> = responses
        .iter()
        .map(|response| record(&calls, response.clone()))
        .collect();
    (auth_client(&queue).0, calls)
}

#[test]
fn test_digest_reuses_cached_challenge_preemptively() {
    let (client, calls) = recording(&[challenge(CHALLENGE), res(200), res(200)]);
    get_status(&client, "http://example.com/one");
    get_status(&client, "http://example.com/two");
    assert_eq!(calls.count(), 3);
    assert_unauthorized(&calls, 0);
    assert_authorization(&calls, 1, "nc=00000001");
    assert_authorization(&calls, 2, "nc=00000002");
    assert_authorization(&calls, 2, r#"uri="/two""#);
}

#[test]
fn test_digest_preemptive_auth_skipped_for_body_bearing_requests() {
    let (client, calls) = recording(&[
        challenge(CHALLENGE),
        res(200),
        challenge(CHALLENGE),
        res(200),
    ]);
    get_status(&client, URI);
    post_payload(&client).unwrap();
    assert_eq!(calls.count(), 4);
    assert_unauthorized(&calls, 2);
    let request = calls.argument(2, 0);
    let body = as_request(&request)
        .unwrap()
        .get_body()
        .to_php_string()
        .unwrap();
    assert_eq!(body.as_bytes(), b"");
}

#[test]
fn test_digest_preemptive_rejection_falls_back_to_fresh_handshake() {
    let (client, calls) = recording(&[
        challenge(NONCE_ONE),
        res(200),
        challenge(r#"Digest realm="test", nonce="two", qop="auth""#),
        res(200),
    ]);
    get_status(&client, URI);
    assert_eq!(get_status(&client, URI), 200);
    assert_eq!(calls.count(), 4);
    assert_authorization(&calls, 2, r#"nonce="one""#);
    assert_authorization(&calls, 2, "nc=00000002");
    assert_authorization(&calls, 3, r#"nonce="two""#);
    assert_authorization(&calls, 3, "nc=00000001");
}

#[test]
fn test_digest_nonce_count_continues_when_same_nonce_is_rechallenged() {
    let (client, calls) = recording(&[
        challenge(CHALLENGE),
        res(200),
        res(200),
        challenge(CHALLENGE),
        res(200),
        res(200),
    ]);
    get_status(&client, "http://example.com/one");
    get_status(&client, "http://example.com/two");
    let options = digest([("body", Value::from("payload"))]);
    request(&client, "POST", "http://example.com/three", options).unwrap();
    get_status(&client, "http://example.com/four");
    assert_eq!(calls.count(), 6);
    assert_authorization(&calls, 1, "nc=00000001");
    assert_authorization(&calls, 2, "nc=00000002");
    assert_unauthorized(&calls, 3);
    assert_authorization(&calls, 4, "nc=00000003");
    assert_authorization(&calls, 4, r#"nonce="abc""#);
    assert_authorization(&calls, 5, "nc=00000004");
}

const STALE: &str = r#"Digest realm="test", nonce="abc", qop="auth", stale=true"#;

#[test]
fn test_digest_nonce_count_advances_when_same_nonce_is_stale_during_initial_handshake() {
    let (client, calls) = recording(&[challenge(CHALLENGE), challenge(STALE), res(200)]);
    assert_eq!(get_status(&client, URI), 200);
    assert_eq!(calls.count(), 3);
    assert_unauthorized(&calls, 0);
    assert_authorization(&calls, 1, r#"nonce="abc""#);
    assert_authorization(&calls, 1, "nc=00000001");
    assert_authorization(&calls, 2, r#"nonce="abc""#);
    assert_authorization(&calls, 2, "nc=00000002");
}

/// A client with `Middleware::auth(false)`.
fn without_reuse(responses: &[Value]) -> (Client, Calls) {
    let calls = Calls::new();
    let queue: Vec<Value> = responses
        .iter()
        .map(|response| record(&calls, response.clone()))
        .collect();
    let stack = stack_of(Value::Object(mock(&queue)), &[middleware::auth(false)]);
    let client = Client::new(arr([("handler", Value::Object(stack))])).unwrap();
    (client, calls)
}

#[test]
fn test_digest_nonce_count_advances_for_same_nonce_stale_retry_without_challenge_reuse() {
    let (client, calls) = without_reuse(&[challenge(CHALLENGE), challenge(STALE), res(200)]);
    assert_eq!(get_status(&client, URI), 200);
    assert_eq!(calls.count(), 3);
    assert_unauthorized(&calls, 0);
    assert_authorization(&calls, 1, "nc=00000001");
    assert_authorization(&calls, 2, "nc=00000002");
}

#[test]
fn test_digest_preemptive_rejected_response_clears_cache() {
    let (client, calls) = recording(&[
        challenge(CHALLENGE),
        res(200),
        res(403),
        challenge(CHALLENGE),
        res(200),
    ]);
    get_status(&client, URI);
    let on_headers = callable(|arguments| {
        if status(&arguments[0]) >= 400 {
            return Err(throwable("RuntimeException", "rejected by on_headers"));
        }
        Ok(Value::Null)
    });
    let options = digest([("on_headers", on_headers)]);
    let result = request(&client, "GET", URI, options);
    assert_response(&expect_thrown(result, RESPONSE_EXCEPTION, ""), 403, None);
    get_status(&client, URI);
    assert_eq!(calls.count(), 5);
    assert_authorization(&calls, 2, "nc=00000002");
    assert_unauthorized(&calls, 3);
}

#[test]
fn test_digest_cache_honors_domain_parameter() {
    let header = format!(r#"{CHALLENGE}, domain="/api""#);
    let (client, calls) = recording(&[
        challenge(&header),
        res(200),
        res(200),
        challenge(&header),
        res(200),
    ]);
    get_status(&client, "http://example.com/api/one");
    get_status(&client, "http://example.com/api/two");
    get_status(&client, "http://example.com/other");
    assert_eq!(calls.count(), 5);
    assert_authorization(&calls, 2, "nc=00000002");
    assert_unauthorized(&calls, 3);
}

#[test]
fn test_digest_cache_is_not_shared_across_credentials() {
    let (client, calls) = recording(&[
        challenge(CHALLENGE),
        res(200),
        challenge(CHALLENGE),
        res(200),
    ]);
    get_status(&client, URI);
    let options = arr([("auth", list(&["c", "d", "digest"]))]);
    request(&client, "GET", URI, options).unwrap();
    assert_eq!(calls.count(), 4);
    assert_unauthorized(&calls, 2);
}

/// A successful response that announces a new nonce.
fn next_nonce() -> Value {
    res_with(200, &[("Authentication-Info", r#"nextnonce="fresh""#)], "")
}

#[test]
fn test_digest_cache_cleared_by_authentication_info() {
    let (client, calls) = recording(&[
        challenge(CHALLENGE),
        next_nonce(),
        challenge(CHALLENGE),
        res(200),
    ]);
    get_status(&client, URI);
    get_status(&client, URI);
    assert_eq!(calls.count(), 4);
    assert_unauthorized(&calls, 2);
}

#[test]
fn test_digest_authentication_info_clears_existing_cached_challenge() {
    let (client, calls) = recording(&[
        challenge(CHALLENGE),
        res(200),
        next_nonce(),
        challenge(CHALLENGE),
        res(200),
    ]);
    for path in ["one", "two", "three"] {
        get_status(&client, &format!("http://example.com/{path}"));
    }
    assert_eq!(calls.count(), 5);
    assert_authorization(&calls, 2, "nc=00000002");
    assert_unauthorized(&calls, 3);
}

#[test]
fn test_digest_terminal_unusable401_clears_existing_cached_challenge() {
    let (client, calls) = recording(&[
        challenge(CHALLENGE),
        res(200),
        challenge(r#"Digest realm="test", nonce="abc", qop="auth-int""#),
        res(200),
    ]);
    get_status(&client, "http://example.com/one");
    let options = digest([("http_errors", Value::Bool(false))]);
    let response = request(&client, "GET", "http://example.com/two", options).unwrap();
    assert_eq!(status(&response), 401);
    get_status(&client, "http://example.com/three");
    assert_eq!(calls.count(), 4);
    assert_authorization(&calls, 2, "nc=00000002");
    assert_unauthorized(&calls, 3);
}

#[test]
fn test_digest_challenge_reuse_can_be_disabled() {
    let (client, calls) = without_reuse(&[
        challenge(CHALLENGE),
        res(200),
        challenge(CHALLENGE),
        res(200),
    ]);
    get_status(&client, URI);
    get_status(&client, URI);
    assert_eq!(calls.count(), 4);
    assert_unauthorized(&calls, 2);
}

#[test]
fn test_digest_does_not_cache_challenge_until_retry_succeeds() {
    let (client, calls) = recording(&[
        challenge(CHALLENGE),
        challenge(CHALLENGE),
        challenge(CHALLENGE),
        res(200),
    ]);
    assert_eq!(get_status(&client, "http://example.com/one"), 401);
    assert_eq!(get_status(&client, "http://example.com/two"), 200);
    assert_eq!(calls.count(), 4);
    assert_unauthorized(&calls, 0);
    assert_authorization(&calls, 1, "nc=00000001");
    assert_unauthorized(&calls, 2);
}

#[test]
fn test_digest_retry_failure_does_not_seed_cache() {
    let (client, calls) = recording(&[
        challenge(CHALLENGE),
        res(500),
        challenge(CHALLENGE),
        res(200),
    ]);
    assert_eq!(get_status(&client, URI), 500);
    assert_eq!(get_status(&client, URI), 200);
    assert_eq!(calls.count(), 4);
    assert_unauthorized(&calls, 2);
}

#[test]
fn test_digest_stale_refresh_caches_final_challenge() {
    let (client, calls) = recording(&[
        challenge(NONCE_ONE),
        challenge(NONCE_TWO_STALE),
        res(200),
        res(200),
    ]);
    get_status(&client, URI);
    get_status(&client, URI);
    assert_eq!(calls.count(), 4);
    assert_authorization(&calls, 3, r#"nonce="two""#);
    assert_authorization(&calls, 3, "nc=00000002");
}

#[test]
fn test_digest_preemptive_non401_response_clears_cache() {
    let (client, calls) = recording(&[
        challenge(CHALLENGE),
        res(200),
        res(403),
        challenge(CHALLENGE),
        res(200),
    ]);
    assert_eq!(get_status(&client, URI), 200);
    assert_eq!(get_status(&client, URI), 403);
    assert_eq!(get_status(&client, URI), 200);
    assert_eq!(calls.count(), 5);
    assert_authorization(&calls, 2, "nc=00000002");
    assert_unauthorized(&calls, 3);
}

/// Two GET requests of these URIs are both challenged: the third request
/// has no `Authorization`.
#[track_caller]
fn assert_not_shared(header: &str, first: &str, second: &str) {
    let (client, calls) = recording(&[challenge(header), res(200), challenge(header), res(200)]);
    get_status(&client, first);
    get_status(&client, second);
    assert_eq!(calls.count(), 4);
    assert_unauthorized(&calls, 2);
}

#[test]
fn test_digest_qopless_challenge_is_not_cached() {
    assert_not_shared(r#"Digest realm="test", nonce="abc""#, URI, URI);
}

/// `['auth' => ..., 'headers' => ['Host' => $host]]`.
fn digest_for_host(host: &str) -> PhpArray {
    digest([("headers", Value::Array(strings(&[("Host", host)])))])
}

#[test]
fn test_digest_cache_scoped_by_host_header() {
    let (client, calls) = recording(&[
        challenge(CHALLENGE),
        res(200),
        challenge(CHALLENGE),
        res(200),
        res(200),
    ]);
    for host in ["tenant-a.example", "tenant-b.example", "tenant-a.example"] {
        request(&client, "GET", "http://127.0.0.1/", digest_for_host(host)).unwrap();
    }
    assert_eq!(calls.count(), 5);
    assert_unauthorized(&calls, 2);
    assert_authorization(&calls, 4, "nc=00000002");
}

#[test]
fn test_digest_cache_is_not_shared_across_schemes() {
    assert_not_shared(CHALLENGE, "http://example.com/", "https://example.com/");
}

#[test]
fn test_digest_cache_is_not_shared_across_ports() {
    assert_not_shared(
        CHALLENGE,
        "http://example.com:8080/",
        "http://example.com:8081/",
    );
}

/// Two GET requests of these URIs share the challenge.
#[track_caller]
fn assert_shared(header: &str, first: &str, second: &str) -> Calls {
    let (client, calls) = recording(&[challenge(header), res(200), res(200)]);
    get_status(&client, first);
    get_status(&client, second);
    assert_eq!(calls.count(), 3);
    assert_authorization(&calls, 2, "nc=00000002");
    calls
}

#[test]
fn test_digest_cache_normalizes_default_port() {
    assert_shared(
        CHALLENGE,
        "http://example.com:80/one",
        "http://example.com/two",
    );
}

/// `AuthMiddleware::CHALLENGE_CACHE_LIMIT`.
const CHALLENGE_CACHE_LIMIT: usize = 32;

#[test]
fn test_digest_challenge_cache_evicts_oldest_origin_and_refreshes_rechallenged_entries() {
    let limit = CHALLENGE_CACHE_LIMIT;
    let refreshed = r#"Digest realm="test", nonce="refreshed", qop="auth""#;
    let mut responses: Vec<Value> = (0..limit)
        .flat_map(|_| [challenge(CHALLENGE), res(200)])
        .collect();
    responses.extend([
        challenge(refreshed),
        res(200),
        challenge(CHALLENGE),
        res(200),
        res(200),
        res(200),
    ]);
    let (client, calls) = recording(&responses);
    for origin in (0..limit).chain([0, limit, 0, 1]) {
        get_status(&client, &format!("http://origin{origin}.example.com"));
    }
    assert_eq!(calls.count(), 2 * limit + 6);
    assert_authorization(&calls, 2 * limit, r#"nonce="abc""#);
    assert_authorization(&calls, 2 * limit + 4, r#"nonce="refreshed""#);
    assert_authorization(&calls, 2 * limit + 4, "nc=00000002");
    assert_unauthorized(&calls, 2 * limit + 5);
}

const TENANT_A: &str =
    r#"Digest realm="test", nonce="abc", qop="auth", domain="http://example.com/api?tenant=a""#;

#[test]
fn test_digest_cache_honors_absolute_domain_query() {
    let (client, calls) = recording(&[
        challenge(TENANT_A),
        res(200),
        res(200),
        challenge(TENANT_A),
        res(200),
    ]);
    for tenant in ["a", "a", "b"] {
        get_status(&client, &format!("http://example.com/api?tenant={tenant}"));
    }
    assert_eq!(calls.count(), 5);
    assert_authorization(&calls, 2, "nc=00000002");
    assert_unauthorized(&calls, 3);
}

#[test]
fn test_digest_domain_query_uses_literal_prefix() {
    let calls = assert_shared(
        TENANT_A,
        "http://example.com/api?tenant=a",
        "http://example.com/api?tenant=abc",
    );
    assert_authorization(&calls, 2, r#"uri="/api?tenant=abc""#);
}

#[test]
fn test_digest_cache_honors_absolute_domain_with_preserved_host_header() {
    let header = format!(r#"{CHALLENGE}, domain="http://tenant-a.example/api""#);
    let (client, calls) = recording(&[challenge(&header), res(200), res(200)]);
    for path in ["one", "two"] {
        let uri = format!("http://127.0.0.1/api/{path}");
        request(&client, "GET", &uri, digest_for_host("tenant-a.example")).unwrap();
    }
    assert_eq!(calls.count(), 3);
    assert_authorization(&calls, 2, "nc=00000002");
}

#[test]
fn test_digest_domain_with_non_ascii_host_does_not_raise_deprecations() {
    let header = format!(r#"{CHALLENGE}, domain="http://яндекс.рф/api http://example.com/api""#);
    let (client, mock) = auth_client(&[challenge(&header), res(200), res(200)]);
    let ((), deprecations) = collect(|| {
        get_status(&client, "http://example.com/api/one");
        get_status(&client, "http://example.com/api/two");
    });
    let last_request = mock.get_last_request().unwrap();
    assert!(
        as_request(&last_request)
            .unwrap()
            .has_header(b"Authorization")
    );
    assert_eq!(deprecations.len(), 0);
}
