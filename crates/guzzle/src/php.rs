//! The PHP values upstream passes around: callables, requests and
//! responses as objects, options arrays and SPL exceptions.
//!
//! Upstream's handlers, middleware and callbacks are PHP callables, its
//! promises are fulfilled with response objects and its options are an
//! array. guzzle-psr7 keeps requests and responses as Rust values, and
//! php-value's `Closure` cannot throw, so this module gives the glue.
//!
//! This module is temporary. What is public is only what a caller needs to
//! write a handler, a middleware or a callback and to read its result:
//!
//! - [`callable`] and [`call`], and [`to_thrown`] and [`from_thrown`] for
//!   exceptions, move to compatibility-tools;
//! - [`request_value`], [`response_value`] and [`uri_value`], with
//!   [`as_request`], [`as_response`] and [`as_uri`], move to guzzle-psr7.
//!
//! Upstream: none

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use guzzle_promises::exception::{Exception, Throws};
use guzzle_promises::{PromiseRef, as_promise};
use guzzle_psr7::utils::stream_to_value;
use guzzle_psr7::{Request, Response, uri};
use php_value::object::Closure;
use php_value::{Key, Object, PhpArray, PhpObject, PhpString, Thrown, Value, numeric};
use psr_http_message::{MessageInterface, ResponseInterface, Uri as PsrUri};

use crate::auth_middleware::AuthMiddleware;
use crate::exception::ancestors;
use crate::handler::{CurlHandler, CurlMultiHandler, MockHandler};
use crate::handler_stack::HandlerStack;
use crate::prepare_body_middleware::PrepareBodyMiddleware;
use crate::redirect_middleware::RedirectMiddleware;
use crate::retry_middleware::RetryMiddleware;

/// The function a [`Callable`] runs.
pub(crate) type CallableFn = dyn Fn(&[Value]) -> Throws<Value> + Send + Sync;

/// A PHP `\Closure` whose body can throw an exception object.
#[expect(
    clippy::disallowed_types,
    reason = "a PHP closure is an object: copies of the value share the instance"
)]
#[derive(Clone)]
pub(crate) struct Callable(Arc<CallableFn>);

impl Callable {
    /// A closure running `f`.
    #[expect(
        clippy::disallowed_types,
        reason = "a PHP closure is an object: copies of the value share the instance"
    )]
    pub fn new(f: impl Fn(&[Value]) -> Throws<Value> + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }

    /// `$closure(...$arguments)`.
    pub fn call(&self, arguments: &[Value]) -> Throws<Value> {
        (self.0)(arguments)
    }
}

impl fmt::Debug for Callable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Closure")
    }
}

impl PhpObject for Callable {
    fn class(&self) -> &str {
        Closure::CLASS
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn methods(&self) -> Vec<String> {
        vec!["__invoke".to_owned()]
    }

    fn call_method(&self, name: &str, arguments: &[Value]) -> Option<Result<Value, Thrown>> {
        name.eq_ignore_ascii_case("__invoke")
            .then(|| self.call(arguments).map_err(|e| to_thrown(&e)))
    }
}

/// A closure as a PHP value.
pub fn callable(f: impl Fn(&[Value]) -> Throws<Value> + Send + Sync + 'static) -> Value {
    Value::new_object(Callable::new(f))
}

/// `is_callable($value)`: a closure or an object with `__invoke()`.
///
/// Strings naming a function or a static method (`'Class::method'`) and
/// `[$object, 'method']` arrays are not callable here: php-value has no
/// table of functions yet.
pub(crate) fn is_callable(value: &Value) -> bool {
    match value {
        Value::Object(o) => {
            o.downcast_ref::<Callable>().is_some()
                || o.downcast_ref::<Closure>().is_some()
                || o.methods()
                    .iter()
                    .any(|m| m.eq_ignore_ascii_case("__invoke"))
        }
        _ => false,
    }
}

/// `$callable(...$arguments)`. A value that is not callable throws the
/// `\Error` PHP throws.
pub fn call(callable: &Value, arguments: &[Value]) -> Throws<Value> {
    if let Value::Object(o) = callable {
        if let Some(i) = as_invokable(o) {
            return i.invoke(arguments);
        }
        if let Some(c) = o.downcast_ref::<Callable>() {
            return c.call(arguments);
        }
        if let Some(c) = o.downcast_ref::<Closure>() {
            return Ok(c.call(arguments));
        }
        if let Some(result) = o.call_method("__invoke", arguments) {
            return result.map_err(from_thrown);
        }
    }
    Err(error("Error", "Value not callable"))
}

/// An object of this crate that PHP code calls (`__invoke()`): the call
/// keeps the exception object it throws.
pub(crate) trait Invokable: PhpObject {
    /// `$object(...$arguments)`.
    fn invoke(&self, arguments: &[Value]) -> Throws<Value>;
}

/// The [`Invokable`] of this crate an object is.
fn as_invokable(object: &Object) -> Option<&dyn Invokable> {
    macro_rules! invokable {
        ($($t:ty),* $(,)?) => {
            $(
                if let Some(i) = object.downcast_ref::<$t>() {
                    return Some(i);
                }
            )*
        };
    }
    invokable!(
        CurlHandler,
        CurlMultiHandler,
        MockHandler,
        HandlerStack,
        PrepareBodyMiddleware,
        RetryMiddleware,
        RedirectMiddleware,
        AuthMiddleware,
    );
    None
}

/// The `RequestInterface $request, array $options` arguments of a
/// handler.
pub(crate) fn request_and_options(arguments: &[Value]) -> Throws<(Value, PhpArray)> {
    let request = arguments.first().cloned().unwrap_or_default();
    if as_request(&request).is_none() {
        return Err(error(
            "TypeError",
            format!(
                "Argument #1 ($request) must be of type Psr\\Http\\Message\\RequestInterface, {} given",
                request.debug_type()
            ),
        ));
    }
    match arguments.get(1) {
        Some(Value::Array(options)) => Ok((request, options.clone())),
        None => Ok((request, PhpArray::new())),
        Some(other) => Err(error(
            "TypeError",
            format!(
                "Argument #2 ($options) must be of type array, {} given",
                other.debug_type()
            ),
        )),
    }
}

/// `$handler($request, $options)`: the promise it returns.
pub(crate) fn handle(handler: &Value, request: &Value, options: &PhpArray) -> Throws<PromiseRef> {
    let result = call(handler, &[request.clone(), Value::Array(options.clone())])?;
    as_promise(&result).ok_or_else(|| {
        error(
            "Error",
            format!(
                "Call to a member function then() on {}",
                result.debug_type()
            ),
        )
    })
}

/// Locks the state of a PHP object. A panic while it was held (a failed
/// test assertion) leaves the state as PHP would after an exception.
#[expect(
    clippy::disallowed_methods,
    reason = "the state of a PHP object stays usable after an exception, as in PHP"
)]
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An exception object as a [`Thrown`], for the methods of PHP objects.
pub fn to_thrown(exception: &Value) -> Thrown {
    match exception {
        Value::Object(o) => {
            let message = o
                .call_method("getMessage", &[])
                .and_then(Result::ok)
                .and_then(|m| m.to_php_string())
                .unwrap_or_default();
            let code = match o.call_method("getCode", &[]) {
                Some(Ok(Value::Int(code))) => code,
                _ => 0,
            };
            let mut thrown = Thrown::new(o.class(), message, code);
            if let Some(Ok(previous @ Value::Object(_))) = o.call_method("getPrevious", &[]) {
                thrown.previous = Some(Box::new(to_thrown(&previous)));
            }
            thrown
        }
        _ => Thrown::new("Exception", "", 0),
    }
}

/// `new $class($message)` for a PHP built-in exception or error class.
pub(crate) fn error(class: &str, message: impl Into<PhpString>) -> Value {
    Exception::new(class, message).into_value()
}

/// A [`Thrown`] of guzzle-psr7 as an exception object, with the parents
/// of its class.
pub fn from_thrown(thrown: Thrown) -> Value {
    let parents = ancestors(&thrown.class);
    let mut exception = Exception::new(&thrown.class, thrown.message).with_code(thrown.code);
    if !parents.is_empty() {
        exception = exception.with_parents(&parents);
    }
    if let Some(previous) = thrown.previous {
        exception = exception.with_previous(from_thrown(*previous));
    }
    exception.into_value()
}

/// `GuzzleHttp\Psr7\Request` as a PHP object.
#[derive(Clone)]
pub(crate) struct RequestObject(pub Request);

impl fmt::Debug for RequestObject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Request")
    }
}

impl PhpObject for RequestObject {
    fn class(&self) -> &str {
        Request::CLASS
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn instance_of(&self, class: &str) -> bool {
        matches!(
            class.trim_start_matches('\\'),
            "GuzzleHttp\\Psr7\\Request"
                | "Psr\\Http\\Message\\RequestInterface"
                | "Psr\\Http\\Message\\MessageInterface"
        )
    }

    fn call_method(&self, name: &str, arguments: &[Value]) -> Option<Result<Value, Thrown>> {
        message_method(&self.0, name, arguments)
    }
}

/// `GuzzleHttp\Psr7\Response` as a PHP object.
#[derive(Clone)]
pub(crate) struct ResponseObject(pub Response);

impl fmt::Debug for ResponseObject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Response")
    }
}

impl PhpObject for ResponseObject {
    fn class(&self) -> &str {
        Response::CLASS
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn instance_of(&self, class: &str) -> bool {
        matches!(
            class.trim_start_matches('\\'),
            "GuzzleHttp\\Psr7\\Response"
                | "Psr\\Http\\Message\\ResponseInterface"
                | "Psr\\Http\\Message\\MessageInterface"
        )
    }

    fn call_method(&self, name: &str, arguments: &[Value]) -> Option<Result<Value, Thrown>> {
        if name.eq_ignore_ascii_case("getStatusCode") {
            return Some(Ok(Value::Int(self.0.get_status_code())));
        }
        if name.eq_ignore_ascii_case("getReasonPhrase") {
            return Some(Ok(Value::String(self.0.get_reason_phrase())));
        }
        message_method(&self.0, name, arguments)
    }
}

/// The getters of `MessageInterface` that PHP code calls on a message.
fn message_method(
    message: &dyn MessageInterface,
    name: &str,
    arguments: &[Value],
) -> Option<Result<Value, Thrown>> {
    let header = || {
        arguments
            .first()
            .and_then(Value::to_php_string)
            .unwrap_or_default()
    };
    match name.to_ascii_lowercase().as_str() {
        "getheaderline" => Some(Ok(Value::String(
            message.get_header_line(header().as_bytes()),
        ))),
        "hasheader" => Some(Ok(Value::Bool(message.has_header(header().as_bytes())))),
        "getprotocolversion" => Some(Ok(Value::String(message.get_protocol_version()))),
        "getbody" => Some(Ok(stream_to_value(message.get_body()))),
        _ => None,
    }
}

/// A request as a PHP object.
pub fn request_value(request: Request) -> Value {
    Value::new_object(RequestObject(request))
}

/// A response as a PHP object.
pub fn response_value(response: Response) -> Value {
    Value::new_object(ResponseObject(response))
}

/// The integer of a value that is one.
pub const fn as_int(value: &Value) -> Option<i64> {
    match value {
        Value::Int(value) => Some(*value),
        _ => None,
    }
}

/// The request a PHP value holds (`$value instanceof RequestInterface`).
pub fn as_request(value: &Value) -> Option<&Request> {
    match value {
        Value::Object(o) => o.downcast_ref::<RequestObject>().map(|r| &r.0),
        _ => None,
    }
}

/// The response a PHP value holds (`$value instanceof ResponseInterface`).
pub fn as_response(value: &Value) -> Option<&Response> {
    match value {
        Value::Object(o) => o.downcast_ref::<ResponseObject>().map(|r| &r.0),
        _ => None,
    }
}

/// `$options[$key]`.
pub(crate) fn get<'a>(options: &'a PhpArray, key: &str) -> Option<&'a Value> {
    options.get(&Key::from(key))
}

/// `isset($options[$key])`: set and not null.
pub(crate) fn isset(options: &PhpArray, key: &str) -> bool {
    get(options, key).is_some_and(|v| !matches!(v, Value::Null))
}

/// `empty($options[$key])`.
pub(crate) fn empty(options: &PhpArray, key: &str) -> bool {
    !get(options, key).is_some_and(Value::is_truthy)
}

/// `is_numeric($value)`.
pub(crate) fn is_numeric(value: &Value) -> bool {
    match value {
        Value::Int(_) | Value::Float(_) => true,
        Value::String(s) => numeric::is_numeric(s.as_bytes()),
        _ => false,
    }
}

/// `(float) $value` of a numeric value.
pub(crate) fn to_float(value: &Value) -> f64 {
    match value {
        #[expect(clippy::cast_precision_loss, reason = "PHP's (float) cast")]
        Value::Int(i) => *i as f64,
        Value::Float(f) => *f,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::String(s) => numeric::string_to_float(s.as_bytes()),
        _ => 0.0,
    }
}

/// A `UriInterface` as a PHP object (guzzle-psr7's `Uri` class for its
/// URIs).
#[derive(Clone)]
pub(crate) struct UriObject(pub PsrUri);

impl fmt::Debug for UriObject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Uri")
    }
}

impl PhpObject for UriObject {
    fn class(&self) -> &str {
        uri::class_of(&self.0).unwrap_or("Psr\\Http\\Message\\UriInterface")
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn instance_of(&self, class: &str) -> bool {
        let class = class.trim_start_matches('\\');
        class == "Psr\\Http\\Message\\UriInterface" || class == self.class()
    }

    fn to_php_string(&self) -> Option<PhpString> {
        Some(self.0.to_php_string())
    }
}

/// A URI as a PHP object.
pub fn uri_value(uri: PsrUri) -> Value {
    Value::new_object(UriObject(uri))
}

/// The URI a PHP value holds (`$value instanceof UriInterface`).
pub fn as_uri(value: &Value) -> Option<&PsrUri> {
    match value {
        Value::Object(o) => o.downcast_ref::<UriObject>().map(|u| &u.0),
        _ => None,
    }
}
