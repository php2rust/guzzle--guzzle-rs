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
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Value};
use symfony_deprecation_contracts::trigger_deprecation;

use crate::exception::invalid_argument;
use crate::handler::{header_processor, protocols};
use crate::php::{self, callable, error, get, is_callable};
use crate::transport_sharing;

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
    let sharing = normalize_sharing(get(handler_options, "transport_sharing"))?;
    let connection_caps = connection_cap_options(handler_options)?;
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
    let factory = php::lock(&DEFAULT_HANDLER_FACTORY).clone();
    let Some(factory) = factory else {
        return choose_built_in_handler(sharing, &connection_caps);
    };
    let built_in = callable(move |_| choose_built_in_handler(sharing, &connection_caps));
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

/// `CurlShareHandleState::normalizeMode($sharing, 'transport_sharing')`.
fn normalize_sharing(sharing: Option<&Value>) -> Throws<&'static str> {
    let sharing = match sharing {
        None | Some(Value::Null) => return Ok(transport_sharing::NONE),
        Some(sharing) => sharing,
    };
    let modes = [
        transport_sharing::NONE,
        transport_sharing::HANDLER_PREFER,
        transport_sharing::HANDLER_REQUIRE,
        transport_sharing::PERSISTENT_PREFER,
        transport_sharing::PERSISTENT_REQUIRE,
    ];
    modes
        .into_iter()
        .find(|mode| matches!(sharing, Value::String(s) if s.as_bytes() == mode.as_bytes()))
        .ok_or_else(|| {
            invalid_argument(
                format!(
                    "The \"transport_sharing\" option must be null or a GuzzleHttp\\TransportSharing::* constant; received {}.",
                    sharing.debug_type()
                ),
                0,
                None,
            )
        })
}

/// The built-in handler: none is ported yet, so this throws what upstream
/// throws without ext-curl and `allow_url_fopen`.
fn choose_built_in_handler(sharing: &str, connection_caps: &PhpArray) -> Throws<Value> {
    if sharing == transport_sharing::PERSISTENT_REQUIRE {
        if !connection_caps.is_empty() {
            return Err(invalid_argument(
                "The \"max_host_connections\" and \"max_total_connections\" options cannot be combined with required persistent transport sharing because applying connection caps to shared connection pools requires libcurl 8.22.0 or higher.",
                0,
                None,
            ));
        }
        return Err(error(
            "RuntimeException",
            "Required persistent transport sharing requires the PHP cURL extension, curl_exec() or curl_multi_exec(), and a supported libcurl version with SSL support.",
        ));
    }
    if sharing == transport_sharing::HANDLER_REQUIRE {
        return Err(error(
            "RuntimeException",
            "Required transport sharing requires the PHP cURL extension (curl_exec()/curl_multi_exec()) with a supported libcurl version and SSL support, or PHP 8.6+ with the OpenSSL TLS session API and the allow_url_fopen ini setting.",
        ));
    }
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

/// `Utils::normalizeProtocols($protocols)`, deprecated.
pub fn normalize_protocols(protocols: &Value) -> Throws<PhpArray> {
    deprecated("GuzzleHttp\\Utils::normalizeProtocols", "");
    protocols::normalize(protocols)
}
