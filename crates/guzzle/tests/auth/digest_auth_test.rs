//! Upstream: guzzlehttp/guzzle tests/Auth/DigestAuthTest.php

use php2rs_compatibility_tools::value::PhpString;
use php2rs_guzzle_guzzle::auth::digest_auth::{self, DigestChallenge};
use rstest::rstest;

use crate::support::{arr, get, list, new_response};

/// `DigestAuth::selectChallenge(new Response(401, ['WWW-Authenticate' =>
/// $header]))`.
fn select(header: &str) -> Option<DigestChallenge> {
    let response = new_response(401, &[("WWW-Authenticate", header)], "");
    digest_auth::select_challenge(&response)
}

/// The realm and the nonce of the challenge selected.
#[track_caller]
fn assert_selected(header: &str, realm: &str, nonce: &str) -> DigestChallenge {
    let challenge = select(header).unwrap();
    assert_eq!(challenge.realm.to_string(), realm);
    assert_eq!(challenge.nonce.to_string(), nonce);
    challenge
}

#[track_caller]
fn assert_qop(challenge: &DigestChallenge, qop: &str) {
    assert_eq!(challenge.qop, Some(PhpString::from(qop)));
}

/// `DigestAuth::authorizationHeader(new Request('GET', $uri), ...)`.
fn authorization(
    uri: &str,
    challenge: &DigestChallenge,
    username: &str,
    password: &str,
    cnonce: &str,
    nc: &str,
) -> Option<String> {
    digest_auth::authorization_header(
        &get(uri),
        challenge,
        username.as_bytes(),
        password.as_bytes(),
        cnonce.as_bytes(),
        nc.as_bytes(),
    )
    .unwrap()
    .map(|header| header.to_string())
}

/// The header of the user `Mufasa` of RFC 2617.
fn mufasa(challenge: &DigestChallenge) -> String {
    let uri = "http://example.com/dir/index.html";
    let (user, password) = ("Mufasa", "Circle Of Life");
    authorization(uri, challenge, user, password, "0a4f113b", "00000001").unwrap()
}

/// The header for `http://example.com/` and the password `b`.
fn simple(challenge: &DigestChallenge, username: &str, cnonce: &str, nc: &str) -> Option<String> {
    authorization("http://example.com/", challenge, username, "b", cnonce, nc)
}

#[track_caller]
fn assert_contains(header: &str, texts: &[&str]) {
    for text in texts {
        assert!(header.contains(text), "{text}: {header}");
    }
}

#[rstest]
#[case::md5("MD5", "6629fae49393a05397450978507c4ef1")]
#[case::md5_sess("MD5-sess", "8e3825c57e897f5a0dec6c2d4e5059d0")]
#[case::sha_256(
    "SHA-256",
    "5abdd07184ba512a22c53f41470e5eea7dcaa3a93a59b630c13dfe0a5dc6e38b"
)]
#[case::sha_256_sess(
    "SHA-256-sess",
    "b8822e12417cb7750f4e2b8515f0dcf25b7dd26993e80bee1426201446a7f59b"
)]
#[case::sha_512_256(
    "SHA-512-256",
    "f23c08ec7334a881f8286e68450ddbd9f0cd91c41481f0e1433604da8113c6dc"
)]
#[case::sha_512_256_sess(
    "SHA-512-256-sess",
    "0d21f0db3ec5cda5b850c0afa3bc29b4a3c5a6191959ff1baf511d4b38eb6b1e"
)]
fn test_generates_digest_authorization_header(
    #[case] algorithm: &str,
    #[case] expected_response: &str,
) {
    let challenge = select(&format!(
        r#"Digest realm="testrealm@host.com", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093", qop="auth", algorithm={algorithm}"#
    ))
    .unwrap();
    assert_contains(
        &mufasa(&challenge),
        &[
            &format!(r#"response="{expected_response}""#),
            "qop=auth",
            "nc=00000001",
            r#"cnonce="0a4f113b""#,
        ],
    );
}

#[test]
fn test_generates_legacy_digest_authorization_header_without_qop() {
    let challenge =
        select(r#"Digest realm="testrealm@host.com", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093""#)
            .unwrap();
    let header = mufasa(&challenge);
    assert_contains(&header, &[r#"response="670fd8c2df070c60b045671b8b24ff02""#]);
    for text in ["qop=", "nc=", "cnonce="] {
        assert!(!header.contains(text), "{header}");
    }
}

#[test]
fn test_parses_quoted_commas_and_escapes() {
    let challenge = assert_selected(
        r#"Basic realm="basic", Digest realm="a,b\"c", nonce="n", qop="auth,auth-int""#,
        r#"a,b"c"#,
        "n",
    );
    assert_qop(&challenge, "auth");
}

#[test]
fn test_parses_qop_tokens_with_optional_whitespace() {
    let challenge = select(r#"Digest realm="r", nonce="n", qop="auth-int, auth""#).unwrap();
    assert_qop(&challenge, "auth");
}

#[rstest]
#[case::basic_padding("Basic dGVzdA==")]
#[case::negotiate_slash_padding("Negotiate abc/def+ghi==")]
#[case::unknown_token68_chars("Newauth a+b/c_~==")]
fn test_skips_token68_challenge_and_uses_later_digest(#[case] prefix: &str) {
    let header = format!(r#"{prefix}, Digest realm="good", nonce="n", qop="auth""#);
    assert_qop(&assert_selected(&header, "good", "n"), "auth");
}

#[test]
fn test_skips_invalid_challenge_and_uses_later_valid_challenge() {
    assert_selected(
        r#"Digest realm="bad", nonce="one", nonce="two", Digest realm="good", nonce="three""#,
        "good",
        "three",
    );
}

#[test]
fn test_missing_parameter_separator_invalidates_challenge() {
    assert!(select(r#"Digest realm="test", nonce="abc" qop="auth""#).is_none());
}

#[test]
fn test_trailing_garbage_invalidates_challenge() {
    assert!(select(r#"Digest realm="test", nonce="abc", qop="auth"; charset=utf-8"#).is_none());
}

#[test]
fn test_malformed_challenge_in_one_header_does_not_affect_other_header() {
    let headers = arr([(
        "WWW-Authenticate",
        list(&[
            r#"Digest realm="bad", nonce="one" qop="auth""#,
            r#"Digest realm="good", nonce="two", qop="auth""#,
        ]),
    )]);
    let response = guzzle_psr7::Response::new(401, &headers, None, b"1.1", None).unwrap();
    let challenge = digest_auth::select_challenge(&response).unwrap();
    assert_eq!(challenge.realm.as_bytes(), b"good");
    assert_eq!(challenge.nonce.as_bytes(), b"two");
}

#[test]
fn test_garbage_parameter_name_invalidates_challenge() {
    assert!(select(r#"Digest realm="r", nonce="n", ="x""#).is_none());
}

#[test]
fn test_trailing_comma_and_whitespace_stays_valid() {
    let header = b"Digest realm=\"r\", nonce=\"n\", qop=\"auth\", \t";
    let challenges = digest_auth::parse_authenticate_header(header);
    assert_eq!(challenges.len(), 1);
    assert_eq!(challenges[0].scheme.as_bytes(), b"digest");
    assert!(!challenges[0].invalid);
    let qop = (PhpString::from("qop"), PhpString::from("auth"));
    assert!(challenges[0].params.contains(&qop));
}

#[test]
fn test_known_digest_parameter_without_value_invalidates_challenge() {
    assert!(select(r#"Digest realm="test", nonce="abc", qop"#).is_none());
}

#[test]
fn test_known_digest_parameter_without_value_does_not_hide_later_digest_in_same_header() {
    let challenge = assert_selected(
        r#"Digest realm="bad", nonce="one", qop, Digest realm="good", nonce="two", qop="auth""#,
        "good",
        "two",
    );
    assert_qop(&challenge, "auth");
}

#[test]
fn test_trailing_empty_parameter_elements_remain_accepted() {
    let header = r#"Digest realm="test", nonce="abc", qop="auth", , "#;
    assert_qop(&assert_selected(header, "test", "abc"), "auth");
}

#[test]
fn test_empty_parameter_value_invalidates_challenge() {
    assert!(select(r#"Digest realm="r", nonce="n", qop="auth", opaque="#).is_none());
}

#[rstest]
#[case::basic_challenge(r#", Basic realm="basic""#)]
#[case::unknown_auth_param_challenge(r#", Newauth realm="apps", type=1"#)]
#[case::unknown_token68_challenge(", Newauth abc/def+ghi==")]
#[case::unknown_bare_challenge(", Newauth")]
fn test_non_digest_challenge_after_digest_does_not_invalidate_digest(#[case] suffix: &str) {
    let header = format!(r#"Digest realm="test", nonce="abc"{suffix}"#);
    assert_selected(&header, "test", "abc");
}

#[test]
fn test_auth_int_only_challenge_is_unsupported() {
    assert!(select(r#"Digest realm="test", nonce="abc", qop="auth-int""#).is_none());
}

#[rstest]
#[case::md5_sess("MD5-sess")]
#[case::sha_256_sess("SHA-256-sess")]
#[case::sha_512_256_sess("SHA-512-256-sess")]
fn test_sess_algorithm_without_qop_is_unsupported(#[case] algorithm: &str) {
    let header = format!(r#"Digest realm="r", nonce="n", algorithm={algorithm}"#);
    assert!(select(&header).is_none());
}

#[test]
fn test_skips_sess_without_qop_and_uses_later_valid_digest() {
    assert_selected(
        r#"Digest realm="bad", nonce="one", algorithm=MD5-sess, Digest realm="good", nonce="two", algorithm=MD5"#,
        "good",
        "two",
    );
}

#[test]
fn test_rejects_header_unsafe_username_and_cnonce() {
    let challenge = select(r#"Digest realm="test", nonce="abc", qop="auth""#).unwrap();
    let nc = "00000001";
    assert!(simple(&challenge, "bad\x01user", "cnonce", nc).is_none());
    assert!(simple(&challenge, "a", "bad\x7Fcnonce", nc).is_none());
}

#[test]
fn test_rejects_header_unsafe_challenge_values() {
    let safe = select(r#"Digest realm="test", nonce="abc", qop="auth", opaque="safe""#).unwrap();
    let unsafe_realm = DigestChallenge {
        realm: PhpString::from("bad\x01realm"),
        ..safe.clone()
    };
    let unsafe_nonce = DigestChallenge {
        nonce: PhpString::from("bad\x7Fnonce"),
        ..safe.clone()
    };
    let unsafe_opaque = DigestChallenge {
        opaque: Some(PhpString::from("bad\x1Fopaque")),
        ..safe
    };
    for challenge in [unsafe_realm, unsafe_nonce, unsafe_opaque] {
        assert!(simple(&challenge, "a", "cnonce", "00000001").is_none());
    }
}

#[test]
fn test_rejects_unsafe_nonce_count() {
    let challenge = select(r#"Digest realm="test", nonce="abc", qop="auth""#).unwrap();
    assert!(simple(&challenge, "a", "cnonce", "00000001, stale=true").is_none());
    assert!(simple(&challenge, "a", "cnonce", "00000000").is_none());
    let header = simple(&challenge, "a", "cnonce", "00000002").unwrap();
    assert_contains(&header, &["nc=00000002"]);
}

#[test]
fn test_selects_strongest_supported_digest_challenge() {
    let challenge = assert_selected(
        r#"Digest realm="weak", nonce="one", qop="auth", algorithm=MD5, Digest realm="strong", nonce="two", qop="auth", algorithm=SHA-512-256"#,
        "strong",
        "two",
    );
    assert_eq!(challenge.algorithm.name, "SHA-512-256");
}

#[test]
fn test_rejects_non_utf8_charset() {
    let header = r#"Digest realm="test", nonce="abc", qop="auth", charset=ISO-8859-1"#;
    assert!(select(header).is_none());
}

#[test]
fn test_unknown_digest_algorithm_is_unsupported() {
    let header = r#"Digest realm="r", nonce="n", qop="auth", algorithm=SHA-999"#;
    assert!(select(header).is_none());
}

#[test]
fn test_generates_fips_sha512256_userhash_header_with_utf8_credentials() {
    let challenge = select(
        r#"Digest realm="api@example.org", qop="auth", algorithm=SHA-512-256, nonce="5TsQWLVdgBdmrQ0XsxbDODV+57QdFR34I9HAbC/RVvkK", opaque="HRPCssKJSGjCrkzDg8OhwpzCiGPChXYjwrI2QmXDnsOS", charset=UTF-8, userhash=true"#,
    )
    .unwrap();
    let header = authorization(
        "http://api.example.org/doe.json",
        &challenge,
        "Jäsøn Doe",
        "Secret, or not?",
        "NTg6RKcb9boFIAS3KrFK9BGeh+iDa/sm6jUMp2wds69v",
        "00000001",
    )
    .unwrap();
    assert_contains(
        &header,
        &[
            r#"username="793263caabb707a56211940d90411ea4a575adeccb7e360aeb624ed06ece9b0b""#,
            r#"response="3798d4131c277846293534c3edc11bd8a5e4cdcbff78b05db9d95eeb1cec68a5""#,
            "algorithm=SHA-512-256",
            r#"opaque="HRPCssKJSGjCrkzDg8OhwpzCiGPChXYjwrI2QmXDnsOS""#,
            "userhash=true",
        ],
    );
}
