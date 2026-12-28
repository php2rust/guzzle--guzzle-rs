//! Upstream: guzzlehttp/guzzle tests/Cookie/SetCookieTest.php

use php2rs_compatibility_tools::date::date_default_timezone_set;
use php2rs_compatibility_tools::value::{Key, PhpArray, Value, clock, dateparse};
use php2rs_guzzle_guzzle::cookie::SetCookie;
use rstest::rstest;

use super::{attributes, set_cookie};
use crate::support::{arr, expect_thrown};

/// `SetCookie::fromString($cookie)`.
fn from_string(cookie: &str) -> SetCookie {
    SetCookie::from_string(cookie.as_bytes())
}

/// `new SetCookie(['Domain' => $domain])`.
fn of_domain(domain: &str) -> SetCookie {
    set_cookie(&[("Domain", domain)], [])
}

fn name(cookie: &SetCookie) -> Option<String> {
    cookie.get_name().map(|s| s.to_string())
}

fn value(cookie: &SetCookie) -> Option<String> {
    cookie.get_value().map(|s| s.to_string())
}

fn domain(cookie: &SetCookie) -> Option<String> {
    cookie.get_domain().map(|s| s.to_string())
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "compared with what the getters return"
)]
fn text(value: &str) -> Option<String> {
    Some(value.to_owned())
}

/// The cookie matches each of the first domains, and none of the others.
#[track_caller]
fn assert_domains(cookie: &SetCookie, matching: &[&str], other: &[&str]) {
    for domain in matching {
        assert!(cookie.matches_domain(domain.as_bytes()), "{domain}");
    }
    for domain in other {
        assert!(!cookie.matches_domain(domain.as_bytes()), "{domain}");
    }
}

/// The expiry date is `$seconds` after the time of the call.
#[track_caller]
fn assert_expires_in(seconds: i64, create: impl Fn() -> SetCookie) {
    let before = clock::time();
    let expires = create().get_expires().unwrap();
    let after = clock::time();
    assert!((before + seconds..=after + seconds).contains(&expires));
}

#[test]
fn test_converts_date_time_max_age_to_unix_timestamp() {
    let cookie = SetCookie::new(&arr([("Expires", Value::from("November 20, 1984"))])).unwrap();
    // UTC, the time zone of the tests.
    assert_eq!(cookie.get_expires(), Some(469_756_800));
}

#[test]
fn test_initializes_default_values() {
    assert_eq!(SetCookie::default().get_path().as_bytes(), b"/");
}

#[test]
fn test_ignores_invalid_expires_value() {
    let cookie = set_cookie(&[("Expires", "not a date")], []);
    assert_eq!(cookie.get_expires(), None);
}

#[test]
fn test_unparseable_expires_becomes_null() {
    let mut cookie = SetCookie::default();
    cookie
        .set_expires(&Value::from("this-is-not-a-date"))
        .unwrap();
    assert_eq!(cookie.get_expires(), None);
    assert!(!cookie.is_expired());
}

#[test]
fn test_unparseable_expires_from_string_becomes_null() {
    let cookie = from_string("foo=bar; Expires=garbage");
    assert_eq!(cookie.get_expires(), None);
    assert!(!cookie.is_expired());
}

/// What PHP 8.4.27's `strtotime()` gives in the time zone UTC.
#[rstest]
#[case::month_day_year("November 20, 1984", 469_756_800)]
#[case::month_day_year_without_a_comma("Nov 20 1984", 469_756_800)]
#[case::day_name_month_day_year("Tue Nov 20 1984", 469_756_800)]
#[case::american("11/20/1984", 469_756_800)]
#[case::slashes("1984/11/20", 469_756_800)]
#[case::dots("20.11.1984", 469_756_800)]
#[case::zone_abbreviation("Wed, 09-Jun-2021 10:18:14 PST", 1_623_262_694)]
#[case::summer_time_abbreviation("Sat, 07-Aug-2010 08:32:21 EDT", 1_281_184_341)]
#[case::date_and_zone("1984-11-20 10:00 EST", 469_810_800)]
fn test_expires_reads_uncommon_dates(#[case] text: &str, #[case] expected: i64) {
    let cookie = set_cookie(&[], [("Expires", Value::from(text))]);
    assert_eq!(cookie.get_expires(), Some(expected));
    assert!(cookie.is_expired());

    let cookie = from_string(&format!("foo=bar; Expires={text}"));
    assert_eq!(cookie.get_expires(), Some(expected));
}

#[test]
fn test_adds_expires_based_on_max_age() {
    assert_expires_in(100, || set_cookie(&[], [("Max-Age", Value::Int(100))]));
}

#[test]
fn test_keeps_expires_from_data_with_max_age() {
    let cookie = set_cookie(
        &[],
        [("Max-Age", Value::Int(60)), ("Expires", Value::Int(1))],
    );
    assert_eq!(cookie.get_expires(), Some(1));
    assert!(cookie.is_expired());
}

#[test]
fn test_max_age_overrides_expires_in_set_cookie_string() {
    assert_expires_in(60, || {
        from_string("sid=abc; Expires=Wed, 21 Oct 2037 07:28:00 GMT; Max-Age=60")
    });
}

#[test]
fn test_max_age_zero_expires_cookie() {
    let cookie = from_string("sid=abc; Max-Age=0");
    assert_eq!(cookie.get_max_age(), Some(0));
    assert!(cookie.is_expired());
}

#[test]
fn test_max_age_overrides_future_expires() {
    let cookie = from_string("sid=abc; Expires=Wed, 21 Oct 2037 07:28:00 GMT; Max-Age=0");
    assert_eq!(cookie.get_max_age(), Some(0));
    assert!(cookie.is_expired());
}

#[test]
fn test_negative_max_age_overrides_future_expires() {
    let cookie = from_string("sid=abc; Expires=Wed, 21 Oct 2037 07:28:00 GMT; Max-Age=-1");
    assert_eq!(cookie.get_max_age(), Some(-1));
    assert!(cookie.is_expired());
}

#[test]
fn test_parses_minimum_max_age() {
    let cookie = from_string(&format!("sid=abc; Max-Age={}", i64::MIN));
    assert_eq!(cookie.get_max_age(), Some(i64::MIN));
    assert!(cookie.is_expired());
    let expires = cookie.get_expires().unwrap();
    assert!((1..=clock::time()).contains(&expires));
}

#[test]
fn test_from_string_trims_only_rfc6265_whitespace() {
    let cookie = from_string("\tfoo\t=\t\x0Bbar\x0B\t; \tPath\t=\t/p\t");
    assert_eq!(name(&cookie), text("foo"));
    assert_eq!(value(&cookie), text("\x0Bbar\x0B"));
    assert_eq!(cookie.get_path().as_bytes(), b"/p");
}

#[test]
fn test_from_string_ignores_valueless_typed_attributes() {
    let cookie = from_string("foo=bar; Domain; Path; Expires; Max-Age; Value; Secure");
    assert_eq!(name(&cookie), text("foo"));
    assert_eq!(value(&cookie), text("bar"));
    assert_eq!(domain(&cookie), None);
    assert_eq!(cookie.get_path().as_bytes(), b"/");
    assert_eq!(cookie.get_expires(), None);
    assert_eq!(cookie.get_max_age(), None);
    assert!(cookie.get_secure());
}

#[test]
fn test_holds_values() {
    let t = clock::time();
    let data = arr([
        ("Name", Value::from("foo")),
        ("Value", Value::from("baz")),
        ("Path", Value::from("/bar")),
        ("Domain", Value::from("baz.com")),
        ("Expires", Value::Int(t)),
        ("Max-Age", Value::Int(100)),
        ("Secure", Value::Bool(true)),
        ("Discard", Value::Bool(true)),
        ("HttpOnly", Value::Bool(true)),
        ("foo", Value::from("baz")),
        ("bar", Value::from("bam")),
    ]);
    let mut cookie = SetCookie::new(&data).unwrap();
    // assertEquals() does not compare the order of the keys.
    let actual = cookie.to_array();
    assert_eq!(actual.len(), data.len());
    for (key, value) in data.iter() {
        assert_eq!(actual.get(key), Some(value));
    }
    assert_eq!(name(&cookie), text("foo"));
    assert_eq!(value(&cookie), text("baz"));
    assert_eq!(domain(&cookie), text("baz.com"));
    assert_eq!(cookie.get_path().as_bytes(), b"/bar");
    assert_eq!(cookie.get_expires(), Some(t));
    assert_eq!(cookie.get_max_age(), Some(100));
    assert!(cookie.get_secure() && cookie.get_discard() && cookie.get_http_only());

    cookie.set_name(b"a");
    cookie.set_value(b"b");
    cookie.set_path(b"c");
    cookie.set_domain(Some(b"bar.com"));
    cookie.set_expires(&Value::Int(10)).unwrap();
    cookie.set_max_age(Some(200));
    cookie.set_secure(false);
    cookie.set_http_only(false);
    cookie.set_discard(false);
    assert_eq!(name(&cookie), text("a"));
    assert_eq!(value(&cookie), text("b"));
    assert_eq!(cookie.get_path().as_bytes(), b"c");
    assert_eq!(domain(&cookie), text("bar.com"));
    assert_eq!(cookie.get_expires(), Some(10));
    assert_eq!(cookie.get_max_age(), Some(200));
    assert!(!cookie.get_secure() && !cookie.get_discard() && !cookie.get_http_only());
}

#[rstest]
#[case("Name", Value::Bool(false))]
#[case("Value", Value::Bool(false))]
#[case("Domain", Value::Bool(false))]
#[case("Path", Value::Bool(false))]
#[case("Max-Age", Value::from("10"))]
#[case("Expires", Value::Bool(false))]
#[case("Secure", Value::from("true"))]
#[case("Discard", Value::from("true"))]
#[case("HttpOnly", Value::from("true"))]
#[case("HostOnly", Value::from("true"))]
fn test_rejects_invalid_cookie_field_types(#[case] field: &str, #[case] value: Value) {
    let result = SetCookie::new(&arr([(field, value)]));
    expect_thrown(result, "InvalidArgumentException", "");
}

#[test]
fn test_allows_zero_name_and_value() {
    let cookie = set_cookie(
        &[("Name", "0"), ("Value", "0"), ("Domain", "example.com")],
        [],
    );
    assert_eq!(name(&cookie), text("0"));
    assert_eq!(value(&cookie), text("0"));
}

#[test]
fn test_from_string_still_normalizes_flags_and_max_age() {
    let cookie = from_string("foo=bar; Max-Age=10; Secure; HttpOnly");
    assert_eq!(cookie.get_max_age(), Some(10));
    assert!(cookie.get_secure());
    assert!(cookie.get_http_only());
}

#[rstest]
#[case("0.5")]
#[case("1.5")]
#[case("1e3")]
#[case("5.")]
#[case(".5")]
fn test_ignores_float_like_max_age(#[case] max_age: &str) {
    let cookie = from_string(&format!(
        "foo=bar; Max-Age={max_age}; Expires=Wed, 21 Oct 2037 07:28:00 GMT"
    ));
    assert_eq!(cookie.get_max_age(), None);
    assert!(!cookie.is_expired());
}

#[rstest]
#[case("10", Some(10))]
#[case("+5", Some(5))]
#[case("-3", Some(-3))]
#[case("999999999999999999999999", None)]
fn test_accepts_integer_max_age_syntax(#[case] max_age: &str, #[case] expected: Option<i64>) {
    let cookie = from_string(&format!("foo=bar; Max-Age={max_age}"));
    assert_eq!(cookie.get_max_age(), expected);
}

#[test]
fn test_set_expires_still_parses_float_like_numeric_string() {
    let mut cookie = SetCookie::default();
    cookie.set_expires(&Value::from("1.5")).unwrap();
    assert_eq!(cookie.get_expires(), Some(1));
}

#[test]
fn test_ignores_huge_max_age() {
    let cookie = from_string("foo=bar; Max-Age=999999999999999999999999");
    assert_eq!(cookie.get_max_age(), None);
}

#[test]
fn test_clamps_max_age_that_would_overflow_expiry() {
    let cookie = from_string(&format!("foo=bar; Max-Age={}", i64::MAX));
    assert_eq!(cookie.get_max_age(), Some(i64::MAX));
    assert_eq!(cookie.get_expires(), Some(i64::MAX));
}

#[test]
fn test_ignores_huge_numeric_expires() {
    let cookie = from_string("foo=bar; Expires=999999999999999999999999");
    assert_eq!(cookie.get_expires(), None);
}

#[test]
fn test_determines_if_expired() {
    let mut cookie = SetCookie::default();
    cookie.set_expires(&Value::Int(10)).unwrap();
    assert!(cookie.is_expired());
    cookie.set_expires(&super::in_seconds(10000)).unwrap();
    assert!(!cookie.is_expired());
}

#[test]
fn test_matches_ipv6_domains_across_spellings() {
    let cookie = of_domain("[2001:0DB8:0:0:0:0:0:1]");
    assert_eq!(domain(&cookie), text("[2001:db8::1]"));
    assert_domains(
        &cookie,
        &["[2001:0db8::1]", "[2001:db8::1]"],
        &["[2001:db8::2]"],
    );
}

#[test]
fn test_matches_bare_ipv6_domains_across_spellings() {
    let mut cookie = of_domain("2001:0DB8:0:0:0:0:0:1");
    assert_eq!(domain(&cookie), text("2001:db8::1"));
    assert_domains(
        &cookie,
        &["2001:0db8::1"],
        &["[2001:db8::1]", "2001:db8::2"],
    );
    cookie.set_domain(Some(b"2001:0DB8::2"));
    assert_eq!(domain(&cookie), text("2001:db8::2"));
}

#[test]
fn test_zone_bearing_ipv6_domains_match_exact_text_only() {
    assert_domains(
        &of_domain("[fe80::1%25eth0]"),
        &["[fe80::1%25ETH0]"],
        &["[fe80::1]", "x.[fe80::1%25eth0]"],
    );
}

#[test]
fn test_literal_like_domains_do_not_suffix_match() {
    assert_domains(&of_domain("[v1.AB]"), &["[v1.ab]"], &["x.[v1.ab]"]);
    assert_domains(&of_domain("[::1"), &["[::1"], &["x.[::1"]);
    assert_domains(
        &of_domain("fe80::1%eth0"),
        &["FE80::1%ETH0"],
        &["x.fe80::1%eth0"],
    );
}

#[test]
fn test_invalid_request_hosts_do_not_suffix_match() {
    assert_domains(
        &of_domain("example.com"),
        &["www.example.com"],
        &[
            "[v1.ab].example.com",
            "fe80::1.example.com",
            "evil\t.example.com",
        ],
    );
}

#[test]
fn test_matches_domain() {
    let mut cookie = SetCookie::default();
    assert_domains(&cookie, &[], &["baz.com"]);
    cookie.set_domain(Some(b"baz.com"));
    assert_domains(&cookie, &["baz.com"], &["bar.com"]);
    cookie.set_domain(Some(b".baz.com"));
    assert_domains(
        &cookie,
        &[".baz.com", "foo.baz.com", "baz.com"],
        &["baz.bar.com", "foo.baz.com\n"],
    );
    cookie.set_domain(Some(b"..example.com"));
    assert_eq!(domain(&cookie), text(".example.com"));
    assert_domains(&cookie, &[], &["example.com", "sub.example.com"]);
    cookie.set_domain(Some(b".127.0.0.1"));
    assert_domains(&cookie, &["127.0.0.1"], &[]);
    cookie.set_domain(Some(b"127.0.0.1"));
    assert_domains(&cookie, &["127.0.0.1"], &[]);
    cookie.set_domain(Some(b".com."));
    assert_domains(&cookie, &[], &["baz.com"]);
    cookie.set_domain(Some(b".local"));
    assert_domains(&cookie, &["example.local"], &[]);
    cookie.set_domain(Some(b"example.com/"));
    assert_domains(&cookie, &[], &["example.com"]);
}

#[test]
fn test_ip_literal_domain_is_exact_match_only() {
    assert_domains(
        &of_domain("192.168.0.1"),
        &["192.168.0.1"],
        &["evil.192.168.0.1", "10.192.168.0.1"],
    );
}

#[test]
fn test_bare_numeric_domain_is_exact_match_only() {
    assert_domains(&of_domain("1"), &["1"], &["evil.1"]);
}

#[test]
fn test_hexadecimal_numeric_domains_are_exact_match_only() {
    for domain in ["0x7f000001", "0177.0.0.0x1"] {
        let prefixed = format!("evil.{domain}");
        assert_domains(&of_domain(domain), &[domain], &[&prefixed]);
    }
}

#[test]
fn test_non_numeric_hex_prefixed_domains_keep_suffix_matching() {
    assert_domains(&of_domain("0xname"), &["sub.0xname"], &[]);
}

#[test]
fn test_percent_escaped_domain_is_exact_match_only() {
    for domain in ["192.168.0.%31", "%30x7f000001"] {
        let prefixed = format!("evil.{domain}");
        assert_domains(&of_domain(domain), &[domain], &[&prefixed]);
    }
}

#[test]
fn test_bare_unbracketed_ipv6_domain_is_exact_match_only() {
    assert_domains(&of_domain("::1"), &["::1"], &["evil.::1"]);
}

#[test]
fn test_bracketed_ipv6_domain_is_exact_match_only() {
    assert_domains(&of_domain("[::1]"), &["[::1]"], &["x.[::1]"]);
}

#[test]
fn test_leading_dot_ip_domain_is_exact_match_only() {
    assert_domains(
        &of_domain(".192.168.0.1"),
        &["192.168.0.1"],
        &["evil.192.168.0.1"],
    );
}

#[test]
fn test_registrable_domain_still_matches_subdomains() {
    assert_domains(&of_domain("example.com"), &["sub.example.com"], &[]);
}

#[test]
fn test_trailing_dot_ip_domain_does_not_leak() {
    assert_domains(&of_domain("192.168.0.1."), &[], &["evil.192.168.0.1."]);
}

#[test]
fn test_trailing_dot_bare_numeric_domain_does_not_leak() {
    assert_domains(&of_domain("1."), &[], &["evil.1."]);
}

#[rstest]
#[case(".")]
#[case("..")]
#[case("...")]
fn test_does_not_match_dot_only_domain(#[case] domain: &str) {
    assert_domains(&of_domain(domain), &[], &["victim.com"]);
}

/// A host-only cookie of this domain.
fn host_only(domain: &str) -> SetCookie {
    set_cookie(
        &[("Name", "sid"), ("Value", "abc"), ("Domain", domain)],
        [("HostOnly", Value::Bool(true))],
    )
}

#[test]
fn test_host_only_cookie_only_matches_exact_domain() {
    assert_domains(
        &host_only("example.com"),
        &["example.com"],
        &["foo.example.com", "not-example.com"],
    );
}

#[test]
fn test_host_only_cookie_matches_ip_exactly() {
    assert_domains(&host_only("127.0.0.1"), &["127.0.0.1"], &["foo.127.0.0.1"]);
}

#[rstest]
#[case("/foo", "/foo", true)]
#[case("/foo", "/Foo", false)]
#[case("/foo", "/fo", false)]
#[case("/foo", "/foo/bar", true)]
#[case("/foo", "/foo/bar/baz", true)]
#[case("/foo", "/foo/bar//baz", true)]
#[case("/foo", "/foobar", false)]
#[case("/foo/bar", "/foo", false)]
#[case("/foo/bar", "/foobar", false)]
#[case("/foo/bar", "/foo/bar", true)]
#[case("/foo/bar", "/foo/bar/", true)]
#[case("/foo/bar", "/foo/bar/baz", true)]
#[case("/foo/bar/", "/foo/bar", false)]
#[case("/foo/bar/", "/foo/bar/", true)]
#[case("/foo/bar/", "/foo/bar/baz", true)]
#[case("0e0", "0", false)]
#[case("0", "0", true)]
fn test_matches_path(
    #[case] cookie_path: &str,
    #[case] request_path: &str,
    #[case] is_match: bool,
) {
    let mut cookie = SetCookie::default();
    cookie.set_path(cookie_path.as_bytes());
    assert_eq!(cookie.matches_path(request_path.as_bytes()), is_match);
}

const NO_DOMAIN: Result<(), &str> = Err("The cookie domain must not be empty");

#[rstest]
#[case("foo", Some("baz"), Some("bar"), Ok(()))]
#[case("0", Some("0"), Some("0"), Ok(()))]
#[case("foo[bar]", Some("baz"), Some("bar"), Ok(()))]
#[case("foo", Some(""), Some("bar"), Ok(()))]
#[case("", Some("baz"), Some("bar"), Err("The cookie name must not be empty"))]
#[case("foo", None, Some("bar"), Err("The cookie value must not be empty"))]
#[case("foo", Some("baz"), Some(""), NO_DOMAIN)]
#[case("foo", Some("baz"), Some("."), NO_DOMAIN)]
#[case("foo", Some("baz"), Some(".."), NO_DOMAIN)]
#[case("foo", Some("baz"), Some("..."), NO_DOMAIN)]
#[case("foo", Some("baz"), None, Ok(()))]
#[case(
    "foo\r",
    Some("baz"),
    Some("0"),
    Err(r#"Cookie name must not contain invalid characters: ASCII Control characters (0-31;127), space, tab and the following characters: ()<>@,;:\"/?={}"#)
)]
fn test_validates_cookies(
    #[case] name: &str,
    #[case] value: Option<&str>,
    #[case] domain: Option<&str>,
    #[case] expected: Result<(), &str>,
) {
    let nullable = |value: Option<&str>| value.map_or(Value::Null, Value::from);
    let cookie = set_cookie(
        &[("Name", name)],
        [("Value", nullable(value)), ("Domain", nullable(domain))],
    );
    assert_eq!(cookie.validate(), expected);
}

#[test]
fn test_does_not_match_ip() {
    assert_domains(&of_domain("192.168.16."), &[], &["192.168.16.121"]);
}

#[test]
fn test_converts_to_string() {
    let cookie = set_cookie(
        &[
            ("Name", "test"),
            ("Value", "123"),
            ("Domain", "foo.com"),
            ("Path", "/abc"),
        ],
        [
            ("Expires", Value::Int(1_382_916_008)),
            ("HttpOnly", Value::Bool(true)),
            ("Secure", Value::Bool(true)),
        ],
    );
    assert_eq!(
        cookie.to_php_string().to_string(),
        "test=123; Domain=foo.com; Path=/abc; Expires=Sun, 27 Oct 2013 23:20:08 GMT; Secure; HttpOnly"
    );
}

#[test]
fn test_converts_to_string_without_domain_attribute() {
    let cookie = set_cookie(&[("Name", "test"), ("Value", "123")], []);
    assert_eq!(cookie.to_php_string().to_string(), "test=123; Path=/");
}

#[test]
fn test_converts_host_only_cookie_to_string_without_domain_attribute() {
    let cookie = set_cookie(
        &[
            ("Name", "test"),
            ("Value", "123"),
            ("Domain", "example.com"),
        ],
        [("HostOnly", Value::Bool(true))],
    );
    assert_eq!(cookie.to_php_string().to_string(), "test=123; Path=/");
    assert_eq!(
        cookie.to_array().get(&Key::from("HostOnly")),
        Some(&Value::Bool(true))
    );
}

#[test]
fn test_ignores_host_only_set_cookie_extension() {
    let cookie = from_string("test=123; HostOnly; Domain=example.com");
    assert!(!cookie.get_host_only());
    assert!(!cookie.to_array().contains_key(&Key::from("HostOnly")));
}

#[rstest]
#[case("test=123; Name=other; Domain=example.com")]
#[case("test=123; Value=other; Domain=example.com")]
#[case("test=123; Domain=example.com; nAmE=other; vAlUe=other")]
fn test_ignores_name_and_value_set_cookie_attributes(#[case] header: &str) {
    let cookie = from_string(header);
    assert_eq!(name(&cookie), text("test"));
    assert_eq!(value(&cookie), text("123"));
    assert_eq!(
        cookie.to_php_string().to_string(),
        "test=123; Domain=example.com; Path=/"
    );
}

#[test]
fn test_rejects_host_only_cookie_without_domain() {
    let cookie = set_cookie(
        &[("Name", "test"), ("Value", "123")],
        [("HostOnly", Value::Bool(true))],
    );
    assert_eq!(
        cookie.validate(),
        Err("Host-only cookies must have a domain")
    );
}

/// The attributes `cookieParserDataProvider()` expects, the defaults with
/// these set.
fn parsed<const N: usize>(text: &[(&str, &str)], others: [(&str, Value); N]) -> PhpArray {
    let mut data = SetCookie::default().to_array();
    for (key, value) in attributes(text, others).iter() {
        data.insert(key.clone(), value.clone());
    }
    data
}

const LONG_NAME: &str = "SESS3a6f27284c4d8b34b6f4ff98cb87703e";
const LONG_VALUE: &str = "Ts-5YeSyvOCMS%2CzkEb9eDfW4C4ZNFOcRYdu-3JpEAXIm58aH";
const TRUE: Value = Value::Bool(true);

#[rstest]
#[case::phpsessid(
    &["ASIHTTPRequestTestCookie=This+is+the+value; expires=Sat, 26-Jul-2008 17:00:42 GMT; path=/tests; domain=allseeing-i.com; PHPSESSID=6c951590e7a9359bcedde25cda73e43c; path=/;"],
    parsed(
        &[
            ("Domain", "allseeing-i.com"),
            ("PHPSESSID", "6c951590e7a9359bcedde25cda73e43c"),
            ("Expires", "Sat, 26-Jul-2008 17:00:42 GMT"),
            ("Name", "ASIHTTPRequestTestCookie"),
            ("Value", "This+is+the+value"),
        ],
        [],
    ),
)]
#[case::empty(&["", "foo", "; foo"], parsed(&[], []))]
#[case::quotes(&["foo=\"bar\""], parsed(&[("Name", "foo"), ("Value", "\"bar\"")], []))]
#[case::blank_value(
    &["foo=", "foo =", "foo =;", "foo= ;", "foo =", "foo= "],
    parsed(&[("Name", "foo"), ("Value", "")], []),
)]
#[case::spaces(
    &["foo=1", "foo =1", "foo =1;", "foo=1 ;", "foo =1", "foo= 1", "foo = 1 ;"],
    parsed(&[("Name", "foo"), ("Value", "1")], []),
)]
#[case::domain_only(
    &["justacookie=foo; domain=example.com"],
    parsed(&[("Name", "justacookie"), ("Value", "foo"), ("Domain", "example.com")], []),
)]
#[case::named_expires(
    &["expires=tomorrow; secure; path=/Space Out/; expires=Tue, 21-Nov-2006 08:33:44 GMT; domain=.example.com"],
    parsed(
        &[
            ("Name", "expires"),
            ("Value", "tomorrow"),
            ("Domain", "example.com"),
            ("Path", "/Space Out/"),
            ("Expires", "Tue, 21-Nov-2006 08:33:44 GMT"),
        ],
        [("Secure", TRUE)],
    ),
)]
#[case::named_domain(
    &["domain=unittests; expires=Tue, 21-Nov-2006 08:33:44 GMT; domain=example.com; path=/some value/"],
    parsed(
        &[
            ("Name", "domain"),
            ("Value", "unittests"),
            ("Domain", "example.com"),
            ("Path", "/some value/"),
            ("Expires", "Tue, 21-Nov-2006 08:33:44 GMT"),
        ],
        [],
    ),
)]
#[case::named_path(
    &["path=indexAction; path=/; domain=.foo.com; expires=Tue, 21-Nov-2006 08:33:44 GMT"],
    parsed(
        &[
            ("Name", "path"),
            ("Value", "indexAction"),
            ("Domain", "foo.com"),
            ("Expires", "Tue, 21-Nov-2006 08:33:44 GMT"),
        ],
        [],
    ),
)]
#[case::named_secure(
    &["secure=sha1; secure; SECURE; domain=some.really.deep.domain.com; version=1; Max-Age=86400"],
    parsed(
        &[
            ("Name", "secure"),
            ("Value", "sha1"),
            ("Domain", "some.really.deep.domain.com"),
            ("version", "1"),
        ],
        [("Secure", TRUE), ("Max-Age", Value::Int(86400))],
    ),
)]
#[case::discard(
    &["PHPSESSID=123456789+abcd%2Cef; secure; discard; domain=.localdomain; path=/foo/baz; expires=Tue, 21-Nov-2006 08:33:44 GMT;"],
    parsed(
        &[
            ("Name", "PHPSESSID"),
            ("Value", "123456789+abcd%2Cef"),
            ("Domain", "localdomain"),
            ("Path", "/foo/baz"),
            ("Expires", "Tue, 21-Nov-2006 08:33:44 GMT"),
        ],
        [("Secure", TRUE), ("Discard", TRUE)],
    ),
)]
#[case::missing_semicolon(
    &["fr=synced; Max-Age=604800 Expires=Mon, 12 Dec 2022 13:27:50 GMT; Domain=.example.com; Path=/; SameSite=None; Secure; HttpOnly"],
    parsed(
        &[
            ("Name", "fr"),
            ("Value", "synced"),
            ("Domain", "example.com"),
            ("SameSite", "None"),
        ],
        [("Secure", TRUE), ("HttpOnly", TRUE)],
    ),
)]
#[case::max_age(
    &["SESS3a6f27284c4d8b34b6f4ff98cb87703e=Ts-5YeSyvOCMS%2CzkEb9eDfW4C4ZNFOcRYdu-3JpEAXIm58aH; expires=Wed, 07-Jun-2023 15:56:35 GMT; Max-Age=2000000; path=/; domain=.example.com; HttpOnly; SameSite=Lax"],
    parsed(
        &[
            ("Name", LONG_NAME),
            ("Value", LONG_VALUE),
            ("Domain", "example.com"),
            ("SameSite", "Lax"),
        ],
        [("Max-Age", Value::Int(2_000_000)), ("HttpOnly", TRUE)],
    ),
)]
#[case::invalid_max_age(
    &["SESS3a6f27284c4d8b34b6f4ff98cb87703e=Ts-5YeSyvOCMS%2CzkEb9eDfW4C4ZNFOcRYdu-3JpEAXIm58aH; expires=Wed, 07-Jun-2023 15:56:35 GMT; Max-Age=qwerty; path=/; domain=.example.com; HttpOnly; SameSite=Lax"],
    parsed(
        &[
            ("Name", LONG_NAME),
            ("Value", LONG_VALUE),
            ("Domain", "example.com"),
            ("Expires", "Wed, 07-Jun-2023 15:56:35 GMT"),
            ("SameSite", "Lax"),
        ],
        [("HttpOnly", TRUE)],
    ),
)]
fn test_parse_cookie(#[case] cookies: &[&str], #[case] mut expected: PhpArray) {
    let expires = expected.get(&Key::from("Expires")).cloned();
    let max_age = expected.get(&Key::from("Max-Age")).cloned();
    expected.insert("Expires", Value::Null);
    for cookie in cookies {
        let before = clock::time();
        let mut actual = from_string(cookie).to_array();
        let after = clock::time();
        if let Some(Value::Int(actual)) = actual.get(&Key::from("Expires")) {
            match (&max_age, &expires) {
                (Some(Value::Int(m)), _) => assert!((before + m..=after + m).contains(actual)),
                (_, Some(Value::String(date))) => {
                    let date = dateparse::strtotime(date.as_bytes(), before).unwrap();
                    assert_eq!(date, Some(*actual));
                }
                _ => panic!("unexpected Expires: {actual}"),
            }
        } else {
            let unset = !matches!(max_age, Some(Value::Int(_)))
                && !matches!(expires, Some(Value::String(_)));
            assert!(unset, "no Expires: {cookie}");
        }
        actual.insert("Expires", Value::Null);
        assert_eq!(actual.len(), expected.len(), "{cookie}");
        for (key, value) in expected.iter() {
            assert_eq!(actual.get(key), Some(value), "{cookie}");
        }
    }
}

#[rstest]
#[case("FOO=bar; expires=Thu, 01 Jan 1970 00:00:00 GMT;", true)]
#[case("FOO=bar; expires=Thu, 01 Jan 1970 00:00:01 GMT;", true)]
#[case("FOO=bar; Max-Age=3600;", false)]
#[case("FOO=bar; Max-Age=0;", true)]
#[case("FOO=bar;", false)]
fn test_is_expired(#[case] cookie: &str, #[case] expired: bool) {
    assert_eq!(from_string(cookie).is_expired(), expired);
}

#[rstest]
#[case("Sun Nov  6 08:49:37 1994", Some(784_111_777))]
#[case("Sun, 06 Nov 1994 08:49:37 +0200", Some(784_104_577))]
#[case("Monday, 06-Nov-94 08:49:37 GMT", Some(784_111_777))]
#[case("Mon Nov  6 08:49:37 1994", Some(784_111_777))]
#[case("Thurs, 00:00:00 GMT", None)]
#[case("-1", Some(-1))]
#[case("", None)]
fn test_from_string_reads_expires_in_utc(#[case] expires: &str, #[case] expected: Option<i64>) {
    assert!(date_default_timezone_set("America/New_York"));
    let cookie = from_string(&format!("sid=abc; Expires={expires}"));
    assert!(date_default_timezone_set("UTC"));
    assert_eq!(cookie.get_expires(), expected);
}
