//! Upstream: guzzlehttp/guzzle tests/IdnTest.php

use std::sync::Arc;

use guzzle_psr7::utils::uri_for;
use guzzle_psr7::{Request, Uri};
use php2rs_compatibility_tools::value::PhpArray;
use php2rs_guzzle_guzzle::exception::{INVALID_ARGUMENT_EXCEPTION, REQUEST_EXCEPTION};
use php2rs_guzzle_guzzle::factory::UriFactory;
use php2rs_guzzle_guzzle::handler::host_validator::assert_request_host;
use php2rs_guzzle_guzzle::idn::{IDNA_DEFAULT, convert_uri, create_uri};
use psr_http_message::Uri as PsrUri;
use rstest::rstest;

use crate::foreign_uri::ForeignUri;
use crate::support::{expect_thrown, thrown_message};

const FAILED: &str = "IDN conversion failed";

/// `(new Psr7\Uri('http://placeholder.test/'))->withHost($host)`.
fn uri_with_host(host: &str) -> PsrUri {
    Uri::new(b"http://placeholder.test/")
        .unwrap()
        .with_host(host.as_bytes())
        .unwrap()
}

/// `Idn::convertUri($uri->withHost($host), \IDNA_DEFAULT)`.
fn converted(host: &str) -> PsrUri {
    convert_uri(uri_with_host(host), IDNA_DEFAULT).unwrap()
}

#[track_caller]
fn assert_fails(uri: PsrUri) {
    let result = convert_uri(uri, IDNA_DEFAULT);
    expect_thrown(result, INVALID_ARGUMENT_EXCEPTION, FAILED);
}

#[test]
fn test_convert_uri() {
    let uri = uri_for("https://яндекс.рф/images").unwrap();
    let uri = convert_uri(uri, IDNA_DEFAULT).unwrap();
    assert_eq!(uri.get_host().to_string(), "xn--d1acpjx3f.xn--p1ai");
}

/// The errors as PHP 8.4.27 with ICU 72.1 gives them.
#[rstest]
#[case::leading_hyphen("-яндекс.рф", " (errors: IDNA_ERROR_LEADING_HYPHEN)")]
#[case::three_errors(
    "-a..я-",
    " (errors: IDNA_ERROR_EMPTY_LABEL, IDNA_ERROR_LEADING_HYPHEN, IDNA_ERROR_TRAILING_HYPHEN)"
)]
#[case::result_too_long_for_php("\u{3316}", "")]
fn a_failure_names_its_errors(#[case] host: &str, #[case] errors: &str) {
    let host = if errors.is_empty() {
        format!("{}.example", host.repeat(200))
    } else {
        host.to_owned()
    };
    let result = convert_uri(uri_with_host(&host), IDNA_DEFAULT);
    let e = expect_thrown(result, INVALID_ARGUMENT_EXCEPTION, FAILED);
    assert_eq!(thrown_message(&e), format!("{FAILED}{errors}"));
}

#[test]
fn test_convert_uri_rejects_a_host_longer_than_4096_bytes() {
    // The conversion ignores soft hyphens, so only the length differs.
    let padding = "\u{AD}".repeat(2042);
    let host = converted(&format!("{padding}example.test")).get_host();
    assert_eq!(host.to_string(), "example.test");
    assert_fails(uri_with_host(&format!("{padding}examples.test")));
}

/// There is no `intl.use_exceptions` to set: the conversion never throws.
#[test]
fn test_convert_uri_rejects_an_overlong_label_when_intl_throws_exceptions() {
    // Maps to 1200 characters, more than ICU encodes in one label.
    let label = "\u{3316}".repeat(200);
    assert_fails(uri_with_host(&format!("{label}.example")));
}

#[test]
fn test_convert_uri_rejects_a_host_that_converts_to_an_invalid_host() {
    // The fullwidth solidus maps to a solidus.
    assert_fails(uri_with_host("evil.example\u{FF0F}.good.example"));
}

#[rstest]
#[case::raw_host_between_percent_encoded_data(
    "https://%C3%BC@яндекс.рф/%D0%BF",
    "https://%C3%BC@xn--d1acpjx3f.xn--p1ai/%D0%BF"
)]
#[case::percent_encoded_host(
    "https://%D1%8F.%D1%80%D1%84/images",
    "https://%D1%8F.%D1%80%D1%84/images"
)]
#[case::percent_encoded_host_without_a_scheme(
    "//%D1%8F.%D1%80%D1%84/images",
    "//%D1%8F.%D1%80%D1%84/images"
)]
#[case::lower_case_percent_encoded_host(
    "https://b%c3%bccher.example/",
    "https://b%C3%BCcher.example/"
)]
fn test_create_uri(#[case] uri: &str, #[case] expected: &str) {
    let uri = create_uri(
        &UriFactory::http_factory(),
        uri.as_bytes(),
        Some(IDNA_DEFAULT),
    )
    .unwrap();
    assert_eq!(uri.to_php_string().to_string(), expected);
}

#[test]
fn test_convert_uri_rejects_an_invalid_host_that_another_uri_implementation_accepts() {
    // Fullwidth forms map to URI delimiters.
    for host in [
        "good.example\u{FF20}evil.example",
        "evil.example\u{FF0F}.good.example",
        "evil.example\u{FF1F}.good.example",
        "evil.example\u{FF03}.good.example",
        "good.example\u{FF1A}8080",
    ] {
        assert_fails(Arc::new(ForeignUri {
            string: format!("http://{host}/").into(),
            scheme: "http".into(),
            host: host.into(),
            ..ForeignUri::default()
        }));
    }
}

#[test]
fn test_conversion_can_produce_a_noncanonical_numeric_host() {
    for (unicode, expected) in [
        (
            "\u{FF10}\u{FF58}\u{FF17}\u{FF46}\u{FF10}\u{FF10}\u{FF10}\u{FF10}\u{FF10}\u{FF11}",
            "0x7f000001",
        ),
        ("\u{FF11}\u{FF12}\u{FF17}\u{3002}\u{FF11}", "127.1"),
        (
            "\u{FF12}\u{FF11}\u{FF13}\u{FF10}\u{FF17}\u{FF10}\u{FF16}\u{FF14}\u{FF13}\u{FF13}",
            "2130706433",
        ),
        (
            "\u{FF10}\u{FF11}\u{FF17}\u{FF17}\u{FF0E}\u{FF10}\u{FF0E}\u{FF10}\u{FF0E}\u{FF11}",
            "0177.0.0.1",
        ),
        (
            "\u{FF11}\u{FF12}\u{FF17}\u{3002}\u{FF10}\u{3002}\u{FF10}\u{3002}\u{FF11}",
            "127.0.0.1",
        ),
        ("127.0.0.\u{FF11}\u{3002}", "127.0.0.1."),
    ] {
        assert_eq!(converted(unicode).get_host().to_string(), expected);
    }

    let request = |uri: PsrUri| Request::new(b"GET", uri, &PhpArray::new(), None, b"1.1").unwrap();

    // The trailing-dot form the conversion can produce is rejected.
    let root_dot = converted("127.0.0.\u{FF11}\u{3002}");
    expect_thrown(
        assert_request_host(&request(root_dot)),
        REQUEST_EXCEPTION,
        "must not be written as one to four decimal, octal or hexadecimal parts",
    );

    // idn_conversion is not an SSRF control; numeric shorthand stays valid.
    let shorthand = converted("\u{FF11}\u{FF12}\u{FF17}\u{3002}\u{FF11}");
    assert_request_host(&request(Arc::clone(&shorthand))).unwrap();
    assert_eq!(shorthand.get_host().to_string(), "127.1");
}
