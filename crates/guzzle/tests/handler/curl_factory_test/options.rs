//! The request options and the raw cURL options.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use php2rs_compatibility_tools::curl::constants::{
    CURL_HTTP_VERSION_1_0, CURLOPT_CAINFO, CURLOPT_CAPATH, CURLOPT_COOKIE, CURLOPT_HTTP_VERSION,
    CURLOPT_PIPEWAIT, CURLOPT_PROXY_CAINFO, CURLOPT_PROXY_CAPATH, CURLOPT_PROXY_SSL_OPTIONS,
    CURLOPT_PROXY_SSL_VERIFYHOST, CURLOPT_PROXY_SSL_VERIFYPEER, CURLOPT_SHARE,
    CURLOPT_SSL_VERIFYHOST, CURLOPT_SSL_VERIFYPEER, CURLSSLOPT_ALLOW_BEAST,
};
use php2rs_compatibility_tools::curl::curl_share_init;
use php2rs_compatibility_tools::value::{PhpArray, Value};
use rstest::rstest;

use super::create::assert_text;
use super::{URL, assert_invalid, create, curl, raw};
use crate::support::{arr, strings};

const ALLOW_LIST: &str = "outside the built-in cURL handlers' allow-list";

#[test]
fn test_rejects_unsupported_curl_option() {
    assert_invalid(URL, &raw(999_999, true), &["999999", ALLOW_LIST]);
}

/// libcurl's `CURLOPT_PREREQDATA`, for which PHP has no constant.
const CURLOPT_PREREQDATA: i64 = 10_313;

#[test]
fn test_rejects_prereq_data_curl_option() {
    let option = CURLOPT_PREREQDATA;
    assert_invalid(URL, &raw(option, true), &[&option.to_string(), ALLOW_LIST]);
}

#[test]
fn test_rejects_proxy_ssl_options_curl_option() {
    let option = CURLOPT_PROXY_SSL_OPTIONS;
    let options = raw(option, CURLSSLOPT_ALLOW_BEAST);
    assert_invalid(URL, &options, &[&option.to_string(), ALLOW_LIST]);
}

/// Upstream sends the request with a `CurlMultiHandler`, which calls
/// `create()` as it is here.
#[test]
fn test_rejects_conflicting_curl_options() {
    let options = raw(CURLOPT_HTTP_VERSION, CURL_HTTP_VERSION_1_0);
    let messages = ["CURLOPT_HTTP_VERSION", "request protocol version"];
    assert_invalid(URL, &options, &messages);
}

/// PHP 8.4 has no `CURLOPT_SEEKFUNCTION`.
#[rstest]
#[case::cookie_header(
    "CURLOPT_COOKIE",
    CURLOPT_COOKIE,
    Value::from("name=value"),
    "the \"Cookie\" request header or Guzzle cookie middleware"
)]
#[case::pipewait(
    "CURLOPT_PIPEWAIT",
    CURLOPT_PIPEWAIT,
    Value::Bool(true),
    "the \"multiplex\" request option"
)]
#[case::proxy_ca_directory(
    "CURLOPT_PROXY_CAPATH",
    CURLOPT_PROXY_CAPATH,
    Value::from("/path/to/certs"),
    "the \"proxy_tls\" request option"
)]
#[case::proxy_ca_file(
    "CURLOPT_PROXY_CAINFO",
    CURLOPT_PROXY_CAINFO,
    Value::from("/path/to/ca.pem"),
    "the \"proxy_tls\" request option"
)]
#[case::proxy_verify_host(
    "CURLOPT_PROXY_SSL_VERIFYHOST",
    CURLOPT_PROXY_SSL_VERIFYHOST,
    Value::Int(0),
    "the \"proxy_tls\" request option"
)]
#[case::proxy_verify_peer(
    "CURLOPT_PROXY_SSL_VERIFYPEER",
    CURLOPT_PROXY_SSL_VERIFYPEER,
    Value::Bool(false),
    "the \"proxy_tls\" request option"
)]
fn test_rejects_additional_conflicting_curl_options(
    #[case] constant: &str,
    #[case] option: i64,
    #[case] value: Value,
    #[case] replacement: &str,
) {
    assert_invalid(URL, &raw(option, value), &[constant, replacement]);
}

#[test]
fn test_rejects_request_level_curl_share_option() {
    let share = curl_share_init().unwrap();
    let options = raw(CURLOPT_SHARE, share.to_value());
    assert_invalid(URL, &options, &["CURLOPT_SHARE", "transport_sharing"]);
}

#[test]
fn test_rejects_stream_context_option() {
    let options = arr([("stream_context", Value::Array(PhpArray::new()))]);
    assert_invalid(URL, &options, &["stream_context"]);
}

#[test]
fn test_rejects_non_callable_on_stats() {
    let options = arr([("on_stats", Value::Bool(false))]);
    assert_invalid(
        "http://example.com",
        &options,
        &["on_stats must be callable"],
    );
}

#[test]
fn test_validates_verify() {
    let options = strings(&[("verify", "/does/not/exist")]);
    let message = "SSL CA bundle not found: /does/not/exist";
    assert_invalid(URL, &options, &[message]);
}

/// The host and the peer are checked, with the CA certificates at `path`.
#[track_caller]
fn assert_verified_with(option: i64, path: &str) {
    create("http://foo.com", &strings(&[("verify", path)]));
    assert_text(option, path);
    assert_eq!(curl(CURLOPT_SSL_VERIFYHOST), Some(Value::Int(2)));
    assert_eq!(curl(CURLOPT_SSL_VERIFYPEER), Some(Value::Bool(true)));
}

#[test]
fn test_can_set_verify_to_file() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
    assert_verified_with(CURLOPT_CAINFO, file);
}

#[test]
fn test_can_set_verify_to_dir() {
    assert_verified_with(CURLOPT_CAPATH, env!("CARGO_MANIFEST_DIR"));
}

#[test]
fn test_adds_verify_as_true() {
    create(URL, &arr([("verify", Value::Bool(true))]));
    assert_eq!(curl(CURLOPT_SSL_VERIFYHOST), Some(Value::Int(2)));
    assert_eq!(curl(CURLOPT_SSL_VERIFYPEER), Some(Value::Bool(true)));
    assert_eq!(curl(CURLOPT_CAINFO), None);
}

#[test]
fn test_can_disable_verify() {
    create(URL, &arr([("verify", Value::Bool(false))]));
    assert_eq!(curl(CURLOPT_SSL_VERIFYHOST), Some(Value::Int(0)));
    assert_eq!(curl(CURLOPT_SSL_VERIFYPEER), Some(Value::Bool(false)));
}
