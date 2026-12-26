//! The tests of StreamHandlerTest.php on `force_ip_resolve` and on the
//! addresses of a host.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use std::sync::Arc;

use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::exception::{CONNECT_EXCEPTION, NETWORK_EXCEPTION};
use php2rs_guzzle_guzzle::handler::stream_handler::{is_address_error, replace_resolver};
use psr_http_message::{MessageInterface as _, ResponseInterface as _};

use super::{default_handler, new_response, queue_res, request, run, send, serve, serve_raw};
use crate::server::Server;
use crate::support::{arr, expect_thrown, same_request, thrown_message, transfer_exception};

/// `$_SERVER['gethostbynamel']`, for this test: the IPv4 addresses by host.
pub fn resolve(hosts: &'static [(&'static str, &'static [&'static str])]) {
    replace_resolver(Some(Arc::new(move |host, is_v4| {
        assert!(is_v4);
        let found = hosts.iter().find(|(name, _)| name.as_bytes() == host);
        let (_, addresses) = found.unwrap_or_else(|| panic!("{host:?}"));
        addresses.iter().map(|&address| address.into()).collect()
    })));
}

/// The options with `force_ip_resolve` and others.
fn forced<const N: usize>(version: &str, others: [(&str, Value); N]) -> PhpArray {
    let mut options = arr(others);
    options.insert("force_ip_resolve", Value::from(version));
    options
}

/// A server with `new Response(200)`.
fn serve_200() -> Server {
    serve(&[new_response(200, &[], "")])
}

/// `http://example.test:$port/`.
fn example_url(server: &Server) -> String {
    format!("http://example.test:{}/", server.port())
}

#[test]
fn test_force_ip_resolve_uses_the_system_resolver() {
    let server = serve_200();
    resolve(&[("example.test", &["127.0.0.1"])]);
    let request = request("GET", &example_url(&server), &[]);
    let response = send(&default_handler(), &request, &forced("v4", []));
    assert_eq!(response.get_status_code(), 200);
    let host = server.received()[0].get_header_line(b"Host").to_string();
    assert_eq!(host, format!("example.test:{}", server.port()));
}

#[test]
fn test_force_ip_resolve_applies_to_the_proxy() {
    let server = serve_200();
    resolve(&[
        ("proxy.example.test", &["127.0.0.1"]),
        ("example.test", &[]),
    ]);
    let proxy = format!("http://proxy.example.test:{}", server.port());
    let options = forced("v4", [("proxy", Value::from(proxy))]);
    let request = request("GET", "http://example.test/", &[]);
    let response = send(&default_handler(), &request, &options);
    assert_eq!(response.get_status_code(), 200);
    let received = &server.received()[0];
    assert_eq!(received.get_header_line(b"Host"), "example.test");
}

#[test]
fn test_force_ip_resolve_tries_every_address() {
    let server = serve_200();
    resolve(&[("example.test", &["127.0.0.2", "127.0.0.1"])]);
    let request = request("GET", &example_url(&server), &[]);
    let response = send(&default_handler(), &request, &forced("v4", []));
    assert_eq!(response.get_status_code(), 200);
}

#[test]
fn test_force_ip_resolve_does_not_try_the_next_address_after_sending_the_request() {
    let server = serve_raw(b"");
    resolve(&[("example.test", &["127.0.0.1", "127.0.0.1"])]);
    let request = request("GET", &example_url(&server), &[]);
    let result = run(&default_handler(), &request, &forced("v4", []));
    expect_thrown(result, NETWORK_EXCEPTION, "");
    assert_eq!(server.received().len(), 1);
}

#[test]
fn test_force_ip_resolve_failure_reports_the_request() {
    resolve(&[("example.test", &[])]);
    let request = request("GET", "http://example.test/", &[]);
    let result = run(&default_handler(), &request, &forced("v4", []));
    let e = expect_thrown(result, CONNECT_EXCEPTION, "");
    let message = "Could not resolve IPv4 address for host 'example.test'";
    assert_eq!(thrown_message(&e), message);
    let exception = transfer_exception(&e);
    assert!(same_request(&request, exception.get_request()));
}

#[test]
fn test_force_ip_resolve_reports_an_ipv6_lookup_failure() {
    // A label of more than 63 bytes cannot be put in a DNS query.
    let host = format!("{}.test", "a".repeat(64));
    let request = request("GET", &format!("http://{host}/"), &[]);
    let result = run(&default_handler(), &request, &forced("v6", []));
    let message = format!("Could not resolve IPv6 address for host '{host}'");
    expect_thrown(result, CONNECT_EXCEPTION, &message);
}

#[test]
fn test_tries_the_next_address_after_a_refused_one_when_the_read_timeout_is_zero() {
    // "localhost" usually resolves to ::1 first, where the server does not
    // listen.
    let server = queue_res();
    let uri = format!("http://localhost:{}/", server.port());
    let options = arr([("read_timeout", Value::Int(0))]);
    let response = send(&default_handler(), &request("GET", &uri, &[]), &options);
    assert_eq!(response.get_status_code(), 200);
}

/// Upstream's messages, each with whether it is an address error.
#[test]
fn test_classifies_stream_address_errors() {
    const REFUSED: &str =
        "Failed to open stream: Connection refused; [file] StreamHandler.php; [line] 1";
    const NO_RESPONSE: &str = "Failed to open stream: HTTP request failed!; [file]";
    let of = |warnings: &str| format!("Error creating resource: {warnings}");
    let is_address = |warnings: &str| is_address_error(of(warnings).as_bytes());

    assert!(is_address(&format!(
        "[message] fopen(http://127.0.0.2/): {REFUSED}"
    )));
    assert!(is_address(
        "[message] fopen(http://127.0.0.2/): Failed to open stream: No route to host; [file] StreamHandler.php; [line] 1"
    ));
    // A timeout ends PHP's own loop over the addresses of a name.
    assert!(!is_address(
        "[message] fopen(http://127.0.0.2/): Failed to open stream: Connection timed out; [file] StreamHandler.php; [line] 1"
    ));
    // A proxy or TLS failure follows a connection.
    assert!(!is_address(
        "[message] fopen(https://example.test/): Failed to open stream: Cannot connect to HTTPS server through proxy; [file] StreamHandler.php; [line] 1"
    ));
    assert!(!is_address(&format!(
        "[message] fopen(): Failed to enable crypto; [file] StreamHandler.php; [line] 1; [message] fopen(https://127.0.0.2/): {REFUSED}"
    )));
    assert!(!is_address(&format!(
        "[message] fopen(): Send of 4 bytes failed with errno=111 Connection refused; [file] StreamHandler.php; [line] 1; [message] fopen(http://127.0.0.2/): {NO_RESPONSE} StreamHandler.php; [line] 1"
    )));
    // PHP 8.5 and older quote the URL, which must not supply a match.
    assert!(!is_address(&format!(
        "[message] fopen(http://127.0.0.2/open stream: Connection refused): {NO_RESPONSE} StreamHandler.php; [line] 1"
    )));
    // Nor must the file path.
    assert!(!is_address(&format!(
        "[message] fopen(http://127.0.0.2/): {NO_RESPONSE} /Host is down/StreamHandler.php; [line] 1"
    )));
}
