//! Port of ProxySelection.php: what the `proxy` option decides for a
//! request.
//!
//! Upstream: guzzlehttp/guzzle src/ProxySelection.php

use php2rs_compatibility_tools::value::PhpString;

/// `GuzzleHttp\ProxySelection`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxySelection(Decision);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Decision {
    None,
    Proxy(PhpString),
    Bypassed,
    Disabled,
}

impl ProxySelection {
    /// `ProxySelection::none()`: no decision.
    pub const fn none() -> Self {
        Self(Decision::None)
    }

    /// `ProxySelection::proxy($proxy)`: this proxy; `''` disables proxies.
    pub fn proxy(proxy: PhpString) -> Self {
        if proxy.is_empty() {
            Self::disabled()
        } else {
            Self(Decision::Proxy(proxy))
        }
    }

    /// `ProxySelection::bypassed()`: a "no" entry matched.
    pub const fn bypassed() -> Self {
        Self(Decision::Bypassed)
    }

    /// `ProxySelection::disabled()`: the option turns proxies off.
    pub const fn disabled() -> Self {
        Self(Decision::Disabled)
    }

    /// `getProxy()`.
    pub const fn get_proxy(&self) -> Option<&PhpString> {
        match &self.0 {
            Decision::Proxy(proxy) => Some(proxy),
            _ => None,
        }
    }

    /// `hasProxy()`.
    pub const fn has_proxy(&self) -> bool {
        self.get_proxy().is_some()
    }

    /// `isBypassed()`.
    pub const fn is_bypassed(&self) -> bool {
        matches!(self.0, Decision::Bypassed)
    }

    /// `isDisabled()`.
    pub const fn is_disabled(&self) -> bool {
        matches!(self.0, Decision::Disabled)
    }

    /// `shouldDisableProxy()`.
    pub const fn should_disable_proxy(&self) -> bool {
        self.is_bypassed() || self.is_disabled()
    }
}
