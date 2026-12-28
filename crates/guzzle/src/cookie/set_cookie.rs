//! Port of Cookie/SetCookie.php: one cookie, parsed from a `Set-Cookie`
//! header or built from an array of its attributes.
//!
//! The attributes are a PHP array, as upstream keeps them: `toArray()`
//! and `__toString()` list them in the order the array has.
//!
//! Upstream: guzzlehttp/guzzle src/Cookie/SetCookie.php

use guzzle_promises::exception::Throws;
use guzzle_psr7::utils::{ascii_to_lower, caseless_equals};
use php2rs_compatibility_tools::date::{DateTimeImmutable, DateTimeZone};
use php2rs_compatibility_tools::value::{
    Key, PhpArray, PhpString, Value, clock, dateparse, datetime, numeric,
};

use crate::handler::header_processor::trim;
use crate::host_identity;
use crate::php::error;

/// The attributes every cookie has, with their defaults.
const DEFAULT_KEYS: [&str; 9] = [
    "Name", "Value", "Domain", "Path", "Max-Age", "Expires", "Secure", "Discard", "HttpOnly",
];

fn defaults() -> PhpArray {
    let mut data = PhpArray::new();
    for key in DEFAULT_KEYS {
        let value = match key {
            "Path" => Value::from("/"),
            "Secure" | "Discard" | "HttpOnly" => Value::Bool(false),
            _ => Value::Null,
        };
        data.insert(key, value);
    }
    data
}

/// `GuzzleHttp\Cookie\SetCookie`.
#[derive(Debug, Clone, PartialEq)]
pub struct SetCookie {
    data: PhpArray,
    host_only: bool,
}

impl Default for SetCookie {
    fn default() -> Self {
        Self {
            data: defaults(),
            host_only: false,
        }
    }
}

impl SetCookie {
    /// `SetCookie::fromString($cookie)`: the cookie of a `Set-Cookie`
    /// header value.
    pub fn from_string(cookie: &[u8]) -> Self {
        let mut data = defaults();
        // array_filter() keeps the keys: the first piece must be the
        // first of explode().
        let pieces: Vec<(usize, &[u8])> = cookie
            .split(|&b| b == b';')
            .map(|piece| trim(piece, b" \t"))
            .enumerate()
            .filter(|(_, piece)| !piece.is_empty() && *piece != b"0")
            .collect();
        if !matches!(pieces.first(), Some((0, first)) if first.contains(&b'=')) {
            return Self {
                data,
                host_only: false,
            };
        }
        for (_, part) in pieces {
            let mut cookie_parts = part.splitn(2, |&b| b == b'=');
            let key = trim(cookie_parts.next().unwrap_or_default(), b" \t");
            let value = cookie_parts.next().map_or(Value::Bool(true), |v| {
                Value::from(PhpString::from(trim(v, b" \t")))
            });
            if !isset(&data, "Name") {
                data.insert("Name", Value::from(PhpString::from(key)));
                data.insert("Value", value);
                continue;
            }
            if let Some(search) = DEFAULT_KEYS
                .iter()
                .find(|s| caseless_equals(s.as_bytes(), key))
            {
                match *search {
                    "Name" | "Value" => {}
                    "Max-Age" => {
                        if let Value::String(v) = &value
                            && is_integer_string(v.as_bytes())
                            && let Some(max_age) = parse_numeric_integer(v.as_bytes())
                        {
                            data.insert("Max-Age", Value::Int(max_age));
                        }
                    }
                    "Secure" | "Discard" | "HttpOnly" => {
                        if value.is_truthy() {
                            data.insert(*search, Value::Bool(true));
                        }
                    }
                    "Expires" => {
                        if let Value::String(v) = &value {
                            let is_date =
                                !v.as_bytes().is_empty() && !numeric::is_numeric(v.as_bytes());
                            let expires = if is_date {
                                strtotime(without_weekday(v.as_bytes()), Some(&DateTimeZone::utc()))
                                    .map_or(Value::Null, Value::Int)
                            } else {
                                value
                            };
                            data.insert(*search, expires);
                        }
                    }
                    _ => {
                        if matches!(value, Value::String(_)) {
                            data.insert(*search, value);
                        }
                    }
                }
                continue;
            }
            if caseless_equals(b"HostOnly", key) {
                continue;
            }
            data.insert(Key::from_bytes(key), value);
        }
        if !matches!(get(&data, "Max-Age"), Value::Null) {
            data.insert("Expires", Value::Null);
        }
        // fromString() data has the types new SetCookie() checks.
        Self::new(&data).unwrap_or_default()
    }

    /// `new SetCookie($data)`.
    pub fn new(data: &PhpArray) -> Throws<Self> {
        validate_field_types(data)?;
        let mut cookie = Self::default();
        let mut data = data.clone();
        if let Some(host_only) = data.remove(&Key::from("HostOnly")) {
            cookie.set_host_only(host_only.is_truthy());
        }
        if let Value::String(name) = get(&data, "Name") {
            cookie.set_name(name.as_bytes());
        }
        if let Value::String(value) = get(&data, "Value") {
            cookie.set_value(value.as_bytes());
        }
        if let Value::String(domain) = get(&data, "Domain") {
            cookie.set_domain(Some(domain.as_bytes()));
        }
        if let Value::String(path) = get(&data, "Path") {
            cookie.set_path(path.as_bytes());
        }
        if let Value::Int(max_age) = get(&data, "Max-Age") {
            cookie.set_max_age(Some(*max_age));
        }
        let expires = get(&data, "Expires");
        if !matches!(expires, Value::Null) {
            cookie.set_expires(expires)?;
        }
        for field in ["Secure", "Discard", "HttpOnly"] {
            if let Value::Bool(b) = get(&data, field) {
                cookie.data.insert(field, Value::Bool(*b));
            }
        }
        for (key, value) in data.iter() {
            if !DEFAULT_KEYS
                .iter()
                .any(|k| key.bytes().as_ref() == k.as_bytes())
            {
                cookie.data.insert(key.clone(), value.clone());
            }
        }
        if let Some(max_age) = cookie.get_max_age()
            && cookie.get_expires().is_none()
        {
            cookie.data.insert(
                "Expires",
                Value::Int(max_age_to_expires(max_age, clock::time())),
            );
        }
        Ok(cookie)
    }

    /// `__toString()`: the cookie as a `Set-Cookie` header value.
    pub fn to_php_string(&self) -> PhpString {
        let mut s = string_of(get(&self.data, "Name"));
        s.push(b'=');
        s.extend_from_slice(&string_of(get(&self.data, "Value")));
        s.extend_from_slice(b"; ");
        for (k, v) in self.data.iter() {
            let k = k.bytes();
            if k.as_ref() == b"Domain" && self.host_only {
                continue;
            }
            if k.as_ref() == b"Name"
                || k.as_ref() == b"Value"
                || matches!(v, Value::Null | Value::Bool(false))
            {
                continue;
            }
            if k.as_ref() == b"Expires" {
                let timestamp = match v {
                    Value::Int(i) => *i,
                    other => numeric::string_to_int(&string_of(other)),
                };
                s.extend_from_slice(b"Expires=");
                s.extend_from_slice(
                    datetime::gmdate("D, d M Y H:i:s \\G\\M\\T", timestamp).as_bytes(),
                );
            } else if matches!(v, Value::Bool(true)) {
                s.extend_from_slice(&k);
            } else {
                s.extend_from_slice(&k);
                s.push(b'=');
                s.extend_from_slice(&string_of(v));
            }
            s.extend_from_slice(b"; ");
        }
        let end = s
            .iter()
            .rposition(|b| !b"; ".contains(b))
            .map_or(0, |e| e + 1);
        s.truncate(end);
        PhpString::from(s)
    }

    /// `toArray()`.
    pub fn to_array(&self) -> PhpArray {
        let mut data = self.data.clone();
        if self.host_only {
            data.insert("HostOnly", Value::Bool(true));
        }
        data
    }

    /// `getName()`.
    pub fn get_name(&self) -> Option<PhpString> {
        get(&self.data, "Name")
            .to_php_string()
            .filter(|_| isset(&self.data, "Name"))
    }

    /// `setName($name)`.
    pub fn set_name(&mut self, name: &[u8]) {
        self.data
            .insert("Name", Value::String(PhpString::from(name)));
    }

    /// `getValue()`.
    pub fn get_value(&self) -> Option<PhpString> {
        get(&self.data, "Value")
            .to_php_string()
            .filter(|_| isset(&self.data, "Value"))
    }

    /// `setValue($value)`.
    pub fn set_value(&mut self, value: &[u8]) {
        self.data
            .insert("Value", Value::String(PhpString::from(value)));
    }

    /// `getDomain()`.
    pub fn get_domain(&self) -> Option<PhpString> {
        get(&self.data, "Domain")
            .to_php_string()
            .filter(|_| isset(&self.data, "Domain"))
    }

    /// `setDomain($domain)`: lower case, without a leading dot; a domain
    /// with a trailing dot becomes `''`.
    pub fn set_domain(&mut self, domain: Option<&[u8]>) {
        let value = domain.map_or(Value::Null, |d| {
            Value::String(PhpString::from(normalize_domain(d)))
        });
        self.data.insert("Domain", value);
    }

    /// `getHostOnly()`.
    pub const fn get_host_only(&self) -> bool {
        self.host_only
    }

    /// `setHostOnly($hostOnly)`.
    pub const fn set_host_only(&mut self, host_only: bool) {
        self.host_only = host_only;
    }

    /// `getPath()`.
    pub fn get_path(&self) -> PhpString {
        string_of(get(&self.data, "Path")).into()
    }

    /// `setPath($path)`.
    pub fn set_path(&mut self, path: &[u8]) {
        self.data
            .insert("Path", Value::String(PhpString::from(path)));
    }

    /// `getMaxAge()`.
    pub fn get_max_age(&self) -> Option<i64> {
        match get(&self.data, "Max-Age") {
            Value::Null => None,
            Value::Int(i) => Some(*i),
            other => Some(numeric::string_to_int(&string_of(other))),
        }
    }

    /// `setMaxAge($maxAge)`.
    pub fn set_max_age(&mut self, max_age: Option<i64>) {
        self.data
            .insert("Max-Age", max_age.map_or(Value::Null, Value::Int));
    }

    /// `getExpires()`.
    pub fn get_expires(&self) -> Option<i64> {
        match get(&self.data, "Expires") {
            Value::Int(i) => Some(*i),
            _ => None,
        }
    }

    /// `setExpires($timestamp)`: a timestamp, a numeric string or a date
    /// `strtotime()` reads; `null` unsets it.
    pub fn set_expires(&mut self, timestamp: &Value) -> Throws<()> {
        let expires = match timestamp {
            Value::Null => None,
            Value::Int(i) => Some(*i),
            Value::String(s) if numeric::is_numeric(s.as_bytes()) => {
                parse_numeric_integer(s.as_bytes())
            }
            Value::String(s) => strtotime(s.as_bytes(), None),
            _ => {
                return Err(error(
                    "TypeError",
                    "GuzzleHttp\\Cookie\\SetCookie::setExpires(): Argument #1 ($timestamp) must be of type int|string|null",
                ));
            }
        };
        self.data
            .insert("Expires", expires.map_or(Value::Null, Value::Int));
        Ok(())
    }

    /// `getSecure()`.
    pub fn get_secure(&self) -> bool {
        get(&self.data, "Secure").is_truthy()
    }

    /// `setSecure($secure)`.
    pub fn set_secure(&mut self, secure: bool) {
        self.data.insert("Secure", Value::Bool(secure));
    }

    /// `getDiscard()`.
    pub fn get_discard(&self) -> bool {
        get(&self.data, "Discard").is_truthy()
    }

    /// `setDiscard($discard)`.
    pub fn set_discard(&mut self, discard: bool) {
        self.data.insert("Discard", Value::Bool(discard));
    }

    /// `getHttpOnly()`.
    pub fn get_http_only(&self) -> bool {
        get(&self.data, "HttpOnly").is_truthy()
    }

    /// `setHttpOnly($httpOnly)`.
    pub fn set_http_only(&mut self, http_only: bool) {
        self.data.insert("HttpOnly", Value::Bool(http_only));
    }

    /// `matchesPath($requestPath)`: RFC 6265 path matching.
    pub fn matches_path(&self, request_path: &[u8]) -> bool {
        let cookie_path = self.get_path();
        let cookie_path = cookie_path.as_bytes();
        if cookie_path == b"/" || cookie_path == request_path {
            return true;
        }
        if !request_path.starts_with(cookie_path) {
            return false;
        }
        if cookie_path.ends_with(b"/") {
            return true;
        }
        request_path.get(cookie_path.len()) == Some(&b'/')
    }

    /// `matchesDomain($domain)`.
    pub fn matches_domain(&self, domain: &[u8]) -> bool {
        let Some(cookie_domain) = self.get_domain().filter(|d| !d.as_bytes().is_empty()) else {
            return false;
        };
        if self.host_only {
            return host_identity::canonical_cookie_domain(domain)
                == host_identity::canonical_cookie_domain(cookie_domain.as_bytes());
        }
        host_identity::cookie_domain_matches(domain, cookie_domain.as_bytes())
    }

    /// `isExpired()`.
    pub fn is_expired(&self) -> bool {
        self.get_expires().is_some_and(|e| clock::time() > e)
    }

    /// `validate()`: `Ok(())` for a valid cookie, else the reason.
    pub fn validate(&self) -> Result<(), &'static str> {
        let name = self.get_name().unwrap_or_default();
        if name.as_bytes().is_empty() {
            return Err("The cookie name must not be empty");
        }
        if name.as_bytes().iter().any(|&b| {
            b <= 0x20
                || matches!(
                    b,
                    0x22 | 0x28 | 0x29 | 0x2c | 0x2f | 0x5c | 0x7b | 0x7d | 0x7f
                )
                || (0x3a..=0x40).contains(&b)
        }) {
            return Err(
                "Cookie name must not contain invalid characters: ASCII Control characters (0-31;127), space, tab and the following characters: ()<>@,;:\\\"/?={}",
            );
        }
        if self.get_value().is_none() {
            return Err("The cookie value must not be empty");
        }
        let domain = self.get_domain();
        if let Some(d) = &domain {
            let trimmed = trim(d.as_bytes(), b" \n\r\t\0\x0B");
            if trimmed.iter().all(|&b| b == b'.') {
                return Err("The cookie domain must not be empty");
            }
        }
        if self.host_only && domain.is_none() {
            return Err("Host-only cookies must have a domain");
        }
        Ok(())
    }
}

/// `$data[$key]`, `null` when it is not set.
fn get<'a>(data: &'a PhpArray, key: &str) -> &'a Value {
    static NULL: Value = Value::Null;
    data.get(&Key::from(key)).unwrap_or(&NULL)
}

fn isset(data: &PhpArray, key: &str) -> bool {
    !matches!(get(data, key), Value::Null)
}

/// `(string) $value`.
fn string_of(value: &Value) -> Vec<u8> {
    match value {
        Value::Float(f) => numeric::float_to_string(*f).into_bytes(),
        other => other
            .to_php_string()
            .map_or_default(|s| s.as_bytes().to_vec()),
    }
}

/// `/^[+-]?[0-9]+$/D`.
fn is_integer_string(value: &[u8]) -> bool {
    let digits = value
        .strip_prefix(b"+")
        .or_else(|| value.strip_prefix(b"-"))
        .unwrap_or(value);
    !digits.is_empty() && digits.iter().all(u8::is_ascii_digit)
}

fn normalize_domain(domain: &[u8]) -> Vec<u8> {
    let mut domain = ascii_to_lower(domain);
    if domain.ends_with(b".") && !trim(&domain, b".").is_empty() {
        return Vec::new();
    }
    if !domain.is_empty() && domain != b"." && domain[0] == b'.' {
        domain.remove(0);
    }
    host_identity::canonical_cookie_domain(&domain)
}

const fn max_age_to_expires(max_age: i64, now: i64) -> i64 {
    if max_age <= 0 {
        return now - 1;
    }
    now.saturating_add(max_age)
}

/// `strtotime($text)`, `None` for `false`. A date without a time zone is in
/// `zone`, or in the default one.
///
/// php-value reads the usual HTTP dates on its clock, which tests can set;
/// php-date reads the other texts PHP does, such as `November 20, 1984`.
fn strtotime(text: &[u8], zone: Option<&DateTimeZone>) -> Option<i64> {
    dateparse::strtotime(text, clock::time()).unwrap_or_else(|_| {
        let date = DateTimeImmutable::new(str::from_utf8(text).ok()?, zone).ok()?;
        Some(date.get_timestamp())
    })
}

/// The date without the weekday before it: PHP moves a date forward to the
/// weekday it names.
///
/// `/^(?:mon|tue|wed|thu|fri|sat|sun)[a-z]*[\s,]+((?:\w+[\s,-]+){2}\d.*)/is`.
fn without_weekday(date: &[u8]) -> &[u8] {
    const WEEKDAYS: [&[u8]; 7] = [b"mon", b"tue", b"wed", b"thu", b"fri", b"sat", b"sun"];
    // The rest after one or more bytes that `is_part` accepts.
    fn skip(text: &[u8], is_part: impl Fn(u8) -> bool) -> Option<&[u8]> {
        let end = text.iter().position(|&b| !is_part(b)).unwrap_or(text.len());
        (end > 0).then(|| &text[end..])
    }
    let is_space = |b: u8| b.is_ascii_whitespace() || b == b'\x0B';
    let stripped = || {
        let name = date.get(..3)?;
        if !WEEKDAYS.iter().any(|day| name.eq_ignore_ascii_case(day)) {
            return None;
        }
        let rest = skip(date, |b| b.is_ascii_alphabetic())?;
        let start = skip(rest, |b| is_space(b) || b == b',')?;
        let mut rest = start;
        for _ in 0..2 {
            rest = skip(rest, |b| b.is_ascii_alphanumeric() || b == b'_')?;
            rest = skip(rest, |b| is_space(b) || b == b',' || b == b'-')?;
        }
        rest.first()?.is_ascii_digit().then_some(start)
    };
    stripped().unwrap_or(date)
}

/// `SetCookie::parseNumericInteger($value)`: the integer of a numeric
/// string, `None` when it does not fit.
fn parse_numeric_integer(value: &[u8]) -> Option<i64> {
    if !numeric::is_numeric(value) {
        return None;
    }
    if is_integer_string(value) {
        let negative = value[0] == b'-';
        let digits = trim(value, b"+-");
        let start = digits
            .iter()
            .position(|&b| b != b'0')
            .unwrap_or(digits.len());
        let digits = if start == digits.len() {
            b"0".as_slice()
        } else {
            &digits[start..]
        };
        let limit = if negative {
            "9223372036854775808"
        } else {
            "9223372036854775807"
        };
        if digits.len() > limit.len() || (digits.len() == limit.len() && digits > limit.as_bytes())
        {
            return None;
        }
        let digits = String::from_utf8_lossy(digits);
        return if negative {
            format!("-{digits}").parse().ok()
        } else {
            digits.parse().ok()
        };
    }
    let number = numeric::string_to_float(value);
    #[expect(
        clippy::cast_precision_loss,
        reason = "PHP compares with (float) PHP_INT_MIN/MAX"
    )]
    let (min, max) = (i64::MIN as f64, i64::MAX as f64);
    if !number.is_finite() || number <= min || number >= max {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "PHP's (int) cast of a float in range"
    )]
    Some(number as i64)
}

/// `SetCookie::validateFieldTypes($data)`.
fn validate_field_types(data: &PhpArray) -> Throws<()> {
    for field in ["Name", "Value", "Domain", "Path"] {
        if !matches!(get(data, field), Value::Null | Value::String(_)) {
            return Err(error(
                "InvalidArgumentException",
                format!("Cookie field \"{field}\" must be a string"),
            ));
        }
    }
    if !matches!(get(data, "Max-Age"), Value::Null | Value::Int(_)) {
        return Err(error(
            "InvalidArgumentException",
            "Cookie field \"Max-Age\" must be an integer",
        ));
    }
    if !matches!(
        get(data, "Expires"),
        Value::Null | Value::Int(_) | Value::String(_)
    ) {
        return Err(error(
            "InvalidArgumentException",
            "Cookie field \"Expires\" must be an integer or string",
        ));
    }
    for field in ["Secure", "Discard", "HttpOnly"] {
        if !matches!(get(data, field), Value::Null | Value::Bool(_)) {
            return Err(error(
                "InvalidArgumentException",
                format!("Cookie field \"{field}\" must be a boolean"),
            ));
        }
    }
    if let Some(host_only) = data.get(&Key::from("HostOnly"))
        && !matches!(host_only, Value::Bool(_))
    {
        return Err(error(
            "InvalidArgumentException",
            "Cookie field \"HostOnly\" must be a boolean",
        ));
    }
    Ok(())
}
