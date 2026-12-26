//! Port of Handler/ProxyTls.php: the `proxy_tls` option.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/ProxyTls.php

use guzzle_promises::exception::Throws;
use php2rs_compatibility_tools::value::{Key, PhpString, Value};

use crate::exception::invalid_argument;

/// The `verify` setting of a proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verify<'a> {
    /// `false`: the certificate is not verified.
    Disabled,
    /// `true`: the certificate is verified with the default CA certificates.
    Default,
    /// The path of a CA file or directory to verify with.
    With(&'a PhpString),
}

fn invalid(reason: &str) -> Value {
    let message = format!("Invalid proxy_tls request option: {reason}");
    invalid_argument(message, 0, None)
}

/// `ProxyTls::normalize($proxyTls)`: its `verify` setting, the only key it
/// can have.
pub fn verify(proxy_tls: &Value) -> Throws<Option<Verify<'_>>> {
    let Value::Array(proxy_tls) = proxy_tls else {
        return Err(invalid("an array is required"));
    };
    let mut verify = None;
    for (key, value) in proxy_tls.iter() {
        if *key != Key::from("verify") {
            return Err(invalid("unknown key provided"));
        }
        verify = Some(match value {
            Value::Bool(false) => Verify::Disabled,
            Value::Bool(true) => Verify::Default,
            Value::String(path) => Verify::With(path),
            _ => return Err(invalid("verify must be a boolean or a string")),
        });
    }
    Ok(verify)
}
