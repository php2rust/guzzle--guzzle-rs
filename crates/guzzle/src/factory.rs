//! The PSR-17 factories of the `request_factory`, `uri_factory`,
//! `stream_factory` and `response_factory` options.
//!
//! An option is a PHP object that implements the PSR-17 interface, or
//! nothing: then upstream makes a `GuzzleHttp\Psr7\HttpFactory`, as this
//! module does. [`http_factory`] is that class as a PHP object, which the
//! client puts in its configuration.
//!
//! Upstream uses the options in Client.php, RedirectMiddleware.php,
//! AuthMiddleware.php and the handlers (`requireStreamFactory()`, ...).
//!
//! Upstream: none

use guzzle_promises::exception::Throws;
use guzzle_psr7::utils::{stream_from_value, stream_to_value};
use guzzle_psr7::{HttpFactory, Request, Response};
use php2rs_compatibility_tools::value::stream::Resource;
use php2rs_compatibility_tools::value::{Object, PhpArray, PhpObject, PhpString, Thrown, Value};
use psr_http_factory::{
    RequestFactoryInterface, ResponseFactoryInterface, StreamFactoryInterface, UriArg,
    UriFactoryInterface,
};
use psr_http_message::{Stream as PsrStream, Uri as PsrUri};

use crate::exception::invalid_argument;
use crate::php::{
    as_request, as_response, as_uri, error, from_thrown, get, request_value, response_value,
    uri_value,
};
use crate::request_options::{REQUEST_FACTORY, RESPONSE_FACTORY, STREAM_FACTORY, URI_FACTORY};

/// The factory of an option: Guzzle's `HttpFactory`, or another object.
#[derive(Clone)]
enum Factory {
    Default(HttpFactory),
    Given(Object),
}

impl Factory {
    /// `requireStreamFactory($options[$option] ?? new HttpFactory())` and
    /// its siblings.
    fn require(options: &PhpArray, option: &str, interface: &str) -> Throws<Self> {
        let interface = format!("Psr\\Http\\Message\\{interface}");
        match get(options, option) {
            None | Some(Value::Null) => Ok(Self::Default(HttpFactory::new())),
            Some(Value::Object(factory)) if factory.instance_of(&interface) => Ok(factory
                .downcast_ref::<HttpFactoryObject>()
                .map_or_else(|| Self::Given(factory.clone()), |f| Self::Default(f.0))),
            Some(_) => {
                let message = format!("{option} must be an instance of {interface}");
                Err(invalid_argument(message, 0, None))
            }
        }
    }
}

/// `$factory->$method(...$arguments)`, whose result is a message, stream or
/// URI that `read` can take from the PHP value.
fn create<T>(
    factory: &Object,
    method: &str,
    arguments: &[Value],
    read: impl FnOnce(&Value) -> Option<T>,
) -> Throws<T> {
    let result = factory.call_method(method, arguments);
    let result = result.transpose().map_err(from_thrown)?;
    result.as_ref().and_then(read).ok_or_else(|| {
        let given = result.map_or_else(|| "none".to_owned(), |result| result.debug_type());
        let message = format!(
            "{}::{method}(): the return value is not an object that guzzle-psr7 can use, {given} returned",
            factory.class()
        );
        error("TypeError", message)
    })
}

/// The `request_factory` option.
#[derive(Clone)]
pub struct RequestFactory(Factory);

impl RequestFactory {
    /// `requireRequestFactory(...)`.
    pub fn require(options: &PhpArray) -> Throws<Self> {
        Factory::require(options, REQUEST_FACTORY, "RequestFactoryInterface").map(Self)
    }

    /// `createRequest($method, $uri)`.
    pub fn create_request(&self, method: &[u8], uri: PsrUri) -> Throws<Request> {
        match &self.0 {
            Factory::Default(factory) => factory
                .create_request(method, UriArg::Uri(uri))
                .map_err(from_thrown),
            Factory::Given(factory) => {
                let arguments = [Value::from(PhpString::from(method)), uri_value(uri)];
                create(factory, "createRequest", &arguments, |value| {
                    as_request(value).cloned()
                })
            }
        }
    }
}

/// The `uri_factory` option.
#[derive(Clone)]
pub struct UriFactory(Factory);

impl UriFactory {
    /// `requireUriFactory(...)`.
    pub fn require(options: &PhpArray) -> Throws<Self> {
        Factory::require(options, URI_FACTORY, "UriFactoryInterface").map(Self)
    }

    /// `new HttpFactory()`.
    pub const fn http_factory() -> Self {
        Self(Factory::Default(HttpFactory::new()))
    }

    /// `$uriFactory instanceof Psr7\HttpFactory`.
    pub const fn is_http_factory(&self) -> bool {
        matches!(self.0, Factory::Default(_))
    }

    /// `createUri($uri)`.
    pub fn create_uri(&self, uri: &[u8]) -> Throws<PsrUri> {
        match &self.0 {
            Factory::Default(factory) => factory.create_uri(uri).map_err(from_thrown),
            Factory::Given(factory) => {
                let arguments = [Value::from(PhpString::from(uri))];
                create(factory, "createUri", &arguments, |value| {
                    as_uri(value).cloned()
                })
            }
        }
    }
}

/// The `stream_factory` option.
#[derive(Clone)]
pub struct StreamFactory(Factory);

impl StreamFactory {
    /// `requireStreamFactory(...)`.
    pub fn require(options: &PhpArray) -> Throws<Self> {
        Factory::require(options, STREAM_FACTORY, "StreamFactoryInterface").map(Self)
    }

    /// `createStream($content)`.
    pub fn create_stream(&self, content: &[u8]) -> Throws<PsrStream> {
        match &self.0 {
            Factory::Default(factory) => factory.create_stream(content).map_err(from_thrown),
            Factory::Given(factory) => {
                let arguments = [Value::from(PhpString::from(content))];
                create(factory, "createStream", &arguments, stream_from_value)
            }
        }
    }

    /// `createStreamFromResource($resource)`.
    pub fn create_stream_from_resource(&self, resource: Resource) -> Throws<PsrStream> {
        match &self.0 {
            Factory::Default(factory) => factory
                .create_stream_from_resource(resource)
                .map_err(from_thrown),
            Factory::Given(factory) => {
                let arguments = [Value::Resource(resource)];
                create(
                    factory,
                    "createStreamFromResource",
                    &arguments,
                    stream_from_value,
                )
            }
        }
    }
}

/// The `response_factory` option.
#[derive(Clone)]
pub struct ResponseFactory(Factory);

impl ResponseFactory {
    /// `requireResponseFactory(...)`.
    pub fn require(options: &PhpArray) -> Throws<Self> {
        Factory::require(options, RESPONSE_FACTORY, "ResponseFactoryInterface").map(Self)
    }

    /// `createResponse($status, $reason)`.
    pub fn create_response(&self, status: i64, reason: &PhpString) -> Throws<Response> {
        match &self.0 {
            Factory::Default(factory) => factory
                .create_response(status, Some(reason.as_bytes()))
                .map_err(from_thrown),
            Factory::Given(factory) => {
                let arguments = [Value::Int(status), Value::String(reason.clone())];
                create(factory, "createResponse", &arguments, |value| {
                    as_response(value).cloned()
                })
            }
        }
    }
}

/// `GuzzleHttp\Psr7\HttpFactory` as a PHP object, with the methods of the
/// four factories that Guzzle uses.
#[derive(Debug, Clone, Copy)]
struct HttpFactoryObject(HttpFactory);

/// `new HttpFactory()` as a PHP object.
pub fn http_factory() -> Value {
    Value::new_object(HttpFactoryObject(HttpFactory::new()))
}

impl PhpObject for HttpFactoryObject {
    fn class(&self) -> &str {
        HttpFactory::CLASS
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn instance_of(&self, class: &str) -> bool {
        matches!(
            class.trim_start_matches('\\'),
            HttpFactory::CLASS
                | "Psr\\Http\\Message\\RequestFactoryInterface"
                | "Psr\\Http\\Message\\ResponseFactoryInterface"
                | "Psr\\Http\\Message\\StreamFactoryInterface"
                | "Psr\\Http\\Message\\UriFactoryInterface"
        )
    }

    fn call_method(&self, name: &str, arguments: &[Value]) -> Option<Result<Value, Thrown>> {
        let text = |index: usize| {
            let argument = arguments.get(index).and_then(Value::to_php_string);
            argument.unwrap_or_default()
        };
        let first = arguments.first();
        let result = match name.to_ascii_lowercase().as_str() {
            "createrequest" => {
                let uri = arguments.get(1).and_then(as_uri).cloned();
                let uri = uri.map_or_else(|| UriArg::String(text(1)), UriArg::Uri);
                let request = self.0.create_request(text(0).as_bytes(), uri);
                request.map(request_value)
            }
            "createresponse" => {
                let status = match first {
                    Some(Value::Int(status)) => *status,
                    _ => 200,
                };
                let response = self.0.create_response(status, Some(text(1).as_bytes()));
                response.map(response_value)
            }
            "createstream" => self
                .0
                .create_stream(text(0).as_bytes())
                .map(stream_to_value),
            "createstreamfromresource" => match first {
                Some(Value::Resource(resource)) => self
                    .0
                    .create_stream_from_resource(resource.clone())
                    .map(stream_to_value),
                _ => return None,
            },
            "createuri" => self.0.create_uri(text(0).as_bytes()).map(uri_value),
            _ => return None,
        };
        Some(result)
    }
}
