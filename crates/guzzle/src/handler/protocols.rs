//! Port of Handler/Protocols.php: the `protocols` option.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/Protocols.php

use guzzle_promises::exception::Throws;
use php2rs_compatibility_tools::value::{PhpArray, Value};

use crate::exception::invalid_argument;

/// `Protocols::normalize($protocols)`: the protocols, each once.
pub fn normalize(protocols: &Value) -> Throws<PhpArray> {
    let refuse = |message: &str| Err(invalid_argument(message, 0, None));
    let protocols = match protocols {
        Value::Array(protocols) if !protocols.is_empty() => protocols,
        _ => return refuse("protocols must be a non-empty array of \"http\" and/or \"https\""),
    };
    let mut normalized: Vec<&Value> = Vec::new();
    for protocol in protocols.values() {
        let Value::String(name) = protocol else {
            return refuse("protocols must contain only strings");
        };
        if !matches!(name.as_bytes(), b"http" | b"https") {
            return refuse("protocols may only contain \"http\" and \"https\"");
        }
        if !normalized.contains(&protocol) {
            normalized.push(protocol);
        }
    }
    Ok(PhpArray::list(normalized.into_iter().cloned()))
}
