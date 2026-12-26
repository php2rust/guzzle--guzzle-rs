//! The constructor's options.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/CurlMultiHandler.php

use guzzle_promises::exception::Throws;
use guzzle_psr7::diagnostic_value;
use php2rs_compatibility_tools::curl::constants::{
    CURLMOPT_CHUNK_LENGTH_PENALTY_SIZE, CURLMOPT_CONTENT_LENGTH_PENALTY_SIZE,
    CURLMOPT_MAX_CONCURRENT_STREAMS, CURLMOPT_MAX_HOST_CONNECTIONS, CURLMOPT_MAX_PIPELINE_LENGTH,
    CURLMOPT_MAX_TOTAL_CONNECTIONS, CURLMOPT_MAXCONNECTS, CURLMOPT_PIPELINING,
    CURLMOPT_PUSHFUNCTION,
};
use php2rs_compatibility_tools::value::{Key, PhpArray, Value};

use super::super::curl_handler::{Factory, invalid, max_idle_handles};
use super::super::curl_share_handle_state::CurlShareHandleState;
use super::super::{curl_version, timeout};
use crate::php::{get, isset, to_float};
use crate::{multiplexing, transport_sharing};

const HANDLER: &str = "CurlMultiHandler";

const KNOWN_OPTIONS: [&str; 8] = [
    "handle_factory",
    "max_host_connections",
    "max_idle_handles",
    "max_total_connections",
    "multiplex",
    "options",
    "select_timeout",
    "transport_sharing",
];

/// `CONNECTION_CAP_OPTIONS`.
const CONNECTION_CAPS: [(&str, i64); 2] = [
    ("max_host_connections", CURLMOPT_MAX_HOST_CONNECTIONS),
    ("max_total_connections", CURLMOPT_MAX_TOTAL_CONNECTIONS),
];

/// The names of PHP's `CURLMOPT_*` constants.
const MULTI_OPTIONS: [(i64, &str); 9] = [
    (
        CURLMOPT_CHUNK_LENGTH_PENALTY_SIZE,
        "CURLMOPT_CHUNK_LENGTH_PENALTY_SIZE",
    ),
    (
        CURLMOPT_CONTENT_LENGTH_PENALTY_SIZE,
        "CURLMOPT_CONTENT_LENGTH_PENALTY_SIZE",
    ),
    (CURLMOPT_MAXCONNECTS, "CURLMOPT_MAXCONNECTS"),
    (
        CURLMOPT_MAX_CONCURRENT_STREAMS,
        "CURLMOPT_MAX_CONCURRENT_STREAMS",
    ),
    (
        CURLMOPT_MAX_HOST_CONNECTIONS,
        "CURLMOPT_MAX_HOST_CONNECTIONS",
    ),
    (CURLMOPT_MAX_PIPELINE_LENGTH, "CURLMOPT_MAX_PIPELINE_LENGTH"),
    (
        CURLMOPT_MAX_TOTAL_CONNECTIONS,
        "CURLMOPT_MAX_TOTAL_CONNECTIONS",
    ),
    (CURLMOPT_PIPELINING, "CURLMOPT_PIPELINING"),
    (CURLMOPT_PUSHFUNCTION, "CURLMOPT_PUSHFUNCTION"),
];

/// The options that stay as they are.
pub(super) struct Settings {
    pub select_timeout: f64,
    /// `$options`: those of `curl_multi_setopt()`.
    pub multi_options: PhpArray,
    /// `$multiplexDisabled`.
    pub multiplex_disabled: bool,
}

/// Reads the constructor's options.
pub(super) fn read(
    options: &PhpArray,
) -> Throws<(Settings, Factory, Option<CurlShareHandleState>)> {
    reject_unknown(options)?;
    let multiplex_disabled = is_multiplex_disabled(options)?;
    CurlShareHandleState::assert_no_required_sharing_custom_factory_conflict(options, HANDLER)?;
    let sharing = get(options, "transport_sharing").unwrap_or(&Value::Null);
    let mode = CurlShareHandleState::normalize_mode(sharing, "transport_sharing")?;

    let default_timeout = Value::Float(1.0);
    let select_timeout =
        get(options, "select_timeout").filter(|_| isset(options, "select_timeout"));
    let select_timeout = select_timeout.unwrap_or(&default_timeout);
    timeout::to_milliseconds(select_timeout, "select_timeout")?;

    let settings = Settings {
        select_timeout: to_float(select_timeout),
        multi_options: multi_options(options, multiplex_disabled)?,
        multiplex_disabled,
    };
    let prefer = Value::from(transport_sharing::HANDLER_PREFER);
    let sharing = if needs_own_share(options, sharing, mode)? {
        (&prefer, transport_sharing::HANDLER_PREFER)
    } else {
        (sharing, mode)
    };
    let max_idle_handles = max_idle_handles(options, 50)?;
    let (factory, share) = Factory::new(HANDLER, options, sharing, max_idle_handles)?;
    Ok((settings, factory, share))
}

fn reject_unknown(options: &PhpArray) -> Throws<()> {
    for name in options.keys() {
        let name = name.bytes();
        if !KNOWN_OPTIONS.iter().any(|known| known.as_bytes() == &*name) {
            let name = diagnostic_value::escape(&name);
            let message = format!("Invalid CurlMultiHandler constructor option \"{name}\".");
            return Err(invalid(message));
        }
    }
    Ok(())
}

/// The `multiplex` option, which can only be `Multiplexing::NONE`.
fn is_multiplex_disabled(options: &PhpArray) -> Throws<bool> {
    let Some(multiplex) = get(options, "multiplex").filter(|_| isset(options, "multiplex")) else {
        return Ok(false);
    };
    let is = |mode: &str| *multiplex == Value::from(mode);
    if is(multiplexing::NONE) {
        return Ok(true);
    }
    let of_requests = [
        multiplexing::EAGER,
        multiplexing::WAIT,
        multiplexing::REQUIRE_EAGER,
        multiplexing::REQUIRE_WAIT,
    ];
    if of_requests.into_iter().any(is) {
        return Err(invalid(
            "The \"multiplex\" CurlMultiHandler option only accepts Multiplexing::NONE; the \
             eager, wait, and required modes are request options.",
        ));
    }
    let given = multiplex.debug_type();
    Err(invalid(format!(
        "The \"multiplex\" CurlMultiHandler option must be null or Multiplexing::NONE; received \
         {given}."
    )))
}

/// The options of `curl_multi_setopt()`.
fn multi_options(options: &PhpArray, multiplex_disabled: bool) -> Throws<PhpArray> {
    let mut multi_options = match get(options, "options") {
        None | Some(Value::Null) => PhpArray::new(),
        Some(Value::Array(options)) => options.clone(),
        Some(_) => return Err(invalid("options must be an array of cURL multi options")),
    };
    for option in multi_options.keys() {
        if let Some(instead) = replacement(option) {
            let option = format_multi_option(option);
            return Err(invalid(format!(
                "Passing {option} in the cURL multi handler \"options\" is not supported. Use \
                 {instead} instead."
            )));
        }
    }
    for (name, option) in CONNECTION_CAPS {
        let Some(value) = get(options, name).filter(|_| isset(options, name)) else {
            continue;
        };
        if !matches!(value, Value::Int(1..)) {
            return Err(invalid(format!("{name} must be a positive integer.")));
        }
        multi_options.insert(Key::Int(option), value.clone());
    }
    if multiplex_disabled {
        // CURLPIPE_NOTHING
        multi_options.insert(Key::Int(CURLMOPT_PIPELINING), Value::Int(0));
    }
    Ok(multi_options)
}

/// What to use in place of a raw option that Guzzle manages.
const fn replacement(option: &Key) -> Option<&'static str> {
    match option {
        Key::Int(CURLMOPT_MAX_HOST_CONNECTIONS) => {
            Some("the \"max_host_connections\" client option or cURL multi handler option")
        }
        Key::Int(CURLMOPT_MAX_TOTAL_CONNECTIONS) => {
            Some("the \"max_total_connections\" client option or cURL multi handler option")
        }
        Key::Int(CURLMOPT_PIPELINING) => Some(
            "Multiplexing::NONE via the \"multiplex\" cURL multi handler or client option to \
             disable multiplexing, or remove the raw option for the runtime default \
             (multiplexing defaults on from libcurl 7.62, except 7.65.0 and 7.65.1)",
        ),
        _ => None,
    }
}

/// `formatCurlMultiOption($option)`.
pub(super) fn format_multi_option(option: &Key) -> String {
    match option {
        Key::Str(name) => format!("\"{}\"", diagnostic_value::escape(name.as_bytes())),
        Key::Int(option) => {
            let known = MULTI_OPTIONS.iter().find(|(known, _)| known == option);
            known.map_or_else(
                || option.to_string(),
                |(_, name)| format!("{name} ({option})"),
            )
        }
    }
}

/// Before 8.22.0 libcurl applies no connection caps to a shared pool
/// (curl #22265), so caps and persistent sharing do not go together:
/// whether preferred sharing must do with a share handle of this handler.
fn needs_own_share(options: &PhpArray, sharing: &Value, mode: &str) -> Throws<bool> {
    let cap = CONNECTION_CAPS
        .iter()
        .find(|(name, _)| isset(options, name));
    let Some((name, _)) = cap else {
        return Ok(false);
    };
    if curl_version::supports_shared_pool_connection_caps() {
        return Ok(false);
    }
    let prefers = mode == transport_sharing::PERSISTENT_PREFER;
    let is_state = CurlShareHandleState::from_value(sharing).is_some();
    if mode == transport_sharing::PERSISTENT_REQUIRE || (is_state && prefers) {
        let version = curl_version::SHARED_POOL_CONNECTION_CAP_VERSION;
        return Err(invalid(format!(
            "{name} cannot be combined with persistent transport sharing because applying \
             connection caps to shared connection pools requires libcurl {version} or higher."
        )));
    }
    Ok(prefers)
}
