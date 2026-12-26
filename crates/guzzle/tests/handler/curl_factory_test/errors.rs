//! Which exception a failed transfer gives.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use guzzle_promises::exception::Throws;
use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::curl as php_curl;
use php2rs_compatibility_tools::curl::constants::{
    CURLE_ABORTED_BY_CALLBACK, CURLE_GOT_NOTHING, CURLE_OPERATION_TIMEOUTED, CURLE_RECV_ERROR,
    CURLE_WRITE_ERROR, CURLOPT_HEADERFUNCTION, CURLOPT_WRITEFUNCTION,
};
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Value};
use php2rs_guzzle_guzzle::handler::curl_factory::CurlFactoryInterface as _;
use php2rs_guzzle_guzzle::handler::curl_factory::internals::{
    ErrorContext, is_connect_timeout_error, rejection,
};
use php2rs_guzzle_guzzle::handler::easy_handle::EasyRef;
use php2rs_guzzle_guzzle::transfer_stats::as_transfer_stats;
use php2rs_guzzle_guzzle::{exception, php};
use psr_http_message::{MessageInterface as _, ResponseInterface as _};
use rstest::rstest;

use super::headers::receive;
use super::{CurlFactory, URL, curl, factory, finish, no_retry};
use crate::server::Server;
use crate::support::{
    Calls, arr, expect_thrown, get, new_request, previous_class, response, same_object,
    same_request, same_response, thrown_message, transfer_exception,
};

const CONNECT: &str = "GuzzleHttp\\Exception\\ConnectException";
const CONNECT_TIMEOUT: &str = "GuzzleHttp\\Exception\\ConnectTimeoutException";
const NETWORK: &str = "GuzzleHttp\\Exception\\NetworkException";
const NETWORK_TIMEOUT: &str = "GuzzleHttp\\Exception\\NetworkTimeoutException";
const RESPONSE: &str = "GuzzleHttp\\Exception\\ResponseException";
const RESPONSE_TIMEOUT: &str = "GuzzleHttp\\Exception\\ResponseTimeoutException";
const RESPONSE_TRANSFER: &str = "GuzzleHttp\\Exception\\ResponseTransferException";
const PSR_NETWORK: &str = "Psr\\Http\\Client\\NetworkExceptionInterface";
const PSR_REQUEST: &str = "Psr\\Http\\Client\\RequestExceptionInterface";

/// The exception is a `class`, none of `others`, and has the request and
/// the response.
#[track_caller]
fn assert_exception(
    result: Throws<Value>,
    class: &str,
    others: &[&str],
    request: &Request,
    response: Option<&Response>,
) -> Value {
    let thrown = expect_thrown(result, class, "");
    for other in others {
        assert!(!exception::instance_of(&thrown, other), "{other}");
    }
    let exception = transfer_exception(&thrown);
    assert!(same_request(exception.get_request(), request));
    if let Some(response) = response {
        assert!(same_response(response, exception.get_response()));
    }
    thrown
}

/// A transfer that ended with an error and perhaps a response.
#[track_caller]
fn assert_error(errno: i64, response: Option<&Response>, class: &str, others: &[&str]) {
    let factory = factory(1);
    let request = get(URL);
    let easy = factory.create(&request, &PhpArray::new()).unwrap();
    {
        let mut easy = easy.lock();
        easy.errno = errno;
        easy.response = response.cloned();
    }
    let result = finish(&no_retry, &easy, &factory);
    assert_exception(result, class, others, &request, response);
}

#[rstest]
#[case::resolve_proxy(5)]
#[case::resolve_host(6)]
#[case::connect(7)]
#[case::ssl_connect(35)]
#[case::old_peer_verification(51)]
#[case::ssl_cacert_or_peer_verification(60)]
#[case::ssl_issuer(83)]
#[case::ssl_pinned_public_key_mismatch(90)]
#[case::ssl_invalid_cert_status(91)]
#[case::quic_connect(96)]
#[case::proxy_handshake(97)]
#[case::ssl_client_cert(98)]
#[case::ech_required(101)]
fn test_creates_connect_exception_for_connection_errors(#[case] errno: i64) {
    assert_error(errno, None, CONNECT, &[CONNECT_TIMEOUT]);
}

#[rstest]
#[case::http2_framing(16)]
#[case::partial_file(18)]
#[case::got_nothing(52)]
#[case::send(55)]
#[case::receive(56)]
#[case::http2_stream(92)]
#[case::http3(95)]
fn test_creates_network_exception_for_network_errors_without_response(#[case] errno: i64) {
    let others = [CONNECT_TIMEOUT, NETWORK_TIMEOUT, CONNECT];
    assert_error(errno, None, NETWORK, &others);
}

/// The connection broke after interim responses only.
#[track_caller]
fn assert_interim(prepare: impl FnOnce(&EasyRef), errno: i64) {
    let factory = factory(1);
    let request = get(URL);
    let easy = factory.create(&request, &PhpArray::new()).unwrap();
    prepare(&easy);
    assert!(easy.lock().response.is_none());
    easy.lock().errno = errno;
    let result = finish(&no_retry, &easy, &factory);
    let thrown = assert_exception(result, NETWORK, &[PSR_REQUEST], &request, None);
    assert!(exception::instance_of(&thrown, PSR_NETWORK));
}

/// `$easy->headers = $lines; $easy->createResponse();`
fn create_response(easy: &EasyRef, lines: &[&str]) {
    let mut easy = easy.lock();
    easy.headers = lines.iter().copied().map(PhpString::from).collect();
    easy.create_response().unwrap();
}

#[test]
fn test_interim_response_followed_by_empty_reply_is_network_exception() {
    let lines = ["HTTP/1.1 103 Early Hints", "Link: </a.css>; rel=preload"];
    assert_interim(|easy| create_response(easy, &lines), CURLE_GOT_NOTHING);
}

const UNAUTHORIZED: [&str; 3] = [
    "HTTP/1.1 401 Unauthorized\r\n",
    "WWW-Authenticate: Basic realm=\"fixture\"\r\n",
    "\r\n",
];

#[test]
fn test_interim_response_after_response_followed_by_empty_reply_is_network_exception() {
    let prepare = |easy: &EasyRef| {
        receive(easy, &UNAUTHORIZED);
        assert!(easy.lock().response.is_some());
        receive(easy, &["HTTP/1.1 100 Continue\r\n", "\r\n"]);
    };
    assert_interim(prepare, CURLE_GOT_NOTHING);
}

#[test]
fn test_interim_response_followed_by_recv_error_is_network_exception() {
    let prepare = |easy: &EasyRef| create_response(easy, &["HTTP/1.1 100 Continue"]);
    assert_interim(prepare, CURLE_RECV_ERROR);
}

#[test]
fn test_cleartext_http2_upgrade101_followed_by_recv_error_is_network_exception() {
    let factory = factory(1);
    let request = Request::new(b"GET", URL.as_bytes(), &PhpArray::new(), None, b"2.0").unwrap();
    let stats = Calls::new();
    let options = arr([("on_stats", stats.returning(Value::Null))]);
    let easy = factory.create(&request, &options).unwrap();
    receive(
        &easy,
        &[
            "HTTP/1.1 101 Switching Protocols\r\n",
            "Upgrade: h2c\r\n",
            "\r\n",
        ],
    );
    assert!(easy.lock().response.is_none());
    easy.lock().errno = CURLE_RECV_ERROR;
    let result = finish(&no_retry, &easy, &factory);
    let thrown = assert_exception(result, NETWORK, &[PSR_REQUEST], &request, None);
    assert!(exception::instance_of(&thrown, PSR_NETWORK));
    let stats = stats.argument(0, 0);
    assert!(!as_transfer_stats(&stats).unwrap().has_response());
}

#[rstest]
#[case::http2_framing(16)]
#[case::partial_file(18)]
#[case::got_nothing(52)]
#[case::send(55)]
#[case::receive(56)]
#[case::http2_stream(92)]
#[case::http3(95)]
fn test_network_errors_with_response_create_response_transfer_exceptions(#[case] errno: i64) {
    assert_error(
        errno,
        Some(&response(200)),
        RESPONSE_TRANSFER,
        &[PSR_NETWORK],
    );
}

#[rstest]
#[case::resolve_proxy(5)]
#[case::resolve_host(6)]
#[case::connect(7)]
#[case::ssl_connect(35)]
#[case::old_peer_verification(51)]
#[case::ssl_cacert_or_peer_verification(60)]
#[case::ssl_issuer(83)]
#[case::ssl_pinned_public_key_mismatch(90)]
#[case::ssl_invalid_cert_status(91)]
#[case::quic_connect(96)]
#[case::proxy_handshake(97)]
#[case::ssl_client_cert(98)]
#[case::ech_required(101)]
fn test_connection_errors_with_response_create_response_transfer_exceptions(#[case] errno: i64) {
    assert_error(
        errno,
        Some(&response(200)),
        RESPONSE_TRANSFER,
        &[PSR_NETWORK],
    );
}

#[rstest]
#[case::weird_server_reply(8)]
#[case::write(23)]
#[case::bad_content_encoding(61)]
fn test_response_transfer_curl_errors_with_response_create_response_transfer_exceptions(
    #[case] errno: i64,
) {
    assert_error(
        errno,
        Some(&response(200)),
        RESPONSE_TRANSFER,
        &[PSR_NETWORK],
    );
}

const LENGTH_OVERFLOW: &str =
    "Content-Length exceeds the maximum integer size supported on this platform";

/// The end of the headers refuses the response, so libcurl ends with a
/// write error: the exception, and the easy handle.
#[track_caller]
fn refuse_headers(
    request: &Request,
    options: &PhpArray,
    lines: &[&str],
    check: impl FnOnce(&EasyRef),
) -> Throws<Value> {
    let factory = factory(1);
    let easy = factory.create(request, options).unwrap();
    let header = receive(&easy, lines);
    let handle = easy.lock().handle().unwrap().to_value();
    let result = php::call(&header, &[handle, Value::from("\r\n")]).unwrap();
    assert_eq!(result, Value::Int(-1));
    check(&easy);
    easy.lock().errno = CURLE_WRITE_ERROR;
    finish(&no_retry, &easy, &factory)
}

/// The headers of a response whose length is not an integer of PHP.
fn overflowing(is_decoded: bool) -> Vec<&'static str> {
    let mut lines = vec![
        "HTTP/1.1 200 OK\r\n",
        "Content-Length: 92233720368547758070\r\n",
    ];
    if is_decoded {
        lines.push("Content-Encoding: gzip\r\n");
    }
    lines
}

#[track_caller]
fn assert_length_overflow(result: Throws<Value>, request: &Request) -> Value {
    let thrown = assert_exception(result, RESPONSE, &[RESPONSE_TRANSFER], request, None);
    assert_eq!(thrown_message(&thrown), LENGTH_OVERFLOW);
    assert_eq!(
        previous_class(&thrown).as_deref(),
        Some("OverflowException")
    );
    thrown
}

#[rstest]
#[case::identity(false)]
#[case::decoded(true)]
fn test_unrepresentable_response_content_length_creates_response_exception(
    #[case] is_decoded: bool,
) {
    let request = get(URL);
    let stats = Calls::new();
    let mut options = arr([("on_stats", stats.returning(Value::Null))]);
    if is_decoded {
        options.insert("decode_content", Value::Bool(true));
    }
    let result = refuse_headers(&request, &options, &overflowing(is_decoded), |_| ());
    let thrown = assert_length_overflow(result, &request);
    let response = transfer_exception(&thrown).get_response().unwrap();
    assert_eq!(response.get_status_code(), 200);
    let stats = stats.argument(0, 0);
    let stats = as_transfer_stats(&stats).unwrap();
    assert!(stats.has_response());
    assert!(same_object(&thrown, Some(stats.get_handler_error_data())));
}

#[rstest]
#[case::identity(false)]
#[case::decoded(true)]
fn test_unrepresentable_response_content_length_prevents_on_headers(#[case] is_decoded: bool) {
    let request = get(URL);
    let on_headers = Calls::new();
    let mut options = arr([("on_headers", on_headers.returning(Value::Null))]);
    if is_decoded {
        options.insert("decode_content", Value::Bool(true));
    }
    let result = refuse_headers(&request, &options, &overflowing(is_decoded), |_| ());
    assert_length_overflow(result, &request);
    assert_eq!(on_headers.count(), 0);
}

#[rstest]
#[case::malformed_content_length(
    &["Content-Length: three\r\n"],
    "Invalid Content-Length response header: value is not a non-negative decimal integer"
)]
#[case::conflicting_mixed_case_content_length(
    &["Content-Length: 3\r\n", "content-length: 5\r\n"],
    "Invalid Content-Length response header: values conflict"
)]
#[case::content_length_and_transfer_encoding(
    &["Content-Encoding: gzip\r\n", "Content-Length: 0\r\n", "Transfer-Encoding: chunked\r\n"],
    "A response must not contain both Content-Length and Transfer-Encoding"
)]
#[case::unsupported_transfer_coding(
    &["Transfer-Encoding: gzip, chunked\r\n"],
    "Invalid Transfer-Encoding response header: unsupported transfer coding \"gzip\""
)]
#[case::transfer_coding_after_chunked(
    &["Transfer-Encoding: chunked, identity\r\n"],
    "Invalid Transfer-Encoding response header: chunked is not the final transfer coding"
)]
fn test_rejects_invalid_response_framing_before_on_headers(
    #[case] headers: &[&str],
    #[case] expected: &str,
) {
    let request = get(URL);
    let on_headers = Calls::new();
    let stats = Calls::new();
    let options = arr([
        ("decode_content", Value::Bool(true)),
        ("on_headers", on_headers.returning(Value::Null)),
        ("on_stats", stats.returning(Value::Null)),
    ]);
    let lines = [&["HTTP/1.1 200 OK\r\n"], headers].concat();
    let result = refuse_headers(&request, &options, &lines, |easy| {
        let failure = easy.lock().failures.response_header.clone().unwrap();
        let failure = transfer_exception(&failure);
        assert_eq!(failure.class_name(), RESPONSE_TRANSFER);
        assert_eq!(failure.get_message(), &PhpString::from(expected));
    });

    let thrown = assert_exception(result, RESPONSE_TRANSFER, &[], &request, None);
    assert_eq!(thrown_message(&thrown), expected);
    let response = transfer_exception(&thrown).get_response().unwrap();
    assert_eq!(response.get_status_code(), 200);
    assert!(response.get_body().is_readable());
    assert_eq!(
        response.get_body().get_contents().unwrap(),
        PhpString::from("")
    );
    assert_eq!(on_headers.count(), 0);
    let stats = stats.argument(0, 0);
    let stats = as_transfer_stats(&stats).unwrap();
    assert!(same_object(&thrown, Some(stats.get_handler_error_data())));
    assert!(same_response(response, stats.get_response()));
}

#[test]
fn test_response_body_byte_count_overflow_creates_response_exception() {
    let factory = factory(1);
    let request = get(URL);
    let response = response(200);
    let easy = factory.create(&request, &PhpArray::new()).unwrap();
    let handle = {
        let mut easy = easy.lock();
        easy.response = Some(response.clone());
        easy.response_body_bytes = i64::MAX - 1;
        easy.handle().unwrap().to_value()
    };
    let write = curl(CURLOPT_WRITEFUNCTION).unwrap();
    let written = php::call(&write, &[handle, Value::from("ab")]).unwrap();
    assert_eq!(written, Value::Int(0));
    let overflow = easy.lock().failures.response_body_size.clone().unwrap();
    assert!(exception::instance_of(&overflow, "OverflowException"));

    let result = finish(&no_retry, &easy, &factory);
    let others = [RESPONSE_TRANSFER];
    let thrown = assert_exception(result, RESPONSE, &others, &request, Some(&response));
    let previous = transfer_exception(&thrown).get_previous();
    assert!(same_object(&overflow, previous));
}

#[rstest]
#[case::file_size_exceeded(63)]
fn test_local_curl_errors_with_response_stay_response_exceptions(#[case] errno: i64) {
    let others = [RESPONSE_TRANSFER, PSR_NETWORK];
    assert_error(errno, Some(&response(200)), RESPONSE, &others);
}

#[test]
fn test_callback_abort_with_response_stays_response_exception() {
    let others = [RESPONSE_TRANSFER, PSR_NETWORK];
    assert_error(
        CURLE_ABORTED_BY_CALLBACK,
        Some(&response(200)),
        RESPONSE,
        &others,
    );
}

#[test]
fn test_creates_network_timeout_exception_for_non_connect_timeout() {
    let others = [CONNECT_TIMEOUT, CONNECT, PSR_REQUEST];
    assert_error(CURLE_OPERATION_TIMEOUTED, None, NETWORK_TIMEOUT, &others);
}

/// `$this->createCurlRejection($easy, [...])` of a timeout.
#[track_caller]
fn assert_timeout(error: &str, response: Option<&Response>, class: &str, others: &[&str]) {
    let factory: CurlFactory = factory(1);
    let request = get(URL);
    let easy = factory.create(&request, &PhpArray::new()).unwrap();
    let easy = {
        let mut easy = easy.lock();
        easy.errno = CURLE_OPERATION_TIMEOUTED;
        easy.response = response.cloned();
        easy.clone()
    };
    let context = ErrorContext {
        error: error.into(),
        header_size: 0,
    };
    let result = rejection(&easy, &context, None).wait(true);
    assert_exception(result, class, others, &request, response);
}

#[test]
fn test_creates_connect_timeout_exception_for_connect_timeout() {
    let error = "Connection timeout after 5003 ms";
    assert_timeout(error, None, CONNECT_TIMEOUT, &[PSR_REQUEST]);
}

#[test]
fn test_creates_network_timeout_exception_for_generic_curl_timeout_message() {
    let others = [CONNECT_TIMEOUT, CONNECT];
    assert_timeout("Timeout was reached", None, NETWORK_TIMEOUT, &others);
}

#[test]
fn test_classifies_connect_timeout_errors() {
    for error in [
        "Connection timed out after 5003 milliseconds",
        "Connection timeout after 5003 ms",
        "Connection time-out",
        "Resolving timed out after 5000 milliseconds",
        "Failed to resolve 'example.com' with timeout after 1000 ms",
        "name lookup timed out",
        "Proxy CONNECT aborted due to timeout",
        "SSL connection timeout",
    ] {
        assert!(is_connect_timeout_error(error.as_bytes()), "{error}");
    }
    for error in [
        "Operation timed out after 30000 milliseconds with 0 bytes received",
        "Operation too slow. Less than 10 bytes/sec transferred the last 30 seconds",
        "Timeout was reached",
        "",
    ] {
        assert!(!is_connect_timeout_error(error.as_bytes()), "{error}");
    }
}

#[test]
fn test_creates_response_timeout_exception_with_response() {
    let errno = CURLE_OPERATION_TIMEOUTED;
    assert_error(
        errno,
        Some(&response(200)),
        RESPONSE_TIMEOUT,
        &[PSR_NETWORK],
    );
}

#[test]
fn test_response_timeout_wins_over_connect_timeout_looking_curl_message() {
    let error = "Connection timed out after 5003 milliseconds";
    assert_timeout(
        error,
        Some(&response(200)),
        RESPONSE_TIMEOUT,
        &[PSR_NETWORK],
    );
}

const CUT_OFF: &str =
    "cURL error 0: The connection closed before a complete response header block was received";

/// Runs the transfer with another `CURLOPT_HEADERFUNCTION`: libcurl counts
/// header bytes that the handle never sees, as with a proxy's CONNECT
/// reply.
fn run_without_headers(request: &Request, body_bytes: i64) -> Throws<Value> {
    let factory = factory(1);
    let easy = factory.create(request, &PhpArray::new()).unwrap();
    let handle = easy.lock().handle().unwrap().clone();
    let count = php::callable(|arguments| {
        let Value::String(line) = &arguments[1] else {
            panic!("no header line");
        };
        Ok(Value::Int(line.as_bytes().len().try_into().unwrap()))
    });
    let option = CURLOPT_HEADERFUNCTION;
    assert!(php_curl::curl_setopt(&handle, option, &count).unwrap());
    php_curl::curl_exec(&handle).unwrap();
    if body_bytes > 0 {
        easy.lock().response_body_bytes = body_bytes;
    }
    finish(&no_retry, &easy, &factory)
}

#[test]
fn test_does_not_retry_when_headers_kept_from_the_header_callback_were_received() {
    let server = Server::start();
    server.enqueue(&[response(204)]);
    let url = format!("http://127.0.0.1:{}/", server.port());
    let request = new_request("PUT", &url, &[], Some("test".into()));
    expect_thrown(run_without_headers(&request, 0), NETWORK, CUT_OFF);
}

#[test]
fn test_reply_delivered_as_body_after_kept_headers_is_request_exception() {
    let server = Server::start();
    server.enqueue(&[response(204)]);
    let request = get(&format!("http://127.0.0.1:{}/", server.port()));
    let class = "GuzzleHttp\\Exception\\RequestException";
    // libcurl before 7.66.0 delivers a reply that is not HTTP as a body
    expect_thrown(run_without_headers(&request, 21), class, CUT_OFF);
}
