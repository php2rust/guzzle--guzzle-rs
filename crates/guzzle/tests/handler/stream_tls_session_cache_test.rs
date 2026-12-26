//! The tests of the keys, context checks and lifetimes. Those of stored
//! sessions need PHP 8.6's `Openssl\Session` and stay out.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/StreamTlsSessionCacheTest.php

use std::{env, fs, process, thread};

use php2rs_compatibility_tools::value::error_handler::{E_ALL, Error, with_handler};
use php2rs_compatibility_tools::value::ops::to_int;
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Thrown, Value};
use php2rs_guzzle_guzzle::handler::StreamTlsSessionCache;
use php2rs_guzzle_guzzle::handler::tls_version::{
    STREAM_CRYPTO_METHOD_TLSV1_2_CLIENT, STREAM_CRYPTO_METHOD_TLSV1_3_CLIENT,
};
use php2rs_guzzle_guzzle::php::callable;
use rstest::rstest;

use crate::support::{arr, expect_thrown, std_class, with_environments};

#[track_caller]
fn peer_key(host: &str, port: i64, ssl: &PhpArray) -> String {
    StreamTlsSessionCache::peer_key(host.as_bytes(), Some(port), ssl).unwrap()
}

#[track_caller]
fn fingerprint(ssl: &PhpArray) -> String {
    StreamTlsSessionCache::credential_fingerprint(ssl).unwrap()
}

fn reason(ssl: &PhpArray) -> Option<String> {
    StreamTlsSessionCache::unsupported_context_reason(ssl, &PhpArray::new())
}

fn peer_name(host: &str) -> PhpArray {
    arr([("peer_name", Value::from(host))])
}

fn noop() -> Value {
    callable(|_| Ok(Value::Null))
}

#[test]
fn test_peer_key_is_stable_for_identical_config() {
    let ssl = arr([
        ("peer_name", Value::from("example.com")),
        ("verify_peer", Value::Bool(true)),
        ("verify_peer_name", Value::Bool(true)),
    ]);
    assert_eq!(
        peer_key("example.com", 443, &ssl),
        peer_key("example.com", 443, &ssl)
    );
}

#[test]
fn test_peer_key_is_case_insensitive_on_host() {
    let ssl = peer_name("example.com");
    assert_eq!(
        peer_key("EXAMPLE.com", 443, &ssl),
        peer_key("example.COM", 443, &ssl)
    );
}

#[test]
fn test_peer_key_canonicalizes_ipv6_hosts() {
    let ssl = peer_name("[2001:db8::1]");
    assert_eq!(
        peer_key("[2001:0DB8:0:0:0:0:0:1]", 443, &ssl),
        peer_key("[2001:db8::1]", 443, &ssl)
    );
}

#[test]
fn test_peer_key_canonicalizes_ipv6_peer_names() {
    assert_eq!(
        peer_key("[2001:db8::1]", 443, &peer_name("[2001:0DB8:0:0:0:0:0:1]")),
        peer_key("[2001:db8::1]", 443, &peer_name("[2001:db8::1]"))
    );
}

#[test]
fn test_peer_key_canonicalizes_ipv6_host_and_peer_name_together() {
    assert_eq!(
        peer_key(
            "[2001:0DB8:0:0:0:0:0:1]",
            443,
            &peer_name("[2001:0DB8:0:0:0:0:0:1]")
        ),
        peer_key("[2001:db8::1]", 443, &peer_name("[2001:db8::1]"))
    );
}

#[test]
fn test_peer_key_differs_by_ipv6_address() {
    let none = PhpArray::new();
    assert_ne!(
        peer_key("[2001:db8::1]", 443, &none),
        peer_key("[2001:db8::2]", 443, &none)
    );
}

#[test]
fn test_peer_key_falls_back_to_case_folding_for_ipv_future_literals() {
    let none = PhpArray::new();
    assert_eq!(
        peer_key("[v1.AB]", 443, &none),
        peer_key("[v1.ab]", 443, &none)
    );
}

/// `invalidHostProvider()`.
#[rstest]
#[case::zone_bearing_ipv6_literal("[fe80::1%25eth0]")]
#[case::invalid_bracketed_literal("[not-an-ip]")]
#[case::missing_closing_bracket("[2001:db8::1")]
#[case::missing_opening_bracket("2001:db8::1]")]
#[case::unbracketed_ipv6_literal("2001:db8::1")]
#[case::embedded_whitespace("exa mple.com")]
fn test_peer_key_rejects_invalid_hosts(#[case] host: &str) {
    let key = StreamTlsSessionCache::peer_key(host.as_bytes(), Some(443), &PhpArray::new());
    let class = "GuzzleHttp\\Exception\\InvalidArgumentException";
    expect_thrown(key, class, "valid RFC 3986 hosts");
}

#[rstest]
#[case::zone_bearing_ipv6_literal("[fe80::1%25eth0]")]
#[case::invalid_bracketed_literal("[not-an-ip]")]
#[case::missing_closing_bracket("[2001:db8::1")]
#[case::missing_opening_bracket("2001:db8::1]")]
#[case::unbracketed_ipv6_literal("2001:db8::1")]
#[case::embedded_whitespace("exa mple.com")]
fn test_peer_key_rejects_invalid_peer_names(#[case] host: &str) {
    let key = StreamTlsSessionCache::peer_key(b"example.com", Some(443), &peer_name(host));
    let class = "GuzzleHttp\\Exception\\InvalidArgumentException";
    expect_thrown(key, class, "valid RFC 3986 hosts");
}

#[test]
fn test_peer_key_differs_by_host_and_port() {
    let none = PhpArray::new();
    assert_ne!(
        peer_key("a.example.com", 443, &none),
        peer_key("b.example.com", 443, &none)
    );
    assert_ne!(
        peer_key("example.com", 443, &none),
        peer_key("example.com", 8443, &none)
    );
}

/// A verified and an unverified context never share a key.
#[test]
fn test_peer_key_differs_when_verification_disabled() {
    let context = |peer: bool, host: bool| {
        arr([
            ("verify_peer", Value::Bool(peer)),
            ("verify_peer_name", Value::Bool(host)),
        ])
    };
    let verified = peer_key("example.com", 443, &context(true, true));
    let no_peer = peer_key("example.com", 443, &context(false, true));
    let no_host = peer_key("example.com", 443, &context(true, false));

    assert_ne!(verified, no_peer);
    assert_ne!(verified, no_host);
    assert_ne!(no_peer, no_host);
}

#[test]
fn test_peer_key_differs_by_peer_name() {
    assert_ne!(
        peer_key("example.com", 443, &peer_name("a.example.com")),
        peer_key("example.com", 443, &peer_name("b.example.com"))
    );
}

#[test]
fn test_peer_key_differs_when_ca_bundle_differs() {
    let context = |cafile: &str| {
        arr([
            ("verify_peer", Value::Bool(true)),
            ("cafile", Value::from(cafile)),
        ])
    };
    let a = peer_key("example.com", 443, &context("/etc/ssl/a.pem"));
    let b = peer_key("example.com", 443, &context("/etc/ssl/b.pem"));

    assert_ne!(a, b);
}

/// `putenv('SSL_CERT_FILE=ca.pem')` is the environment of a process of its
/// own, in which `chdir()` changes nothing else.
#[test]
fn test_peer_key_differs_by_working_directory_for_relative_trust_paths() {
    let test = "handler::stream_tls_session_cache_test::\
                test_peer_key_differs_by_working_directory_for_relative_trust_paths";
    with_environments(
        test,
        &["SSL_CERT_FILE"],
        &[(&[("SSL_CERT_FILE", "ca.pem")], ())],
        |()| {
            let cwd = env::current_dir().unwrap();
            let unique = format!("{}-{:?}", process::id(), thread::current().id());
            let dir_a = env::temp_dir().join(format!("guzzle-trust-a{unique}"));
            let dir_b = env::temp_dir().join(format!("guzzle-trust-b{unique}"));
            for dir in [&dir_a, &dir_b] {
                fs::create_dir(dir).unwrap();
                fs::write(dir.join("ca.pem"), "").unwrap();
            }

            let ssl = arr([("verify_peer", Value::Bool(true))]);
            env::set_current_dir(&dir_a).unwrap();
            let a = peer_key("example.com", 443, &ssl);
            env::set_current_dir(&dir_b).unwrap();
            let b = peer_key("example.com", 443, &ssl);

            env::set_current_dir(cwd).unwrap();
            for dir in [&dir_a, &dir_b] {
                let _ = fs::remove_file(dir.join("ca.pem"));
                let _ = fs::remove_dir(dir);
            }
            assert_ne!(a, b);
        },
    );
}

#[test]
fn test_peer_key_differs_by_protocol_range_and_ciphers() {
    let with = |key: &str, value: Value| arr([("verify_peer", Value::Bool(true)), (key, value)]);

    assert_ne!(
        peer_key(
            "example.com",
            443,
            &with("min_proto_version", Value::Int(1))
        ),
        peer_key(
            "example.com",
            443,
            &with("min_proto_version", Value::Int(2))
        )
    );
    assert_ne!(
        peer_key("example.com", 443, &with("ciphers", Value::from("HIGH"))),
        peer_key("example.com", 443, &with("ciphers", Value::from("LOW")))
    );
}

#[test]
fn test_peer_key_differs_by_crypto_method_security_and_alpn() {
    let one = |key: &str, value: Value| peer_key("example.com", 443, &arr([(key, value)]));

    assert_ne!(
        one(
            "crypto_method",
            Value::Int(STREAM_CRYPTO_METHOD_TLSV1_2_CLIENT)
        ),
        one(
            "crypto_method",
            Value::Int(STREAM_CRYPTO_METHOD_TLSV1_3_CLIENT)
        )
    );
    assert_ne!(
        one("security_level", Value::Int(1)),
        one("security_level", Value::Int(2))
    );
    assert_ne!(
        one("alpn_protocols", Value::from("http/1.1")),
        one("alpn_protocols", Value::from("h2,http/1.1"))
    );
}

#[test]
fn test_peer_key_differs_by_sni_and_verify_depth() {
    let one = |key: &str, value: Value| peer_key("example.com", 443, &arr([(key, value)]));

    assert_ne!(
        one("SNI_enabled", Value::Bool(true)),
        one("SNI_enabled", Value::Bool(false))
    );
    assert_ne!(
        one("verify_depth", Value::Int(3)),
        one("verify_depth", Value::Int(4))
    );
}

#[test]
fn test_peer_key_handles_non_finite_float_context_values() {
    let fail =
        |error: &Error| Err::<bool, _>(Thrown::new("ErrorException", error.message.clone(), 0));
    let level = |value: f64| arr([("security_level", Value::Float(value))]);
    let (nan, nan_again, inf, negative_inf) = with_handler(E_ALL, fail, || {
        (
            peer_key("example.com", 443, &level(f64::NAN)),
            peer_key("example.com", 443, &level(f64::NAN)),
            peer_key("example.com", 443, &level(f64::INFINITY)),
            peer_key("example.com", 443, &level(f64::NEG_INFINITY)),
        )
    });

    assert_eq!(nan, nan_again);
    assert_ne!(nan, inf);
    assert_ne!(inf, negative_inf);
}

/// `collidingTlsPolicyFloatProvider()`. The precision is PHP's default, 14.
#[rstest]
#[case::verify_depth("verify_depth", 1.999_999_999_999_999_8, 2.0)]
#[case::security_level("security_level", 2.999_999_999_999_999_6, 3.0)]
fn test_peer_key_distinguishes_colliding_tls_policy_floats(
    #[case] option: &str,
    #[case] first: f64,
    #[case] second: f64,
) {
    let (first, second) = (Value::Float(first), Value::Float(second));
    assert_eq!(
        first.to_php_string().unwrap(),
        second.to_php_string().unwrap()
    );
    assert_ne!(to_int(&first), to_int(&second));
    assert_ne!(
        peer_key("example.com", 443, &arr([(option, first)])),
        peer_key("example.com", 443, &arr([(option, second)]))
    );
}

#[test]
fn test_peer_key_uses_canonical_hash_instead_of_delimiter_concatenation() {
    let context = |name: &str, ciphers: &str| {
        arr([
            ("peer_name", Value::from(name)),
            ("ciphers", Value::from(ciphers)),
        ])
    };
    assert_ne!(
        peer_key("example.com", 443, &context("a|b", "c")),
        peer_key("example.com", 443, &context("a", "b|c"))
    );
}

#[test]
fn test_peer_key_differs_by_client_certificate() {
    let cert = |path: &str| arr([("local_cert", Value::from(path))]);
    assert_ne!(
        peer_key("example.com", 443, &cert("/a/client.pem")),
        peer_key("example.com", 443, &cert("/b/client.pem"))
    );
}

#[test]
fn test_credential_fingerprint_is_hashed_and_excludes_plaintext_secret() {
    let fingerprint = fingerprint(&arr([("passphrase", Value::from("super-secret"))]));

    assert!(!fingerprint.contains("super-secret"));
    assert_eq!(fingerprint.len(), 64, "Expected a sha256 hex digest");
}

#[test]
fn test_peer_key_excludes_plaintext_secret() {
    let key = peer_key(
        "example.com",
        443,
        &arr([("passphrase", Value::from("super-secret"))]),
    );

    assert!(!key.contains("super-secret"));
    assert_eq!(key.len(), 64, "Expected a sha256 hex digest");
}

#[test]
fn test_peer_key_is_stable_across_passphrases() {
    let context = |passphrase: &str| {
        arr([
            ("verify_peer", Value::Bool(true)),
            ("passphrase", Value::from(passphrase)),
        ])
    };
    assert_eq!(
        peer_key("example.com", 443, &context("one")),
        peer_key("example.com", 443, &context("two"))
    );
}

#[test]
fn test_credential_fingerprint_differs_by_passphrase_and_cert() {
    let one = |key: &str, value: &str| fingerprint(&arr([(key, Value::from(value))]));
    assert_ne!(one("passphrase", "one"), one("passphrase", "two"));
    assert_ne!(one("local_pk", "/a/key.pem"), one("local_pk", "/b/key.pem"));
}

#[test]
fn test_unsupported_context_reason_rejects_user_managed_session_options() {
    assert_eq!(
        reason(&arr([("session_new_cb", noop())])).as_deref(),
        Some("the SSL context option \"session_new_cb\" is user-managed TLS session state.")
    );
}

#[test]
fn test_unsupported_context_reason_rejects_user_managed_psk_options() {
    assert_eq!(
        reason(&arr([("psk_client_cb", noop())])).as_deref(),
        Some("the SSL context option \"psk_client_cb\" is user-managed TLS PSK state.")
    );
}

#[test]
fn test_unsupported_context_reason_rejects_user_managed_early_data_options() {
    let ssl = arr([("early_data", Value::from("ping"))]);
    assert_eq!(
        StreamTlsSessionCache::unsupported_context_reason(&ssl, &ssl).as_deref(),
        Some("the SSL context option \"early_data\" is user-managed TLS early data state.")
    );
}

/// `pathSslOptionProvider()`.
#[rstest]
#[case::sni_server_certs("SNI_server_certs", Value::Array(arr([("example.com", Value::from("/tmp/server.pem"))])))]
#[case::cafile("cafile", Value::from("/tmp/ca.pem"))]
#[case::capath("capath", Value::from("/tmp/certs"))]
#[case::dh_param("dh_param", Value::from("/tmp/dh.pem"))]
#[case::local_cert("local_cert", Value::from("/tmp/client.pem"))]
#[case::local_pk("local_pk", Value::from("/tmp/key.pem"))]
fn test_unsupported_context_reason_rejects_final_path_options(
    #[case] option: &str,
    #[case] value: Value,
) {
    assert_eq!(
        reason(&arr([(option, value)])),
        Some(format!(
            "the SSL context option \"{option}\" uses file or path state that cannot be safely \
             shared."
        ))
    );
}

#[test]
fn test_unsupported_context_reason_rejects_certificate_capture() {
    assert_eq!(
        reason(&arr([("capture_peer_cert", Value::Bool(true))])).as_deref(),
        Some(
            "the SSL context option \"capture_peer_cert\" requires a fresh peer certificate \
             handshake."
        )
    );
    assert_eq!(
        reason(&arr([("capture_peer_cert_chain", Value::Bool(true))])).as_deref(),
        Some(
            "the SSL context option \"capture_peer_cert_chain\" requires a fresh peer \
             certificate handshake."
        )
    );
    assert_eq!(
        reason(&arr([("capture_peer_cert", Value::Bool(false))])),
        None
    );
}

#[test]
fn test_unsupported_context_reason_rejects_disabled_tickets() {
    assert_eq!(
        reason(&arr([("no_ticket", Value::Bool(true))])).as_deref(),
        Some("the SSL context option \"no_ticket\" disables TLS ticket sharing.")
    );
    assert_eq!(reason(&arr([("no_ticket", Value::Bool(false))])), None);
}

#[test]
fn test_unsupported_context_reason_allows_custom_scalar_options() {
    let ssl = arr([
        ("peer_name", Value::from("example.com")),
        ("security_level", Value::Int(2)),
    ]);
    let custom = arr([("security_level", Value::Int(2))]);
    assert_eq!(
        StreamTlsSessionCache::unsupported_context_reason(&ssl, &custom),
        None
    );
}

#[test]
fn test_unsupported_context_reason_allows_peer_fingerprints() {
    let fingerprint = |value: Value| arr([("peer_fingerprint", value)]);
    assert_eq!(reason(&fingerprint(Value::from("a".repeat(40)))), None);
    let map = arr([
        ("sha256", Value::from("a".repeat(64))),
        ("sha1", Value::from("b".repeat(40))),
    ]);
    assert_eq!(reason(&fingerprint(Value::Array(map))), None);
}

#[test]
fn test_peer_fingerprint_map_order_does_not_change_peer_key() {
    let key = |entries: &[(&str, &str)]| {
        let mut map = PhpArray::new();
        for (algorithm, value) in entries {
            map.insert(*algorithm, Value::from(*value));
        }
        peer_key(
            "example.com",
            443,
            &arr([("peer_fingerprint", Value::Array(map))]),
        )
    };
    assert_eq!(
        key(&[("sha256", "a"), ("sha1", "b")]),
        key(&[("sha1", "b"), ("sha256", "a")])
    );
    assert_ne!(key(&[("sha256", "a")]), key(&[("sha256", "b")]));
}

/// `invalidPeerFingerprintProvider()`.
#[rstest]
#[case::integer(Value::Int(1))]
#[case::empty_array(Value::Array(PhpArray::new()))]
#[case::numeric_key(Value::Array(PhpArray::list([Value::from("fingerprint")])))]
#[case::non_string_value(Value::Array(arr([("sha256", Value::Int(1))])))]
#[case::nested_value(Value::Array(arr([("sha256", Value::Array(PhpArray::list([Value::from("fingerprint")])))])))]
fn test_unsupported_context_reason_rejects_invalid_peer_fingerprint(#[case] value: Value) {
    assert_eq!(
        reason(&arr([("peer_fingerprint", value)])).as_deref(),
        Some(
            "the SSL context option \"peer_fingerprint\" must be a string or a non-empty, flat \
             array with string algorithm names and string fingerprints."
        )
    );
}

#[test]
fn test_unsupported_context_reason_rejects_unknown_custom_ssl_options() {
    let mut ssl = PhpArray::new();
    ssl.insert(
        Key::from(PhpString::from(b"future_\x00path\xFF_option".as_slice())),
        Value::from("/tmp/file"),
    );
    assert_eq!(
        StreamTlsSessionCache::unsupported_context_reason(&ssl, &ssl).as_deref(),
        Some(
            "the custom SSL context option \"future_\\x00path\\xFF_option\" is not known to be \
             safe for TLS session sharing."
        )
    );
}

#[test]
fn test_unsupported_context_reason_rejects_opaque_values() {
    assert_eq!(
        reason(&arr([("opaque", std_class())])).as_deref(),
        Some(
            "the SSL context option \"opaque\" cannot be safely included in the TLS session \
             cache identity."
        )
    );
}

/// `expiryFromLifetimesProvider()`.
#[rstest]
#[case::tls_1_3_hint_shorter_than_timeout(Some(1100), true, true, Some(100), 300, 1000, 1000)]
#[case::tls_1_3_timeout_shorter_than_hint(Some(1100), true, true, Some(300), 100, 1000, 1000)]
#[case::tls_1_3_hint_and_timeout_beyond_the_seven_day_cap(
    Some(605_800),
    true,
    true,
    Some(700_000),
    800_000,
    1000,
    1000
)]
#[case::tls_1_3_zero_hint(None, true, true, Some(0), 300, 1000, 1000)]
#[case::tls_1_3_negative_hint(None, true, true, Some(-1), 300, 1000, 1000)]
#[case::tls_1_3_missing_hint(None, true, true, None, 300, 1000, 1000)]
#[case::tls_1_3_missing_ticket(None, true, false, Some(300), 300, 1000, 1000)]
#[case::tls_1_2_ticket_with_shorter_positive_hint(
    Some(1100),
    false,
    true,
    Some(100),
    300,
    1000,
    1000
)]
#[case::tls_1_2_ticket_with_longer_positive_hint(
    Some(1300),
    false,
    true,
    Some(500),
    300,
    1000,
    1000
)]
#[case::tls_1_2_ticket_with_unspecified_zero_hint(
    Some(1300),
    false,
    true,
    Some(0),
    300,
    1000,
    1000
)]
#[case::tls_1_2_ticket_beyond_the_one_day_cap(
    Some(87_400),
    false,
    true,
    Some(100_000),
    200_000,
    1000,
    1000
)]
#[case::tls_1_2_session_id_without_ticket(Some(1300), false, false, None, 300, 1000, 1000)]
#[case::zero_timeout(None, false, false, None, 0, 1000, 1000)]
#[case::negative_timeout(None, false, false, None, -1, 1000, 1000)]
#[case::expiry_exactly_now(None, false, false, None, 300, 1000, 1300)]
#[case::already_expired(None, false, false, None, 300, 1000, 2000)]
fn test_expiry_from_lifetimes(
    #[case] expected: Option<i64>,
    #[case] is_tls13: bool,
    #[case] has_ticket: bool,
    #[case] ticket_lifetime_hint: Option<i64>,
    #[case] timeout: i64,
    #[case] created_at: i64,
    #[case] now: i64,
) {
    assert_eq!(
        StreamTlsSessionCache::expiry_from_lifetimes(
            is_tls13,
            has_ticket,
            ticket_lifetime_hint,
            timeout,
            (created_at, now)
        ),
        expected
    );
}
