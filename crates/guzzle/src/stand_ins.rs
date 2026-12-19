//! Stand-ins for PHP functions that php-value does not have yet. They move
//! to php2rust/compatibility-tools; until then they are private to this
//! crate and only here:
//!
//! - `getenv`: `getenv()`;
//! - `usleep`: `usleep()`;
//! - `str_replace`: `str_replace()` of one string (php2rust-runtime has
//!   one, for running scripts);
//! - `htmlspecialchars`: `htmlspecialchars()` with `ENT_COMPAT |
//!   ENT_SUBSTITUTE` (php-value's has `ENT_QUOTES` only);
//! - `rtrim`: `rtrim()`;
//! - `gethostname`: `gethostname()`;
//! - `stdout`: `STDOUT`, the stream `php://stdout`.
//!
//! Closures that throw, `is_callable()` and calling a value are in
//! [`php`](crate::php), which is public: callers make handlers with them.
//!
//! Upstream: none

use std::io::{self, Write as _};
use std::sync::LazyLock;
use std::time::Duration;
use std::{env, thread};

use guzzle_psr7::rfc3986::split_on;
use php_value::stream::{CustomStream, Resource, warn_custom};
use php_value::{PhpArray, PhpString, Thrown, Value};

/// `getenv($name)`: `None` for `false`.
pub fn getenv(name: &str) -> Option<PhpString> {
    env::var_os(name).map(|value| PhpString::from(value.as_encoded_bytes()))
}

/// `gethostname()`.
pub fn gethostname() -> PhpString {
    PhpString::from(gethostname::gethostname().as_encoded_bytes())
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

/// `rtrim($string)`.
pub fn rtrim(string: &[u8]) -> &[u8] {
    let kept = string
        .iter()
        .rposition(|byte| !b" \n\r\t\x0B\0".contains(byte));
    kept.map_or(&[], |last| &string[..=last])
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

/// The stream `php://stdout` on a pipe.
struct Stdout {
    position: i64,
}

impl Stdout {
    /// Reading from a stream that is open for writing only.
    fn refuse_read() {
        warn_custom("Read of 8192 bytes failed with errno=9 Bad file descriptor".to_owned());
    }
}

impl CustomStream for Stdout {
    fn read(&mut self, _length: usize) -> Result<Option<Vec<u8>>, Thrown> {
        Self::refuse_read();
        Ok(None)
    }

    fn write(&mut self, data: &[u8]) -> Result<Option<i64>, Thrown> {
        let mut stdout = io::stdout().lock();
        if stdout
            .write_all(data)
            .and_then(|()| stdout.flush())
            .is_err()
        {
            return Ok(None);
        }
        let written = data.len().try_into().unwrap_or(i64::MAX);
        self.position = self.position.saturating_add(written);
        Ok(Some(written))
    }

    fn eof(&mut self) -> Result<bool, Thrown> {
        Ok(false)
    }

    fn tell(&mut self) -> Option<i64> {
        Some(self.position)
    }

    fn seek(&mut self, _offset: i64, _whence: i64) -> Result<i64, Thrown> {
        Ok(-1)
    }

    fn contents(&mut self, _length: Option<usize>) -> Result<Option<Vec<u8>>, Thrown> {
        Self::refuse_read();
        Ok(Some(Vec::new()))
    }

    fn meta_data(&mut self) -> PhpArray {
        [
            ("timed_out", Value::Bool(false)),
            ("blocked", Value::Bool(true)),
            ("eof", Value::Bool(false)),
            ("wrapper_type", Value::from("PHP")),
            ("stream_type", Value::from("STDIO")),
            ("mode", Value::from("wb")),
            ("unread_bytes", Value::Int(0)),
            ("seekable", Value::Bool(false)),
            ("uri", Value::from("php://stdout")),
        ]
        .into_iter()
        .collect()
    }

    fn flush(&mut self) -> Result<bool, Thrown> {
        Ok(true)
    }
}

/// PHP's `STDOUT`.
pub fn stdout() -> Resource {
    static STDOUT: LazyLock<Resource> = LazyLock::new(|| Resource::custom(Stdout { position: 0 }));
    STDOUT.clone()
}
