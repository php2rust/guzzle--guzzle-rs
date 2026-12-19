//! Port of Utils.php: choosing the default handler, and the deprecated
//! helpers.
//!
//! The built-in handlers (cURL and PHP streams) are not ported yet:
//! without a default handler factory, `chooseHandler()` throws the
//! `RuntimeException` upstream throws when no transport is available.
//!
//! Upstream: guzzlehttp/guzzle src/Utils.php

use std::sync::Mutex;

use guzzle_promises::exception::Throws;
use php_value::{PhpArray, PhpString, Value};
use symfony_deprecation_contracts::trigger_deprecation;

use crate::exception::invalid_argument;
use crate::handler::header_processor;
use crate::php::{self, callable, error, get, is_callable};

/// `ClientInterface::MAJOR_VERSION`.
pub const MAJOR_VERSION: i64 = 8;

/// `Utils::$defaultHandlerFactory`.
static DEFAULT_HANDLER_FACTORY: Mutex<Option<Value>> = Mutex::new(None);

/// `Utils::setDefaultHandlerFactory($factory)`: the callable
/// `chooseHandler()` asks for a handler, `fn(array $handlerOptions,
/// callable $default): callable`.
pub fn set_default_handler_factory(factory: Option<Value>) {
    *php::lock(&DEFAULT_HANDLER_FACTORY) = factory;
}

/// `Utils::chooseHandler($handlerOptions)`.
pub fn choose_handler(handler_options: &PhpArray) -> Throws<Value> {
    if let Some(max_idle) = get(handler_options, "max_idle_handles")
        && !matches!(max_idle, Value::Null)
        && !matches!(max_idle, Value::Int(i) if *i >= 0)
    {
        return Err(invalid_argument(
            "max_idle_handles must be a non-negative integer.",
            0,
            None,
        ));
    }
    let connection_caps = connection_cap_options(handler_options)?;
    let factory = php::lock(&DEFAULT_HANDLER_FACTORY).clone();
    let Some(factory) = factory else {
        return choose_built_in_handler(&connection_caps);
    };
    let built_in = callable(move |_| choose_built_in_handler(&connection_caps));
    let handler = php::call(&factory, &[Value::Array(handler_options.clone()), built_in])?;
    if !is_callable(&handler) {
        return Err(error(
            "TypeError",
            format!(
                "GuzzleHttp\\Utils::chooseHandler(): Return value must be of type callable, {} returned",
                handler.debug_type()
            ),
        ));
    }
    Ok(handler)
}

/// The built-in handler: none is ported yet.
fn choose_built_in_handler(connection_caps: &PhpArray) -> Throws<Value> {
    if !connection_caps.is_empty() {
        return Err(error(
            "RuntimeException",
            "Connection cap options require a cap-capable cURL multi handler or the allow_url_fopen ini setting for stream fallback.",
        ));
    }
    Err(error(
        "RuntimeException",
        "GuzzleHttp requires a supported cURL version with SSL support, the allow_url_fopen ini setting, or a custom HTTP handler.",
    ))
}

/// The `max_host_connections` and `max_total_connections` options, which
/// must be positive integers.
fn connection_cap_options(handler_options: &PhpArray) -> Throws<PhpArray> {
    let mut options = PhpArray::new();
    for cap in ["max_host_connections", "max_total_connections"] {
        match get(handler_options, cap) {
            None | Some(Value::Null) => {}
            Some(Value::Int(i)) if *i >= 1 => options.insert(cap, Value::Int(*i)),
            Some(_) => {
                return Err(invalid_argument(
                    format!("{cap} must be a positive integer."),
                    0,
                    None,
                ));
            }
        }
    }
    Ok(options)
}

fn deprecated(method: &str, extra: &str) {
    trigger_deprecation(
        b"guzzlehttp/guzzle",
        b"8.5",
        format!("{method}() is deprecated and will be removed in 9.0.{extra}").as_bytes(),
    );
}

/// `Utils::headersFromLines($lines)`, deprecated.
pub fn headers_from_lines(lines: &[PhpString]) -> PhpArray {
    deprecated("GuzzleHttp\\Utils::headersFromLines", "");
    header_processor::headers_from_lines(lines)
}

/// `Utils::defaultUserAgent()`, deprecated.
pub fn default_user_agent() -> String {
    deprecated(
        "GuzzleHttp\\Utils::defaultUserAgent",
        " Use GuzzleHttp\\ClientInterface::MAJOR_VERSION to build the string instead.",
    );
    format!("GuzzleHttp/{MAJOR_VERSION}")
}

/// `Utils::normalizeHeaderKeys($headers)`, deprecated.
pub fn normalize_header_keys(headers: &PhpArray) -> PhpArray {
    deprecated("GuzzleHttp\\Utils::normalizeHeaderKeys", "");
    header_processor::normalize_header_keys(headers)
}
