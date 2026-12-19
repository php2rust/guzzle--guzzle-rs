//! Port of HostIdentity.php: canonical spellings of hosts and cookie
//! domains, and cookie domain matching.
//!
//! Upstream: guzzlehttp/guzzle src/HostIdentity.php

use guzzle_psr7::rfc3986;
use guzzle_psr7::utils::ascii_to_lower;
use php_value::filter::{FILTER_VALIDATE_IP, filter_var};
use php_value::{PhpString, Value};

/// `HostIdentity::canonicalHost($host)`: an IPv6 literal in its canonical
/// form, any other host in lower case.
pub fn canonical_host(host: &[u8]) -> Vec<u8> {
    if host.len() >= 2
        && host.starts_with(b"[")
        && host.ends_with(b"]")
        && let Some(address) = rfc3986::try_canonicalize_ipv6(&host[1..host.len() - 1])
    {
        return [b"[", address.as_bytes(), b"]"].concat();
    }
    ascii_to_lower(host)
}

/// `HostIdentity::canonicalCookieDomain($domain)`.
pub fn canonical_cookie_domain(domain: &[u8]) -> Vec<u8> {
    if !domain.starts_with(b"[") && domain.contains(&b':') {
        return rfc3986::try_canonicalize_ipv6(domain)
            .map_or_else(|| ascii_to_lower(domain), String::into_bytes);
    }
    canonical_host(domain)
}

/// `HostIdentity::cookieDomainMatches($domain, $cookieDomain)`: the same
/// host, or a DNS name under the cookie domain.
pub fn cookie_domain_matches(domain: &[u8], cookie_domain: &[u8]) -> bool {
    let domain = canonical_cookie_domain(domain);
    let cookie_domain = canonical_cookie_domain(cookie_domain);
    if domain == cookie_domain {
        return true;
    }
    if cookie_domain.contains(&b'%') {
        return false;
    }
    if !is_dns_suffix_eligible(&domain) || !is_dns_suffix_eligible(&cookie_domain) {
        return false;
    }
    domain.len() > cookie_domain.len()
        && domain.ends_with(&cookie_domain)
        && domain[domain.len() - cookie_domain.len() - 1] == b'.'
}

/// `HostIdentity::canonicalHostHeader($header)`.
pub fn canonical_host_header(header: &[u8]) -> Vec<u8> {
    if header.starts_with(b"[")
        && let Some(end) = header.iter().position(|&b| b == b']')
    {
        let rest = &header[end + 1..];
        if rest.is_empty() || (rest.starts_with(b":") && rfc3986::is_valid_port(&rest[1..])) {
            return [canonical_host(&header[..=end]).as_slice(), rest].concat();
        }
    }
    ascii_to_lower(header)
}

fn is_dns_suffix_eligible(host: &[u8]) -> bool {
    if host.iter().any(|b| b"[]:".contains(b)) {
        return false;
    }
    rfc3986::is_valid_host(host) && !is_ip_address_or_numeric_host(host)
}

fn is_ip_address_or_numeric_host(host: &[u8]) -> bool {
    let host = host.strip_suffix(b".").unwrap_or(host);
    let host = if host.len() >= 2 && host.starts_with(b"[") && host.ends_with(b"]") {
        &host[1..host.len() - 1]
    } else {
        host
    };
    let ip = filter_var(
        &Value::String(PhpString::from(host)),
        FILTER_VALIDATE_IP,
        &Value::Null,
    );
    if matches!(ip, Ok(v) if !matches!(v, Value::Bool(false))) {
        return true;
    }
    let last = host.rsplit(|&b| b == b'.').next().unwrap_or_default();
    if !last.is_empty() && last.iter().all(u8::is_ascii_digit) {
        return true;
    }
    last.len() > 2 && last.starts_with(b"0x") && last[2..].iter().all(u8::is_ascii_hexdigit)
}
