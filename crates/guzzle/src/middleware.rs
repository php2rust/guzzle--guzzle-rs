//! Port of Middleware.php: the middleware Guzzle provides.
//!
//! Each function returns a middleware: a PHP callable that takes the next
//! handler and returns a handler.
//!
//! Upstream: guzzlehttp/guzzle src/Middleware.php

use std::sync::{Arc, Mutex};

use guzzle_promises::callback;
use guzzle_promises::create::{exception_for, rejection_for};
use guzzle_promises::exception::Throws;
use php2rs_compatibility_tools::value::{PhpArray, Value};
use psr_http_message::ResponseInterface;
use psr_log::{Context, LogLevel, LoggerInterface};

use crate::auth_middleware::AuthMiddleware;
use crate::body_summarizer::BodySummarizerInterface;
use crate::cookie::as_cookie_jar;
use crate::exception::{RESPONSE_EXCEPTION, TransferException, as_transfer_exception, instance_of};
use crate::message_formatter::MessageFormatterInterface;
use crate::php::{
    self, as_request, as_response, callable, empty, error, get, request_and_options, request_value,
};
use crate::prepare_body_middleware::PrepareBodyMiddleware;
use crate::redirect_middleware::RedirectMiddleware;
use crate::retry_middleware::RetryMiddleware;

/// A middleware that wraps the handler in a handler: `fn(callable
/// $handler): callable`, with the request and options of each call.
fn wrap(
    f: impl Fn(&Value, Value, PhpArray) -> Throws<Value> + Send + Sync + Clone + 'static,
) -> Value {
    callable(move |arguments| {
        let handler = arguments.first().cloned().unwrap_or_default();
        let f = f.clone();
        Ok(callable(move |arguments| {
            let (request, options) = request_and_options(arguments)?;
            f(&handler, request, options)
        }))
    })
}

/// `Middleware::auth($reuseChallenges)`: adds the `auth` option's
/// credentials ([`AuthMiddleware`]).
pub fn auth(reuse_challenges: bool) -> Value {
    callable(move |arguments| {
        let handler = arguments.first().cloned().unwrap_or_default();
        Ok(Value::new_object(AuthMiddleware::new(
            handler,
            None,
            reuse_challenges,
        )))
    })
}

/// `Middleware::cookies()`: adds the cookies of the `cookies` option's
/// jar to requests and stores the cookies of responses in it.
pub fn cookies() -> Value {
    wrap(|handler, request, options| {
        if empty(&options, "cookies") {
            return Ok(php::handle(handler, &request, &options)?.to_value());
        }
        let jar_value = get(&options, "cookies").cloned().unwrap_or_default();
        let Some(jar) = as_cookie_jar(&jar_value) else {
            return Err(error(
                "InvalidArgumentException",
                "cookies must be an instance of GuzzleHttp\\Cookie\\CookieJarInterface",
            ));
        };
        let typed = typed_request(&request)?;
        let typed = jar.with_cookie_header(&typed)?;
        let request = request_value(typed.clone());
        let promise = php::handle(handler, &request, &options)?;
        Ok(promise
            .then(
                Some(callback(move |response| {
                    let Some(jar) = as_cookie_jar(&jar_value) else {
                        return Ok(response);
                    };
                    let Some(res) = as_response(&response) else {
                        return Err(response_type_error(&response));
                    };
                    jar.extract_cookies(&typed, res)?;
                    Ok(response)
                })),
                None,
            )
            .to_value())
    })
}

/// The request of a handler call, which [`request_and_options`] checked.
fn typed_request(request: &Value) -> Throws<guzzle_psr7::Request> {
    as_request(request).cloned().ok_or_else(|| {
        error(
            "TypeError",
            "Argument #1 ($request) must be of type Psr\\Http\\Message\\RequestInterface",
        )
    })
}

/// The `TypeError` of a callback typed `ResponseInterface $response`.
fn response_type_error(value: &Value) -> Value {
    error(
        "TypeError",
        format!(
            "{{closure}}(): Argument #1 ($response) must be of type Psr\\Http\\Message\\ResponseInterface, {} given",
            value.debug_type()
        ),
    )
}

/// The summarizer `httpErrors()` uses.
#[expect(
    clippy::disallowed_types,
    reason = "the middleware and every handler it creates share the summarizer"
)]
pub type SharedSummarizer = Arc<dyn BodySummarizerInterface>;

/// `Middleware::httpErrors($bodySummarizer)`: rejects responses of 400 and
/// more with `RequestException::create()` when the `http_errors` option
/// is set.
pub fn http_errors(body_summarizer: Option<SharedSummarizer>) -> Value {
    wrap(move |handler, request, options| {
        let promise = php::handle(handler, &request, &options)?;
        if empty(&options, "http_errors") {
            return Ok(promise.to_value());
        }
        let summarizer = body_summarizer.clone();
        Ok(promise
            .then(
                Some(callback(move |response| {
                    let Some(res) = as_response(&response) else {
                        return Err(response_type_error(&response));
                    };
                    if res.get_status_code() < 400 {
                        return Ok(response);
                    }
                    let request = typed_request(&request)?;
                    Err(TransferException::create(
                        &request,
                        Some(res),
                        None,
                        summarizer.as_deref(),
                    )?
                    .into_value())
                })),
                None,
            )
            .to_value())
    })
}

/// The history container of `Middleware::history()`: the array PHP code
/// passes by reference.
#[expect(
    clippy::disallowed_types,
    reason = "the container is shared with the code that reads it, as a PHP reference"
)]
pub type Container = Arc<Mutex<PhpArray>>;

/// `Middleware::history($container)`: appends `['request', 'response',
/// 'error', 'options']` to the container for each transfer.
pub fn history(container: Container) -> Value {
    wrap(move |handler, request, options| {
        let promise = php::handle(handler, &request, &options)?;
        let fulfilled = {
            let (container, request, options) = (
                Container::clone(&container),
                request.clone(),
                options.clone(),
            );
            callback(move |value| {
                if as_response(&value).is_none() {
                    return Err(response_type_error(&value));
                }
                push_history(&container, &request, value.clone(), Value::Null, &options);
                Ok(value)
            })
        };
        let rejected = {
            let container = Container::clone(&container);
            callback(move |reason| {
                push_history(&container, &request, Value::Null, reason.clone(), &options);
                Ok(rejection_for(reason).to_value())
            })
        };
        Ok(promise.then(Some(fulfilled), Some(rejected)).to_value())
    })
}

fn push_history(
    container: &Container,
    request: &Value,
    response: Value,
    error: Value,
    options: &PhpArray,
) {
    let mut entry = PhpArray::new();
    entry.insert("request", request.clone());
    entry.insert("response", response);
    entry.insert("error", error);
    entry.insert("options", Value::Array(options.clone()));
    let _ = php::lock(container).push(Value::Array(entry));
}

/// `Middleware::tap($before, $after)`: calls `before($request, $options)`
/// before the handler and `after($request, $options, $promise)` after.
pub fn tap(before: Option<Value>, after: Option<Value>) -> Value {
    wrap(move |handler, request, options| {
        let options_value = Value::Array(options);
        if let Some(before) = &before {
            php::call(before, &[request.clone(), options_value.clone()])?;
        }
        let response = php::call(handler, &[request.clone(), options_value.clone()])?;
        if let Some(after) = &after {
            php::call(after, &[request, options_value, response.clone()])?;
        }
        Ok(response)
    })
}

/// `Middleware::redirect()`: follows redirects ([`RedirectMiddleware`]).
pub fn redirect() -> Value {
    callable(|arguments| {
        let handler = arguments.first().cloned().unwrap_or_default();
        Ok(Value::new_object(RedirectMiddleware::new(handler)))
    })
}

/// `Middleware::retry($decider, $delay)`: retries while the decider says
/// so ([`RetryMiddleware`]).
pub fn retry(decider: Value, delay: Option<Value>) -> Value {
    callable(move |arguments| {
        let handler = arguments.first().cloned().unwrap_or_default();
        Ok(Value::new_object(RetryMiddleware::new(
            decider.clone(),
            handler,
            delay.clone(),
        )))
    })
}

/// The logger `log()` uses.
#[expect(
    clippy::disallowed_types,
    reason = "the middleware and every handler it creates share the logger"
)]
pub type SharedLogger = Arc<dyn LoggerInterface>;

/// The formatter `log()` uses.
#[expect(
    clippy::disallowed_types,
    reason = "the middleware and every handler it creates share the formatter"
)]
pub type SharedFormatter = Arc<dyn MessageFormatterInterface + Send + Sync>;

/// `Middleware::log($logger, $formatter, $logLevel)`: logs each response
/// with `log_level` and each failure as an error.
///
/// A PSR-3 message is text here: bytes of the formatted message that are
/// not UTF-8 become `U+FFFD`.
pub fn log(logger: SharedLogger, formatter: SharedFormatter, log_level: LogLevel) -> Value {
    wrap(move |handler, request, options| {
        let promise = php::handle(handler, &request, &options)?;
        let request = typed_request(&request)?;
        let fulfilled = {
            let logger = SharedLogger::clone(&logger);
            let formatter = SharedFormatter::clone(&formatter);
            let request = request.clone();
            callback(move |value| {
                let Some(response) = as_response(&value) else {
                    return Err(response_type_error(&value));
                };
                let message = formatter.format(&request, Some(response), None)?;
                logger.log(log_level, &message.to_string_lossy(), Context::new());
                Ok(value)
            })
        };
        let rejected = {
            let logger = SharedLogger::clone(&logger);
            let formatter = SharedFormatter::clone(&formatter);
            callback(move |reason| {
                let response = as_transfer_exception(&reason)
                    .filter(|_| instance_of(&reason, RESPONSE_EXCEPTION))
                    .and_then(TransferException::get_response);
                let error = exception_for(reason.clone());
                let message = formatter.format(&request, response, Some(&error))?;
                logger.error(&message.to_string_lossy(), Context::new());
                Ok(rejection_for(reason).to_value())
            })
        };
        Ok(promise.then(Some(fulfilled), Some(rejected)).to_value())
    })
}

/// `Middleware::prepareBody()`: adds the body framing headers
/// ([`PrepareBodyMiddleware`]).
pub fn prepare_body() -> Value {
    callable(|arguments| {
        let handler = arguments.first().cloned().unwrap_or_default();
        Ok(Value::new_object(PrepareBodyMiddleware::new(handler)))
    })
}

/// `Middleware::mapRequest($fn)`: passes `fn($request)` to the handler.
pub fn map_request(f: Value) -> Value {
    wrap(move |handler, request, options| {
        let request = php::call(&f, &[request])?;
        php::call(handler, &[request, Value::Array(options)])
    })
}

/// `Middleware::mapResponse($fn)`: the promise of `fn($response)`.
pub fn map_response(f: Value) -> Value {
    wrap(move |handler, request, options| {
        let promise = php::handle(handler, &request, &options)?;
        let f = f.clone();
        Ok(promise
            .then(
                Some(callback(move |response| php::call(&f, &[response]))),
                None,
            )
            .to_value())
    })
}
