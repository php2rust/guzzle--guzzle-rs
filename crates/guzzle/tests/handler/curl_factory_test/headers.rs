//! The header lines of the request and of the response.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use guzzle_psr7::utils::try_fopen;
use php2rs_compatibility_tools::curl::constants::{
    CURLOPT_HEADERFUNCTION, CURLOPT_HTTPHEADER, CURLOPT_PROXY, CURLOPT_PROXYHEADER,
};
use php2rs_compatibility_tools::value::object::StringableObject;
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Value};
use php2rs_guzzle_guzzle::handler::curl_factory::internals::{
    normalize_header_lines, tunnel_signature,
};
use php2rs_guzzle_guzzle::handler::easy_handle::EasyRef;
use php2rs_guzzle_guzzle::php;
use rstest::rstest;

use super::{INVALID_ARGUMENT, assert_invalid, conf, curl, curl_version, raw};
use crate::support::{TempFile, arr, expect_thrown, get, list, std_class};

/// `self::receiveCurlHeaders($easy, $headers)`: gives the header callback.
#[track_caller]
pub(super) fn receive(easy: &EasyRef, lines: &[&str]) -> Value {
    let header = curl(CURLOPT_HEADERFUNCTION).unwrap();
    for line in lines {
        let handle = easy.lock().handle().unwrap().to_value();
        let length = php::call(&header, &[handle, Value::from(*line)]).unwrap();
        assert_eq!(length, Value::Int(line.len().try_into().unwrap()));
    }
    header
}

/// An object whose `__toString()` returns `line`.
fn stringable(line: &str) -> Value {
    Value::new_object(StringableObject::new("class@anonymous", line))
}

/// `CURLOPT_HTTPHEADER` with one entry is rejected.
#[track_caller]
fn assert_entry_rejected(option: i64, entry: Value, message: &str) {
    let lines = Value::Array(PhpArray::list([entry]));
    let mut conf = conf(vec![(option, lines)]);
    let result = normalize_header_lines(&mut conf);
    expect_thrown(result, INVALID_ARGUMENT, message);
}

const INJECTION: &str = "X-Decoy: v\r\nProxy-Authorization: Basic abc";
const NOT_A_STRING: &str = "CURLOPT_HTTPHEADER entries must be strings or stringable objects.";

#[test]
fn test_rejects_curl_proxy_header_entries_containing_newlines() {
    let options = raw(CURLOPT_PROXYHEADER, list(&[INJECTION]));
    assert_invalid("http://example.com", &options, &["CURLOPT_PROXYHEADER"]);
}

#[test]
fn test_rejects_curl_http_header_entries_containing_newlines() {
    assert_entry_rejected(CURLOPT_HTTPHEADER, INJECTION.into(), "CURLOPT_HTTPHEADER");
}

/// `self::computeProxyTunnelSignature($version, $uri, $conf)`.
fn signature(version: &str, uri: &str, conf: &PhpArray) -> Option<PhpString> {
    curl_version(version, 0);
    tunnel_signature(&get(uri), conf).unwrap()
}

#[test]
fn test_normalizes_stringable_curl_header_entries_before_proxy_tunnel_signature() {
    let line = "Proxy-Authorization: Basic abc";
    let proxy = (CURLOPT_PROXY, Value::from("http://proxy.example.com:8080"));
    let lines = Value::Array(PhpArray::list([stringable(line)]));
    let mut with_header = conf(vec![proxy.clone(), (CURLOPT_PROXYHEADER, lines)]);

    normalize_header_lines(&mut with_header).unwrap();

    let lines = with_header.get(&Key::Int(CURLOPT_PROXYHEADER));
    assert_eq!(lines, Some(&list(&[line])));
    let delegated = signature("8.20.0", "https://example.com", &conf(vec![proxy]));
    let literal_header = signature("8.20.0", "https://example.com", &with_header);
    assert!(literal_header.is_some());
    assert_ne!(literal_header, delegated);
}

#[test]
fn test_normalizes_stringable_curl_header_entries() {
    let lines = arr([
        ("literal", Value::from("Accept: application/json")),
        ("stringable", stringable("X-Test: value")),
    ]);
    let mut conf = conf(vec![(CURLOPT_HTTPHEADER, Value::Array(lines))]);
    normalize_header_lines(&mut conf).unwrap();
    let expected = arr([
        ("literal", Value::from("Accept: application/json")),
        ("stringable", Value::from("X-Test: value")),
    ]);
    let lines = conf.get(&Key::Int(CURLOPT_HTTPHEADER));
    assert_eq!(lines, Some(&Value::Array(expected)));
}

#[rstest]
#[case::int(Value::Int(123))]
#[case::float(Value::Float(1.5))]
#[case::bool_true(Value::Bool(true))]
#[case::bool_false(Value::Bool(false))]
#[case::null(Value::Null)]
#[case::array(Value::Array(PhpArray::new()))]
#[case::non_stringable_object(std_class())]
#[case::nan(Value::Float(f64::NAN))]
#[case::inf(Value::Float(f64::INFINITY))]
#[case::minus_inf(Value::Float(f64::NEG_INFINITY))]
fn test_rejects_invalid_curl_header_entries(#[case] entry: Value) {
    assert_entry_rejected(CURLOPT_HTTPHEADER, entry, NOT_A_STRING);
}

#[test]
fn test_rejects_resource_curl_header_entries() {
    let file = TempFile::new();
    let resource = try_fopen(file.name(), b"r").unwrap();
    assert_entry_rejected(CURLOPT_HTTPHEADER, Value::Resource(resource), NOT_A_STRING);
}

#[test]
fn test_rejects_stringable_curl_header_entries_containing_newlines() {
    assert_entry_rejected(
        CURLOPT_HTTPHEADER,
        stringable("X-Test: value\r\nInjected: yes"),
        "CURLOPT_HTTPHEADER entries must not contain a carriage return or line feed.",
    );
}

#[test]
fn test_rejects_invalid_curl_proxy_header_entries() {
    let message = "CURLOPT_PROXYHEADER entries must be strings or stringable objects.";
    assert_entry_rejected(CURLOPT_PROXYHEADER, Value::Int(123), message);
}

#[test]
fn test_leaves_normal_curl_header_entries_unchanged() {
    let lines = list(&["Accept: application/json"]);
    let mut conf = conf(vec![(CURLOPT_HTTPHEADER, lines.clone())]);
    normalize_header_lines(&mut conf).unwrap();
    assert_eq!(conf.get(&Key::Int(CURLOPT_HTTPHEADER)), Some(&lines));
}
