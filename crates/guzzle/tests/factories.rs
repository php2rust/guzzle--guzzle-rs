//! The PSR-17 factories of the tests: PHP objects that record their calls.
//!
//! Upstream has one such class for each test file (`ClientTestFactory`,
//! `Psr17SpyFactory`, ...). Requests and responses are Rust values here, so
//! the calls show which factory made them. A URI keeps its class, and a
//! stream is known by its handle.
//!
//! Upstream: none

use std::fmt;
use std::sync::{Arc, Mutex};

use guzzle_psr7::utils::{stream_from_value, stream_to_value};
use guzzle_psr7::{HttpFactory, Request, Response, Uri, uri};
use php2rs_compatibility_tools::value::{PhpArray, PhpObject, Thrown, Value};
use php2rs_guzzle_guzzle::php::{as_uri, request_value, response_value, uri_value};
use psr_http_factory::StreamFactoryInterface as _;
use psr_http_message::{Stream, Uri as PsrUri};

/// `ClientTestUri` and its siblings: a subclass of `Uri`.
pub const FACTORY_URI: &str = "GuzzleHttp\\Tests\\ClientTestUri";
/// `ClientTestAlternateUri`.
pub const ALTERNATE_URI: &str = "GuzzleHttp\\Tests\\ClientTestAlternateUri";

const INTERFACES: [&str; 4] = [
    "Psr\\Http\\Message\\RequestFactoryInterface",
    "Psr\\Http\\Message\\ResponseFactoryInterface",
    "Psr\\Http\\Message\\StreamFactoryInterface",
    "Psr\\Http\\Message\\UriFactoryInterface",
];

/// The four factories in one object, with the calls.
#[derive(Debug)]
pub struct SpyFactory {
    uri_class: &'static str,
    calls: Mutex<Vec<(String, Vec<Value>)>>,
    streams: Mutex<Vec<Value>>,
}

impl SpyFactory {
    /// `new ClientTestFactory()`.
    pub fn new() -> Arc<Self> {
        Self::with_uri_class(FACTORY_URI)
    }

    /// `new ClientTestFactory(..., $uriClass)`.
    pub fn with_uri_class(uri_class: &'static str) -> Arc<Self> {
        Arc::new(Self {
            uri_class,
            calls: Mutex::default(),
            streams: Mutex::default(),
        })
    }

    /// The factory as an option.
    pub fn value(self: &Arc<Self>) -> Value {
        Value::Object(Arc::clone(self) as _)
    }

    /// The arguments of the calls of a method.
    pub fn calls(&self, method: &str) -> Vec<Vec<Value>> {
        let calls = self.calls.lock().unwrap().clone();
        let of_method = calls.iter().filter(|(name, _)| name == method);
        of_method.map(|(_, arguments)| arguments.clone()).collect()
    }

    /// The first argument of the calls of a method, as strings.
    fn first_arguments(&self, method: &str) -> Vec<String> {
        let calls = self.calls(method);
        let text = |call: &Vec<Value>| call[0].to_php_string().unwrap().to_string();
        calls.iter().map(text).collect()
    }

    /// `$factory->requestCalls()`: the methods.
    pub fn request_calls(&self) -> Vec<String> {
        self.first_arguments("createRequest")
    }

    /// `$factory->uriCalls()`.
    pub fn uri_calls(&self) -> Vec<String> {
        self.first_arguments("createUri")
    }

    /// `$factory->streamCalls()`.
    pub fn stream_calls(&self) -> Vec<String> {
        self.first_arguments("createStream")
    }

    /// `$factory->streamResourceCalls()`.
    pub fn stream_resource_calls(&self) -> usize {
        self.calls("createStreamFromResource").len()
    }

    /// `$factory->responseCalls()`.
    pub fn response_calls(&self) -> Vec<(i64, String)> {
        let calls = self.calls("createResponse");
        let call = |call: &Vec<Value>| match &call[..] {
            [Value::Int(status), Value::String(reason)] => (*status, reason.to_string()),
            other => panic!("{other:?}"),
        };
        calls.iter().map(call).collect()
    }

    /// `$stream instanceof ClientTestStream`: this factory made it.
    pub fn made_stream(&self, stream: &Stream) -> bool {
        let streams = self.streams.lock().unwrap().clone();
        let mut streams = streams.iter().filter_map(stream_from_value);
        streams.any(|made| Arc::ptr_eq(&made, stream))
    }

    fn create(&self, method: &str, arguments: &[Value]) -> Result<Value, Thrown> {
        let text = arguments[0].to_php_string().unwrap_or_default();
        match method {
            "createRequest" => {
                let uri = Arc::clone(as_uri(&arguments[1]).unwrap());
                let request = Request::new(text.as_bytes(), uri, &PhpArray::new(), None, b"1.1");
                request.map(request_value)
            }
            "createUri" => {
                Uri::subclass(self.uri_class, text.as_bytes()).map(|uri| uri_value(uri as PsrUri))
            }
            "createResponse" => {
                let [Value::Int(status), Value::String(reason)] = arguments else {
                    panic!("{arguments:?}");
                };
                let reason = Some(reason.as_bytes());
                let response = Response::new(*status, &PhpArray::new(), None, b"1.1", reason);
                response.map(response_value)
            }
            _ => {
                let factory = HttpFactory::new();
                let stream = match &arguments[0] {
                    Value::Resource(resource) => {
                        factory.create_stream_from_resource(resource.clone())
                    }
                    _ => factory.create_stream(text.as_bytes()),
                };
                let stream = stream_to_value(stream?);
                self.streams.lock().unwrap().push(stream.clone());
                Ok(stream)
            }
        }
    }
}

impl PhpObject for SpyFactory {
    fn class(&self) -> &'static str {
        "GuzzleHttp\\Tests\\ClientTestFactory"
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn instance_of(&self, class: &str) -> bool {
        INTERFACES.contains(&class)
    }

    fn call_method(&self, name: &str, arguments: &[Value]) -> Option<Result<Value, Thrown>> {
        let call = (name.to_owned(), arguments.to_vec());
        self.calls.lock().unwrap().push(call);
        Some(self.create(name, arguments))
    }
}

/// An anonymous class that implements one factory interface with a closure.
pub struct FnFactory<F> {
    interface: &'static str,
    create: F,
}

impl<F: Fn(&[Value]) -> Result<Value, Thrown> + Send + Sync + 'static> FnFactory<F> {
    /// `new class implements $interface { ... }`.
    pub fn value(interface: &'static str, create: F) -> Value {
        Value::new_object(Self { interface, create })
    }
}

impl<F> fmt::Debug for FnFactory<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.interface)
    }
}

impl<F: Fn(&[Value]) -> Result<Value, Thrown> + Send + Sync + 'static> PhpObject for FnFactory<F> {
    fn class(&self) -> &'static str {
        "class@anonymous"
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn instance_of(&self, class: &str) -> bool {
        class.rsplit('\\').next() == Some(self.interface)
    }

    fn call_method(&self, _: &str, arguments: &[Value]) -> Option<Result<Value, Thrown>> {
        Some((self.create)(arguments))
    }
}

/// `get_class($uri)`.
pub fn uri_class(uri: &PsrUri) -> Option<&'static str> {
    uri::class_of(uri)
}
