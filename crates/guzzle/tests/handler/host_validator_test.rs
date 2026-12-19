//! Upstream: guzzlehttp/guzzle tests/Handler/HostValidatorTest.php

use std::sync::Arc;

use guzzle::exception::instance_of;
use guzzle::handler::host_validator::assert_request_host;
use guzzle_psr7::{Request, Uri};
use php_value::{PhpArray, PhpString, Thrown, Value};
use psr_http_message::{MessageInterface, RequestInterface, Uri as PsrUri, UriInterface};
use rstest::rstest;

use crate::support::{
    expect_thrown, get, new_request, same_request, strings, thrown_message, transfer_exception,
};

const REQUEST_EXCEPTION: &str = "GuzzleHttp\\Exception\\RequestException";

/// A `UriInterface` that is no `GuzzleHttp\Psr7\Uri`: what upstream mocks.
#[derive(Clone, Default)]
struct ForeignUri {
    string: PhpString,
    scheme: PhpString,
    host: PhpString,
    port: Option<i64>,
}

impl UriInterface for ForeignUri {
    fn get_scheme(&self) -> PhpString {
        self.scheme.clone()
    }

    fn get_authority(&self) -> PhpString {
        PhpString::default()
    }

    fn get_user_info(&self) -> PhpString {
        PhpString::default()
    }

    fn get_host(&self) -> PhpString {
        self.host.clone()
    }

    fn get_port(&self) -> Option<i64> {
        self.port
    }

    fn get_path(&self) -> PhpString {
        PhpString::default()
    }

    fn get_query(&self) -> PhpString {
        PhpString::default()
    }

    fn get_fragment(&self) -> PhpString {
        PhpString::default()
    }

    fn with_scheme(&self, _: &[u8]) -> Result<PsrUri, Thrown> {
        Ok(Arc::new(self.clone()))
    }

    fn with_user_info(&self, _: &[u8], _: Option<&[u8]>) -> PsrUri {
        Arc::new(self.clone())
    }

    fn with_host(&self, _: &[u8]) -> Result<PsrUri, Thrown> {
        Ok(Arc::new(self.clone()))
    }

    fn with_port(&self, _: Option<i64>) -> Result<PsrUri, Thrown> {
        Ok(Arc::new(self.clone()))
    }

    fn with_path(&self, _: &[u8]) -> Result<PsrUri, Thrown> {
        Ok(Arc::new(self.clone()))
    }

    fn with_query(&self, _: &[u8]) -> Result<PsrUri, Thrown> {
        Ok(Arc::new(self.clone()))
    }

    fn with_fragment(&self, _: &[u8]) -> PsrUri {
        Arc::new(self.clone())
    }

    fn to_php_string(&self) -> PhpString {
        self.string.clone()
    }
}

/// A request whose URI is the foreign one, without a `Host` header.
fn foreign_request(uri: ForeignUri) -> Request {
    let uri: PsrUri = Arc::new(uri);
    let host = strings(&[("Host", "placeholder.test")]);
    Request::new(b"GET", uri, &host, None, b"1.1")
        .unwrap()
        .without_header(b"Host")
}

fn foreign_uri_request(string: &[u8], scheme: &str, host: &str, port: Option<i64>) -> Request {
    foreign_request(ForeignUri {
        string: PhpString::from(string),
        scheme: PhpString::from(scheme),
        host: PhpString::from(host),
        port,
    })
}

fn foreign_host_request(host: &str) -> Request {
    foreign_request(ForeignUri {
        host: PhpString::from(host),
        ..ForeignUri::default()
    })
}

/// `new Request('GET', (new Uri('http://placeholder.test/'))->withHost($host))`.
fn request_to_host(host: &[u8]) -> Request {
    let uri = Uri::new(b"http://placeholder.test/")
        .unwrap()
        .with_host(host)
        .unwrap();
    Request::new(b"GET", uri, &PhpArray::new(), None, b"1.1").unwrap()
}

#[track_caller]
fn assert_rejected(request: &Request, message: &str) {
    expect_thrown(assert_request_host(request), REQUEST_EXCEPTION, message);
}

#[rstest]
#[case::soft_hyphen("e\u{AD}vil.test")]
#[case::zero_width_space("e\u{200B}vil.test")]
#[case::word_joiner("e\u{2060}vil.test")]
#[case::byte_order_mark("e\u{FEFF}vil.test")]
#[case::mongolian_vowel_separator("e\u{180E}vil.test")]
#[case::combining_grapheme_joiner("e\u{34F}vil.test")]
#[case::hangul_choseong_filler("e\u{115F}vil.test")]
#[case::hangul_filler("e\u{3164}vil.test")]
#[case::fullwidth_letter("\u{FF45}vil.test")]
#[case::ideographic_full_stop("evil\u{3002}test")]
#[case::fullwidth_numeric_loopback(
    "\u{FF11}\u{FF12}\u{FF17}\u{3002}\u{FF10}\u{3002}\u{FF10}\u{3002}\u{FF11}"
)]
#[case::zero_width_space_in_numeric_host("127.0.0.\u{200B}1")]
#[case::u_label("münchen.example")]
#[case::kelvin_sign("\u{212A}elvin.test")]
#[case::sharp_s("straße.test")]
#[case::mixed_raw_and_encoded(b"e\xE2%80%8Bvil.test")]
#[case::raw_over_long_utf_8(b"e\xC0\xAEvil.test")]
fn test_rejects_a_non_printable_ascii_uri_host(#[case] host: impl AsRef<[u8]>) {
    assert_rejected(
        &request_to_host(host.as_ref()),
        "must contain only printable ASCII characters",
    );
}

#[rstest]
#[case::soft_hyphen("e\u{AD}vil.test")]
#[case::zero_width_space("e\u{200B}vil.test")]
#[case::word_joiner("e\u{2060}vil.test")]
#[case::byte_order_mark("e\u{FEFF}vil.test")]
#[case::mongolian_vowel_separator("e\u{180E}vil.test")]
#[case::combining_grapheme_joiner("e\u{34F}vil.test")]
#[case::hangul_choseong_filler("e\u{115F}vil.test")]
#[case::hangul_filler("e\u{3164}vil.test")]
#[case::fullwidth_letter("\u{FF45}vil.test")]
#[case::ideographic_full_stop("evil\u{3002}test")]
#[case::fullwidth_numeric_loopback(
    "\u{FF11}\u{FF12}\u{FF17}\u{3002}\u{FF10}\u{3002}\u{FF10}\u{3002}\u{FF11}"
)]
#[case::zero_width_space_in_numeric_host("127.0.0.\u{200B}1")]
#[case::u_label("münchen.example")]
#[case::kelvin_sign("\u{212A}elvin.test")]
#[case::sharp_s("straße.test")]
#[case::mixed_raw_and_encoded(b"e\xE2%80%8Bvil.test")]
#[case::raw_over_long_utf_8(b"e\xC0\xAEvil.test")]
#[case::space("evil test")]
fn test_rejects_a_non_printable_ascii_host_header(#[case] host: impl AsRef<[u8]>) {
    let mut headers = PhpArray::new();
    headers.insert("Host", Value::String(PhpString::from(host.as_ref())));
    let request = Request::new(b"GET", "http://example.com/", &headers, None, b"1.1").unwrap();
    assert_rejected(&request, "The request Host header");
}

#[rstest]
#[case::encoded_soft_hyphen("e%C2%ADvil.test")]
#[case::encoded_zero_width_space("e%E2%80%8Bvil.test")]
#[case::encoded_word_joiner("e%E2%81%A0vil.test")]
#[case::encoded_byte_order_mark("e%EF%BB%BFvil.test")]
#[case::encoded_ascii_letter("%65vil.test")]
#[case::encoded_dots("127%2e0%2e0%2e1")]
#[case::encoded_final_octet("127.0.0.%31")]
#[case::fully_encoded_loopback("%31%32%37.0.0.1")]
#[case::encoded_zero_width_space_in_numeric_host("127.0.0.%E2%80%8B1")]
#[case::over_long_utf_8("e%C0%AEvil.test")]
#[case::uppercase_hex("127%2E0%2E0%2E1")]
fn test_rejects_a_percent_encoded_uri_host(#[case] host: &str) {
    assert_rejected(
        &request_to_host(host.as_bytes()),
        "must not contain a percent escape",
    );
}

#[rstest]
#[case::trailing_percent("evil.test%", "must not contain a percent escape")]
#[case::invalid_hex("ex%zzvil.test", "must not contain a percent escape")]
#[case::zone_identifier("[::1%25en0]", "must not contain a percent escape")]
#[case::double_encoded("%2565vil.test", "must not contain a percent escape")]
#[case::userinfo("blocked.example.com@127.0.0.1", "must be a valid RFC 3986 host")]
#[case::path("evil.test/x", "must be a valid RFC 3986 host")]
#[case::query("evil.test?x", "must be a valid RFC 3986 host")]
#[case::fragment("evil.test#x", "must be a valid RFC 3986 host")]
#[case::backslash("evil.test\\x", "must be a valid RFC 3986 host")]
#[case::bare_colon("evil.test:8080", "must be a valid RFC 3986 host")]
#[case::unclosed_bracket("[::1", "must be a valid RFC 3986 host")]
#[case::bracketed_name("[evil.test]", "must be a valid RFC 3986 host")]
#[case::bracketed_non_address("[not:an:ip]", "must be a valid RFC 3986 host")]
#[case::uppercase_hexadecimal_root_dot(
    "0X7F000001.",
    "must not be written as one to four decimal, octal or hexadecimal parts"
)]
fn test_rejects_a_foreign_uri_host(#[case] host: &str, #[case] expected: &str) {
    assert_rejected(&foreign_host_request(host), expected);
}

#[rstest]
#[case::host("http://evil.test/", "http", "good.test", None)]
#[case::host_that_continues("http://good.test.80/", "http", "good.test", None)]
#[case::host_after_a_slash_in_the_userinfo(
    "http://evil.test/x@good.test/",
    "http",
    "good.test",
    None
)]
#[case::host_after_a_question_mark_in_the_userinfo(
    "http://evil.test?x@good.test/",
    "http",
    "good.test",
    None
)]
#[case::host_after_a_hash_in_the_userinfo(
    "http://evil.test#x@good.test/",
    "http",
    "good.test",
    None
)]
#[case::host_after_an_at_sign_in_the_userinfo(
    "http://x@evil.test:8080@good.test/",
    "http",
    "good.test",
    None
)]
#[case::port("http://good.test:8080/", "http", "good.test", None)]
#[case::port_that_is_omitted("http://good.test/", "http", "good.test", 8080)]
#[case::port_that_is_not_a_number("http://good.test:80x/", "http", "good.test", None)]
#[case::scheme("http://good.test/", "https", "good.test", None)]
#[case::scheme_case("HTTPS://good.test/", "https", "good.test", None)]
#[case::no_authority("/path", "http", "good.test", None)]
fn test_rejects_a_foreign_uri_whose_string_form_names_another_origin(
    #[case] string: &str,
    #[case] scheme: &str,
    #[case] host: &str,
    #[case] port: impl Into<Option<i64>>,
) {
    assert_rejected(
        &foreign_uri_request(string.as_bytes(), scheme, host, port.into()),
        "must have a string form with the scheme, host and port that its components report",
    );
}

#[rstest]
#[case::crlf("http://example.com/a\r\nX-Injected: value")]
#[case::trailing_line_feed("http://example.com/a\n")]
#[case::tab("http://example.com/a\tb")]
#[case::nul("http://example.com/a\0b")]
#[case::delete("http://example.com/a\u{7F}b")]
fn test_rejects_a_foreign_uri_whose_string_form_has_control_characters(#[case] string: &str) {
    assert_rejected(
        &foreign_uri_request(string.as_bytes(), "http", "example.com", None),
        "must have a string form free of control characters",
    );
}

#[rstest]
#[case::loopback("127.0.0.1.")]
#[case::private("10.0.0.1.")]
#[case::any("0.0.0.0.")]
#[case::broadcast("255.255.255.255.")]
#[case::shortened("127.1.")]
#[case::single_part("0.")]
#[case::integer("2130706433.")]
#[case::hexadecimal("0x7f000001.")]
#[case::octal("0177.0.0.1.")]
#[case::mixed_base("0x7f.1.")]
#[case::zero_padded("127.000.000.001.")]
#[case::zero_padded_octet("127.0.0.01.")]
#[case::two_root_dots("127.0.0.1..")]
#[case::out_of_range("127.0.0.256.")]
#[case::overflowing_part("0x100000000.")]
fn test_rejects_a_numeric_ipv4_uri_host_with_a_trailing_root_dot(#[case] host: &str) {
    assert_rejected(
        &request_to_host(host.as_bytes()),
        "must not be written as one to four decimal, octal or hexadecimal parts",
    );
}

#[rstest]
#[case::dns_name("example.com")]
#[case::subdomain("a.b.example.com")]
#[case::single_label("localhost")]
#[case::underscore("my_svc")]
#[case::underscore_label("_dmarc.example.com")]
#[case::leading_hyphen_label("-lead.example.test")]
#[case::trailing_root_dot("example.test.")]
#[case::a_label("xn--d1acpjx3f.xn--p1ai")]
#[case::invalid_punycode_a_label("xn--0.test")]
#[case::sub_delims("foo!bar.test")]
#[case::tilde("foo~bar.test")]
#[case::ipv4("127.0.0.1")]
#[case::ipv6("[::1]")]
#[case::noncanonical_ipv6("[0:0:0:0:0:0:0:1]")]
#[case::uppercase("EXAMPLE.COM")]
#[case::shortened_numeric("127.1")]
#[case::integer_numeric("2130706433")]
#[case::octal_numeric("0177.0.0.1")]
#[case::hexadecimal_numeric("0x7f000001")]
#[case::zero_padded_numeric("127.000.000.001")]
#[case::out_of_range_numeric("127.0.0.256")]
#[case::root_dot_on_a_name_whose_last_label_is_numeric("host.123.")]
#[case::root_dot_on_five_numeric_groups("1.2.3.4.5.")]
#[case::root_dot_on_a_malformed_octal("09.")]
#[case::root_dot_on_an_empty_part("127..1.")]
fn test_accepts_a_transport_safe_uri_host(#[case] host: &str) {
    assert_host_accepted(host);
}

#[rstest]
#[case::numeric_label("host.123")]
#[case::five_groups("1.2.3.4.5")]
#[case::hex_label("foo.0x1")]
fn test_accepts_a_host_whose_rightmost_label_is_numeric(#[case] host: &str) {
    assert_host_accepted(host);
}

#[track_caller]
fn assert_host_accepted(host: &str) {
    let uri = Uri::new(b"http://placeholder.test/")
        .unwrap()
        .with_host(host.as_bytes())
        .unwrap();
    let request = Request::new(b"GET", uri.clone(), &PhpArray::new(), None, b"1.1").unwrap();
    assert_request_host(&request).unwrap();
    assert_eq!(request.get_uri().get_host(), uri.get_host());
}

#[rstest]
#[case::default_port("http://example.com/", "http", "example.com", None)]
#[case::default_port_written_in_the_string("http://example.com:80/", "http", "example.com", None)]
#[case::default_port_reported_by_the_component("https://example.com/", "https", "example.com", 443)]
#[case::custom_port("http://example.com:8080/", "http", "example.com", 8080)]
#[case::empty_port("http://example.com:/", "http", "example.com", None)]
#[case::host_case("http://EXAMPLE.com/", "http", "example.COM", None)]
#[case::userinfo("http://user:pass@example.com/", "http", "example.com", None)]
#[case::space_in_userinfo("http://us er:pass@example.com/", "http", "example.com", None)]
#[case::bracket_in_userinfo("http://[svc]:pass@example.com/", "http", "example.com", None)]
#[case::userinfo_and_ipv6("http://user:pass@[::1]/", "http", "[::1]", None)]
#[case::delimiters_after_the_authority(
    "http://example.com/a@b//c?d=//e@f#g@h",
    "http",
    "example.com",
    None
)]
#[case::ipv6("http://[::1]:8080/", "http", "[::1]", 8080)]
#[case::raw_space_and_utf_8_after_the_authority(
    "http://example.com/a b/café",
    "http",
    "example.com",
    None
)]
#[case::bytes_that_are_not_utf_8(
    b"http://us\xE9r@example.com/caf\xE9",
    "http",
    "example.com",
    None
)]
#[case::no_scheme("//example.com/", "", "example.com", None)]
#[case::no_host("/path", "", "", None)]
fn test_accepts_a_foreign_uri_whose_string_form_names_the_same_origin(
    #[case] string: impl AsRef<[u8]>,
    #[case] scheme: &str,
    #[case] host: &str,
    #[case] port: impl Into<Option<i64>>,
) {
    let request = foreign_uri_request(string.as_ref(), scheme, host, port.into());
    assert_request_host(&request).unwrap();
    assert_eq!(
        request.get_uri().to_php_string().as_bytes(),
        string.as_ref()
    );
}

/// A request with these `Host` headers is accepted.
#[track_caller]
fn assert_host_header_accepted(value: &str) {
    let request = new_request("GET", "http://example.com/", &[("Host", value)], None);
    assert_request_host(&request).unwrap();
    assert_eq!(
        request.get_header_line(b"Host").as_bytes(),
        value.as_bytes()
    );
}

#[test]
fn test_accepts_a_percent_encoded_host_header() {
    for value in ["%65vil.test", "[fe80::1%25eth0]"] {
        assert_host_header_accepted(value);
    }
}

#[test]
fn test_accepts_a_host_header_with_a_port() {
    for value in ["example.com:8080", "[::1]:8080"] {
        assert_host_header_accepted(value);
    }
}

#[test]
fn test_accepts_an_explicit_ascii_host_header_that_differs_from_the_uri() {
    assert_host_header_accepted("other.example");
}

#[test]
fn test_accepts_multiple_ascii_host_header_values() {
    let request = new_request("GET", "http://example.com/", &[("Host", "a.example")], None)
        .with_added_header(b"Host", "b.example".into())
        .unwrap();
    assert_request_host(&request).unwrap();
    assert_eq!(request.get_header(b"Host"), ["a.example", "b.example"]);
}

#[test]
fn test_accepts_an_empty_uri_host() {
    let request = get("/relative");
    assert_request_host(&request).unwrap();
    assert_eq!(request.get_uri().get_host().len(), 0);
}

#[test]
fn test_escapes_non_printable_bytes_in_the_message() {
    let e = assert_request_host(&foreign_host_request("evil\x01.test")).unwrap_err();
    assert!(instance_of(&e, REQUEST_EXCEPTION));
    let message = thrown_message(&e);
    assert!(message.contains("evil\\x01.test"), "{message}");
    assert!(!message.contains('\x01'), "{message}");
}

#[test]
fn test_exception_carries_the_request() {
    let request = request_to_host("e\u{200B}vil.test".as_bytes());
    let e = assert_request_host(&request).unwrap_err();
    assert!(instance_of(&e, REQUEST_EXCEPTION));
    assert!(same_request(transfer_exception(&e).get_request(), &request));
    assert!(instance_of(&e, "GuzzleHttp\\Exception\\GuzzleException"));
}
