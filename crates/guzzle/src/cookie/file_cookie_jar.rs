//! Port of Cookie/FileCookieJar.php: a cookie jar saved to a JSON file,
//! loaded when it is created and saved when it is dropped.
//!
//! Upstream: guzzlehttp/guzzle src/Cookie/FileCookieJar.php

use std::{fmt, fs};

use guzzle_promises::Exception;
use guzzle_promises::exception::Throws;
use guzzle_psr7::uri_redactor::redact_user_info_in_filename;
use guzzle_psr7::{Request, Response, diagnostic_value};
use php2rs_compatibility_tools::value as php_value;
use php2rs_compatibility_tools::value::json::{self, JSON_HEX_TAG, JsonError};
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpObject, Thrown, Value, path};

use super::cookie_jar::{
    CookieJar, CookieJarInterface, CookieRef, cookie_ref, jar_instance_of, snapshot,
};
use super::set_cookie::SetCookie;
use crate::exception::instance_of;
use crate::non_serializable_trait::serialize_exception;

/// `new \RuntimeException($message, 0, $previous)`.
fn runtime(message: impl Into<php_value::PhpString>, previous: Option<Value>) -> Value {
    let mut exception = Exception::new("RuntimeException", message);
    if let Some(previous) = previous {
        exception = exception.with_previous(previous);
    }
    exception.into_value()
}

/// `new \JsonException()` for a JSON error.
fn json_exception(error: JsonError) -> Value {
    Exception::new("JsonException", error.message())
        .with_code(error.code())
        .into_value()
}

/// The JSON `save()` writes: the cookies to persist, each with its
/// `HostOnly` flag.
pub(crate) fn encode_cookies(
    jar: &CookieJar,
    store_session_cookies: bool,
    flags: i64,
) -> Throws<String> {
    let mut list = PhpArray::new();
    for cookie in jar.cookies() {
        let cookie = snapshot(&cookie);
        if CookieJar::should_persist(&cookie, store_session_cookies) {
            let mut data = cookie.to_array();
            data.insert("HostOnly", Value::Bool(cookie.get_host_only()));
            let _ = list.push(Value::Array(data));
        }
    }
    let encoded = json::encode(&Value::Array(list), flags, 512);
    match encoded {
        Ok(json::Encoded {
            json: Some(json), ..
        }) => Ok(json),
        Ok(json::Encoded { error, .. }) => Err(runtime(
            "Unable to encode cookie data",
            error.map(json_exception),
        )),
        Err(_) => Err(runtime("Unable to encode cookie data", None)),
    }
}

/// The cookies of `load()`'s JSON; `message` is the exception message
/// for invalid data.
pub(crate) fn decode_cookies(json: &[u8], message: &str) -> Throws<Vec<SetCookie>> {
    let data = json::decode_assoc(json, 512, false)
        .map_err(|e| runtime(message, Some(json_exception(e))))?;
    let first = json.iter().find(|b| !b" \t\n\r".contains(b));
    let Value::Array(data) = data else {
        return Err(runtime(message, None));
    };
    if first != Some(&b'[') {
        return Err(runtime(message, None));
    }
    let mut cookies = Vec::new();
    for cookie in data.values() {
        let Value::Array(cookie) = cookie else {
            return Err(runtime(message, None));
        };
        if !matches!(cookie.get(&Key::from("HostOnly")), Some(Value::Bool(_))) {
            return Err(runtime(message, None));
        }
        let cookie = SetCookie::new(cookie).map_err(|e| {
            if instance_of(&e, "InvalidArgumentException") {
                runtime(message, Some(e))
            } else {
                e
            }
        })?;
        cookies.push(cookie);
    }
    Ok(cookies)
}

/// The filename for a message: without the credentials of a URL.
fn safe_name(filename: &[u8]) -> String {
    diagnostic_value::escape(&redact_user_info_in_filename(filename, filename))
}

/// `GuzzleHttp\Cookie\FileCookieJar`.
#[expect(clippy::struct_excessive_bools, reason = "upstream's properties")]
pub struct FileCookieJar {
    jar: CookieJar,
    filename: Vec<u8>,
    store_session_cookies: bool,
    auto_save: bool,
}

impl FileCookieJar {
    /// `GuzzleHttp\Cookie\FileCookieJar`.
    pub const CLASS: &'static str = "GuzzleHttp\\Cookie\\FileCookieJar";

    /// `new FileCookieJar($cookieFile, $storeSessionCookies)`: loads the
    /// file when it exists.
    pub fn new(cookie_file: &[u8], store_session_cookies: bool) -> Throws<Self> {
        let mut jar = Self {
            jar: CookieJar::default(),
            filename: cookie_file.to_vec(),
            store_session_cookies,
            auto_save: false,
        };
        if path::to_path(cookie_file).is_some_and(|p| p.exists()) {
            jar.load(cookie_file)?;
        }
        jar.auto_save = true;
        Ok(jar)
    }

    /// `save($filename)`.
    pub fn save(&self, filename: &[u8]) -> Throws<()> {
        let json = encode_cookies(&self.jar, self.store_session_cookies, JSON_HEX_TAG)?;
        let written = path::to_path(filename).is_some_and(|p| fs::write(&p, json).is_ok());
        if !written {
            return Err(runtime(
                format!("Unable to save file {}", safe_name(filename)),
                None,
            ));
        }
        restrict_to_owner(filename);
        Ok(())
    }

    /// `load($filename)`.
    pub fn load(&self, filename: &[u8]) -> Throws<()> {
        let Some(json) = path::to_path(filename).and_then(|p| fs::read(p).ok()) else {
            return Err(runtime(
                format!("Unable to load file {}", safe_name(filename)),
                None,
            ));
        };
        if json.is_empty() {
            return Ok(());
        }
        let message = format!("Invalid cookie file: {}", safe_name(filename));
        for cookie in decode_cookies(&json, &message)? {
            self.jar.set_cookie(&cookie_ref(cookie))?;
        }
        Ok(())
    }

    /// The jar it extends.
    pub const fn jar(&self) -> &CookieJar {
        &self.jar
    }
}

/// `@chmod($filename, 0600)`.
#[cfg(unix)]
fn restrict_to_owner(filename: &[u8]) {
    use std::os::unix::fs::PermissionsExt;
    if let Some(p) = path::to_path(filename) {
        let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o600));
    }
}

/// `@chmod($filename, 0600)`: Windows has no such mode.
#[cfg(not(unix))]
const fn restrict_to_owner(_filename: &[u8]) {}

impl Drop for FileCookieJar {
    /// `__destruct()`: saves the jar to its file.
    fn drop(&mut self) {
        if self.auto_save {
            let _ = self.save(&self.filename);
        }
    }
}

impl CookieJarInterface for FileCookieJar {
    fn with_cookie_header(&self, request: &Request) -> Throws<Request> {
        self.jar.with_cookie_header(request)
    }

    fn extract_cookies(&self, request: &Request, response: &Response) -> Throws<()> {
        self.jar.extract_cookies(request, response)
    }

    fn set_cookie(&self, cookie: &CookieRef) -> Throws<bool> {
        self.jar.set_cookie(cookie)
    }

    fn clear(&self, domain: Option<&[u8]>, path: Option<&[u8]>, name: Option<&[u8]>) {
        self.jar.clear(domain, path, name);
    }

    fn clear_session_cookies(&self) {
        self.jar.clear_session_cookies();
    }

    fn to_array(&self) -> Vec<PhpArray> {
        self.jar.to_array()
    }

    fn count(&self) -> usize {
        CookieJarInterface::count(&self.jar)
    }

    fn cookies(&self) -> Vec<CookieRef> {
        self.jar.cookies()
    }
}

impl PhpObject for FileCookieJar {
    fn class(&self) -> &str {
        Self::CLASS
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn serialize_exception(&self) -> Option<Thrown> {
        Some(serialize_exception(self.class()))
    }

    fn instance_of(&self, class: &str) -> bool {
        class.trim_start_matches('\\') == Self::CLASS || jar_instance_of(class)
    }

    fn php_count(&self) -> Option<Result<i64, Thrown>> {
        Some(Ok(
            i64::try_from(CookieJarInterface::count(self)).unwrap_or(i64::MAX)
        ))
    }
}

impl fmt::Debug for FileCookieJar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileCookieJar")
            .field("jar", &self.jar)
            .finish_non_exhaustive()
    }
}
