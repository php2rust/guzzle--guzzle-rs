//! Port of the exceptions guzzlehttp/guzzle throws.
//!
//! An exception is a PHP object ([`Value::Object`]), as promises are
//! rejected with one. [`TransferException`] is the class
//! `TransferException` and all its subclasses: it carries the request and,
//! for a `ResponseException`, the response. [`invalid_argument`] gives a
//! `GuzzleHttp\Exception\InvalidArgumentException`.
//!
//! Upstream: guzzlehttp/guzzle src/Exception/BadResponseException.php src/Exception/ClientException.php src/Exception/ConnectException.php src/Exception/ConnectTimeoutException.php src/Exception/GuzzleException.php src/Exception/HandlerClosedException.php src/Exception/InvalidArgumentException.php src/Exception/NetworkException.php src/Exception/NetworkTimeoutException.php src/Exception/RequestException.php src/Exception/ResponseException.php src/Exception/ResponseTimeoutException.php src/Exception/ResponseTransferException.php src/Exception/ServerException.php src/Exception/TooManyRedirectsException.php src/Exception/TransferException.php

use std::any::Any;
use std::fmt;

use guzzle_promises::exception::Exception;
use guzzle_psr7::exception::{MALFORMED_URI_EXCEPTION, TIMEOUT_EXCEPTION};
use guzzle_psr7::{Request, Response, diagnostic_value, uri_redactor};
use php2rs_compatibility_tools::value::value::new_object;
use php2rs_compatibility_tools::value::{PhpArray, PhpObject, PhpString, Thrown, Value};
use psr_http_message::{RequestInterface, ResponseInterface};

use crate::body_summarizer::{BodySummarizer, BodySummarizerInterface};

/// `GuzzleHttp\Exception\GuzzleException`, an interface.
pub const GUZZLE_EXCEPTION: &str = "GuzzleHttp\\Exception\\GuzzleException";
/// `Psr\Http\Client\ClientExceptionInterface`.
pub const CLIENT_EXCEPTION_INTERFACE: &str = "Psr\\Http\\Client\\ClientExceptionInterface";
/// `Psr\Http\Client\RequestExceptionInterface`.
pub const REQUEST_EXCEPTION_INTERFACE: &str = "Psr\\Http\\Client\\RequestExceptionInterface";
/// `Psr\Http\Client\NetworkExceptionInterface`.
pub const NETWORK_EXCEPTION_INTERFACE: &str = "Psr\\Http\\Client\\NetworkExceptionInterface";

/// `GuzzleHttp\Exception\TransferException`.
pub const TRANSFER_EXCEPTION: &str = "GuzzleHttp\\Exception\\TransferException";
/// `GuzzleHttp\Exception\RequestException`.
pub const REQUEST_EXCEPTION: &str = "GuzzleHttp\\Exception\\RequestException";
/// `GuzzleHttp\Exception\HandlerClosedException`.
pub const HANDLER_CLOSED_EXCEPTION: &str = "GuzzleHttp\\Exception\\HandlerClosedException";
/// `GuzzleHttp\Exception\NetworkException`.
pub const NETWORK_EXCEPTION: &str = "GuzzleHttp\\Exception\\NetworkException";
/// `GuzzleHttp\Exception\NetworkTimeoutException`.
pub const NETWORK_TIMEOUT_EXCEPTION: &str = "GuzzleHttp\\Exception\\NetworkTimeoutException";
/// `GuzzleHttp\Exception\ConnectException`.
pub const CONNECT_EXCEPTION: &str = "GuzzleHttp\\Exception\\ConnectException";
/// `GuzzleHttp\Exception\ConnectTimeoutException`.
pub const CONNECT_TIMEOUT_EXCEPTION: &str = "GuzzleHttp\\Exception\\ConnectTimeoutException";
/// `GuzzleHttp\Exception\ResponseException`.
pub const RESPONSE_EXCEPTION: &str = "GuzzleHttp\\Exception\\ResponseException";
/// `GuzzleHttp\Exception\BadResponseException`.
pub const BAD_RESPONSE_EXCEPTION: &str = "GuzzleHttp\\Exception\\BadResponseException";
/// `GuzzleHttp\Exception\ClientException`.
pub const CLIENT_EXCEPTION: &str = "GuzzleHttp\\Exception\\ClientException";
/// `GuzzleHttp\Exception\ServerException`.
pub const SERVER_EXCEPTION: &str = "GuzzleHttp\\Exception\\ServerException";
/// `GuzzleHttp\Exception\ResponseTransferException`.
pub const RESPONSE_TRANSFER_EXCEPTION: &str = "GuzzleHttp\\Exception\\ResponseTransferException";
/// `GuzzleHttp\Exception\ResponseTimeoutException`.
pub const RESPONSE_TIMEOUT_EXCEPTION: &str = "GuzzleHttp\\Exception\\ResponseTimeoutException";
/// `GuzzleHttp\Exception\TooManyRedirectsException`.
pub const TOO_MANY_REDIRECTS_EXCEPTION: &str = "GuzzleHttp\\Exception\\TooManyRedirectsException";
/// `GuzzleHttp\Exception\InvalidArgumentException`.
pub const INVALID_ARGUMENT_EXCEPTION: &str = "GuzzleHttp\\Exception\\InvalidArgumentException";

/// Each class with its parent class.
const PARENTS: [(&str, &str); 20] = [
    (MALFORMED_URI_EXCEPTION, "InvalidArgumentException"),
    (TIMEOUT_EXCEPTION, "RuntimeException"),
    (TRANSFER_EXCEPTION, "RuntimeException"),
    (REQUEST_EXCEPTION, TRANSFER_EXCEPTION),
    (HANDLER_CLOSED_EXCEPTION, TRANSFER_EXCEPTION),
    (NETWORK_EXCEPTION, TRANSFER_EXCEPTION),
    (NETWORK_TIMEOUT_EXCEPTION, NETWORK_EXCEPTION),
    (CONNECT_EXCEPTION, NETWORK_EXCEPTION),
    (CONNECT_TIMEOUT_EXCEPTION, CONNECT_EXCEPTION),
    (RESPONSE_EXCEPTION, REQUEST_EXCEPTION),
    (BAD_RESPONSE_EXCEPTION, RESPONSE_EXCEPTION),
    (CLIENT_EXCEPTION, BAD_RESPONSE_EXCEPTION),
    (SERVER_EXCEPTION, BAD_RESPONSE_EXCEPTION),
    (RESPONSE_TRANSFER_EXCEPTION, RESPONSE_EXCEPTION),
    (RESPONSE_TIMEOUT_EXCEPTION, RESPONSE_TRANSFER_EXCEPTION),
    (TOO_MANY_REDIRECTS_EXCEPTION, RESPONSE_EXCEPTION),
    (INVALID_ARGUMENT_EXCEPTION, "InvalidArgumentException"),
    ("InvalidArgumentException", "LogicException"),
    ("LogicException", "Exception"),
    ("RuntimeException", "Exception"),
];

/// The interfaces each class implements itself (with the interfaces
/// those extend).
const INTERFACES: [(&str, &[&str]); 4] = [
    (
        TRANSFER_EXCEPTION,
        &[GUZZLE_EXCEPTION, CLIENT_EXCEPTION_INTERFACE],
    ),
    (
        REQUEST_EXCEPTION,
        &[REQUEST_EXCEPTION_INTERFACE, CLIENT_EXCEPTION_INTERFACE],
    ),
    (
        NETWORK_EXCEPTION,
        &[NETWORK_EXCEPTION_INTERFACE, CLIENT_EXCEPTION_INTERFACE],
    ),
    (
        INVALID_ARGUMENT_EXCEPTION,
        &[GUZZLE_EXCEPTION, CLIENT_EXCEPTION_INTERFACE],
    ),
];

/// The parent classes and interfaces of `class`, nearest first.
pub(crate) fn ancestors(class: &str) -> Vec<&'static str> {
    let mut ancestors = Vec::new();
    let mut current = class;
    loop {
        if let Some((_, interfaces)) = INTERFACES.iter().find(|(c, _)| *c == current) {
            ancestors.extend_from_slice(interfaces);
        }
        match PARENTS.iter().find(|(c, _)| *c == current) {
            Some((_, parent)) => {
                ancestors.push(parent);
                current = parent;
            }
            None => return ancestors,
        }
    }
}

/// `is_a($class, $parent, true)` for the exception classes of this
/// package and the SPL classes they extend.
pub fn is_a(class: &str, parent: &str) -> bool {
    let parent = parent.trim_start_matches('\\');
    class == parent || parent == "Throwable" || ancestors(class).contains(&parent)
}

/// `$value instanceof $class`.
pub fn instance_of(value: &Value, class: &str) -> bool {
    matches!(value, Value::Object(o) if o.instance_of(class) || o.class() == class.trim_start_matches('\\'))
}

/// A `TransferException` class whose constructor is
/// `($message, $request, $code = 0, $previous = null)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferClass {
    /// `TransferException`.
    Transfer,
    /// `RequestException`.
    Request,
    /// `HandlerClosedException`.
    HandlerClosed,
}

impl TransferClass {
    const fn name(self) -> &'static str {
        match self {
            Self::Transfer => TRANSFER_EXCEPTION,
            Self::Request => REQUEST_EXCEPTION,
            Self::HandlerClosed => HANDLER_CLOSED_EXCEPTION,
        }
    }
}

/// A `NetworkException` class: its constructor is
/// `($message, $request, $previous = null)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkClass {
    /// `NetworkException`.
    Network,
    /// `NetworkTimeoutException`.
    NetworkTimeout,
    /// `ConnectException`.
    Connect,
    /// `ConnectTimeoutException`.
    ConnectTimeout,
}

impl NetworkClass {
    const fn name(self) -> &'static str {
        match self {
            Self::Network => NETWORK_EXCEPTION,
            Self::NetworkTimeout => NETWORK_TIMEOUT_EXCEPTION,
            Self::Connect => CONNECT_EXCEPTION,
            Self::ConnectTimeout => CONNECT_TIMEOUT_EXCEPTION,
        }
    }
}

/// A `ResponseException` class: its constructor is
/// `($message, $request, $response, $previous = null)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResponseClass {
    /// `ResponseException`.
    Response,
    /// `BadResponseException`.
    BadResponse,
    /// `ClientException`.
    Client,
    /// `ServerException`.
    Server,
    /// `ResponseTransferException`.
    ResponseTransfer,
    /// `ResponseTimeoutException`.
    ResponseTimeout,
    /// `TooManyRedirectsException`.
    TooManyRedirects,
}

impl ResponseClass {
    const fn name(self) -> &'static str {
        match self {
            Self::Response => RESPONSE_EXCEPTION,
            Self::BadResponse => BAD_RESPONSE_EXCEPTION,
            Self::Client => CLIENT_EXCEPTION,
            Self::Server => SERVER_EXCEPTION,
            Self::ResponseTransfer => RESPONSE_TRANSFER_EXCEPTION,
            Self::ResponseTimeout => RESPONSE_TIMEOUT_EXCEPTION,
            Self::TooManyRedirects => TOO_MANY_REDIRECTS_EXCEPTION,
        }
    }

    fn of(class: &str) -> Option<Self> {
        [
            Self::Response,
            Self::BadResponse,
            Self::Client,
            Self::Server,
            Self::ResponseTransfer,
            Self::ResponseTimeout,
            Self::TooManyRedirects,
        ]
        .into_iter()
        .find(|c| c.name() == class)
    }
}

/// `GuzzleHttp\Exception\TransferException` or one of its subclasses: an
/// exception that carries the request, and for a `ResponseException` the
/// response.
#[derive(Clone)]
pub struct TransferException {
    class: &'static str,
    message: PhpString,
    code: i64,
    previous: Option<Value>,
    request: Request,
    response: Option<Response>,
}

impl TransferException {
    /// `new $class($message, $request, $code, $previous)`.
    pub fn new(
        class: TransferClass,
        message: impl Into<PhpString>,
        request: Request,
        code: i64,
        previous: Option<Value>,
    ) -> Self {
        Self {
            class: class.name(),
            message: message.into(),
            code,
            previous,
            request,
            response: None,
        }
    }

    /// `new $class($message, $request, $previous)` for a
    /// `NetworkException`: the code is 0.
    pub fn network(
        class: NetworkClass,
        message: impl Into<PhpString>,
        request: Request,
        previous: Option<Value>,
    ) -> Self {
        Self {
            class: class.name(),
            message: message.into(),
            code: 0,
            previous,
            request,
            response: None,
        }
    }

    /// `new $class($message, $request, $response, $previous)` for a
    /// `ResponseException`: the code is the status code of the response.
    pub fn response(
        class: ResponseClass,
        message: impl Into<PhpString>,
        request: Request,
        response: Response,
        previous: Option<Value>,
    ) -> Self {
        Self {
            class: class.name(),
            message: message.into(),
            code: response.get_status_code(),
            previous,
            request,
            response: Some(response),
        }
    }

    /// `RequestException::create($request, $response, $previous,
    /// $bodySummarizer)`: a `ClientException` for a 4xx response, a
    /// `ServerException` for a 5xx one, a `ResponseException` for another
    /// response and a `RequestException` without one. An `\Error` the
    /// summarizer throws is thrown on.
    pub fn create(
        request: &Request,
        response: Option<&Response>,
        previous: Option<Value>,
        body_summarizer: Option<&dyn BodySummarizerInterface>,
    ) -> Result<Self, Value> {
        let Some(response) = response else {
            return Ok(Self::new(
                TransferClass::Request,
                "Error completing request",
                request.clone(),
                0,
                previous,
            ));
        };
        let level = response.get_status_code().div_euclid(100);
        let (label, class) = match level {
            4 => ("Client error", ResponseClass::Client),
            5 => ("Server error", ResponseClass::Server),
            _ => ("Unsuccessful request", ResponseClass::Response),
        };
        let uri = uri_redactor::redact_uri_for_message(&request.get_uri());
        let mut message = format!(
            "{label}: `{} {uri}` resulted in a `{} {}` response",
            diagnostic_value::escape(request.get_method().as_bytes()),
            response.get_status_code(),
            diagnostic_value::escape(response.get_reason_phrase().as_bytes()),
        );
        let summary = match body_summarizer {
            Some(summarizer) => summarizer.summarize(response)?,
            None => BodySummarizer::default().summarize(response)?,
        };
        if let Some(summary) = summary {
            message.push_str(": ");
            message.push_str(&diagnostic_value::escape(summary.as_bytes()));
        }
        Ok(Self::response(
            class,
            message,
            request.clone(),
            response.clone(),
            previous,
        ))
    }

    /// The class name, as `get_class()` gives it.
    pub const fn class_name(&self) -> &'static str {
        self.class
    }

    /// `getMessage()`.
    pub const fn get_message(&self) -> &PhpString {
        &self.message
    }

    /// `getCode()`.
    pub const fn get_code(&self) -> i64 {
        self.code
    }

    /// `getPrevious()`.
    pub const fn get_previous(&self) -> Option<&Value> {
        self.previous.as_ref()
    }

    /// `getRequest()`.
    pub const fn get_request(&self) -> &Request {
        &self.request
    }

    /// `getResponse()` of a `ResponseException`; `None` for the other
    /// classes, which have no such method.
    pub const fn get_response(&self) -> Option<&Response> {
        self.response.as_ref()
    }

    /// `withResponse($response, $previous)` of a `ResponseException`: a
    /// copy of the same class with the new response. It throws an
    /// `InvalidArgumentException` for a response with another status
    /// code, and an `\Error` for a class that has no such method.
    pub fn with_response(
        &self,
        response: Response,
        previous: Option<Value>,
    ) -> Result<Self, Value> {
        let (Some(class), Some(current)) = (ResponseClass::of(self.class), &self.response) else {
            return Err(Exception::new(
                "Error",
                format!("Call to undefined method {}::withResponse()", self.class),
            )
            .into_value());
        };
        if response.get_status_code() != current.get_status_code() {
            return Err(invalid_argument(
                "Cannot replace response with a different status code.",
                0,
                None,
            ));
        }
        Ok(Self::response(
            class,
            self.message.clone(),
            self.request.clone(),
            response,
            previous.or_else(|| self.previous.clone()),
        ))
    }

    /// The exception as a PHP object.
    pub fn into_value(self) -> Value {
        Value::Object(new_object(self))
    }
}

impl fmt::Debug for TransferException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransferException")
            .field("class", &self.class)
            .field("message", &self.message)
            .field("code", &self.code)
            .finish_non_exhaustive()
    }
}

impl PhpObject for TransferException {
    fn class(&self) -> &str {
        self.class
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn instance_of(&self, class: &str) -> bool {
        is_a(self.class, class)
    }

    fn methods(&self) -> Vec<String> {
        ["getMessage", "getCode", "getPrevious"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    fn call_method(&self, name: &str, _arguments: &[Value]) -> Option<Result<Value, Thrown>> {
        match name.to_ascii_lowercase().as_str() {
            "getmessage" => Some(Ok(Value::String(self.message.clone()))),
            "getcode" => Some(Ok(Value::Int(self.code))),
            "getprevious" => Some(Ok(self.previous.clone().unwrap_or_default())),
            _ => None,
        }
    }
}

/// The [`TransferException`] a value holds, if it is one.
pub fn as_transfer_exception(value: &Value) -> Option<&TransferException> {
    match value {
        Value::Object(o) => (o.as_ref() as &dyn Any).downcast_ref(),
        _ => None,
    }
}

/// `new GuzzleHttp\Exception\InvalidArgumentException($message, $code,
/// $previous)`.
pub fn invalid_argument(
    message: impl Into<PhpString>,
    code: i64,
    previous: Option<Value>,
) -> Value {
    let parents = ancestors(INVALID_ARGUMENT_EXCEPTION);
    let mut exception = Exception::new(INVALID_ARGUMENT_EXCEPTION, message)
        .with_parents(&parents)
        .with_code(code);
    if let Some(previous) = previous {
        exception = exception.with_previous(previous);
    }
    exception.into_value()
}
