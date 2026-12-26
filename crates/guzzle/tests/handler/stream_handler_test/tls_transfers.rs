//! The tests of StreamHandlerTest.php that talk to a TLS server.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use std::fs;

use guzzle_psr7::exception::TIMEOUT_EXCEPTION;
use php2rs_compatibility_tools::value::{Key, PhpArray, Value, base64, json};
use php2rs_guzzle_guzzle::exception::CONNECT_EXCEPTION;
use php2rs_guzzle_guzzle::php::{as_response, response_value};
use psr_http_message::{ResponseInterface as _, Stream};
use rstest::rstest;

use super::addresses::resolve;
use super::{body, contents, context_options, default_handler, option, request, run, send};
use crate::support::{arr, expect_thrown, list};
use crate::tls_server::{CERTIFICATE_HASH, TlsServer};

const VERIFY_FAILED: &str = "certificate verify failed";
/// `__DIR__`.
const DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/handler/stream_handler_test"
);

/// The options with `timeout` 10 and others.
fn options<const N: usize>(others: [(&str, Value); N]) -> PhpArray {
    let mut options = arr([("timeout", Value::Int(10))]);
    for (name, value) in others {
        options.insert(name, value);
    }
    options
}

const NO: Value = Value::Bool(false);
const YES: Value = Value::Bool(true);

/// `['verify' => $verify]`.
fn verify(verify: Value) -> Value {
    Value::Array(arr([("verify", verify)]))
}

/// `$certificate`.
fn certificate(server: &TlsServer) -> Value {
    Value::from(server.certificate.path())
}

/// `'tls://'.$address`.
fn proxy(server: &TlsServer) -> Value {
    Value::from(format!("tls://{}", server.address()))
}

#[test]
fn test_verifies_against_ca_directory() {
    let server = TlsServer::start();
    let uri = format!("https://{}/", server.address());
    let request = request("GET", &uri, &[]);
    // OpenSSL finds a CA in a directory by the hash of its subject name.
    let directory = format!("{}.d", server.certificate.path());
    let hashed = format!("{directory}/{CERTIFICATE_HASH}.0");
    fs::create_dir(&directory).unwrap();
    fs::copy(server.certificate.path(), &hashed).unwrap();

    let handler = default_handler();
    let in_directory = options([("verify", Value::from(directory.as_str()))]);
    let response = run(&handler, &request, &in_directory);
    fs::remove_dir_all(&directory).unwrap();
    let response = response.unwrap();
    let response = as_response(&response).unwrap();
    assert_eq!(contents(response), "ok");

    let result = run(&handler, &request, &options([("verify", Value::from(DIR))]));
    expect_thrown(result, CONNECT_EXCEPTION, VERIFY_FAILED);
}

#[test]
fn test_verifies_tls_proxy_against_the_proxy_host_name() {
    let server = TlsServer::start();
    let request = request("GET", "http://example.com/", &[]);
    let handler = default_handler();
    let through = |proxy: Value| options([("proxy", proxy), ("verify", certificate(&server))]);
    let response = send(&handler, &request, &through(proxy(&server)));
    assert_eq!(contents(&response), "ok");

    // The certificate names 127.0.0.1 only.
    let localhost = format!("tls://{}", server.address_of("localhost"));
    let result = run(&handler, &request, &through(Value::from(localhost)));
    let message = "did not match expected CN=`localhost'";
    expect_thrown(result, CONNECT_EXCEPTION, message);
}

#[test]
fn test_verifies_tls_proxy_against_the_proxy_host_name_with_force_ip_resolve() {
    let server = TlsServer::start();
    resolve(&[("localhost.", &["127.0.0.1"])]);
    let proxy = format!("tls://{}", server.address_of("localhost."));
    let options = options([
        ("proxy", Value::from(proxy)),
        ("force_ip_resolve", Value::from("v4")),
        ("verify", certificate(&server)),
    ]);
    // The certificate names 127.0.0.1 only, and PHP drops the root dot.
    let request = request("GET", "http://example.invalid/", &[]);
    let result = run(&default_handler(), &request, &options);
    let message = "did not match expected CN=`localhost'";
    expect_thrown(result, CONNECT_EXCEPTION, message);
}

#[test]
fn test_proxy_tls_replaces_verify_for_tls_proxy() {
    let server = TlsServer::start();
    let handler = default_handler();
    let request = request("GET", "http://example.com/", &[]);
    let trusted = options([
        ("proxy", proxy(&server)),
        ("proxy_tls", verify(certificate(&server))),
        ("stream", YES),
        ("verify", Value::from(DIR)),
    ]);
    let response = send(&handler, &request, &trusted);
    assert_eq!(contents(&response), "ok");
    let ssl = context_options(&response_value(response), "ssl");
    assert!(!ssl.contains_key(&Key::from("capath")));

    let refused = options([
        ("proxy", proxy(&server)),
        ("proxy_tls", verify(YES)),
        ("verify", certificate(&server)),
    ]);
    let result = run(&handler, &request, &refused);
    expect_thrown(result, CONNECT_EXCEPTION, VERIFY_FAILED);
}

#[test]
fn test_proxy_tls_verifies_tls_proxy_when_verify_is_disabled() {
    let server = TlsServer::start();
    let handler = default_handler();
    let request = request("GET", "http://example.com/", &[]);
    let trusted = options([
        ("proxy", proxy(&server)),
        ("proxy_tls", verify(certificate(&server))),
        ("stream", YES),
        ("verify", NO),
    ]);
    let response = send(&handler, &request, &trusted);
    assert_eq!(contents(&response), "ok");
    let ssl = context_options(&response_value(response), "ssl");
    assert_eq!(option(&ssl, "verify_peer_name"), YES);

    let refused = options([
        ("proxy", proxy(&server)),
        ("proxy_tls", verify(YES)),
        ("verify", NO),
    ]);
    let result = run(&handler, &request, &refused);
    expect_thrown(result, CONNECT_EXCEPTION, VERIFY_FAILED);
}

#[test]
fn test_crypto_groups_do_not_restrict_the_connection_to_a_proxy() {
    let server = TlsServer::start();
    let options = options([
        ("crypto_groups", list(&["X25519MLKEM768"])),
        ("proxy", proxy(&server)),
        ("verify", NO),
    ]);
    let request = request("GET", "http://example.com/", &[]);
    let response = send(&default_handler(), &request, &options);
    assert_eq!(contents(&response), "ok");
}

#[rstest]
#[case::header_value("Cookie", "pref=proxy-authorization:1")]
#[case::header_name("X-Proxy-Authorization", "foo")]
fn test_tunneled_stream_request_does_not_send_proxy_url_credentials_to_origin(
    #[case] name: &str,
    #[case] value: &str,
) {
    let server = TlsServer::tunnel();
    let proxy = format!("http://user:pass@{}", server.address());
    let options = options([("proxy", Value::from(proxy)), ("verify", NO)]);
    let request = request("GET", "https://example.com/", &[(name, value)]);
    let response = send(&default_handler(), &request, &options);
    let received = json::decode_assoc(contents(&response).as_bytes(), 512, false).unwrap();
    let Value::Array(received) = received else {
        panic!("{received:?}");
    };
    let text = |name: &str| option(&received, name).to_php_string().unwrap().to_string();

    let credentials = base64::encode(b"user:pass");
    let credentials = format!("Proxy-Authorization: Basic {credentials}");
    assert!(text("connect").contains(&credentials));
    assert!(text("request").contains(&format!("{name}: {value}")));
    assert!(!text("request").contains(&credentials));
}

#[test]
fn test_tunneled_stream_request_negotiates_tls13() {
    let server = TlsServer::tunnel();
    let proxy = format!("http://{}", server.address());
    let options = options([
        ("proxy", Value::from(proxy)),
        ("stream", YES),
        ("verify", NO),
    ]);
    let request = request("GET", "https://example.com/", &[]);
    let response = send(&default_handler(), &request, &options);
    let Value::Array(crypto) = body(&response).get_metadata(Some(b"crypto")) else {
        panic!("no crypto");
    };
    assert_eq!(option(&crypto, "protocol"), Value::from("TLSv1.3"));
}

#[test]
fn test_completes_buffered_chunked_tls_body_while_connection_stays_open() {
    let server = TlsServer::chunked();
    for _ in 0..3 {
        server.release();
    }
    let uri = format!("https://{}", server.address());
    let options = arr([("read_timeout", Value::Int(2)), ("verify", NO)]);
    let response = send(&default_handler(), &request("GET", &uri, &[]), &options);
    assert_eq!(response.get_status_code(), 200);
    assert_eq!(contents(&response), "abc");
}

/// `readAfterTimeouts($body)`.
#[track_caller]
fn read_after_timeouts(body: &Stream) -> String {
    for _ in 0..10 {
        match body.read(8192) {
            Ok(data) if !data.is_empty() => return data.to_string(),
            Ok(_) => {}
            Err(e) => assert_eq!(e.class, TIMEOUT_EXCEPTION, "{e:?}"),
        }
    }
    panic!("Expected more of the streamed body");
}

#[test]
fn test_reads_streamed_chunked_tls_body_as_it_arrives() {
    let server = TlsServer::chunked();
    server.release();
    let uri = format!("https://{}", server.address());
    let options = arr([
        ("read_timeout", Value::Float(0.2)),
        ("stream", YES),
        ("verify", NO),
    ]);
    let response = send(&default_handler(), &request("GET", &uri, &[]), &options);
    let body = body(&response);

    // The first chunk arrived with the headers, so reading it must not wait
    // for the idle timeout.
    assert_eq!(body.read(8192).unwrap(), "a");
    assert_eq!(body.get_metadata(Some(b"timed_out")), NO);
    let e = body.read(8192).unwrap_err();
    assert_eq!(e.class, TIMEOUT_EXCEPTION, "{e:?}");

    // PHP's TLS streams keep reporting the earlier timeout, which must not
    // discard bytes that arrive later.
    server.release();
    assert_eq!(read_after_timeouts(&body), "b");

    // The server keeps the connection open after the last chunk.
    server.release();
    assert_eq!(read_after_timeouts(&body), "c");
    assert!(body.eof());
    body.close().unwrap();
}
