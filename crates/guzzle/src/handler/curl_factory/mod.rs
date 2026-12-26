//! Port of Handler/CurlFactory.php and Handler/CurlFactoryInterface.php:
//! makes the curl handle of a request, and the promise of its outcome.
//!
//! PHP 8.4 has no `CURLOPT_SEEKFUNCTION`, so a body that is sent as an
//! upload cannot be sent again by libcurl itself.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/CurlFactory.php src/Handler/CurlFactoryInterface.php
//! src/Handler/CurlFactoryInterface.php

mod callbacks;
mod conf;
mod finish;
mod proxy;
mod raw_options;
mod sink;

/// The private methods that upstream's tests call by reflection.
#[doc(hidden)]
pub mod internals {
    use guzzle_promises::exception::Throws;
    use guzzle_psr7::Request;
    use php2rs_compatibility_tools::value::PhpArray;

    pub use super::finish::{
        ErrorContext, is_connect_timeout_error, redact_handler_stats, redact_proxy_user_info,
        rejection,
    };
    pub use super::proxy::{normalize_header_lines, requires_fresh_connection, tunnel_signature};

    /// `getDefaultConf($easy)`.
    pub fn default_conf(request: &Request, options: &PhpArray) -> Throws<PhpArray> {
        super::Conf::new(request, options).map(|conf| conf.options)
    }

    /// `getDefaultConf($easy)` and then `applyHandlerOptions($easy, $conf)`.
    pub fn handler_conf(request: &Request, options: &PhpArray) -> Throws<PhpArray> {
        let easy = super::EasyRef::new(super::EasyHandle::new(request.clone()));
        easy.lock().options = options.clone();
        let mut conf = super::Conf::new(request, options)?;
        conf.apply_handler_options(&easy, request, options)?;
        Ok(conf.options)
    }
}

use std::sync::{Arc, Mutex};
use std::{fmt, mem};

use guzzle_promises::exception::Throws;
use guzzle_psr7::{Request, diagnostic_value};
use php2rs_compatibility_tools::curl::constants::{
    CURL_HTTP_VERSION_2_0, CURLAUTH_NTLM, CURLAUTH_NTLM_WB, CURLOPT_FORBID_REUSE,
    CURLOPT_FRESH_CONNECT, CURLOPT_HEADERFUNCTION, CURLOPT_HTTP_VERSION, CURLOPT_HTTPAUTH,
    CURLOPT_MAXREDIRS, CURLOPT_PIPEWAIT, CURLOPT_PREREQFUNCTION, CURLOPT_PROGRESSFUNCTION,
    CURLOPT_READFUNCTION, CURLOPT_SHARE, CURLOPT_WRITEFUNCTION, CURLOPT_XFERINFOFUNCTION,
};
use php2rs_compatibility_tools::curl::{CurlHandle, CurlShareHandle, curl_init, curl_reset};
use php2rs_compatibility_tools::value::numeric::int_cast;
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpObject, PhpString, Value};
use psr_http_message::{MessageInterface as _, RequestInterface as _};

use self::conf::{Conf, is_required, normalize_multiplex, version_of};
use self::finish::{CURLE_SEND_FAIL_REWIND, expects_continue};
pub use self::finish::{Handler, finish};
use self::proxy::request_error;
use super::curl_share_handle_state::CurlShareHandleState;
use super::easy_handle::{EasyHandle, EasyRef};
use super::request_framing::RequestFraming;
use super::{curl_functions, curl_version};
use crate::exception::invalid_argument;
use crate::php::{error, from_thrown, get, is_callable, isset, lock};
use crate::transport_sharing;

/// `GuzzleHttp\Handler\CurlFactoryInterface`.
const INTERFACE: &str = "GuzzleHttp\\Handler\\CurlFactoryInterface";

const NO_HOST: &str = "URI must include a scheme and host. Use an absolute URI, a network-path \
                       reference starting with //, or configure a base_uri.";
const HTTP_2_MULTIPLEX: &str =
    "Required multiplexing needs libcurl 8.14.0 or newer built with HTTP/2 support.";
const HTTP_3_MULTIPLEX: &str =
    "Required multiplexing for HTTP/3 needs libcurl 8.13.0 or newer built with HTTP/3 support.";

/// `GuzzleHttp\Handler\CurlFactoryInterface`.
pub trait CurlFactoryInterface: Send + Sync {
    /// `create($request, $options)`: a handle that is ready to run.
    fn create(&self, request: &Request, options: &PhpArray) -> Throws<EasyRef>;

    /// `release($easy)`: takes the curl handle back.
    fn release(&self, easy: &EasyRef) -> Throws<()>;
}

/// A factory as a PHP object, for the `handle_factory` option of the curl
/// handlers.
#[expect(
    clippy::disallowed_types,
    reason = "a PHP object is shared by every variable holding it"
)]
pub struct FactoryObject(Arc<dyn CurlFactoryInterface>);

impl FactoryObject {
    /// The factory as a PHP value.
    #[expect(
        clippy::disallowed_types,
        reason = "a PHP object is shared by every variable holding it"
    )]
    pub fn value(factory: Arc<dyn CurlFactoryInterface>) -> Value {
        Value::new_object(Self(factory))
    }

    /// The factory in a value.
    #[expect(
        clippy::disallowed_types,
        reason = "a PHP object is shared by every variable holding it"
    )]
    pub(crate) fn from_value(value: &Value) -> Throws<Arc<dyn CurlFactoryInterface>> {
        let object = value.as_object().and_then(|o| o.downcast_ref::<Self>());
        object.map(|object| Arc::clone(&object.0)).ok_or_else(|| {
            let given = value.debug_type();
            let message = format!("Cannot assign {given} to property $factory of type {INTERFACE}");
            error("TypeError", message)
        })
    }
}

impl fmt::Debug for FactoryObject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CurlFactoryInterface")
    }
}

impl PhpObject for FactoryObject {
    fn class(&self) -> &'static str {
        INTERFACE
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }
}

/// `GuzzleHttp\Handler\CurlFactory`.
#[derive(Debug)]
pub struct CurlFactory {
    /// `$maxHandles`: how many idle handles are kept.
    max_handles: usize,
    state: Mutex<State>,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "upstream's properties, each a fact about the factory"
)]
#[derive(Debug)]
struct State {
    /// `$handles`: the idle handles.
    handles: Vec<CurlHandle>,
    /// `$proxyTunnelOwner`: whose proxy tunnels they may still have.
    tunnel_owner: Option<PhpString>,
    /// `$poolMayHoldTunnels`.
    may_hold_tunnels: bool,
    is_closed: bool,
    share: Option<Share>,
}

/// A configured share handle.
#[derive(Debug, Clone)]
struct Share {
    handle: CurlShareHandle,
    mode: &'static str,
    /// `$opaqueShareConnectionCache`: it may have connections from
    /// elsewhere.
    is_opaque: bool,
}

/// The `$shareHandle` argument of [`CurlFactory::with_share`].
#[derive(Debug, Clone)]
pub enum ShareHandle {
    /// A handle of Guzzle.
    State(CurlShareHandleState),
    /// Another one.
    Handle(CurlShareHandle),
}

fn invalid(message: &str) -> Value {
    invalid_argument(message, 0, None)
}

/// Whether `name` is a token of HTTP, as upstream's pattern has it.
fn is_token(name: &[u8]) -> bool {
    let is_tchar = |b: &u8| b.is_ascii_alphanumeric() || b"'`#$%&*+.^_|~!-".contains(b);
    !name.is_empty() && name.iter().all(is_tchar)
}

/// `/^\d+(?:\.\d+)?$/D`.
fn is_version(version: &[u8]) -> bool {
    let mut parts = version.splitn(2, |&b| b == b'.');
    parts.all(|part| !part.is_empty() && part.iter().all(u8::is_ascii_digit))
}

impl CurlFactory {
    /// `GuzzleHttp\Handler\CurlFactory`.
    pub const CLASS: &'static str = "GuzzleHttp\\Handler\\CurlFactory";

    /// `new CurlFactory($maxHandles)`.
    pub const fn new(max_handles: usize) -> Self {
        Self::build(max_handles, None)
    }

    /// `new CurlFactory($maxHandles, $shareMode, $shareHandle)`.
    pub fn with_share(
        max_handles: usize,
        share_mode: &Value,
        share_handle: Option<ShareHandle>,
    ) -> Throws<Self> {
        let mode = CurlShareHandleState::normalize_mode(share_mode, "transport_sharing")?;
        let share = match share_handle {
            None => None,
            Some(ShareHandle::State(state)) => {
                if state.mode != mode {
                    return Err(invalid(
                        "The cURL share handle state mode does not match the configured \
                         transport sharing mode.",
                    ));
                }
                // Guzzle's own handles share connections only when they
                // are persistent
                let persistent = [
                    transport_sharing::PERSISTENT_PREFER,
                    transport_sharing::PERSISTENT_REQUIRE,
                ];
                Some((state.handle, persistent.contains(&mode)))
            }
            Some(ShareHandle::Handle(handle)) => Some((handle, true)),
        };
        match (mode, share) {
            (transport_sharing::NONE, None) => Ok(Self::new(max_handles)),
            (transport_sharing::NONE, Some(_)) => Err(invalid(
                "A cURL share handle cannot be provided when transport sharing is disabled.",
            )),
            (_, None) => Err(invalid(
                "A cURL share handle is required when transport sharing is enabled.",
            )),
            (mode, Some((handle, is_opaque))) => {
                let share = Share {
                    handle,
                    mode,
                    is_opaque,
                };
                Ok(Self::build(max_handles, Some(share)))
            }
        }
    }

    /// `count($handles)`.
    #[doc(hidden)]
    pub fn idle_handles(&self) -> usize {
        lock(&self.state).handles.len()
    }

    /// `$shareHandle`.
    #[doc(hidden)]
    pub fn share_handle(&self) -> Option<CurlShareHandle> {
        let state = lock(&self.state);
        state.share.as_ref().map(|share| share.handle.clone())
    }

    /// `$opaqueShareConnectionCache`.
    #[doc(hidden)]
    pub fn has_opaque_share(&self) -> bool {
        let state = lock(&self.state);
        state.share.as_ref().is_some_and(|share| share.is_opaque)
    }

    const fn build(max_handles: usize, share: Option<Share>) -> Self {
        Self {
            max_handles,
            state: Mutex::new(State {
                handles: Vec::new(),
                tunnel_owner: None,
                may_hold_tunnels: false,
                is_closed: false,
                share,
            }),
        }
    }

    /// `close()`: frees the idle handles. The factory cannot be used any
    /// more.
    pub fn close(&self) -> Throws<()> {
        let handles = {
            let mut state = lock(&self.state);
            state.is_closed = true;
            state.share = None;
            mem::take(&mut state.handles)
        };
        // Every handle is cleared; the first failure is thrown
        handles
            .iter()
            .map(clear_callbacks)
            .fold(Ok(()), Result::and)
    }

    /// `assertOpen()`; gives the configured share handle.
    fn open_share(&self) -> Throws<Option<Share>> {
        let state = lock(&self.state);
        if state.is_closed {
            let message = "Cannot use the cURL factory after it has been closed.";
            return Err(error("BadMethodCallException", message));
        }
        Ok(state.share.clone())
    }

    /// Starts with the idle handles a request of this proxy owner may have:
    /// those of another owner go.
    fn own_tunnels(&self, signature: &PhpString) {
        let mut state = lock(&self.state);
        if state.tunnel_owner.as_ref() == Some(signature) {
            return;
        }
        if state.may_hold_tunnels {
            for handle in mem::take(&mut state.handles) {
                // Best effort: this must not end the request at hand
                let _ = clear_callbacks(&handle);
            }
            state.may_hold_tunnels = false;
        }
        state.tunnel_owner = Some(signature.clone());
    }
}

impl Drop for CurlFactory {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

impl CurlFactoryInterface for CurlFactory {
    fn create(&self, request: &Request, options: &PhpArray) -> Throws<EasyRef> {
        let share = self.open_share()?;
        check_request(request)?;
        curl_version::ensure_supported(request)?;
        let multiplex = normalize_multiplex(options)?;
        check_version(request, multiplex)?;

        let options = with_body_as_string(options);
        raw_options::check_request_options(&options)?;
        if let Some(share) = &share {
            raw_options::reject_share(&options)?;
            if share.mode == transport_sharing::PERSISTENT_REQUIRE {
                raw_options::reject_disabled_reuse(&options)?;
            }
        }
        raw_options::reject_unsupported(&options)?;
        raw_options::reject_conflicting(&options)?;
        raw_options::check_versions(&options, request)?;

        let sends_body = request.get_method().as_bytes() != b"HEAD";
        let framing = RequestFraming::analyze(request, sends_body)?;
        let request = framing.request.clone();
        let authorization = proxy::managed_authorization(&request);

        let easy = EasyRef::new(EasyHandle::new(request.clone()));
        easy.lock().options = options.clone();
        let mut conf = Conf::new(&request, &options)?;
        conf.apply_method(&easy, &framing)?;
        conf.apply_handler_options(&easy, &request, &options)?;
        conf.apply_headers(&request)?;
        let mut conf = conf.options;
        if let Some(Value::Array(raw)) = get(&options, "curl") {
            for (option, value) in raw {
                conf.insert(option.clone(), value.clone());
            }
        }

        proxy::cast_credentials(&mut conf)?;
        refuse_expect_replay(&request, &mut conf);
        if is_required(multiplex) {
            check_multiplex_auth(&conf)?;
        }
        proxy::suppress_connect_headers(&request, &mut conf)?;
        proxy::normalize_header_lines(&mut conf)?;
        proxy::apply_headers(&request, &mut conf, authorization)?;
        // The managed lines have been added since
        proxy::normalize_header_lines(&mut conf)?;

        if let Some(share) = &share {
            isolate_proxy(share, &request, &mut conf)?;
        } else if let Some(signature) = proxy::tunnel_signature(&request, &conf)? {
            self.own_tunnels(&signature);
            easy.lock().proxy_tunnel_signature = Some(signature);
        }
        easy.lock().effective_proxy = proxy::effective(&conf);

        conf.insert(
            Key::Int(CURLOPT_HEADERFUNCTION),
            header_fn(&easy, &options)?,
        );
        if let Some(share) = share {
            conf.insert(Key::Int(CURLOPT_SHARE), share.handle.to_value());
        }
        let is_http_2 = matches!(
            conf.get(&Key::Int(CURLOPT_HTTP_VERSION)),
            Some(Value::Int(CURL_HTTP_VERSION_2_0))
        );
        let waits = conf.get(&Key::Int(CURLOPT_PIPEWAIT));

        let idle = lock(&self.state).handles.pop();
        let handle = match idle {
            Some(handle) => handle,
            None => curl_init(None).map_err(from_thrown)?,
        };
        {
            let mut easy = easy.lock();
            easy.uses_pipewait = waits.is_some_and(Value::is_truthy);
            easy.requests_http2_upgrade =
                is_http_2 && request.get_uri().get_scheme().as_bytes() == b"http";
            easy.handle = Some(handle.clone());
        }
        raw_options::apply(&handle, &conf)?;
        Ok(easy)
    }

    fn release(&self, easy: &EasyRef) -> Throws<()> {
        self.open_share()?;
        let mut easy = easy.lock();
        let handle = easy.handle()?.clone();
        easy.handle = None;

        let mut state = lock(&self.state);
        let signature = easy.proxy_tunnel_signature.as_ref();
        // libcurl 8.14 and 8.15 fail every later transfer of a handle that
        // still wants to rewind a body
        let rewinds = easy.errno == CURLE_SEND_FAIL_REWIND || easy.body_rewind_pending;
        if state.handles.len() >= self.max_handles
            || easy.interrupted
            || (signature.is_some() && signature != state.tunnel_owner.as_ref())
            || (rewinds && !curl_version::supports_handle_reuse_after_pending_rewind())
        {
            drop(state);
            drop(easy);
            return clear_callbacks(&handle);
        }
        if signature.is_some() {
            state.may_hold_tunnels = true;
        }
        drop(state);
        drop(easy);

        // curl_reset() keeps the callbacks, and they keep what they use
        clear_callbacks(&handle)?;
        curl_reset(&handle).map_err(from_thrown)?;
        lock(&self.state).handles.push(handle);
        Ok(())
    }
}

/// `clearEasyHandleCallbacks($handle)`.
pub(super) fn clear_callbacks(handle: &CurlHandle) -> Throws<()> {
    for option in [
        CURLOPT_HEADERFUNCTION,
        CURLOPT_READFUNCTION,
        CURLOPT_WRITEFUNCTION,
        CURLOPT_PROGRESSFUNCTION,
        CURLOPT_PREREQFUNCTION,
        CURLOPT_XFERINFOFUNCTION,
    ] {
        curl_functions::curl_setopt(handle, option, &Value::Null)?;
    }
    Ok(())
}

/// The scheme, the method and the version of a request.
fn check_request(request: &Request) -> Throws<()> {
    let fail = |message: &str| Err(request_error(message, request));
    let scheme = request.get_uri().get_scheme();
    if scheme.is_empty() {
        return fail(NO_HOST);
    }
    if !matches!(scheme.as_bytes(), b"http" | b"https") {
        let scheme = diagnostic_value::escape(scheme.as_bytes());
        return fail(&format!("The scheme '{scheme}' is not supported."));
    }

    // A method with a NUL byte and no line break keeps the exception of
    // curl_setopt()
    let method = request.get_method();
    let method = method.as_bytes();
    let has_line_break = method.iter().any(|b| matches!(b, b'\r' | b'\n'));
    if has_line_break || (!method.contains(&0) && !is_token(method)) {
        return fail("HTTP method must be a valid HTTP token.");
    }

    let version = request.get_protocol_version();
    if version.is_empty() {
        return fail("HTTP protocol version must not be empty.");
    }
    if !is_version(version.as_bytes()) {
        return fail("HTTP protocol version must be a valid HTTP version number.");
    }
    Ok(())
}

/// Whether libcurl speaks the HTTP version of the request.
fn check_version(request: &Request, multiplex: &str) -> Throws<()> {
    let is_required = is_required(multiplex);
    let version = request.get_protocol_version();
    let message = match version_of(request) {
        Some(3) if !curl_version::supports_http3() => {
            if is_required {
                HTTP_3_MULTIPLEX
            } else {
                "HTTP/3 is supported by the cURL handler, however the installed PHP cURL \
                 extension or libcurl does not support HTTP/3."
            }
        }
        Some(2) if !curl_version::supports_http2() => {
            if is_required {
                HTTP_2_MULTIPLEX
            } else {
                "HTTP/2 is supported by the cURL handler, however libcurl 7.65.2 or newer built \
                 with HTTP/2 support is required."
            }
        }
        None if !matches!(version.as_bytes(), b"1.0" | b"1.1") => {
            &format!("HTTP/{version} is not supported by the cURL handler.")
        }
        _ => return Ok(()),
    };
    Err(request_error(message, request))
}

/// Moves `$options['curl']['body_as_string']` to
/// `$options['_body_as_string']`.
fn with_body_as_string(options: &PhpArray) -> PhpArray {
    let mut options = options.clone();
    let key = Key::from("body_as_string");
    let value = match options.get_mut(&Key::from("curl")) {
        Some(Value::Array(raw)) => match raw.get(&key) {
            None | Some(Value::Null) => None,
            Some(_) => raw.remove(&key),
        },
        _ => None,
    };
    if let Some(value) = value {
        options.insert("_body_as_string", value);
    }
    options
}

/// `refuseExpectReplay($request, $conf)`: libcurl sends a request again
/// after a 417, with the same `Expect` header, until the redirect limit
/// ends it.
fn refuse_expect_replay(request: &Request, conf: &mut PhpArray) {
    if !conf.contains_key(&Key::Int(CURLOPT_HTTPAUTH)) && expects_continue(request) {
        conf.insert(Key::Int(CURLOPT_MAXREDIRS), Value::Int(0));
    }
}

/// `assertRequiredMultiplexAuthSupported($conf)`: libcurl does NTLM only
/// over HTTP/1.1.
fn check_multiplex_auth(conf: &PhpArray) -> Throws<()> {
    match conf.get(&Key::Int(CURLOPT_HTTPAUTH)) {
        Some(Value::Null | Value::Array(_) | Value::Object(_) | Value::Resource(_)) => {
            Err(invalid(
                "The \"multiplex\" request option cannot be required when the final \
                 CURLOPT_HTTPAUTH cURL option value is not an integer.",
            ))
        }
        Some(auth) if int_cast(auth) & (CURLAUTH_NTLM | CURLAUTH_NTLM_WB) != 0 => Err(invalid(
            "The \"multiplex\" request option cannot be required when the final \
             CURLOPT_HTTPAUTH cURL option value permits NTLM; libcurl retries NTLM \
             authentication over HTTP/1.1.",
        )),
        None | Some(_) => Ok(()),
    }
}

/// `forceFreshConnectionForAuthenticatedProxy($request, $conf)`: which
/// connections a share handle has is not known here.
fn isolate_proxy(share: &Share, request: &Request, conf: &mut PhpArray) -> Throws<()> {
    let Some(proxy) = proxy::effective(conf) else {
        return Ok(());
    };
    let is_at_risk = proxy::requires_fresh_connection(request, &proxy, conf)
        || (share.is_opaque && proxy::is_anonymous_tunnel(request, &proxy, conf));
    if !is_at_risk {
        return Ok(());
    }
    if share.mode == transport_sharing::PERSISTENT_REQUIRE {
        return Err(invalid(
            "Persistent cURL sharing is required, but this request requires a fresh proxy \
             tunnel connection.",
        ));
    }
    conf.insert(Key::Int(CURLOPT_FRESH_CONNECT), Value::Bool(true));
    conf.insert(Key::Int(CURLOPT_FORBID_REUSE), Value::Bool(true));
    Ok(())
}

/// `createHeaderFn($easy)`.
fn header_fn(easy: &EasyRef, options: &PhpArray) -> Throws<Value> {
    let on_headers = get(options, "on_headers").filter(|_| isset(options, "on_headers"));
    if on_headers.is_some_and(|on_headers| !is_callable(on_headers)) {
        return Err(invalid("on_headers must be callable"));
    }
    let keeps_trailers = isset(options, "on_trailers");
    Ok(callbacks::headers(
        easy,
        on_headers.cloned(),
        keeps_trailers,
    ))
}
