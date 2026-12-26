//! TLS versions, groups, keys and certificates.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use std::fs;
use std::path::PathBuf;

use guzzle_psr7::Request;
use php2rs_compatibility_tools::curl::constants::{
    CURL_SSLVERSION_DEFAULT, CURL_SSLVERSION_MAX_TLSv1_0, CURL_SSLVERSION_MAX_TLSv1_1,
    CURL_SSLVERSION_MAX_TLSv1_2, CURL_SSLVERSION_MAX_TLSv1_3, CURL_SSLVERSION_TLSv1_0,
    CURL_SSLVERSION_TLSv1_1, CURL_SSLVERSION_TLSv1_2, CURL_SSLVERSION_TLSv1_3, CURL_VERSION_HTTP3,
    CURL_VERSION_SSL, CURLOPT_PROXY, CURLOPT_SSL_EC_CURVES, CURLOPT_SSL_OPTIONS, CURLOPT_SSLCERT,
    CURLOPT_SSLCERTPASSWD, CURLOPT_SSLCERTTYPE, CURLOPT_SSLKEY, CURLOPT_SSLKEYPASSWD,
    CURLOPT_SSLKEYTYPE, CURLOPT_SSLVERSION, CURLSSLOPT_ALLOW_BEAST,
};
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::handler::curl_factory::CurlFactoryInterface as _;
use php2rs_guzzle_guzzle::handler::curl_version::{VersionInfo, set_version_info};
use php2rs_guzzle_guzzle::handler::tls_version::{
    STREAM_CRYPTO_METHOD_TLSV1_0_CLIENT as TLS_1_0, STREAM_CRYPTO_METHOD_TLSV1_1_CLIENT as TLS_1_1,
    STREAM_CRYPTO_METHOD_TLSV1_2_CLIENT as TLS_1_2, STREAM_CRYPTO_METHOD_TLSV1_3_CLIENT as TLS_1_3,
};
use rstest::rstest;

use super::create::assert_text;
use super::{
    REQUEST_EXCEPTION, URL, assert_invalid, create, create_on, curl, factory, raw, try_create,
};
use crate::support::{TempFile, arr, expect_thrown, list, std_class, strings};

const HTTPS: &str = "https://example.com";
const HTTP: &str = "http://example.com";
/// A file that is there, for `__FILE__`.
const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");

/// The `crypto_method` and `crypto_method_max` options.
fn versions(min: Option<i64>, max: Option<i64>) -> PhpArray {
    let mut options = PhpArray::new();
    if let Some(min) = min {
        options.insert("crypto_method", Value::Int(min));
    }
    if let Some(max) = max {
        options.insert("crypto_method_max", Value::Int(max));
    }
    options
}

#[track_caller]
fn assert_ssl_version(uri: &str, options: &PhpArray, expected: Option<i64>) {
    create(uri, options);
    assert_eq!(curl(CURLOPT_SSLVERSION), expected.map(Value::Int));
}

#[test]
fn test_defaults_https_to_tls12_minimum() {
    assert_ssl_version(HTTPS, &PhpArray::new(), Some(CURL_SSLVERSION_TLSv1_2));
}

#[test]
fn test_does_not_set_default_tls_minimum_for_http() {
    assert_ssl_version(HTTP, &PhpArray::new(), None);
}

#[test]
fn test_rejects_raw_curl_ssl_version_option() {
    let options = raw(CURLOPT_SSLVERSION, CURL_SSLVERSION_TLSv1_1);
    assert_invalid(
        HTTPS,
        &options,
        &["CURLOPT_SSLVERSION", "crypto_method_max"],
    );
}

const UNKNOWN_MIN: &str = "Invalid crypto_method request option: unknown version provided";

#[test]
fn test_validates_crypto_method_invalid_method() {
    assert_invalid(URL, &versions(Some(123), None), &[UNKNOWN_MIN]);
}

/// `['crypto_groups' => $groups]`.
fn groups(groups: &[&str]) -> PhpArray {
    arr([("crypto_groups", list(groups))])
}

/// The `crypto_groups` `['X25519MLKEM768']` and another option.
fn with_groups(name: &str, value: impl Into<Value>) -> PhpArray {
    let mut options = groups(&["X25519MLKEM768"]);
    options.insert(name, value.into());
    options
}

#[test]
fn test_validates_crypto_method_invalid_method_with_crypto_groups() {
    assert_invalid(HTTPS, &with_groups("crypto_method", 999), &[UNKNOWN_MIN]);
}

#[test]
fn test_adds_crypto_method_tls10() {
    assert_ssl_version(
        URL,
        &versions(Some(TLS_1_0), None),
        Some(CURL_SSLVERSION_TLSv1_0),
    );
}

#[test]
fn test_adds_crypto_method_tls11() {
    assert_ssl_version(
        URL,
        &versions(Some(TLS_1_1), None),
        Some(CURL_SSLVERSION_TLSv1_1),
    );
}

#[test]
fn test_adds_crypto_method_tls12() {
    assert_ssl_version(
        URL,
        &versions(Some(TLS_1_2), None),
        Some(CURL_SSLVERSION_TLSv1_2),
    );
}

#[test]
fn test_adds_crypto_method_tls13() {
    assert_ssl_version(
        URL,
        &versions(Some(TLS_1_3), None),
        Some(CURL_SSLVERSION_TLSv1_3),
    );
}

#[test]
fn test_crypto_method_tls13_throws_request_exception_on_unsupported_curl() {
    let result = create_on(&factory(3), "7.50.0", HTTPS, &versions(Some(TLS_1_3), None));
    let message = "TLS 1.3 not supported by your version of cURL";
    expect_thrown(result, REQUEST_EXCEPTION, message);
}

#[test]
fn test_adds_crypto_method_max_tls12_with_default_https_minimum() {
    let expected = CURL_SSLVERSION_TLSv1_2 | CURL_SSLVERSION_MAX_TLSv1_2;
    assert_ssl_version(HTTPS, &versions(None, Some(TLS_1_2)), Some(expected));
}

#[test]
fn test_adds_crypto_method_max_tls13_with_default_https_minimum() {
    let expected = CURL_SSLVERSION_TLSv1_2 | CURL_SSLVERSION_MAX_TLSv1_3;
    assert_ssl_version(HTTPS, &versions(None, Some(TLS_1_3)), Some(expected));
}

#[test]
fn test_rejects_default_https_min_when_crypto_method_max_is_below_tls12() {
    assert_invalid(
        HTTPS,
        &versions(None, Some(TLS_1_1)),
        &["crypto_method_max"],
    );
}

#[test]
fn test_allows_explicit_lower_min_with_lower_crypto_method_max() {
    let expected = CURL_SSLVERSION_TLSv1_0 | CURL_SSLVERSION_MAX_TLSv1_1;
    assert_ssl_version(
        HTTPS,
        &versions(Some(TLS_1_0), Some(TLS_1_1)),
        Some(expected),
    );
}

#[test]
fn test_allows_crypto_method_max_below_tls12_on_http11() {
    let expected = CURL_SSLVERSION_DEFAULT | CURL_SSLVERSION_MAX_TLSv1_0;
    assert_ssl_version(HTTP, &versions(None, Some(TLS_1_0)), Some(expected));
}

#[test]
fn test_rejects_crypto_method_max_unknown_integer() {
    let message = "Invalid crypto_method_max request option: unknown version provided";
    assert_invalid(URL, &versions(None, Some(123)), &[message]);
}

#[test]
fn test_rejects_explicit_crypto_method_max_lower_than_min() {
    let options = versions(Some(TLS_1_3), Some(TLS_1_2));
    assert_invalid(URL, &options, &["crypto_method_max"]);
}

/// `new Request('GET', $uri, [], null, $version)`.
fn request(uri: &str, version: &[u8]) -> Request {
    Request::new(b"GET", uri.as_bytes(), &PhpArray::new(), None, version).unwrap()
}

#[test]
fn test_rejects_http2_crypto_method_max_below_tls12() {
    let options = versions(None, Some(TLS_1_1));
    let result = factory(3).create(&request(URL, b"2.0"), &options);
    let message = "HTTP/2 and HTTP/3 require TLS 1.2 or higher";
    expect_thrown(result, "InvalidArgumentException", message);
}

#[test]
fn test_allows_http2_crypto_method_max_tls12() {
    let options = versions(None, Some(TLS_1_2));
    factory(3).create(&request(URL, b"2.0"), &options).unwrap();
    let expected = CURL_SSLVERSION_DEFAULT | CURL_SSLVERSION_MAX_TLSv1_2;
    assert_eq!(curl(CURLOPT_SSLVERSION), Some(Value::Int(expected)));
}

#[test]
fn test_adds_crypto_groups() {
    let mut options = groups(&[
        "X25519MLKEM768",
        "SecP256r1MLKEM768",
        "SecP384r1MLKEM1024",
        "MLKEM512",
        "MLKEM768",
        "MLKEM1024",
        "x25519",
        "x448",
        "secp256r1",
        "secp384r1",
        "secp521r1",
        "SECP384R1",
    ]);
    options.insert("crypto_method", Value::Int(TLS_1_2));
    assert_ssl_version(HTTPS, &options, Some(CURL_SSLVERSION_TLSv1_3));
    assert_text(
        CURLOPT_SSL_EC_CURVES,
        "X25519MLKEM768:SecP256r1MLKEM768:SecP384r1MLKEM1024:MLKEM512:MLKEM768:MLKEM1024:X25519:\
         X448:P-256:P-384:P-521",
    );
}

#[test]
fn test_crypto_groups_raise_the_default_https_minimum_to_tls13() {
    let options = groups(&["X25519MLKEM768"]);
    assert_ssl_version(HTTPS, &options, Some(CURL_SSLVERSION_TLSv1_3));
}

#[rstest]
#[case::string("X25519MLKEM768".into(), "a non-empty list of group names is required")]
#[case::empty_list(list(&[]), "a non-empty list of group names is required")]
#[case::non_string_group(
    Value::Array(PhpArray::list([Value::Int(29)])),
    "unknown group provided"
)]
#[case::unknown_group(list(&["X25519Kyber768Draft00"]), "unknown group provided")]
#[case::open_ssl_list_syntax(list(&["?X25519MLKEM768"]), "unknown group provided")]
fn test_validates_crypto_groups(#[case] groups: Value, #[case] message: &str) {
    let message = format!("Invalid crypto_groups request option: {message}");
    assert_invalid(URL, &arr([("crypto_groups", groups)]), &[&message]);
}

#[test]
fn test_rejects_crypto_groups_with_crypto_method_max_below_tls13() {
    let message = "Invalid crypto_method_max request option: crypto_groups requires TLS 1.3";
    assert_invalid(
        HTTPS,
        &with_groups("crypto_method_max", TLS_1_2),
        &[message],
    );
}

/// `crypto_groups` with a raw option.
#[track_caller]
fn assert_groups_conflict(option: i64, value: Value, message: &str) {
    let mut options = raw(option, value);
    options.insert("crypto_groups", list(&["X25519MLKEM768"]));
    assert_invalid(HTTPS, &options, &[message]);
}

#[test]
fn test_rejects_crypto_groups_with_raw_curl_ec_curves_option() {
    assert_groups_conflict(
        CURLOPT_SSL_EC_CURVES,
        Value::Null,
        "The CURLOPT_SSL_EC_CURVES cURL option cannot be combined with the \"crypto_groups\" \
         request option.",
    );
}

#[rstest]
#[case::beside_another_bit((CURLSSLOPT_ALLOW_BEAST | 64).into())]
#[case::numeric_string("64".into())]
fn test_rejects_crypto_groups_with_raw_curl_early_data_option(#[case] ssl_options: Value) {
    assert_groups_conflict(
        CURLOPT_SSL_OPTIONS,
        ssl_options,
        "The CURLSSLOPT_EARLYDATA bit of the CURLOPT_SSL_OPTIONS cURL option cannot be combined \
         with the \"crypto_groups\" request option.",
    );
}

#[rstest]
#[case::https(HTTPS, Some("X25519MLKEM768"))]
#[case::http(HTTP, None)]
fn test_crypto_groups_through_https_proxy_restrict_the_origin_only(
    #[case] uri: &str,
    #[case] curves: Option<&str>,
) {
    let proxy = "https://proxy.example.com:3128";
    create(uri, &with_groups("proxy", proxy));
    assert_text(CURLOPT_PROXY, proxy);
    assert_eq!(curl(CURLOPT_SSL_EC_CURVES), curves.map(Value::from));
}

/// libcurl with another TLS library.
fn tls_library(version: &str, features: i64, library: &str) {
    set_version_info(Some(Some(VersionInfo {
        version: version.to_owned(),
        features,
        ssl_version: library.to_owned(),
    })));
}

#[test]
fn test_crypto_groups_throw_request_exception_on_unsupported_curl() {
    tls_library("8.14.1", CURL_VERSION_SSL, "GnuTLS/3.8.9");
    // Without TLS there are no groups to restrict
    let options = with_groups("crypto_method", TLS_1_2);
    assert_ssl_version(HTTP, &options, Some(CURL_SSLVERSION_TLSv1_2));
    expect_thrown(
        try_create(HTTPS, &groups(&["X25519MLKEM768"])),
        REQUEST_EXCEPTION,
        "Invalid crypto_groups request option: TLS groups require PHP 8.2 or newer and libcurl \
         7.73.0 or newer built with OpenSSL 1.1.1 or newer",
    );
}

#[test]
fn test_crypto_groups_throw_request_exception_for_http3_on_unsupported_curl() {
    let features = CURL_VERSION_HTTP3 | CURL_VERSION_SSL;
    tls_library("8.15.0", features, "OpenSSL/3.5.0");
    let options = groups(&["X25519MLKEM768"]);
    expect_thrown(
        factory(3).create(&request(HTTPS, b"3.0"), &options),
        REQUEST_EXCEPTION,
        "Invalid crypto_groups request option: TLS groups require libcurl 8.16.0 or newer for \
         HTTP/3 requests",
    );
}

/// `[$path, $password]` as an option.
fn pair(name: &str, values: &[&str]) -> PhpArray {
    arr([(name, list(values))])
}

#[test]
fn test_validates_ssl_key() {
    let options = strings(&[("ssl_key", "/does/not/exist")]);
    let message = "SSL private key not found: /does/not/exist";
    assert_invalid(URL, &options, &[message]);
}

#[test]
fn test_adds_ssl_key() {
    create(URL, &strings(&[("ssl_key", FILE)]));
    assert_text(CURLOPT_SSLKEY, FILE);
}

#[test]
fn test_adds_ssl_key_with_password() {
    create(URL, &pair("ssl_key", &[FILE, "test"]));
    assert_text(CURLOPT_SSLKEY, FILE);
    assert_text(CURLOPT_SSLKEYPASSWD, "test");
}

#[test]
fn test_adds_ssl_key_when_using_array_syntax_but_no_password() {
    create(URL, &pair("ssl_key", &[FILE]));
    assert_text(CURLOPT_SSLKEY, FILE);
}

#[test]
fn test_adds_ssl_key_type() {
    create(URL, &strings(&[("ssl_key", FILE), ("ssl_key_type", "pem")]));
    assert_text(CURLOPT_SSLKEYTYPE, "PEM");
}

#[test]
fn test_allows_engine_ssl_key_identifiers() {
    let options = strings(&[("ssl_key", "engine-key-id"), ("ssl_key_type", "ENG")]);
    create(URL, &options);
    assert_text(CURLOPT_SSLKEY, "engine-key-id");
    assert_text(CURLOPT_SSLKEYTYPE, "ENG");
}

#[rstest]
#[case(list(&[]))]
#[case("".into())]
#[case(false.into())]
fn test_validates_ssl_key_type(#[case] kind: Value) {
    let message = "ssl_key_type must be a non-empty string";
    assert_invalid(URL, &arr([("ssl_key_type", kind)]), &[message]);
}

#[rstest]
#[case(list(&[]))]
#[case(Value::Array(strings(&[("passphrase", "test")])))]
#[case(Value::Array(PhpArray::list([std_class(), "test".into()])))]
#[case(Value::Array(PhpArray::list([FILE.into(), std_class()])))]
#[case(std_class())]
fn test_validates_ssl_key_option_shape(#[case] key: Value) {
    assert_invalid(
        HTTP,
        &arr([("ssl_key", key)]),
        &["Invalid ssl_key request option"],
    );
}

#[test]
fn test_validates_cert() {
    let options = strings(&[("cert", "/does/not/exist")]);
    let message = "SSL certificate not found: /does/not/exist";
    assert_invalid(URL, &options, &[message]);
}

#[test]
fn test_adds_cert() {
    create(URL, &strings(&[("cert", FILE)]));
    assert_text(CURLOPT_SSLCERT, FILE);
}

#[test]
fn test_adds_cert_with_password() {
    create(URL, &pair("cert", &[FILE, "test"]));
    assert_text(CURLOPT_SSLCERT, FILE);
    assert_text(CURLOPT_SSLCERTPASSWD, "test");
}

#[test]
fn test_adds_cert_with_array_path_only() {
    let easy = create(HTTP, &pair("cert", &[FILE]));
    assert!(easy.lock().handle.is_some());
}

#[test]
fn test_adds_cert_type() {
    create(URL, &strings(&[("cert", FILE), ("cert_type", "p12")]));
    assert_text(CURLOPT_SSLCERTTYPE, "P12");
}

#[rstest]
#[case(list(&[]))]
#[case("".into())]
#[case(false.into())]
fn test_validates_cert_type(#[case] kind: Value) {
    let message = "cert_type must be a non-empty string";
    assert_invalid(URL, &arr([("cert_type", kind)]), &[message]);
}

#[rstest]
#[case(list(&[]))]
#[case(Value::Array(strings(&[("passphrase", "test")])))]
#[case(Value::Array(PhpArray::list([std_class(), "test".into()])))]
#[case(Value::Array(PhpArray::list([FILE.into(), std_class()])))]
#[case(std_class())]
fn test_validates_cert_option_shape(#[case] cert: Value) {
    assert_invalid(
        HTTP,
        &arr([("cert", cert)]),
        &["Invalid cert request option"],
    );
}

/// A certificate file with an extension, removed when dropped.
struct CertFile(PathBuf);

impl CertFile {
    fn new(extension: &str) -> Self {
        let name = TempFile::new();
        let path = PathBuf::from(format!("{}.{extension}", name.path()));
        fs::write(&path, "").unwrap();
        Self(path)
    }

    fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for CertFile {
    fn drop(&mut self) {
        // It may be gone already
        let _ = fs::remove_file(&self.0);
    }
}

#[test]
fn test_adds_der_cert() {
    let file = CertFile::new("der");
    create(URL, &strings(&[("cert", file.path())]));
    assert_text(CURLOPT_SSLCERTTYPE, "DER");
}

#[test]
fn test_explicit_cert_type_overrides_cert_extension() {
    let file = CertFile::new("der");
    create(
        URL,
        &strings(&[("cert", file.path()), ("cert_type", "PEM")]),
    );
    assert_text(CURLOPT_SSLCERTTYPE, "PEM");
}

#[test]
fn test_adds_p12_cert() {
    let file = CertFile::new("p12");
    create(URL, &strings(&[("cert", file.path())]));
    assert_text(CURLOPT_SSLCERTTYPE, "P12");
}
