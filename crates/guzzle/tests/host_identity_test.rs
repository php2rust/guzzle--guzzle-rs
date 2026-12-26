//! Upstream: guzzlehttp/guzzle tests/HostIdentityTest.php

use php2rs_compatibility_tools::value::net::inet_ntop;
use php2rs_guzzle_guzzle::host_identity::{
    canonical_cookie_domain, canonical_host, canonical_host_header, numeric_ipv4_to_binary,
};

/// Every input gives the output after it.
#[track_caller]
fn assert_all(convert: fn(&[u8]) -> Vec<u8>, cases: &[(&str, &str)]) {
    for (input, expected) in cases {
        let actual = convert(input.as_bytes());
        assert_eq!(String::from_utf8(actual).unwrap(), *expected, "{input}");
    }
}

#[test]
fn test_canonicalizes_ipv6_hosts() {
    assert_all(
        canonical_host,
        &[
            ("[2001:0DB8:0:0:0:0:0:1]", "[2001:db8::1]"),
            ("[::FFFF:7F00:1]", "[::ffff:127.0.0.1]"),
        ],
    );
}

#[test]
fn test_folds_non_ipv6_hosts_textually() {
    assert_all(
        canonical_host,
        &[
            ("EXAMPLE.com", "example.com"),
            ("[v1.AB]", "[v1.ab]"),
            ("[fe80::1%25ETH0]", "[fe80::1%25eth0]"),
            ("[::1", "[::1"),
            ("2001:0DB8::1", "2001:0db8::1"),
        ],
    );
}

#[test]
fn test_canonicalizes_cookie_domains_within_their_syntax_class() {
    assert_all(
        canonical_cookie_domain,
        &[
            ("2001:0DB8:0:0:0:0:0:1", "2001:db8::1"),
            ("[2001:0DB8:0:0:0:0:0:1]", "[2001:db8::1]"),
            ("EXAMPLE.com", "example.com"),
            ("fe80::1%ETH0", "fe80::1%eth0"),
            ("[::1", "[::1"),
        ],
    );
}

#[test]
fn test_canonicalizes_bracketed_host_headers() {
    assert_all(
        canonical_host_header,
        &[
            ("[2001:0DB8::1]:8080", "[2001:db8::1]:8080"),
            ("[2001:0DB8:0:0:0:0:0:1]", "[2001:db8::1]"),
            ("[2001:0DB8::1]:0", "[2001:db8::1]:0"),
            ("[2001:0DB8::1]:65535", "[2001:db8::1]:65535"),
        ],
    );
}

#[test]
fn test_folds_other_host_headers_textually() {
    assert_all(
        canonical_host_header,
        &[
            ("EXAMPLE.com:80", "example.com:80"),
            ("[::1]x", "[::1]x"),
            ("[::0:1], [::1]", "[::0:1], [::1]"),
        ],
    );
}

#[test]
fn test_folds_host_headers_without_one_valid_port_suffix_textually() {
    assert_all(
        canonical_host_header,
        &[
            ("[2001:0DB8::1]:", "[2001:0db8::1]:"),
            ("[2001:0DB8::1]:abc", "[2001:0db8::1]:abc"),
            ("[2001:0DB8::1]:65536", "[2001:0db8::1]:65536"),
            ("[2001:0DB8::1]::80", "[2001:0db8::1]::80"),
            ("[2001:0DB8::1]:80, [::2]", "[2001:0db8::1]:80, [::2]"),
            ("[2001:0DB8::1]:80 x", "[2001:0db8::1]:80 x"),
        ],
    );
}

#[test]
fn test_folds_numeric_ipv4_spellings() {
    for (host, expected) in [
        ("127.0.0.1", "127.0.0.1"),
        ("127.1", "127.0.0.1"),
        ("2130706433", "127.0.0.1"),
        ("0x7f000001", "127.0.0.1"),
        ("0x00000000007f000001", "127.0.0.1"),
        ("0177.0.0.1", "127.0.0.1"),
        ("0127.0.0.1", "87.0.0.1"),
        ("4294967295", "255.255.255.255"),
        ("0", "0.0.0.0"),
    ] {
        let binary = numeric_ipv4_to_binary(host.as_bytes()).unwrap();
        assert_eq!(inet_ntop(&binary).as_deref(), Some(expected), "{host}");
    }
}

#[test]
fn test_treats_other_hosts_as_names() {
    for host in [
        "example.com",
        "127.0.0.1.",
        "127.0.0.256",
        "1.2.3.4.5",
        "08",
        "0x",
        "4294967296",
        "0x10000000000000000",
        "01000000000000000000000",
        "",
    ] {
        assert_eq!(numeric_ipv4_to_binary(host.as_bytes()), None, "{host}");
    }
}
