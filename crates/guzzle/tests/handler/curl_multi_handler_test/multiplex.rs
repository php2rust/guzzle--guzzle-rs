//! The `multiplex` option of the handler and of its requests.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlMultiHandlerTest.php

use std::sync::Arc;

use guzzle_promises::PromiseRef;
use guzzle_promises::exception::Throws;
use guzzle_psr7::Request;
use php2rs_compatibility_tools::curl::constants::{
    CURL_VERSION_HTTP2, CURL_VERSION_HTTP3, CURLAUTH_DIGEST, CURLMOPT_PIPELINING,
    CURLOPT_FRESH_CONNECT, CURLOPT_HTTPAUTH, CURLOPT_PIPEWAIT,
};
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::handler::curl_factory::FactoryObject;
use php2rs_guzzle_guzzle::handler::curl_version::set_version_info;
use php2rs_guzzle_guzzle::multiplexing;
use rstest::rstest;

use super::{
    Handler, INVALID_ARGUMENT, URL, assert_rejected, change_capture, curl, curl_multi,
    curl_version, default_handler, handler, is_rejected, send_plain, server, url,
};
use crate::handler::recording::{Events, recording_factory};
use crate::support::{arr, expect_thrown, status, strings};

const HANDLER_CONFLICT: &str = "The \"multiplex\" request option cannot be combined with a CurlMultiHandler whose \
     \"multiplex\" option is Multiplexing::NONE; remove the handler option or set the request \
     option to \"eager\".";
const ONLY_HTTP_1: &str = "The \"multiplex\" request option can only be Multiplexing::NONE for an HTTP/1.x request on \
     a CurlMultiHandler that permits multiplexing; set the \"multiplex\" client or \
     CurlMultiHandler constructor option to Multiplexing::NONE to disable multiplexing for \
     every transfer, or send the request with its \"version\" option set to \"1.1\".";

fn multiplex(mode: &str) -> PhpArray {
    strings(&[("multiplex", mode)])
}

/// `new CurlMultiHandler(['multiplex' => Multiplexing::NONE])`.
fn none_handler() -> Handler {
    handler(&multiplex(multiplexing::NONE))
}

/// `$handler(new Request('GET', $uri, $headers, null, $version), $options)`.
fn send_version(
    handler: &Handler,
    uri: &str,
    version: &str,
    options: &PhpArray,
) -> Throws<PromiseRef> {
    let headers = PhpArray::new();
    let request = Request::new(b"GET", uri, &headers, None, version.as_bytes());
    handler.invoke(&request.unwrap(), options)
}

/// The handler answers a request with 200.
#[track_caller]
fn assert_sends(handler: &Handler, version: &str, options: &PhpArray) {
    let server = server(1);
    let promise = send_version(handler, &url(&server), version, options).unwrap();
    assert_eq!(status(&promise.wait(true).unwrap()), 200);
}

#[track_caller]
fn assert_refused(handler: &Handler, version: &str, options: &PhpArray, message: &str) {
    let result = send_version(handler, URL, version, options);
    expect_thrown(result, INVALID_ARGUMENT, message);
}

#[rstest]
#[case::eager(multiplexing::EAGER.into(), None)]
#[case::wait(multiplexing::WAIT.into(), None)]
#[case::require_eager(multiplexing::REQUIRE_EAGER.into(), None)]
#[case::require_wait(multiplexing::REQUIRE_WAIT.into(), None)]
#[case::bool_true(Value::Bool(true), Some("bool"))]
#[case::int(Value::Int(1), Some("int"))]
#[case::unknown_string("never".into(), Some("string"))]
fn test_rejects_invalid_handler_multiplex_values(
    #[case] value: Value,
    #[case] received: Option<&str>,
) {
    let message = received.map_or_else(
        || {
            "The \"multiplex\" CurlMultiHandler option only accepts Multiplexing::NONE; the \
             eager, wait, and required modes are request options."
                .to_owned()
        },
        |received| {
            format!(
                "The \"multiplex\" CurlMultiHandler option must be null or Multiplexing::NONE; \
                 received {received}."
            )
        },
    );
    assert_rejected(&arr([("multiplex", value)]), &[&message]);
}

#[test]
fn test_multiplex_none_disables_pipelining_on_the_multi_handle() {
    assert_sends(&none_handler(), "1.1", &PhpArray::new());
    assert_eq!(curl_multi(CURLMOPT_PIPELINING), Some(Value::Int(0)));
}

#[test]
fn test_multiplex_none_allows_default_wait_requests() {
    assert_sends(&none_handler(), "2.0", &PhpArray::new());
    assert_eq!(curl(CURLOPT_PIPEWAIT), Some(Value::Bool(true)));
    assert_eq!(curl_multi(CURLMOPT_PIPELINING), Some(Value::Int(0)));
}

#[test]
fn test_rejects_explicit_wait_on_multiplex_none_handler() {
    let wait = multiplex(multiplexing::WAIT);
    assert_refused(&none_handler(), "2.0", &wait, HANDLER_CONFLICT);
}

#[rstest]
#[case::require_eager(multiplexing::REQUIRE_EAGER)]
#[case::require_wait(multiplexing::REQUIRE_WAIT)]
fn test_rejects_required_multiplex_on_multiplex_none_handler(#[case] mode: &str) {
    curl_version("8.14.0", CURL_VERSION_HTTP2);
    assert_refused(&none_handler(), "2.0", &multiplex(mode), HANDLER_CONFLICT);
    set_version_info(None);
}

#[test]
fn test_multiplex_none_rejection_leaves_handler_usable() {
    let handler = none_handler();
    let wait = multiplex(multiplexing::WAIT);
    assert_refused(&handler, "2.0", &wait, "Multiplexing::NONE");
    assert_sends(&handler, "1.1", &PhpArray::new());
}

/// `'handle_factory' => self::recordingHandleFactory($events)`.
fn recording(events: &Events) -> Value {
    FactoryObject::value(Arc::new(recording_factory(events)))
}

#[rstest]
#[case::http_1_1("1.1")]
#[case::http_2_0("2.0")]
fn test_rejects_multiplex_none_with_custom_handle_factory_on_enabled_handler(
    #[case] version: &str,
) {
    let events = Events::default();
    let handler = handler(&arr([("handle_factory", recording(&events))]));
    assert_refused(
        &handler,
        version,
        &multiplex(multiplexing::NONE),
        "The \"multiplex\" request option can only be Multiplexing::NONE on a CurlMultiHandler \
         with a custom \"handle_factory\" when the handler's own \"multiplex\" option is \
         Multiplexing::NONE, because the guarantee is enforced against the native easy handle \
         the factory controls.",
    );
    events.assert(&["release"]);
}

#[test]
fn test_allows_multiplex_none_with_custom_handle_factory_on_multiplex_none_handler() {
    let options = arr([
        ("multiplex", multiplexing::NONE.into()),
        ("handle_factory", recording(&Events::default())),
    ]);
    assert_sends(&handler(&options), "1.1", &multiplex(multiplexing::NONE));
}

#[test]
fn test_multiplex_none_allows_eager_requests() {
    assert_sends(&none_handler(), "1.1", &multiplex(multiplexing::EAGER));
}

#[test]
fn test_multiplex_none_allows_explicit_wait_for_http11() {
    assert_sends(&none_handler(), "1.1", &multiplex(multiplexing::WAIT));
}

#[test]
fn test_allows_multiplex_none_request_on_multiplex_none_handler() {
    assert_sends(&none_handler(), "1.1", &multiplex(multiplexing::NONE));
    assert_eq!(curl(CURLOPT_FRESH_CONNECT), None);
}

#[test]
fn test_allows_multiplex_none_request_for_http2_on_multiplex_none_handler() {
    let none = multiplex(multiplexing::NONE);
    let promise = send_version(&none_handler(), URL, "2.0", &none).unwrap();
    promise.cancel().unwrap();
    assert!(is_rejected(&promise));
    assert_eq!(curl(CURLOPT_FRESH_CONNECT), None);
}

#[rstest]
#[case::http_1_0("1.0")]
#[case::http_1_1("1.1")]
fn test_allows_multiplex_none_for_http1_without_hardening_on_matcher_safe_runtimes(
    #[case] version: &str,
) {
    curl_version("8.13.0", 0);
    assert_sends(&default_handler(), version, &multiplex(multiplexing::NONE));
    set_version_info(None);
    assert_eq!(curl(CURLOPT_FRESH_CONNECT), None);
}

#[rstest]
#[case::below_7_77_0("7.76.0")]
#[case::regression_window_from_8_11_0_to_8_12_1("8.12.1")]
fn test_hardens_multiplex_none_for_http1_on_matcher_vulnerable_runtimes(#[case] version: &str) {
    curl_version(version, 0);
    assert_sends(&default_handler(), "1.1", &multiplex(multiplexing::NONE));
    set_version_info(None);
    assert_eq!(curl(CURLOPT_FRESH_CONNECT), Some(Value::Bool(true)));
}

#[test]
fn test_multiplex_none_fails_closed_when_fresh_connect_cannot_be_applied() {
    curl_version("7.76.0", 0);
    let handler = default_handler();
    change_capture(|capture| capture.setopt_fail = Some(CURLOPT_FRESH_CONNECT));
    let message = "Unable to set cURL option CURLOPT_FRESH_CONNECT.";
    assert_refused(&handler, "1.1", &multiplex(multiplexing::NONE), message);
    change_capture(|capture| capture.setopt_fail = None);
    set_version_info(None);

    let server = server(1);
    let response = send_plain(&handler, &url(&server)).wait(true).unwrap();
    assert_eq!(status(&response), 200);
}

#[rstest]
#[case::version_2("2")]
#[case::version_2_0("2.0")]
fn test_rejects_multiplex_none_for_http2_on_multiplexing_handler(#[case] version: &str) {
    let none = multiplex(multiplexing::NONE);
    assert_refused(&default_handler(), version, &none, ONLY_HTTP_1);
}

#[test]
fn test_rejects_multiplex_none_for_proxied_http3_on_multiplexing_handler() {
    curl_version("8.14.0", CURL_VERSION_HTTP3);
    let options = strings(&[
        ("multiplex", multiplexing::NONE),
        ("proxy", "http://127.0.0.1:8125"),
    ]);
    let result = send_version(&default_handler(), "https://example.com", "3", &options);
    set_version_info(None);
    expect_thrown(result, INVALID_ARGUMENT, ONLY_HTTP_1);
}

#[test]
fn test_rejects_multiplex_none_with_raw_http_auth() {
    let mut curl = PhpArray::new();
    curl.insert(CURLOPT_HTTPAUTH, Value::Int(CURLAUTH_DIGEST));
    let options = arr([
        ("multiplex", multiplexing::NONE.into()),
        ("curl", Value::Array(curl)),
    ]);
    assert_refused(
        &default_handler(),
        "1.1",
        &options,
        "The \"multiplex\" request option cannot be Multiplexing::NONE combined with the raw \
         CURLOPT_HTTPAUTH cURL option on a CurlMultiHandler that permits multiplexing; remove \
         the raw option, or set the \"multiplex\" client or CurlMultiHandler constructor option \
         to Multiplexing::NONE.",
    );
}

#[rstest]
#[case::lowercase("100-continue")]
#[case::canonical_case("100-Continue")]
#[case::uppercase("100-CONTINUE")]
#[case::surrounding_whitespace(" 100-continue\t")]
#[case::composite_value("foo, 100-continue")]
fn test_rejects_multiplex_none_with_expect_continue_header(#[case] expect: &str) {
    let headers = strings(&[("Expect", expect)]);
    let request = Request::new(b"GET", URL, &headers, None, b"1.1").unwrap();
    expect_thrown(
        default_handler().invoke(&request, &multiplex(multiplexing::NONE)),
        INVALID_ARGUMENT,
        "The \"multiplex\" request option cannot be Multiplexing::NONE for a request carrying \
         an \"Expect: 100-continue\" header on a CurlMultiHandler that permits multiplexing; \
         remove the explicitly supplied \"Expect\" header, set the \"expect\" request option to \
         false to prevent it being added automatically, or set the \"multiplex\" client or \
         CurlMultiHandler constructor option to Multiplexing::NONE.",
    );
}
