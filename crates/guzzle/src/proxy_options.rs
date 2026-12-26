//! Port of ProxyOptions.php: the `proxy` option and its no-proxy list.
//!
//! Upstream: guzzlehttp/guzzle src/ProxyOptions.php

use guzzle_promises::exception::Throws;
use guzzle_psr7::utils::ascii_to_lower;
use guzzle_psr7::{idna, rfc3986};
use php2rs_compatibility_tools::value::net::{inet_pton, validate_ip};
use php2rs_compatibility_tools::value::string::trim;
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Value};
use psr_http_message::UriInterface;
use symfony_deprecation_contracts::trigger_deprecation;

use crate::exception::invalid_argument;
use crate::host_identity::numeric_ipv4_to_binary;
use crate::proxy_selection::ProxySelection;

const NO_PROXY_MESSAGE: &str = "proxy no list must be null, a string, or an array of strings";

/// `ProxyOptions::resolve($uri, $proxy)`: what the `proxy` option decides
/// for a request URI.
pub fn resolve(uri: &dyn UriInterface, proxy: &Value) -> Throws<ProxySelection> {
    let options = match proxy {
        Value::Null => return Ok(ProxySelection::none()),
        Value::String(proxy) => return Ok(ProxySelection::proxy(proxy.clone())),
        Value::Array(options) => options,
        _ => {
            return Err(invalid_argument("proxy must be a string or array", 0, None));
        }
    };
    let scheme_proxy = match options.get(&Key::from(uri.get_scheme())) {
        None | Some(Value::Null) => None,
        Some(Value::String(proxy)) => Some(proxy),
        Some(_) => return Err(invalid_argument("proxy values must be strings", 0, None)),
    };
    // A matching "no" entry is final, even without a proxy for the scheme:
    // it must not fall through to the proxy of the environment.
    let no_proxy = normalize_no_proxy(options.get(&Key::from("no")).unwrap_or(&Value::Null))?;
    if is_uri_in_no_proxy(uri, &no_proxy)? {
        return Ok(ProxySelection::bypassed());
    }
    Ok(scheme_proxy.map_or_else(ProxySelection::none, |proxy| {
        ProxySelection::proxy(proxy.clone())
    }))
}

/// `ProxyOptions::proxyScheme($proxy)`: the lower-case scheme of a valid
/// proxy URL, `http` without one. The message of the exception never shows
/// the proxy, which may hold credentials.
pub fn proxy_scheme(proxy: &[u8]) -> Throws<PhpString> {
    let invalid = || invalid_argument("Invalid proxy URL.", 0, None);
    let (scheme, authority) = match rfc3986::find(proxy, b"://") {
        None => (b"http".to_vec(), proxy),
        Some(end) => {
            let scheme = ascii_to_lower(&proxy[..end]);
            if scheme.is_empty() || !rfc3986::is_valid_scheme(&scheme) {
                return Err(invalid());
            }
            (scheme, &proxy[end + 3..])
        }
    };
    if !is_valid_proxy_authority(authority) {
        return Err(invalid());
    }
    Ok(PhpString::from(scheme))
}

/// `isValidProxyAuthority($authority)`: `[userinfo@]host[:port]`, with at
/// most one slash after it. The user info is not checked.
fn is_valid_proxy_authority(authority: &[u8]) -> bool {
    let authority = authority.strip_suffix(b"/").unwrap_or(authority);
    if authority.iter().any(|b| b"/?#".contains(b)) {
        return false;
    }
    let authority = authority.rsplit(|&b| b == b'@').next().unwrap_or_default();
    let (host, port) = if authority.starts_with(b"[") {
        let Some(end) = position(authority, b']') else {
            return false;
        };
        match authority.split_at(end + 1) {
            (host, []) => (host, None),
            (host, [b':', port @ ..]) => (host, Some(port)),
            _ => return false,
        }
    } else {
        position(authority, b':').map_or((authority, None), |colon| {
            (&authority[..colon], Some(&authority[colon + 1..]))
        })
    };
    if host.is_empty() || !rfc3986::is_valid_host(host) {
        return false;
    }
    if idna::has_non_ascii_data(host) {
        trigger_deprecation(
            b"guzzlehttp/guzzle",
            b"8.6",
            b"Passing a proxy URL whose host has non-ASCII data, raw or percent-encoded, is deprecated and will be rejected in 9.0. Write the host as A-labels.",
        );
    }
    // A dangling "host:" has no port.
    port.is_none_or(|port| port.is_empty() || rfc3986::is_valid_port(port))
}

/// `ProxyOptions::normalizeNoProxy($noProxy)`: the list of the `no` option
/// or of `NO_PROXY`, whose entries whitespace or commas separate.
pub fn normalize_no_proxy(no_proxy: &Value) -> Throws<PhpArray> {
    match no_proxy {
        Value::Null => Ok(PhpArray::new()),
        Value::String(areas) => Ok(list_of(split_areas(areas.as_bytes()))),
        Value::Array(areas) => Ok(list_of(areas_of(areas)?.into_iter())),
        _ => Err(invalid_argument(NO_PROXY_MESSAGE, 0, None)),
    }
}

/// `preg_split('/[\s,]+/', $list)`, without empty entries.
pub(crate) fn split_areas(list: &[u8]) -> impl Iterator<Item = &[u8]> {
    // PCRE's `\s` is ASCII whitespace with the vertical tab.
    list.split(|b| b.is_ascii_whitespace() || matches!(b, b',' | 0x0b))
        .filter(|area| !area.is_empty())
}

/// The trimmed areas that are not empty, as a PHP list.
fn list_of<'a>(areas: impl Iterator<Item = &'a [u8]>) -> PhpArray {
    PhpArray::list(
        areas
            .map(trim)
            .filter(|area| !area.is_empty())
            .map(|area| Value::String(PhpString::from(area))),
    )
}

/// `assertNoProxyList($noProxy)`: the areas, which have to be strings.
fn areas_of(no_proxy: &PhpArray) -> Throws<Vec<&[u8]>> {
    no_proxy
        .values()
        .map(|area| match area {
            Value::String(area) => Ok(area.as_bytes()),
            _ => Err(invalid_argument(NO_PROXY_MESSAGE, 0, None)),
        })
        .collect()
}

/// `ProxyOptions::isUriInNoProxy($uri, $noProxy)`: a host, host and port or
/// CIDR pattern of the list matches the URI.
pub fn is_uri_in_no_proxy(uri: &dyn UriInterface, no_proxy: &PhpArray) -> Throws<bool> {
    let areas = areas_of(no_proxy)?;
    let port = uri
        .get_port()
        .or_else(|| default_port(uri.get_scheme().as_bytes()));
    Ok(matches_any(
        Target::parse(uri.get_host().as_bytes(), port),
        &areas,
    ))
}

/// `getDefaultPort($scheme)`.
const fn default_port(scheme: &[u8]) -> Option<i64> {
    match scheme {
        b"http" => Some(80),
        b"https" => Some(443),
        _ => None,
    }
}

/// `ProxyOptions::isHostInNoProxy($host, $noProxy)`.
///
/// A port of the host is ignored. `*` matches every host, a domain itself
/// and its subdomains (with or without a dot before it), an IP address its
/// other spellings, and a CIDR block the addresses in it.
pub fn is_host_in_no_proxy(host: &[u8], no_proxy: &PhpArray) -> Throws<bool> {
    if host.is_empty() {
        return Err(invalid_argument("Empty host provided", 0, None));
    }
    let areas = areas_of(no_proxy)?;
    let target = split_host_and_port(host).and_then(|(host, _)| Target::parse(host, None));
    Ok(matches_any(target, &areas))
}

/// Whether one of the areas matches the target; no target matches nothing.
fn matches_any(target: Option<Target>, areas: &[&[u8]]) -> bool {
    target.is_some_and(|target| {
        areas
            .iter()
            .map(|area| trim(area))
            .any(|area| area == b"*" || Rule::parse(area).is_some_and(|rule| rule.matches(&target)))
    })
}

/// A host, as no-proxy rules compare it.
#[derive(PartialEq, Eq)]
enum Host {
    /// The packed bytes of an IP address.
    Ip(Vec<u8>),
    /// A name in lower case, without its root dot.
    Domain(Vec<u8>),
}

/// A host and port to look for, or a rule that names one.
struct Target {
    host: Host,
    port: Option<i64>,
}

impl Target {
    /// `parseNoProxyHost($host, $port)`.
    fn parse(host: &[u8], port: Option<i64>) -> Option<Self> {
        let host = match host.strip_prefix(b"[") {
            None => host,
            Some(rest) => rest
                .strip_suffix(b"]")
                .filter(|address| validate_ip(address, false, true))?,
        };
        if let Some(address) = pack_host_address(host) {
            return Some(Self {
                host: Host::Ip(address),
                port,
            });
        }
        if host.contains(&b':') {
            return None;
        }
        let host = host.strip_suffix(b".").unwrap_or(host);
        (!host.is_empty()).then(|| Self {
            host: Host::Domain(ascii_to_lower(host)),
            port,
        })
    }
}

/// An area of a no-proxy list other than `*`.
enum Rule {
    /// `*:port`.
    Wildcard(Option<i64>),
    /// A CIDR block: the packed network and the length of the prefix.
    Cidr(Vec<u8>, usize),
    /// A host, with the port it has to have.
    Host(Target),
}

impl Rule {
    /// `parseNoProxyRule($area)`.
    fn parse(area: &[u8]) -> Option<Self> {
        // One leading dot is ignored, also before an address.
        let area = area.strip_prefix(b".").unwrap_or(area);
        if area.is_empty() {
            return None;
        }
        if let Some(slash) = position(area, b'/') {
            return Self::parse_cidr(&area[..slash], &area[slash + 1..]);
        }
        let (host, port) = split_host_and_port(area)?;
        if host == b"*" {
            return Some(Self::Wildcard(port));
        }
        Target::parse(host, port).map(Self::Host)
    }

    /// `parseNoProxyCidrRule($area)`. `inet_aton()` shorthand is no
    /// network: `127/8` would be `0.0.0.127/8`.
    fn parse_cidr(network: &[u8], prefix: &[u8]) -> Option<Self> {
        let network = network
            .strip_prefix(b"[")
            .and_then(|network| network.strip_suffix(b"]"))
            .unwrap_or(network);
        let network = pack_ip_address(network)?;
        let bits = i64::try_from(network.len() * 8).ok()?;
        let prefix = parse_bounded(prefix, bits)?;
        Some(Self::Cidr(network, usize::try_from(prefix).ok()?))
    }

    /// `noProxyRuleMatches($target, $rule)`.
    fn matches(&self, target: &Target) -> bool {
        let port_matches = |port: Option<i64>| port.is_none() || port == target.port;
        match (self, &target.host) {
            (Self::Wildcard(port), _) => port_matches(*port),
            (Self::Cidr(network, prefix), Host::Ip(address)) => {
                address.len() == network.len() && matches_prefix(address, network, *prefix)
            }
            (Self::Cidr(..), Host::Domain(_)) => false,
            (Self::Host(rule), host) => {
                port_matches(rule.port) && (rule.host == *host || is_subdomain(host, &rule.host))
            }
        }
    }
}

/// Whether the host is a name under the domain.
fn is_subdomain(host: &Host, domain: &Host) -> bool {
    matches!(
        (host, domain),
        (Host::Domain(name), Host::Domain(domain))
            if name.strip_suffix(domain.as_slice()).is_some_and(|name| name.ends_with(b"."))
    )
}

/// `splitNoProxyHostAndPort($area)`: `None` for a malformed port or
/// bracket.
fn split_host_and_port(area: &[u8]) -> Option<(&[u8], Option<i64>)> {
    const MAX_PORT: i64 = 65535;
    if area.starts_with(b"[") {
        return match area.split_at(position(area, b']')? + 1) {
            (host, []) => Some((host, None)),
            (host, [b':', port @ ..]) => Some((host, Some(parse_bounded(port, MAX_PORT)?))),
            _ => None,
        };
    }
    if pack_host_address(area).is_some() {
        return Some((area, None));
    }
    let Some(colon) = area.iter().rposition(|&b| b == b':') else {
        return Some((area, None));
    };
    let port = parse_bounded(&area[colon + 1..], MAX_PORT)?;
    Some((&area[..colon], Some(port)))
}

/// `parseBoundedUnsignedInteger($value, $max)`.
fn parse_bounded(value: &[u8], max: i64) -> Option<i64> {
    let valid = !value.is_empty() && value.iter().all(u8::is_ascii_digit);
    valid
        .then(|| rfc3986::parse_digits(value))
        .filter(|&value| value <= max)
}

/// `packIpAddress($ip)`.
fn pack_ip_address(ip: &[u8]) -> Option<Vec<u8>> {
    inet_pton(ip).ok().flatten()
}

/// `packHostAddress($host)`: an IP address, also in the `inet_aton()`
/// shorthand that a transport reads as one.
fn pack_host_address(host: &[u8]) -> Option<Vec<u8>> {
    pack_ip_address(host).or_else(|| numeric_ipv4_to_binary(host).map(Vec::from))
}

/// `ipMatchesPrefix($address, $network, $prefix)` of two addresses of one
/// family.
fn matches_prefix(address: &[u8], network: &[u8], prefix: usize) -> bool {
    let (bytes, bits) = (prefix / 8, prefix % 8);
    address[..bytes] == network[..bytes]
        && (bits == 0 || (address[bytes] ^ network[bytes]) >> (8 - bits) == 0)
}

fn position(bytes: &[u8], byte: u8) -> Option<usize> {
    bytes.iter().position(|&b| b == byte)
}
