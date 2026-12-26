//! Upstream: guzzlehttp/guzzle tests/Handler/HeaderProcessorTest.php

use guzzle_promises::exception::Throws;
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Value};
use php2rs_guzzle_guzzle::handler::header_processor::{self, ParsedHeaders};
use rstest::rstest;

use crate::support::{arr, expect_thrown, list, strings};

/// `(string) \PHP_INT_MAX`.
const MAX: &str = "9223372036854775807";
/// `((string) \PHP_INT_MAX).'0'`.
const OVERFLOW: &str = "92233720368547758070";

/// Headers, `name => [values]`.
type Headers<'a> = &'a [(&'a str, &'a [&'a str])];

/// The literal as [`Headers`], which rstest's cases do not coerce to.
const fn headers(headers: Headers<'_>) -> Headers<'_> {
    headers
}

fn php_strings(lines: &[&str]) -> Vec<PhpString> {
    lines.iter().map(|line| PhpString::from(*line)).collect()
}

fn array_of(headers: Headers<'_>) -> PhpArray {
    let mut array = PhpArray::new();
    for (name, values) in headers {
        array.insert(*name, list(values));
    }
    array
}

fn parse(lines: &[&str]) -> Throws<ParsedHeaders> {
    header_processor::parse_headers(&php_strings(lines))
}

#[track_caller]
fn assert_rejected(lines: &[&str], message: &str) {
    expect_thrown(parse(lines), "RuntimeException", message);
}

#[rstest]
#[case::interim_response(&["HTTP/1.1 100 Continue", "Ignored: header"])]
#[case::early_hints(&["HTTP/1.1 103 Early Hints", "Ignored: header"])]
#[case::empty_line(&[""])]
fn test_parses_last_header_block(#[case] lines: &[&str]) {
    let last = ["HTTP/1.1 200 OK", "X-Foo: bar", "X-Foo: baz", "X-Bar: qux"];
    let parsed = parse(&[lines, &last].concat()).unwrap();
    assert_eq!(parsed.version.as_bytes(), b"1.1");
    assert_eq!(parsed.status, 200);
    assert_eq!(parsed.reason, Some(PhpString::from("OK")));
    assert_eq!(
        parsed.headers,
        array_of(&[("X-Foo", &["bar", "baz"]), ("X-Bar", &["qux"])])
    );
}

#[rstest]
#[case::field_line(
    &["X-Foo: bar", " Set-Cookie: a=b"],
    headers(&[("X-Foo", &["bar Set-Cookie: a=b"])]),
)]
#[case::tab(&["X-Foo: bar", "\tbaz"], headers(&[("X-Foo", &["bar baz"])]))]
#[case::several_lines(
    &["X-Foo: bar ", " baz", "\t qux", "X-Bar: quux"],
    headers(&[("X-Foo", &["bar baz qux"]), ("X-Bar", &["quux"])]),
)]
#[case::empty_value(&["X-Foo:", " bar"], headers(&[("X-Foo", &["bar"])]))]
#[case::empty_line(
    &["X-Foo: bar", "", " baz", "X-Bar: qux"],
    headers(&[("X-Foo", &["bar baz"]), ("X-Bar", &["qux"])]),
)]
fn test_unfolds_header_lines(#[case] lines: &[&str], #[case] expected: Headers<'_>) {
    let parsed = parse(&[&["HTTP/1.1 200 OK"], lines].concat()).unwrap();
    assert_eq!(parsed.headers, array_of(expected));
}

#[test]
fn test_parses_headers_from_lines() {
    let lines = php_strings(&["Foo: bar", "Foo: baz", "Abc: 123", "Def: a, b"]);
    let expected: Headers<'_> = &[
        ("Foo", &["bar", "baz"]),
        ("Abc", &["123"]),
        ("Def", &["a, b"]),
    ];
    assert_eq!(
        header_processor::headers_from_lines(&lines),
        array_of(expected)
    );
}

#[test]
fn test_parses_headers_from_lines_with_multiple_lines() {
    let lines = php_strings(&["Foo: bar", "Foo: baz", "Foo: 123"]);
    assert_eq!(
        header_processor::headers_from_lines(&lines),
        array_of(&[("Foo", &["bar", "baz", "123"])])
    );
}

#[rstest]
#[case::http_1_1("HTTP/1.1 200 OK", true)]
#[case::http_2_without_reason("HTTP/2 200", true)]
#[case::http_2_with_trailing_space("HTTP/2 200 ", true)]
#[case::lowercase_protocol("http/1.1 204 No Content", true)]
#[case::status_shaped_out_of_range("HTTP/1.1 999 Weird", true)]
#[case::leading_whitespace(" HTTP/1.1 200 OK", false)]
#[case::tab_between_version_and_status("HTTP/1.1\t200 OK", false)]
#[case::multiple_spaces_before_status("HTTP/1.1  200 OK", false)]
#[case::multiple_spaces_before_reason("HTTP/1.1 200  OK", true)]
#[case::tab_before_reason("HTTP/1.1 200\tOK", false)]
#[case::non_numeric_version("HTTP/foo 200 OK", false)]
#[case::missing_status("HTTP/1.1", false)]
#[case::non_numeric_status("HTTP/1.1 OK", false)]
#[case::short_status("HTTP/1.1 20 OK", false)]
#[case::status_suffix("HTTP/1.1 200abc Weird", false)]
fn test_identifies_status_line_candidates(#[case] line: &str, #[case] expected: bool) {
    let line = line.as_bytes();
    assert_eq!(header_processor::is_status_line_candidate(line), expected);
}

#[rstest]
#[case::simple(b"X-Checksum: abc", true)]
#[case::empty_value(b"X-Empty:", true)]
#[case::colon_in_value(b"X-Value: a:b:c", true)]
#[case::ows_value(b"X-Value: \t abc \t", true)]
#[case::token_chars(b"!#$%&'*+.^_`|~-0123456789: ok", true)]
#[case::obs_text_value(b"X-Obs: \x80\xFF", true)]
#[case::semantic_content_length(b"Content-Length: 123", true)]
#[case::semantic_transfer_encoding(b"Transfer-Encoding: chunked", true)]
#[case::missing_colon(b"X-Checksum", false)]
#[case::empty_name(b": pseudo", false)]
#[case::leading_whitespace(b" X-Name: value", false)]
#[case::space_in_name(b"Bad Name: value", false)]
#[case::tab_in_name(b"Bad\tName: value", false)]
#[case::slash_in_name(b"Bad/Name: value", false)]
#[case::control_in_name(b"Bad\x01Name: value", false)]
#[case::nul_in_value(b"Bad: value\x00", false)]
#[case::cr_in_value(b"Bad: value\rmore", false)]
#[case::lf_in_value(b"Bad: value\nmore", false)]
#[case::del_in_value(b"Bad: value\x7F", false)]
fn test_validates_trailer_field_lines(#[case] line: &[u8], #[case] expected: bool) {
    assert_eq!(header_processor::is_valid_header_field_line(line), expected);
}

#[rstest]
#[case::absent(&[], None)]
#[case::zero(&["0"], Some("0"))]
#[case::zero_with_leading_zeros(&["0000"], Some("0"))]
#[case::simple(&["3"], Some("3"))]
#[case::leading_zeros(&["0003"], Some("3"))]
#[case::comma_equivalent(&["003, 3"], Some("3"))]
#[case::duplicate_equivalent(&["003", "3"], Some("3"))]
#[case::php_int_max(&[MAX], Some(MAX))]
#[case::larger_than_php_int_max(&[OVERFLOW], Some(OVERFLOW))]
fn test_parses_content_length(#[case] values: &[&str], #[case] expected: Option<&str>) {
    assert_eq!(
        header_processor::parse_content_length(&php_strings(values)).unwrap(),
        expected.map(PhpString::from)
    );
}

/// The framing headers of the responses that cannot have a body.
const IGNORED: Headers<'_> = &[
    ("Content-Length", &["bad"]),
    ("Transfer-Encoding", &["chunked"]),
];

#[rstest]
#[case::absent("GET", 200, &[], None)]
#[case::valid("GET", 200, headers(&[("Content-Length", &["003"])]), Some("3"))]
#[case::mixed_case("GET", 200, headers(&[("cOnTeNt-LeNgTh", &["003"])]), Some("3"))]
#[case::equivalent_mixed_case_duplicates(
    "GET",
    200,
    headers(&[("Content-Length", &["003"]), ("content-length", &["3"])]),
    Some("3"),
)]
#[case::transfer_encoding_only(
    "GET",
    200,
    headers(&[("Transfer-Encoding", &["identity, chunked"])]),
    None,
)]
#[case::head("HEAD", 200, IGNORED, None)]
#[case::head_with_unsupported_transfer_coding(
    "HEAD",
    200,
    headers(&[("Transfer-Encoding", &["gzip"])]),
    None,
)]
#[case::informational("GET", 101, IGNORED, None)]
#[case::no_content("GET", 204, IGNORED, None)]
#[case::not_modified("GET", 304, IGNORED, None)]
#[case::successful_connect("CONNECT", 200, IGNORED, None)]
fn test_validates_response_framing(
    #[case] method: &str,
    #[case] status: i64,
    #[case] headers: Headers<'_>,
    #[case] expected: Option<&str>,
) {
    let (method, headers) = (method.as_bytes(), array_of(headers));
    assert_eq!(
        header_processor::validate_response_framing(method, status, &headers).unwrap(),
        expected.map(PhpString::from)
    );
}

#[rstest]
#[case::malformed(
    200,
    headers(&[("Content-Length", &["three"])]),
    "Invalid Content-Length response header: value is not a non-negative decimal integer",
)]
#[case::conflicting_mixed_case_duplicates(
    200,
    headers(&[("Content-Length", &["3"]), ("content-length", &["5"])]),
    "Invalid Content-Length response header: values conflict",
)]
#[case::content_length_and_transfer_encoding(
    200,
    headers(&[("Content-Length", &["0"]), ("tRaNsFeR-EnCoDiNg", &["chunked"])]),
    "A response must not contain both Content-Length and Transfer-Encoding",
)]
#[case::reset_content_remains_framing_validated(
    205,
    headers(&[("Content-Length", &["0"]), ("Transfer-Encoding", &["chunked"])]),
    "A response must not contain both Content-Length and Transfer-Encoding",
)]
#[case::unsupported_transfer_coding(
    200,
    headers(&[("Transfer-Encoding", &["gzip, chunked"])]),
    "Invalid Transfer-Encoding response header: unsupported transfer coding \"gzip\"",
)]
#[case::transfer_coding_after_chunked(
    200,
    headers(&[("Transfer-Encoding", &["chunked, identity"])]),
    "Invalid Transfer-Encoding response header: chunked is not the final transfer coding",
)]
fn test_rejects_invalid_response_framing(
    #[case] status: i64,
    #[case] headers: Headers<'_>,
    #[case] message: &str,
) {
    expect_thrown(
        header_processor::validate_response_framing(b"GET", status, &array_of(headers)),
        "RuntimeException",
        message,
    );
}

#[rstest]
#[case::absent(&[], false)]
#[case::chunked(headers(&[("Transfer-Encoding", &["chunked"])]), true)]
#[case::mixed_case(headers(&[("tRaNsFeR-EnCoDiNg", &["ChUnKeD"])]), true)]
#[case::identity_before_chunked(headers(&[("Transfer-Encoding", &["identity", " chunked "])]), true)]
#[case::empty_list_elements(headers(&[("Transfer-Encoding", &[", chunked,"])]), true)]
#[case::identity_on_a_later_field_line(
    headers(&[("Transfer-Encoding", &["chunked", "identity"])]),
    true,
)]
#[case::identity_only(headers(&[("Transfer-Encoding", &["identity"])]), false)]
#[case::empty_list(headers(&[("Transfer-Encoding", &[","])]), false)]
fn test_parses_transfer_encoding(#[case] headers: Headers<'_>, #[case] expected: bool) {
    let headers = array_of(headers);
    assert_eq!(
        header_processor::parse_transfer_encoding(&headers).unwrap(),
        expected
    );
}

#[test]
fn test_normalize_header_keys() {
    let input = strings(&[("HelLo", "foo"), ("WORld", "bar")]);
    assert_eq!(
        header_processor::normalize_header_keys(&input),
        strings(&[("hello", "HelLo"), ("world", "WORld")])
    );
}

#[test]
fn test_normalize_header_keys_handles_numeric_keys() {
    let mut input = PhpArray::list([Value::from("zero")]);
    input.insert("HelLo", Value::from("foo"));
    let mut expected = PhpArray::list([Value::Int(0)]);
    expected.insert("hello", Value::from("HelLo"));
    assert_eq!(header_processor::normalize_header_keys(&input), expected);
}

#[test]
fn test_returns_unrepresentable_response_content_length_for_caller_policy() {
    let headers = arr([("Content-Length", list(&[OVERFLOW]))]);
    assert_eq!(
        header_processor::validate_response_framing(b"GET", 200, &headers).unwrap(),
        Some(PhpString::from(OVERFLOW))
    );
}

#[rstest]
#[case::absent(None, None)]
#[case::zero(Some("0"), Some(0))]
#[case::simple(Some("3"), Some(3))]
#[case::php_int_max(Some(MAX), Some(i64::MAX))]
#[case::equal_length_too_large(Some("9999999999999999999"), None)]
#[case::longer_than_php_int_max(Some(OVERFLOW), None)]
fn test_converts_content_length_to_int_when_representable(
    #[case] length: Option<&str>,
    #[case] expected: Option<i64>,
) {
    let length = length.map(str::as_bytes);
    assert_eq!(header_processor::content_length_to_int(length), expected);
}

#[test]
fn test_accepts_representable_content_length_platform_limits() {
    for length in [None, Some("0"), Some(MAX)] {
        let length = length.map(str::as_bytes);
        header_processor::assert_content_length_within_platform_limit(length).unwrap();
    }
}

#[test]
fn test_rejects_unrepresentable_content_length_platform_limit() {
    let length = Some(OVERFLOW.as_bytes());
    expect_thrown(
        header_processor::assert_content_length_within_platform_limit(length),
        "OverflowException",
        "Content-Length exceeds the maximum integer size supported on this platform",
    );
}

#[rstest]
#[case::empty(&[""])]
#[case::ows_only(&[" \t"])]
#[case::empty_first_member(&[", 3"])]
#[case::empty_last_member(&["3,"])]
#[case::empty_middle_member(&["3,,3"])]
#[case::signed_positive(&["+3"])]
#[case::signed_negative(&["-3"])]
#[case::decimal(&["3.0"])]
#[case::partial_numeric(&["3abc"])]
#[case::conflicting_comma(&["3, 5"])]
#[case::conflicting_duplicate(&["3", "5"])]
fn test_rejects_invalid_content_length(#[case] values: &[&str]) {
    let result = header_processor::parse_content_length(&php_strings(values));
    expect_thrown(result, "RuntimeException", "");
}

#[test]
fn test_rejects_empty_header_data() {
    assert_rejected(&[], "Expected a non-empty array of header data");
}

#[rstest]
#[case("HTTP/1.1 101 Switching Protocols")]
#[case("HTTP/1.1 204 No Content")]
#[case("HTTP/1.1 500 Internal Server Error")]
#[case("HTTP/1.1 200\tOK")]
fn test_rejects_status_line_after_final_response(#[case] status_line: &str) {
    assert_rejected(
        &[status_line, "X-Foo: bar", "HTTP/1.1 200 OK"],
        "HTTP header line is invalid",
    );
}

#[test]
fn test_rejects_missing_status_code() {
    assert_rejected(&["HTTP/1.1"], "HTTP status code missing from header data");
}

#[test]
fn test_rejects_missing_protocol_version() {
    assert_rejected(&["FTP/1.1 200 OK"], "HTTP version missing from header data");
}

#[rstest]
#[case("HTTP/foo 200 OK")]
#[case("HTTP/ 200 OK")]
#[case("HTTP/1.1.1 200 OK")]
fn test_rejects_malformed_protocol_version(#[case] status_line: &str) {
    assert_rejected(&[status_line], "HTTP version is invalid");
}

#[test]
fn test_parses_boundary_status_codes() {
    assert_eq!(parse(&["HTTP/1.1 100 Continue"]).unwrap().status, 100);
    assert_eq!(parse(&["HTTP/1.1 599 Custom"]).unwrap().status, 599);
}

#[test]
fn test_rejects_malformed_status_code() {
    assert_rejected(&["HTTP/1.1 200abc Weird"], "HTTP status code is invalid");
}

#[test]
fn test_trims_trailing_whitespace_from_reason_phrase() {
    let reason = |line: &str| {
        let headers = [PhpString::from(line)];
        header_processor::parse_headers(&headers).unwrap().reason
    };
    let custom = reason("HTTP/1.1 200  Custom Phrase \t");
    assert_eq!(custom, Some(PhpString::from(" Custom Phrase")));
    assert_eq!(reason("HTTP/1.1 200  "), Some(PhpString::from("")));
}

#[test]
fn test_rejects_malformed_reason_phrase() {
    assert_rejected(&["HTTP/1.1 200 OK\0"], "HTTP reason phrase is invalid");
}

#[rstest]
#[case("HTTP/1.1 099 Bad")]
#[case("HTTP/1.1 600 Bad")]
#[case("HTTP/1.1 700 Bad")]
#[case("HTTP/1.1 999 Bad")]
fn test_rejects_out_of_range_status_code(#[case] status_line: &str) {
    assert_rejected(&[status_line], "HTTP status code is invalid");
}

#[test]
fn test_rejects_status_code_with_trailing_newline() {
    assert_rejected(&["HTTP/1.1 200\n"], "HTTP status code is invalid");
}

#[rstest]
#[case::no_colon(&["X-Foo"])]
#[case::empty_name(&[": bar"])]
#[case::space_in_the_name(&["X Foo: bar"])]
#[case::space_before_the_colon(&["X-Foo : bar"])]
#[case::tab_before_the_colon(&["X-Foo\t: bar"])]
#[case::vertical_tab_before_the_name(&["\x0BX-Foo: bar"])]
#[case::nul_after_the_name(&["X-Foo\0: bar"])]
#[case::fold_after_the_status_line(&[" X-Foo: bar"])]
#[case::fold_after_transfer_encoding(&["Transfer-Encoding: chunked", " X-Foo: bar"])]
#[case::fold_after_content_length(&["content-length: 2", " X-Foo: bar"])]
fn test_rejects_malformed_header_line(#[case] lines: &[&str]) {
    let lines = [&["HTTP/1.1 200 OK"], lines].concat();
    assert_rejected(&lines, "HTTP header line is invalid");
}
