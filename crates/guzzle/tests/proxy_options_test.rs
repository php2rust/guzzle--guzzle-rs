//! Upstream: guzzlehttp/guzzle tests/ProxyOptionsTest.php

use guzzle_psr7::utils::uri_for;
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Value};
use php2rs_guzzle_guzzle::proxy_options::{
    is_host_in_no_proxy, is_uri_in_no_proxy, normalize_no_proxy, proxy_scheme, resolve,
};
use rstest::rstest;
use symfony_deprecation_contracts::collect;

use crate::support::{arr, expect_thrown, list, std_class};

const INVALID_ARGUMENT: &str = "InvalidArgumentException";
const NO_PROXY_MESSAGE: &str = "proxy no list must be null, a string, or an array of strings";

fn options<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Array(arr(entries))
}

fn areas(areas: &[&str]) -> PhpArray {
    PhpArray::list(areas.iter().map(|area| Value::from(*area)))
}

/// `ProxyOptions::resolve()` throws this message.
#[track_caller]
fn assert_refused(uri: &str, proxy: &Value, message: &str) {
    let uri = uri_for(uri).unwrap();
    expect_thrown(resolve(&*uri, proxy), INVALID_ARGUMENT, message);
}

#[rstest]
#[case("http://example.com", Value::Null, None, false, false)]
#[case(
    "http://example.com",
    Value::from("http://proxy.example.com:8080"),
    Some("http://proxy.example.com:8080"),
    false,
    false
)]
#[case("http://example.com", Value::from(""), None, false, true)]
#[case("http://example.com", options([("https", Value::from("http://proxy.example.com:8080"))]), None, false, false)]
#[case("http://example.com", options([("http", Value::from("http://proxy.example.com:8080"))]), Some("http://proxy.example.com:8080"), false, false)]
#[case("http://example.com", options([("http", Value::from("http://proxy.example.com:8080")), ("no", Value::Null)]), Some("http://proxy.example.com:8080"), false, false)]
#[case("http://example.com", options([("http", Value::Null)]), None, false, false)]
#[case("http://example.com", options([("http", Value::from(""))]), None, false, true)]
#[case("http://example.com", options([("http", Value::from("http://proxy.example.com:8080")), ("no", list(&["example.com"]))]), None, true, false)]
#[case("http://example.com", options([("http", Value::from("http://proxy.example.com:8080")), ("no", Value::from("example.com,localhost"))]), None, true, false)]
#[case("http://example.com", options([("http", Value::from("http://proxy.example.com:8080")), ("no", Value::from(""))]), Some("http://proxy.example.com:8080"), false, false)]
#[case("http://foo.example.com", options([("http", Value::from("http://proxy.example.com:8080")), ("no", list(&[".example.com"]))]), None, true, false)]
#[case("https://example.com", options([("http", Value::from("http://proxy.example.com:8080")), ("no", list(&["*"]))]), None, true, false)]
#[case("http://internal.test", options([("no", list(&["internal.test"]))]), None, true, false)]
#[case("http://example.com", options([("no", list(&["internal.test"]))]), None, false, false)]
#[case("http://internal.test", options([("no", Value::from("internal.test other.test"))]), None, true, false)]
#[case("http://other.test", options([("no", Value::from("internal.test other.test"))]), None, true, false)]
#[case("http://anything.test", options([("no", list(&["*"]))]), None, true, false)]
#[case("/relative-path", options([("no", list(&["*"]))]), None, false, false)]
fn test_resolves_proxy_selection(
    #[case] uri: &str,
    #[case] proxy: Value,
    #[case] expected_proxy: Option<&str>,
    #[case] expected_bypassed: bool,
    #[case] expected_disabled: bool,
) {
    let selection = resolve(&*uri_for(uri).unwrap(), &proxy).unwrap();
    assert_eq!(
        selection.get_proxy(),
        expected_proxy.map(PhpString::from).as_ref()
    );
    assert_eq!(selection.has_proxy(), expected_proxy.is_some());
    assert_eq!(selection.is_bypassed(), expected_bypassed);
    assert_eq!(selection.is_disabled(), expected_disabled);
    assert_eq!(
        selection.should_disable_proxy(),
        expected_bypassed || expected_disabled
    );
}

#[test]
fn test_validates_proxy_value() {
    assert_refused(
        "http://example.com",
        &std_class(),
        "proxy must be a string or array",
    );
}

#[test]
fn test_validates_scheme_proxy_value() {
    assert_refused(
        "http://example.com",
        &options([("http", std_class())]),
        "proxy values must be strings",
    );
}

#[rstest]
#[case("mit.edu", &[".mit.edu"], true)]
#[case("foo.mit.edu", &[".mit.edu"], true)]
#[case("foo.mit.edu:123", &[".mit.edu"], true)]
#[case("mit.edu", &["mit.edu"], true)]
#[case("mit.edu", &["baz", "mit.edu"], true)]
#[case("mit.edu", &["", "", "mit.edu"], true)]
#[case("mit.edu", &["baz", "*"], true)]
#[case("0", &["0"], true)]
#[case("foo.example.com", &["example.com"], true)]
#[case("EXAMPLE.com", &["example.com"], true)]
#[case("example.com", &["EXAMPLE.com"], true)]
#[case("foo.example.com", &["EXAMPLE.com"], true)]
#[case("example.com.", &["example.com"], true)]
#[case("foo.example.com.", &["example.com"], true)]
#[case("example.com", &["example.com."], true)]
#[case("foo.example.com", &["example.com."], true)]
#[case("example.com.", &[".example.com"], true)]
#[case("foo.example.com.", &[".example.com"], true)]
#[case("foo.example.com", &[".example.com."], true)]
#[case("example.com", &[".example.com."], true)]
#[case("example.com", &["..example.com"], false)]
#[case("foo.example.com", &["..example.com"], false)]
#[case("example.com..", &["example.com"], false)]
#[case(".", &["*"], false)]
#[case("foo.example.com:123", &[".EXAMPLE.com"], true)]
#[case("example.com", &[".EXAMPLE.com"], true)]
#[case("example.com", &["example.com:443"], false)]
#[case("[::1]", &["[::1]"], true)]
#[case("[::1]", &["::1"], true)]
#[case("::1", &["::1"], true)]
#[case("[::1]", &["[::1]:8080"], false)]
#[case("[::1]:8080", &["::1"], true)]
#[case("[::1]:8080", &["[::1]"], true)]
#[case("[::1]:8080", &["[::1]:8080"], false)]
#[case("[fd00::1]", &["fd00::1"], true)]
#[case("[fd00::1]", &["[fd00::2]"], false)]
#[case("[2a00:f48:1008::212:183:10]", &["2a00:f48:1008::212:183:10"], true)]
#[case("[2a00:f48:1008::212:183:10]", &["[2a00:f48:1008::212:183:10]"], true)]
#[case("[2A00:F48:1008::212:183:10]", &["2a00:f48:1008::212:183:10"], true)]
#[case("[0:0:0:0:0:0:0:1]", &["::1"], true)]
#[case("[::1]", &["[0:0:0:0:0:0:0:1]"], true)]
#[case("example.com:443", &["example.com"], true)]
#[case("example.com:443", &["example.com:443"], false)]
#[case("127.0.0.1.", &["127.0.0.1"], false)]
#[case("127.0.0.1.", &["127.0.0.0/8"], false)]
#[case("[::1].", &["[::1]"], false)]
#[case("::1.", &["::1"], false)]
#[case("127.0.0.1", &[".127.0.0.1"], true)]
#[case("foo.127.0.0.1", &["127.0.0.1"], false)]
#[case("192.168.1.10", &["192.168.0.0/16"], true)]
#[case("192.168.1.10", &[".192.168.0.0/16"], true)]
#[case("192.169.1.10", &["192.168.0.0/16"], false)]
#[case("[fd00::1]", &["fd00::/8"], true)]
#[case("[fe80::1]", &["fd00::/8"], false)]
#[case("127.1", &["127.0.0.0/8"], true)]
#[case("127.0.0.01", &["127.0.0.0/8"], true)]
#[case("127.000.000.001", &["127.0.0.0/8"], true)]
#[case("2130706433", &["127.0.0.0/8"], true)]
#[case("0x7f000001", &["127.0.0.0/8"], true)]
#[case("0X7F000001", &["127.0.0.0/8"], true)]
#[case("0177.0.0.1", &["127.0.0.0/8"], true)]
#[case("017700000001", &["127.0.0.0/8"], true)]
#[case("127.1", &["127.0.0.1"], true)]
#[case("127.0.0.1", &["127.1"], true)]
#[case("0x7f000001", &["0177.0.0.1"], true)]
#[case("127.0.0.1", &["0x7f000000/8"], false)]
#[case("127.0.0.1", &["0177.0.0.0/8"], false)]
#[case("127.0.0.1", &["127/8"], false)]
#[case("0.0.0.127", &["127/8"], false)]
#[case("0.0.0.1", &[".1"], true)]
#[case("example.1", &[".1"], false)]
#[case("foo.2130706433", &["2130706433"], false)]
#[case("127.0.0.256", &["127.0.0.0/8"], false)]
#[case("0x100000000", &["0.0.0.0/0"], false)]
#[case("08", &["0.0.0.8"], false)]
#[case("1.2.3.4.5", &["1.2.3.0/24"], false)]
#[case("127.1.", &["127.1"], false)]
fn test_checks_no_proxy_list(#[case] host: &str, #[case] list: &[&str], #[case] result: bool) {
    assert_eq!(
        is_host_in_no_proxy(host.as_bytes(), &areas(list)),
        Ok(result)
    );
}

#[rstest]
#[case(" foo.com, .bar.com, ", &["foo.com", ".bar.com"])]
#[case(" foo.com , bar.com , ", &["foo.com", "bar.com"])]
#[case("foo.com,,bar.com,", &["foo.com", "bar.com"])]
#[case(" \tfoo.com\t , \nbar.com\n ", &["foo.com", "bar.com"])]
#[case("exa mple.com, foo.com", &["exa", "mple.com", "foo.com"])]
#[case("a b,c\td", &["a", "b", "c", "d"])]
#[case("..example.com, .example.org", &["..example.com", ".example.org"])]
fn test_normalizes_no_proxy_string(#[case] no_proxy: &str, #[case] expected: &[&str]) {
    assert_eq!(
        normalize_no_proxy(&Value::from(no_proxy)),
        Ok(areas(expected))
    );
}

#[rstest]
#[case(&[" foo.com ", "", ".bar.com"], &["foo.com", ".bar.com"])]
#[case(&[" foo.com ", "", " bar.com "], &["foo.com", "bar.com"])]
#[case(&["host1 host2"], &["host1 host2"])]
fn test_normalizes_no_proxy_array(#[case] no_proxy: &[&str], #[case] expected: &[&str]) {
    assert_eq!(normalize_no_proxy(&list(no_proxy)), Ok(areas(expected)));
}

#[test]
fn test_normalizes_null_no_proxy_value() {
    assert_eq!(normalize_no_proxy(&Value::Null), Ok(PhpArray::new()));
}

#[test]
fn test_validates_no_proxy_value() {
    expect_thrown(
        normalize_no_proxy(&std_class()),
        INVALID_ARGUMENT,
        NO_PROXY_MESSAGE,
    );
}

#[test]
fn test_validates_no_proxy_array_values() {
    let no_proxy = Value::Array(PhpArray::list([Value::from("foo.com"), std_class()]));
    expect_thrown(
        normalize_no_proxy(&no_proxy),
        INVALID_ARGUMENT,
        NO_PROXY_MESSAGE,
    );
}

#[test]
fn test_validates_no_proxy_value_when_resolving_proxy() {
    let proxy = options([
        ("http", Value::from("http://proxy.example.com:8080")),
        ("no", std_class()),
    ]);
    assert_refused("http://example.com", &proxy, NO_PROXY_MESSAGE);
}

#[test]
fn test_validates_no_proxy_array_value_when_resolving_proxy() {
    let proxy = options([
        ("http", Value::from("http://proxy.example.com:8080")),
        ("no", Value::Array(PhpArray::list([std_class()]))),
    ]);
    assert_refused("http://example.com", &proxy, NO_PROXY_MESSAGE);
}

#[test]
fn test_validates_no_proxy_array_value_when_resolving_proxy_without_scheme_key() {
    let proxy = options([("no", Value::Array(PhpArray::list([Value::Int(123)])))]);
    assert_refused("http://example.com", &proxy, NO_PROXY_MESSAGE);
}

#[test]
fn test_validates_scheme_proxy_value_before_no_proxy_bypass() {
    let proxy = options([("https", Value::Int(123)), ("no", list(&["example.com"]))]);
    assert_refused(
        "https://example.com",
        &proxy,
        "proxy values must be strings",
    );
}

#[rstest]
#[case("http://example.com", &["example.com:80"], true)]
#[case("https://example.com", &["example.com:443"], true)]
#[case("http://example.com", &["EXAMPLE.com"], true)]
#[case("http://foo.example.com", &["EXAMPLE.com"], true)]
#[case("http://foo.example.com", &[".EXAMPLE.com"], true)]
#[case("http://example.com", &[".EXAMPLE.com"], true)]
#[case("http://example.com.", &["example.com"], true)]
#[case("http://foo.example.com.", &["example.com"], true)]
#[case("http://example.com", &["example.com."], true)]
#[case("http://foo.example.com", &["example.com."], true)]
#[case("http://example.com.", &[".example.com"], true)]
#[case("http://foo.example.com.", &[".example.com"], true)]
#[case("http://foo.example.com", &[".example.com."], true)]
#[case("http://example.com", &[".example.com."], true)]
#[case("http://example.com", &["..example.com"], false)]
#[case("http://foo.example.com", &["..example.com"], false)]
#[case("http://example.com.:8080", &["example.com:8080"], true)]
#[case("http://example.com.", &["example.com:80"], true)]
#[case("https://example.com.", &["example.com:443"], true)]
#[case("http://example.com..", &["example.com"], false)]
#[case("http://.", &["*"], false)]
#[case("http://notexample.com", &["example.com"], false)]
#[case("http://example.com:8080", &["example.com:8080"], true)]
#[case("http://example.com:8081", &["example.com:8080"], false)]
#[case("http://foo.example.com:8080", &["example.com:8080"], true)]
#[case("http://foo.example.com:8080", &[".example.com:8080"], true)]
#[case("http://foo.example.com:8080", &[".EXAMPLE.com:8080"], true)]
#[case("http://foo.example.com:8081", &[".EXAMPLE.com:8080"], false)]
#[case("http://example.com:8080", &[".example.com:8080"], true)]
#[case("http://127.0.0.1", &["127.0.0.1"], true)]
#[case("http://127.0.0.1:8080", &["127.0.0.1:8080"], true)]
#[case("http://127.0.0.1:8081", &["127.0.0.1:8080"], false)]
#[case("http://127.0.0.1", &[".127.0.0.1"], true)]
#[case("http://127.0.0.1.", &["127.0.0.1"], false)]
#[case("http://127.0.0.1.", &["127.0.0.0/8"], false)]
#[case("http://[::1]:8080", &["[::1]:8080"], true)]
#[case("http://[::1]:8081", &["[::1]:8080"], false)]
#[case("http://[::1]", &["[::1]:80"], true)]
#[case("https://[::1]", &["[::1]:443"], true)]
#[case("http://[::1]", &["::1:80"], false)]
#[case("http://[::1]", &["[::1]."], false)]
#[case("http://[0:0:0:0:0:0:0:1]", &["::1"], true)]
#[case("http://[::1]", &["[0:0:0:0:0:0:0:1]"], true)]
#[case("http://[::1]:8080", &["[0:0:0:0:0:0:0:1]:8080"], true)]
#[case("http://[::1]:8081", &["[0:0:0:0:0:0:0:1]:8080"], false)]
#[case("http://[::1:80]", &["::1:80"], true)]
#[case("http://[::1]", &[".[::1]"], true)]
#[case("http://test.test.com", &["*.test.com"], false)]
#[case("http://127.0.0.1", &["127.0.0.*"], false)]
#[case("http://0", &["0"], true)]
#[case("http://anything.test", &["*"], true)]
#[case("http://example.com", &["*:80"], true)]
#[case("https://example.com", &["*:80"], false)]
#[case("http://example.com:8080", &["*:80"], false)]
#[case("http://example.com:80", &["example.com:00080"], true)]
#[case("http://example.com:65535", &["example.com:65535"], true)]
#[case("http://example.com", &[".*"], true)]
#[case("http://example.com", &[".*:80"], true)]
#[case("https://example.com", &[".*:80"], false)]
#[case("http://example.com", &["example.com:abc"], false)]
#[case("http://example.com", &["example.com:99999"], false)]
#[case("http://example.com", &["example.com:999999999999999999999999"], false)]
#[case("http://example.com", &["foo\0bar"], false)]
#[case("http://127.0.0.1", &["127.0.0.1\0evil"], false)]
#[case("http://[::1]", &["::1\0evil"], false)]
#[case("http://192.168.1.10", &["192.168.0.0/16"], true)]
#[case("http://192.168.255.255", &["192.168.0.0/16"], true)]
#[case("http://192.169.1.10", &["192.168.0.0/16"], false)]
#[case("http://192.169.0.0", &["192.168.0.0/16"], false)]
#[case("http://127.0.0.1", &["127.0.0.0/8"], true)]
#[case("http://10.1.2.3:8080", &["10.0.0.0/8"], true)]
#[case("http://10.1.2.3", &[".10.0.0.0/8"], true)]
#[case("http://[fd00::1]", &["fd00::/8"], true)]
#[case("http://[fd00::1]", &["[fd00::]/8"], true)]
#[case("http://[fdff:ffff::1]", &["fd00::/8"], true)]
#[case("http://[fe00::1]", &["fd00::/8"], false)]
#[case("http://[fe80::1]", &["fe80::/10"], true)]
#[case("http://[febf::1]", &["fe80::/10"], true)]
#[case("http://[fec0::1]", &["fe80::/10"], false)]
#[case("http://example.com", &["example.com/24"], false)]
#[case("http://127.0.0.1", &["127.0.0.0/999999999999999999999999"], false)]
#[case("http://192.168.1.10", &["192.168.0.0/33"], false)]
#[case("http://[fd00::1]", &["fd00::/129"], false)]
#[case("http://192.168.1.10", &["192.168.0.0/foo"], false)]
#[case("http://192.168.1.10:8080", &["192.168.0.0/16:8080"], false)]
#[case("http://[fd00::1]:8080", &["fd00::/8:8080"], false)]
#[case("http://[fd00::1]:8080", &["[fd00::]/8:8080"], false)]
#[case("http://192.168.1.10", &["fd00::/8"], false)]
#[case("http://[fd00::1]", &["192.168.0.0/16"], false)]
#[case("http://192.168.1.10", &["192.168.0.0\0evil/16"], false)]
#[case("http://203.0.113.10", &["0.0.0.0/0"], true)]
#[case("http://203.0.113.10", &["203.0.113.10/32"], true)]
#[case("http://203.0.113.11", &["203.0.113.10/32"], false)]
#[case("http://[2001:db8::1]", &["::/0"], true)]
#[case("http://[2001:db8::1]", &["2001:db8::1/128"], true)]
#[case("http://[2001:db8::2]", &["2001:db8::1/128"], false)]
#[case("/relative-path", &["*"], false)]
fn test_checks_uri_no_proxy_list(#[case] uri: &str, #[case] list: &[&str], #[case] result: bool) {
    let uri = uri_for(uri).unwrap();
    assert_eq!(is_uri_in_no_proxy(&*uri, &areas(list)), Ok(result));
}

#[test]
fn test_ensures_no_proxy_check_host_is_set() {
    expect_thrown(
        is_host_in_no_proxy(b"", &PhpArray::new()),
        INVALID_ARGUMENT,
        "",
    );
}

#[rstest]
#[case::http_with_port("http://proxy.example.com:8080", "http")]
#[case::https("https://proxy.example.com:3128", "https")]
#[case::uppercase_scheme_is_lowercased("HTTP://proxy.example.com", "http")]
#[case::socks5("socks5://proxy.example.com:1080", "socks5")]
#[case::scheme_less_is_http("127.0.0.1:8125", "http")]
#[case::scheme_less_with_credentials("user:pass@127.0.0.1:8125", "http")]
#[case::credentials_in_url("http://user:pass@proxy.example.com:8080", "http")]
#[case::ipv6_literal("http://[::1]:8080", "http")]
#[case::zero_port_left_to_the_transport("http://proxy.example.com:0", "http")]
#[case::single_trailing_slash_tolerated("http://proxy.example.com:8080/", "http")]
#[case::dangling_colon_is_no_port("http://proxy.example.com:", "http")]
#[case::scheme_less_dangling_colon_is_no_port("proxy.example.com:", "http")]
#[case::ipv6_literal_without_port("http://[::1]", "http")]
fn test_proxy_scheme_returns_lowercased_scheme_for_valid_proxies(
    #[case] proxy: &str,
    #[case] expected: &str,
) {
    assert_eq!(
        proxy_scheme(proxy.as_bytes()),
        Ok(PhpString::from(expected))
    );
}

#[rstest]
#[case::percent_encoded_ascii_in_the_host("http://proxy%2Dexample.com:8080")]
#[case::non_ascii_credentials("http://usér:p%C3%A4ss@proxy.example.com:8080")]
fn test_proxy_with_ascii_host_does_not_raise_deprecations(#[case] proxy: &str) {
    let (scheme, deprecations) = collect(|| proxy_scheme(proxy.as_bytes()));
    scheme.unwrap();
    assert_eq!(deprecations.len(), 0);
}

#[rstest]
#[case::leading_space_before_scheme(" https://proxy.example.com:3128")]
#[case::non_breaking_space_before_scheme("\u{A0}https://proxy.example.com:3128")]
#[case::space_inside_scheme("ht tps://proxy.example.com:3128")]
#[case::empty_scheme("://proxy.example.com:3128")]
#[case::space_in_host("http://exa mple.com:3128")]
#[case::leading_space_scheme_less(" 127.0.0.1:8125")]
#[case::port_out_of_range("http://127.0.0.1:99999999")]
#[case::non_numeric_port("http://127.0.0.1:8a")]
#[case::path_after_authority("http://proxy.example.com:8080/path")]
#[case::query_after_authority("http://proxy.example.com:8080?x=1")]
#[case::fragment_after_authority("http://proxy.example.com:8080#frag")]
#[case::slash_before_the_userinfo("http://user/path@proxy.example.com:8080")]
#[case::query_before_the_userinfo("http://user?x@proxy.example.com:8080")]
#[case::hash_before_the_userinfo("http://user#x@proxy.example.com:8080")]
#[case::bare_ipv6_without_brackets("http://::1:8080")]
#[case::empty_string("")]
#[case::userinfo_only_empty_authority("http://user@")]
#[case::at_sign_then_empty_authority("http://@")]
#[case::scheme_less_userinfo_only("user@")]
#[case::bare_at_sign("@")]
#[case::unclosed_ipv6_bracket("http://[::1:8080")]
fn test_proxy_scheme_rejects_malformed_proxies(#[case] proxy: &str) {
    expect_thrown(
        proxy_scheme(proxy.as_bytes()),
        INVALID_ARGUMENT,
        "Invalid proxy URL.",
    );
}
