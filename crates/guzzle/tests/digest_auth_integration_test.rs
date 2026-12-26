//! Upstream: guzzlehttp/guzzle tests/DigestAuthIntegrationTest.php

use std::fs;
use std::sync::Arc;

use guzzle_psr7::utils::{StreamSource, stream_for, try_fopen};
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::exception::RESPONSE_EXCEPTION;
use php2rs_guzzle_guzzle::php::{as_response, callable};
use php2rs_guzzle_guzzle::{Client, HandlerStack, middleware};
use psr_http_message::{MessageInterface as _, ResponseInterface as _};
use rstest::rstest;

use crate::server::Server;
use crate::support::{
    TempFile, arr, default_client, default_handler, expect_thrown, header_line, list, new_response,
    server_url, status, strings, throwable,
};

const CHALLENGE: &str = r#"Digest realm="test", nonce="abc", qop="auth""#;

/// `HandlerStack::create()`.
fn stack() -> Arc<HandlerStack> {
    let _handler = default_handler();
    HandlerStack::create(None).unwrap()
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

/// `new Client(['http_errors' => false])`.
fn client() -> Client {
    default_client([("http_errors", Value::Bool(false))])
}

/// `$client->request($method, Server::$url.$path, $options)`.
#[track_caller]
fn request<const N: usize>(
    client: &Client,
    server: &Server,
    (method, path): (&str, &str),
    options: [(&str, Value); N],
) -> Value {
    let uri = Value::from(format!("{}{path}", server_url(server)));
    client
        .request(method.as_bytes(), &uri, arr(options))
        .unwrap()
}

/// `(string) $response->getBody()`.
fn body(response: &Value) -> String {
    let body = as_response(response).unwrap().get_body();
    body.to_php_string().unwrap().to_string()
}

/// The credentials of the test server, with this password.
fn auth(password: &str) -> (&'static str, Value) {
    ("auth", list(&["me", password, "digest"]))
}

/// The path behind Digest authentication.
const SECURE: &str = "secure/by-digest/qop-auth/echo";

#[test]
fn test_digest_probe_omits_body_on_wire() {
    // An unprotected path: the server records both requests, so this proves
    // the wire behaviour without the digest firewall.
    let server = Server::start();
    server.enqueue(&[
        new_response(401, &[("WWW-Authenticate", CHALLENGE)], "challenge"),
        new_response(200, &[], "ok"),
    ]);

    let response = request(
        &client(),
        &server,
        ("POST", "digest-probe"),
        [
            ("auth", list(&["a", "b", "digest"])),
            ("body", Value::from("payload")),
        ],
    );

    assert_eq!(status(&response), 200);

    let requests = server.received();
    assert_eq!(requests.len(), 2);
    assert!(!requests[0].has_header(b"Authorization"));
    assert_eq!(requests[0].get_body().to_php_string().unwrap(), "");
    assert_eq!(requests[0].get_header_line(b"Content-Length"), "0");
    let authorization = requests[1].get_header_line(b"Authorization").to_string();
    assert!(authorization.starts_with("Digest "), "{authorization}");
    assert_eq!(requests[1].get_body().to_php_string().unwrap(), "payload");
}

/// `secret` from the path behind Digest authentication: the body of the
/// only recorded request and its `Authorization`. The firewall does not
/// record the 401 probe.
#[track_caller]
fn authorized(call: (&str, &str), payload: Option<&str>) -> (String, String) {
    let server = Server::start();
    server.enqueue(&[new_response(200, &[], "secret")]);

    let payload = payload.map_or(Value::Null, Value::from);
    let response = request(&client(), &server, call, [auth("test"), ("body", payload)]);

    assert_eq!(status(&response), 200);
    assert_eq!(body(&response), "secret");

    let requests = server.received();
    assert_eq!(requests.len(), 1);
    let authorization = requests[0].get_header_line(b"Authorization").to_string();
    assert!(authorization.starts_with("Digest "), "{authorization}");
    let body = requests[0].get_body().to_php_string().unwrap();
    (body.to_string(), authorization)
}

#[test]
fn test_digest_qop_auth_handshake_against_server_firewall() {
    let (body, authorization) = authorized(("POST", SECURE), Some("payload"));
    assert_eq!(body, "payload");
    assert!(authorization.contains("qop=auth"), "{authorization}");
    assert!(authorization.contains("nc=00000001"), "{authorization}");
}

#[test]
fn test_digest_qop_auth_uri_includes_query_string() {
    // The verifier hashes HA2 from the actual request target, so this fails
    // if Guzzle ever drops the query string from uri=.
    let path = format!("{SECURE}?answer=42");
    let (_, authorization) = authorized(("GET", &path), None);
    for parameter in ["realm=\"Digest Test\"", &format!("uri=\"/{path}\"")] {
        assert!(authorization.contains(parameter), "{authorization}");
    }
}

#[test]
fn test_digest_reuses_challenge_preemptively_against_server_firewall() {
    let server = Server::start();
    server.enqueue(&[
        new_response(200, &[], "first"),
        new_response(200, &[], "second"),
    ]);

    let client = client();
    for expected in ["first", "second"] {
        let response = request(&client, &server, ("GET", SECURE), [auth("test")]);
        assert_eq!(status(&response), 200);
        assert_eq!(body(&response), expected);
    }

    let requests = server.received();
    assert_eq!(requests.len(), 2);
    for (request, count) in requests.iter().zip(["nc=00000001", "nc=00000002"]) {
        let authorization = request.get_header_line(b"Authorization").to_string();
        assert!(authorization.contains(count), "{authorization}");
    }
}

#[test]
fn test_digest_legacy_handshake_without_qop() {
    // Without the qop segment the server issues an RFC 2069 challenge.
    let (_, authorization) = authorized(("GET", "secure/by-digest/echo"), None);
    for parameter in ["qop=", "nc=", "cnonce="] {
        assert!(!authorization.contains(parameter), "{authorization}");
    }
}

#[test]
fn test_digest_wrong_credentials_return_unauthorized() {
    let server = Server::start();
    let response = request(&client(), &server, ("GET", SECURE), [auth("wrong")]);
    assert_eq!(status(&response), 401);
    assert_eq!(server.received().len(), 0);
}

/// The parameters of an `Authorization` header with one defect: `%s` is
/// the nonce of the server.
#[rstest]
#[case::duplicate_parameter(
    r#"username="me", username="me", nonce="%s", algorithm=MD5, nc=00000001"#
)]
#[case::unknown_parameter(r#"username="me", nonce="%s", algorithm=MD5, nc=00000001, foo="bar""#)]
#[case::client_invented_nonce(
    r#"username="me", nonce="00000000000000000000000000000000", algorithm=MD5, nc=00000001"#
)]
#[case::nonce_count_zero(r#"username="me", nonce="%s", algorithm=MD5, nc=00000000"#)]
#[case::wrong_algorithm(r#"username="me", nonce="%s", algorithm=SHA-256, nc=00000001"#)]
fn test_digest_firewall_rejects_malformed_authorization(#[case] defect: &str) {
    let server = Server::start();
    let client = client();

    // Fetch a genuine nonce first, so that the defect is the only thing
    // wrong with the header.
    let challenge = request(&client, &server, ("GET", SECURE), []);
    assert_eq!(status(&challenge), 401);
    let challenge = header_line(&challenge, "WWW-Authenticate");
    let nonce = challenge.split("nonce=\"").nth(1).unwrap();
    let nonce = nonce.split('"').next().unwrap();
    assert_ne!(nonce, "");

    let authorization = format!(
        "Digest {}, realm=\"Digest Test\", uri=\"/{SECURE}\", response=\"{}\", qop=auth, \
         cnonce=\"deadbeef\"",
        defect.replace("%s", nonce),
        "0".repeat(32)
    );
    let headers = strings(&[("Authorization", &authorization)]);
    let headers = [("headers", Value::Array(headers))];
    let response = request(&client, &server, ("GET", SECURE), headers);

    // The firewall rejects before it records, and it finds every defect
    // before it compares the response hash.
    assert_eq!(status(&response), 401);
    assert_eq!(server.received().len(), 0);
}
