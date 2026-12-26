//! Port of RetryMiddleware.php: retries a request while a decider says
//! so, with a delay between the tries.
//!
//! Upstream: guzzlehttp/guzzle src/RetryMiddleware.php

use std::fmt;

use guzzle_promises::create::rejection_for;
use guzzle_promises::exception::Throws;
use guzzle_promises::{PromiseRef, callback};
use php2rs_compatibility_tools::value::{PhpArray, PhpObject, Thrown, Value};

use crate::non_serializable_trait::serialize_exception;
use crate::php::{self, Invokable, as_response, callable, error, get, to_thrown};

/// `GuzzleHttp\RetryMiddleware`.
///
/// The decider is `fn(int $retries, RequestInterface $request,
/// ?ResponseInterface $response, $reason): bool` and the delay `fn(int $retries, ?ResponseInterface $response,
/// RequestInterface $request): int` (milliseconds).
#[derive(Clone)]
pub struct RetryMiddleware {
    next_handler: Value,
    decider: Value,
    delay: Value,
}

impl RetryMiddleware {
    /// `GuzzleHttp\RetryMiddleware`.
    pub const CLASS: &'static str = "GuzzleHttp\\RetryMiddleware";

    /// `new RetryMiddleware($decider, $nextHandler, $delay)`: the delay
    /// defaults to [`exponential_delay`], upstream's closure.
    pub fn new(decider: Value, next_handler: Value, delay: Option<Value>) -> Self {
        let delay = delay.filter(Value::is_truthy).unwrap_or_else(|| {
            callable(|arguments| {
                let retries = match arguments.first() {
                    Some(Value::Int(i)) => *i,
                    _ => 0,
                };
                Ok(Value::Int(exponential_delay(retries)))
            })
        });
        Self {
            next_handler,
            decider,
            delay,
        }
    }

    /// `$middleware($request, $options)`.
    pub fn invoke(&self, request: &Value, options: &PhpArray) -> Throws<PromiseRef> {
        let mut options = options.clone();
        match get(&options, "retries") {
            None | Some(Value::Null) => options.insert("retries", Value::Int(0)),
            Some(Value::Int(_)) => {}
            Some(_) => {
                return Err(error(
                    "InvalidArgumentException",
                    "retries must be an integer",
                ));
            }
        }
        let promise = php::handle(&self.next_handler, request, &options)?;
        let retries = get(&options, "retries").cloned().unwrap_or_default();
        let on_fulfilled = {
            let this = self.clone();
            let (request, options, retries) = (request.clone(), options.clone(), retries.clone());
            callback(move |value| {
                let retry = php::call(
                    &this.decider,
                    &[retries.clone(), request.clone(), value.clone(), Value::Null],
                )?;
                if !retry.is_truthy() {
                    return Ok(value);
                }
                Ok(this
                    .do_retry(&request, options.clone(), Some(&value))?
                    .to_value())
            })
        };
        let on_rejected = {
            let this = self.clone();
            let request = request.clone();
            callback(move |reason| {
                let retry = php::call(
                    &this.decider,
                    &[
                        retries.clone(),
                        request.clone(),
                        Value::Null,
                        reason.clone(),
                    ],
                )?;
                if !retry.is_truthy() {
                    return Ok(rejection_for(reason).to_value());
                }
                Ok(this.do_retry(&request, options.clone(), None)?.to_value())
            })
        };
        Ok(promise.then(Some(on_fulfilled), Some(on_rejected)))
    }

    fn do_retry(
        &self,
        request: &Value,
        mut options: PhpArray,
        response: Option<&Value>,
    ) -> Throws<PromiseRef> {
        let retries = match get(&options, "retries") {
            Some(Value::Int(i)) => i + 1,
            _ => 1,
        };
        options.insert("retries", Value::Int(retries));
        // A `?ResponseInterface $response` parameter: anything else is a
        // TypeError in PHP.
        let response = response
            .filter(|r| as_response(r).is_some())
            .cloned()
            .unwrap_or_default();
        let delay = php::call(
            &self.delay,
            &[Value::Int(retries), response, request.clone()],
        )?;
        options.insert("delay", delay);
        self.invoke(request, &options)
    }
}

/// The default delay in milliseconds: `(int) ((2 ** ($retries - 1)) *
/// 1000)`.
pub fn exponential_delay(retries: i64) -> i64 {
    let exponent = f64::from(i32::try_from(retries - 1).unwrap_or(i32::MAX));
    #[expect(clippy::cast_possible_truncation, reason = "PHP's (int) cast")]
    let delay = (exponent.exp2() * 1000.0) as i64;
    delay
}

impl Invokable for RetryMiddleware {
    fn invoke(&self, arguments: &[Value]) -> Throws<Value> {
        let (request, options) = php::request_and_options(arguments)?;
        Self::invoke(self, &request, &options).map(|p| p.to_value())
    }
}

impl PhpObject for RetryMiddleware {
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

impl fmt::Debug for RetryMiddleware {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RetryMiddleware").finish_non_exhaustive()
    }
}
