//! Port of Utils.php: choosing the default handler, and the deprecated
//! helpers.
//!
//! The port has the functions of the cURL extension and of the
//! `allow_url_fopen` setting always, so the checks for them are left out:
//! the stream handler is always there, and the cURL handlers when libcurl
//! is new enough.
//!
//! Upstream: guzzlehttp/guzzle src/Utils.php

use std::sync::Mutex;

use guzzle_promises::exception::Throws;
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Value};
use symfony_deprecation_contracts::trigger_deprecation;

use crate::exception::invalid_argument;
use crate::handler::curl_share_handle_state::CurlShareHandleState;
use crate::handler::{
    CurlHandler, CurlMultiHandler, StreamHandler, StreamTlsSessionCache, curl_version,
    header_processor, protocols, proxy,
};
use crate::php::{self, callable, error, get, is_callable};
use crate::{multiplexing, transport_sharing};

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

/// `Utils::chooseHandler($handlerOptions)`: the handler for this system,
/// or the one of the default handler factory, without middleware.
pub fn choose_handler(handler_options: &PhpArray) -> Throws<Value> {
    let sharing = get(handler_options, "transport_sharing").unwrap_or(&Value::Null);
    let sharing = CurlShareHandleState::normalize_mode(sharing, "transport_sharing")?;
    connection_cap_options(handler_options)?;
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
        return choose_built_in_handler(sharing, handler_options);
    };
    let options = handler_options.clone();
    let built_in = callable(move |_| choose_built_in_handler(sharing, &options));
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

/// `chooseBuiltInHandler($sharingMode, $sharingRequired,
/// $connectionCapsRequired, $handlerOptions)`.
fn choose_built_in_handler(sharing: &'static str, handler_options: &PhpArray) -> Throws<Value> {
    let connection_caps = connection_cap_options(handler_options)?;
    let mut sharing = sharing;
    if !connection_caps.is_empty() && !curl_version::supports_shared_pool_connection_caps() {
        if sharing == transport_sharing::PERSISTENT_REQUIRE {
            let message = format!(
                "The \"max_host_connections\" and \"max_total_connections\" options cannot be combined with required persistent transport sharing because applying connection caps to shared connection pools requires libcurl {} or higher.",
                curl_version::SHARED_POOL_CONNECTION_CAP_VERSION
            );
            return Err(invalid_argument(message, 0, None));
        }
        if sharing == transport_sharing::PERSISTENT_PREFER {
            // This libcurl does not apply the caps to transfers of a shared
            // connection pool (curl #22265), so a share for the life of the
            // handler is the best offer.
            sharing = transport_sharing::HANDLER_PREFER;
        }
    }

    let handler = create_curl_handler(sharing, handler_options, &connection_caps)?;
    if handler.is_none() {
        if sharing == transport_sharing::PERSISTENT_REQUIRE {
            return Err(error(
                "RuntimeException",
                "Required persistent transport sharing requires the PHP cURL extension, curl_exec() or curl_multi_exec(), and a supported libcurl version with SSL support.",
            ));
        }
        if sharing == transport_sharing::HANDLER_REQUIRE && !StreamTlsSessionCache::is_supported() {
            return Err(error(
                "RuntimeException",
                "Required transport sharing requires the PHP cURL extension (curl_exec()/curl_multi_exec()) with a supported libcurl version and SSL support, or PHP 8.6+ with the OpenSSL TLS session API and the allow_url_fopen ini setting.",
            ));
        }
    }
    add_stream_handler(handler, sharing, connection_caps)
}

/// `createCurlHandler($sharingMode, $handlerOptions)`: `None` when libcurl
/// cannot do what the options need.
fn create_curl_handler(
    sharing: &str,
    handler_options: &PhpArray,
    connection_caps: &PhpArray,
) -> Throws<Option<Value>> {
    if !curl_version::supports_curl_handler() {
        return Ok(None);
    }
    if sharing == transport_sharing::HANDLER_REQUIRE
        && !CurlShareHandleState::supports_handler_require_share()
    {
        return Ok(None);
    }

    let mut options = create_curl_handler_options(sharing)?;
    if let Some(max_idle) = get(handler_options, "max_idle_handles")
        && !matches!(max_idle, Value::Null)
    {
        options.insert("max_idle_handles", max_idle.clone());
    }
    let mut multi_options = options.clone();
    multi_options.union(connection_caps);
    if matches!(get(handler_options, "multiplex"), Some(Value::String(m)) if m.as_bytes() == multiplexing::NONE.as_bytes())
    {
        // Only the CurlMultiHandler has this option. The other handlers
        // satisfy NONE for each request without it.
        multi_options.insert("multiplex", Value::from(multiplexing::NONE));
    }
    let multi_handler = Value::Object(CurlMultiHandler::new(&multi_options)?);
    if !connection_caps.is_empty() {
        // The caps are for the transfers of the multi handle, which the
        // CurlHandler for synchronous requests does not use.
        return Ok(Some(multi_handler));
    }
    let handler = Value::Object(CurlHandler::new(&options)?);
    Ok(Some(proxy::wrap_sync(multi_handler, handler)))
}

/// `createCurlHandlerOptions($sharingMode)`.
fn create_curl_handler_options(sharing: &str) -> Throws<PhpArray> {
    let mut options = PhpArray::new();
    if sharing != transport_sharing::NONE
        && let Some(state) = CurlShareHandleState::from_option(&Value::from(sharing))?
    {
        options.insert("transport_sharing", state.into_value());
    }
    Ok(options)
}

/// `addStreamHandler($handler, $sharingMode, $connectionCapOptions)`.
fn add_stream_handler(
    handler: Option<Value>,
    sharing: &str,
    connection_caps: PhpArray,
) -> Throws<Value> {
    let mut options = connection_caps;
    options.insert("transport_sharing", Value::from(sharing));
    let stream_handler = Value::Object(StreamHandler::new(&options)?);
    Ok(match handler {
        Some(handler) => proxy::wrap_streaming(handler, stream_handler),
        None => stream_handler,
    })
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
