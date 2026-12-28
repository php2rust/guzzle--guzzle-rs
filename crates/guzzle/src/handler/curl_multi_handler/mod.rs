//! Port of Handler/CurlMultiHandler.php: runs requests side by side with
//! `curl_multi_exec()`.
//!
//! The handler and the promise of a running transfer refer to each other,
//! as in PHP, whose garbage collector ends such a pair. Here the pair goes
//! when the promise settles, or with [`CurlMultiHandler::close`].
//!
//! Upstream: guzzlehttp/guzzle src/Handler/CurlMultiHandler.php

mod cleanup;
mod options;
mod proxy_tunnel;

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use guzzle_promises::exception::Throws;
use guzzle_promises::promise::Promise;
use guzzle_promises::promise_interface::State as PromiseState;
use guzzle_promises::task_queue::task;
use guzzle_promises::utils::queue;
use guzzle_promises::{PromiseInterface, PromiseRef};
use guzzle_psr7::{Request, diagnostic_value, utils};
use indexmap::IndexMap;
use php2rs_compatibility_tools::curl::constants::{
    CURLM_CALL_MULTI_PERFORM, CURLM_OK, CURLMSG_DONE, CURLOPT_FRESH_CONNECT, CURLOPT_HTTPAUTH,
};
use php2rs_compatibility_tools::curl::{
    CurlHandle, CurlMultiHandle, curl_multi_close, curl_multi_exec, curl_multi_info_read,
    curl_multi_init, curl_multi_select, curl_multi_strerror,
};
use php2rs_compatibility_tools::value::error_handler::silence;
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpObject, PhpString, Thrown, Value};
use psr_http_message::MessageInterface as _;

use self::options::Settings;
use super::curl_factory::{CurlFactory, finish};
use super::curl_handler::{Factory, invalid};
use super::curl_share_handle_state::CurlShareHandleState;
use super::easy_handle::EasyRef;
use super::{clock, curl_functions, curl_version, host_validator};
use crate::exception::{ResponseClass, TransferClass, TransferException, invalid_argument};
use crate::non_serializable_trait::serialize_exception;
use crate::php::{
    self, Invokable, as_request, empty, error, from_thrown, get, to_float, to_thrown,
};
use crate::{multiplexing, transport_sharing};

const CLOSED: &str = "The cURL multi handler was closed before the transfer completed.";

/// `GuzzleHttp\Handler\CurlMultiHandler`.
pub struct CurlMultiHandler {
    this: Weak<Self>,
    factory: Factory,
    settings: Settings,
    state: Mutex<State>,
}

/// The properties that change.
#[doc(hidden)]
#[derive(Default)]
pub struct State {
    /// `$active`: how many transfers libcurl still runs.
    pub active: i64,
    /// `$handles`: the requests, by the number of their handle.
    pub handles: IndexMap<i64, Entry>,
    /// `$delays`: when a delayed request is due.
    pub delays: IndexMap<i64, f64>,
    pub multi_handle: Option<CurlMultiHandle>,
    /// `$closed` and `$closing`.
    pub phase: Phase,
    /// `$multiExecDepth`: above 0 while libcurl may be calling back.
    pub exec_depth: usize,
    /// `$finishingDeferredWork`.
    pub is_finishing: bool,
    pub deferred_cancels: IndexMap<i64, Cancel>,
    /// `$deferredAdds`: the tokens of the requests.
    pub deferred_adds: IndexMap<i64, Token>,
    /// `$deferredClose` and `$deferredCloseExplicit`.
    pub deferred_close: Option<Close>,
    /// `$proxyTunnelOwner`: whose proxy tunnels the multi handle may have.
    pub tunnel_owner: Option<PhpString>,
    /// `$activeProxyTunnelHandles`, which also gives
    /// `$activeProxyTunnelSignatures`.
    pub active_tunnels: IndexMap<i64, PhpString>,
    /// `$messageProcessingDepth`.
    pub message_depth: usize,
    /// `$shareHandleState`.
    pub share: Option<CurlShareHandleState>,
}

impl State {
    /// `hasOnlyDelayedTransfers()`. The last count of libcurl can include
    /// pushes and miss transfers that were just attached.
    fn has_only_delayed_transfers(&self) -> bool {
        self.active == 0 && !self.delays.is_empty() && self.delays.len() == self.handles.len()
    }
}

/// Tells a request from a later one that has its handle.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token(u64);

impl Token {
    /// A token that no other request has.
    #[doc(hidden)]
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

impl Default for Token {
    fn default() -> Self {
        Self::new()
    }
}

/// A request of the handler.
#[doc(hidden)]
#[derive(Clone)]
pub struct Entry {
    pub easy: EasyRef,
    pub deferred: PromiseRef,
    pub token: Token,
    /// Whether the multi handle has it.
    pub attached: bool,
}

/// A request to take out when libcurl no longer runs.
#[doc(hidden)]
#[derive(Clone)]
pub struct Cancel {
    pub easy: EasyRef,
    pub attached: bool,
}

#[doc(hidden)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Open,
    Closing,
    Closed,
}

/// What closes the handler.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Close {
    /// `close()`, which rejects the promises and throws.
    Explicit,
    /// The destructor.
    Destructor,
}

/// The exception of a transfer that cannot go on: with the response, when
/// there is one.
fn failure(easy: &EasyRef, message: &str, previous: Option<Value>) -> Value {
    let (request, response) = {
        let easy = easy.lock();
        (easy.request.clone(), easy.response.clone())
    };
    let exception = match response {
        Some(response) => TransferException::response(
            ResponseClass::Response,
            message,
            request,
            response,
            previous,
        ),
        None => TransferException::new(TransferClass::Request, message, request, 0, previous),
    };
    exception.into_value()
}

/// `new HandlerClosedException(...)`.
fn handler_closed(easy: &EasyRef) -> Value {
    let request = easy.lock().request.clone();
    TransferException::new(TransferClass::HandlerClosed, CLOSED, request, 0, None).into_value()
}

/// `P\State::isPending($promise)`.
fn is_pending(promise: &dyn PromiseInterface) -> bool {
    promise.get_state() == PromiseState::Pending
}

fn select(multi: &CurlMultiHandle, timeout: f64) -> Throws<i64> {
    curl_multi_select(multi, timeout).map_err(from_thrown)
}

impl CurlMultiHandler {
    /// `GuzzleHttp\Handler\CurlMultiHandler`.
    pub const CLASS: &'static str = "GuzzleHttp\\Handler\\CurlMultiHandler";

    /// `new CurlMultiHandler($options)`, with the options `handle_factory`
    /// (a [`FactoryObject`](super::curl_factory::FactoryObject)),
    /// `max_host_connections`, `max_idle_handles`, `max_total_connections`,
    /// `multiplex`, `options` (of `curl_multi_setopt()`), `select_timeout`
    /// and `transport_sharing`.
    #[expect(clippy::disallowed_types, reason = "every copy is the same object")]
    pub fn new(options: &PhpArray) -> Throws<Arc<Self>> {
        let (settings, factory, share) = options::read(options)?;
        Ok(Arc::new_cyclic(|this| Self {
            this: this.clone(),
            factory,
            settings,
            state: Mutex::new(State {
                share,
                ..State::default()
            }),
        }))
    }

    /// The properties that change.
    #[doc(hidden)]
    pub fn state(&self) -> MutexGuard<'_, State> {
        php::lock(&self.state)
    }

    /// `$factory`, when it is the handler's own.
    #[doc(hidden)]
    pub const fn own_factory(&self) -> Option<&CurlFactory> {
        self.factory.own()
    }

    /// `$selectTimeout`.
    #[doc(hidden)]
    pub const fn select_timeout(&self) -> f64 {
        self.settings.select_timeout
    }

    fn is_open(&self) -> bool {
        self.state().phase == Phase::Open
    }

    /// Whether the handler is open and has a multi handle.
    fn is_running(&self) -> bool {
        let state = self.state();
        state.phase == Phase::Open && state.multi_handle.is_some()
    }

    fn assert_open(&self) -> Throws<()> {
        if self.is_open() {
            return Ok(());
        }
        let message = "Cannot use the cURL multi handler after it has been closed.";
        Err(error("BadMethodCallException", message))
    }

    /// `$handler($request, $options)`.
    pub fn invoke(&self, request: &Request, options: &PhpArray) -> Throws<PromiseRef> {
        self.assert_open()?;
        host_validator::assert_request_host(request)?;

        let easy = self.factory.get().create(request, options)?;
        let prepared = self
            .reject_disabled_multiplex_conflict(&easy, options)
            .and_then(|()| self.apply_multiplex_none(&easy, options))
            .and_then(|()| self.apply_proxy_tunnel_ownership(&easy));
        if let Err(e) = prepared {
            // The first failure counts
            let _ = self.factory.get().release(&easy);
            return Err(e);
        }

        let id = easy.lock().handle()?.id();
        let token = Token::new();
        let promise = self.promise(id, token, &easy);
        let entry = Entry {
            easy: easy.clone(),
            deferred: PromiseRef::clone(&promise),
            token,
            attached: false,
        };
        if let Err(e) = self.add_request(entry) {
            self.discard_pending_request(id, &easy);
            return Err(e);
        }
        Ok(promise)
    }

    /// The promise of a request.
    fn promise(&self, id: i64, token: Token, easy: &EasyRef) -> PromiseRef {
        let wait = {
            let (this, easy) = (self.this.upgrade(), easy.clone());
            move |promise: &Promise| {
                let this = this.as_ref();
                this.map_or(Ok(()), |this| this.wait(id, token, &easy, promise))
            }
        };
        let cancel = {
            let this = self.this.upgrade();
            move |_: &Promise| {
                let this = this.as_ref();
                this.map_or(Ok(()), |this| this.cancel(id, token))
            }
        };
        Promise::with_self(Some(wait), Some(cancel))
    }

    /// The wait function of a request's promise.
    fn wait(&self, id: i64, token: Token, easy: &EasyRef, promise: &Promise) -> Throws<()> {
        if self.state().phase == Phase::Closed {
            // A destructor closes without rejecting what it drops
            return Err(handler_closed(easy));
        }
        // Waiting cannot drive libcurl while it runs a callback
        let is_nested = self.state().exec_depth > 0;
        let stopped = if is_nested {
            self.fail_nested_wait(id, token)
        } else {
            self.execute_until(id, token)
        };
        let stalled = match stopped {
            Ok(stalled) => stalled,
            Err(e) => {
                // The first failure counts
                let _ = self.cancel(id, token);
                return Err(e);
            }
        };
        // Settling can be queued
        queue().run()?;
        if easy.lock().deferred_settled || !is_pending(promise) {
            return Ok(());
        }
        let message = format!(
            "Waiting on cURL multi handler transfer {id} cannot make progress ({stalled})."
        );
        promise.reject(failure(easy, &message, None))
    }

    /// `CURLOPT_PIPEWAIT` does nothing on a handler without multiplexing,
    /// so a request that asks for it there is a mistake. The default mode
    /// is not: it just does not wait.
    fn reject_disabled_multiplex_conflict(&self, easy: &EasyRef, options: &PhpArray) -> Throws<()> {
        if !self.settings.multiplex_disabled {
            return Ok(());
        }
        let multiplex = get(options, "multiplex");
        let is = |mode: &str| multiplex == Some(&Value::from(mode));
        let conflicts = if is(multiplexing::WAIT) {
            // HTTP/1.1 does not wait
            easy.lock().uses_pipewait
        } else {
            is(multiplexing::REQUIRE_EAGER) || is(multiplexing::REQUIRE_WAIT)
        };
        if !conflicts {
            return Ok(());
        }
        Err(invalid(
            "The \"multiplex\" request option cannot be combined with a CurlMultiHandler whose \
             \"multiplex\" option is Multiplexing::NONE; remove the handler option or set the \
             request option to \"eager\".",
        ))
    }

    /// `Multiplexing::NONE` of a request: it must not share its connection
    /// with a concurrent one. That holds for HTTP/1.x, and for every
    /// request of a handler without multiplexing; what would break it is
    /// refused.
    fn apply_multiplex_none(&self, easy: &EasyRef, options: &PhpArray) -> Throws<()> {
        let is_none = get(options, "multiplex") == Some(&Value::from(multiplexing::NONE));
        if !is_none || self.settings.multiplex_disabled {
            return Ok(());
        }
        if self.own_factory().is_none() {
            return Err(invalid(
                "The \"multiplex\" request option can only be Multiplexing::NONE on a \
                 CurlMultiHandler with a custom \"handle_factory\" when the handler's own \
                 \"multiplex\" option is Multiplexing::NONE, because the guarantee is enforced \
                 against the native easy handle the factory controls.",
            ));
        }
        let request = easy.lock().request.clone();
        let version = request.get_protocol_version();
        if !matches!(version.as_bytes(), b"1.0" | b"1.1") {
            return Err(invalid(
                "The \"multiplex\" request option can only be Multiplexing::NONE for an \
                 HTTP/1.x request on a CurlMultiHandler that permits multiplexing; set the \
                 \"multiplex\" client or CurlMultiHandler constructor option to \
                 Multiplexing::NONE to disable multiplexing for every transfer, or send the \
                 request with its \"version\" option set to \"1.1\".",
            ));
        }
        let mode = self.state().share.as_ref().map(|share| share.mode);
        let requires_sharing = mode == Some(transport_sharing::PERSISTENT_REQUIRE);
        if requires_sharing {
            // It forbids the fresh connection below
            return Err(invalid(
                "The \"multiplex\" request option cannot be Multiplexing::NONE on a \
                 CurlMultiHandler that permits multiplexing and requires persistent transport \
                 sharing; set the \"multiplex\" client or CurlMultiHandler constructor option \
                 to Multiplexing::NONE, or use TransportSharing::PERSISTENT_PREFER.",
            ));
        }
        if let Some(Value::Array(raw)) = get(options, "curl")
            && raw.contains_key(&Key::Int(CURLOPT_HTTPAUTH))
        {
            // libcurl's own retry ignores CURLOPT_FRESH_CONNECT
            return Err(invalid(
                "The \"multiplex\" request option cannot be Multiplexing::NONE combined with \
                 the raw CURLOPT_HTTPAUTH cURL option on a CurlMultiHandler that permits \
                 multiplexing; remove the raw option, or set the \"multiplex\" client or \
                 CurlMultiHandler constructor option to Multiplexing::NONE.",
            ));
        }
        let expect = request.get_header_line(b"Expect");
        if utils::caseless_contains(expect.as_bytes(), b"100-continue") {
            return Err(invalid(
                "The \"multiplex\" request option cannot be Multiplexing::NONE for a request \
                 carrying an \"Expect: 100-continue\" header on a CurlMultiHandler that permits \
                 multiplexing; remove the explicitly supplied \"Expect\" header, set the \
                 \"expect\" request option to false to prevent it being added automatically, or \
                 set the \"multiplex\" client or CurlMultiHandler constructor option to \
                 Multiplexing::NONE.",
            ));
        }
        if curl_version::supports_http_version_reuse_matching() {
            return Ok(());
        }
        // These libcurls may give HTTP/1.x an idle multiplexed connection
        let handle = easy.lock().handle()?.clone();
        if curl_functions::curl_setopt(&handle, CURLOPT_FRESH_CONNECT, &Value::Bool(true))? {
            return Ok(());
        }
        Err(invalid("Unable to set cURL option CURLOPT_FRESH_CONNECT."))
    }

    /// `addHandleToMulti($id, $easy)`.
    #[doc(hidden)]
    pub fn add_handle_to_multi(&self, id: i64, easy: &EasyRef) -> Throws<()> {
        self.isolate_from_foreign_active_proxy_tunnel(easy)?;
        let multi = self.multi_handle()?;
        let handle = easy.lock().handle()?.clone();
        let code = curl_functions::curl_multi_add_handle(&multi, &handle)?;
        if code != CURLM_OK {
            let reason = curl_multi_strerror(code);
            let message = format!(
                "Unable to add the cURL handle to the cURL multi handler: {reason} ({code})."
            );
            return Err(proxy_tunnel::request_error(easy, &message, None));
        }
        self.mark_proxy_tunnel_active(id, easy);
        if let Some(entry) = self.state().handles.get_mut(&id) {
            entry.attached = true;
        }
        Ok(())
    }

    /// `tick()`: runs the event loop once.
    pub fn tick(&self) -> Throws<()> {
        self.tick_for(None)
    }

    /// `tick()`, without waiting for more when the request is done.
    fn tick_for(&self, target: Option<(i64, Token)>) -> Throws<()> {
        self.assert_open()?;
        self.add_due_requests()?;

        // libcurl runs in the queue, so that other tasks run too
        loop {
            self.queue_tick();
            queue().run()?;
            if self.state().exec_depth > 0 {
                // In a callback: the outer call goes on when it returns
                return Ok(());
            }
            if !self.is_running() {
                return Ok(());
            }
            self.process_messages()?;
            if !self.is_running() {
                return Ok(());
            }
            if queue().is_empty() {
                break;
            }
        }

        if target.is_some_and(|(id, token)| !self.has_request(id, token)) {
            return Ok(());
        }
        let is_active = self.state().active != 0;
        if is_active && select(&self.multi_handle()?, self.effective_select_timeout())? == -1 {
            // https://bugs.php.net/bug.php?id=61141
            clock::sleep(250);
        }
        loop {
            let code = self.execute_multi()?;
            if !self.is_running() {
                return Ok(());
            }
            if code != CURLM_CALL_MULTI_PERFORM {
                break;
            }
            select(&self.multi_handle()?, self.effective_select_timeout())?;
        }
        self.process_messages()
    }

    /// Attaches the delayed requests that are due.
    fn add_due_requests(&self) -> Throws<()> {
        let due: Vec<_> = {
            let state = self.state();
            if state.exec_depth > 0 || state.delays.is_empty() {
                return Ok(());
            }
            let now = clock::now();
            let due = state.delays.iter().filter(|(_, time)| now >= **time);
            let due = due.map(|(id, _)| *id).collect();
            drop(state);
            due
        };
        for id in due {
            let entry = {
                let mut state = self.state();
                state.delays.shift_remove(&id);
                state.handles.get(&id).cloned()
            };
            if let Some(entry) = entry {
                self.attach_or_reject(id, &entry)?;
            }
        }
        Ok(())
    }

    /// Attaches a request whose promise the caller already has, so a
    /// failure rejects it.
    fn attach_or_reject(&self, id: i64, entry: &Entry) -> Throws<()> {
        let Err(e) = self.add_handle_to_multi(id, &entry.easy) else {
            return Ok(());
        };
        self.discard_pending_request(id, &entry.easy);
        if is_pending(&*entry.deferred) {
            entry.deferred.reject(e)?;
        }
        Ok(())
    }

    fn queue_tick(&self) {
        if let Some(this) = self.this.upgrade() {
            queue().add(task(move || this.tick_in_queue()));
        }
    }

    /// `tickInQueue()`: runs libcurl once without waiting.
    #[doc(hidden)]
    pub fn tick_in_queue(&self) -> Throws<()> {
        if self.state().exec_depth > 0 || !self.is_running() {
            return Ok(());
        }
        let code = self.execute_multi()?;
        if self.is_running() && code == CURLM_CALL_MULTI_PERFORM {
            select(&self.multi_handle()?, 0.0)?;
            self.queue_tick();
        }
        Ok(())
    }

    /// `execute()`: runs until every transfer has ended.
    pub fn execute(&self) -> Throws<()> {
        self.assert_open()?;
        if self.state().exec_depth > 0 {
            return Err(error(
                "LogicException",
                "Cannot run the cURL multi event loop from inside a cURL callback; the callback \
                 must return before transfers can progress.",
            ));
        }
        loop {
            let queue_is_empty = queue().is_empty();
            let sleeps = {
                let state = self.state();
                let is_done = state.handles.is_empty() && queue_is_empty;
                if state.phase != Phase::Open || is_done {
                    return Ok(());
                }
                state.has_only_delayed_transfers() && queue_is_empty
            };
            if sleeps {
                clock::sleep(self.time_to_next());
            }
            self.tick()?;
        }
    }

    /// Runs until this request has ended: why it stopped, in case it has
    /// not.
    fn execute_until(&self, id: i64, token: Token) -> Throws<&'static str> {
        self.assert_open()?;
        while self.is_open() && self.has_request(id, token) {
            let queue_is_empty = queue().is_empty();
            let sleeps = {
                let state = self.state();
                state.has_only_delayed_transfers() && queue_is_empty
            };
            if sleeps {
                clock::sleep(self.time_to_next());
            }
            self.tick_for(Some((id, token)))?;
        }
        // The queue may change the answer
        let stalled = self.describe_stalled_wait(id, token);
        if self.is_open() && !queue().is_empty() {
            queue().run()?;
        }
        Ok(stalled)
    }

    fn describe_stalled_wait(&self, id: i64, token: Token) -> &'static str {
        match self.state().handles.get(&id) {
            Some(entry) if entry.token == token => {
                "the handler stopped driving it while it was still tracked"
            }
            Some(_) => "its native cURL handle ID was reused by another request",
            None => "its entry was removed without settling",
        }
    }

    /// Whether the request is still pending, and not another one with its
    /// handle.
    fn has_request(&self, id: i64, token: Token) -> bool {
        let state = self.state();
        state
            .handles
            .get(&id)
            .is_some_and(|entry| entry.token == token)
    }

    /// `executeMulti()`.
    fn execute_multi(&self) -> Throws<i64> {
        self.state().exec_depth += 1;
        let result = self.multi_handle().and_then(|multi| {
            let mut active = self.state().active;
            let result = curl_multi_exec(&multi, &mut active);
            self.state().active = active;
            result.map_err(from_thrown)
        });
        let interrupted = result.as_ref().err().map(|e| {
            let entries = self.cancel_interrupted_transfers();
            (entries, e.clone())
        });
        self.state().exec_depth -= 1;

        let finished = self.finish_deferred_work();
        if let Some((entries, e)) = interrupted {
            // Queued: a wait that the exception interrupts rejects its own
            // promise first
            queue().add(task(move || cleanup::reject_interrupted(&entries, &e)));
        }
        finished.and(result)
    }

    /// `addRequest($entry)`.
    #[doc(hidden)]
    pub fn add_request(&self, entry: Entry) -> Throws<()> {
        let easy = entry.easy.clone();
        let id = easy.lock().handle()?.id();
        if let Some(displaced) = self.take_request(id)
            && is_pending(&*displaced.deferred)
        {
            let message = format!(
                "cURL multi handler transfer {id} was displaced by another request that reused \
                 its native cURL handle ID."
            );
            let failure = failure(&displaced.easy, &message, None);
            displaced.deferred.reject(failure)?;
        }

        let delay = {
            let options = &easy.lock().options;
            let delay = get(options, "delay").filter(|_| !empty(options, "delay"));
            delay.map(to_float)
        };
        let token = entry.token;
        let is_deferred = {
            let mut state = self.state();
            state.handles.insert(id, entry);
            if let Some(delay) = delay {
                state.delays.insert(id, clock::now() + delay / 1000.0);
                return Ok(());
            }
            let is_deferred = state.exec_depth > 0;
            if is_deferred {
                // libcurl takes no new handle from its callbacks
                state.deferred_adds.insert(id, token);
            }
            is_deferred
        };
        if is_deferred {
            return Ok(());
        }
        self.add_handle_to_multi(id, &easy)
    }

    /// `processMessages()`: settles the transfers that have ended.
    fn process_messages(&self) -> Throws<()> {
        self.state().message_depth += 1;
        let result = self.read_messages();
        self.state().message_depth -= 1;
        self.finish_deferred_work().and(result)
    }

    fn read_messages(&self) -> Throws<()> {
        while self.is_open() {
            let multi = self.multi_handle()?;
            let Some(done) = curl_multi_info_read(&multi, &mut 0) else {
                break;
            };
            if get(&done, "msg") != Some(&Value::Int(CURLMSG_DONE)) {
                continue;
            }
            let handle = get(&done, "handle").and_then(CurlHandle::from_value);
            let (Some(handle), Some(&Value::Int(errno))) = (handle, get(&done, "result")) else {
                continue;
            };
            let id = handle.id();
            self.remove_handle_from_multi(id, &handle)?;

            let entry = {
                let mut state = self.state();
                let entry = state.handles.shift_remove(&id);
                if entry.is_some() {
                    state.delays.shift_remove(&id);
                }
                entry
            };
            let Some(entry) = entry else {
                // Cancelled
                continue;
            };
            entry.easy.lock().errno = errno;

            let retry = |request: &Request, options: &PhpArray| self.invoke(request, options);
            let result = finish(&retry, &entry.easy, self.factory.get());
            // The callbacks may have settled the promise
            if !is_pending(&*entry.deferred) {
                continue;
            }
            entry.easy.lock().deferred_settled = true;
            match result {
                Ok(promise) => entry.deferred.resolve(promise.to_value())?,
                Err(e) => entry.deferred.reject(e)?,
            }
        }
        Ok(())
    }

    /// Waiting ends when the next delayed request is due.
    fn effective_select_timeout(&self) -> f64 {
        let timeout = self.settings.select_timeout;
        if self.state().delays.is_empty() {
            return timeout;
        }
        timeout.min(self.seconds_to_next())
    }

    fn seconds_to_next(&self) -> f64 {
        let now = clock::now();
        let next = self
            .state()
            .delays
            .values()
            .copied()
            .fold(f64::MAX, f64::min);
        (next - now).max(0.0)
    }

    /// `timeToNext()`: microseconds.
    #[doc(hidden)]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the cast stops at i64::MAX, as upstream's min()"
    )]
    pub fn time_to_next(&self) -> i64 {
        (self.seconds_to_next() * 1_000_000.0) as i64
    }

    /// `getMultiHandle()`: makes it and sets its options at first use.
    #[doc(hidden)]
    pub fn multi_handle(&self) -> Throws<CurlMultiHandle> {
        let existing = self.state().multi_handle.clone();
        if let Some(multi) = existing {
            return Ok(multi);
        }
        self.assert_open()?;
        let multi = curl_multi_init().map_err(from_thrown)?;
        if let Err(e) = self.apply_multi_options(&multi) {
            curl_multi_close(&multi).map_err(from_thrown)?;
            return Err(e);
        }
        self.state().multi_handle = Some(multi.clone());
        Ok(multi)
    }

    fn apply_multi_options(&self, multi: &CurlMultiHandle) -> Throws<()> {
        for (option, value) in &self.settings.multi_options {
            let option = match option {
                Key::Int(option) => *option,
                Key::Str(name) => {
                    let name = diagnostic_value::escape(name.as_bytes());
                    return Err(invalid(format!("Invalid cURL multi option \"{name}\".")));
                }
            };
            let refused = |previous| {
                let option = options::format_multi_option(&Key::Int(option));
                let message = format!(
                    "Unable to apply the cURL multi option {option}; it was rejected by the \
                     runtime libcurl."
                );
                invalid_argument(message, 0, previous)
            };
            match silence(|| curl_functions::curl_multi_setopt(multi, option, value)) {
                Ok(true) => {}
                Ok(false) => return Err(refused(None)),
                Err(e) => return Err(refused(Some(e))),
            }
        }
        Ok(())
    }
}

impl Drop for CurlMultiHandler {
    fn drop(&mut self) {
        self.destruct();
    }
}

impl Invokable for CurlMultiHandler {
    fn invoke(&self, arguments: &[Value]) -> Throws<Value> {
        let (request, options) = php::request_and_options(arguments)?;
        let Some(request) = as_request(&request) else {
            return Ok(Value::Null);
        };
        Self::invoke(self, request, &options).map(|promise| promise.to_value())
    }
}

impl PhpObject for CurlMultiHandler {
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
        ["__invoke", "tick", "execute", "close"]
            .map(str::to_owned)
            .to_vec()
    }

    fn call_method(&self, name: &str, arguments: &[Value]) -> Option<Result<Value, Thrown>> {
        let result = match name.to_ascii_lowercase().as_str() {
            "__invoke" => Invokable::invoke(self, arguments),
            "tick" => self.tick().map(|()| Value::Null),
            "execute" => self.execute().map(|()| Value::Null),
            "close" => self.close().map(|()| Value::Null),
            _ => return None,
        };
        Some(result.map_err(|e| to_thrown(&e)))
    }
}

impl fmt::Debug for CurlMultiHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CurlMultiHandler")
    }
}
