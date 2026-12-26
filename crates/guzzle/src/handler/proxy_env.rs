//! Port of Handler/ProxyEnv.php: the proxy of the environment, as libcurl
//! reads it.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/ProxyEnv.php

use guzzle_promises::exception::Throws;
use php2rs_compatibility_tools::value as php_value;
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Value};
use psr_http_message::UriInterface;

use crate::proxy_options::{self, split_areas};
use crate::proxy_selection::ProxySelection;

/// `ProxyEnv::resolveProxySelection($uri, $proxyOption)`: what the `proxy`
/// option decides, else what the environment does.
pub fn resolve_proxy_selection(
    uri: &dyn UriInterface,
    proxy_option: &Value,
) -> Throws<ProxySelection> {
    let selection = proxy_options::resolve(uri, proxy_option)?;
    if selection.has_proxy() || selection.should_disable_proxy() {
        return Ok(selection);
    }
    let Some(proxy) = get_proxy_for_scheme(&uri.get_scheme().to_string()) else {
        return Ok(selection);
    };
    if let Some(no_proxy) = get_no_proxy()
        && proxy_options::is_uri_in_no_proxy(uri, &split_no_proxy(no_proxy.as_bytes()))?
    {
        return Ok(ProxySelection::bypassed());
    }
    Ok(ProxySelection::proxy(proxy))
}

/// `ProxyEnv::getProxyForScheme($scheme)`: the first that is set of
/// `<scheme>_proxy`, its upper-case name, `all_proxy` and `ALL_PROXY`.
///
/// `HTTP_PROXY` is never read: a CGI server sets it from a `Proxy` request
/// header (<https://httpoxy.org>).
pub fn get_proxy_for_scheme(scheme: &str) -> Option<PhpString> {
    let scheme = scheme.to_ascii_lowercase();
    let upper_case = (scheme != "http").then(|| format!("{}_PROXY", scheme.to_ascii_uppercase()));
    getenv(&format!("{scheme}_proxy"))
        .or_else(|| upper_case.as_deref().and_then(getenv))
        .or_else(|| getenv("all_proxy"))
        .or_else(|| getenv("ALL_PROXY"))
}

/// `ProxyEnv::getNoProxy()`.
pub fn get_no_proxy() -> Option<PhpString> {
    getenv("no_proxy").or_else(|| getenv("NO_PROXY"))
}

/// `ProxyEnv::splitNoProxy($noProxy)`: the entries, which commas or blanks
/// separate.
pub fn split_no_proxy(no_proxy: &[u8]) -> PhpArray {
    PhpArray::list(split_areas(no_proxy).map(|entry| Value::String(PhpString::from(entry))))
}

/// `getenv($name)`: an empty variable is unset, as for libcurl.
fn getenv(name: &str) -> Option<PhpString> {
    php_value::env::getenv(name.as_bytes()).filter(|value| !value.is_empty())
}
