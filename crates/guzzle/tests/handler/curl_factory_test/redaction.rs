//! What the messages and the statistics do not show.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use php2rs_compatibility_tools::curl::constants::CURLE_OPERATION_TIMEOUTED;
use php2rs_compatibility_tools::value::PhpString;
use php2rs_guzzle_guzzle::handler::curl_factory::internals::{
    ErrorContext, redact_handler_stats, redact_proxy_user_info, rejection,
};
use php2rs_guzzle_guzzle::handler::easy_handle::EasyHandle;
use rstest::rstest;

use crate::support::{
    expect_thrown, get, same_request, strings, thrown_message, transfer_exception,
};

/// `self::redactProxyUserInfo($error, $proxy)`.
fn redact(error: &str, proxy: &str) -> String {
    let redacted = redact_proxy_user_info(error.as_bytes(), Some(&PhpString::from(proxy)));
    String::from_utf8(redacted).unwrap()
}

const VIA_PROXY: &str = "Failed to connect via http://***@proxy.example.com:8125";

#[test]
fn test_redacts_parseable_proxy_credentials_independently_of_curl_error_text() {
    let proxy = "http://user:secret@proxy.example.com:8125";
    let redacted = redact(&format!("Failed to connect via {proxy}"), proxy);
    assert_eq!(redacted, VIA_PROXY);
}

#[test]
fn test_redacts_proxy_credentials_containing_raw_control_bytes() {
    let proxy = "http://user:se\x01cr\x7Fet@proxy.example.com:8125";
    let redacted = redact(&format!("Failed to connect via {proxy}"), proxy);
    assert_eq!(redacted, VIA_PROXY);
}

#[rstest]
#[case::inside_a_password_with_an_at_sign(
    "http://user:x@",
    300,
    "@proxy.example.com:99999",
    "http://***"
)]
#[case::after_a_password_that_ends_like_the_user_name(
    "http://user:",
    210,
    "user@proxy.example.com:8125",
    "http://***"
)]
#[case::after_the_userinfo_when_it_ends_like_it_begins(
    "http://user:x@",
    205,
    "user:x@proxy.example.com:8125",
    "http://***@"
)]
#[case::without_a_scheme("user:", 300, "@proxy.example.com:8125", "***")]
fn test_redacts_proxy_credentials_cut_off_by_curl(
    #[case] before: &str,
    #[case] secret: usize,
    #[case] after: &str,
    #[case] expected: &str,
) {
    let proxy = format!("{before}{}{after}", "s".repeat(secret));
    let error = format!("Unsupported proxy syntax in '{proxy}'");
    let redacted = redact(&error[..255], &proxy);
    assert_eq!(redacted, format!("Unsupported proxy syntax in '{expected}"));
}

#[rstest]
#[case::after_the_first_at_sign(
    "http://user:se@pro@proxy.example.com:8125",
    "Could not resolve proxy: pro@proxy.example.com",
    "Could not resolve proxy: ***@proxy.example.com"
)]
#[case::after_the_first_of_three_at_signs(
    "http://user:s@cr@et@proxy.example.com:8125",
    "Could not resolve proxy: cr@et@proxy.example.com",
    "Could not resolve proxy: ***@proxy.example.com"
)]
#[case::percent_encoded(
    "http://user:se@cr%2565t@proxy.example.com:8125",
    "Could not resolve proxy: cr%2565t@proxy.example.com",
    "Could not resolve proxy: ***@proxy.example.com"
)]
#[case::percent_decoded(
    "http://user:se@cr%2565t@proxy.example.com:8125",
    "Could not resolve proxy: cr%65t@proxy.example.com",
    "Could not resolve proxy: ***@proxy.example.com"
)]
#[case::percent_decoded_twice(
    "http://user:se@cr%2565t@proxy.example.com:8125",
    "Could not resolve proxy: cret@proxy.example.com",
    "Could not resolve proxy: ***@proxy.example.com"
)]
#[case::not_in_an_error_that_has_the_whole_proxy(
    "user:se@cret@proxy.example.com:8125",
    "Unsupported proxy syntax in 'user:se@cret@proxy.example.com:8125'",
    "Unsupported proxy syntax in '***@proxy.example.com:8125'"
)]
#[case::not_in_an_error_that_has_another_url(
    "http://user:se@cret@proxy.example.com:8125",
    "Failed for http://user:se%40cret@example.com/",
    "Failed for http://user:se%40cret@example.com/"
)]
#[case::not_without_anything_after_the_at_sign(
    "http://user:secret@@proxy.example.com:8125",
    "Could not resolve proxy: @proxy.example.com",
    "Could not resolve proxy: @proxy.example.com"
)]
fn test_redacts_proxy_credentials_named_as_host_by_curl(
    #[case] proxy: &str,
    #[case] error: &str,
    #[case] expected: &str,
) {
    assert_eq!(redact(error, proxy), expected);
}

const CONNECT_TIMEOUT: &str = "GuzzleHttp\\Exception\\ConnectTimeoutException";

/// `$this->createCurlRejection($easy, ['errno' => 28, 'error' => $error])`
/// throws a `ConnectTimeoutException` with exactly `message`.
#[track_caller]
fn assert_connect_timeout(mut easy: EasyHandle, error: &[u8], message: &str) {
    easy.errno = CURLE_OPERATION_TIMEOUTED;
    let context = ErrorContext {
        error: error.to_vec(),
        header_size: 0,
    };
    let result = rejection(&easy, &context, None).wait(true);
    let thrown = expect_thrown(result, CONNECT_TIMEOUT, "");
    assert_eq!(thrown_message(&thrown), message);
    assert!(same_request(
        transfer_exception(&thrown).get_request(),
        &easy.request
    ));
}

#[test]
fn test_escapes_curl_errors_after_redaction_without_changing_timeout_classification() {
    let proxy = "http://user:se\x01cr\x7Fet@proxy.example.com:8125";
    let mut easy = EasyHandle::new(get(
        "http://user:password@example.com/path?token=secret#private",
    ));
    easy.effective_proxy = Some(PhpString::from(proxy));
    let error = [
        b"Connection timeout via ",
        proxy.as_bytes(),
        b": transport \x1B\xFF",
    ]
    .concat();
    assert_connect_timeout(
        easy,
        &error,
        "cURL error 28: Connection timeout via http://***@proxy.example.com:8125: transport \
         \\x1B\\xFF (see https://curl.se/libcurl/c/libcurl-errors.html) for \
         http://***@example.com/path",
    );
}

#[test]
fn test_redacts_sensitive_request_uri_parts_from_curl_error_text() {
    let uri = "https://user:password@example.com/path?token=secret#private";
    assert_connect_timeout(
        EasyHandle::new(get(uri)),
        format!("Connection timeout for {uri}").as_bytes(),
        "cURL error 28: Connection timeout for https://***@example.com/path (see \
         https://curl.se/libcurl/c/libcurl-errors.html)",
    );
}

/// The proxy in libcurl's message about its syntax is shown as `expected`.
#[track_caller]
fn assert_syntax_error(proxy: &str, expected: &str) {
    let redacted = redact(&format!("Unsupported proxy syntax in '{proxy}'"), proxy);
    assert_eq!(
        redacted,
        format!("Unsupported proxy syntax in '{expected}'")
    );
}

#[test]
fn test_redacts_unparsable_proxy_credentials_independently_of_curl_error_text() {
    assert_syntax_error(
        "http://user:secret@127.0.0.1:99999999",
        "http://***@127.0.0.1:99999999",
    );
}

#[rstest]
#[case::slash_in_password("http://user:se/cret@proxy.example.com:8125")]
#[case::question_mark_in_password("http://user:se?cret@proxy.example.com:8125")]
#[case::hash_in_password("http://user:se#cret@proxy.example.com:8125")]
fn test_redacts_proxy_credentials_containing_raw_separators(#[case] proxy: &str) {
    assert_syntax_error(proxy, "http://***@proxy.example.com:8125");
}

#[rstest]
#[case::slash_between_at_signs("http://user:old@proxy.example.com:99999999/se:cret@real.example")]
#[case::question_mark_between_at_signs(
    "http://user:old@proxy.example.com:99999999?se:cret@real.example"
)]
#[case::hash_between_at_signs("http://user:old@proxy.example.com:99999999#se:cret@real.example")]
fn test_redacts_unparsable_proxy_credentials_containing_multiple_at_signs(#[case] proxy: &str) {
    assert_syntax_error(proxy, "http://***@real.example");
}

#[rstest]
#[case::at_sign_in_path("http://proxy.example.com:8125/health@check")]
#[case::at_sign_in_query("http://proxy.example.com:8125?q=user@example.com")]
#[case::at_sign_in_fragment("http://proxy.example.com:8125#frag@ment")]
fn test_leaves_curl_errors_untouched_for_parseable_proxies_with_at_past_the_authority(
    #[case] proxy: &str,
) {
    let error = format!("Failed to connect via '{proxy}'");
    assert_eq!(redact(&error, proxy), error);
}

#[test]
fn test_leaves_curl_errors_untouched_for_proxies_without_credentials() {
    let error = "Failed to connect to proxy.example.com:8125";
    assert_eq!(redact(error, "http://proxy.example.com:8125"), error);
}

#[rstest]
#[case::user_and_password(
    "http://user:secret@example.com:8125/a?b=c",
    "http://***@example.com:8125/a?b=c"
)]
#[case::at_sign_in_the_password("http://user:se@cret@example.com/", "http://***@example.com/")]
#[case::user_only_repeated_in_the_query(
    "http://user@example.com/?to=user@example.com",
    "http://***@example.com/?to=user@example.com"
)]
#[case::empty_user_info("http://@example.com/", "http://@example.com/")]
#[case::at_sign_in_the_path("http://example.com:8125/a:b@c", "http://example.com:8125/a:b@c")]
#[case::at_sign_in_the_query("http://example.com:8125?a:b@c", "http://example.com:8125?a:b@c")]
#[case::at_sign_in_the_fragment("http://example.com:8125#a:b@c", "http://example.com:8125#a:b@c")]
#[case::no_scheme("mailto:someone@example.com", "mailto:someone@example.com")]
#[case::no_scheme_url_in_the_path(
    "//example.com:bad/a/http://b:c@d/",
    "//example.com:bad/a/http://b:c@d/"
)]
#[case::no_scheme_url_in_the_query(
    "mailto:someone@example.com?body=http://b:c@d/",
    "mailto:someone@example.com?body=http://b:c@d/"
)]
fn test_redacts_user_info_in_handler_stats_urls(#[case] url: &str, #[case] expected: &str) {
    let stats = redact_handler_stats(strings(&[("url", url), ("redirect_url", url)]));
    assert_eq!(
        stats,
        strings(&[("url", expected), ("redirect_url", expected)])
    );
}
