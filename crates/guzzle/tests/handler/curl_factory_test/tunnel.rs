//! Which requests may use the connections of a proxy tunnel.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use guzzle_psr7::Request;
use php2rs_compatibility_tools::curl::constants::{
    CURL_VERSION_SSL, CURLHEADER_SEPARATE, CURLOPT_CONNECT_TO, CURLOPT_FORBID_REUSE,
    CURLOPT_FRESH_CONNECT, CURLOPT_HEADEROPT, CURLOPT_HTTPHEADER, CURLOPT_HTTPPROXYTUNNEL,
    CURLOPT_PROXY, CURLOPT_PROXY_KEYPASSWD, CURLOPT_PROXY_SSLKEY, CURLOPT_PROXY_TLSAUTH_PASSWORD,
    CURLOPT_PROXYHEADER, CURLOPT_PROXYTYPE, CURLOPT_PROXYUSERPWD, CURLPROXY_SOCKS5,
};
use php2rs_compatibility_tools::curl::curl_share_init;
use php2rs_compatibility_tools::value::{PhpArray, PhpObject, PhpString, Value};
use php2rs_guzzle_guzzle::handler::curl_factory::internals::{
    requires_fresh_connection, tunnel_signature,
};
use php2rs_guzzle_guzzle::handler::curl_factory::{
    CurlFactory, CurlFactoryInterface as _, ShareHandle,
};
use php2rs_guzzle_guzzle::handler::curl_functions::{Capture, capture};
use php2rs_guzzle_guzzle::handler::curl_share_handle_state::CurlShareHandleState;
use php2rs_guzzle_guzzle::transport_sharing;
use rstest::rstest;

use super::proxy::{proxy, proxy_array};
use super::{
    INVALID_ARGUMENT, REQUEST_EXCEPTION, URL, assert_invalid, conf, create_on, create_request_on,
    curl, curl_version, factory, raw, raw_options,
};
use crate::support::{arr, expect_thrown, get, list, new_request};

const HTTPS: &str = "https://example.com";
const HTTP: &str = "http://example.com";
const PROXY: &str = "http://proxy.example.com:8080";
const PROXY_WITH_CREDENTIALS: &str = "http://username:password@proxy.example.com:8080";
const SOCKS: &str = "socks5://proxy.example.com:1080";
const SOCKS_WITH_CREDENTIALS: &str = "socks5://username:password@proxy.example.com:1080";
const CREDENTIAL: &str = "Basic dXNlcm5hbWU6cGFzc3dvcmQ=";
const CREDENTIAL_LINE: &str = "Proxy-Authorization: Basic dXNlcm5hbWU6cGFzc3dvcmQ=";

/// `['proxy' => $proxy, 'curl' => [...]]`.
fn with_curl(address: &str, options: Vec<(i64, Value)>) -> PhpArray {
    let mut options = raw_options(options);
    options.insert("proxy", Value::from(address));
    options
}

/// A `GET` request with `Proxy-Authorization` values.
pub(super) fn with_authorization(uri: &str, values: &[&str]) -> Request {
    let headers = arr([("Proxy-Authorization", list(values))]);
    Request::new(b"GET", uri.as_bytes(), &headers, None, b"1.1").unwrap()
}

/// `self::createOnFactory(...)->proxyTunnelSignature`.
#[track_caller]
fn signature(version: &str, uri: &str, options: &PhpArray) -> Option<PhpString> {
    let easy = create_on(&factory(3), version, uri, options).unwrap();
    let easy = easy.lock();
    easy.proxy_tunnel_signature.clone()
}

/// `self::computeProxyTunnelSignature($version, $uri, $conf)`.
fn compute_signature(version: &str, uri: &str, options: Vec<(i64, Value)>) -> Option<PhpString> {
    curl_version(version, 0);
    tunnel_signature(&get(uri), &conf(options)).unwrap()
}

#[track_caller]
fn assert_reuse_options(expected: Option<&Value>) {
    assert_eq!(curl(CURLOPT_FRESH_CONNECT).as_ref(), expected);
    assert_eq!(curl(CURLOPT_FORBID_REUSE).as_ref(), expected);
}

/// The connection is neither an old one nor used again.
#[track_caller]
fn assert_fresh() {
    assert_reuse_options(Some(&Value::Bool(true)));
}

#[track_caller]
fn assert_separate() {
    let separate = Some(Value::Int(CURLHEADER_SEPARATE));
    assert_eq!(curl(CURLOPT_HEADEROPT), separate);
}

/// Whether a header list of the captured options has a line.
#[track_caller]
fn has_line(option: i64, line: &str) -> bool {
    let Some(Value::Array(lines)) = curl(option) else {
        panic!("no list");
    };
    lines.values().any(|value| *value == Value::from(line))
}

/// `[CURLOPT_CONNECT_TO => ['example.com:80:backend.example.com:80']]`.
fn connect_to() -> (i64, Value) {
    let entry = "example.com:80:backend.example.com:80";
    (CURLOPT_CONNECT_TO, list(&[entry]))
}

fn credentials(value: &str) -> (i64, Value) {
    (CURLOPT_PROXYUSERPWD, value.into())
}

#[rstest]
#[case::auth_https_proxy_affected_curl("8.19.0", HTTPS, proxy(PROXY_WITH_CREDENTIALS), true)]
#[case::auth_https_proxy_fixed_curl("8.20.0", HTTPS, proxy(PROXY_WITH_CREDENTIALS), true)]
#[case::curl_proxy_credentials_affected_curl(
    "8.19.0", HTTPS, with_curl(PROXY, vec![credentials("username:password")]), true
)]
#[case::curl_proxy_credentials_fixed_curl(
    "8.20.0", HTTPS, with_curl(PROXY, vec![credentials("username:password")]), true
)]
#[case::anonymous_tunnel_affected_curl("8.19.0", HTTPS, proxy(PROXY), true)]
#[case::anonymous_tunnel_fixed_curl("8.20.0", HTTPS, proxy(PROXY), true)]
#[case::plain_http_proxy_request("8.19.0", HTTP, proxy(PROXY_WITH_CREDENTIALS), false)]
#[case::socks_proxy("8.19.0", HTTPS, proxy(SOCKS_WITH_CREDENTIALS), false)]
#[case::auth_socks_proxy_affected_curl("7.68.0", HTTPS, proxy(SOCKS_WITH_CREDENTIALS), true)]
#[case::auth_socks_proxy_fixed_curl("7.69.0", HTTPS, proxy(SOCKS_WITH_CREDENTIALS), false)]
#[case::anonymous_socks_proxy_affected_curl("7.68.0", HTTPS, proxy(SOCKS), true)]
#[case::http_target_socks_proxy_affected_curl("7.68.0", HTTP, proxy(SOCKS_WITH_CREDENTIALS), true)]
#[case::auth_socks4a_proxy_affected_curl(
    "7.68.0",
    HTTPS,
    proxy("socks4a://username:password@proxy.example.com:1080"),
    true
)]
#[case::auth_socks5h_proxy_affected_curl(
    "7.68.0",
    HTTPS,
    proxy("socks5h://username:password@proxy.example.com:1080"),
    true
)]
#[case::socks4_proxy_affected_curl("7.68.0", HTTPS, proxy("socks4://proxy.example.com:1080"), true)]
#[case::no_proxy_match(
    "8.19.0",
    HTTPS,
    proxy_array(&[("https", PROXY_WITH_CREDENTIALS)], Some(list(&["example.com"]))),
    false
)]
#[case::connect_to_http_tunnel_auth_proxy_url_affected_curl(
    "8.19.0", HTTP, with_curl(PROXY_WITH_CREDENTIALS, vec![connect_to()]), true
)]
#[case::connect_to_http_tunnel_curl_credentials_affected_curl(
    "8.19.0",
    HTTP,
    with_curl(PROXY, vec![connect_to(), credentials("username:password")]),
    true
)]
#[case::connect_to_http_tunnel_anonymous_affected_curl(
    "8.19.0", HTTP, with_curl(PROXY, vec![connect_to()]), true
)]
#[case::connect_to_http_tunnel_fixed_curl(
    "8.20.0", HTTP, with_curl(PROXY_WITH_CREDENTIALS, vec![connect_to()]), true
)]
#[case::connect_to_socks_proxy_stays_out(
    "8.19.0", HTTP, with_curl(SOCKS_WITH_CREDENTIALS, vec![connect_to()]), false
)]
fn test_computes_proxy_tunnel_signature_by_channel(
    #[case] version: &str,
    #[case] uri: &str,
    #[case] options: PhpArray,
    #[case] sectioned: bool,
) {
    assert_eq!(signature(version, uri, &options).is_some(), sectioned);
    // Isolation is achieved by pool ownership, not per handle
    assert_reuse_options(None);
}

#[test]
fn test_socks_proxy_credentials_change_socks_proxy_signature_on_affected_curl_version() {
    let sign = |address| signature("7.68.0", HTTPS, &proxy(address));
    let one = sign("socks5://username:one@proxy.example.com:1080");
    let two = sign("socks5://username:two@proxy.example.com:1080");
    let anonymous = sign(SOCKS);
    let stable = sign("socks5://username:one@proxy.example.com:1080");
    assert!(one.is_some() && two.is_some() && anonymous.is_some());
    assert_ne!(one, two);
    assert_ne!(one, anonymous);
    assert_eq!(one, stable);
}

#[test]
fn test_curl_socks_proxy_credentials_change_socks_proxy_signature_on_affected_curl_version() {
    let anonymous = signature("7.68.0", HTTPS, &proxy(SOCKS));
    let options = with_curl(SOCKS, vec![credentials("username:password")]);
    let credentialed = signature("7.68.0", HTTPS, &options);
    assert!(credentialed.is_some());
    assert_ne!(anonymous, credentialed);
}

/// `MutableStringableCredential`, whose value and calls are static.
#[derive(Debug)]
struct MutableStringableCredential {
    value: Mutex<&'static str>,
    calls: AtomicUsize,
}

impl MutableStringableCredential {
    const fn new(value: &'static str) -> Self {
        Self {
            value: Mutex::new(value),
            calls: AtomicUsize::new(0),
        }
    }
}

/// The object that refers to the static data.
#[derive(Debug)]
struct Credential(&'static MutableStringableCredential);

impl PhpObject for Credential {
    fn class(&self) -> &'static str {
        "GuzzleHttp\\Tests\\Handler\\MutableStringableCredential"
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn to_php_string(&self) -> Option<PhpString> {
        self.0.calls.fetch_add(1, Ordering::Relaxed);
        Some(PhpString::from(*self.0.value.lock().unwrap()))
    }
}

/// The options with a credential object for a proxy.
fn stringable(address: &str, credential: &'static MutableStringableCredential) -> PhpArray {
    let credential = Value::new_object(Credential(credential));
    with_curl(address, vec![(CURLOPT_PROXYUSERPWD, credential)])
}

#[test]
fn test_stringable_proxy_credential_is_normalized_once_before_signature_computation() {
    static CREDENTIAL: MutableStringableCredential =
        MutableStringableCredential::new("username:one");
    let signature = signature("8.19.0", HTTPS, &stringable(PROXY, &CREDENTIAL));
    assert_eq!(
        curl(CURLOPT_PROXYUSERPWD),
        Some(Value::from("username:one"))
    );
    assert_eq!(CREDENTIAL.calls.load(Ordering::Relaxed), 1);
    assert!(signature.is_some());
}

#[test]
fn test_stringable_proxy_credential_value_changes_proxy_tunnel_signature_on_affected_curl_version()
{
    static CREDENTIAL: MutableStringableCredential = MutableStringableCredential::new("");
    let sign = |value| {
        *CREDENTIAL.value.lock().unwrap() = value;
        signature("8.19.0", HTTPS, &stringable(PROXY, &CREDENTIAL))
    };
    let one = sign("username:one");
    let two = sign("username:two");
    let stable = sign("username:one");
    assert!(one.is_some() && two.is_some());
    assert_ne!(one, two);
    assert_eq!(one, stable);
}

#[test]
fn test_stringable_socks_proxy_credential_value_changes_socks_signature_on_affected_curl_version() {
    static CREDENTIAL: MutableStringableCredential = MutableStringableCredential::new("");
    let sign = |value| {
        *CREDENTIAL.value.lock().unwrap() = value;
        signature("7.68.0", HTTPS, &stringable(SOCKS, &CREDENTIAL))
    };
    let one = sign("username:one");
    let two = sign("username:two");
    assert!(one.is_some() && two.is_some());
    assert_ne!(one, two);
}

/// A proxy of the SOCKS type has a signature with libcurl 7.68.0.
#[track_caller]
fn assert_socks_type(uri: &str, address: &str) {
    let options = vec![
        (CURLOPT_PROXY, address.into()),
        (CURLOPT_PROXYTYPE, CURLPROXY_SOCKS5.into()),
    ];
    assert!(compute_signature("7.68.0", uri, options).is_some());
}

#[test]
fn test_schemeless_socks_proxy_sections_by_proxy_type_on_affected_curl_version() {
    assert_socks_type(HTTPS, "proxy.example.com:1080");
}

#[test]
fn test_http_scheme_socks_proxy_type_sections_as_socks_on_affected_curl_version() {
    assert_socks_type(HTTP, "http://proxy.example.com:1080");
}

#[test]
fn test_sections_authenticated_http_proxy_tunnel_on_affected_curl_version() {
    let tunnel = vec![(CURLOPT_HTTPPROXYTUNNEL, true.into())];
    let options = with_curl(PROXY_WITH_CREDENTIALS, tunnel);
    assert!(signature("8.19.0", HTTP, &options).is_some());
}

/// A literal `Proxy-Authorization` line for the proxy.
fn proxy_header(line: &str) -> (i64, Value) {
    (CURLOPT_PROXYHEADER, list(&[line]))
}

#[test]
fn test_sections_proxy_authorization_header_even_on_fixed_curl_version() {
    let options = with_curl(PROXY, vec![proxy_header(CREDENTIAL_LINE)]);
    assert!(signature("8.20.0", HTTPS, &options).is_some());
}

#[test]
fn test_sections_connect_to_proxy_authorization_header_even_on_fixed_curl_version() {
    let options = with_curl(PROXY, vec![connect_to(), proxy_header(CREDENTIAL_LINE)]);
    assert!(signature("8.20.0", HTTP, &options).is_some());
}

/// The line changes nothing about who owns the tunnel.
#[track_caller]
fn assert_delegated(line: &str) {
    let delegated = signature("8.20.0", HTTPS, &proxy(PROXY));
    assert!(delegated.is_some());
    let options = with_curl(PROXY, vec![proxy_header(line)]);
    assert_eq!(signature("8.20.0", HTTPS, &options), delegated);
}

#[test]
fn test_unrelated_proxy_header_uses_delegated_owner_on_fixed_curl_version() {
    assert_delegated("X-Proxy-Header: value");
}

#[test]
fn test_empty_proxy_authorization_header_uses_delegated_owner_on_fixed_curl_version() {
    assert_delegated("Proxy-Authorization:");
}

#[test]
fn test_delegated_proxy_tunnel_owner_is_distinct_from_literal_proxy_authorization_owner() {
    let delegated = signature("8.20.0", HTTPS, &proxy(PROXY_WITH_CREDENTIALS));
    let anonymous = signature("8.20.0", HTTPS, &proxy(PROXY));
    let options = with_curl(PROXY, vec![proxy_header(CREDENTIAL_LINE)]);
    let literal = signature("8.20.0", HTTPS, &options);
    assert!(delegated.is_some());
    assert_eq!(delegated, anonymous);
    assert_ne!(delegated, literal);
}

#[test]
fn test_managed_proxy_authorization_uses_proxy_only_channel_for_http_proxy() {
    let request = with_authorization(HTTP, &[CREDENTIAL]);
    create_request_on(&factory(3), "7.37.0", &request, &proxy(PROXY)).unwrap();
    assert!(!has_line(CURLOPT_HTTPHEADER, CREDENTIAL_LINE));
    assert!(has_line(CURLOPT_PROXYHEADER, CREDENTIAL_LINE));
    assert_separate();
}

#[test]
fn test_managed_proxy_authorization_header_sections_tunnel_even_on_fixed_curl() {
    let sign = |credential| {
        let request = with_authorization(HTTPS, &[credential]);
        let easy = create_request_on(&factory(3), "8.20.0", &request, &proxy(PROXY)).unwrap();
        let easy = easy.lock();
        easy.proxy_tunnel_signature.clone()
    };
    let first = sign("Basic dXNlcjpvbmU=");
    let second = sign("Basic dXNlcjp0d28=");
    assert!(first.is_some() && second.is_some());
    assert_ne!(first, second);
}

#[test]
fn test_proxy_header_separation_is_set_for_existing_proxy_header() {
    let header = proxy_header("X-Proxy-Header: value");
    let options = with_curl(PROXY, vec![header.clone()]);
    create_on(&factory(3), "7.37.0", HTTP, &options).unwrap();
    assert_eq!(curl(CURLOPT_PROXYHEADER), Some(header.1));
    assert_separate();
}

#[test]
fn test_proxy_header_separation_is_set_for_connect_tunnel_without_proxy_header() {
    create_on(&factory(3), "7.54.0", HTTPS, &proxy(PROXY)).unwrap();
    assert_separate();
}

#[test]
fn test_managed_proxy_authorization_appends_after_existing_proxy_headers() {
    let request = with_authorization(HTTP, &["Basic dXNlcjpvbmU=", "Basic dXNlcjp0d28="]);
    let options = with_curl(PROXY, vec![proxy_header("X-Proxy-Header: value")]);
    create_request_on(&factory(3), "7.37.0", &request, &options).unwrap();
    let expected = list(&[
        "X-Proxy-Header: value",
        "Proxy-Authorization: Basic dXNlcjpvbmU=",
        "Proxy-Authorization: Basic dXNlcjp0d28=",
    ]);
    assert_eq!(curl(CURLOPT_PROXYHEADER), Some(expected));
}

#[test]
fn test_multiple_managed_proxy_authorization_values_keep_order_and_preserve_empty_values() {
    let values = ["Basic dXNlcjpvbmU=", "", "Basic dXNlcjp0d28="];
    let request = with_authorization(HTTP, &values);
    create_request_on(&factory(3), "7.37.0", &request, &proxy(PROXY)).unwrap();
    let lines = [
        "Proxy-Authorization: Basic dXNlcjpvbmU=",
        "Proxy-Authorization;",
        "Proxy-Authorization: Basic dXNlcjp0d28=",
    ];
    assert_eq!(curl(CURLOPT_PROXYHEADER), Some(list(&lines)));
    for line in lines {
        assert!(!has_line(CURLOPT_HTTPHEADER, line));
    }
}

/// `new CurlFactory(3, $mode, curl_share_init())`.
fn opaque(mode: &str) -> CurlFactory {
    capture(Capture::default());
    let share = Some(ShareHandle::Handle(curl_share_init().unwrap()));
    CurlFactory::with_share(3, &Value::from(mode), share).unwrap()
}

#[test]
fn test_supported_proxy_authorization_conflicts_with_persistent_require_when_routed() {
    let request = with_authorization(HTTPS, &[CREDENTIAL]);
    let factory = opaque(transport_sharing::PERSISTENT_REQUIRE);
    let result = create_request_on(&factory, "7.54.0", &request, &proxy(PROXY));
    expect_thrown(result, INVALID_ARGUMENT, "fresh proxy tunnel connection");
}

#[test]
fn test_supported_proxy_authorization_without_tunnel_is_accepted_under_persistent_require() {
    let request = with_authorization(HTTP, &[CREDENTIAL]);
    let factory = opaque(transport_sharing::PERSISTENT_REQUIRE);
    let easy = create_request_on(&factory, "7.37.0", &request, &proxy(PROXY)).unwrap();
    assert_eq!(easy.lock().proxy_tunnel_signature, None);
    assert!(has_line(CURLOPT_PROXYHEADER, CREDENTIAL_LINE));
    assert_reuse_options(None);
}

const NO_SEPARATION: &str =
    "Proxy headers require libcurl 7.37.0 or newer built with proxy header separation support.";

#[test]
fn test_rejects_raw_only_proxy_header_option_without_separation_support() {
    let options = with_curl(PROXY, vec![proxy_header("X-Proxy-Header: value")]);
    let result = create_on(&factory(3), "7.36.0", HTTP, &options);
    expect_thrown(result, REQUEST_EXCEPTION, NO_SEPARATION);
}

#[test]
fn test_raw_header_opt_is_rejected() {
    let messages = [
        "CURLOPT_HEADEROPT",
        "outside the built-in cURL handlers' allow-list",
    ];
    assert_invalid(URL, &raw(CURLOPT_HEADEROPT, CURLHEADER_SEPARATE), &messages);
}

#[test]
fn test_proxy_authorization_header_order_affects_signature() {
    let sign = |lines: [&str; 2]| {
        let options = vec![
            (CURLOPT_PROXY, PROXY.into()),
            (CURLOPT_PROXYHEADER, list(&lines)),
        ];
        compute_signature("8.20.0", HTTPS, options)
    };
    let one = "Proxy-Authorization: Basic dXNlcjpvbmU=";
    let two = "Proxy-Authorization: Basic dXNlcjp0d28=";
    let first = sign([one, two]);
    assert!(first.is_some());
    assert_ne!(first, sign([two, one]));
}

#[test]
fn test_empty_psr_proxy_authorization_header_uses_proxy_only_control_field() {
    let request = new_request("GET", HTTPS, &[("Proxy-Authorization", "")], None);
    let easy = create_request_on(&factory(3), "8.20.0", &request, &proxy(PROXY)).unwrap();
    let line = "Proxy-Authorization;";
    assert!(!has_line(CURLOPT_HTTPHEADER, line));
    assert_eq!(curl(CURLOPT_PROXYHEADER), Some(list(&[line])));
    assert_separate();
    assert_reuse_options(None);
    // The same owner as a proxy without authentication
    let unauthenticated = signature("8.20.0", HTTPS, &proxy(PROXY));
    assert_eq!(easy.lock().proxy_tunnel_signature, unauthenticated);
}

#[test]
fn test_rejects_empty_psr_proxy_authorization_header_without_separation_support() {
    let request = new_request("GET", HTTP, &[("Proxy-Authorization", "")], None);
    let result = create_request_on(&factory(3), "7.36.0", &request, &proxy(""));
    expect_thrown(result, REQUEST_EXCEPTION, NO_SEPARATION);
}

#[test]
fn test_non_array_proxy_header_throws_when_managed_header_would_append() {
    let options = with_curl(PROXY, vec![(CURLOPT_PROXYHEADER, "not-an-array".into())]);
    let request = with_authorization(HTTP, &[CREDENTIAL]);
    expect_thrown(
        create_request_on(&factory(3), "7.37.0", &request, &options),
        INVALID_ARGUMENT,
        "CURLOPT_PROXYHEADER must be an array when a Proxy-Authorization request header is \
         routed to the proxy header channel.",
    );
}

#[test]
fn test_reuses_idle_handle_for_same_proxy_tunnel_signature() {
    let factory = factory(3);
    let options = proxy(PROXY_WITH_CREDENTIALS);
    let first = create_on(&factory, "8.19.0", HTTPS, &options).unwrap();
    let pooled = first.lock().handle.clone();
    factory.release(&first).unwrap();
    let second = create_on(&factory, "8.19.0", HTTPS, &options).unwrap();
    assert!(pooled.is_some());
    assert_eq!(second.lock().handle, pooled);
}

#[test]
fn test_first_proxy_tunnel_owner_reuses_pooled_handle_without_purging() {
    let factory = factory(3);
    let direct = create_on(&factory, "8.19.0", HTTPS, &PhpArray::new()).unwrap();
    let pooled = direct.lock().handle.clone();
    factory.release(&direct).unwrap();
    let options = proxy(PROXY_WITH_CREDENTIALS);
    let tunnel = create_on(&factory, "8.19.0", HTTPS, &options).unwrap();
    assert!(pooled.is_some());
    assert_eq!(tunnel.lock().handle, pooled);
}

#[test]
fn test_purges_idle_handles_when_proxy_tunnel_owner_changes() {
    let factory = factory(3);
    let one = proxy("http://user1:pass1@proxy.example.com:8080");
    let first = create_on(&factory, "8.19.0", HTTPS, &one).unwrap();
    factory.release(&first).unwrap();
    assert_eq!(factory.idle_handles(), 1);
    let two = proxy("http://user2:pass2@proxy.example.com:8080");
    let second = create_on(&factory, "8.19.0", HTTPS, &two).unwrap();
    assert_eq!(factory.idle_handles(), 0);
    factory.release(&second).unwrap();
    assert_eq!(factory.idle_handles(), 1);
}

#[test]
fn test_release_drops_handle_from_superseded_owner() {
    let factory = factory(3);
    let [a, b] = [
        "http://a:a@proxy.example.com:8080",
        "http://b:b@proxy.example.com:8080",
    ]
    .map(|address| create_on(&factory, "8.19.0", HTTPS, &proxy(address)).unwrap());
    factory.release(&a).unwrap();
    assert_eq!(factory.idle_handles(), 0);
    factory.release(&b).unwrap();
    assert_eq!(factory.idle_handles(), 1);
}

/// A request of a factory with a share handle has no signature.
#[track_caller]
fn create_shared(version: &str, uri: &str, options: &PhpArray) {
    let factory = opaque(transport_sharing::HANDLER_PREFER);
    let easy = create_on(&factory, version, uri, options).unwrap();
    assert_eq!(easy.lock().proxy_tunnel_signature, None);
}

fn reuse_options() -> Vec<(i64, Value)> {
    vec![
        (CURLOPT_FRESH_CONNECT, false.into()),
        (CURLOPT_FORBID_REUSE, false.into()),
    ]
}

#[test]
fn test_share_handle_uses_blanket_force_fresh_for_authenticated_proxy() {
    create_shared("8.19.0", HTTPS, &proxy(PROXY_WITH_CREDENTIALS));
    assert_fresh();
}

#[test]
fn test_share_handle_uses_blanket_force_fresh_for_authenticated_socks_proxy_on_affected_curl_version()
 {
    create_shared("7.68.0", HTTP, &proxy(SOCKS_WITH_CREDENTIALS));
    assert_fresh();
}

#[test]
fn test_share_handle_uses_blanket_force_fresh_for_anonymous_socks_proxy_on_affected_curl_version() {
    create_shared("7.68.0", HTTPS, &with_curl(SOCKS, reuse_options()));
    assert_fresh();
}

#[test]
fn test_share_handle_skips_blanket_force_fresh_for_socks_proxy_on_fixed_curl_version() {
    create_shared("7.69.0", HTTPS, &proxy(SOCKS_WITH_CREDENTIALS));
    assert_reuse_options(None);
}

#[rstest]
#[case::https_origin_at_the_capability_floor("7.57.0", HTTPS, PROXY, vec![])]
#[case::https_origin_on_modern_libcurl("8.21.0", HTTPS, PROXY, vec![])]
#[case::explicit_tunnel_option(
    "8.21.0", HTTP, PROXY, vec![(CURLOPT_HTTPPROXYTUNNEL, true.into())]
)]
#[case::connect_to_tunnel(
    "8.21.0",
    HTTP,
    PROXY,
    vec![(CURLOPT_CONNECT_TO, list(&["example.com:80:backend.example.com:8080"]))]
)]
#[case::authenticated_tunnel_below_the_credential_floor(
    "7.56.1", HTTPS, PROXY_WITH_CREDENTIALS, vec![]
)]
fn test_opaque_share_handle_forces_fresh_proxy_tunnels(
    #[case] version: &str,
    #[case] uri: &str,
    #[case] address: &str,
    #[case] mut options: Vec<(i64, Value)>,
) {
    options.extend(reuse_options());
    create_shared(version, uri, &with_curl(address, options));
    assert_fresh();
}

#[rstest]
#[case::anonymous_tunnel_below_the_capability_floor("7.56.1", HTTPS, PROXY)]
#[case::direct_request("8.21.0", HTTPS, "")]
#[case::non_tunnel_forward_proxy("8.21.0", HTTP, PROXY)]
#[case::authenticated_tunnel_on_credential_aware_libcurl("8.20.0", HTTPS, PROXY_WITH_CREDENTIALS)]
fn test_opaque_share_handle_leaves_other_routes_untouched(
    #[case] version: &str,
    #[case] uri: &str,
    #[case] address: &str,
) {
    create_shared(version, uri, &proxy(address));
    assert_reuse_options(None);
}

/// A factory with Guzzle's own share handle.
fn trusted(mode: &str) -> CurlFactory {
    capture(Capture::default());
    curl_version("8.21.0", CURL_VERSION_SSL);
    let state = CurlShareHandleState::from_option(&Value::from(mode)).unwrap();
    let state = state.unwrap();
    let mode = Value::from(state.mode);
    CurlFactory::with_share(3, &mode, Some(ShareHandle::State(state))).unwrap()
}

#[rstest]
#[case::handler_prefer(transport_sharing::HANDLER_PREFER)]
#[case::handler_require(transport_sharing::HANDLER_REQUIRE)]
fn test_handler_share_state_retains_anonymous_proxy_tunnel_reuse(#[case] mode: &str) {
    create_on(&trusted(mode), "8.21.0", HTTPS, &proxy(PROXY)).unwrap();
    assert_reuse_options(None);
}

#[test]
fn test_handler_share_state_keeps_authenticated_proxy_tunnel_safeguards() {
    let factory = trusted(transport_sharing::HANDLER_PREFER);
    create_on(&factory, "8.19.0", HTTPS, &proxy(PROXY_WITH_CREDENTIALS)).unwrap();
    assert_fresh();
}

#[test]
fn test_handler_share_state_still_forces_fresh_socks_proxy_on_affected_curl_version() {
    let factory = trusted(transport_sharing::HANDLER_PREFER);
    create_on(&factory, "7.68.0", HTTPS, &proxy(SOCKS)).unwrap();
    assert_fresh();
}

#[test]
fn test_rejects_share_handle_state_with_mismatched_sharing_mode() {
    let sharing = Value::from(transport_sharing::HANDLER_PREFER);
    let state = CurlShareHandleState::from_option(&sharing)
        .unwrap()
        .unwrap();
    let mode = Value::from(transport_sharing::HANDLER_REQUIRE);
    expect_thrown(
        CurlFactory::with_share(3, &mode, Some(ShareHandle::State(state))),
        INVALID_ARGUMENT,
        "The cURL share handle state mode does not match the configured transport sharing mode.",
    );
}

#[test]
fn test_authenticated_https_proxy_reuse_options_can_be_set_on_fixed_curl_version() {
    let options = with_curl(PROXY_WITH_CREDENTIALS, reuse_options());
    create_on(&factory(3), "8.20.0", HTTPS, &options).unwrap();
    assert_reuse_options(Some(&Value::Bool(false)));
}

/// Two values of an option of the proxy's TLS give two signatures.
#[track_caller]
fn assert_changes_signature(option: i64, first: &str, second: &str) {
    let sign = |value: &str| {
        let address = "https://proxy.example.com:8080";
        let options = vec![(CURLOPT_PROXY, address.into()), (option, value.into())];
        compute_signature("8.19.0", HTTPS, options)
    };
    let signature = sign(first);
    assert!(signature.is_some());
    assert_ne!(signature, sign(second));
}

#[test]
fn test_proxy_tls_auth_credential_changes_proxy_tunnel_signature() {
    assert_changes_signature(CURLOPT_PROXY_TLSAUTH_PASSWORD, "secret1", "secret2");
}

#[test]
fn test_proxy_ssl_key_changes_proxy_tunnel_signature() {
    let option = CURLOPT_PROXY_SSLKEY;
    assert_changes_signature(option, "/path/to/key-a.pem", "/path/to/key-b.pem");
}

#[test]
fn test_proxy_key_passwd_changes_proxy_tunnel_signature() {
    assert_changes_signature(CURLOPT_PROXY_KEYPASSWD, "secret-a", "secret-b");
}

#[test]
fn test_proxy_tls_credentials_require_fresh_connection_on_affected_curl_version() {
    let address = "https://proxy.example.com:8080";
    let conf = conf(vec![
        (CURLOPT_PROXY, address.into()),
        (CURLOPT_PROXY_TLSAUTH_PASSWORD, "secret".into()),
    ]);
    let requires_fresh = |version| {
        curl_version(version, 0);
        requires_fresh_connection(&get(HTTPS), &PhpString::from(address), &conf)
    };
    assert!(requires_fresh("7.79.0"));
    assert!(!requires_fresh("7.83.1"));
}
