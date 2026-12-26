//! Port of HandlerStack.php: a handler with a stack of middleware around
//! it.
//!
//! The handler and the middleware are PHP callables ([`Value`]s): a
//! middleware takes the next handler and returns a handler.
//!
//! Upstream: guzzlehttp/guzzle src/HandlerStack.php

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

use guzzle_promises::exception::Throws;
use guzzle_psr7::diagnostic_value;
use php2rs_compatibility_tools::value::{PhpArray, PhpObject, Thrown, Value, value};

use crate::non_serializable_trait::serialize_exception;
use crate::php::{self, Invokable, error, is_callable, to_thrown};
use crate::{middleware, utils};

/// One middleware with its name (`null` for an unnamed `unshift()`).
type Entry = (Value, Option<String>);

#[derive(Default)]
struct State {
    handler: Option<Value>,
    stack: Vec<Entry>,
    cached: Option<Value>,
}

/// `GuzzleHttp\HandlerStack`: share it as an `Arc` and as a PHP value
/// (`Value::Object`), as PHP code shares the object.
#[derive(Default)]
pub struct HandlerStack {
    state: Mutex<State>,
}

impl HandlerStack {
    /// `GuzzleHttp\HandlerStack`.
    pub const CLASS: &'static str = "GuzzleHttp\\HandlerStack";

    /// `HandlerStack::create($handler)`: the stack with Guzzle's default
    /// middleware, around `handler` or `Utils::chooseHandler()`.
    #[expect(
        clippy::disallowed_types,
        reason = "a PHP object is shared by every variable holding it"
    )]
    pub fn create(handler: Option<Value>) -> Throws<Arc<Self>> {
        let handler = match handler.filter(Value::is_truthy) {
            Some(handler) => handler,
            None => utils::choose_handler(&PhpArray::new())?,
        };
        let stack = Self::new(Some(handler));
        stack.push(middleware::http_errors(None), "http_errors");
        stack.push(middleware::redirect(), "allow_redirects");
        stack.push(middleware::auth(true), "auth");
        stack.push(middleware::cookies(), "cookies");
        stack.push(middleware::prepare_body(), "prepare_body");
        Ok(stack)
    }

    /// `new HandlerStack($handler)`.
    #[expect(
        clippy::disallowed_types,
        reason = "a PHP object is shared by every variable holding it"
    )]
    pub fn new(handler: Option<Value>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                handler,
                ..State::default()
            }),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        php::lock(&self.state)
    }

    /// `$stack($request, $options)`: what the resolved handler returns.
    pub fn invoke(&self, request: &Value, options: &PhpArray) -> Throws<Value> {
        let handler = self.resolve()?;
        php::call(&handler, &[request.clone(), Value::Array(options.clone())])
    }

    /// `setHandler($handler)`.
    pub fn set_handler(&self, handler: Value) {
        let mut state = self.state();
        state.handler = Some(handler);
        state.cached = None;
    }

    /// Sets the handler to any value, as
    /// `(new \ReflectionProperty($stack, 'handler'))->setValue()` does.
    pub fn set_handler_unchecked(&self, handler: Value) {
        self.set_handler(handler);
    }

    /// Sets the stack to any entries, as
    /// `(new \ReflectionProperty($stack, 'stack'))->setValue()` does.
    pub fn set_stack_unchecked(&self, stack: Vec<(Value, Option<String>)>) {
        let mut state = self.state();
        state.stack = stack;
        state.cached = None;
    }

    /// `hasHandler()`.
    pub fn has_handler(&self) -> bool {
        self.state().handler.is_some()
    }

    /// `unshift($middleware, $name)`.
    pub fn unshift(&self, middleware: Value, name: Option<&str>) {
        let mut state = self.state();
        state.stack.insert(0, (middleware, name.map(str::to_owned)));
        state.cached = None;
    }

    /// `push($middleware, $name)`.
    pub fn push(&self, middleware: Value, name: &str) {
        let mut state = self.state();
        state.stack.push((middleware, Some(name.to_owned())));
        state.cached = None;
    }

    /// `before($findName, $middleware, $withName)`.
    pub fn before(&self, find_name: &str, middleware: Value, with_name: &str) -> Throws<()> {
        self.splice(find_name, with_name, middleware, true)
    }

    /// `after($findName, $middleware, $withName)`.
    pub fn after(&self, find_name: &str, middleware: Value, with_name: &str) -> Throws<()> {
        self.splice(find_name, with_name, middleware, false)
    }

    /// `remove($remove)`: by name (a string) or by instance (a callable).
    pub fn remove(&self, remove: &Value) -> Throws<()> {
        let is_string = matches!(remove, Value::String(_));
        if !is_string && !is_callable(remove) {
            return Err(error(
                "TypeError",
                "GuzzleHttp\\HandlerStack::remove(): Argument #1 ($remove) must be of type callable|string",
            ));
        }
        let mut state = self.state();
        state.cached = None;
        if let Value::String(name) = remove {
            let count = state.stack.len();
            state
                .stack
                .retain(|(_, n)| n.as_deref().map(str::as_bytes) != Some(name.as_bytes()));
            if count != state.stack.len() || !is_callable(remove) {
                return Ok(());
            }
        }
        state.stack.retain(|(m, _)| !identical(m, remove));
        drop(state);
        Ok(())
    }

    /// `resolve()`: the handler wrapped in every middleware, the first
    /// pushed outermost.
    pub fn resolve(&self) -> Throws<Value> {
        let (handler, stack) = {
            let state = self.state();
            if let Some(cached) = &state.cached {
                return Ok(cached.clone());
            }
            (state.handler.clone(), state.stack.clone())
        };
        let Some(mut prev) = handler else {
            return Err(error("LogicException", "No handler has been specified"));
        };
        if !is_callable(&prev) {
            return Err(error("LogicException", "Handler must be callable"));
        }
        for (middleware, _) in stack.iter().rev() {
            if !is_callable(middleware) {
                return Err(error("LogicException", "Middleware must be callable"));
            }
            prev = php::call(middleware, &[prev])?;
            if !is_callable(&prev) {
                return Err(error("LogicException", "Middleware must return a callable"));
            }
        }
        self.state().cached = Some(prev.clone());
        Ok(prev)
    }

    fn find_by_name(stack: &[Entry], name: &str) -> Throws<usize> {
        stack
            .iter()
            .position(|(_, n)| n.as_deref() == Some(name))
            .ok_or_else(|| {
                error(
                    "InvalidArgumentException",
                    format!(
                        "Middleware not found: {}",
                        diagnostic_value::escape(name.as_bytes())
                    ),
                )
            })
    }

    fn splice(
        &self,
        find_name: &str,
        with_name: &str,
        middleware: Value,
        before: bool,
    ) -> Throws<()> {
        let mut state = self.state();
        state.cached = None;
        let index = Self::find_by_name(&state.stack, find_name)?;
        let tuple = (middleware, Some(with_name.to_owned()));
        if before {
            state.stack.insert(index, tuple);
        } else {
            state.stack.insert(index + 1, tuple);
        }
        drop(state);
        Ok(())
    }
}

/// `$a === $b` for two callables.
fn identical(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => value::same_object(a, b),
        _ => a.identical(b),
    }
}

impl Invokable for HandlerStack {
    fn invoke(&self, arguments: &[Value]) -> Throws<Value> {
        let (request, options) = php::request_and_options(arguments)?;
        Self::invoke(self, &request, &options)
    }
}

impl PhpObject for HandlerStack {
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
        vec!["__invoke".to_owned()]
    }

    fn call_method(&self, name: &str, arguments: &[Value]) -> Option<Result<Value, Thrown>> {
        name.eq_ignore_ascii_case("__invoke")
            .then(|| Invokable::invoke(self, arguments).map_err(|e| to_thrown(&e)))
    }
}

impl fmt::Debug for HandlerStack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HandlerStack").finish_non_exhaustive()
    }
}
