//! The tests of StreamHandlerTest.php on the context timeout, `verify`,
//! `cert`, `ssl_key`, `crypto_method` and the other TLS options.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamHandlerTest.php

use std::sync::Mutex;

use guzzle_promises::exception::Throws;
use php2rs_compatibility_tools::value::compare::loose_equals;
use php2rs_compatibility_tools::value::stream::stream_context_get_options;
use php2rs_compatibility_tools::value::{Key, PhpArray, Value};
use php2rs_guzzle_guzzle::handler::stream_handler::{
    Notifications, add_default_tls_minimum, add_proxy_tls_maximum, apply_handler_options,
    assert_tls_version_range_for_options,
};
use php2rs_guzzle_guzzle::handler::tls_version::{
    STREAM_CRYPTO_METHOD_TLSV1_0_CLIENT, STREAM_CRYPTO_METHOD_TLSV1_1_CLIENT,
    STREAM_CRYPTO_METHOD_TLSV1_2_CLIENT, STREAM_CRYPTO_METHOD_TLSV1_3_CLIENT,
    STREAM_CRYPTO_PROTO_TLSV1_0, STREAM_CRYPTO_PROTO_TLSV1_1, STREAM_CRYPTO_PROTO_TLSV1_2,
    STREAM_CRYPTO_PROTO_TLSV1_3, set_stream_supports_tls13,
};
use php2rs_guzzle_guzzle::php::as_response;
use psr_http_message::ResponseInterface as _;
use rstest::rstest;

use super::{REQUEST_EXCEPTION, body, default_handler, queue_res, request, run, url};
use crate::support::{arr, expect_thrown, std_class, thrown_message};

/// `__FILE__`.
const FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/handler/stream_handler_test/tls.rs"
);
/// `__DIR__`.
const DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/handler/stream_handler_test"
);

/// `TlsVersion::$streamSupportsTls13` is shared by the tests of this
/// binary: the tests that set it, and the transfers that read it, take
/// turns.
static TLS13: Mutex<()> = Mutex::new(());

/// `getSendResult($opts)`: a streamed GET to the test server.
fn get_send_result(options: PhpArray) -> Throws<Value> {
    let _tls13 = TLS13.lock().unwrap();
    let server = queue_res();
    let mut options = options;
    options.insert("stream", Value::Bool(true));
    run(
        &default_handler(),
        &request("GET", &url(&server), &[]),
        &options,
    )
}

/// The `$wrapper` options of the context of a response's stream.
#[track_caller]
fn context_options(response: &Value, wrapper: &str) -> PhpArray {
    let response = as_response(response).unwrap();
    let options = stream_context_get_options(&body(response).detach().unwrap()).unwrap();
    wrapper_options(&options, wrapper)
}

/// `$context[$wrapper]`.
#[track_caller]
fn wrapper_options(context: &PhpArray, wrapper: &str) -> PhpArray {
    match context.get(&Key::from(wrapper)) {
        Some(Value::Array(options)) => options.clone(),
        other => panic!("{wrapper}: {other:?}"),
    }
}

/// `$options[$name]`.
#[track_caller]
fn option(options: &PhpArray, name: &str) -> Value {
    options
        .get(&Key::from(name))
        .cloned()
        .unwrap_or_else(|| panic!("{name}: {options:?}"))
}

fn has(options: &PhpArray, name: &str) -> bool {
    options.contains_key(&Key::from(name))
}

const fn int(value: i64) -> Value {
    Value::Int(value)
}

/// `['ssl' => $ssl]`, with `['http' => $http]` first when given.
fn context(http: Option<PhpArray>, ssl: PhpArray) -> PhpArray {
    let mut context = PhpArray::new();
    if let Some(http) = http {
        context.insert("http", Value::Array(http));
    }
    context.insert("ssl", Value::Array(ssl));
    context
}

/// `applyDefaultTlsMinimum($uri, $context)`.
fn apply_default_tls_minimum(uri: &str, mut context: PhpArray) -> PhpArray {
    add_default_tls_minimum(&request("GET", uri, &[]), &mut context);
    context
}

/// `applyProxyTlsMaximum($uri, $context)`.
fn apply_proxy_tls_maximum(uri: &str, mut context: PhpArray) -> PhpArray {
    add_proxy_tls_maximum(&request("GET", uri, &[]), &mut context).unwrap();
    context
}

/// `buildHttpsTlsContext($uri, $options)`.
fn build_https_tls_context(uri: &str, options: &PhpArray) -> Throws<PhpArray> {
    let request = request("GET", uri, &[]);
    let mut context = context(None, PhpArray::new());
    let mut params = Notifications::default();
    apply_handler_options(&request, &mut context, options, &mut params)?;
    add_default_tls_minimum(&request, &mut context);
    Ok(context)
}

fn proxied(proxy: &str) -> PhpArray {
    arr([("proxy", Value::from(proxy))])
}

#[test]
fn test_context_timeout_takes_the_idle_timeout_when_the_deadline_is_higher() {
    let res = get_send_result(arr([("stream", Value::Bool(true)), ("timeout", int(200))]));
    let opts = context_options(&res.unwrap(), "http");
    assert!(loose_equals(&int(60), &option(&opts, "timeout")));
}

#[test]
fn test_context_timeout_takes_the_deadline_when_lower_than_the_idle_timeout() {
    let res = get_send_result(arr([
        ("stream", Value::Bool(true)),
        ("timeout", Value::Float(0.5)),
    ]));
    let opts = context_options(&res.unwrap(), "http");
    assert!(loose_equals(&Value::Float(0.5), &option(&opts, "timeout")));
}

#[test]
fn test_context_timeout_takes_the_read_timeout_when_set() {
    let res = get_send_result(arr([
        ("stream", Value::Bool(true)),
        ("read_timeout", int(200)),
    ]));
    let opts = context_options(&res.unwrap(), "http");
    assert!(loose_equals(&int(200), &option(&opts, "timeout")));
}

#[test]
fn test_context_timeout_is_disabled_when_the_read_timeout_is_zero() {
    let res = get_send_result(arr([
        ("stream", Value::Bool(true)),
        ("read_timeout", int(0)),
    ]));
    let opts = context_options(&res.unwrap(), "http");
    assert!(loose_equals(&int(-1), &option(&opts, "timeout")));
}

/// `invalidStreamTimeoutProvider()`.
#[rstest]
#[case("timeout", Value::Float(0.0001))]
#[case("timeout", Value::Int(-1))]
#[case("read_timeout", Value::Float(0.0001))]
#[case("read_timeout", Value::Int(-1))]
fn test_rejects_invalid_stream_timeouts(#[case] name: &str, #[case] value: Value) {
    let message = format!("{name} must be 0 or greater than or equal to 0.001 seconds");
    expect_thrown(
        get_send_result(arr([(name, value)])),
        "InvalidArgumentException",
        &message,
    );
}

#[test]
fn test_verifies_verify_is_valid_if_path() {
    let result = get_send_result(arr([("verify", Value::from("/does/not/exist"))]));
    expect_thrown(
        result,
        REQUEST_EXCEPTION,
        "SSL CA bundle not found: /does/not/exist",
    );
}

#[test]
fn test_verify_can_be_disabled() {
    let handler = get_send_result(arr([("verify", Value::Bool(false))])).unwrap();
    assert!(as_response(&handler).is_some());
}

#[test]
fn test_verifies_cert_if_valid_path() {
    let result = get_send_result(arr([("cert", Value::from("/does/not/exist"))]));
    expect_thrown(
        result,
        REQUEST_EXCEPTION,
        "SSL certificate not found: /does/not/exist",
    );
}

#[test]
fn test_uses_system_default_bundle() {
    let res = get_send_result(arr([("verify", Value::Bool(true))]));
    let opts = context_options(&res.unwrap(), "ssl");
    assert!(!has(&opts, "cafile"));
}

#[test]
fn test_ensures_verify_option_is_valid() {
    let result = get_send_result(arr([("verify", int(10))]));
    expect_thrown(
        result,
        "InvalidArgumentException",
        "Invalid verify request option",
    );
}

#[test]
fn test_ensures_crypto_method_option_is_valid() {
    let result = get_send_result(arr([("crypto_method", int(123))]));
    let message = "Invalid crypto_method request option: unknown version provided";
    expect_thrown(result, "InvalidArgumentException", message);
}

#[test]
fn test_defaults_https_to_tls12_minimum() {
    let context = apply_default_tls_minimum("https://example.com", context(None, PhpArray::new()));

    let ssl = wrapper_options(&context, "ssl");
    assert_eq!(
        option(&ssl, "min_proto_version"),
        int(STREAM_CRYPTO_PROTO_TLSV1_2)
    );
}

#[test]
fn test_does_not_default_tls_minimum_for_http() {
    let context = apply_default_tls_minimum("http://example.com", context(None, PhpArray::new()));

    assert!(!has(&wrapper_options(&context, "ssl"), "min_proto_version"));
}

#[test]
fn test_does_not_default_tls_minimum_when_tls_context_exists() {
    let ssl = arr([("crypto_method", int(STREAM_CRYPTO_METHOD_TLSV1_0_CLIENT))]);
    let context = apply_default_tls_minimum("https://example.com", context(None, ssl));

    assert!(!has(&wrapper_options(&context, "ssl"), "min_proto_version"));
}

/// `testSetsCryptoMethodTls10()` to `testSetsCryptoMethodTls13()`.
#[rstest]
#[case::test_sets_crypto_method_tls10(
    STREAM_CRYPTO_METHOD_TLSV1_0_CLIENT,
    STREAM_CRYPTO_PROTO_TLSV1_0
)]
#[case::test_sets_crypto_method_tls11(
    STREAM_CRYPTO_METHOD_TLSV1_1_CLIENT,
    STREAM_CRYPTO_PROTO_TLSV1_1
)]
#[case::test_sets_crypto_method_tls12(
    STREAM_CRYPTO_METHOD_TLSV1_2_CLIENT,
    STREAM_CRYPTO_PROTO_TLSV1_2
)]
#[case::test_sets_crypto_method_tls13(
    STREAM_CRYPTO_METHOD_TLSV1_3_CLIENT,
    STREAM_CRYPTO_PROTO_TLSV1_3
)]
fn test_sets_crypto_method(#[case] method: i64, #[case] proto: i64) {
    let res = get_send_result(arr([("crypto_method", int(method))]));
    let opts = context_options(&res.unwrap(), "ssl");
    assert_eq!(option(&opts, "min_proto_version"), int(proto));
}

#[test]
fn test_sets_https_crypto_method_tls13() {
    let _tls13 = TLS13.lock().unwrap();
    let options = arr([("crypto_method", int(STREAM_CRYPTO_METHOD_TLSV1_3_CLIENT))]);
    let context = build_https_tls_context("https://example.com", &options).unwrap();

    let ssl = wrapper_options(&context, "ssl");
    assert_eq!(
        option(&ssl, "min_proto_version"),
        int(STREAM_CRYPTO_PROTO_TLSV1_3)
    );
}

#[test]
fn test_rejects_https_crypto_method_tls13_when_tls13_unavailable() {
    let _tls13 = TLS13.lock().unwrap();
    let previous = set_stream_supports_tls13(Some(false));

    let options = arr([("crypto_method", int(STREAM_CRYPTO_METHOD_TLSV1_3_CLIENT))]);
    let result = build_https_tls_context("https://example.com", &options);
    set_stream_supports_tls13(previous);

    let e = expect_thrown(result, REQUEST_EXCEPTION, "");
    assert_eq!(
        thrown_message(&e),
        "Invalid crypto_method request option: TLS 1.3 not supported by your version of PHP"
    );
}

/// `cryptoMethodWithoutTls13Provider()`.
#[rstest]
#[case::tls_1_3_for_http(
    "http://example.com",
    STREAM_CRYPTO_METHOD_TLSV1_3_CLIENT,
    STREAM_CRYPTO_PROTO_TLSV1_3
)]
#[case::tls_1_2_for_https(
    "https://example.com",
    STREAM_CRYPTO_METHOD_TLSV1_2_CLIENT,
    STREAM_CRYPTO_PROTO_TLSV1_2
)]
fn test_allows_crypto_method_when_tls13_unavailable(
    #[case] uri: &str,
    #[case] crypto_method: i64,
    #[case] expected: i64,
) {
    let _tls13 = TLS13.lock().unwrap();
    let previous = set_stream_supports_tls13(Some(false));
    let context = build_https_tls_context(uri, &arr([("crypto_method", int(crypto_method))]));
    set_stream_supports_tls13(previous);

    let ssl = wrapper_options(&context.unwrap(), "ssl");
    assert_eq!(option(&ssl, "min_proto_version"), int(expected));
}

/// `testSetsCryptoMethodMaxTls12()` and `testSetsCryptoMethodMaxTls13()`.
#[rstest]
#[case::test_sets_crypto_method_max_tls12(
    STREAM_CRYPTO_METHOD_TLSV1_2_CLIENT,
    STREAM_CRYPTO_PROTO_TLSV1_2
)]
#[case::test_sets_crypto_method_max_tls13(
    STREAM_CRYPTO_METHOD_TLSV1_3_CLIENT,
    STREAM_CRYPTO_PROTO_TLSV1_3
)]
fn test_sets_crypto_method_max(#[case] method: i64, #[case] proto: i64) {
    let res = get_send_result(arr([("crypto_method_max", int(method))]));

    let opts = context_options(&res.unwrap(), "ssl");

    assert_eq!(option(&opts, "max_proto_version"), int(proto));
}

#[test]
fn test_sets_crypto_method_range_tls10_to_tls11() {
    let res = get_send_result(arr([
        ("crypto_method", int(STREAM_CRYPTO_METHOD_TLSV1_0_CLIENT)),
        (
            "crypto_method_max",
            int(STREAM_CRYPTO_METHOD_TLSV1_1_CLIENT),
        ),
    ]));

    let opts = context_options(&res.unwrap(), "ssl");

    assert_eq!(
        option(&opts, "min_proto_version"),
        int(STREAM_CRYPTO_PROTO_TLSV1_0)
    );
    assert_eq!(
        option(&opts, "max_proto_version"),
        int(STREAM_CRYPTO_PROTO_TLSV1_1)
    );
}

#[test]
fn test_rejects_inverted_crypto_method_range() {
    let result = get_send_result(arr([
        ("crypto_method", int(STREAM_CRYPTO_METHOD_TLSV1_2_CLIENT)),
        (
            "crypto_method_max",
            int(STREAM_CRYPTO_METHOD_TLSV1_1_CLIENT),
        ),
    ]));
    expect_thrown(result, "InvalidArgumentException", "crypto_method_max");
}

#[test]
fn test_crypto_method_max_tls12_keeps_default_https_tls12_minimum() {
    let ssl = arr([("max_proto_version", int(STREAM_CRYPTO_PROTO_TLSV1_2))]);
    let context = apply_default_tls_minimum("https://example.com", context(None, ssl));

    let ssl = wrapper_options(&context, "ssl");
    assert_eq!(
        option(&ssl, "min_proto_version"),
        int(STREAM_CRYPTO_PROTO_TLSV1_2)
    );
    assert_eq!(
        option(&ssl, "max_proto_version"),
        int(STREAM_CRYPTO_PROTO_TLSV1_2)
    );
}

#[test]
fn test_https_crypto_method_max_tls12_request_option_keeps_default_minimum() {
    let options = arr([(
        "crypto_method_max",
        int(STREAM_CRYPTO_METHOD_TLSV1_2_CLIENT),
    )]);
    let context = build_https_tls_context("https://example.com", &options).unwrap();

    let ssl = wrapper_options(&context, "ssl");
    assert_eq!(
        option(&ssl, "min_proto_version"),
        int(STREAM_CRYPTO_PROTO_TLSV1_2)
    );
    assert_eq!(
        option(&ssl, "max_proto_version"),
        int(STREAM_CRYPTO_PROTO_TLSV1_2)
    );
}

#[test]
fn test_rejects_https_crypto_method_max_below_default_minimum() {
    let request = request("GET", "https://example.com", &[]);
    let options = arr([(
        "crypto_method_max",
        int(STREAM_CRYPTO_METHOD_TLSV1_1_CLIENT),
    )]);
    let result = assert_tls_version_range_for_options(&request, &options);
    expect_thrown(result, "InvalidArgumentException", "crypto_method_max");
}

#[test]
fn test_allows_tls13_for_proxied_https() {
    let ssl = arr([("min_proto_version", int(STREAM_CRYPTO_PROTO_TLSV1_2))]);
    let context = context(Some(proxied("tcp://127.0.0.1:8125")), ssl);
    let context = apply_proxy_tls_maximum("https://example.com", context);

    let ssl = wrapper_options(&context, "ssl");
    assert_eq!(
        option(&ssl, "min_proto_version"),
        int(STREAM_CRYPTO_PROTO_TLSV1_2)
    );
    assert_eq!(
        option(&ssl, "max_proto_version"),
        int(STREAM_CRYPTO_PROTO_TLSV1_3)
    );
}

#[test]
fn test_does_not_set_tls_maximum_for_direct_https() {
    let context = context(Some(PhpArray::new()), PhpArray::new());
    let context = apply_proxy_tls_maximum("https://example.com", context);

    assert!(!has(&wrapper_options(&context, "ssl"), "max_proto_version"));
}

#[test]
fn test_does_not_set_tls_maximum_for_proxied_http() {
    let context = context(Some(proxied("tcp://127.0.0.1:8125")), PhpArray::new());
    let context = apply_proxy_tls_maximum("http://example.com", context);

    assert!(!has(&wrapper_options(&context, "ssl"), "max_proto_version"));
}

#[test]
fn test_does_not_set_tls_maximum_for_tls_proxy() {
    let context = context(Some(proxied("tlsv1.2://127.0.0.1:8125")), PhpArray::new());
    let context = apply_proxy_tls_maximum("https://example.com", context);

    assert!(!has(&wrapper_options(&context, "ssl"), "max_proto_version"));
}

#[test]
fn test_does_not_set_tls_maximum_when_tls_context_exists() {
    let ssl = arr([("crypto_method", int(STREAM_CRYPTO_METHOD_TLSV1_2_CLIENT))]);
    let context = context(Some(proxied("tcp://127.0.0.1:8125")), ssl);
    let context = apply_proxy_tls_maximum("https://example.com", context);

    assert!(!has(&wrapper_options(&context, "ssl"), "max_proto_version"));
}

#[test]
fn test_keeps_crypto_method_max_for_proxied_https() {
    let ssl = arr([("max_proto_version", int(STREAM_CRYPTO_PROTO_TLSV1_2))]);
    let context = context(Some(proxied("tcp://127.0.0.1:8125")), ssl);
    let context = apply_proxy_tls_maximum("https://example.com", context);

    let ssl = wrapper_options(&context, "ssl");
    assert_eq!(
        option(&ssl, "max_proto_version"),
        int(STREAM_CRYPTO_PROTO_TLSV1_2)
    );
}

fn crypto_groups() -> Value {
    Value::Array(PhpArray::list([Value::from("X25519MLKEM768")]))
}

#[test]
fn test_rejects_crypto_groups_for_https_requests() {
    let options = arr([("crypto_groups", crypto_groups())]);

    // Without TLS there are no groups to restrict.
    let response = get_send_result(options.clone()).unwrap();
    assert_eq!(as_response(&response).unwrap().get_status_code(), 200);

    let result = run(
        &default_handler(),
        &request("GET", "https://example.com", &[]),
        &options,
    );
    let message =
        "Invalid crypto_groups request option: TLS groups not supported by the stream handler";
    expect_thrown(result, REQUEST_EXCEPTION, message);
}

/// `invalidCryptoGroupsProvider()`.
#[rstest]
#[case::unknown_group(
    arr([("crypto_groups", Value::Array(PhpArray::list([Value::from("?X25519MLKEM768")])))]),
    "Invalid crypto_groups request option: unknown group provided"
)]
#[case::maximum_below_tls_1_3(
    arr([("crypto_groups", crypto_groups()), ("crypto_method_max", int(STREAM_CRYPTO_METHOD_TLSV1_2_CLIENT))]),
    "Invalid crypto_method_max request option: crypto_groups requires TLS 1.3"
)]
fn test_validates_crypto_groups(#[case] options: PhpArray, #[case] message: &str) {
    expect_thrown(
        get_send_result(options),
        "InvalidArgumentException",
        message,
    );
}

/// `conflictingStreamContextProvider()`.
#[rstest]
#[case::http_auto_decode_enabled("http", "auto_decode", Value::Bool(true), "response framing")]
#[case::http_auto_decode_disabled("http", "auto_decode", Value::Bool(false), "response framing")]
#[case::http_content("http", "content", Value::from("body"), "request body")]
#[case::http_follow_location("http", "follow_location", int(1), "allow_redirects")]
#[case::http_header("http", "header", Value::from("X-Test: 1"), "request headers")]
#[case::http_max_redirects("http", "max_redirects", int(5), "allow_redirects")]
#[case::http_method("http", "method", Value::from("POST"), "request method")]
#[case::http_protocol_version(
    "http",
    "protocol_version",
    Value::from("1.0"),
    "request protocol version"
)]
#[case::http_proxy("http", "proxy", Value::from("tcp://proxy.example.com:8125"), "proxy")]
#[case::http_timeout("http", "timeout", int(1), "timeout")]
#[case::ssl_allow_self_signed("ssl", "allow_self_signed", Value::Bool(true), "verify")]
#[case::ssl_cafile("ssl", "cafile", Value::from(FILE), "verify")]
#[case::ssl_capath("ssl", "capath", Value::from(DIR), "verify")]
#[case::ssl_crypto_method(
    "ssl",
    "crypto_method",
    int(STREAM_CRYPTO_METHOD_TLSV1_0_CLIENT),
    "crypto_method"
)]
#[case::ssl_local_cert("ssl", "local_cert", Value::from(FILE), "cert")]
#[case::ssl_local_pk("ssl", "local_pk", Value::from(FILE), "ssl_key")]
#[case::ssl_max_protocol_version(
    "ssl",
    "max_proto_version",
    int(STREAM_CRYPTO_PROTO_TLSV1_2),
    "crypto_method_max"
)]
#[case::ssl_min_protocol_version(
    "ssl",
    "min_proto_version",
    int(STREAM_CRYPTO_PROTO_TLSV1_0),
    "crypto_method"
)]
#[case::ssl_passphrase("ssl", "passphrase", Value::from("secret"), "cert")]
#[case::ssl_peer_name("ssl", "peer_name", Value::from("example.com"), "request URI")]
#[case::ssl_verify_peer("ssl", "verify_peer", Value::Bool(false), "verify")]
#[case::ssl_verify_peer_name("ssl", "verify_peer_name", Value::Bool(false), "verify")]
#[case::stream_error_handler(
    "stream",
    "error_handler",
    Value::from("callback"),
    "stream error handling"
)]
#[case::stream_error_mode("stream", "error_mode", Value::from("error"), "stream error handling")]
#[case::stream_error_store("stream", "error_store", Value::from("none"), "stream error handling")]
fn test_rejects_conflicting_stream_context_options(
    #[case] wrapper: &str,
    #[case] name: &str,
    #[case] value: Value,
    #[case] replacement: &str,
) {
    let stream_context = arr([(wrapper, Value::Array(arr([(name, value)])))]);
    let result = get_send_result(arr([("stream_context", Value::Array(stream_context))]));
    let e = expect_thrown(result, "InvalidArgumentException", "");
    let message = thrown_message(&e);
    assert!(
        message.contains(&format!("stream_context.{wrapper}.{name}")),
        "{message}"
    );
    assert!(
        message.contains("conflicts with Guzzle-managed"),
        "{message}"
    );
    assert!(message.contains(replacement), "{message}");
}

/// `[$path, $password]` or `[$path]`.
fn path_and(password: Option<&str>) -> Value {
    let mut list = vec![Value::from(FILE)];
    list.extend(password.map(Value::from));
    Value::Array(PhpArray::list(list))
}

#[test]
fn test_can_set_password_when_setting_cert() {
    let res = get_send_result(arr([("cert", path_and(Some("foo")))]));
    let opts = context_options(&res.unwrap(), "ssl");
    assert_eq!(option(&opts, "local_cert"), Value::from(FILE));
    assert_eq!(option(&opts, "passphrase"), Value::from("foo"));
}

#[test]
fn test_can_set_cert_with_array_path_only() {
    let res = get_send_result(arr([("cert", path_and(None))]));
    let opts = context_options(&res.unwrap(), "ssl");

    assert_eq!(option(&opts, "local_cert"), Value::from(FILE));
    assert!(!has(&opts, "passphrase"));
}

#[test]
fn test_can_set_cert_type_to_pem() {
    let response = get_send_result(arr([("cert_type", Value::from("pem"))])).unwrap();

    assert_eq!(as_response(&response).unwrap().get_status_code(), 200);
}

#[test]
fn test_rejects_non_pem_cert_type() {
    let result = get_send_result(arr([("cert_type", Value::from("DER"))]));
    let message = "The stream handler only supports \"PEM\" for the cert_type request option.";
    expect_thrown(result, "InvalidArgumentException", message);
}

#[test]
fn test_can_set_ssl_key() {
    let res = get_send_result(arr([("ssl_key", Value::from(FILE))]));
    let opts = context_options(&res.unwrap(), "ssl");
    assert_eq!(option(&opts, "local_pk"), Value::from(FILE));
}

#[test]
fn test_can_set_password_when_setting_ssl_key() {
    let res = get_send_result(arr([("ssl_key", path_and(Some("foo")))]));
    let opts = context_options(&res.unwrap(), "ssl");
    assert_eq!(option(&opts, "local_pk"), Value::from(FILE));
    assert_eq!(option(&opts, "passphrase"), Value::from("foo"));
}

#[test]
fn test_can_set_cert_and_ssl_key_with_same_password() {
    let res = get_send_result(arr([
        ("cert", path_and(Some("foo"))),
        ("ssl_key", path_and(Some("foo"))),
    ]));
    let opts = context_options(&res.unwrap(), "ssl");
    assert_eq!(option(&opts, "local_cert"), Value::from(FILE));
    assert_eq!(option(&opts, "local_pk"), Value::from(FILE));
    assert_eq!(option(&opts, "passphrase"), Value::from("foo"));
}

#[test]
fn test_rejects_cert_and_ssl_key_with_different_passwords() {
    let result = get_send_result(arr([
        ("cert", path_and(Some("foo"))),
        ("ssl_key", path_and(Some("bar"))),
    ]));
    let message = "Cannot use different passphrases for cert and ssl_key with the stream handler";
    expect_thrown(result, "InvalidArgumentException", message);
}

#[test]
fn test_can_set_ssl_key_with_array_path_only() {
    let res = get_send_result(arr([("ssl_key", path_and(None))]));
    let opts = context_options(&res.unwrap(), "ssl");

    assert_eq!(option(&opts, "local_pk"), Value::from(FILE));
    assert!(!has(&opts, "passphrase"));
}

#[test]
fn test_can_set_ssl_key_type_to_pem() {
    let response = get_send_result(arr([("ssl_key_type", Value::from("pem"))])).unwrap();

    assert_eq!(as_response(&response).unwrap().get_status_code(), 200);
}

#[test]
fn test_rejects_non_pem_ssl_key_type() {
    let result = get_send_result(arr([("ssl_key_type", Value::from("DER"))]));
    let message = "The stream handler only supports \"PEM\" for the ssl_key_type request option.";
    expect_thrown(result, "InvalidArgumentException", message);
}

/// The values of `invalidCertOptionProvider()` and
/// `invalidSslKeyOptionProvider()`.
#[derive(Clone, Copy, Debug)]
enum InvalidKey {
    Empty,
    PassphraseOnly,
    ObjectPath,
    ObjectPassword,
    Object,
}

impl InvalidKey {
    fn value(self) -> Value {
        match self {
            Self::Empty => Value::Array(PhpArray::new()),
            Self::PassphraseOnly => Value::Array(arr([("passphrase", Value::from("test"))])),
            Self::ObjectPath => Value::Array(PhpArray::list([std_class(), Value::from("test")])),
            Self::ObjectPassword => Value::Array(PhpArray::list([Value::from(FILE), std_class()])),
            Self::Object => std_class(),
        }
    }
}

/// `invalidCertOptionProvider()`.
#[rstest]
#[case(InvalidKey::Empty)]
#[case(InvalidKey::PassphraseOnly)]
#[case(InvalidKey::ObjectPath)]
#[case(InvalidKey::ObjectPassword)]
#[case(InvalidKey::Object)]
fn test_ensures_cert_option_shape_is_valid(#[case] cert: InvalidKey) {
    let request = request("GET", "http://example.com", &[]);
    let result = run(&default_handler(), &request, &arr([("cert", cert.value())]));
    expect_thrown(
        result,
        "InvalidArgumentException",
        "Invalid cert request option",
    );
}

/// `invalidSslKeyOptionProvider()`.
#[rstest]
#[case(InvalidKey::Empty)]
#[case(InvalidKey::PassphraseOnly)]
#[case(InvalidKey::ObjectPath)]
#[case(InvalidKey::ObjectPassword)]
#[case(InvalidKey::Object)]
fn test_ensures_ssl_key_option_shape_is_valid(#[case] ssl_key: InvalidKey) {
    let request = request("GET", "http://example.com", &[]);
    let result = run(
        &default_handler(),
        &request,
        &arr([("ssl_key", ssl_key.value())]),
    );
    expect_thrown(
        result,
        "InvalidArgumentException",
        "Invalid ssl_key request option",
    );
}
