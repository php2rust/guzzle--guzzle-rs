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
//!   ENT_SUBSTITUTE` (php-value's has `ENT_QUOTES` only);
//! - `gethostname`: `gethostname()`;
//! - `idn_to_ascii`: ext-intl's `idn_to_ascii()`, with the `idna` crate;
//! - `idna_uri_for`: `GuzzleHttp\Psr7\Idna::uriFor()`, which guzzle-psr7
//!   has without any conversion.
//!
//! Closures that throw, `is_callable()` and calling a value are in
//! [`php`](crate::php), which is public: callers make handlers with them.
//!
//! Upstream: none

use std::borrow::Cow;
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use std::{env, thread};

use guzzle_promises::exception::Throws;
use guzzle_psr7::idna::has_non_ascii_data;
use guzzle_psr7::rfc3986::{is_valid_host, split_on};
use guzzle_psr7::uri::HOST_PORT_DEPRECATION;
use guzzle_psr7::{Uri, uri_parser};
use hmac::{Hmac, Mac as _};
use idna::uts46::{AsciiDenyList, DnsLength, Hyphens, Uts46};
use md5::{Digest as _, Md5};
use php_value::url::bin2hex;
use php_value::{Key, PhpString, Value};
use psr_http_message::Uri as PsrUri;
use sha2::{Sha256, Sha512_256};
use symfony_deprecation_contracts::trigger_deprecation;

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

/// `gethostname()`.
pub fn gethostname() -> PhpString {
    PhpString::from(gethostname::gethostname().as_encoded_bytes())
}

/// `IDNA_DEFAULT`.
pub const IDNA_DEFAULT: i64 = 0;
/// `IDNA_USE_STD3_RULES`.
const IDNA_USE_STD3_RULES: i64 = 2;
/// `IDNA_NONTRANSITIONAL_TO_ASCII`.
pub const IDNA_NONTRANSITIONAL_TO_ASCII: i64 = 16;

/// `GuzzleHttp\Psr7\Idna::uriFor($uri, $options)` of a URI without a
/// percent-encoded host that is not ASCII: the URI with its host in ASCII,
/// `None` where upstream throws.
pub fn idna_uri_for(uri: &[u8], options: i64) -> Option<PsrUri> {
    let parts = uri_parser::parse(uri).filter(|_| has_non_ascii_data(uri));
    let host = parts
        .as_ref()
        .and_then(|parts| parts.get(&Key::from("host")));
    let (Some(Value::String(host)), Some(mut parts)) = (host.cloned(), parts) else {
        return Uri::new(uri).ok();
    };
    if !has_non_ascii_data(host.as_bytes()) {
        return Uri::new(uri).ok();
    }
    // ICU can take quadratic time, and no valid name needs more characters.
    let characters = str::from_utf8(host.as_bytes()).ok()?.chars().count();
    let ascii = (characters <= 1024)
        .then(|| idn_to_ascii(host.as_bytes(), options))
        .flatten()
        .filter(|ascii| {
            let plain = |b: u8| b.is_ascii_graphic() && !b"%[]".contains(&b);
            !ascii.is_empty() && ascii.bytes().all(plain) && is_valid_host(ascii.as_bytes())
        })?;
    parts.insert("host", Value::from(ascii));
    if !parts.contains_key(&Key::from("scheme")) && !uri.starts_with(b"//") {
        trigger_deprecation(b"guzzlehttp/psr7", b"3.6", HOST_PORT_DEPRECATION);
    }
    Uri::from_parts(&parts).ok()
}

/// `idn_to_ascii($domain, $options, INTL_IDNA_VARIANT_UTS46)`: `None` for
/// `false`.
///
/// Without `IDNA_NONTRANSITIONAL_TO_ASCII` the processing is transitional
/// (`ß` is `ss`), as ICU does up to version 75; the `idna` crate has only
/// the other one, so this maps the four characters that differ first. The
/// crate always checks the bidi and joiner rules, which ICU does only with
/// `IDNA_CHECK_BIDI` and `IDNA_CHECK_CONTEXTJ`.
pub fn idn_to_ascii(domain: &[u8], options: i64) -> Option<String> {
    let mut domain = Cow::Borrowed(str::from_utf8(domain).ok()?);
    if options & IDNA_NONTRANSITIONAL_TO_ASCII == 0 && !domain.is_ascii() {
        domain = domain
            .replace(['\u{DF}', '\u{1E9E}'], "ss")
            .replace('\u{3C2}', "\u{3C3}")
            .replace(['\u{200C}', '\u{200D}'], "")
            .into();
    }
    let deny_list = if options & IDNA_USE_STD3_RULES == 0 {
        AsciiDenyList::EMPTY
    } else {
        AsciiDenyList::STD3
    };
    Uts46::new()
        .to_ascii(
            domain.as_bytes(),
            deny_list,
            Hyphens::Check,
            DnsLength::VerifyAllowRootDot,
        )
        .ok()
        .map(Cow::into_owned)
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
    use super::{IDNA_USE_STD3_RULES, htmlspecialchars, idn_to_ascii};

    /// Recorded with PHP 8.4.27 and ICU 72.1.
    #[test]
    fn idn_to_ascii_converts_as_icu() {
        for (domain, default, nontransitional) in [
            (
                "яндекс.рф",
                Some("xn--d1acpjx3f.xn--p1ai"),
                Some("xn--d1acpjx3f.xn--p1ai"),
            ),
            ("faß.de", Some("fass.de"), Some("xn--fa-hia.de")),
            (
                "βόλος.com",
                Some("xn--nxasmq6b.com"),
                Some("xn--nxasmm1c.com"),
            ),
            ("-яндекс.рф", None, None),
            ("яндекс-.рф", None, None),
            ("ab--cd.com", None, None),
            (
                "evil.example\u{FF0F}.good.example",
                Some("evil.example/.good.example"),
                Some("evil.example/.good.example"),
            ),
            (
                "127.0.0.\u{FF11}\u{3002}",
                Some("127.0.0.1."),
                Some("127.0.0.1."),
            ),
            ("127.0.0.1..", None, None),
            ("a..b", None, None),
            (".a", None, None),
            ("a_b.com", Some("a_b.com"), Some("a_b.com")),
            ("a b.com", Some("a b.com"), Some("a b.com")),
            ("xn--0.test", None, None),
            (
                "xn--fa-hia.de",
                Some("xn--fa-hia.de"),
                Some("xn--fa-hia.de"),
            ),
            ("\u{AD}", None, None),
            ("0", Some("0"), Some("0")),
            ("\u{301}x.com", None, None),
        ] {
            assert_eq!(
                idn_to_ascii(domain.as_bytes(), 0).as_deref(),
                default,
                "{domain}"
            );
            assert_eq!(
                idn_to_ascii(domain.as_bytes(), 16).as_deref(),
                nontransitional,
                "{domain}"
            );
        }
        for domain in ["a_b.com", "a b.com", "a%b", "good.example\u{FF1A}8080"] {
            assert_eq!(
                idn_to_ascii(domain.as_bytes(), IDNA_USE_STD3_RULES),
                None,
                "{domain}"
            );
        }
        assert_eq!(idn_to_ascii(b"\xFF.com", 0), None);
    }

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
