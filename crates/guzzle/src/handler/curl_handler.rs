//! Port of Handler/CurlHandler.php: runs each request with a blocking
//! `curl_exec()`.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/CurlHandler.php

use std::fmt;
use std::sync::{Arc, Mutex};

use guzzle_promises::PromiseRef;
use guzzle_promises::exception::Throws;
use guzzle_psr7::{Request, diagnostic_value};
use php2rs_compatibility_tools::curl as php_curl;
use php2rs_compatibility_tools::value::{PhpArray, PhpObject, PhpString, Thrown, Value};

use super::curl_factory::{CurlFactory, CurlFactoryInterface, FactoryObject, ShareHandle, finish};
use super::curl_share_handle_state::CurlShareHandleState;
use super::{clock, host_validator};
use crate::exception::invalid_argument;
use crate::non_serializable_trait::serialize_exception;
use crate::php::{
    self, Invokable, as_request, error, from_thrown, get, isset, to_float, to_thrown,
};
use crate::transport_sharing;

/// The constructor's options.
const KNOWN_OPTIONS: [&str; 3] = ["handle_factory", "max_idle_handles", "transport_sharing"];

/// `GuzzleHttp\Handler\CurlHandler`.
pub struct CurlHandler {
    factory: Factory,
    /// `$shareHandleState`, while the handler is open.
    state: Mutex<State>,
}

/// `$factory` and `$ownsFactory` of both curl handlers.
#[expect(clippy::disallowed_types, reason = "the caller keeps its factory too")]
pub(super) enum Factory {
    Own(CurlFactory),
    Given(Arc<dyn CurlFactoryInterface>),
}

impl Factory {
    /// The `handle_factory` option, or a factory for the sharing mode and
    /// its share handle.
    pub(super) fn new(
        handler: &str,
        options: &PhpArray,
        (sharing, mode): (&Value, &str),
        max_idle_handles: usize,
    ) -> Throws<(Self, Option<CurlShareHandleState>)> {
        let given = get(options, "handle_factory").filter(|_| isset(options, "handle_factory"));
        if let Some(factory) = given {
            if isset(options, "max_idle_handles") {
                return Err(invalid(format!(
                    "The \"max_idle_handles\" {handler} option cannot be combined with a \
                     custom \"handle_factory\". Configure idle handle retention on the factory \
                     instead."
                )));
            }
            let factory = FactoryObject::from_value(factory)?;
            return Ok((Self::Given(factory), None));
        }

        let share = if mode == transport_sharing::NONE {
            None
        } else {
            CurlShareHandleState::from_option(sharing)?
        };
        let factory = match share.clone() {
            None => CurlFactory::new(max_idle_handles),
            Some(share) => {
                let mode = Value::from(share.mode);
                let share = Some(ShareHandle::State(share));
                CurlFactory::with_share(max_idle_handles, &mode, share)?
            }
        };
        Ok((Self::Own(factory), share))
    }

    /// The factory, whoever made it.
    pub(super) fn get(&self) -> &dyn CurlFactoryInterface {
        match self {
            Self::Own(factory) => factory,
            Self::Given(factory) => &**factory,
        }
    }

    /// The factory, when it is the handler's own.
    pub(super) const fn own(&self) -> Option<&CurlFactory> {
        match self {
            Self::Own(factory) => Some(factory),
            Self::Given(_) => None,
        }
    }
}

#[derive(Debug)]
struct State {
    is_closed: bool,
    share: Option<CurlShareHandleState>,
}

pub(super) fn invalid(message: impl Into<PhpString>) -> Value {
    invalid_argument(message, 0, None)
}

/// The `max_idle_handles` option of a handler.
pub(super) fn max_idle_handles(options: &PhpArray, default: usize) -> Throws<usize> {
    let value = match get(options, "max_idle_handles") {
        None | Some(Value::Null) => return Ok(default),
        Some(Value::Int(value)) => usize::try_from(*value).ok(),
        Some(_) => None,
    };
    value.ok_or_else(|| invalid("max_idle_handles must be a non-negative integer."))
}

impl CurlHandler {
    /// `GuzzleHttp\Handler\CurlHandler`.
    pub const CLASS: &'static str = "GuzzleHttp\\Handler\\CurlHandler";

    /// `new CurlHandler($options)`, with the options `handle_factory` (a
    /// [`FactoryObject`]), `max_idle_handles` and `transport_sharing`.
    #[expect(clippy::disallowed_types, reason = "every copy is the same object")]
    pub fn new(options: &PhpArray) -> Throws<Arc<Self>> {
        for name in options.keys() {
            let name = name.bytes();
            if !KNOWN_OPTIONS.iter().any(|known| known.as_bytes() == &*name) {
                let name = diagnostic_value::escape(&name);
                let message = format!("Invalid CurlHandler constructor option \"{name}\".");
                return Err(invalid(message));
            }
        }
        CurlShareHandleState::assert_no_required_sharing_custom_factory_conflict(
            options,
            "CurlHandler",
        )?;
        let sharing = get(options, "transport_sharing").unwrap_or(&Value::Null);
        let mode = CurlShareHandleState::normalize_mode(sharing, "transport_sharing")?;
        let max_idle_handles = max_idle_handles(options, 3)?;

        let sharing = (sharing, mode);
        let (factory, share) = Factory::new("CurlHandler", options, sharing, max_idle_handles)?;
        Ok(Arc::new(Self {
            factory,
            state: Mutex::new(State {
                is_closed: false,
                share,
            }),
        }))
    }

    /// `$factory`, when it is the handler's own.
    #[doc(hidden)]
    pub const fn own_factory(&self) -> Option<&CurlFactory> {
        self.factory.own()
    }

    /// `$shareHandleState`.
    #[doc(hidden)]
    pub fn share_handle_state(&self) -> Option<CurlShareHandleState> {
        php::lock(&self.state).share.clone()
    }

    /// `$handler($request, $options)`.
    pub fn invoke(&self, request: &Request, options: &PhpArray) -> Throws<PromiseRef> {
        if php::lock(&self.state).is_closed {
            let message = "Cannot use the cURL handler after it has been closed.";
            return Err(error("BadMethodCallException", message));
        }
        host_validator::assert_request_host(request)?;
        if let Some(delay) = get(options, "delay").filter(|_| isset(options, "delay")) {
            #[expect(clippy::cast_possible_truncation, reason = "PHP's (int) cast")]
            clock::sleep((to_float(delay) * 1000.0) as i64);
        }

        let factory = self.factory.get();
        let easy = factory.create(request, options)?;
        let handle = easy.lock().handle()?.clone();
        if let Err(thrown) = php_curl::curl_exec(&handle) {
            // From a raw cURL callback, which nothing wraps
            easy.lock().interrupted = true;
            let _ = factory.release(&easy);
            return Err(from_thrown(thrown));
        }
        easy.lock().errno = php_curl::curl_errno(&handle);
        finish(
            &|request, options| self.invoke(request, options),
            &easy,
            factory,
        )
    }

    /// `close()`: frees what the handler owns. It cannot be used any more.
    pub fn close(&self) -> Throws<()> {
        {
            let mut state = php::lock(&self.state);
            if state.is_closed {
                return Ok(());
            }
            state.is_closed = true;
            state.share = None;
        }
        self.own_factory().map_or(Ok(()), CurlFactory::close)
    }
}

impl Invokable for CurlHandler {
    fn invoke(&self, arguments: &[Value]) -> Throws<Value> {
        let (request, options) = php::request_and_options(arguments)?;
        let Some(request) = as_request(&request) else {
            return Ok(Value::Null);
        };
        Self::invoke(self, request, &options).map(|promise| promise.to_value())
    }
}

impl PhpObject for CurlHandler {
    fn class(&self) -> &str {
        Self::CLASS
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn serialize_exception(&self) -> Option<Thrown> {
        Some(serialize_exception(self.class()))
    }

    fn methods(&self) -> Vec<String> {
        ["__invoke", "close"].map(str::to_owned).to_vec()
    }

    fn call_method(&self, name: &str, arguments: &[Value]) -> Option<Result<Value, Thrown>> {
        let result = if name.eq_ignore_ascii_case("__invoke") {
            Invokable::invoke(self, arguments)
        } else if name.eq_ignore_ascii_case("close") {
            self.close().map(|()| Value::Null)
        } else {
            return None;
        };
        Some(result.map_err(|e| to_thrown(&e)))
    }
}

impl fmt::Debug for CurlHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CurlHandler")
    }
}
