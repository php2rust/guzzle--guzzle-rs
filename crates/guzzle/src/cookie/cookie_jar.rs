//! Port of Cookie/CookieJar.php and Cookie/CookieJarInterface.php: the
//! cookies of a client, taken from responses and added to requests.
//!
//! A jar holds its cookies as [`CookieRef`]s: PHP code gets the stored
//! `SetCookie` objects back (`getCookieByName()`, the iterator) and can
//! change them in place.
//!
//! Upstream: guzzlehttp/guzzle src/Cookie/CookieJar.php src/Cookie/CookieJarInterface.php

use std::cmp::Reverse;
use std::fmt;
use std::sync::{Arc, Mutex};

use guzzle_promises::exception::Throws;
use guzzle_psr7::utils::{ascii_to_lower, caseless_equals};
use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::value::{Object, PhpArray, PhpObject, PhpString, Thrown, Value};
use psr_http_message::{MessageInterface, RequestInterface};

use super::set_cookie::SetCookie;
use crate::handler::header_processor::trim;
use crate::host_identity;
use crate::php::{self, error, from_thrown};

/// A stored cookie: the `SetCookie` object the jar and PHP code share.
#[expect(
    clippy::disallowed_types,
    reason = "a SetCookie object is shared by the jar and the code holding it"
)]
pub type CookieRef = Arc<Mutex<SetCookie>>;

/// A cookie as a shared object.
#[expect(
    clippy::disallowed_types,
    reason = "a SetCookie object is shared by the jar and the code holding it"
)]
pub fn cookie_ref(cookie: SetCookie) -> CookieRef {
    Arc::new(Mutex::new(cookie))
}

/// The cookie's current state.
pub fn snapshot(cookie: &CookieRef) -> SetCookie {
    php::lock(cookie).clone()
}

/// `GuzzleHttp\Cookie\CookieJarInterface`.
pub trait CookieJarInterface: PhpObject {
    /// `withCookieHeader($request)`: the request with the `Cookie` header
    /// of the cookies that match it.
    fn with_cookie_header(&self, request: &Request) -> Throws<Request>;

    /// `extractCookies($request, $response)`: stores the cookies the
    /// response sets.
    fn extract_cookies(&self, request: &Request, response: &Response) -> Throws<()>;

    /// `setCookie($cookie)`: whether the cookie was stored.
    fn set_cookie(&self, cookie: &CookieRef) -> Throws<bool>;

    /// `clear($domain, $path, $name)`.
    fn clear(&self, domain: Option<&[u8]>, path: Option<&[u8]>, name: Option<&[u8]>);

    /// `clearSessionCookies()`.
    fn clear_session_cookies(&self);

    /// `toArray()`.
    fn to_array(&self) -> Vec<PhpArray>;

    /// `count()`.
    fn count(&self) -> usize;

    /// `getIterator()->getArrayCopy()`: the stored cookies.
    fn cookies(&self) -> Vec<CookieRef>;
}

/// The cookie jar a PHP value holds (`$value instanceof
/// CookieJarInterface`).
pub fn as_cookie_jar(value: &Value) -> Option<&dyn CookieJarInterface> {
    let Value::Object(object) = value else {
        return None;
    };
    jar_of(object)
}

fn jar_of(object: &Object) -> Option<&dyn CookieJarInterface> {
    if let Some(jar) = object.downcast_ref::<CookieJar>() {
        return Some(jar);
    }
    if let Some(jar) = object.downcast_ref::<super::file_cookie_jar::FileCookieJar>() {
        return Some(jar);
    }
    object
        .downcast_ref::<super::session_cookie_jar::SessionCookieJar>()
        .map(|jar| jar as &dyn CookieJarInterface)
}

const MAX_SET_COOKIE_FIELD_LENGTH: usize = 8190;
const MAX_SET_COOKIE_FIELDS: usize = 50;
const MAX_REQUEST_COOKIES: usize = 150;
const MAX_COOKIE_HEADER_LENGTH: usize = 8190;

/// `GuzzleHttp\Cookie\CookieJar`.
#[derive(Default)]
pub struct CookieJar {
    cookies: Mutex<Vec<CookieRef>>,
    strict_mode: bool,
}

impl CookieJar {
    /// `GuzzleHttp\Cookie\CookieJar`.
    pub const CLASS: &'static str = "GuzzleHttp\\Cookie\\CookieJar";

    /// `new CookieJar($strictMode, $cookieArray)`: each cookie is a
    /// `SetCookie` value or an array of its attributes.
    pub fn new(strict_mode: bool, cookie_array: &[CookieArg]) -> Throws<Self> {
        let jar = Self {
            cookies: Mutex::default(),
            strict_mode,
        };
        for cookie in cookie_array {
            let cookie = match cookie {
                CookieArg::Cookie(c) => c.clone(),
                CookieArg::Array(a) => cookie_ref(SetCookie::new(a)?),
            };
            jar.set_cookie(&cookie)?;
        }
        Ok(jar)
    }

    /// `CookieJar::fromArray($cookies, $domain)`: session cookies for
    /// `name => value` pairs.
    pub fn from_array(cookies: &PhpArray, domain: &[u8]) -> Throws<Self> {
        let jar = Self::default();
        for (name, value) in cookies.iter() {
            let Some(value) = value
                .to_php_string_or_stringable()
                .filter(|_| !matches!(value, Value::Null | Value::Array(_)))
            else {
                return Err(error(
                    "InvalidArgumentException",
                    "Cookie value must be scalar or stringable",
                ));
            };
            let mut data = PhpArray::new();
            data.insert("Domain", Value::String(PhpString::from(domain)));
            data.insert(
                "Name",
                Value::String(PhpString::from(name.bytes().as_ref())),
            );
            data.insert("Value", Value::String(value));
            data.insert("Discard", Value::Bool(true));
            jar.set_cookie(&cookie_ref(SetCookie::new(&data)?))?;
        }
        Ok(jar)
    }

    /// `CookieJar::shouldPersist($cookie, $allowSessionCookies)`.
    pub fn should_persist(cookie: &SetCookie, allow_session_cookies: bool) -> bool {
        (cookie.get_expires().is_some_and(|e| e != 0) || allow_session_cookies)
            && !cookie.get_discard()
    }

    /// `getCookieByName($name)`.
    pub fn get_cookie_by_name(&self, name: &[u8]) -> Option<CookieRef> {
        self.cookies()
            .into_iter()
            .find(|c| snapshot(c).get_name().is_some_and(|n| n.as_bytes() == name))
    }

    fn retain(&self, keep: impl Fn(&SetCookie) -> bool) {
        php::lock(&self.cookies).retain(|c| keep(&snapshot(c)));
    }

    fn remove_cookie_if_empty(&self, cookie: &SetCookie) {
        let empty = cookie.get_value().is_none_or(|v| v.as_bytes().is_empty());
        if empty && cookie.get_domain().is_some() {
            self.remove_cookie(cookie);
        }
    }

    fn remove_cookie(&self, cookie: &SetCookie) {
        self.retain(|stored| {
            !(stored.get_name() == cookie.get_name()
                && stored.get_path() == cookie.get_path()
                && stored.get_domain() == cookie.get_domain()
                && stored.get_host_only() == cookie.get_host_only())
        });
    }

    fn overlays_secure_cookie(&self, cookie: &SetCookie) -> bool {
        self.cookies()
            .iter()
            .any(|stored| is_secure_cookie_overlay(cookie, &snapshot(stored)))
    }
}

/// An entry of `new CookieJar()`'s `$cookieArray`.
#[derive(Clone)]
pub enum CookieArg {
    /// A `SetCookie`.
    Cookie(CookieRef),
    /// The attributes of a cookie, for `new SetCookie()`.
    Array(PhpArray),
}

fn is_secure_cookie_overlay(cookie: &SetCookie, stored: &SetCookie) -> bool {
    if stored.get_name() != cookie.get_name() || !stored.get_secure() || stored.is_expired() {
        return false;
    }
    let (Some(domain), Some(stored_domain)) = (cookie.get_domain(), stored.get_domain()) else {
        return false;
    };
    if !host_identity::cookie_domain_matches(stored_domain.as_bytes(), domain.as_bytes())
        && !host_identity::cookie_domain_matches(domain.as_bytes(), stored_domain.as_bytes())
    {
        return false;
    }
    stored.matches_path(cookie.get_path().as_bytes())
}

fn has_path_attribute(header: &[u8]) -> bool {
    header.split(|&b| b == b';').skip(1).any(|part| {
        part.iter()
            .position(|&b| b == b'=')
            .is_some_and(|sep| caseless_equals(trim(&part[..sep], b" \t"), b"Path"))
    })
}

fn cookie_path_from_request(request: &Request) -> Vec<u8> {
    let uri_path = request.get_uri().get_path();
    let uri_path = uri_path.as_bytes();
    if uri_path.is_empty() || !uri_path.starts_with(b"/") || uri_path == b"/" {
        return b"/".to_vec();
    }
    match uri_path.iter().rposition(|&b| b == b'/') {
        None | Some(0) => b"/".to_vec(),
        Some(last) => uri_path[..last].to_vec(),
    }
}

impl CookieJarInterface for CookieJar {
    fn with_cookie_header(&self, request: &Request) -> Throws<Request> {
        let mut values: Vec<(usize, Vec<u8>)> = Vec::new();
        let mut count = 0;
        let mut header_length = 8;
        let uri = request.get_uri();
        let scheme = uri.get_scheme();
        let host = host_identity::canonical_host(uri.get_host().as_bytes());
        let path = uri.get_path();
        let path = if path.as_bytes().is_empty() || path.as_bytes() == b"0" {
            b"/".as_slice()
        } else {
            path.as_bytes()
        };
        for cookie in self.cookies() {
            let cookie = snapshot(&cookie);
            if cookie.get_domain().is_some()
                && cookie.matches_path(path)
                && cookie.matches_domain(&host)
                && !cookie.is_expired()
                && (!cookie.get_secure() || scheme.as_bytes() == b"https")
            {
                let name = cookie.get_name().unwrap_or_default();
                let value = cookie.get_value().unwrap_or_default();
                let separator_length = if values.is_empty() { 0 } else { 2 };
                let value_length = name.as_bytes().len() + 1 + value.as_bytes().len();
                if header_length + separator_length + value_length > MAX_COOKIE_HEADER_LENGTH {
                    break;
                }
                values.push((
                    cookie.get_path().as_bytes().len(),
                    [name.as_bytes(), b"=", value.as_bytes()].concat(),
                ));
                header_length += separator_length + value_length;
                count += 1;
                if count == MAX_REQUEST_COOKIES {
                    break;
                }
            }
        }
        if values.is_empty() {
            return Ok(request.clone());
        }
        // krsort() by path length, keeping the creation order of each length.
        values.sort_by_key(|value| Reverse(value.0));
        let header: Vec<&[u8]> = values.iter().map(|(_, v)| v.as_slice()).collect();
        request
            .with_header(
                b"Cookie",
                PhpString::from(header.join(b"; ".as_slice())).into(),
            )
            .map_err(from_thrown)
    }

    fn extract_cookies(&self, request: &Request, response: &Response) -> Throws<()> {
        let cookie_header = response.get_header(b"Set-Cookie");
        if cookie_header.is_empty() {
            return Ok(());
        }
        let uri = request.get_uri();
        let request_host = host_identity::canonical_host(uri.get_host().as_bytes());
        let secure = uri.get_scheme().as_bytes() == b"https";
        let mut accepted = 0;
        for header in cookie_header {
            let header = header.as_bytes();
            if header.len() > MAX_SET_COOKIE_FIELD_LENGTH {
                continue;
            }
            let mut sc = SetCookie::from_string(header);
            if sc.get_domain().is_none_or(|d| d.as_bytes().is_empty()) {
                sc.set_domain(Some(&request_host));
                sc.set_host_only(true);
            } else {
                sc.set_host_only(false);
            }
            if !sc.get_path().as_bytes().starts_with(b"/") {
                sc.set_path(&cookie_path_from_request(request));
            }
            if !sc.matches_domain(&request_host) {
                continue;
            }
            if !secure && (sc.get_secure() || self.overlays_secure_cookie(&sc)) {
                continue;
            }
            let prefix_name = ascii_to_lower(sc.get_name().unwrap_or_default().as_bytes());
            if prefix_name.starts_with(b"__secure-") && !sc.get_secure() {
                continue;
            }
            if prefix_name.starts_with(b"__host-")
                && (!sc.get_secure()
                    || !sc.get_host_only()
                    || sc.get_path().as_bytes() != b"/"
                    || !has_path_attribute(header))
            {
                continue;
            }
            if self.set_cookie(&cookie_ref(sc))? {
                accepted += 1;
                if accepted == MAX_SET_COOKIE_FIELDS {
                    break;
                }
            }
        }
        Ok(())
    }

    fn set_cookie(&self, cookie_ref: &CookieRef) -> Throws<bool> {
        let cookie = snapshot(cookie_ref);
        let name = cookie.get_name();
        // An empty name (but not "0") ignores the cookie entirely.
        if name.is_none_or(|n| n.as_bytes().is_empty()) {
            return Ok(false);
        }
        if let Err(result) = cookie.validate() {
            if self.strict_mode {
                return Err(error(
                    "RuntimeException",
                    format!("Invalid cookie: {result}"),
                ));
            }
            self.remove_cookie_if_empty(&cookie);
            return Ok(false);
        }
        let max_age = cookie.get_max_age();
        if max_age.is_some_and(|m| m <= 0) || cookie.is_expired() {
            if cookie.get_domain().is_some() {
                self.remove_cookie(&cookie);
            }
            return Ok(false);
        }
        let mut cookies = php::lock(&self.cookies);
        let mut replaced = false;
        let mut unchanged = false;
        let mut index = 0;
        while index < cookies.len() {
            let c = snapshot(&cookies[index]);
            if c.get_path() != cookie.get_path()
                || c.get_domain() != cookie.get_domain()
                || c.get_host_only() != cookie.get_host_only()
                || c.get_name() != cookie.get_name()
            {
                index += 1;
                continue;
            }
            if c.is_expired() || replaced || unchanged {
                cookies.remove(index);
                continue;
            }
            if cookie.get_value() != c.get_value()
                || cookie.get_expires() != c.get_expires()
                || cookie.get_discard() != c.get_discard()
                || cookie.get_secure() != c.get_secure()
                || cookie.get_http_only() != c.get_http_only()
            {
                cookies[index] = CookieRef::clone(cookie_ref);
                replaced = true;
                index += 1;
                continue;
            }
            unchanged = true;
            index += 1;
        }
        if unchanged {
            return Ok(false);
        }
        if !replaced {
            cookies.push(CookieRef::clone(cookie_ref));
        }
        drop(cookies);
        Ok(true)
    }

    fn clear(&self, domain: Option<&[u8]>, path: Option<&[u8]>, name: Option<&[u8]>) {
        let Some(domain) = domain else {
            php::lock(&self.cookies).clear();
            return;
        };
        match (path, name) {
            (None, _) => self.retain(|c| c.get_domain().is_none() || !c.matches_domain(domain)),
            (Some(path), None) => self.retain(|c| {
                !(c.get_domain().is_some() && c.matches_path(path) && c.matches_domain(domain))
            }),
            (Some(path), Some(name)) => self.retain(|c| {
                !(c.get_domain().is_some()
                    && c.get_name().is_some_and(|n| n.as_bytes() == name)
                    && c.matches_path(path)
                    && c.matches_domain(domain))
            }),
        }
    }

    fn clear_session_cookies(&self) {
        self.retain(|c| !c.get_discard() && c.get_expires().is_some_and(|e| e != 0));
    }

    fn to_array(&self) -> Vec<PhpArray> {
        self.cookies()
            .iter()
            .map(|c| snapshot(c).to_array())
            .collect()
    }

    fn count(&self) -> usize {
        php::lock(&self.cookies).len()
    }

    fn cookies(&self) -> Vec<CookieRef> {
        php::lock(&self.cookies).clone()
    }
}

impl PhpObject for CookieJar {
    fn class(&self) -> &str {
        Self::CLASS
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn instance_of(&self, class: &str) -> bool {
        jar_instance_of(class)
    }

    fn php_count(&self) -> Option<Result<i64, Thrown>> {
        Some(Ok(
            i64::try_from(CookieJarInterface::count(self)).unwrap_or(i64::MAX)
        ))
    }
}

/// The interfaces every cookie jar implements.
pub(crate) fn jar_instance_of(class: &str) -> bool {
    matches!(
        class.trim_start_matches('\\'),
        "GuzzleHttp\\Cookie\\CookieJar"
            | "GuzzleHttp\\Cookie\\CookieJarInterface"
            | "Countable"
            | "IteratorAggregate"
            | "Traversable"
    )
}

impl fmt::Debug for CookieJar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CookieJar")
            .field("count", &CookieJarInterface::count(self))
            .finish_non_exhaustive()
    }
}
