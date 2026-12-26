//! Connections that a response before the request body leaves unusable.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use guzzle_psr7::Request;
use guzzle_psr7::utils::stream_for;
use php2rs_compatibility_tools::curl::constants::{
    CURL_VERSION_SSL, CURLINFO_HTTP_CODE, CURLINFO_REDIRECT_TIME, CURLINFO_SIZE_UPLOAD,
    CURLOPT_FORBID_REUSE,
};
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::handler::CurlHandler;
use php2rs_guzzle_guzzle::handler::curl_factory::{CurlFactory, CurlFactoryInterface as _};
use php2rs_guzzle_guzzle::handler::curl_functions::{Capture, capture, captured};
use php2rs_guzzle_guzzle::php::as_int;
use php2rs_guzzle_guzzle::transfer_stats::as_transfer_stats;
use rstest::rstest;

use super::headers::receive;
use super::{URL, curl, curl_version, factory};
use crate::server::Server;
use crate::support::{Calls, arr, assert_never_unserialized, get, response, strings};

const EXPECT: [(&str, &str); 1] = [("Expect", "100-Continue")];
const OK: &str = "HTTP/1.1 200 OK\r\n";
const CONTINUE: &str = "HTTP/1.1 100 Continue\r\n";
const EARLY_HINTS: &str = "HTTP/1.1 103 Early Hints\r\n";

fn put(uri: &str, headers: &[(&str, &str)], body: &str) -> Request {
    let body = stream_for(body.into(), &PhpArray::new()).unwrap();
    let headers = strings(headers);
    Request::new(b"PUT", uri.as_bytes(), &headers, Some(body.into()), b"1.1").unwrap()
}

/// `$_SERVER['curl_getinfo']` for the header block that comes.
fn report(info: Vec<(i64, Value)>) {
    capture(Capture {
        getinfo: info,
        ..captured()
    });
}

/// Receives status lines, each with libcurl reporting its status, and
/// gives `CURLOPT_FORBID_REUSE`.
#[track_caller]
fn forbid_reuse(
    request: &Request,
    version: &str,
    blocks: &[&str],
    info: &[(i64, Value)],
) -> Option<Value> {
    let factory = factory(1);
    let easy = factory.create(request, &PhpArray::new()).unwrap();
    curl_version(version, CURL_VERSION_SSL);
    for status_line in blocks {
        let status: i64 = status_line[9..12].parse().unwrap();
        let mut info = info.to_vec();
        info.push((CURLINFO_HTTP_CODE, Value::Int(status)));
        report(info);
        receive(&easy, &[status_line, "\r\n"]);
    }
    curl(CURLOPT_FORBID_REUSE)
}

#[test]
fn test_forbids_connection_reuse_after_expectation_failed_response() {
    let factory = factory(1);
    let request = put(URL, &EXPECT, "test");
    let easy = factory.create(&request, &PhpArray::new()).unwrap();
    // Unlike the 2xx case, the 417 does not depend on the libcurl version
    curl_version("8.18.0", CURL_VERSION_SSL);
    receive(&easy, &["HTTP/1.1 417 Expectation Failed\r\n", "\r\n"]);
    assert_eq!(curl(CURLOPT_FORBID_REUSE), Some(Value::Bool(true)));
}

#[rstest]
#[case::no_expectation(&[], "HTTP/1.1 417 Expectation Failed\r\n")]
#[case::another_status(&EXPECT, "HTTP/1.1 401 Unauthorized\r\n")]
#[case::http_2(&EXPECT, "HTTP/2 417 \r\n")]
fn test_keeps_connection_reuse_after_response(
    #[case] headers: &[(&str, &str)],
    #[case] status_line: &str,
) {
    let factory = factory(1);
    let request = put(URL, headers, "test");
    let easy = factory.create(&request, &PhpArray::new()).unwrap();
    receive(&easy, &[status_line, "\r\n"]);
    assert_eq!(curl(CURLOPT_FORBID_REUSE), None);
}

#[rstest]
#[case::at_once(&[OK])]
#[case::another_2xx_status(&["HTTP/1.1 204 No Content\r\n"])]
#[case::after_another_interim_response(&[EARLY_HINTS, OK])]
#[case::after_a_100_response_to_an_earlier_attempt(
    &[CONTINUE, "HTTP/1.1 401 Unauthorized\r\n", OK]
)]
fn test_forbids_connection_reuse_after_success_before_request_body(#[case] blocks: &[&str]) {
    let request = put(URL, &EXPECT, "test");
    let forbidden = forbid_reuse(&request, "8.17.0", blocks, &[]);
    assert_eq!(forbidden, Some(Value::Bool(true)));
}

#[test]
fn test_forbids_connection_reuse_after_success_before_request_body_of_restarted_request() {
    let factory = factory(1);
    let request = put(URL, &EXPECT, "test");
    let easy = factory.create(&request, &PhpArray::new()).unwrap();
    curl_version("8.17.0", CURL_VERSION_SSL);
    // libcurl restarts a request that a server refuses on HTTP/2 with
    // HTTP_1_1_REQUIRED, which moves the redirect time
    for (status, time, line) in [(100, 0.0, "HTTP/2 100 \r\n"), (200, 0.1, OK)] {
        report(vec![
            (CURLINFO_HTTP_CODE, Value::Int(status)),
            (CURLINFO_REDIRECT_TIME, Value::Float(time)),
        ]);
        receive(&easy, &[line, "\r\n"]);
    }
    assert_eq!(curl(CURLOPT_FORBID_REUSE), Some(Value::Bool(true)));
}

#[rstest]
#[case::a_protocol_switch("8.17.0", "test", &["HTTP/1.1 101 Switching Protocols\r\n"], &[])]
#[case::an_error_response("8.17.0", "test", &["HTTP/1.1 401 Unauthorized\r\n"], &[])]
#[case::libcurl_that_sends_the_request_body("8.18.0", "test", &[OK], &[])]
#[case::after_a_100_response("8.17.0", "test", &[CONTINUE, OK], &[])]
#[case::after_a_100_response_and_another_interim_response(
    "8.17.0", "test", &[CONTINUE, EARLY_HINTS, OK], &[]
)]
#[case::no_request_body("8.17.0", "", &[OK], &[])]
#[case::request_body_sent(
    "8.17.0", "test", &[OK], &[(CURLINFO_SIZE_UPLOAD, Value::Float(4.0))]
)]
fn test_keeps_connection_reuse_after_success(
    #[case] version: &str,
    #[case] body: &str,
    #[case] blocks: &[&str],
    #[case] info: &[(i64, Value)],
) {
    let request = put(URL, &EXPECT, body);
    assert_eq!(forbid_reuse(&request, version, blocks, info), None);
}

#[test]
fn test_opens_new_connection_after_expectation_failed_response() {
    let server = Server::start();
    server.enqueue(&[response(417), response(200), response(200)]);
    let url = format!("http://127.0.0.1:{}/", server.port());
    let stats = Calls::new();
    let options = arr([("on_stats", stats.returning(Value::Null))]);
    let handler = CurlHandler::new(&PhpArray::new()).unwrap();
    for request in [put(&url, &EXPECT, "test"), get(&url), get(&url)] {
        handler
            .invoke(&request, &options)
            .unwrap()
            .wait(true)
            .unwrap();
    }
    let port = |call| {
        let stats = stats.argument(call, 0);
        let port = as_transfer_stats(&stats)
            .unwrap()
            .get_handler_stat(b"local_port");
        as_int(&port).unwrap()
    };
    assert!(port(1) > 0);
    assert_ne!(port(0), port(1));
    assert_eq!(port(2), port(1));
}

#[test]
fn test_rejects_native_php_unserialization() {
    assert_never_unserialized(CurlFactory::CLASS);
}
