//! The options of the constructor and of `curl_multi_setopt()`.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlMultiHandlerTest.php

use guzzle_promises::PromiseRef;
use php2rs_compatibility_tools::curl::constants::{
    CURLMOPT_MAX_HOST_CONNECTIONS, CURLMOPT_MAX_TOTAL_CONNECTIONS, CURLMOPT_MAXCONNECTS,
    CURLMOPT_PIPELINING,
};
use php2rs_compatibility_tools::value::{Key, PhpArray, Value};
use php2rs_guzzle_guzzle::handler::clock;
use php2rs_guzzle_guzzle::handler::curl_factory::CurlFactoryInterface as _;
use rstest::rstest;

use super::{
    Handler, INVALID_ARGUMENT, URL, assert_no_requests, assert_rejected, change_capture,
    curl_multi, default_handler, handler, has_multi_handle, is_rejected, only_id, send_delayed,
    send_plain, server, url,
};
use crate::support::{
    arr, expect_thrown, get, previous_class, status, strings, transfer_exception,
};

/// `['options' => [$option => $value]]`.
fn raw(option: impl Into<Key>, value: impl Into<Value>) -> PhpArray {
    let mut options = PhpArray::new();
    options.insert(option, value.into());
    arr([("options", Value::Array(options))])
}

fn caps() -> PhpArray {
    arr([
        ("max_host_connections", Value::Int(2)),
        ("max_total_connections", Value::Int(5)),
    ])
}

/// `self::initMultiHandle($handler)` throws.
#[track_caller]
fn assert_init_fails(handler: &Handler, messages: &[&str]) -> Value {
    let mut thrown = Value::Null;
    for message in messages {
        thrown = expect_thrown(handler.multi_handle(), INVALID_ARGUMENT, message);
    }
    assert!(!has_multi_handle(handler));
    thrown
}

/// With the option working again, the handler makes its multi handle.
#[track_caller]
fn assert_init_works_again(handler: &Handler) {
    change_capture(|capture| capture.multi_setopt_fail = None);
    handler.multi_handle().unwrap();
    assert!(has_multi_handle(handler));
}

#[test]
fn test_can_add_custom_curl_options() {
    let server = server(1);
    let handler = handler(&raw(CURLMOPT_MAXCONNECTS, 5_i64));
    send_plain(&handler, &url(&server));
    assert_eq!(curl_multi(CURLMOPT_MAXCONNECTS), Some(Value::Int(5)));
}

#[test]
fn test_rejects_non_callable_on_trailers_before_transfer() {
    let options = strings(&[("on_trailers", "not-a-function")]);
    expect_thrown(
        default_handler().invoke(&get(URL), &options),
        INVALID_ARGUMENT,
        "on_trailers must be callable",
    );
}

#[test]
fn test_time_to_next_does_not_truncate_sub_second_delay() {
    let handler = default_handler();
    handler.state().delays.insert(1, clock::now() + 0.5);
    assert!(handler.time_to_next() > 100_000);
}

#[test]
fn test_time_to_next_clamps_oversized_delays() {
    let handler = default_handler();
    handler.state().delays.insert(1, clock::now() + 1.0e15);
    assert_eq!(handler.time_to_next(), i64::MAX);
}

#[test]
fn test_can_add_connection_cap_options() {
    let handler = handler(&caps());
    handler.multi_handle().unwrap();
    assert_eq!(
        curl_multi(CURLMOPT_MAX_HOST_CONNECTIONS),
        Some(Value::Int(2))
    );
    assert_eq!(
        curl_multi(CURLMOPT_MAX_TOTAL_CONNECTIONS),
        Some(Value::Int(5))
    );
}

#[rstest]
#[case::zero(Value::Int(0))]
#[case::negative(Value::Int(-1))]
#[case::float(Value::Float(1.0))]
#[case::string(Value::from("1"))]
fn test_rejects_invalid_connection_cap_options(
    #[values("max_host_connections", "max_total_connections")] option: &str,
    #[case] value: Value,
) {
    let message = format!("{option} must be a positive integer.");
    assert_rejected(&arr([(option, value)]), &[&message]);
}

#[rstest]
#[case::max_host_connections(
    "max_host_connections",
    "CURLMOPT_MAX_HOST_CONNECTIONS",
    CURLMOPT_MAX_HOST_CONNECTIONS
)]
#[case::max_total_connections(
    "max_total_connections",
    "CURLMOPT_MAX_TOTAL_CONNECTIONS",
    CURLMOPT_MAX_TOTAL_CONNECTIONS
)]
fn test_rejects_raw_connection_cap_curl_multi_options(
    #[case] option: &str,
    #[case] constant: &str,
    #[case] value: i64,
) {
    let passing = format!("Passing {constant}");
    let instead =
        format!("Use the \"{option}\" client option or cURL multi handler option instead.");
    assert_rejected(&raw(value, 2_i64), &[&passing, &instead]);
}

#[test]
fn test_throws_when_curl_multi_option_cannot_be_applied() {
    let handler = handler(&raw(CURLMOPT_MAXCONNECTS, 5_i64));
    change_capture(|capture| capture.multi_setopt_fail = Some(CURLMOPT_MAXCONNECTS));
    let message = "Unable to apply the cURL multi option CURLMOPT_MAXCONNECTS";
    assert_init_fails(&handler, &[message]);
    assert_init_works_again(&handler);
}

#[rstest]
#[case::max_host_connections(
    "max_host_connections",
    "CURLMOPT_MAX_HOST_CONNECTIONS",
    CURLMOPT_MAX_HOST_CONNECTIONS
)]
#[case::max_total_connections(
    "max_total_connections",
    "CURLMOPT_MAX_TOTAL_CONNECTIONS",
    CURLMOPT_MAX_TOTAL_CONNECTIONS
)]
fn test_fails_closed_when_named_connection_cap_cannot_be_applied(
    #[case] option: &str,
    #[case] constant: &str,
    #[case] value: i64,
) {
    let handler = handler(&arr([(option, Value::Int(2))]));
    change_capture(|capture| capture.multi_setopt_fail = Some(value));
    let message = format!("Unable to apply the cURL multi option {constant}");
    assert_init_fails(&handler, &[&message, "rejected by the runtime libcurl"]);
    assert_init_works_again(&handler);
    assert_eq!(curl_multi(value), Some(Value::Int(2)));
}

#[test]
fn test_multiplex_none_fails_closed_when_pipelining_cannot_be_applied() {
    let handler = handler(&strings(&[("multiplex", "none")]));
    change_capture(|capture| capture.multi_setopt_fail = Some(CURLMOPT_PIPELINING));
    let message = "Unable to apply the cURL multi option CURLMOPT_PIPELINING";
    assert_init_fails(&handler, &[message, "rejected by the runtime libcurl"]);
    assert_init_works_again(&handler);
    assert_eq!(curl_multi(CURLMOPT_PIPELINING), Some(Value::Int(0)));
}

#[test]
fn test_wraps_curl_multi_option_throwable() {
    let handler = handler(&raw(CURLMOPT_MAXCONNECTS, 5_i64));
    change_capture(|capture| capture.multi_setopt_throw = Some(CURLMOPT_MAXCONNECTS));
    let message = "Unable to apply the cURL multi option CURLMOPT_MAXCONNECTS";
    let thrown = assert_init_fails(&handler, &[message]);
    assert_eq!(previous_class(&thrown).as_deref(), Some("RuntimeException"));
}

#[test]
fn test_public_request_cleans_up_when_curl_multi_option_cannot_be_applied() {
    let server = server(1);
    let handler = handler(&raw(CURLMOPT_MAXCONNECTS, 5_i64));
    change_capture(|capture| capture.multi_setopt_fail = Some(CURLMOPT_MAXCONNECTS));
    expect_thrown(
        handler.invoke(&get(&url(&server)), &PhpArray::new()),
        INVALID_ARGUMENT,
        "Unable to apply the cURL multi option CURLMOPT_MAXCONNECTS",
    );
    assert_no_requests(&handler);
    assert!(!has_multi_handle(&handler));

    change_capture(|capture| capture.multi_setopt_fail = None);
    let response = send_plain(&handler, &url(&server)).wait(true).unwrap();
    assert_eq!(status(&response), 200);
}

/// A delayed request whose time has come.
#[track_caller]
fn due(handler: &Handler) -> PromiseRef {
    let promise = send_delayed(handler, URL, 1);
    let id = only_id(handler);
    handler.state().delays.insert(id, clock::now() - 1.0);
    promise
}

#[test]
fn test_delayed_request_cleans_up_when_curl_multi_option_cannot_be_applied() {
    let handler = handler(&raw(CURLMOPT_MAXCONNECTS, 5_i64));
    change_capture(|capture| capture.multi_setopt_fail = Some(CURLMOPT_MAXCONNECTS));
    let promise = due(&handler);
    handler.tick().unwrap();
    assert_no_requests(&handler);
    assert!(!has_multi_handle(&handler));
    assert!(is_rejected(&promise));
}

#[test]
fn test_throws_when_curl_multi_option_name_is_invalid() {
    let server = server(1);
    let handler = handler(&raw("not-a-curlmopt-option", true));
    expect_thrown(
        handler.invoke(&get(&url(&server)), &PhpArray::new()),
        "InvalidArgumentException",
        "Invalid cURL multi option \"not-a-curlmopt-option\".",
    );
}

#[test]
fn test_rejects_unknown_constructor_option() {
    assert_rejected(
        &arr([("unknown", Value::Bool(true))]),
        &["Invalid CurlMultiHandler constructor option \"unknown\"."],
    );
}

#[rstest]
#[case::disable(Value::Int(0))]
#[case::multiplex_mask(Value::Int(2))]
#[case::non_scalar(Value::Array(PhpArray::list([Value::Int(1)])))]
fn test_rejects_raw_pipelining_curl_multi_option(#[case] pipelining: Value) {
    let instead = "Use Multiplexing::NONE via the \"multiplex\" cURL multi handler or client \
                   option to disable multiplexing, or remove the raw option for the runtime \
                   default (multiplexing defaults on from libcurl 7.62, except 7.65.0 and \
                   7.65.1) instead.";
    assert_rejected(
        &raw(CURLMOPT_PIPELINING, pipelining),
        &["Passing CURLMOPT_PIPELINING", instead],
    );
}

#[test]
fn test_sends_request() {
    let server = server(1);
    let response = send_plain(&default_handler(), &url(&server)).wait(true);
    assert_eq!(status(&response.unwrap()), 200);
}

#[test]
fn test_creates_exceptions() {
    let result = send_plain(&default_handler(), "http://localhost:123").wait(true);
    let class = "GuzzleHttp\\Exception\\ConnectException";
    let thrown = expect_thrown(result, class, "cURL error");
    assert!(transfer_exception(&thrown).get_response().is_none());
}

#[test]
fn test_can_set_select_timeout() {
    assert_select_timeout(Value::Int(2), 2.0);
}

#[test]
fn test_can_set_numeric_string_select_timeout() {
    assert_select_timeout("0.5".into(), 0.5);
}

#[test]
fn test_allows_zero_select_timeout() {
    assert_select_timeout(Value::Int(0), 0.0);
}

#[track_caller]
fn assert_select_timeout(timeout: Value, expected: f64) {
    let handler = handler(&arr([("select_timeout", timeout)]));
    assert_eq!(handler.select_timeout().to_bits(), expected.to_bits());
}

#[test]
fn test_rejects_non_numeric_select_timeout() {
    let options = arr([("select_timeout", Value::Array(PhpArray::new()))]);
    assert_rejected(&options, &["select_timeout must be a number of seconds"]);
}

#[rstest]
#[case::negative(Value::Int(-1))]
#[case::positive_infinity(Value::Float(f64::INFINITY))]
#[case::negative_infinity(Value::Float(f64::NEG_INFINITY))]
#[case::not_a_number(Value::Float(f64::NAN))]
#[case::positive_sub_millisecond(Value::Float(0.0005))]
fn test_rejects_invalid_select_timeout_range(#[case] timeout: Value) {
    let message = "select_timeout must be 0 or greater than or equal to 0.001 seconds";
    assert_rejected(&arr([("select_timeout", timeout)]), &[message]);
}

#[rstest]
#[case::default(PhpArray::new(), 50)]
#[case::null(arr([("max_idle_handles", Value::Null)]), 50)]
#[case::disabled(arr([("max_idle_handles", Value::Int(0))]), 0)]
#[case::increased(arr([("max_idle_handles", Value::Int(51))]), 51)]
#[case::shared(
    arr([
        ("max_idle_handles", Value::Int(51)),
        ("transport_sharing", Value::from("handler_prefer")),
    ]),
    51
)]
fn test_max_idle_handles_controls_retention(#[case] options: PhpArray, #[case] expected: usize) {
    let handler = handler(&options);
    let factory = handler.own_factory().unwrap();
    let handles: Vec<_> = (0..=expected)
        .map(|_| factory.create(&get(URL), &PhpArray::new()).unwrap())
        .collect();
    for easy in &handles {
        factory.release(easy).unwrap();
    }
    assert_eq!(factory.idle_handles(), expected);
}

#[rstest]
#[case::negative(Value::Int(-1))]
#[case::float(Value::Float(1.0))]
#[case::string(Value::from("1"))]
fn test_rejects_invalid_max_idle_handles(#[case] value: Value) {
    let message = "max_idle_handles must be a non-negative integer.";
    assert_rejected(&arr([("max_idle_handles", value)]), &[message]);
}
