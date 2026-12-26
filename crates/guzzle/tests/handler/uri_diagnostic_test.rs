//! Upstream: guzzlehttp/guzzle tests/Handler/UriDiagnosticTest.php

use guzzle_psr7::Uri;
use php2rs_guzzle_guzzle::handler::uri_diagnostic::redact_in_message;
use rstest::rstest;

#[rstest]
#[case::at_sign_in_query(
    "http://example.test/path?email=user@example.org&token=secret#fragment",
    "fopen(http://...@example.org&token=secret): Failed to open stream: HTTP request failed!",
    "fopen(http://example.test/path): Failed to open stream: HTTP request failed!"
)]
#[case::user_info_again_in_query(
    "http://user:pass@example.test/path?next=user:pass@example.org&token=secret",
    "fopen(http://...@example.test/path?next=user:pass@example.org&token=secret): Failed to open stream: HTTP request failed!",
    "fopen(http://...@example.test/path): Failed to open stream: HTTP request failed!"
)]
#[case::html_errors(
    "http://example.test/path?name=o'neil&token=secret",
    "fopen(http://example.test/path?name=o'neil&amp;token=secret): Failed to open stream: HTTP request failed!",
    "fopen(http://example.test/path): Failed to open stream: HTTP request failed!"
)]
#[case::html_errors_with_one_letter_user_info(
    "http://u@example.test/a&b?email=user@example.org&token=secret",
    "fopen(http://.@example.test/a&amp;b?email=user@example.org&amp;token=secret): Failed to open stream: HTTP request failed!",
    "fopen(http://.@example.test/a&amp;b): Failed to open stream: HTTP request failed!"
)]
fn test_removes_query_from_url_as_php_quotes_it(
    #[case] uri: &str,
    #[case] message: &str,
    #[case] expected: &str,
) {
    let uri = Uri::new(uri.as_bytes()).unwrap();
    assert_eq!(redact_in_message(message.as_bytes(), &*uri), expected);
}
