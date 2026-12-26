//! Port of Handler/CurlShareHandleState.php: the share handle that the
//! `transport_sharing` option asks for.
//!
//! The functions and constants that upstream looks for are there, except
//! `curl_share_init_persistent()`, which is new in PHP 8.5: as on PHP 8.4,
//! `persistent_prefer` is `handler_prefer` and `persistent_require` throws.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/CurlShareHandleState.php

use std::iter;

use guzzle_promises::exception::Throws;
use php2rs_compatibility_tools::curl::CurlShareHandle;
use php2rs_compatibility_tools::curl::constants::{
    CURL_LOCK_DATA_DNS, CURL_LOCK_DATA_SSL_SESSION, CURLSHOPT_SHARE,
};
use php2rs_compatibility_tools::value::{PhpArray, PhpObject, Thrown, Value};

use super::{curl_functions, curl_version};
use crate::exception::invalid_argument;
use crate::non_serializable_trait::serialize_exception;
use crate::php::{get, isset, to_thrown};
use crate::transport_sharing;

/// `GuzzleHttp\Handler\CurlShareHandleState`.
#[derive(Debug, Clone)]
pub struct CurlShareHandleState {
    /// `$handle`.
    pub handle: CurlShareHandle,
    /// `$mode`: one of [`transport_sharing`]'s.
    pub mode: &'static str,
}

impl PhpObject for CurlShareHandleState {
    fn class(&self) -> &'static str {
        "GuzzleHttp\\Handler\\CurlShareHandleState"
    }

    fn properties(&self) -> PhpArray {
        [
            ("handle", self.handle.to_value()),
            ("mode", Value::from(self.mode)),
        ]
        .into_iter()
        .collect()
    }

    fn serialize_exception(&self) -> Option<Thrown> {
        Some(serialize_exception(self.class()))
    }
}

const MODES: [&str; 5] = [
    transport_sharing::NONE,
    transport_sharing::HANDLER_PREFER,
    transport_sharing::HANDLER_REQUIRE,
    transport_sharing::PERSISTENT_PREFER,
    transport_sharing::PERSISTENT_REQUIRE,
];

impl CurlShareHandleState {
    /// `GuzzleHttp\Handler\CurlShareHandleState`.
    pub const CLASS: &'static str = "GuzzleHttp\\Handler\\CurlShareHandleState";

    /// `CurlShareHandleState::fromOption($sharing)`.
    pub fn from_option(sharing: &Value) -> Throws<Option<Self>> {
        if let Some(state) = Self::from_value(sharing) {
            return Ok(Some(state.clone()));
        }
        match Self::normalize_mode(sharing, "transport_sharing")? {
            mode @ transport_sharing::HANDLER_PREFER => Ok(Self::handler_share(mode).ok()),
            mode @ transport_sharing::HANDLER_REQUIRE => Self::handler_share(mode).map(Some),
            transport_sharing::PERSISTENT_PREFER => {
                Ok(Self::handler_share(transport_sharing::HANDLER_PREFER).ok())
            }
            transport_sharing::PERSISTENT_REQUIRE => Err(persistent_share_error()),
            _ => Ok(None),
        }
    }

    /// The state in a value (`$value instanceof self`).
    pub fn from_value(value: &Value) -> Option<&Self> {
        value.as_object()?.downcast_ref()
    }

    /// The state as a PHP object.
    pub fn into_value(self) -> Value {
        Value::new_object(self)
    }

    /// `CurlShareHandleState::normalizeMode($sharing, $option)`.
    pub fn normalize_mode(sharing: &Value, option: &str) -> Throws<&'static str> {
        if let Some(state) = Self::from_value(sharing) {
            return Ok(state.mode);
        }
        let mode = match sharing {
            Value::Null => Some(transport_sharing::NONE),
            Value::String(name) => MODES.into_iter().find(|m| m.as_bytes() == name.as_bytes()),
            _ => None,
        };
        mode.ok_or_else(|| {
            let message = format!(
                "The \"{option}\" option must be null or a GuzzleHttp\\TransportSharing::* \
                 constant; received {}.",
                sharing.debug_type()
            );
            invalid_argument(message, 0, None)
        })
    }

    /// `assertNoRequiredSharingCustomFactoryConflict($options,
    /// $handlerName)`.
    pub fn assert_no_required_sharing_custom_factory_conflict(
        options: &PhpArray,
        handler_name: &str,
    ) -> Throws<()> {
        if !isset(options, "handle_factory") {
            return Ok(());
        }
        let sharing = get(options, "transport_sharing").unwrap_or(&Value::Null);
        let mode = Self::normalize_mode(sharing, "transport_sharing")?;
        if !matches!(
            mode,
            transport_sharing::HANDLER_REQUIRE | transport_sharing::PERSISTENT_REQUIRE
        ) {
            return Ok(());
        }
        let message = format!(
            "The \"transport_sharing\" {handler_name} option cannot require sharing with a \
             custom \"handle_factory\" because Guzzle cannot ensure that the custom factory \
             applies CURLOPT_SHARE."
        );
        Err(invalid_argument(message, 0, None))
    }

    /// `CurlShareHandleState::supportsHandlerRequireShare()`.
    pub fn supports_handler_require_share() -> bool {
        curl_version::supports_handler_sharing() && curl_version::supports_ssl_session_sharing()
    }

    /// `createHandlerShare($mode)`.
    fn handler_share(mode: &'static str) -> Throws<Self> {
        curl_version::ensure_handler_sharing_supported()?;
        if mode == transport_sharing::HANDLER_REQUIRE {
            curl_version::ensure_ssl_session_sharing_supported()?;
        }
        let ssl = curl_version::supports_ssl_session_sharing();
        let locks = iter::once(CURL_LOCK_DATA_DNS).chain(ssl.then_some(CURL_LOCK_DATA_SSL_SESSION));

        let handle = curl_functions::curl_share_init()?;
        for lock in locks {
            let set = curl_functions::curl_share_setopt(&handle, CURLSHOPT_SHARE, lock);
            let set = set.map_err(|e| {
                let reason = to_thrown(&e).message;
                let message = format!(
                    "Unable to configure cURL share handle: {}",
                    reason.to_string_lossy()
                );
                invalid_argument(message, 0, Some(e))
            })?;
            if !set {
                let message =
                    format!("Unable to configure cURL share handle with lock data {lock}.");
                return Err(invalid_argument(message, 0, None));
            }
        }
        Ok(Self { handle, mode })
    }
}

/// What `createPersistentShare()` throws without
/// `curl_share_init_persistent()`.
fn persistent_share_error() -> Value {
    let supported = curl_version::ensure_connection_sharing_supported()
        .and_then(|()| curl_version::ensure_ssl_session_sharing_supported());
    supported.err().unwrap_or_else(|| {
        invalid_argument(
            "The \"transport_sharing\" option requires persistent cURL share handle support.",
            0,
            None,
        )
    })
}
