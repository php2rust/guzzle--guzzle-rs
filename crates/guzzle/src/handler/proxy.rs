//! Port of Handler/Proxy.php: handlers that give each request to one of
//! two handlers.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/Proxy.php

use guzzle_promises::exception::Throws;
use php2rs_compatibility_tools::value::{PhpArray, PhpObject, Thrown, Value};

use crate::php::{self, Invokable, empty, to_thrown};
use crate::request_options::{STREAM, SYNCHRONOUS};

/// `Proxy::wrapSync($default, $sync)`: `sync` gets the synchronous
/// requests, and `default` all other requests.
pub fn wrap_sync(default: Value, sync: Value) -> Value {
    Value::new_object(Proxied {
        option: SYNCHRONOUS,
        default,
        selected: sync,
    })
}

/// `Proxy::wrapStreaming($default, $streaming)`: `streaming` gets the
/// requests with the `stream` option, and `default` all other requests.
pub fn wrap_streaming(default: Value, streaming: Value) -> Value {
    Value::new_object(Proxied {
        option: STREAM,
        default,
        selected: streaming,
    })
}

/// The default handler of a handler of this module, and the other one: what
/// upstream's tests read from the static variables of the closure.
#[doc(hidden)]
pub fn handlers(proxied: &Value) -> Option<(&Value, &Value)> {
    let proxied = proxied.as_object()?.downcast_ref::<Proxied>()?;
    Some((&proxied.default, &proxied.selected))
}

/// The closure of `wrapSync()` and `wrapStreaming()`.
#[derive(Debug)]
pub(crate) struct Proxied {
    /// The option that selects the second handler.
    option: &'static str,
    default: Value,
    selected: Value,
}

impl Invokable for Proxied {
    fn invoke(&self, arguments: &[Value]) -> Throws<Value> {
        let (request, options) = php::request_and_options(arguments)?;
        let handler = if empty(&options, self.option) {
            &self.default
        } else {
            &self.selected
        };
        php::call(handler, &[request, Value::Array(options)])
    }
}

impl PhpObject for Proxied {
    fn class(&self) -> &'static str {
        "Closure"
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn methods(&self) -> Vec<String> {
        vec!["__invoke".to_owned()]
    }

    fn call_method(&self, name: &str, arguments: &[Value]) -> Option<Result<Value, Thrown>> {
        name.eq_ignore_ascii_case("__invoke")
            .then(|| self.invoke(arguments).map_err(|e| to_thrown(&e)))
    }
}
