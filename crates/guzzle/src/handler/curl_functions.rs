//! The functions of PHP's curl extension that upstream's tests replace.
//!
//! tests/bootstrap.php defines them again in `GuzzleHttp\Handler`, so that
//! the tests see what the handlers set and can make a call fail. Here the
//! handlers call them through this module. Without [`capture`] they only
//! call php2rust-curl.
//!
//! Upstream: none

use std::cell::RefCell;

use guzzle_promises::exception::Throws;
use php_curl::constants::CURLOPT_CUSTOMREQUEST;
use php_curl::{CurlHandle, CurlShareHandle};
use php_value::{Key, PhpArray, Value};

use crate::php::from_thrown;

/// What upstream's tests keep in `$_SERVER`, for one thread.
#[derive(Debug, Clone, Default)]
pub struct Capture {
    /// `_curl`: the options set since the last `CURLOPT_CUSTOMREQUEST`.
    pub options: PhpArray,
    /// `_curl_owner`: the handle of `options`.
    pub owner: Option<CurlHandle>,
    /// `curl_setopt_fail`: the option that cannot be set.
    pub setopt_fail: Option<i64>,
    /// `curl_getinfo`: what `curl_getinfo()` says for some options.
    pub getinfo: Vec<(i64, Value)>,
    /// `_curl_share_init_count`.
    pub share_init_count: usize,
    /// `_curl_share`: the options and values given to
    /// `curl_share_setopt()`.
    pub share: Vec<(i64, i64)>,
    /// `curl_share_setopt_fail`: the lock data that cannot be set.
    pub share_setopt_fail: Option<i64>,
}

thread_local! {
    static CAPTURE: RefCell<Option<Capture>> = const { RefCell::new(None) };
}

/// Starts a capture on this thread (`$_SERVER['curl_test'] = true`).
pub fn capture(start: Capture) {
    // Dropped here, when nothing borrows the capture any more: a callback in
    // it may own a handler, which calls this module when it goes
    drop(CAPTURE.replace(Some(start)));
}

/// What has been captured on this thread so far.
pub fn captured() -> Capture {
    CAPTURE.with_borrow(Clone::clone).unwrap_or_default()
}

/// Changes the capture of this thread, if there is one. `change` must not
/// drop a value or a handle (see [`capture`]).
fn record<T>(change: impl FnOnce(&mut Capture) -> T) -> Option<T> {
    let changed = CAPTURE.try_with(|capture| capture.borrow_mut().as_mut().map(change));
    // The thread ends
    changed.ok().flatten()
}

/// `curl_setopt($handle, $option, $value)`.
pub(crate) fn curl_setopt(handle: &CurlHandle, option: i64, value: &Value) -> Throws<bool> {
    let recorded = record(|capture| {
        let previous = (capture.options.clone(), capture.owner.clone());
        if option == CURLOPT_CUSTOMREQUEST {
            capture.options = PhpArray::new();
            capture.owner = Some(handle.clone());
        }
        if !matches!(value, Value::Null) {
            capture.options.insert(Key::Int(option), value.clone());
        } else if capture.owner.as_ref() == Some(handle) {
            // Late cleanup of another handle must not touch the capture
            let _ = capture.options.remove(&Key::Int(option));
        }
        (capture.setopt_fail == Some(option), previous)
    });
    if recorded.is_some_and(|(fails, _)| fails) {
        return Ok(false);
    }
    php_curl::curl_setopt(handle, option, value).map_err(from_thrown)
}

/// `curl_getinfo($handle, $option)`.
pub(crate) fn curl_getinfo(handle: &CurlHandle, option: i64) -> Value {
    let given = record(|capture| {
        let mut given = capture.getinfo.iter();
        given.find_map(|(id, value)| (*id == option).then(|| value.clone()))
    });
    given
        .flatten()
        .unwrap_or_else(|| php_curl::curl_getinfo(handle, Some(option)))
}

/// `curl_share_init()`.
pub(crate) fn curl_share_init() -> Throws<CurlShareHandle> {
    let _ = record(|capture| capture.share_init_count += 1);
    php_curl::curl_share_init().map_err(from_thrown)
}

/// `curl_share_setopt($handle, $option, $value)`.
pub(crate) fn curl_share_setopt(handle: &CurlShareHandle, option: i64, value: i64) -> Throws<bool> {
    let fails = record(|capture| {
        capture.share.push((option, value));
        capture.share_setopt_fail == Some(value)
    });
    if fails == Some(true) {
        return Ok(false);
    }
    php_curl::curl_share_setopt(handle, option, &Value::Int(value)).map_err(from_thrown)
}
