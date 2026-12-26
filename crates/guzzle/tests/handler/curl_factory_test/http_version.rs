//! Protocol versions and the `multiplex` option.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use guzzle_psr7::Request;
use php2rs_compatibility_tools::curl::constants::{
    CURL_HTTP_VERSION_1_1, CURL_HTTP_VERSION_2_0, CURL_HTTP_VERSION_2_PRIOR_KNOWLEDGE,
    CURL_HTTP_VERSION_3, CURL_HTTP_VERSION_3ONLY, CURL_SSLVERSION_MAX_TLSv1_2,
    CURL_SSLVERSION_TLSv1_2, CURL_SSLVERSION_TLSv1_3, CURL_VERSION_HTTP2, CURL_VERSION_HTTP3,
    CURL_VERSION_SSL, CURLAUTH_ANY, CURLAUTH_ANYSAFE, CURLAUTH_BASIC, CURLAUTH_DIGEST,
    CURLAUTH_NTLM, CURLOPT_HTTP_VERSION, CURLOPT_HTTPAUTH, CURLOPT_PIPEWAIT, CURLOPT_SSLVERSION,
};
use php2rs_compatibility_tools::value::{Key, PhpArray, Value};
use php2rs_guzzle_guzzle::handler::curl_factory::CurlFactoryInterface as _;
use php2rs_guzzle_guzzle::handler::curl_factory::internals::{default_conf, handler_conf};
use php2rs_guzzle_guzzle::handler::tls_version::{
    STREAM_CRYPTO_METHOD_TLSV1_0_CLIENT as TLS_1_0, STREAM_CRYPTO_METHOD_TLSV1_1_CLIENT as TLS_1_1,
    STREAM_CRYPTO_METHOD_TLSV1_2_CLIENT as TLS_1_2, STREAM_CRYPTO_METHOD_TLSV1_3_CLIENT as TLS_1_3,
};
use php2rs_guzzle_guzzle::multiplexing::{EAGER, NONE, REQUIRE_EAGER, REQUIRE_WAIT, WAIT};
use rstest::rstest;

use super::proxy::{assert_route, proxy, proxy_array};
use super::proxy_env::with_proxy_environment;
use super::{
    INVALID_ARGUMENT, REQUEST_EXCEPTION, URL, curl, curl_version as fake_version, factory, raw,
};
use crate::support::{arr, expect_thrown, list, same_request, strings, transfer_exception};

const HTTPS: &str = "https://example.com";
const PROXY: &str = "http://proxy.example.com:8080";
/// `self::http3FeatureMask(false)`.
const HTTP_3: i64 = CURL_VERSION_HTTP3 | CURL_VERSION_SSL;
const HTTP_2: i64 = CURL_VERSION_HTTP2 | CURL_VERSION_SSL;
/// `self::http3FeatureMask(true)`.
const HTTP_2_AND_3: i64 = HTTP_2 | HTTP_3;

/// `new Request('GET', $uri, [], null, $version)`.
fn request(uri: &str, version: &str) -> Request {
    let headers = PhpArray::new();
    Request::new(b"GET", uri.as_bytes(), &headers, None, version.as_bytes()).unwrap()
}

fn multiplex(value: &str) -> PhpArray {
    strings(&[("multiplex", value)])
}

/// Creates and releases the handle of a request.
#[track_caller]
fn create(request: &Request, options: &PhpArray) {
    factory(3).create(request, options).unwrap();
}

/// The HTTP version and `CURLOPT_PIPEWAIT` of the handle.
#[track_caller]
fn assert_version(version: i64, pipewait: bool) {
    assert_eq!(curl(CURLOPT_HTTP_VERSION), Some(Value::Int(version)));
    let expected = pipewait.then_some(Value::Bool(true));
    assert_eq!(curl(CURLOPT_PIPEWAIT), expected);
}

/// The HTTP version and `CURLOPT_PIPEWAIT` of `getDefaultConf()`.
#[track_caller]
fn assert_conf(request: &Request, options: &PhpArray, version: i64, pipewait: bool) {
    let conf = default_conf(request, options).unwrap();
    let get = |option| conf.get(&Key::Int(option)).cloned();
    assert_eq!(get(CURLOPT_HTTP_VERSION), Some(Value::Int(version)));
    let expected = pipewait.then_some(Value::Bool(true));
    assert_eq!(get(CURLOPT_PIPEWAIT), expected);
}

/// The HTTP version of `getDefaultConf()`.
#[track_caller]
fn assert_conf_version(request: &Request, options: &PhpArray, version: i64) {
    let conf = default_conf(request, options).unwrap();
    let actual = conf.get(&Key::Int(CURLOPT_HTTP_VERSION));
    assert_eq!(actual, Some(&Value::Int(version)));
}

/// `create()` throws a `RequestException` of this very request.
#[track_caller]
fn assert_refused(request: &Request, options: &PhpArray, message: &str) {
    let result = factory(3).create(request, options);
    let thrown = expect_thrown(result, REQUEST_EXCEPTION, message);
    let refused = transfer_exception(&thrown).get_request();
    assert!(same_request(refused, request));
}

#[test]
fn test_sets_pipewait_for_http2_requests_by_default() {
    create(&request(HTTPS, "2.0"), &PhpArray::new());
    assert_version(CURL_HTTP_VERSION_2_0, true);
}

#[test]
fn test_multiplex_eager_disables_pipewait() {
    create(&request(HTTPS, "2.0"), &multiplex(EAGER));
    assert_version(CURL_HTTP_VERSION_2_0, false);
}

#[test]
fn test_multiplex_is_inert_for_http11_requests() {
    create(&request(URL, "1.1"), &multiplex(WAIT));
    assert_version(CURL_HTTP_VERSION_1_1, false);
}

#[test]
fn test_http2_requires_multiplex_capable_libcurl() {
    fake_version("7.65.1", HTTP_2);
    assert_refused(
        &request(URL, "2.0"),
        &PhpArray::new(),
        "HTTP/2 is supported by the cURL handler, however libcurl 7.65.2 or newer built with \
         HTTP/2 support is required.",
    );
    fake_version("7.65.2", HTTP_2);
    let request = request(HTTPS, "2.0");
    assert_conf(&request, &PhpArray::new(), CURL_HTTP_VERSION_2_0, true);
}

#[test]
fn test_sets_pipewait_for_http3_requests() {
    fake_version("7.88.0", HTTP_2_AND_3);
    let request = request(HTTPS, "3.0");
    assert_conf(&request, &PhpArray::new(), CURL_HTTP_VERSION_3, true);
}

#[test]
fn test_does_not_set_pipewait_when_http3_falls_back_to_http11() {
    fake_version("7.88.0", HTTP_3);
    create(&request(HTTPS, "3.0"), &proxy(PROXY));
    assert_version(CURL_HTTP_VERSION_1_1, false);
}

#[test]
fn test_sets_pipewait_when_proxied_http3_resolves_to_http2() {
    fake_version("7.88.0", HTTP_2_AND_3);
    create(
        &request(HTTPS, "3.0"),
        &proxy_array(&[("https", PROXY)], None),
    );
    assert_version(CURL_HTTP_VERSION_2_0, true);
}

#[rstest]
#[case::bool_true(true.into())]
#[case::bool_false(false.into())]
#[case::int(1.into())]
#[case::unknown_string("always".into())]
fn test_rejects_invalid_multiplex_values(#[case] value: Value) {
    expect_thrown(
        factory(3).create(&request(URL, "1.1"), &arr([("multiplex", value)])),
        INVALID_ARGUMENT,
        "The \"multiplex\" option must be null or a GuzzleHttp\\Multiplexing::* constant",
    );
}

#[test]
fn test_allows_multiplex_none_as_request_option() {
    // The handler decides about it; the factory only validates the value
    create(&request(URL, "1.1"), &multiplex(NONE));
    assert_eq!(curl(CURLOPT_PIPEWAIT), None);
}

#[test]
fn test_require_wait_sets_http3_only_for_http3_requests() {
    fake_version("8.13.0", HTTP_2_AND_3);
    let request = request(HTTPS, "3.0");
    assert_conf(
        &request,
        &multiplex(REQUIRE_WAIT),
        CURL_HTTP_VERSION_3ONLY,
        true,
    );
}

#[test]
fn test_require_eager_sets_http3_only_without_pipewait() {
    fake_version("8.13.0", HTTP_2_AND_3);
    let request = request(HTTPS, "3.0");
    assert_conf(
        &request,
        &multiplex(REQUIRE_EAGER),
        CURL_HTTP_VERSION_3ONLY,
        false,
    );
}

#[rstest]
#[case::require_eager(REQUIRE_EAGER)]
#[case::require_wait(REQUIRE_WAIT)]
fn test_require_rejects_proxied_http3_requests(#[case] value: &str) {
    fake_version("8.14.0", HTTP_2_AND_3);
    assert_refused(
        &request(HTTPS, "3.0"),
        &strings(&[("multiplex", value), ("proxy", PROXY)]),
        "Required multiplexing cannot be guaranteed for HTTP/3 requests sent through a proxy.",
    );
}

const HTTP_3_FLOOR: &str =
    "Required multiplexing for HTTP/3 needs libcurl 8.13.0 or newer built with HTTP/3 support.";
const HTTP_2_FLOOR: &str =
    "Required multiplexing needs libcurl 8.14.0 or newer built with HTTP/2 support.";

#[rstest]
#[case::require_eager(REQUIRE_EAGER)]
#[case::require_wait(REQUIRE_WAIT)]
fn test_require_rejects_unsupported_http3_libcurl(#[case] value: &str) {
    fake_version("7.88.0", CURL_VERSION_SSL);
    assert_refused(&request(HTTPS, "3.0"), &multiplex(value), HTTP_3_FLOOR);
}

#[rstest]
#[case::require_eager(REQUIRE_EAGER)]
#[case::require_wait(REQUIRE_WAIT)]
fn test_require_rejects_http3_libcurl_below_required_multiplex_floor(#[case] value: &str) {
    fake_version("8.12.0", HTTP_2_AND_3);
    assert_refused(&request(HTTPS, "3.0"), &multiplex(value), HTTP_3_FLOOR);
}

#[test]
fn test_require_wait_sets_prior_knowledge_http_version() {
    let test = "http_version::test_require_wait_sets_prior_knowledge_http_version";
    with_proxy_environment(test, &[], || {
        fake_version("8.14.0", HTTP_2);
        create(&request(URL, "2.0"), &multiplex(REQUIRE_WAIT));
        assert_version(CURL_HTTP_VERSION_2_PRIOR_KNOWLEDGE, true);
    });
}

#[test]
fn test_require_eager_sets_prior_knowledge_without_pipewait() {
    let test = "http_version::test_require_eager_sets_prior_knowledge_without_pipewait";
    with_proxy_environment(test, &[], || {
        fake_version("8.14.0", HTTP_2);
        create(&request(URL, "2.0"), &multiplex(REQUIRE_EAGER));
        assert_version(CURL_HTTP_VERSION_2_PRIOR_KNOWLEDGE, false);
    });
}

/// The `multiplex` option and `CURLOPT_HTTPAUTH`.
fn with_auth(value: &str, auth: impl Into<Value>) -> PhpArray {
    let mut options = raw(CURLOPT_HTTPAUTH, auth);
    options.insert("multiplex", Value::from(value));
    options
}

#[track_caller]
fn assert_auth_rejected(options: &PhpArray, message: &str) {
    fake_version("8.14.0", HTTP_2);
    let result = factory(3).create(&request(HTTPS, "2.0"), options);
    expect_thrown(result, INVALID_ARGUMENT, message);
}

#[rstest]
#[case::require_eager_with_ntlm(REQUIRE_EAGER, CURLAUTH_NTLM)]
#[case::require_wait_with_ntlm(REQUIRE_WAIT, CURLAUTH_NTLM)]
#[case::require_eager_with_ntlm_in_a_mask(REQUIRE_EAGER, CURLAUTH_NTLM | CURLAUTH_BASIC)]
#[case::require_eager_with_any(REQUIRE_EAGER, CURLAUTH_ANY)]
#[case::require_wait_with_anysafe(REQUIRE_WAIT, CURLAUTH_ANYSAFE)]
fn test_require_rejects_ntlm_auth_masks(#[case] value: &str, #[case] auth: i64) {
    assert_auth_rejected(
        &with_auth(value, auth),
        "The \"multiplex\" request option cannot be required when the final CURLOPT_HTTPAUTH \
         cURL option value permits NTLM",
    );
}

#[rstest]
#[case::basic(CURLAUTH_BASIC)]
#[case::digest(CURLAUTH_DIGEST)]
fn test_require_allows_ntlm_free_auth_masks(#[case] auth: i64) {
    fake_version("8.14.0", HTTP_2);
    create(&request(HTTPS, "2.0"), &with_auth(REQUIRE_EAGER, auth));
    assert_eq!(curl(CURLOPT_HTTPAUTH), Some(Value::Int(auth)));
}

#[test]
fn test_require_rejects_non_integer_auth_mask() {
    let mask = Value::Array(PhpArray::list([Value::Int(CURLAUTH_NTLM)]));
    assert_auth_rejected(
        &with_auth(REQUIRE_EAGER, mask),
        "The \"multiplex\" request option cannot be required when the final CURLOPT_HTTPAUTH \
         cURL option value is not an integer.",
    );
}

#[test]
fn test_non_required_multiplex_allows_raw_ntlm_auth() {
    let mask = CURLAUTH_NTLM | CURLAUTH_BASIC;
    create(&request(URL, "1.1"), &raw(CURLOPT_HTTPAUTH, mask));
    assert_eq!(curl(CURLOPT_HTTPAUTH), Some(Value::Int(mask)));
}

#[rstest]
#[case::require_eager(REQUIRE_EAGER)]
#[case::require_wait(REQUIRE_WAIT)]
fn test_require_rejects_http11_requests(#[case] value: &str) {
    assert_refused(
        &request(URL, "1.1"),
        &multiplex(value),
        "The \"multiplex\" request option cannot be required for HTTP/1.1 requests; use protocol \
         version 2 or 3.",
    );
}

#[rstest]
#[case::require_eager(REQUIRE_EAGER)]
#[case::require_wait(REQUIRE_WAIT)]
fn test_require_rejects_unsupported_libcurl(#[case] value: &str) {
    fake_version("8.13.0", HTTP_2);
    assert_refused(&request(URL, "2.0"), &multiplex(value), HTTP_2_FLOOR);
}

#[rstest]
#[case::require_eager(REQUIRE_EAGER)]
#[case::require_wait(REQUIRE_WAIT)]
fn test_require_rejects_libcurl_without_http2(#[case] value: &str) {
    fake_version("8.14.0", CURL_VERSION_SSL);
    assert_refused(&request(URL, "2.0"), &multiplex(value), HTTP_2_FLOOR);
}

fn assert_cleartext_proxy_refused() {
    fake_version("8.14.0", HTTP_2);
    for value in [REQUIRE_EAGER, REQUIRE_WAIT] {
        assert_refused(
            &request(URL, "2.0"),
            &multiplex(value),
            "Required multiplexing cannot be guaranteed for cleartext requests sent through a \
             proxy.",
        );
    }
}

#[test]
fn test_require_rejects_cleartext_proxied_requests() {
    let environment = [("http_proxy", "http://proxy.example.com:8125")];
    let test = "http_version::test_require_rejects_cleartext_proxied_requests";
    with_proxy_environment(test, &environment, assert_cleartext_proxy_refused);
}

const HTTP_3_SUPPORT: &str = "HTTP/3 is supported by the cURL handler";

#[test]
fn test_throws_when_http2_is_unsupported() {
    fake_version("7.88.0", CURL_VERSION_SSL);
    let message = "HTTP/2 is supported by the cURL handler";
    assert_refused(&request(URL, "2.0"), &PhpArray::new(), message);
}

#[test]
fn test_throws_when_http3_is_unsupported() {
    fake_version("7.88.0", CURL_VERSION_SSL);
    assert_refused(&request(URL, "3.0"), &PhpArray::new(), HTTP_3_SUPPORT);
}

#[rstest]
#[case("3")]
#[case("3.0")]
fn test_maps_http3_protocol_version_to_curl_option(#[case] version: &str) {
    assert_conf_version(
        &request(HTTPS, version),
        &PhpArray::new(),
        CURL_HTTP_VERSION_3,
    );
}

#[track_caller]
fn assert_tls_version(version: i64) {
    assert_eq!(curl(CURLOPT_SSLVERSION), Some(Value::Int(version)));
}

/// `CURLOPT_SSLVERSION` for an HTTP/3 request. The libcurl of the port has
/// no HTTP/3, so the options are not set on a handle.
#[track_caller]
fn assert_http3_tls_version(options: &PhpArray, version: i64) {
    fake_version("7.88.0", HTTP_3);
    let conf = handler_conf(&request(HTTPS, "3.0"), options).unwrap();
    let actual = conf.get(&Key::Int(CURLOPT_SSLVERSION));
    assert_eq!(actual, Some(&Value::Int(version)));
}

#[test]
fn test_http3_defaults_https_to_tls12_minimum() {
    assert_http3_tls_version(&PhpArray::new(), CURL_SSLVERSION_TLSv1_2);
}

#[test]
fn test_http3_allows_crypto_method_max_tls12() {
    let options = arr([("crypto_method_max", Value::Int(TLS_1_2))]);
    let expected = CURL_SSLVERSION_TLSv1_2 | CURL_SSLVERSION_MAX_TLSv1_2;
    assert_http3_tls_version(&options, expected);
}

#[test]
fn test_http3_preserves_explicit_tls13_crypto_method() {
    let options = arr([("crypto_method", Value::Int(TLS_1_3))]);
    assert_http3_tls_version(&options, CURL_SSLVERSION_TLSv1_3);
}

#[rstest]
fn test_http3_upgrades_weak_crypto_method_to_tls12_minimum(
    #[values(TLS_1_0, TLS_1_1, TLS_1_2)] crypto_method: i64,
) {
    let options = arr([("crypto_method", Value::Int(crypto_method))]);
    assert_http3_tls_version(&options, CURL_SSLVERSION_TLSv1_2);
}

#[test]
fn test_http3_with_effective_proxy_falls_back_to_http2_when_supported() {
    fake_version("7.88.0", HTTP_2_AND_3);
    let mut options = proxy_array(&[("https", PROXY)], None);
    options.insert("multiplex", Value::from(EAGER));
    create(&request(HTTPS, "3.0"), &options);
    assert_route(PROXY, "");
    assert_version(CURL_HTTP_VERSION_2_0, false);
    assert_tls_version(CURL_SSLVERSION_TLSv1_2);
}

#[test]
fn test_http3_with_string_proxy_falls_back_to_http2_when_supported() {
    fake_version("7.88.0", HTTP_2_AND_3);
    let options = strings(&[("multiplex", EAGER), ("proxy", PROXY)]);
    create(&request(HTTPS, "3.0"), &options);
    assert_route(PROXY, "");
    assert_version(CURL_HTTP_VERSION_2_0, false);
}

#[test]
fn test_http3_with_environment_proxy_falls_back_to_http2_when_supported() {
    let test = "http_version::test_http3_with_environment_proxy_falls_back_to_http2_when_supported";
    with_proxy_environment(test, &[("https_proxy", PROXY)], || {
        fake_version("7.88.0", HTTP_2_AND_3);
        create(&request(HTTPS, "3.0"), &multiplex(EAGER));
        assert_route(PROXY, "");
        assert_version(CURL_HTTP_VERSION_2_0, false);
    });
}

#[test]
fn test_http3_is_kept_when_environment_no_proxy_excludes_the_target() {
    let environment = [("https_proxy", PROXY), ("NO_PROXY", "example.com")];
    let test = "http_version::test_http3_is_kept_when_environment_no_proxy_excludes_the_target";
    with_proxy_environment(test, &environment, || {
        fake_version("7.88.0", HTTP_2_AND_3);
        assert_conf_version(
            &request(HTTPS, "3.0"),
            &PhpArray::new(),
            CURL_HTTP_VERSION_3,
        );
    });
}

#[test]
fn test_http3_with_effective_proxy_falls_back_to_http11_when_http2_is_unsupported() {
    fake_version("7.88.0", HTTP_3);
    create(
        &request(HTTPS, "3.0"),
        &proxy_array(&[("https", PROXY)], None),
    );
    assert_version(CURL_HTTP_VERSION_1_1, false);
    assert_tls_version(CURL_SSLVERSION_TLSv1_2);
}

#[test]
fn test_http3_with_matching_no_proxy_keeps_http3() {
    fake_version("7.88.0", HTTP_2_AND_3);
    let options = proxy_array(&[("https", PROXY)], Some(list(&["example.com"])));
    assert_conf_version(&request(HTTPS, "3.0"), &options, CURL_HTTP_VERSION_3);
}

#[test]
fn test_http3_with_matching_no_list_without_scheme_key_keeps_http3() {
    let test = "http_version::test_http3_with_matching_no_list_without_scheme_key_keeps_http3";
    with_proxy_environment(test, &[("https_proxy", PROXY)], || {
        fake_version("7.88.0", HTTP_2_AND_3);
        let options = proxy_array(&[], Some(list(&["example.com"])));
        assert_conf_version(&request(HTTPS, "3.0"), &options, CURL_HTTP_VERSION_3);
    });
}

#[test]
fn test_http3_with_empty_proxy_option_keeps_http3() {
    fake_version("7.88.0", HTTP_2_AND_3);
    assert_conf_version(&request(HTTPS, "3.0"), &proxy(""), CURL_HTTP_VERSION_3);
}

#[test]
fn test_http3_with_proxy_still_requires_http3_support_before_downgrade() {
    fake_version("7.88.0", CURL_VERSION_SSL);
    let options = proxy_array(&[("https", PROXY)], None);
    assert_refused(&request(HTTPS, "3.0"), &options, HTTP_3_SUPPORT);
}

/// `create()` throws an `InvalidArgumentException` for an HTTP/3 request.
#[track_caller]
fn assert_http3_invalid(options: &PhpArray, messages: &[&str]) {
    fake_version("7.88.0", HTTP_2_AND_3);
    for message in messages {
        let result = factory(3).create(&request(HTTPS, "3.0"), options);
        expect_thrown(result, INVALID_ARGUMENT, message);
    }
}

#[test]
fn test_http3_rejects_crypto_method_max_below_tls12() {
    let options = arr([("crypto_method_max", Value::Int(TLS_1_1))]);
    assert_http3_invalid(&options, &["HTTP/2 and HTTP/3 require TLS 1.2 or higher"]);
}

#[test]
fn test_http3_validates_crypto_method_invalid_method() {
    let options = arr([("crypto_method", Value::Int(123))]);
    let message = "Invalid crypto_method request option: unknown version provided";
    assert_http3_invalid(&options, &[message]);
}

#[test]
fn test_http3_rejects_raw_curl_ssl_version_option() {
    let options = raw(CURLOPT_SSLVERSION, CURL_SSLVERSION_TLSv1_2);
    assert_http3_invalid(&options, &["CURLOPT_SSLVERSION", "crypto_method_max"]);
}
