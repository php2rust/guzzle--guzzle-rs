//! Port of Handler/DebugResource.php: where the `debug` option writes to.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/DebugResource.php

use php2rs_compatibility_tools::value::Value;

use crate::stand_ins::stdout;

/// `DebugResource::from($value)`: the resource, or PHP's `STDOUT`.
pub fn from(value: Option<&Value>) -> Value {
    match value {
        Some(resource @ Value::Resource(_)) => resource.clone(),
        _ => Value::Resource(stdout()),
    }
}
