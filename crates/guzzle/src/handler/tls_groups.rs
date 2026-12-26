//! Port of Handler/TlsGroups.php: the `crypto_groups` option.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/TlsGroups.php

use guzzle_promises::exception::Throws;
use php2rs_compatibility_tools::value::Value;

use super::tls_version::ordinal;
use crate::exception::invalid_argument;

/// The IANA names of the TLS groups in lower case, and the spelling that
/// every OpenSSL release with the group accepts. An OpenSSL group list can
/// also hold syntax that falls back to other groups, so no other name is
/// let through.
const OPENSSL_NAMES: [(&str, &str); 11] = [
    ("mlkem1024", "MLKEM1024"),
    ("mlkem512", "MLKEM512"),
    ("mlkem768", "MLKEM768"),
    ("secp256r1", "P-256"),
    ("secp256r1mlkem768", "SecP256r1MLKEM768"),
    ("secp384r1", "P-384"),
    ("secp384r1mlkem1024", "SecP384r1MLKEM1024"),
    ("secp521r1", "P-521"),
    ("x25519", "X25519"),
    ("x25519mlkem768", "X25519MLKEM768"),
    ("x448", "X448"),
];

fn invalid(message: &str) -> Value {
    invalid_argument(message, 0, None)
}

/// `TlsGroups::normalize($groups)`: the groups as OpenSSL names them, each
/// once.
pub fn normalize(groups: &Value) -> Throws<Vec<&'static str>> {
    let groups = match groups {
        Value::Array(groups) if groups.iter().next().is_some() => groups,
        _ => {
            return Err(invalid(
                "Invalid crypto_groups request option: a non-empty list of group names is \
                 required",
            ));
        }
    };
    let mut normalized = Vec::new();
    for group in groups.values() {
        let known = OPENSSL_NAMES.iter().find(|(name, _)| match group {
            Value::String(group) => group.as_bytes().eq_ignore_ascii_case(name.as_bytes()),
            _ => false,
        });
        let Some(&(_, name)) = known else {
            return Err(invalid(
                "Invalid crypto_groups request option: unknown group provided",
            ));
        };
        if !normalized.contains(&name) {
            normalized.push(name);
        }
    }
    Ok(normalized)
}

/// `TlsGroups::assertRange($max)`.
pub fn assert_range(max: Option<&Value>) -> Throws<()> {
    let max = max.filter(|max| !matches!(max, Value::Null));
    if let Some(max) = max
        && ordinal("crypto_method_max", max)? < 13
    {
        return Err(invalid(
            "Invalid crypto_method_max request option: crypto_groups requires TLS 1.3",
        ));
    }
    Ok(())
}
