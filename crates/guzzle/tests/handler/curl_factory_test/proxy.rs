//! The `proxy` option.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use php_curl::constants::{
    CURL_VERSION_HTTPS_PROXY, CURL_VERSION_SSL, CURLOPT_NOPROXY, CURLOPT_PROXY, CURLOPT_PROXYTYPE,
    CURLOPT_PROXYUSERPWD, CURLPROXY_HTTPS, CURLPROXY_SOCKS5,
};
use php_value::{PhpArray, Value};
use rstest::rstest;

use super::{
    INVALID_ARGUMENT, REQUEST_EXCEPTION, URL, assert_invalid, create, create_on, curl,
    curl_version, factory, raw, raw_options, try_create,
};
use crate::support::{arr, expect_thrown, list, std_class, strings, thrown_message};

/// `CURLOPT_PROXY` and `CURLOPT_NOPROXY` have these strings.
#[track_caller]
pub(super) fn assert_route(proxy: &str, no_proxy: &str) {
    assert_eq!(curl(CURLOPT_PROXY), Some(Value::from(proxy)));
    assert_eq!(curl(CURLOPT_NOPROXY), Some(Value::from(no_proxy)));
}

/// `['proxy' => $proxy]`.
pub(super) fn proxy(proxy: &str) -> PhpArray {
    strings(&[("proxy", proxy)])
}

/// `['proxy' => [$scheme => $proxy, 'no' => $no]]`.
pub(super) fn proxy_array(proxies: &[(&str, &str)], no: Option<Value>) -> PhpArray {
    let mut proxies = strings(proxies);
    if let Some(no) = no {
        proxies.insert("no", no);
    }
    arr([("proxy", Value::Array(proxies))])
}

#[test]
fn test_adds_proxy() {
    create(URL, &proxy("http://bar.com"));
    assert_route("http://bar.com", "");
}

/// `checkNoProxyForHost($url, $noProxy, $assertUseProxy)`.
#[track_caller]
fn check_no_proxy(uri: &str, no_proxy: Value, uses_proxy: bool) {
    let proxies = [("http", "http://bar.com"), ("https", "https://t")];
    create(uri, &proxy_array(&proxies, Some(no_proxy)));
    if !uses_proxy {
        assert_route("", "*");
    } else if uri.starts_with("https:") {
        assert_route("https://t", "");
    } else {
        assert_route("http://bar.com", "");
    }
}

#[test]
fn test_adds_via_scheme() {
    let proxies = [("http", "http://bar.com"), ("https", "https://t")];
    create(URL, &proxy_array(&proxies, None));
    assert_route("http://bar.com", "");

    for (uri, no_proxy, uses_proxy) in [
        ("http://test.test.com", "test.test.com,example.com", false),
        ("http://example.com", " EXAMPLE.com , other.com ", false),
        ("http://test.test.com", ".example.com,example.org", true),
        ("http://test.test.com", "", true),
    ] {
        check_no_proxy(uri, Value::from(no_proxy), uses_proxy);
    }
    check_no_proxy("http://test.test.com", list(&[]), true);
    for (uri, no_proxy, uses_proxy) in [
        ("http://test.test.com", "test.test.com", false),
        ("http://example.com", "EXAMPLE.com", false),
        ("http://foo.example.com", "EXAMPLE.com", false),
        ("http://test.test.com", ".test.com", false),
        ("http://test.test.com", "test.test.com:80", false),
        ("https://test.test.com", "test.test.com:443", false),
        ("http://test.test.com:8080", "test.test.com:8080", false),
        ("http://test.test.com:8081", "test.test.com:8080", true),
        ("http://foo.test.com:8080", ".test.com:8080", false),
        ("http://test.com:8080", ".test.com:8080", false),
        ("http://[::1]:8080", "[::1]:8080", false),
        ("http://[::1]:8081", "[::1]:8080", true),
        ("http://[0:0:0:0:0:0:0:1]", "::1", false),
        ("http://[::1]:8081", "[0:0:0:0:0:0:0:1]:8080", true),
        ("http://test.test.com", "*.test.com", true),
        ("http://test.example.com", "*.example.com", true),
        ("http://test.test.com", "*", false),
        ("http://example.com", "*:80", false),
        ("https://example.com", "*:80", true),
        ("http://127.0.0.1", "127.0.0.*", true),
        ("http://192.168.1.10", "192.168.0.0/16", false),
        ("http://192.169.1.10", "192.168.0.0/16", true),
        ("http://[fd00::1]", "fd00::/8", false),
        ("http://[fe80::1]", "fd00::/8", true),
    ] {
        check_no_proxy(uri, list(&[no_proxy]), uses_proxy);
    }
}

const HTTPS_PROXY: &str = "https://proxy.example.com:3128";

#[rstest]
#[case("7.34.0")]
#[case("7.50.0")]
#[case("7.51.0")]
#[case("7.52.0")]
#[case("7.53.1")]
#[case("7.61.0")]
fn test_rejects_https_proxy_when_libcurl_lacks_support(#[case] version: &str) {
    expect_thrown(
        create_on(
            &factory(3),
            version,
            "https://example.com",
            &proxy(HTTPS_PROXY),
        ),
        REQUEST_EXCEPTION,
        "HTTPS proxies are not supported by the installed libcurl; libcurl 7.54.0 or newer \
         built with HTTPS-proxy support is required.",
    );
}

#[rstest]
#[case(proxy("HTTPS://proxy.example.com:3128"))]
#[case(proxy_array(&[("https", HTTPS_PROXY)], None))]
fn test_rejects_https_proxy_forms_when_libcurl_lacks_support(#[case] options: PhpArray) {
    expect_thrown(
        create_on(&factory(3), "7.50.0", "https://example.com", &options),
        REQUEST_EXCEPTION,
        "HTTPS proxies are not supported by the installed libcurl",
    );
}

#[rstest]
#[case("http://proxy.example.com:3128")]
#[case("http://proxy.example.com.:3128")]
#[case("127.0.0.1:8125")]
#[case("http://.:secret@proxy.example.com:3128")]
#[case("socks5://proxy.example.com:1080")]
fn test_does_not_reject_non_https_proxies_on_old_libcurl(#[case] address: &str) {
    // An http target does not CONNECT, so only the HTTPS-proxy floor is in
    // play
    create_on(&factory(3), "7.50.0", "http://example.com", &proxy(address)).unwrap();
    assert_eq!(curl(CURLOPT_PROXY), Some(Value::from(address)));
}

#[rstest]
#[case(proxy("ftp://proxy.example.com:21"))]
#[case(proxy("gopher://proxy.example.com:70"))]
#[case(proxy("ws://proxy.example.com:80"))]
#[case(proxy("tcp://proxy.example.com:8125"))]
#[case(proxy("ssl://proxy.example.com:8125"))]
#[case(proxy("tls://proxy.example.com:8125"))]
#[case(proxy("socks6://proxy.example.com:1080"))]
#[case(proxy("htps://proxy.example.com:3128"))]
#[case(proxy_array(&[("https", "ftp://proxy.example.com:21")], None))]
fn test_rejects_unsupported_curl_proxy_schemes(#[case] options: PhpArray) {
    let message = "proxy scheme is not supported by the cURL handler";
    assert_invalid("https://example.com", &options, &[message]);
}

#[test]
fn test_allows_https_proxy_when_libcurl_supports_it() {
    curl_version("7.54.0", CURL_VERSION_SSL | CURL_VERSION_HTTPS_PROXY);
    create("http://example.com", &proxy(HTTPS_PROXY));
    assert_eq!(curl(CURLOPT_PROXY), Some(Value::from(HTTPS_PROXY)));
}

#[test]
fn test_rejects_https_proxy_below_libcurl754_even_with_feature() {
    curl_version("7.53.1", CURL_VERSION_SSL | CURL_VERSION_HTTPS_PROXY);
    super::assert_refused(
        "http://example.com",
        &proxy(HTTPS_PROXY),
        "libcurl 7.54.0 or newer built with HTTPS-proxy support is required",
    );
}

#[test]
fn test_does_not_reject_bypassed_https_proxy_on_old_libcurl() {
    let options = proxy_array(&[("https", HTTPS_PROXY)], Some(list(&["example.com"])));
    create_on(&factory(3), "7.50.0", "https://example.com", &options).unwrap();
    assert_route("", "*");
}

/// `create()` throws an `InvalidArgumentException` without the password.
#[track_caller]
pub(super) fn assert_rejected_without_secret(uri: &str, options: &PhpArray) {
    let thrown = expect_thrown(try_create(uri, options), INVALID_ARGUMENT, "");
    let message = thrown_message(&thrown);
    assert!(!message.contains("secret"), "{message}");
}

#[test]
fn test_rejecting_unsupported_proxy_scheme_does_not_leak_credentials() {
    let options = proxy("foo://user:secret@127.0.0.1:1");
    assert_rejected_without_secret("https://example.com", &options);
}

#[test]
fn test_rejects_malformed_proxy_url_without_leaking_credentials() {
    let options = proxy("http://user:secret@127.0.0.1:99999999");
    assert_rejected_without_secret("https://example.com", &options);
}

#[rstest]
#[case::space_in_host("http://exa mple.com:3128")]
#[case::another_host_after_the_first_at_sign(
    "http://user:se@other.example:8080@proxy.example.com:3128"
)]
#[case::dot_host("http://.")]
#[case::dot_host_with_a_port("http://user:secret@.:3128")]
#[case::dot_host_with_a_slash("http://./")]
#[case::port_out_of_range("http://127.0.0.1:99999999")]
#[case::scheme_less_port_out_of_range("127.0.0.1:99999999")]
#[case::leading_junk_before_the_scheme("\u{A0}https://proxy.example.com:3128")]
#[case::leading_space_before_the_scheme(" https://proxy.example.com:3128")]
#[case::leading_space_scheme_less(" 127.0.0.1:8125")]
fn test_rejects_malformed_proxy_urls(#[case] address: &str) {
    assert_invalid(
        "https://example.com",
        &proxy(address),
        &["Invalid proxy URL"],
    );
}

pub(super) const CONTROL_CHARACTERS: &str =
    "Proxy credentials must not contain percent-encoded control characters.";

#[rstest]
#[case::password(proxy("http://user:secret%0A@proxy.example.com:3128"))]
#[case::username(proxy("socks5://user%00:secret@proxy.example.com:1080"))]
#[case::lowercase_hex_scheme_less(proxy("user:secret%1f@proxy.example.com:3128"))]
#[case::proxy_array(
    proxy_array(&[("https", "http://user:secret%0A@proxy.example.com:3128")], None)
)]
fn test_rejects_proxy_credentials_with_encoded_control_characters(#[case] options: PhpArray) {
    assert_invalid("https://example.com", &options, &[CONTROL_CHARACTERS]);
}

#[rstest]
#[case::space("http://user:sec%20ret@proxy.example.com:3128")]
#[case::delete("http://user:secret%7F@proxy.example.com:3128")]
#[case::incomplete_escape("http://user:secret%1@proxy.example.com:3128")]
#[case::encoded_percent_sign("http://user:secret%250A@proxy.example.com:3128")]
fn test_allows_other_percent_encoded_proxy_credentials(#[case] address: &str) {
    create("https://example.com", &proxy(address));
    assert_eq!(curl(CURLOPT_PROXY), Some(Value::from(address)));
}

#[test]
fn test_does_not_reject_bypassed_proxy_credentials_with_encoded_control_characters() {
    let proxies = [("https", "http://user:secret%0A@proxy.example.com:3128")];
    let options = proxy_array(&proxies, Some(list(&["example.com"])));
    create("https://example.com", &options);
    assert_route("", "*");
}

#[test]
fn test_accepts_scheme_less_proxy_with_credentials() {
    let address = "user:pass@127.0.0.1:8125";
    create("https://example.com", &proxy(address));
    assert_eq!(curl(CURLOPT_PROXY), Some(Value::from(address)));
}

/// A raw proxy option is rejected.
#[track_caller]
fn assert_raw_rejected(options: Vec<(i64, Value)>, message: &str) {
    assert_invalid("https://example.com", &raw_options(options), &[message]);
}

#[test]
fn test_rejects_raw_curl_proxy_url() {
    let address = "http://username:password@proxy.example.com:8080";
    assert_raw_rejected(vec![(CURLOPT_PROXY, address.into())], "CURLOPT_PROXY");
}

#[test]
fn test_rejects_raw_curl_proxy_url_with_credentials() {
    let options = vec![
        (CURLOPT_PROXY, "http://proxy.example.com:8080".into()),
        (CURLOPT_PROXYUSERPWD, "username:password".into()),
    ];
    assert_raw_rejected(options, "CURLOPT_PROXY");
}

#[test]
fn test_rejects_raw_curl_socks_proxy_type_with_proxy_url() {
    let options = vec![
        (CURLOPT_PROXY, "proxy.example.com:1080".into()),
        (CURLOPT_PROXYTYPE, CURLPROXY_SOCKS5.into()),
        (CURLOPT_PROXYUSERPWD, "username:password".into()),
    ];
    assert_raw_rejected(options, "CURLOPT_PROXY");
}

#[test]
fn test_rejects_raw_curl_proxy_type_option() {
    let options = vec![(CURLOPT_PROXYTYPE, CURLPROXY_HTTPS.into())];
    assert_raw_rejected(options, "CURLOPT_PROXYTYPE");
}

/// `CURLOPT_PROXY` next to the `proxy` option is rejected.
#[track_caller]
fn assert_override_rejected(option: &str, raw_proxy: &str) {
    let mut options = raw(CURLOPT_PROXY, raw_proxy);
    options.insert("proxy", Value::from(option));
    assert_invalid("https://example.com", &options, &["CURLOPT_PROXY"]);
}

#[test]
fn test_rejects_raw_curl_proxy_override() {
    assert_override_rejected(
        "http://username:password@proxy-one.example.com:8080",
        "http://proxy-two.example.com:8080",
    );
}

#[test]
fn test_rejects_raw_curl_proxy_disable() {
    assert_override_rejected("http://username:password@proxy.example.com:8080", "");
}

#[rstest]
#[case(std_class())]
#[case(Value::Array(arr([("http", std_class())])))]
#[case(Value::Array(arr([("http", "http://bar.com".into()), ("no", std_class())])))]
#[case(Value::Array(arr([
    ("http", "http://bar.com".into()),
    ("no", Value::Array(PhpArray::list([std_class()]))),
])))]
fn test_validates_proxy_option(#[case] proxy: Value) {
    let result = try_create(URL, &arr([("proxy", proxy)]));
    expect_thrown(result, "InvalidArgumentException", "");
}
