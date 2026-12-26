//! Port of Cookie/SessionCookieJar.php: a cookie jar kept in the PHP
//! session, loaded when it is created and saved when it is dropped.
//!
//! PHP's `$_SESSION` is an explicit [`Session`] here, as guzzle-psr7's
//! `ServerRequest::fromGlobals()` takes the superglobals as input.
//!
//! Upstream: guzzlehttp/guzzle src/Cookie/SessionCookieJar.php

use std::fmt;
use std::sync::{Arc, Mutex};

use guzzle_promises::Exception;
use guzzle_promises::exception::Throws;
use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpObject, PhpString, Thrown, Value};

use super::cookie_jar::{CookieJar, CookieJarInterface, CookieRef, cookie_ref, jar_instance_of};
use super::file_cookie_jar::{decode_cookies, encode_cookies};
use crate::non_serializable_trait::serialize_exception;
use crate::php;

/// `$_SESSION`: the session array the jar reads and writes.
#[expect(
    clippy::disallowed_types,
    reason = "$_SESSION is shared by the jar and the code holding the session"
)]
pub type Session = Arc<Mutex<PhpArray>>;

/// `GuzzleHttp\Cookie\SessionCookieJar`.
#[expect(clippy::struct_excessive_bools, reason = "upstream's properties")]
pub struct SessionCookieJar {
    jar: CookieJar,
    session: Session,
    session_key: PhpString,
    store_session_cookies: bool,
    auto_save: bool,
}

impl SessionCookieJar {
    /// `GuzzleHttp\Cookie\SessionCookieJar`.
    pub const CLASS: &'static str = "GuzzleHttp\\Cookie\\SessionCookieJar";

    /// `new SessionCookieJar($sessionKey, $storeSessionCookies)`, with
    /// `$_SESSION` as `session`: loads the cookies under the key.
    pub fn new(session: Session, session_key: &[u8], store_session_cookies: bool) -> Throws<Self> {
        let mut jar = Self {
            jar: CookieJar::default(),
            session,
            session_key: PhpString::from(session_key),
            store_session_cookies,
            auto_save: false,
        };
        jar.load()?;
        jar.auto_save = true;
        Ok(jar)
    }

    /// `save()`: writes the cookies to persist to the session.
    pub fn save(&self) -> Throws<()> {
        let json = encode_cookies(&self.jar, self.store_session_cookies, 0)?;
        php::lock(&self.session).insert(
            Key::from_bytes(self.session_key.as_bytes()),
            Value::String(PhpString::from(json)),
        );
        Ok(())
    }

    fn load(&self) -> Throws<()> {
        let json = php::lock(&self.session)
            .get(&Key::from_bytes(self.session_key.as_bytes()))
            .cloned();
        let json = match json {
            None | Some(Value::Null) => return Ok(()),
            Some(Value::String(json)) => json,
            Some(_) => {
                return Err(Exception::new("RuntimeException", "Invalid cookie data").into_value());
            }
        };
        for cookie in decode_cookies(json.as_bytes(), "Invalid cookie data")? {
            self.jar.set_cookie(&cookie_ref(cookie))?;
        }
        Ok(())
    }

    /// The jar it extends.
    pub const fn jar(&self) -> &CookieJar {
        &self.jar
    }
}

impl Drop for SessionCookieJar {
    /// `__destruct()`: saves the jar to the session.
    fn drop(&mut self) {
        if self.auto_save {
            let _ = self.save();
        }
    }
}

impl CookieJarInterface for SessionCookieJar {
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

impl PhpObject for SessionCookieJar {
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

impl fmt::Debug for SessionCookieJar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionCookieJar")
            .field("jar", &self.jar)
            .finish_non_exhaustive()
    }
}
