//! Stand-ins for PHP functions that php-value does not have yet. They move
//! to php2rust/compatibility-tools; until then they are private to this
//! crate and only here:
//!
//! - `hash`: `hash()` with `md5`, `sha256` and `sha512/256`;
//! - `hash_hmac_sha256`: `hash_hmac('sha256', ..., true)`;
//! - `random_bytes`: `random_bytes()`;
//! - `getenv`: `getenv()`;
//! - `hrtime`: `hrtime()`, as seconds;
//! - `usleep`: `usleep()`.
//!
//! Closures that throw, `is_callable()` and calling a value are in
//! [`php`](crate::php), which is public: callers make handlers with them.
//!
//! Upstream: none

use std::sync::LazyLock;
use std::time::{Duration, Instant};
use std::{env, thread};

use guzzle_promises::exception::Throws;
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
