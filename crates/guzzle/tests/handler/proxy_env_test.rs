//! Upstream: guzzlehttp/guzzle tests/Handler/ProxyEnvTest.php

use guzzle_psr7::Uri;
use php2rs_compatibility_tools::value::{PhpString, Value};
use php2rs_guzzle_guzzle::handler::proxy_env::{
    get_no_proxy, get_proxy_for_scheme, resolve_proxy_selection, split_no_proxy,
};

use crate::support::{Environment, list, with_environments};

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

/// `self::withProxyEnvironment($env, $test)` for each pair.
#[track_caller]
fn with_proxy_environments(test: &str, environments: &[(Environment<'_>, fn())]) {
    with_environments(
        &format!("handler::proxy_env_test::{test}"),
        &NAMES,
        environments,
        |check| check(),
    );
}

/// `assertSame($expected, ProxyEnv::getProxyForScheme($scheme))`.
#[track_caller]
fn assert_proxy(scheme: &str, expected: Option<&str>) {
    assert_eq!(
        get_proxy_for_scheme(scheme),
        expected.map(PhpString::from),
        "{scheme}"
    );
}

#[track_caller]
fn assert_no_proxy(expected: Option<&str>) {
    assert_eq!(get_no_proxy(), expected.map(PhpString::from));
}

/// Both schemes have the proxy of `all_proxy`.
fn assert_proxy_of_both_schemes() {
    assert_proxy("http", Some("http://proxy.example.com:8125"));
    assert_proxy("https", Some("http://proxy.example.com:8125"));
}

#[test]
fn test_returns_null_when_nothing_is_set() {
    with_proxy_environments(
        "test_returns_null_when_nothing_is_set",
        &[(&[], || {
            assert_proxy("http", None);
            assert_proxy("https", None);
            assert_no_proxy(None);
        })],
    );
}

#[test]
fn test_reads_lowercase_scheme_proxy() {
    with_proxy_environments(
        "test_reads_lowercase_scheme_proxy",
        &[(
            &[
                ("http_proxy", "http://http-proxy.example.com:8125"),
                ("https_proxy", "http://https-proxy.example.com:8125"),
            ],
            || {
                assert_proxy("http", Some("http://http-proxy.example.com:8125"));
                assert_proxy("https", Some("http://https-proxy.example.com:8125"));
            },
        )],
    );
}

#[test]
fn test_reads_uppercase_scheme_proxy_for_https() {
    with_proxy_environments(
        "test_reads_uppercase_scheme_proxy_for_https",
        &[(&[("HTTPS_PROXY", "http://proxy.example.com:8125")], || {
            assert_proxy("https", Some("http://proxy.example.com:8125"));
        })],
    );
}

#[cfg_attr(windows, ignore = "environment variables are case-insensitive")]
#[test]
fn test_never_reads_uppercase_http_proxy() {
    with_proxy_environments(
        "test_never_reads_uppercase_http_proxy",
        &[(&[("HTTP_PROXY", "http://proxy.example.com:8125")], || {
            assert_proxy("http", None);
        })],
    );
}

#[cfg_attr(windows, ignore = "environment variables are case-insensitive")]
#[test]
fn test_lowercase_takes_precedence_over_uppercase() {
    with_proxy_environments(
        "test_lowercase_takes_precedence_over_uppercase",
        &[(
            &[
                ("https_proxy", "http://lower.example.com:8125"),
                ("HTTPS_PROXY", "http://upper.example.com:8125"),
            ],
            || assert_proxy("https", Some("http://lower.example.com:8125")),
        )],
    );
}

#[test]
fn test_falls_back_to_all_proxy() {
    with_proxy_environments(
        "test_falls_back_to_all_proxy",
        &[
            (
                &[("all_proxy", "http://proxy.example.com:8125")],
                assert_proxy_of_both_schemes,
            ),
            (
                &[("ALL_PROXY", "http://proxy.example.com:8125")],
                assert_proxy_of_both_schemes,
            ),
        ],
    );
}

#[test]
fn test_scheme_specific_proxy_takes_precedence_over_all_proxy() {
    with_proxy_environments(
        "test_scheme_specific_proxy_takes_precedence_over_all_proxy",
        &[(
            &[
                ("https_proxy", "http://scheme.example.com:8125"),
                ("ALL_PROXY", "http://all.example.com:8125"),
            ],
            || {
                assert_proxy("https", Some("http://scheme.example.com:8125"));
                assert_proxy("http", Some("http://all.example.com:8125"));
            },
        )],
    );
}

#[test]
fn test_treats_empty_value_as_unset() {
    with_proxy_environments(
        "test_treats_empty_value_as_unset",
        &[
            (
                &[
                    ("https_proxy", ""),
                    ("ALL_PROXY", "http://proxy.example.com:8125"),
                ],
                assert_proxy_of_both_schemes,
            ),
            (&[("https_proxy", "")], || assert_proxy("https", None)),
        ],
    );
}

#[test]
fn test_scheme_is_normalized_to_lowercase() {
    with_proxy_environments(
        "test_scheme_is_normalized_to_lowercase",
        &[(&[("https_proxy", "http://proxy.example.com:8125")], || {
            assert_proxy("HTTPS", Some("http://proxy.example.com:8125"));
        })],
    );
}

#[test]
fn test_reads_no_proxy() {
    with_proxy_environments(
        "test_reads_no_proxy",
        &[
            (&[("no_proxy", "10.0.0.0/8,example.com")], || {
                assert_no_proxy(Some("10.0.0.0/8,example.com"));
            }),
            (&[("NO_PROXY", "example.com")], || {
                assert_no_proxy(Some("example.com"));
            }),
        ],
    );
}

#[cfg_attr(windows, ignore = "environment variables are case-insensitive")]
#[test]
fn test_lowercase_no_proxy_takes_precedence() {
    with_proxy_environments(
        "test_lowercase_no_proxy_takes_precedence",
        &[(
            &[
                ("no_proxy", "lower.example.com"),
                ("NO_PROXY", "upper.example.com"),
            ],
            || assert_no_proxy(Some("lower.example.com")),
        )],
    );
}

#[test]
fn test_treats_empty_no_proxy_as_unset() {
    with_proxy_environments(
        "test_treats_empty_no_proxy_as_unset",
        &[
            (&[("no_proxy", ""), ("NO_PROXY", "example.com")], || {
                assert_no_proxy(Some("example.com"));
            }),
            (&[("no_proxy", "")], || assert_no_proxy(None)),
        ],
    );
}

/// `assertSame($expected, ProxyEnv::splitNoProxy($noProxy))`.
#[track_caller]
fn assert_split(no_proxy: &str, expected: &[&str]) {
    assert_eq!(
        Value::Array(split_no_proxy(no_proxy.as_bytes())),
        list(expected)
    );
}

#[test]
fn test_splits_no_proxy_on_commas_and_blanks() {
    assert_split(
        "host1.test host2.test,host3.test ,\thost4.test",
        &["host1.test", "host2.test", "host3.test", "host4.test"],
    );
}

#[test]
fn test_preserves_leading_dots_in_no_proxy_entries() {
    assert_split(".example.com,..foo.com", &[".example.com", "..foo.com"]);
}

#[test]
fn test_drops_empty_no_proxy_entries() {
    assert_split(" ,, . ", &["."]);
    assert_split(" ,, ", &[]);
}

#[cfg_attr(windows, ignore = "environment variables are case-insensitive")]
#[test]
fn test_resolve_proxy_selection_prefers_option_then_environment() {
    with_proxy_environments(
        "test_resolve_proxy_selection_prefers_option_then_environment",
        &[(
            &[
                ("http_proxy", "http://env.example.com:8125"),
                ("NO_PROXY", "blocked.example.com"),
            ],
            || {
                let proxy = |uri: &str, option: Value| {
                    let uri = Uri::new(uri.as_bytes()).unwrap();
                    resolve_proxy_selection(&*uri, &option)
                        .unwrap()
                        .get_proxy()
                        .cloned()
                };
                // An explicit option decision wins over the environment.
                assert_eq!(
                    proxy(
                        "http://example.com",
                        Value::from("http://option.example.com:8125")
                    ),
                    Some(PhpString::from("http://option.example.com:8125"))
                );
                // No option decision falls back to the environment proxy.
                assert_eq!(
                    proxy("http://example.com", Value::Null),
                    Some(PhpString::from("http://env.example.com:8125"))
                );
                // An environment no_proxy match bypasses the environment
                // proxy.
                assert_eq!(proxy("http://blocked.example.com", Value::Null), None);
            },
        )],
    );
}
