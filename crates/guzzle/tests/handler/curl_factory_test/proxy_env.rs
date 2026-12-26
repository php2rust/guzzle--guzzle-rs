//! The proxy variables of the environment.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use php2rs_compatibility_tools::curl::constants::{
    CURL_VERSION_SSL, CURLHEADER_SEPARATE, CURLOPT_HEADEROPT, CURLOPT_HTTPHEADER,
    CURLOPT_PROXYHEADER,
};
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Value};
use php2rs_guzzle_guzzle::Client;
use php2rs_guzzle_guzzle::php::callable;

use super::proxy::{
    CONTROL_CHARACTERS, assert_rejected_without_secret, assert_route, proxy, proxy_array,
};
use super::tunnel::with_authorization;
use super::{
    REQUEST_EXCEPTION, URL, assert_invalid, assert_refused, create, create_on, create_request_on,
    curl, curl_version, factory, raw,
};
use crate::support::{Environment, arr, expect_thrown, list, with_environments};

const NAMES: [&str; 8] = [
    "http_proxy",
    "HTTP_PROXY",
    "https_proxy",
    "HTTPS_PROXY",
    "all_proxy",
    "ALL_PROXY",
    "no_proxy",
    "NO_PROXY",
];

/// `self::withProxyEnvironment($env, $test)`.
#[track_caller]
pub(super) fn with_proxy_environment(test: &str, environment: Environment<'_>, check: fn()) {
    with_proxy_environments(test, &[(environment, check)]);
}

#[track_caller]
fn with_proxy_environments(test: &str, environments: &[(Environment<'_>, fn())]) {
    let test = format!("handler::curl_factory_test::{test}");
    with_environments(&test, &NAMES, environments, |check| check());
}

fn none() -> PhpArray {
    PhpArray::new()
}

const PROXY: &str = "http://proxy.example.com:8125";

#[test]
fn test_pins_proxy_options_when_no_proxy_is_configured() {
    let test = "proxy_env::test_pins_proxy_options_when_no_proxy_is_configured";
    with_proxy_environment(test, &[], || {
        create(URL, &none());
        assert_route("", "");
    });
}

#[test]
fn test_resolves_lowercase_proxy_environment_variable() {
    let test = "proxy_env::test_resolves_lowercase_proxy_environment_variable";
    with_proxy_environment(test, &[("http_proxy", PROXY)], || {
        let easy = create("http://example.com", &none());
        assert_route(PROXY, "");
        assert_eq!(easy.lock().effective_proxy, Some(PhpString::from(PROXY)));
    });
}

#[test]
fn test_resolves_uppercase_https_proxy_environment_variable() {
    let test = "proxy_env::test_resolves_uppercase_https_proxy_environment_variable";
    with_proxy_environment(test, &[("HTTPS_PROXY", PROXY)], || {
        create("https://example.com", &none());
        assert_route(PROXY, "");
    });
}

#[test]
fn test_lowercase_proxy_environment_variable_takes_precedence() {
    let environment = [
        ("https_proxy", "http://lower.example.com:8125"),
        ("HTTPS_PROXY", "http://upper.example.com:8125"),
    ];
    let test = "proxy_env::test_lowercase_proxy_environment_variable_takes_precedence";
    with_proxy_environment(test, &environment, || {
        create("https://example.com", &none());
        assert_route("http://lower.example.com:8125", "");
    });
}

#[test]
fn test_never_reads_uppercase_http_proxy_environment_variable() {
    let test = "proxy_env::test_never_reads_uppercase_http_proxy_environment_variable";
    with_proxy_environment(test, &[("HTTP_PROXY", PROXY)], || {
        create("http://example.com", &none());
        assert_route("", "");
    });
}

#[test]
fn test_resolves_all_proxy_environment_variable_for_any_scheme() {
    let test = "proxy_env::test_resolves_all_proxy_environment_variable_for_any_scheme";
    with_proxy_environment(test, &[("ALL_PROXY", PROXY)], || {
        create("http://example.com", &none());
        assert_route(PROXY, "");
        create("https://example.com", &none());
        assert_route(PROXY, "");
    });
}

#[test]
fn test_treats_empty_proxy_environment_variable_as_unset() {
    let test = "proxy_env::test_treats_empty_proxy_environment_variable_as_unset";
    with_proxy_environment(test, &[("https_proxy", ""), ("ALL_PROXY", PROXY)], || {
        create("https://example.com", &none());
        assert_route(PROXY, "");
    });
}

#[test]
fn test_matches_environment_no_proxy_against_the_request() {
    let environment = [
        ("https_proxy", PROXY),
        ("NO_PROXY", "10.0.0.0/8,example.com, .internal"),
    ];
    let test = "proxy_env::test_matches_environment_no_proxy_against_the_request";
    with_proxy_environment(test, &environment, || {
        let easy = create("https://example.com", &none());
        assert_route("", "*");
        assert_eq!(easy.lock().effective_proxy, None);
        create("https://10.1.2.3", &none());
        assert_route("", "*");
        create("https://foo.com", &none());
        assert_route(PROXY, "");
    });
}

#[test]
fn test_tokenizes_environment_no_proxy_like_libcurl() {
    let environment = [
        ("https_proxy", PROXY),
        ("NO_PROXY", ".internal.test host1.test host2.test"),
    ];
    let test = "proxy_env::test_tokenizes_environment_no_proxy_like_libcurl";
    with_proxy_environment(test, &environment, || {
        // A leading dot is ignored, so the root domain is bypassed too.
        create("https://internal.test", &none());
        assert_route("", "*");
        // Blanks separate entries just like commas.
        create("https://host2.test", &none());
        assert_route("", "*");
        create("https://other.test", &none());
        assert_route(PROXY, "");
    });
}

#[test]
fn test_multi_dot_environment_no_proxy_entries_are_inert() {
    let environment = [("https_proxy", PROXY), ("NO_PROXY", "..internal.test")];
    let test = "proxy_env::test_multi_dot_environment_no_proxy_entries_are_inert";
    with_proxy_environment(test, &environment, || {
        create("https://internal.test", &none());
        assert_route(PROXY, "");
        create("https://foo.internal.test", &none());
        assert_route(PROXY, "");
    });
}

#[test]
fn test_lowercase_no_proxy_environment_variable_takes_precedence() {
    let environment = [
        ("https_proxy", PROXY),
        ("no_proxy", "lower.example.com"),
        ("NO_PROXY", "upper.example.com"),
    ];
    let test = "proxy_env::test_lowercase_no_proxy_environment_variable_takes_precedence";
    with_proxy_environment(test, &environment, || {
        create("https://lower.example.com", &none());
        assert_route("", "*");
        create("https://upper.example.com", &none());
        assert_route(PROXY, "");
    });
}

const ENV_PROXY: &str = "http://env.example.com:8125";
const OPTION_PROXY: &str = "http://option.example.com:8125";

#[test]
fn test_proxy_option_disables_environment_proxy_resolution() {
    let environment = [("https_proxy", ENV_PROXY), ("NO_PROXY", "example.com")];
    let test = "proxy_env::test_proxy_option_disables_environment_proxy_resolution";
    with_proxy_environment(test, &environment, || {
        create("https://example.com", &proxy(OPTION_PROXY));
        assert_route(OPTION_PROXY, "");
    });
}

#[test]
fn test_proxy_option_empty_string_disables_environment_proxy_resolution() {
    let test = "proxy_env::test_proxy_option_empty_string_disables_environment_proxy_resolution";
    with_proxy_environment(test, &[("https_proxy", ENV_PROXY)], || {
        create("https://example.com", &proxy(""));
        assert_route("", "");
    });
}

#[test]
fn test_no_proxy_match_is_not_re_proxied_from_environment() {
    let test = "proxy_env::test_no_proxy_match_is_not_re_proxied_from_environment";
    with_proxy_environment(test, &[("http_proxy", ENV_PROXY)], || {
        let no = list(&["internal.example.com"]);
        let options = proxy_array(&[("http", OPTION_PROXY)], Some(no));
        create("http://internal.example.com", &options);
        assert_route("", "*");
    });
}

#[test]
fn test_falls_back_to_environment_when_scheme_is_not_configured() {
    let test = "proxy_env::test_falls_back_to_environment_when_scheme_is_not_configured";
    with_proxy_environment(test, &[("https_proxy", ENV_PROXY)], || {
        let options = proxy_array(&[("http", OPTION_PROXY)], None);
        create("https://example.com", &options);
        assert_route(ENV_PROXY, "");
    });
}

#[test]
fn test_no_list_without_scheme_key_beats_environment_proxy() {
    let test = "proxy_env::test_no_list_without_scheme_key_beats_environment_proxy";
    with_proxy_environment(test, &[("https_proxy", ENV_PROXY)], || {
        let options = proxy_array(&[], Some(list(&["internal.example.com"])));
        create("https://internal.example.com", &options);
        assert_route("", "*");
        create("https://example.com", &options);
        assert_route(ENV_PROXY, "");
    });
}

#[test]
fn test_client_mapped_uppercase_no_proxy_beats_lowercase_environment_proxy() {
    let environment = [
        ("https_proxy", ENV_PROXY),
        ("NO_PROXY", ".example.com internal.test other.test"),
    ];
    let test = "proxy_env::test_client_mapped_uppercase_no_proxy_beats_lowercase_environment_proxy";
    with_proxy_environment(test, &environment, || {
        // Only its option counts: no handler is called
        let handler = callable(|_| Ok(Value::Null));
        let client = Client::new(arr([("handler", handler)])).unwrap();
        let mapped = client.get_config(Some("proxy"));
        let no = list(&[".example.com", "internal.test", "other.test"]);
        assert_eq!(mapped, Value::Array(arr([("no", no)])));

        let options = arr([("proxy", mapped)]);
        for host in [
            "example.com",
            "foo.example.com",
            "internal.test",
            "other.test",
        ] {
            create(&format!("https://{host}"), &options);
            assert_route("", "*");
        }
        create("https://unrelated.test", &options);
        assert_route(ENV_PROXY, "");
    });
}

#[test]
fn test_rejects_environment_https_proxy_when_libcurl_lacks_support() {
    let address = "https://proxy.example.com:3128";
    let check: fn() = || {
        curl_version("7.50.0", CURL_VERSION_SSL);
        assert_refused(
            "https://example.com",
            &none(),
            "HTTPS proxies are not supported by the installed libcurl",
        );
    };
    with_proxy_environments(
        "proxy_env::test_rejects_environment_https_proxy_when_libcurl_lacks_support",
        &[
            (&[("https_proxy", address)], check),
            (&[("HTTPS_PROXY", address)], check),
            (&[("all_proxy", address)], check),
            (&[("ALL_PROXY", address)], check),
        ],
    );
}

#[test]
fn test_rejects_environment_unsupported_curl_proxy_scheme() {
    let environment = [("https_proxy", "ftp://proxy.example.com:21")];
    let test = "proxy_env::test_rejects_environment_unsupported_curl_proxy_scheme";
    with_proxy_environment(test, &environment, || {
        let message = "proxy scheme is not supported by the cURL handler";
        assert_invalid("https://example.com", &none(), &[message]);
    });
}

#[test]
fn test_does_not_reject_bypassed_environment_https_proxy_on_old_libcurl() {
    let environment = [
        ("https_proxy", "https://proxy.example.com:3128"),
        ("NO_PROXY", "example.com"),
    ];
    let test = "proxy_env::test_does_not_reject_bypassed_environment_https_proxy_on_old_libcurl";
    with_proxy_environment(test, &environment, || {
        create_on(&factory(3), "7.50.0", "https://example.com", &none()).unwrap();
        assert_route("", "*");
    });
}

/// A proxy with credentials in the environment gives a signature.
#[track_caller]
fn assert_sectioned(test: &str, check: fn()) {
    let address = "http://username:password@proxy.example.com:8080";
    with_proxy_environment(test, &[("https_proxy", address)], check);
}

fn assert_signature(version: &str) {
    let easy = create_on(&factory(3), version, "https://example.com", &none());
    assert!(easy.unwrap().lock().proxy_tunnel_signature.is_some());
}

#[test]
fn test_sections_environment_credentialed_proxy_on_affected_curl_version() {
    let test = "proxy_env::test_sections_environment_credentialed_proxy_on_affected_curl_version";
    assert_sectioned(test, || assert_signature("8.19.0"));
}

#[test]
fn test_delegates_environment_credentialed_proxy_on_fixed_curl_version() {
    let test = "proxy_env::test_delegates_environment_credentialed_proxy_on_fixed_curl_version";
    assert_sectioned(test, || assert_signature("8.20.0"));
}

#[test]
fn test_rejects_malformed_environment_proxy_url_without_leaking_credentials() {
    let environment = [("http_proxy", "http://user:secret@127.0.0.1:99999999")];
    let test =
        "proxy_env::test_rejects_malformed_environment_proxy_url_without_leaking_credentials";
    with_proxy_environment(test, &environment, || {
        assert_rejected_without_secret("http://example.com", &none());
    });
}

#[test]
fn test_rejects_environment_proxy_credentials_with_encoded_control_characters() {
    let environment = [(
        "https_proxy",
        "http://user:secret%0A@proxy.example.com:3128",
    )];
    let test =
        "proxy_env::test_rejects_environment_proxy_credentials_with_encoded_control_characters";
    with_proxy_environment(test, &environment, || {
        assert_invalid("https://example.com", &none(), &[CONTROL_CHARACTERS]);
    });
}

const HTTP_PROXY: &str = "http://proxy.example.com:8080";
const NO_PROXY_BYPASS: [(&str, &str); 2] =
    [("http_proxy", HTTP_PROXY), ("NO_PROXY", "example.com")];
const AUTHORIZATION: &str = "Proxy-Authorization: Basic dXNlcm5hbWU6cGFzc3dvcmQ=";

/// The options of a proxy that the `no` list bypasses.
fn bypassed() -> PhpArray {
    proxy_array(&[("http", HTTP_PROXY)], Some(list(&["example.com"])))
}

/// The credential is in the proxy's header list, not in the origin's.
fn assert_proxy_only_channel(options: &PhpArray) {
    let request = with_authorization("http://example.com", &["Basic dXNlcm5hbWU6cGFzc3dvcmQ="]);
    create_request_on(&factory(3), "7.37.0", &request, options).unwrap();
    let has = |option| {
        let Some(Value::Array(lines)) = curl(option) else {
            panic!("no list");
        };
        lines
            .values()
            .any(|line| *line == Value::from(AUTHORIZATION))
    };
    assert!(!has(CURLOPT_HTTPHEADER));
    assert!(has(CURLOPT_PROXYHEADER));
    assert_eq!(
        curl(CURLOPT_HEADEROPT),
        Some(Value::Int(CURLHEADER_SEPARATE))
    );
}

#[test]
fn test_managed_proxy_authorization_uses_proxy_only_channel_on_every_route() {
    with_proxy_environments(
        "proxy_env::test_managed_proxy_authorization_uses_proxy_only_channel_on_every_route",
        &[
            (&[], || assert_proxy_only_channel(&proxy(""))),
            (&[], || assert_proxy_only_channel(&bypassed())),
            (&NO_PROXY_BYPASS, || assert_proxy_only_channel(&none())),
            (&[], || {
                assert_proxy_only_channel(&proxy("socks5://proxy.example.com:1080"));
            }),
        ],
    );
}

#[test]
fn test_raw_proxy_header_option_is_separated_on_direct_route() {
    let test = "proxy_env::test_raw_proxy_header_option_is_separated_on_direct_route";
    with_proxy_environment(test, &[], || {
        let lines = list(&["X-Proxy-Header: value"]);
        let mut options = raw(CURLOPT_PROXYHEADER, lines.clone());
        options.insert("proxy", Value::from(""));
        create_on(&factory(3), "7.37.0", "http://example.com", &options).unwrap();
        assert_eq!(curl(CURLOPT_PROXYHEADER), Some(lines));
        assert_eq!(
            curl(CURLOPT_HEADEROPT),
            Some(Value::Int(CURLHEADER_SEPARATE))
        );
    });
}

fn assert_unsupported(options: &PhpArray) {
    let request = with_authorization("http://example.com", &["Basic dXNlcm5hbWU6cGFzc3dvcmQ="]);
    expect_thrown(
        create_request_on(&factory(3), "7.36.0", &request, options),
        REQUEST_EXCEPTION,
        "Proxy headers require libcurl 7.37.0 or newer built with proxy header separation \
         support.",
    );
}

#[test]
fn test_rejects_managed_proxy_authorization_without_separation_support() {
    with_proxy_environments(
        "proxy_env::test_rejects_managed_proxy_authorization_without_separation_support",
        &[
            (&[], || assert_unsupported(&proxy(""))),
            (&[], || assert_unsupported(&proxy(HTTP_PROXY))),
            (&[], || {
                assert_unsupported(&proxy("socks5://proxy.example.com:1080"));
            }),
            (&[], || assert_unsupported(&bypassed())),
            (&NO_PROXY_BYPASS, || assert_unsupported(&none())),
        ],
    );
}
