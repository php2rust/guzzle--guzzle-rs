//! Stand-ins for PHP functions that php-value does not have yet. They move
//! to php2rust/compatibility-tools; until then they are private to this
//! crate and only here:
//!
//! - `hash`: `hash()` with `md5`, `sha256` and `sha512/256`;
//! - `hash_hmac_sha256`: `hash_hmac('sha256', ..., true)`;
//! - `random_bytes`: `random_bytes()`;
//! - `getenv`: `getenv()`;
//! - `hrtime`: `hrtime()`, as seconds;
//! - `usleep`: `usleep()`;
//! - `str_replace`: `str_replace()` of one string (php2rust-runtime has
//!   one, for running scripts);
//! - `htmlspecialchars`: `htmlspecialchars()` with `ENT_COMPAT |
//!   ENT_SUBSTITUTE` (php-value's has `ENT_QUOTES` only).
//!
//! Closures that throw, `is_callable()` and calling a value are in
//! [`php`](crate::php), which is public: callers make handlers with them.
//!
//! Upstream: none

use std::sync::LazyLock;
use std::time::{Duration, Instant};
use std::{env, thread};

use guzzle_promises::exception::Throws;
use guzzle_psr7::rfc3986::split_on;
use hmac::{Hmac, Mac as _};
use md5::{Digest as _, Md5};
use php_value::PhpString;
use php_value::url::bin2hex;
use sha2::{Sha256, Sha512_256};

use crate::php::error;

/// A hash algorithm of [`hash`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HashAlgorithm {
    /// `md5`.
    Md5,
    /// `sha256`.
    Sha256,
    /// `sha512/256`.
    Sha512_256,
}

/// `hash($algo, $data)`: the lower-case hex digest.
pub fn hash(algorithm: HashAlgorithm, data: &[u8]) -> Vec<u8> {
    match algorithm {
        HashAlgorithm::Md5 => bin2hex(&Md5::digest(data)),
        HashAlgorithm::Sha256 => bin2hex(&Sha256::digest(data)),
        HashAlgorithm::Sha512_256 => bin2hex(&Sha512_256::digest(data)),
    }
}

/// `hash_hmac('sha256', $data, $key, true)`.
pub fn hash_hmac_sha256(data: &[u8], key: &[u8]) -> Throws<Vec<u8>> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key)
        .map_err(|_| error("ValueError", "Invalid HMAC key length"))?;
    mac.update(data);
    Ok(mac.finalize().into_bytes().to_vec())
}

/// `random_bytes($length)`.
pub fn random_bytes<const N: usize>() -> Throws<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| {
        error(
            "Random\\RandomException",
            "Failed to retrieve randomness from the operating system",
        )
    })?;
    Ok(bytes)
}

/// `getenv($name)`: `None` for `false`.
pub fn getenv(name: &str) -> Option<PhpString> {
    env::var_os(name).map(|value| PhpString::from(value.as_encoded_bytes()))
}

/// The start of [`hrtime`]'s count: an arbitrary point in the past.
static ORIGIN: LazyLock<Instant> = LazyLock::new(|| {
    let now = Instant::now();
    now.checked_sub(Duration::from_secs(1)).unwrap_or(now)
});

/// `hrtime(true) / 1e9`.
pub fn hrtime() -> f64 {
    ORIGIN.elapsed().as_secs_f64()
}

/// `usleep($microseconds)`; nothing for zero or less.
pub fn usleep(microseconds: i64) {
    if let Ok(microseconds) = u64::try_from(microseconds)
        && microseconds > 0
    {
        thread::sleep(Duration::from_micros(microseconds));
    }
}

/// `str_replace($search, $replace, $subject)`.
pub fn str_replace(search: &[u8], replace: &[u8], subject: &[u8]) -> Vec<u8> {
    if search.is_empty() {
        return subject.to_vec();
    }
    split_on(subject, search).join(replace)
}

/// `htmlspecialchars($string, ENT_COMPAT | ENT_SUBSTITUTE, 'UTF-8')`.
pub fn htmlspecialchars(string: &[u8]) -> Vec<u8> {
    let mut escaped = String::with_capacity(string.len());
    let mut rest = string;
    while !rest.is_empty() {
        let (valid, invalid) = rest
            .utf8_chunks()
            .next()
            .map_or(("", &rest[..0]), |chunk| (chunk.valid(), chunk.invalid()));
        for c in valid.chars() {
            match c {
                '&' => escaped.push_str("&amp;"),
                '"' => escaped.push_str("&quot;"),
                '<' => escaped.push_str("&lt;"),
                '>' => escaped.push_str("&gt;"),
                c => escaped.push(c),
            }
        }
        rest = &rest[valid.len()..];
        if !invalid.is_empty() {
            escaped.push(char::REPLACEMENT_CHARACTER);
            rest = &rest[complete_sequence(rest).unwrap_or(invalid.len())..];
        }
    }
    escaped.into_bytes()
}

/// The length of a sequence of three or four bytes whose code point is no
/// valid one (a surrogate, an overlong form): PHP replaces it as a whole,
/// Rust byte by byte.
fn complete_sequence(bytes: &[u8]) -> Option<usize> {
    let length = match bytes.first()? {
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return None,
    };
    bytes
        .get(1..length)?
        .iter()
        .all(|byte| matches!(byte, 0x80..=0xbf))
        .then_some(length)
}

#[cfg(test)]
mod tests {
    use super::htmlspecialchars;

    /// Recorded with PHP 8.4.27.
    #[test]
    fn htmlspecialchars_substitutes_invalid_utf8() {
        for (string, expected) in [
            (b"a\xC3b".as_slice(), "a\u{FFFD}b"),
            (b"a\xE2\x80b", "a\u{FFFD}b"),
            (b"\xF0\x9F\x98x", "\u{FFFD}x"),
            (b"\xED\xA0\x80", "\u{FFFD}"),
            (b"\xC0\xAE", "\u{FFFD}\u{FFFD}"),
            (b"\xF4\x90\x80\x80", "\u{FFFD}"),
            (b"\xFF&<>\"'", "\u{FFFD}&amp;&lt;&gt;&quot;'"),
            (b"\xE2\x28\xA1", "\u{FFFD}(\u{FFFD}"),
            (b"\xE2\x80", "\u{FFFD}"),
        ] {
            assert_eq!(htmlspecialchars(string), expected.as_bytes());
        }
    }
}
