//! Port of Handler/MockHandler.php: a handler that returns queued
//! responses, promises and exceptions.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/MockHandler.php

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::{fmt, fs, slice};

use guzzle_promises::create::{promise_for, rejection_for};
use guzzle_promises::exception::{Throws, is_throwable};
use guzzle_promises::{PromiseRef, as_promise, callback};
use guzzle_psr7::utils::stream_from_value;
use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::value::{
    PhpArray, PhpObject, PhpString, Thrown, Value, path, stream,
};
use psr_http_message::MessageInterface;

use super::clock;
use crate::exception::{ResponseClass, TransferException, invalid_argument};
use crate::handler_stack::HandlerStack;
use crate::non_serializable_trait::serialize_exception;
use crate::php::{
    self, Invokable, as_request, as_response, error, from_thrown, get, is_callable, is_numeric,
    isset, to_float, to_thrown,
};
use crate::transfer_stats::TransferStats;

#[derive(Default)]
struct State {
    queue: VecDeque<Value>,
    last_request: Option<Value>,
    last_options: PhpArray,
}

/// `GuzzleHttp\Handler\MockHandler`: share it as an `Arc` and as a PHP
/// value (`Value::new_object`), as PHP code shares the object.
pub struct MockHandler {
    state: Mutex<State>,
    on_fulfilled: Option<Value>,
    on_rejected: Option<Value>,
}

impl MockHandler {
    /// `GuzzleHttp\Handler\MockHandler`.
    pub const CLASS: &'static str = "GuzzleHttp\\Handler\\MockHandler";

    /// `MockHandler::createWithMiddleware($queue, $onFulfilled,
    /// $onRejected)`: a `HandlerStack::create()` stack around a new mock.
    #[expect(
        clippy::disallowed_types,
        reason = "a PHP object is shared by every variable holding it"
    )]
    pub fn create_with_middleware(
        queue: Option<&[Value]>,
        on_fulfilled: Option<Value>,
        on_rejected: Option<Value>,
    ) -> Throws<Arc<HandlerStack>> {
        let mock = Self::new(queue, on_fulfilled, on_rejected)?;
        HandlerStack::create(Some(Value::Object(mock)))
    }

    /// `new MockHandler($queue, $onFulfilled, $onRejected)`.
    #[expect(
        clippy::disallowed_types,
        reason = "a PHP object is shared by every variable holding it"
    )]
    pub fn new(
        queue: Option<&[Value]>,
        on_fulfilled: Option<Value>,
        on_rejected: Option<Value>,
    ) -> Throws<Arc<Self>> {
        let mock = Self {
            state: Mutex::default(),
            on_fulfilled,
            on_rejected,
        };
        if let Some(queue) = queue {
            mock.append(queue)?;
        }
        Ok(Arc::new(mock))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        php::lock(&self.state)
    }

    /// `$mock($request, $options)`.
    pub fn invoke(&self, request: &Value, options: &PhpArray) -> Throws<PromiseRef> {
        let Some(typed_request) = as_request(request).cloned() else {
            return Err(error(
                "TypeError",
                "MockHandler::__invoke(): Argument #1 ($request) must be of type Psr\\Http\\Message\\RequestInterface",
            ));
        };
        let response = self.next_response(request, options)?;
        let on_headers = callable_option(options, "on_headers")?;
        let response = if is_callable(&response) {
            php::call(&response, &[request.clone(), Value::Array(options.clone())])?
        } else {
            response
        };
        let mut response = if is_throwable(&response) {
            rejection_for(response)
        } else {
            promise_for(response)
        };

        let on_headers_response = SharedResponse::default();
        if let Some(on_headers) = on_headers {
            let request = request.clone();
            let typed_request = typed_request.clone();
            let shared = SharedResponse::clone(&on_headers_response);
            let check = callback(move |value| {
                let Some(res) = as_response(&value) else {
                    return Ok(value);
                };
                let Err(e) = php::call(&on_headers, &[value.clone(), request.clone()]) else {
                    return Ok(value);
                };
                *php::lock(&shared) = value.clone();
                Err(TransferException::response(
                    ResponseClass::Response,
                    "An error was encountered during the on_headers event",
                    typed_request.clone(),
                    res.clone(),
                    Some(e),
                )
                .into_value())
            });
            response = response.then(Some(check), None);
        }

        let fulfilled = {
            let typed_request = typed_request.clone();
            let options = options.clone();
            let on_fulfilled = self.on_fulfilled.clone();
            callback(move |value| {
                invoke_stats(&typed_request, &options, as_response(&value), Value::Null)?;
                if let Some(f) = &on_fulfilled {
                    php::call(f, slice::from_ref(&value))?;
                }
                if let Some(res) = as_response(&value)
                    && let Some(sink) = get(&options, "sink")
                {
                    let contents = res.get_body().to_php_string().map_err(from_thrown)?;
                    write_sink(sink, &contents)?;
                }
                Ok(value)
            })
        };
        let rejected = {
            let options = options.clone();
            let on_rejected = self.on_rejected.clone();
            callback(move |reason| {
                let on_headers_response = php::lock(&on_headers_response).clone();
                invoke_stats(
                    &typed_request,
                    &options,
                    as_response(&on_headers_response),
                    reason.clone(),
                )?;
                if let Some(f) = &on_rejected {
                    php::call(f, slice::from_ref(&reason))?;
                }
                Ok(rejection_for(reason).to_value())
            })
        };
        Ok(response.then(Some(fulfilled), Some(rejected)))
    }

    /// Records the request and takes the next entry of the queue.
    fn next_response(&self, request: &Value, options: &PhpArray) -> Throws<Value> {
        if self.count() == 0 {
            return Err(error("OutOfBoundsException", "Mock queue is empty"));
        }
        if let Some(delay) = get(options, "delay")
            && is_numeric(delay)
        {
            #[expect(clippy::cast_possible_truncation, reason = "PHP's (int) cast")]
            clock::sleep((to_float(delay) * 1000.0) as i64);
        }
        callable_option(options, "on_stats")?;
        let mut state = self.state();
        state.last_request = Some(request.clone());
        state.last_options = options.clone();
        Ok(state.queue.pop_front().unwrap_or_default())
    }

    /// `append(...$values)`: queues responses, exceptions, promises and
    /// callables.
    pub fn append(&self, values: &[Value]) -> Throws<()> {
        for value in values {
            let valid = as_response(value).is_some()
                || is_throwable(value)
                || as_promise(value).is_some()
                || is_callable(value);
            if !valid {
                return Err(error(
                    "TypeError",
                    format!(
                        "Expected a Response, Promise, Throwable or callable. Found {}",
                        value.debug_type()
                    ),
                ));
            }
            self.state().queue.push_back(value.clone());
        }
        Ok(())
    }

    /// `getLastRequest()`.
    pub fn get_last_request(&self) -> Option<Value> {
        self.state().last_request.clone()
    }

    /// `getLastOptions()`.
    pub fn get_last_options(&self) -> PhpArray {
        self.state().last_options.clone()
    }

    /// `count()`.
    pub fn count(&self) -> usize {
        self.state().queue.len()
    }

    /// `reset()`.
    pub fn reset(&self) {
        self.state().queue.clear();
    }
}

/// The response `on_headers` threw for, which the closures share by
/// reference.
#[expect(
    clippy::disallowed_types,
    reason = "the closures share `$onHeadersResponse` by reference"
)]
type SharedResponse = Arc<Mutex<Value>>;

/// The option when it is set; it must be a callable.
fn callable_option(options: &PhpArray, name: &str) -> Throws<Option<Value>> {
    let value = get(options, name).filter(|value| !matches!(value, Value::Null));
    if value.is_some_and(|value| !is_callable(value)) {
        let message = format!("{name} must be callable");
        return Err(invalid_argument(message, 0, None));
    }
    Ok(value.cloned())
}

/// Writes the body to the `sink` option: a resource, a file name or a
/// stream.
fn write_sink(sink: &Value, contents: &PhpString) -> Throws<()> {
    if let Value::Resource(resource) = sink {
        stream::fwrite(resource, contents.as_bytes()).map_err(php::from_thrown)?;
    } else if let Value::String(filename) = sink {
        if let Some(path) = path::to_path(filename.as_bytes()) {
            // file_put_contents() warns and returns false on failure.
            let _ = fs::write(path, contents.as_bytes());
        }
    } else if let Some(stream) = stream_from_value(sink) {
        stream
            .write(contents.as_bytes())
            .map_err(php::from_thrown)?;
    }
    Ok(())
}

/// Calls the `on_stats` option with the transfer's statistics.
fn invoke_stats(
    request: &Request,
    options: &PhpArray,
    response: Option<&Response>,
    reason: Value,
) -> Throws<()> {
    if !isset(options, "on_stats") {
        return Ok(());
    }
    let transfer_time = get(options, "transfer_time")
        .filter(|v| !matches!(v, Value::Null))
        .cloned()
        .unwrap_or(Value::Float(0.0));
    if !is_numeric(&transfer_time) {
        return Err(invalid_argument(
            "transfer_time must be a number of seconds",
            0,
            None,
        ));
    }
    let stats = TransferStats::new(
        request.clone(),
        response.cloned(),
        Some(to_float(&transfer_time)),
        reason,
        PhpArray::new(),
    );
    let on_stats = get(options, "on_stats").cloned().unwrap_or_default();
    php::call(&on_stats, &[stats.into_value()])?;
    Ok(())
}

impl Invokable for MockHandler {
    fn invoke(&self, arguments: &[Value]) -> Throws<Value> {
        let (request, options) = php::request_and_options(arguments)?;
        Self::invoke(self, &request, &options).map(|p| p.to_value())
    }
}

impl PhpObject for MockHandler {
    fn class(&self) -> &str {
        Self::CLASS
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn serialize_exception(&self) -> Option<Thrown> {
        Some(serialize_exception(self.class()))
    }

    fn instance_of(&self, class: &str) -> bool {
        class.trim_start_matches('\\') == "Countable"
    }

    fn methods(&self) -> Vec<String> {
        [
            "__invoke",
            "append",
            "getLastRequest",
            "getLastOptions",
            "count",
            "reset",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect()
    }

    fn call_method(&self, name: &str, arguments: &[Value]) -> Option<Result<Value, Thrown>> {
        name.eq_ignore_ascii_case("__invoke")
            .then(|| Invokable::invoke(self, arguments).map_err(|e| to_thrown(&e)))
    }

    fn php_count(&self) -> Option<Result<i64, Thrown>> {
        Some(Ok(i64::try_from(self.count()).unwrap_or(i64::MAX)))
    }
}

impl fmt::Debug for MockHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MockHandler").finish_non_exhaustive()
    }
}
