//! The tests of StreamHandlerTest.php on the kinds of transport errors,
//! request body failures, protocol versions and `multiplex`.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use guzzle_psr7::Request;
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::utils::{StreamSource, stream_for};
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::exception::{
    CONNECT_EXCEPTION, CONNECT_TIMEOUT_EXCEPTION, NETWORK_EXCEPTION, NETWORK_EXCEPTION_INTERFACE,
    NETWORK_TIMEOUT_EXCEPTION, REQUEST_EXCEPTION_INTERFACE, RESPONSE_EXCEPTION, instance_of,
};
use php2rs_guzzle_guzzle::handler::stream_handler::{
    create_stream_failure_exception, is_connect_timeout_error, is_connection_error,
    is_network_error, is_no_response_error, is_send_error,
};
use php2rs_guzzle_guzzle::multiplexing;
use php2rs_guzzle_guzzle::php::to_thrown;
use php2rs_guzzle_guzzle::transfer_stats::as_transfer_stats;
use psr_http_message::{RequestInterface as _, ResponseInterface as _, Stream};
use rstest::rstest;

use super::{
    REQUEST_EXCEPTION, assert_request_exception, default_handler, queue_res, request,
    request_with_body, run, send, url,
};
use crate::server::Server;
use crate::support::{
    Calls, arr, expect_thrown, same_object, same_request, throwable, thrown_message,
    transfer_exception,
};

#[test]
fn test_classifies_stream_timeout_errors() {
    assert!(is_connect_timeout_error(
        b"fopen(): SSL: Handshake timed out"
    ));
    assert!(is_connect_timeout_error(
        b"fopen(): Failed to open stream: Connection timed out"
    ));
    assert!(is_connect_timeout_error(
        b"fopen(): Failed to open stream: Operation timed out"
    ));
    assert!(is_connect_timeout_error(
        b"stream_socket_client(): Unable to connect to example.test:443 (Operation timed out)"
    ));
    // Windows WSAETIMEDOUT (errno 10060) wording matches for both connect-phase
    // and post-connect send timeouts; the send-error matcher is checked first.
    assert!(is_connect_timeout_error(
        b"A connection attempt failed because the connected party did not properly respond after \
          a period of time, or established connection failed because connected host has failed \
          to respond"
    ));
    assert!(is_connect_timeout_error(
        b"Send of 65536 bytes failed with errno=10060 A connection attempt failed because the \
          connected party did not properly respond after a period of time, or established \
          connection failed because connected host has failed to respond"
    ));
    assert!(!is_connect_timeout_error(b"HTTP request failed!"));
    assert!(!is_connection_error(b"fopen(): SSL: Handshake timed out"));
}

#[test]
fn test_classifies_stream_connection_errors() {
    for message in [
        "php_network_getaddresses: getaddrinfo for example.test failed",
        // PHP 8.0 and older do not name the host.
        "php_network_getaddresses: getaddrinfo failed: Name or service not known",
        "Unable to connect to example.test:80",
        "fopen(): Failed to open stream: Connection refused",
        "fopen(): Failed to open stream: No connection could be made because the target machine \
         actively refused it",
        "Cannot connect to HTTPS server through proxy",
        "Failed to enable crypto",
        "fopen(): Failed to open stream: Network is unreachable",
        "fopen(): Failed to open stream: No route to host",
        "fopen(): Failed to open stream: Host is down",
        "A connection attempt failed because the connected party did not properly respond after a \
         period of time",
    ] {
        assert!(is_connection_error(message.as_bytes()), "{message}");
    }
    assert!(!is_connection_error(b"HTTP request failed!"));
    // PHP 8.5 and older quote the URL, which must not supply a match.
    assert!(!is_connection_error(
        b"fopen(http://getaddrinfo.example.test/getaddrinfo): Failed to open stream: HTTP request \
          failed!"
    ));
    assert!(!is_connection_error(
        b"fopen(http://example.test/php_network_getaddresses:): Failed to open stream: HTTP \
          request failed!"
    ));
}

#[test]
fn test_classifies_stream_send_errors() {
    assert!(is_send_error(
        b"Send of 65536 bytes failed with errno=110 Connection timed out"
    ));
    assert!(is_send_error(
        b"Send of 8192 bytes failed with errno=60 Operation timed out"
    ));
    assert!(!is_send_error(
        b"fopen(): Failed to open stream: Connection timed out"
    ));
    assert!(!is_send_error(b"HTTP request failed!"));
}

#[test]
fn test_classifies_stream_network_errors() {
    // PHP reports a request that got no response this way.
    assert!(is_network_error(
        b"fopen(http://example.test/): Failed to open stream: HTTP request failed!"
    ));
    assert!(is_network_error(b"SSL: Connection reset by peer"));
    assert!(is_network_error(b"SSL: Broken pipe"));
    // OpenSSL 3.0+ reports a peer closing the connection without close_notify this way.
    assert!(is_network_error(
        b"SSL operation failed with code 1. OpenSSL Error messages: error:0A000126:SSL \
          routines::unexpected eof while reading"
    ));
    // A bare connect-phase reset (no "SSL:" prefix) is not a network error.
    assert!(!is_network_error(
        b"fopen(): Failed to open stream: Connection reset by peer"
    ));
    assert!(!is_network_error(
        b"fopen(): Failed to open stream: Connection refused"
    ));
}

#[test]
fn test_classifies_stream_no_response_errors() {
    assert!(is_no_response_error(
        b"Error creating resource: [message] fopen(http://example.test/): Failed to open stream: \
          HTTP request failed!; [file] StreamHandler.php; [line] 1"
    ));
    // A failure with a cause of its own is never judged by the clock.
    assert!(!is_no_response_error(
        b"Error creating resource: [message] fopen(): SSL operation failed with code 5; [file] \
          StreamHandler.php; [line] 1; [message] fopen(https://example.test/): Failed to open \
          stream: HTTP request failed!; [file] StreamHandler.php; [line] 1"
    ));
    assert!(!is_no_response_error(
        b"Error creating resource: [message] fopen(http://example.test/): Failed to open stream: \
          Connection refused; [file] StreamHandler.php; [line] 1"
    ));
}

/// `createStreamFailureException($message, $streamErrorCodes)`.
fn failure(message: &str, stream_error_codes: &[&str]) -> Value {
    let request = request("GET", "http://example.com", &[]);
    let previous = throwable("RuntimeException", message);
    create_stream_failure_exception(message.as_bytes(), &request, previous, stream_error_codes)
}

#[test]
fn test_classifies_direct_structured_ssl_unsupported_error() {
    let e = failure("stream failed", &["SslNotSupported"]);

    assert!(instance_of(&e, CONNECT_EXCEPTION));
    assert!(!instance_of(&e, CONNECT_TIMEOUT_EXCEPTION));
}

#[test]
fn test_timeout_message_takes_precedence_over_direct_ssl_unsupported_code() {
    let e = failure("Operation timed out", &["SslNotSupported"]);

    assert!(instance_of(&e, CONNECT_TIMEOUT_EXCEPTION));
}

#[test]
fn test_classifies_structured_stream_network_error_before_timeout_message() {
    let e = failure("Operation timed out", &["NetworkSendFailed"]);

    assert!(instance_of(&e, NETWORK_TIMEOUT_EXCEPTION));
    assert!(!instance_of(&e, CONNECT_TIMEOUT_EXCEPTION));
}

#[test]
fn test_classifies_structured_stream_send_error_as_network_error() {
    let e = failure("stream failed", &["NetworkSendFailed"]);

    assert!(instance_of(&e, NETWORK_EXCEPTION));
    assert!(!instance_of(&e, NETWORK_TIMEOUT_EXCEPTION));
}

#[test]
fn test_classifies_structured_stream_certificate_policy_error_as_connection_error() {
    let e = failure(
        "Could not get peer certificate; Failed to enable crypto",
        &["NetworkRecvFailed", "ProtocolError"],
    );

    assert!(instance_of(&e, CONNECT_EXCEPTION));
    assert!(!instance_of(&e, CONNECT_TIMEOUT_EXCEPTION));
}

#[test]
fn test_ignores_generic_structured_stream_open_error() {
    let e = failure("stream failed", &["OpenFailed"]);

    assert!(instance_of(&e, REQUEST_EXCEPTION));
    assert!(!instance_of(&e, NETWORK_EXCEPTION_INTERFACE));
}

#[test]
fn test_classifies_collapsed_proxy_tls_failure_by_message() {
    let e = failure(
        "Failed to open stream: Cannot connect to HTTPS server through proxy",
        &["OpenFailed"],
    );

    assert!(instance_of(&e, CONNECT_EXCEPTION));
    assert!(!instance_of(&e, CONNECT_TIMEOUT_EXCEPTION));
}

/// A body of unknown size whose `__toString()` throws `previous`.
fn body_whose_contents_throw(data: &str, previous: &Value) -> StreamSource {
    let previous = previous.clone();
    let stream = stream_for(StreamSource::from(data), &PhpArray::new()).unwrap();
    let methods = FnMethods::new()
        .get_size(|| Ok(None))
        .to_string(move || Err(to_thrown(&previous)));
    StreamSource::from(FnStream::decorate(&stream, methods) as Stream)
}

/// The request of the exception is a copy of `request`.
#[track_caller]
fn assert_same_method_and_uri(request: &Request, e: &Value) {
    let exception_request = transfer_exception(e).get_request();
    assert_eq!(request.get_method(), exception_request.get_method());
    assert_eq!(
        request.get_uri().to_php_string(),
        exception_request.get_uri().to_php_string()
    );
}

#[test]
fn test_rejects_request_exception_when_request_body_read_times_out() {
    let server = Server::start();
    let handler = default_handler();
    let previous = throwable(
        "GuzzleHttp\\Psr7\\Exception\\TimeoutException",
        "Unable to read stream contents: timed out",
    );
    let body = body_whose_contents_throw("data", &previous);
    let request = request_with_body("PUT", &url(&server), &PhpArray::new(), body);
    let stats = Calls::new();

    let options = arr([("on_stats", stats.returning(Value::Null))]);
    let e = expect_thrown(run(&handler, &request, &options), REQUEST_EXCEPTION, "");
    assert_same_method_and_uri(&request, &e);
    assert_eq!(
        thrown_message(&e),
        "Timed out while reading the request body"
    );
    assert!(same_object(
        &previous,
        transfer_exception(&e).get_previous()
    ));
    assert!(instance_of(&e, REQUEST_EXCEPTION_INTERFACE));
    assert!(!instance_of(&e, NETWORK_EXCEPTION_INTERFACE));
    assert!(!instance_of(&e, RESPONSE_EXCEPTION));

    assert_eq!(stats.count(), 1);
    let stats = stats.argument(0, 0);
    let stats = as_transfer_stats(&stats).unwrap();
    assert!(!stats.has_response());
    let exception_request = transfer_exception(&e).get_request();
    assert_eq!(
        exception_request.get_method(),
        stats.get_request().get_method()
    );
    assert_eq!(
        exception_request.get_uri().to_php_string(),
        stats.get_request().get_uri().to_php_string()
    );
    assert!(same_object(&e, Some(stats.get_handler_error_data())));
}

#[test]
fn test_request_body_read_failure_uses_fallback_message_when_message_empty() {
    let server = Server::start();
    let handler = default_handler();
    let previous = throwable("RuntimeException", "");
    let body = body_whose_contents_throw("data", &previous);
    let request = request_with_body("PUT", &url(&server), &PhpArray::new(), body);

    let e = expect_thrown(
        run(&handler, &request, &PhpArray::new()),
        REQUEST_EXCEPTION,
        "",
    );
    assert_same_method_and_uri(&request, &e);
    assert_eq!(thrown_message(&e), "Failed to read the request body");
    assert!(same_object(
        &previous,
        transfer_exception(&e).get_previous()
    ));
}

/// `transportLookingRequestBodyFailureMessageProvider()`.
#[rstest]
#[case::connect_timeout("Operation timed out")]
#[case::fopen_connect_timeout("fopen(): Failed to open stream: Connection timed out")]
#[case::send_timeout("Send of 65536 bytes failed with errno=110 Connection timed out")]
#[case::send_failure("Send of 65536 bytes failed with errno=104 Connection reset by peer")]
#[case::windows_timeout(
    "A connection attempt failed because the connected party did not properly respond after a \
     period of time, or established connection failed because connected host has failed to respond"
)]
#[case::windows_send_timeout(
    "Send of 65536 bytes failed with errno=10060 A connection attempt failed because the \
     connected party did not properly respond after a period of time, or established connection \
     failed because connected host has failed to respond"
)]
#[case::no_response("fopen(): Failed to open stream: HTTP request failed!")]
#[case::tls_reset("SSL: Connection reset by peer")]
#[case::unexpected_eof(
    "SSL operation failed with code 1. OpenSSL Error messages: error:0A000126:SSL \
     routines::unexpected eof while reading"
)]
#[case::handshake_eof(
    "SSL operation failed with code 1. OpenSSL Error messages: error:0A000126:SSL \
     routines::unexpected eof while reading. Failed to enable crypto"
)]
fn test_request_body_failure_is_not_repromoted_to_network_exception_by_message(
    #[case] message: &str,
) {
    let server = Server::start();
    let handler = default_handler();
    let previous = throwable("RuntimeException", message);
    let body = body_whose_contents_throw("x", &previous);
    let request = request_with_body("PUT", &url(&server), &PhpArray::new(), body);

    let e = expect_thrown(
        run(&handler, &request, &PhpArray::new()),
        REQUEST_EXCEPTION,
        "",
    );
    assert_same_method_and_uri(&request, &e);
    assert_eq!(thrown_message(&e), message);
    assert!(same_object(
        &previous,
        transfer_exception(&e).get_previous()
    ));
    assert!(instance_of(&e, REQUEST_EXCEPTION_INTERFACE));
    assert!(!instance_of(&e, RESPONSE_EXCEPTION));
    assert!(!instance_of(&e, NETWORK_EXCEPTION_INTERFACE));
}

/// `new Request('GET', $uri, [], null, $version)`.
fn request_in(uri: &str, version: &str) -> Request {
    Request::new(b"GET", uri, &PhpArray::new(), None, version.as_bytes()).unwrap()
}

#[test]
fn test_rejects_http3() {
    let handler = default_handler();
    let request = request_in("https://example.com", "3.0");

    let message = "HTTP/3.0 is not supported by the stream handler.";
    let e = assert_request_exception(&handler, &request, &PhpArray::new(), message);
    assert!(same_request(&request, transfer_exception(&e).get_request()));
    assert_eq!(thrown_message(&e), message);
}

/// `requiredMultiplexProvider()`.
#[rstest]
#[case::require_eager(multiplexing::REQUIRE_EAGER)]
#[case::require_wait(multiplexing::REQUIRE_WAIT)]
fn test_rejects_required_multiplex(#[case] multiplex: &str) {
    let handler = default_handler();
    let request = request_in("https://example.com", "2.0");

    let message = "The stream handler cannot guarantee a multiplexed protocol; required \
                   multiplexing needs a cURL handler.";
    let options = arr([("multiplex", Value::from(multiplex))]);
    let e = assert_request_exception(&handler, &request, &options, message);
    assert!(same_request(&request, transfer_exception(&e).get_request()));
    assert_eq!(thrown_message(&e), message);
}

/// `invalidMultiplexProvider()`.
#[rstest]
#[case::bool_true(Value::Bool(true))]
#[case::bool_false(Value::Bool(false))]
#[case::int(Value::Int(1))]
#[case::unknown_string(Value::from("always"))]
fn test_rejects_invalid_multiplex_values(#[case] value: Value) {
    let server = Server::start();
    let handler = default_handler();

    let message = "The \"multiplex\" option must be null or a GuzzleHttp\\Multiplexing::* constant";
    let request = request("GET", &url(&server), &[]);
    let result = handler.invoke(&request, &arr([("multiplex", value)]));
    expect_thrown(result, "InvalidArgumentException", message);
}

/// `multiplexNoneHttp1Provider()`.
#[rstest]
#[case::http_1_0("1.0")]
#[case::http_1_1("1.1")]
fn test_allows_multiplex_none_as_request_option(#[case] version: &str) {
    let server = queue_res();
    let handler = default_handler();

    // Multiplexing::NONE is trivially satisfied: the stream handler sends
    // one HTTP/1.x request per connection and never multiplexes.
    let options = arr([("multiplex", Value::from(multiplexing::NONE))]);
    let response = send(&handler, &request_in(&url(&server), version), &options);

    assert_eq!(response.get_status_code(), 200);
}

#[test]
fn test_multiplex_none_fails_on_the_protocol_support_check_for_http2() {
    let server = Server::start();
    let handler = default_handler();

    // NONE passes the multiplex validation; the request then fails with
    // the handler's pre-existing unsupported-protocol error.
    let options = arr([("multiplex", Value::from(multiplexing::NONE))]);
    let message = "HTTP/2 is not supported by the stream handler.";
    assert_request_exception(&handler, &request_in(&url(&server), "2"), &options, message);
}

/// `hintMultiplexProvider()`.
#[rstest]
#[case::eager(multiplexing::EAGER)]
#[case::wait(multiplexing::WAIT)]
fn test_ignores_hint_multiplex(#[case] multiplex: &str) {
    let server = queue_res();
    let handler = default_handler();

    let options = arr([("multiplex", Value::from(multiplex))]);
    let response = send(&handler, &request("GET", &url(&server), &[]), &options);

    assert_eq!(response.get_status_code(), 200);
}

#[test]
fn test_rejects_non_callable_on_stats() {
    let handler = default_handler();

    let request = request("GET", "http://example.com", &[]);
    let result = handler.invoke(&request, &arr([("on_stats", Value::Bool(false))]));
    expect_thrown(
        result,
        "InvalidArgumentException",
        "on_stats must be callable",
    );
}
