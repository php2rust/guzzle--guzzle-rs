//! Upstream: guzzlehttp/guzzle tests/Cookie/CookieJarTest.php

use std::slice;
use std::sync::Arc;

use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::value::datetime::gmdate;
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Thrown, Value, clock};
use php2rs_guzzle_guzzle::cookie::cookie_jar::{CookieArg, snapshot};
use php2rs_guzzle_guzzle::cookie::{CookieJar, CookieJarInterface, SetCookie, cookie_ref};
use psr_http_message::{MessageInterface, RequestInterface, Uri as PsrUri, UriInterface};
use rstest::rstest;

use super::{attributes, in_seconds, set_cookie, store};
use crate::support::{arr, expect_thrown, get, list, response, same_request, strings};

const TRUE: Value = Value::Bool(true);

/// `getTestCookies()`.
fn sample_cookies() -> [SetCookie; 3] {
    let cookie = |name, value, domain, path, other: (&str, Value)| {
        set_cookie(
            &[
                ("Name", name),
                ("Value", value),
                ("Domain", domain),
                ("Path", path),
            ],
            [other],
        )
    };
    [
        cookie("foo", "bar", "foo.com", "/", ("Discard", TRUE)),
        cookie(
            "test",
            "123",
            "baz.com",
            "/foo",
            ("Expires", Value::Int(2_139_722_880)),
        ),
        cookie(
            "you",
            "123",
            "bar.com",
            "/boo",
            ("Expires", in_seconds(1000)),
        ),
    ]
}

/// A jar of these cookies.
fn jar_of(cookies: &[SetCookie]) -> CookieJar {
    let jar = CookieJar::default();
    for cookie in cookies {
        assert!(jar.set_cookie(&cookie_ref(cookie.clone())).unwrap());
    }
    jar
}

/// `new CookieJar(false, $cookies)`.
fn jar_of_arrays(cookies: &[PhpArray]) -> CookieJar {
    let cookies: Vec<CookieArg> = cookies.iter().cloned().map(CookieArg::Array).collect();
    CookieJar::new(false, &cookies).unwrap()
}

/// `$jar->getIterator()->getArrayCopy()`.
fn cookies(jar: &CookieJar) -> Vec<SetCookie> {
    jar.cookies().iter().map(snapshot).collect()
}

/// `$jar->getCookieByName($name)`.
fn named(jar: &CookieJar, name: &str) -> Option<SetCookie> {
    jar.get_cookie_by_name(name.as_bytes())
        .map(|cookie| snapshot(&cookie))
}

/// `$jar->getCookieByName($name)->getValue()`.
#[track_caller]
fn value_of(jar: &CookieJar, name: &str) -> String {
    named(jar, name).unwrap().get_value().unwrap().to_string()
}

fn names(jar: &CookieJar) -> Vec<String> {
    cookies(jar)
        .iter()
        .map(|cookie| cookie.get_name().unwrap().to_string())
        .collect()
}

/// `\array_column($jar->toArray(), $attribute)`.
fn column(jar: &CookieJar, attribute: &str) -> Vec<Value> {
    jar.to_array()
        .iter()
        .filter_map(|cookie| cookie.get(&Key::from(attribute)).cloned())
        .collect()
}

/// `new Response(200, ['Set-Cookie' => $headers])`.
fn response_setting(headers: &[&str]) -> Response {
    let headers = arr([("Set-Cookie", list(headers))]);
    Response::new(200, &headers, None, b"1.1", None).unwrap()
}

/// Extracts the cookies of a response to a GET request of this URI.
#[track_caller]
fn extract(jar: &CookieJar, uri: &str, headers: &[&str]) {
    jar.extract_cookies(&get(uri), &response_setting(headers))
        .unwrap();
}

/// The `Cookie` header of a GET request of this URI, `""` without one.
#[track_caller]
fn header(jar: &CookieJar, uri: &str) -> String {
    let request = jar.with_cookie_header(&get(uri)).unwrap();
    let header = request.get_header_line(b"Cookie").to_string();
    assert_eq!(request.has_header(b"Cookie"), !header.is_empty());
    header
}

const EXAMPLE: &str = "https://example.com/";

/// `(new \DateTimeImmutable())->add(new \DateInterval('P1D'))
/// ->format(\DateTime::COOKIE)`.
fn future_expiration_date() -> String {
    gmdate("l, d-M-Y H:i:s T", clock::time() + 86400)
}

/// The mock of `UriInterface`: a host that the URI class would not keep.
#[derive(Debug)]
struct HostUri(&'static str);

impl UriInterface for HostUri {
    fn get_scheme(&self) -> PhpString {
        PhpString::from("http")
    }
    fn get_authority(&self) -> PhpString {
        self.get_host()
    }
    fn get_user_info(&self) -> PhpString {
        PhpString::default()
    }
    fn get_host(&self) -> PhpString {
        PhpString::from(self.0)
    }
    fn get_port(&self) -> Option<i64> {
        None
    }
    fn get_path(&self) -> PhpString {
        PhpString::from("/")
    }
    fn get_query(&self) -> PhpString {
        PhpString::default()
    }
    fn get_fragment(&self) -> PhpString {
        PhpString::default()
    }
    fn with_scheme(&self, _: &[u8]) -> Result<PsrUri, Thrown> {
        unreachable!("not called")
    }
    fn with_user_info(&self, _: &[u8], _: Option<&[u8]>) -> Result<PsrUri, Thrown> {
        unreachable!("not called")
    }
    fn with_host(&self, _: &[u8]) -> Result<PsrUri, Thrown> {
        unreachable!("not called")
    }
    fn with_port(&self, _: Option<i64>) -> Result<PsrUri, Thrown> {
        unreachable!("not called")
    }
    fn with_path(&self, _: &[u8]) -> Result<PsrUri, Thrown> {
        unreachable!("not called")
    }
    fn with_query(&self, _: &[u8]) -> Result<PsrUri, Thrown> {
        unreachable!("not called")
    }
    fn with_fragment(&self, _: &[u8]) -> PsrUri {
        unreachable!("not called")
    }
    fn to_php_string(&self) -> PhpString {
        PhpString::from(format!("http://{}/", self.0))
    }
}

/// A request whose URI has this host.
fn request_to_host(host: &'static str) -> Request {
    let request = get("http://example.com/")
        .with_uri(Arc::new(HostUri(host)), true)
        .unwrap();
    assert_eq!(request.get_uri().get_host().as_bytes(), host.as_bytes());
    request
}

#[test]
fn test_canonicalizes_ipv6_host_identities_across_spellings() {
    let jar = CookieJar::default();
    let request = request_to_host("[2001:0DB8:0:0:0:0:0:1]");
    jar.extract_cookies(&request, &response_setting(&["a=b"]))
        .unwrap();
    assert_eq!(column(&jar, "Domain"), [Value::from("[2001:db8::1]")]);
    assert_eq!(header(&jar, "http://[2001:db8::1]/"), "a=b");
}

#[test]
fn test_coalesces_equivalent_bare_ipv6_cookie_domains() {
    let cookie = |value, domain| strings(&[("Name", "foo"), ("Value", value), ("Domain", domain)]);
    let jar = jar_of_arrays(&[
        cookie("bar", "2001:0DB8:0:0:0:0:0:1"),
        cookie("baz", "2001:db8::1"),
    ]);
    assert_eq!(column(&jar, "Domain"), [Value::from("2001:db8::1")]);
    assert_eq!(column(&jar, "Value"), [Value::from("baz")]);
}

#[test]
fn test_does_not_emit_or_clear_cookies_for_literal_like_suffix_hosts() {
    let cookie = strings(&[("Name", "foo"), ("Value", "bar"), ("Domain", "[v1.ab]")]);
    let jar = jar_of_arrays(&[cookie]);
    let request = request_to_host("x.[v1.ab]");
    assert!(same_request(
        &request,
        &jar.with_cookie_header(&request).unwrap()
    ));
    jar.clear(Some(b"x.[v1.ab]"), None, None);
    assert_eq!(jar.count(), 1);
    jar.clear(Some(b"[v1.AB]"), None, None);
    assert_eq!(jar.count(), 0);
}

#[test]
fn test_does_not_emit_cookies_to_hexadecimal_numeric_suffix_hosts() {
    let cookie = strings(&[("Name", "foo"), ("Value", "bar"), ("Domain", "0x7f000001")]);
    let jar = jar_of_arrays(&[cookie]);
    assert_eq!(header(&jar, "http://0x7f000001/"), "foo=bar");
    assert_eq!(header(&jar, "http://evil.0x7f000001/"), "");
}

#[test]
fn test_creates_from_array() {
    let cookies = strings(&[("foo", "bar"), ("baz", "bam")]);
    let jar = CookieJar::from_array(&cookies, b"example.com").unwrap();
    assert_eq!(jar.count(), 2);
}

#[test]
fn test_creates_from_array_with_scalar_names_and_values() {
    let mut cookies = PhpArray::new();
    cookies.insert(Key::Int(1), Value::Int(0));
    cookies.insert("enabled", TRUE);
    let jar = CookieJar::from_array(&cookies, b"example.com").unwrap();
    assert_eq!(value_of(&jar, "1"), "0");
    assert_eq!(value_of(&jar, "enabled"), "1");
}

#[test]
fn test_rejects_non_scalar_cookie_values_from_array() {
    let cookies = arr([("foo", Value::Array(PhpArray::new()))]);
    let result = CookieJar::from_array(&cookies, b"example.com");
    expect_thrown(result, "InvalidArgumentException", "");
}

#[test]
fn test_empty_jar_is_countable() {
    assert_eq!(CookieJar::default().count(), 0);
}

#[test]
fn test_gets_cookies_by_name() {
    let cookies = sample_cookies();
    let jar = jar_of(&cookies);
    assert_eq!(named(&jar, "foo").as_ref(), Some(&cookies[0]));
    assert!(named(&jar, "doesnotexist").is_none());
    assert!(named(&jar, "").is_none());
}

#[test]
fn test_gets_cookies_by_name_case_sensitively() {
    let jar = CookieJar::default();
    for (name, value) in [("SID", "upper"), ("sid", "lower")] {
        store(
            &jar,
            &[("Name", name), ("Value", value), ("Domain", "example.com")],
            [],
        );
    }
    assert_eq!(value_of(&jar, "SID"), "upper");
    assert_eq!(value_of(&jar, "sid"), "lower");
    assert!(named(&jar, "sId").is_none());
}

#[test]
fn test_stores_and_retrieves_cookies() {
    let expected = sample_cookies();
    let jar = jar_of(&expected);
    assert_eq!(jar.count(), 3);
    assert_eq!(cookies(&jar), expected);
}

#[test]
fn test_removes_temporary_cookies() {
    let expected = sample_cookies();
    let jar = jar_of(&expected);
    jar.clear_session_cookies();
    assert_eq!(cookies(&jar), expected[1..]);
}

#[test]
fn test_removes_selectively() {
    let jar = jar_of(&sample_cookies());
    jar.clear(Some(b"foo.com"), None, None);
    assert_eq!(jar.count(), 2);
    jar.clear(Some(b"foo.com"), None, None);
    assert_eq!(jar.count(), 2);
    jar.clear(Some(b"bar.com"), Some(b"/boo"), None);
    assert_eq!(jar.count(), 1);
    jar.clear(Some(b"baz.com"), Some(b"/foo"), Some(b"test"));
    assert_eq!(jar.count(), 0);
}

/// A jar of cookies with these names, domains and paths.
fn jar_of_paths(cookies: &[(&str, &str, &str)]) -> CookieJar {
    let jar = CookieJar::default();
    for (name, domain, path) in cookies {
        let cookie = [
            ("Name", *name),
            ("Value", "123"),
            ("Domain", domain),
            ("Path", path),
        ];
        assert!(store(&jar, &cookie, []));
    }
    jar
}

#[test]
fn test_deletes_cookie_named_zero() {
    let jar = jar_of_paths(&[("0", "bar.com", "/boo"), ("other", "bar.com", "/boo")]);
    jar.clear(Some(b"bar.com"), Some(b"/boo"), Some(b"0"));
    assert_eq!(names(&jar), ["other"]);
}

#[rstest]
#[case("0")]
#[case("")]
fn test_clears_falsy_path_as_provided(#[case] path: &str) {
    let jar = jar_of_paths(&[
        ("target", "bar.com", path),
        ("other-path", "bar.com", "/boo"),
        ("other-domain", "baz.com", path),
    ]);
    jar.clear(Some(b"bar.com"), Some(path.as_bytes()), None);
    assert_eq!(names(&jar), ["other-path", "other-domain"]);
}

#[test]
fn test_clear_with_numeric_string_path_keeps_distinct_path_cookie() {
    let jar = jar_of_paths(&[
        ("zero-exponent-path", "bar.com", "0e0"),
        ("zero-path", "bar.com", "0"),
    ]);
    jar.clear(Some(b"bar.com"), Some(b"0"), None);
    assert_eq!(names(&jar), ["zero-exponent-path"]);
}

#[rstest]
#[case(None, None)]
#[case(Some("/"), None)]
#[case(Some("/"), Some("domain-cookie"))]
fn test_clearing_domain_does_not_remove_cookie_without_domain(
    #[case] path: Option<&str>,
    #[case] name: Option<&str>,
) {
    let jar = CookieJar::default();
    store(
        &jar,
        &[("Name", "domainless-cookie"), ("Value", "value")],
        [],
    );
    store(
        &jar,
        &[
            ("Name", "domain-cookie"),
            ("Value", "value"),
            ("Domain", "example.com"),
            ("Path", "/"),
        ],
        [],
    );
    jar.clear(
        Some(b"example.com"),
        path.map(str::as_bytes),
        name.map(str::as_bytes),
    );
    assert_eq!(jar.count(), 1);
    let cookie = named(&jar, "domainless-cookie").unwrap();
    assert!(cookie.get_domain().is_none());
}

/// An invalid cookie does not clear a jar with the cookie `session`.
#[track_caller]
fn assert_does_not_clear(cookie: &[(&str, &str)]) {
    let jar = CookieJar::default();
    store(
        &jar,
        &[
            ("Name", "session"),
            ("Value", "value"),
            ("Domain", "example.com"),
        ],
        [],
    );
    assert!(!store(&jar, cookie, []));
    assert_eq!(jar.count(), 1);
}

#[test]
fn test_invalid_cookie_without_domain_does_not_clear_jar() {
    assert_does_not_clear(&[("Name", "session")]);
}

#[test]
fn test_invalid_cookie_with_empty_domain_does_not_clear_jar() {
    assert_does_not_clear(&[("Name", "session"), ("Domain", "")]);
}

#[rstest]
#[case(&[])]
#[case(&[("Name", "foo")])]
#[case(&[("Name", "foo"), ("Domain", "foo.com")])]
fn test_does_not_add_incomplete_cookies(#[case] cookie: &[(&str, &str)]) {
    assert!(!store(&CookieJar::default(), cookie, []));
}

#[rstest]
#[case(Value::from(""))]
#[case(Value::Null)]
fn test_does_not_add_empty_cookies(#[case] name: Value) {
    let cookie = [("Domain", "foo.com"), ("Value", "0")];
    assert!(!store(&CookieJar::default(), &cookie, [("Name", name)]));
}

#[rstest]
#[case("0", "0")]
#[case("foo", "0")]
#[case("foo", "0.0")]
#[case("foo", "0")]
fn test_does_add_valid_cookies(#[case] name: &str, #[case] value: &str) {
    let cookie = [("Name", name), ("Domain", "foo.com"), ("Value", value)];
    assert!(store(&CookieJar::default(), &cookie, []));
}

#[test]
fn test_accepts_cookie_without_domain() {
    let jar = CookieJar::new(true, &[]).unwrap();
    assert!(store(&jar, &[("Name", "test"), ("Value", "value")], []));
    assert_eq!(column(&jar, "Domain"), [Value::Null]);
}

#[test]
fn test_does_not_send_cookie_without_domain_to_requests() {
    let jar = CookieJar::default();
    store(&jar, &[("Name", "test"), ("Value", "value")], []);
    assert_eq!(header(&jar, EXAMPLE), "");
}

/// The cookie of the two tests of cookies that overwrite others.
fn overwritten(expires: Value) -> PhpArray {
    attributes(
        &[
            ("Name", "foo"),
            ("Value", "bar"),
            ("Domain", ".example.com"),
            ("Path", "/"),
        ],
        [
            ("Max-Age", Value::Int(86400)),
            ("Secure", TRUE),
            ("Discard", TRUE),
            ("Expires", expires),
        ],
    )
}

/// Stores the cookie, the only one the jar then has.
#[track_caller]
fn store_only(jar: &CookieJar, data: &PhpArray) -> SetCookie {
    let cookie = cookie_ref(SetCookie::new(data).unwrap());
    assert!(jar.set_cookie(&cookie).unwrap());
    assert_eq!(jar.count(), 1);
    cookies(jar).remove(0)
}

#[test]
fn test_overwrites_cookies_that_are_older_or_discardable() {
    let jar = CookieJar::default();
    let t = clock::time() + 1000;
    let mut data = overwritten(Value::Int(t));
    store_only(&jar, &data);
    data.insert("Discard", Value::Bool(false));
    assert!(!store_only(&jar, &data).get_discard());
    // The same cookie is not duplicated.
    let cookie = cookie_ref(SetCookie::new(&data).unwrap());
    jar.set_cookie(&cookie).unwrap();
    assert_eq!(jar.count(), 1);
    data.insert("Expires", in_seconds(2000));
    data.insert("Max-Age", Value::Int(86401));
    assert_ne!(store_only(&jar, &data).get_expires(), Some(t));
}

#[test]
fn test_overwrites_cookies_that_have_changed() {
    let jar = CookieJar::default();
    let mut data = overwritten(in_seconds(1000));
    store_only(&jar, &data);
    data.insert("Value", Value::from("boo"));
    store_only(&jar, &data);
    data.insert("Value", Value::from("zoo"));
    data.insert("Secure", Value::Bool(false));
    let value = store_only(&jar, &data).get_value().unwrap();
    assert_eq!(value.as_bytes(), b"zoo");
}

#[rstest]
#[case::earlier_expiry(
    "sid=abc; Expires=Tue, 21 Oct 2036 07:28:00 GMT; Path=/",
    "Expires",
    Value::Int(2_108_186_880)
)]
#[case::session_cookie("sid=abc; Path=/", "Expires", Value::Null)]
#[case::discard(
    "sid=abc; Expires=Wed, 21 Oct 2037 07:28:00 GMT; Path=/; Discard",
    "Discard",
    TRUE
)]
#[case::secure(
    "sid=abc; Expires=Wed, 21 Oct 2037 07:28:00 GMT; Path=/; Secure",
    "Secure",
    TRUE
)]
#[case::http_only(
    "sid=abc; Expires=Wed, 21 Oct 2037 07:28:00 GMT; Path=/; HttpOnly",
    "HttpOnly",
    TRUE
)]
fn test_replaces_cookie_when_attribute_changes(
    #[case] header: &str,
    #[case] attribute: &str,
    #[case] expected: Value,
) {
    let jar = CookieJar::default();
    let stored = "sid=abc; Expires=Wed, 21 Oct 2037 07:28:00 GMT; Path=/";
    extract(&jar, EXAMPLE, &[stored]);
    extract(&jar, EXAMPLE, &[header]);
    assert_eq!(column(&jar, attribute), [expected]);
}

/// A jar of three cookies, `a=1; b=1; c=1`.
fn jar_of_three() -> CookieJar {
    let jar = CookieJar::default();
    extract(
        &jar,
        EXAMPLE,
        &["a=1; Path=/", "b=1; Path=/", "c=1; Path=/"],
    );
    assert_eq!(header(&jar, EXAMPLE), "a=1; b=1; c=1");
    jar
}

#[test]
fn test_replacement_keeps_cookie_position() {
    let jar = jar_of_three();
    extract(&jar, EXAMPLE, &["b=2; Path=/"]);
    assert_eq!(header(&jar, EXAMPLE), "a=1; b=2; c=1");
}

#[test]
fn test_replacement_of_expired_cookie_does_not_keep_position() {
    let jar = jar_of_three();
    let cookie = jar.get_cookie_by_name(b"b").unwrap();
    cookie.lock().unwrap().set_expires(&Value::Int(1)).unwrap();
    extract(&jar, EXAMPLE, &["b=2; Path=/"]);
    assert_eq!(jar.count(), 3);
    assert_eq!(header(&jar, EXAMPLE), "a=1; c=1; b=2");
}

#[test]
fn test_replacement_removes_stored_cookie_changed_into_duplicate() {
    let jar = CookieJar::default();
    extract(
        &jar,
        "https://example.com/app/login",
        &["sid=abc; Path=/app"],
    );
    extract(&jar, EXAMPLE, &["sid=abc; Path=/"]);
    let cookie = jar.get_cookie_by_name(b"sid").unwrap();
    cookie.lock().unwrap().set_path(b"/");
    extract(&jar, EXAMPLE, &["sid=rotated; Path=/"]);
    assert_eq!(jar.count(), 1);
    assert_eq!(header(&jar, EXAMPLE), "sid=rotated");
}

/// A jar of the cookies `0` and `00`.
fn jar_of_numeric_names() -> CookieJar {
    let jar = CookieJar::default();
    for (name, value) in [("0", "zero"), ("00", "double-zero")] {
        store(
            &jar,
            &[("Name", name), ("Value", value), ("Domain", "example.com")],
            [("Path", Value::from("/"))],
        );
    }
    jar
}

#[test]
fn test_distinct_numeric_string_cookie_names_coexist() {
    let jar = jar_of_numeric_names();
    assert_eq!(jar.count(), 2);
    assert_eq!(value_of(&jar, "0"), "zero");
    assert_eq!(value_of(&jar, "00"), "double-zero");
}

#[test]
fn test_deleting_numeric_cookie_does_not_remove_distinct_numeric_name() {
    let jar = jar_of_numeric_names();
    let deletion = [("Name", "00"), ("Domain", "example.com"), ("Path", "/")];
    assert!(!store(&jar, &deletion, [("Value", Value::Null)]));
    assert_eq!(jar.count(), 1);
    assert_eq!(value_of(&jar, "0"), "zero");
    assert!(named(&jar, "00").is_none());
}

#[test]
fn test_null_value_cookie_still_deletes_matching_cookie() {
    let jar = CookieJar::default();
    let cookie = [("Name", "sid"), ("Domain", "example.com"), ("Path", "/")];
    store(&jar, &cookie, [("Value", Value::from("abc"))]);
    assert!(!store(&jar, &cookie, [("Value", Value::Null)]));
    assert_eq!(jar.count(), 0);
}

#[test]
fn test_adds_cookies_from_response_with_request() {
    let jar = CookieJar::default();
    extract(
        &jar,
        "http://www.example.com",
        &[
            "fpc=d=.Hm.yh4.1XmJWjJfs4orLQzKzPImxklQoxXSHOZATHUSEFciRueW_7704iYUtsXNEXq0M92Px2glMdWypmJ7HIQl6XIUvrZimWjQ3vIdeuRbI.FNQMAfcxu_XN1zSx7l.AcPdKL6guHc2V7hIQFhnjRW0rxm2oHY1P4bGQxFNz7f.tHm12ZD3DbdMDiDy7TBXsuP4DM-&v=2; expires=Wed, 21-Oct-2037 07:28:00 GMT;",
        ],
    );
    assert_eq!(jar.count(), 1);
    assert_host_only(&jar, "fpc", "www.example.com");
}

/// The cookie with this name is a host-only one of the domain.
#[track_caller]
fn assert_host_only(jar: &CookieJar, name: &str, domain: &str) {
    let cookie = named(jar, name).unwrap();
    let actual = cookie.get_domain().unwrap();
    assert_eq!(actual.as_bytes(), domain.as_bytes());
    assert!(cookie.get_host_only());
}

#[test]
fn test_limits_response_cookie_admissions_to_fifty_accepted_fields() {
    let jar = CookieJar::default();
    store(
        &jar,
        &[
            ("Name", "existing"),
            ("Value", "value"),
            ("Domain", "example.com"),
            ("Path", "/"),
        ],
        [("HostOnly", TRUE)],
    );
    let oversized = format!("oversized={}", "x".repeat(8190));
    let accepted: Vec<String> = (0..50).map(|i| format!("c{i}=value; Path=/")).collect();
    let mut headers = vec![
        "invalid",
        "unrelated=value; Domain=other.example; Path=/",
        "deleted=value; Max-Age=0; Path=/",
        &oversized,
        "existing=value; Path=/",
    ];
    headers.extend(accepted.iter().map(String::as_str));
    headers.push("ignored=value; Path=/");
    extract(&jar, EXAMPLE, &headers);
    assert_eq!(jar.count(), 51);
    assert!(named(&jar, "c49").is_some());
    assert!(named(&jar, "ignored").is_none());
}

#[test]
fn test_limits_set_cookie_field_length() {
    let jar = CookieJar::default();
    let a = format!("a={}", "x".repeat(8188));
    let b = format!("b={}", "x".repeat(8189));
    extract(&jar, EXAMPLE, &[&a, &b]);
    assert_eq!(jar.count(), 1);
    assert_eq!(value_of(&jar, "a").len(), 8188);
    assert!(named(&jar, "b").is_none());
}

/// Stores `value` under this name, for `example.com`.
fn store_for_example<const N: usize>(jar: &CookieJar, name: &str, others: [(&str, Value); N]) {
    let cookie = [
        ("Name", name),
        ("Value", "value"),
        ("Domain", "example.com"),
    ];
    store(jar, &cookie, others);
}

#[test]
fn test_limits_generated_cookie_header_to_one_hundred_and_fifty_cookies() {
    let jar = CookieJar::default();
    for i in 0..=150 {
        store_for_example(&jar, &format!("c{i}"), []);
    }
    let header = header(&jar, EXAMPLE);
    let values: Vec<&str> = header.split("; ").collect();
    assert_eq!(values.len(), 150);
    assert_eq!(values[0], "c0=value");
    assert_eq!(values[149], "c149=value");
    assert!(!values.contains(&"c150=value"));
}

#[test]
fn test_applies_output_limits_before_sorting_by_path() {
    let jar = CookieJar::default();
    store_for_example(&jar, "root", []);
    for i in 0..150 {
        store_for_example(&jar, &format!("c{i}"), [("Path", Value::from("/app"))]);
    }
    let header = header(&jar, "https://example.com/app/check");
    let values: Vec<&str> = header.split("; ").collect();
    assert_eq!(values.len(), 150);
    assert_eq!(values[0], "c0=value");
    assert_eq!(values[149], "root=value");
    assert!(!values.contains(&"c149=value"));
}

#[test]
fn test_limits_generated_cookie_header_length_and_stops_at_first_overflow() {
    let long = || Value::from("x".repeat(8180).as_str());
    let exact = CookieJar::default();
    store_for_example(&exact, "a", [("Value", long())]);
    assert_eq!(8 + header(&exact, EXAMPLE).len(), 8190);
    let jar = CookieJar::default();
    store_for_example(&jar, "a", [("Value", Value::from("x"))]);
    store_for_example(&jar, "b", [("Value", long())]);
    store_for_example(&jar, "later", []);
    assert_eq!(header(&jar, EXAMPLE), "a=x");
}

#[test]
fn test_filters_cookies_before_applying_output_limits() {
    let jar = CookieJar::default();
    for i in 0..147 {
        let other = [("Domain", Value::from("other.example"))];
        store_for_example(&jar, &format!("other{i}"), other);
    }
    store_for_example(&jar, "path", [("Path", Value::from("/other"))]);
    store_for_example(&jar, "secure", [("Secure", TRUE)]);
    store_for_example(&jar, "expired", [("Expires", in_seconds(-1))]);
    store_for_example(&jar, "matching", []);
    assert_eq!(header(&jar, "http://example.com/path"), "matching=value");
}

#[test]
fn test_extracts_cookie_without_domain_as_host_only() {
    let jar = CookieJar::default();
    extract(&jar, EXAMPLE, &["sid=abc; Path=/"]);
    assert_host_only(&jar, "sid", "example.com");
}

#[rstest]
#[case::http("http://example.com/", false, 0)]
#[case::strict_http("http://example.com/", true, 0)]
#[case::https(EXAMPLE, false, 1)]
fn test_accepts_secure_cookies_only_from_secure_responses(
    #[case] url: &str,
    #[case] strict: bool,
    #[case] expected_count: usize,
) {
    let jar = CookieJar::new(strict, &[]).unwrap();
    extract(&jar, url, &["sid=abc; Secure; Path=/"]);
    assert_eq!(jar.count(), expected_count);
    assert_eq!(column(&jar, "Secure"), vec![TRUE; expected_count]);
}

#[rstest]
#[case::secure_prefix("__Secure-SID=value; Secure", false, Some("__Secure-SID"), None)]
#[case::mixed_case_secure_prefix("__SeCuRe-SID=value; Secure", false, Some("__SeCuRe-SID"), None)]
#[case::host_prefix(
    "__Host-SID=value; Secure; Path=/",
    false,
    Some("__Host-SID"),
    Some(true)
)]
#[case::mixed_case_host_prefix(
    "__HoSt-SID=value; Secure; Path=/",
    false,
    Some("__HoSt-SID"),
    Some(true)
)]
#[case::host_prefix_with_an_empty_domain(
    "__Host-SID=value; Secure; Domain=; Path=/",
    false,
    Some("__Host-SID"),
    Some(true)
)]
#[case::host_prefix_with_an_empty_path(
    "__Host-SID=value; Secure; Path=",
    false,
    Some("__Host-SID"),
    Some(true)
)]
#[case::near_miss_name("x__Host-SID=value", false, Some("x__Host-SID"), None)]
#[case::secure_prefix_without_secure("__Secure-SID=value", false, None, None)]
#[case::mixed_case_secure_prefix_without_secure_in_a_strict_jar(
    "__SeCuRe-SID=value",
    true,
    None,
    None
)]
#[case::host_prefix_without_secure("__Host-SID=value; Path=/", false, None, None)]
#[case::host_prefix_without_path("__Host-SID=value; Secure", false, None, None)]
#[case::host_prefix_with_a_bare_path("__Host-SID=value; Secure; Path", false, None, None)]
#[case::host_prefix_with_a_non_root_path(
    "__Host-SID=value; Secure; Path=/account",
    false,
    None,
    None
)]
#[case::host_prefix_with_a_domain(
    "__Host-SID=value; Secure; Domain=example.com; Path=/",
    false,
    None,
    None
)]
fn test_enforces_cookie_name_prefixes(
    #[case] header: &str,
    #[case] strict: bool,
    #[case] expected_name: Option<&str>,
    #[case] expected_host_only: Option<bool>,
) {
    let jar = CookieJar::new(strict, &[]).unwrap();
    extract(&jar, EXAMPLE, &[header]);
    let expected: Vec<&str> = expected_name.into_iter().collect();
    assert_eq!(names(&jar), expected);
    if let Some(host_only) = expected_host_only {
        assert_eq!(column(&jar, "HostOnly"), [Value::Bool(host_only)]);
    }
}

#[test]
fn test_invalid_prefixed_expiry_cookie_does_not_delete_valid_cookie() {
    let jar = CookieJar::default();
    extract(&jar, EXAMPLE, &["__Host-SID=secure; Secure; Path=/"]);
    extract(&jar, EXAMPLE, &["__Host-SID=deleted; Path=/; Max-Age=0"]);
    assert_eq!(jar.count(), 1);
    assert_eq!(value_of(&jar, "__Host-SID"), "secure");
}

#[rstest]
#[case::exact_insecure_replacement(
    ("example.com", "/"),
    "http://example.com/",
    "sid=insecure; Domain=example.com; Path=/",
    &["secure"]
)]
#[case::overlapping_insecure_deletion(
    ("example.com", "/login"),
    "http://example.com/login/en",
    "sid=deleted; Domain=example.com; Path=/login/en; Max-Age=0",
    &["secure"]
)]
#[case::stored_parent_domain_and_new_child_host(
    ("example.com", "/"),
    "http://child.example.com/",
    "sid=insecure; Path=/",
    &["secure"]
)]
#[case::stored_child_host_and_new_parent_domain(
    ("child.example.com", "/"),
    "http://child.example.com/",
    "sid=insecure; Domain=example.com; Path=/",
    &["secure"]
)]
#[case::new_parent_path(
    ("example.com", "/login"),
    "http://example.com/",
    "sid=insecure; Domain=example.com; Path=/",
    &["secure", "insecure"]
)]
#[case::new_sibling_path(
    ("example.com", "/login"),
    "http://example.com/foo",
    "sid=insecure; Domain=example.com; Path=/foo",
    &["secure", "insecure"]
)]
#[case::secure_response_replacement(
    ("example.com", "/"),
    EXAMPLE,
    "sid=replacement; Domain=example.com; Path=/",
    &["replacement"]
)]
#[case::expired_secure_cookie(
    ("expired", "/"),
    "http://example.com/",
    "sid=replacement; Domain=example.com; Path=/",
    &["replacement"]
)]
fn test_protects_secure_cookies_from_insecure_overlays(
    #[case] (stored, path): (&str, &str),
    #[case] url: &str,
    #[case] header: &str,
    #[case] expected_values: &[&str],
) {
    let expired = stored == "expired";
    let domain = if expired { "example.com" } else { stored };
    let value = if expired { "expired" } else { "secure" };
    let mut cookie = strings(&[
        ("Name", "sid"),
        ("Value", value),
        ("Domain", domain),
        ("Path", path),
    ]);
    cookie.insert("Secure", TRUE);
    if expired {
        cookie.insert("Expires", Value::Int(1));
    }
    if domain == "child.example.com" {
        cookie.insert("HostOnly", TRUE);
    }
    let jar = jar_of_arrays(&[cookie]);
    extract(&jar, url, &[header]);
    let expected: Vec<Value> = expected_values.iter().map(|v| Value::from(*v)).collect();
    assert_eq!(column(&jar, "Value"), expected);
}

#[test]
fn test_extracts_cookie_with_huge_max_age() {
    let jar = CookieJar::default();
    let header = format!("sid=abc; Max-Age={}; Path=/", i64::MAX);
    extract(&jar, EXAMPLE, &[&header]);
    assert_eq!(named(&jar, "sid").unwrap().get_expires(), Some(i64::MAX));
}

#[rstest]
#[case(0)]
#[case(-1)]
fn test_does_not_store_expired_max_age_cookie_from_response(#[case] max_age: i64) {
    let jar = CookieJar::default();
    let header = format!("sid=abc; Max-Age={max_age}; Path=/");
    extract(&jar, EXAMPLE, &[&header]);
    assert_eq!(jar.count(), 0);
}

#[rstest]
#[case(0)]
#[case(-1)]
fn test_expired_max_age_cookie_from_response_removes_existing_cookie(#[case] max_age: i64) {
    let jar = CookieJar::default();
    extract(&jar, EXAMPLE, &["sid=abc; Path=/"]);
    assert_eq!(jar.count(), 1);
    let header = format!("sid=abc; Max-Age={max_age}; Path=/");
    extract(&jar, EXAMPLE, &[&header]);
    assert_eq!(jar.count(), 0);
}

#[test]
fn test_max_age_zero_cookie_from_response_overrides_future_expires() {
    let jar = CookieJar::default();
    let header = "sid=abc; Expires=Wed, 21 Oct 2037 07:28:00 GMT; Max-Age=0; Path=/";
    extract(&jar, EXAMPLE, &[header]);
    assert_eq!(jar.count(), 0);
}

#[test]
fn test_max_age_zero_set_after_construction_removes_existing_cookie() {
    let cookie = set_cookie(
        &[
            ("Name", "sid"),
            ("Value", "abc"),
            ("Domain", "example.com"),
            ("Path", "/"),
        ],
        [("Expires", Value::Int(2_139_722_880))],
    );
    let jar = jar_of(slice::from_ref(&cookie));
    let mut deletion = cookie;
    deletion.set_max_age(Some(0));
    assert!(!jar.set_cookie(&cookie_ref(deletion)).unwrap());
    assert_eq!(jar.count(), 0);
}

#[test]
fn test_does_not_store_expired_cookie_from_response() {
    let jar = CookieJar::default();
    let header = "sid=abc; Expires=Thu, 01 Jan 1970 00:00:01 GMT; Path=/";
    extract(&jar, EXAMPLE, &[header]);
    assert_eq!(jar.count(), 0);
}

#[rstest]
#[case::same_value("sid=abc; Expires=Thu, 01 Jan 1970 00:00:01 GMT; Path=/")]
#[case::changed_value("sid=deleted; Expires=Thu, 01 Jan 1970 00:00:01 GMT; Path=/")]
fn test_expired_cookie_from_response_removes_existing_cookie(#[case] expired: &str) {
    let jar = CookieJar::default();
    let stored = "sid=abc; Expires=Wed, 21 Oct 2037 07:28:00 GMT; Path=/";
    extract(&jar, EXAMPLE, &[stored]);
    assert_eq!(jar.count(), 1);
    extract(&jar, EXAMPLE, &[expired]);
    assert_eq!(jar.count(), 0);
    assert_eq!(header(&jar, EXAMPLE), "");
}

#[test]
fn test_constructor_drops_expired_cookies() {
    let cookie = attributes(
        &[
            ("Name", "sid"),
            ("Value", "abc"),
            ("Domain", "example.com"),
            ("Path", "/"),
        ],
        [("Expires", Value::Int(1))],
    );
    assert_eq!(jar_of_arrays(&[cookie]).count(), 0);
}

#[test]
fn test_sends_longer_path_cookies_first() {
    let jar = CookieJar::default();
    extract(&jar, EXAMPLE, &["sid=root; Path=/"]);
    let login = "https://example.com/app/login";
    extract(&jar, login, &["sid=specific; Path=/app"]);
    assert_eq!(
        header(&jar, "https://example.com/app/check"),
        "sid=specific; sid=root"
    );
}

#[test]
fn test_keeps_insertion_order_for_equal_paths() {
    assert_eq!(header(&jar_of_three(), EXAMPLE), "a=1; b=1; c=1");
}

#[test]
fn test_does_not_send_host_only_cookie_to_subdomain() {
    let jar = CookieJar::default();
    extract(&jar, EXAMPLE, &["sid=abc; Path=/"]);
    assert_eq!(header(&jar, EXAMPLE), "sid=abc");
    assert_eq!(header(&jar, "https://foo.example.com/"), "");
}

#[test]
fn test_sends_domain_cookie_to_subdomain() {
    let jar = CookieJar::default();
    extract(&jar, EXAMPLE, &["sid=abc; Domain=example.com; Path=/"]);
    assert_eq!(header(&jar, "https://foo.example.com/"), "sid=abc");
}

#[test]
fn test_extracted_ip_domain_cookie_matches_exact_only() {
    let jar = CookieJar::default();
    let header = "sid=secret; Domain=192.168.0.1; Path=/";
    extract(&jar, "http://192.168.0.1/", &[header]);
    let cookie = named(&jar, "sid").unwrap();
    assert!(!cookie.get_host_only());
    assert!(cookie.matches_domain(b"192.168.0.1"));
    assert!(!cookie.matches_domain(b"evil.192.168.0.1"));
}

#[test]
fn test_ip_domain_cookie_send_path_does_not_leak_to_look_alike_host() {
    let cookie = attributes(
        &[
            ("Name", "sid"),
            ("Value", "secret"),
            ("Domain", "192.168.0.1"),
            ("Path", "/"),
        ],
        [("HostOnly", Value::Bool(false))],
    );
    let jar = jar_of_arrays(&[cookie]);
    assert_eq!(header(&jar, "https://evil.192.168.0.1/"), "");
    assert_eq!(header(&jar, "https://192.168.0.1/"), "sid=secret");
}

#[test]
fn test_bare_numeric_domain_cookie_is_not_leaked_to_look_alike_host() {
    let jar = CookieJar::default();
    extract(&jar, "http://1/", &["sid=x; Domain=1; Path=/"]);
    assert_eq!(jar.count(), 1);
    assert_eq!(header(&jar, "http://evil.1/"), "");
}

#[test]
fn test_percent_escaped_domain_cookie_is_not_leaked_to_look_alike_host() {
    let jar = CookieJar::default();
    let cookie = "sid=secret; Domain=127.0.0.%31; Path=/";
    extract(&jar, "http://127.0.0.%31/", &[cookie]);
    assert_eq!(jar.count(), 1);
    assert_eq!(header(&jar, "http://evil.127.0.0.%31/"), "");
    assert_eq!(header(&jar, "http://127.0.0.%31/"), "sid=secret");
}

#[test]
fn test_empty_domain_attribute_creates_host_only_cookie() {
    let jar = CookieJar::default();
    extract(&jar, EXAMPLE, &["sid=abc; Domain=; Path=/"]);
    assert_host_only(&jar, "sid", "example.com");
}

#[test]
fn test_trailing_dot_domain_attribute_creates_host_only_cookie() {
    let jar = CookieJar::default();
    extract(&jar, EXAMPLE, &["sid=abc; Domain=example.com.; Path=/"]);
    assert_host_only(&jar, "sid", "example.com");
    assert_eq!(header(&jar, EXAMPLE), "sid=abc");
    assert_eq!(header(&jar, "https://www.example.com/"), "");
}

#[rstest]
#[case(".", 0)]
#[case("..", 0)]
#[case("...", 0)]
#[case(" . ", 0)]
#[case("example.com.", 1)]
#[case(".example.com.", 1)]
fn test_trailing_dot_domain_handling_does_not_over_reject(
    #[case] domain: &str,
    #[case] expected_count: usize,
) {
    let jar = CookieJar::default();
    let header = format!("sid=abc; Domain={domain}; Path=/");
    extract(&jar, EXAMPLE, &[&header]);
    assert_eq!(jar.count(), expected_count);
}

#[test]
fn test_mismatched_trailing_dot_domain_attribute_creates_host_only_cookie() {
    let jar = CookieJar::default();
    let cookie = "sid=abc; Domain=other.example.com.; Path=/";
    extract(&jar, EXAMPLE, &[cookie]);
    assert_host_only(&jar, "sid", "example.com");
    assert_eq!(header(&jar, "https://www.example.com/"), "");
}

#[rstest]
#[case(".")]
#[case("..")]
#[case("...")]
#[case(" . ")]
fn test_does_not_store_dot_only_domain_cookies_from_response(#[case] domain: &str) {
    let jar = CookieJar::default();
    let header_value = format!("sid=attacker-controlled; Domain={domain}");
    let response = response(200)
        .with_added_header(b"Set-Cookie", header_value.into())
        .unwrap();
    jar.extract_cookies(&get("https://attacker.example/"), &response)
        .unwrap();
    assert_eq!(jar.count(), 0);
    assert_eq!(header(&jar, "https://victim.com/"), "");
}

#[test]
fn test_does_not_store_repeated_leading_dot_domain_cookie_from_response() {
    let jar = CookieJar::default();
    extract(&jar, EXAMPLE, &["sid=abc; Domain=..example.com; Path=/"]);
    assert_eq!(jar.count(), 0);
}

#[test]
fn test_host_only_and_domain_cookies_with_same_name_can_coexist() {
    let jar = CookieJar::default();
    extract(&jar, EXAMPLE, &["sid=host; Path=/"]);
    extract(&jar, EXAMPLE, &["sid=domain; Domain=example.com; Path=/"]);
    assert_eq!(jar.count(), 2);
    assert_eq!(header(&jar, EXAMPLE), "sid=host; sid=domain");
    assert_eq!(header(&jar, "https://foo.example.com/"), "sid=domain");
}

#[rstest]
#[case::expired_host_only_cookie("sid=deleted; Max-Age=0; Path=/", "sid=domain", "sid=domain")]
#[case::expired_domain_cookie("sid=deleted; Domain=example.com; Max-Age=0; Path=/", "sid=host", "")]
fn test_response_deletion_preserves_the_other_host_only_identity(
    #[case] deletion: &str,
    #[case] same_host: &str,
    #[case] child_host: &str,
) {
    let jar = CookieJar::default();
    extract(
        &jar,
        EXAMPLE,
        &["sid=host; Path=/", "sid=domain; Domain=example.com; Path=/"],
    );
    extract(&jar, EXAMPLE, &[deletion]);
    assert_eq!(jar.count(), 1);
    assert_eq!(header(&jar, EXAMPLE), same_host);
    assert_eq!(header(&jar, "https://www.example.com/"), child_host);
}

#[test]
fn test_clearing_subdomain_does_not_remove_parent_host_only_cookie() {
    let jar = CookieJar::default();
    let cookie = |value| [("Name", "sid"), ("Value", value), ("Domain", "example.com")];
    store(&jar, &cookie("host"), [("HostOnly", TRUE)]);
    store(&jar, &cookie("domain"), []);
    jar.clear(Some(b"foo.example.com"), None, None);
    assert_eq!(jar.count(), 1);
    assert_eq!(header(&jar, EXAMPLE), "sid=host");
}

#[rstest]
#[case("https://example.com", "foo=bar; baz=foobar")]
#[case("http://example.com", "")]
#[case("https://example.com:8912", "foo=bar; baz=foobar")]
#[case("https://foo.example.com", "foo=bar; baz=foobar")]
#[case("http://foo.example.com/test/acme/", "googoo=gaga")]
fn test_returns_cookies_matching_requests(#[case] url: &str, #[case] expected: &str) {
    let jar = CookieJar::default();
    let cookie = |name, value, domain, path| {
        [
            ("Name", name),
            ("Value", value),
            ("Domain", domain),
            ("Path", path),
        ]
    };
    for (name, value) in [("foo", "bar"), ("baz", "foobar")] {
        let secure = [("Max-Age", Value::Int(86400)), ("Secure", TRUE)];
        store(&jar, &cookie(name, value, "example.com", "/"), secure);
    }
    let test = cookie("test", "123", "www.foobar.com", "/path/");
    store(&jar, &test, [("Discard", TRUE)]);
    let muppet = cookie("muppet", "cookie_monster", ".y.example.com", "/acme/");
    store(&jar, &muppet, [("Expires", in_seconds(86400))]);
    let googoo = cookie("googoo", "gaga", ".example.com", "/test/acme/");
    store(&jar, &googoo, [("Max-Age", Value::Int(1500))]);
    assert_eq!(header(&jar, url), expected);
}

#[test]
fn test_throws_exception_with_strict_mode() {
    let jar = CookieJar::new(true, &[]).unwrap();
    let cookie = set_cookie(
        &[("Name", "abc\n"), ("Value", "foo"), ("Domain", "bar")],
        [],
    );
    expect_thrown(
        jar.set_cookie(&cookie_ref(cookie)),
        "RuntimeException",
        r#"Invalid cookie: Cookie name must not contain invalid characters: ASCII Control characters (0-31;127), space, tab and the following characters: ()<>@,;:\"/?={}"#,
    );
}

#[test]
fn test_deletes_cookies_by_name() {
    let jar = jar_of(&sample_cookies());
    let other = [
        ("Name", "other"),
        ("Value", "123"),
        ("Domain", "bar.com"),
        ("Path", "/boo"),
    ];
    store(&jar, &other, [("Expires", in_seconds(1000))]);
    assert_eq!(jar.count(), 4);
    jar.clear(Some(b"bar.com"), Some(b"/boo"), Some(b"other"));
    assert_eq!(jar.count(), 3);
    assert_eq!(names(&jar), ["foo", "test", "you"]);
}

#[test]
fn test_can_convert_to_and_load_from_array() {
    let jar = CookieJar::new(true, &[]).unwrap();
    for cookie in sample_cookies() {
        jar.set_cookie(&cookie_ref(cookie)).unwrap();
    }
    assert_eq!(jar.count(), 3);
    let array = jar.to_array();
    assert_eq!(array.len(), 3);
    let new_jar = jar_of_arrays(&array);
    assert_eq!(new_jar.count(), 3);
    assert_eq!(jar.to_array(), new_jar.to_array());
}

#[test]
fn test_adds_cookies_with_empty_path_from_response() {
    let jar = CookieJar::default();
    let cookie = format!("fpc=foobar; expires={}; path=;", future_expiration_date());
    extract(&jar, "http://www.example.com", &[&cookie]);
    assert_ne!(header(&jar, "http://www.example.com/foo"), "");
    assert_eq!(header(&jar, "http://foo.www.example.com/foo"), "");
}

#[rstest]
#[case("", "/")]
#[case("/", "/")]
#[case("/foo", "/")]
#[case("/foo/bar", "/foo")]
#[case("/foo/bar/", "/foo/bar")]
fn test_cookie_path_with_empty_set_cookie_path(#[case] uri_path: &str, #[case] cookie_path: &str) {
    let jar = CookieJar::default();
    let date = future_expiration_date();
    extract(
        &jar,
        &format!("https://www.example.com{uri_path}"),
        &[
            &format!("foo=bar; expires={date}; domain=www.example.com; path=;"),
            &format!("bar=foo; expires={date}; domain=www.example.com; path=foobar;"),
        ],
    );
    assert_eq!(
        column(&jar, "Path"),
        [Value::from(cookie_path), Value::from(cookie_path)]
    );
}

#[rstest]
#[case("www.example.com", "www.example.com", true)]
#[case("www.example.com", "www.EXAMPLE.com", true)]
#[case("www.example.com", "www.example.net", false)]
#[case("www.example.com", "ftp.example.com", false)]
#[case("www.example.com", "example.com", true)]
#[case("www.example.com", "EXAMPLE.com", true)]
#[case("fra.de.example.com", "EXAMPLE.com", true)]
#[case("www.EXAMPLE.com", "www.example.com", true)]
#[case("www.EXAMPLE.com", "www.example.COM", true)]
#[case("evil.192.168.0.1", "192.168.0.1", false)]
#[case("evil.1", "1", false)]
#[case("192.168.0.1", "192.168.0.1", true)]
#[case("evil.127.0.0.%31", "127.0.0.%31", false)]
#[case("evil.%30x7f000001", "%30x7f000001", false)]
#[case("sub.0xname", "0xname", true)]
#[case("%65vil.example.com", "example.com", true)]
fn test_ignores_cookies_for_mismatching_domains(
    #[case] request_host: &str,
    #[case] domain_attribute: &str,
    #[case] matches: bool,
) {
    let jar = CookieJar::default();
    let date = future_expiration_date();
    let cookie = format!("foo=bar; expires={date}; domain={domain_attribute}; path=/;");
    extract(&jar, &format!("https://{request_host}/"), &[&cookie]);
    assert_eq!(jar.count(), usize::from(matches));
}

#[test]
fn test_unchanged_cookie_removes_stored_cookies_changed_into_duplicates() {
    let jar = CookieJar::default();
    extract(
        &jar,
        "https://example.com/",
        &[
            "sid=abc; Path=/a",
            "other=1; Path=/",
            "sid=stale; Path=/b",
            "sid=abc; Path=/c",
        ],
    );
    for cookie in jar.cookies() {
        cookie.lock().unwrap().set_path(b"/");
    }

    let sid = jar.get_cookie_by_name(b"sid").unwrap();
    assert!(!jar.set_cookie(&sid).unwrap());

    assert_eq!(jar.count(), 2);
    assert_eq!(header(&jar, EXAMPLE), "sid=abc; other=1");
}
