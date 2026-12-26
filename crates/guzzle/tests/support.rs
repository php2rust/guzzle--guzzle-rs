//! Shared fixtures of the tests.
//!
//! Upstream: none

use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::{self, Command};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::{env, fs};

use guzzle_promises::PromiseRef;
use guzzle_promises::exception::{Exception, Throws};
use guzzle_psr7::utils::StreamSource;
use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::value::constants::Registry;
use php2rs_compatibility_tools::value::object::StdClass;
use php2rs_compatibility_tools::value::serialize::{Classes, Unserializer};
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::exception::{self, TransferException, as_transfer_exception};
use php2rs_guzzle_guzzle::handler::MockHandler;
use php2rs_guzzle_guzzle::handler::curl_version::{VersionInfo, set_version_info};
use php2rs_guzzle_guzzle::non_serializable_trait::{allow_class, allow_classes};
use php2rs_guzzle_guzzle::php::{
    self, as_request, as_response, callable, request_value, response_value, to_thrown,
};
use php2rs_guzzle_guzzle::{Client, HandlerStack};
use psr_http_message::{MessageInterface, RequestInterface, ResponseInterface};

use crate::server::Server;

/// `new Request('GET', '/')`.
pub fn get(uri: &str) -> Request {
    Request::new(b"GET", uri, &PhpArray::new(), None, b"1.1").unwrap()
}

/// `new Response($status)`.
pub fn response(status: i64) -> Response {
    Response::new(status, &PhpArray::new(), None, b"1.1", None).unwrap()
}

/// `new Response($status, [], $body)`.
pub fn response_with_body(status: i64, body: &str) -> Response {
    Response::new(status, &PhpArray::new(), Some(body.into()), b"1.1", None).unwrap()
}

/// `new \Exception()`.
pub fn exception() -> Value {
    Exception::new("Exception", "").into_value()
}

/// `assertSame($a, $b)` for two PHP objects: the same handle.
pub fn same_object(a: &Value, b: Option<&Value>) -> bool {
    matches!((a, b), (Value::Object(a), Some(Value::Object(b))) if Arc::ptr_eq(a, b))
}

/// `assertSame($a, $b)` for two requests, which are Rust values: the same
/// method, URI, headers and body.
pub fn same_request(a: &Request, b: &Request) -> bool {
    a.get_method() == b.get_method()
        && Arc::ptr_eq(&a.get_uri(), &b.get_uri())
        && a.get_headers() == b.get_headers()
        && Arc::ptr_eq(&a.get_body(), &b.get_body())
}

/// `assertSame($a, $b)` for two responses, which are Rust values: the same
/// status, reason, headers and body.
pub fn same_response(a: &Response, b: Option<&Response>) -> bool {
    b.is_some_and(|b| {
        a.get_status_code() == b.get_status_code()
            && a.get_reason_phrase() == b.get_reason_phrase()
            && a.get_headers() == b.get_headers()
            && Arc::ptr_eq(&a.get_body(), &b.get_body())
    })
}

/// `$e instanceof $class`.
pub fn is(e: &TransferException, class: &str) -> bool {
    exception::is_a(e.class_name(), class)
}

/// `assertSame($message, $e->getMessage())`.
pub fn message(e: &TransferException) -> String {
    String::from_utf8_lossy(e.get_message().as_bytes()).into_owned()
}

/// `$e->getMessage()` of any thrown object.
pub fn thrown_message(e: &Value) -> String {
    to_thrown(e).message.to_string()
}

/// `expectException($class)` and `expectExceptionMessage($message)`: the
/// thrown object.
#[track_caller]
pub fn expect_thrown<T>(result: Throws<T>, class: &str, message: &str) -> Value {
    let Err(e) = result else {
        panic!("expected {class}");
    };
    assert!(exception::instance_of(&e, class), "{class}: {e:?}");
    let actual = thrown_message(&e);
    assert!(actual.contains(message), "{actual}");
    e
}

/// The Guzzle exception a thrown object is.
#[track_caller]
pub fn transfer_exception(e: &Value) -> &TransferException {
    as_transfer_exception(e).unwrap()
}

/// `new $class($message)`.
pub fn throwable(class: &str, message: &str) -> Value {
    Exception::new(class, message).into_value()
}

/// An array of string keys.
pub fn arr<'a>(entries: impl IntoIterator<Item = (&'a str, Value)>) -> PhpArray {
    let mut array = PhpArray::new();
    for (key, value) in entries {
        array.insert(key, value);
    }
    array
}

/// An array of strings, such as the headers of a message.
pub fn strings(entries: &[(&str, &str)]) -> PhpArray {
    let mut array = PhpArray::new();
    for (key, value) in entries {
        array.insert(*key, Value::from(*value));
    }
    array
}

/// A list of strings.
pub fn list(values: &[&str]) -> Value {
    Value::Array(PhpArray::list(values.iter().map(|v| Value::from(*v))))
}

/// `new Request($method, $uri, $headers, $body)`.
pub fn new_request(
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: Option<StreamSource>,
) -> Request {
    Request::new(method.as_bytes(), uri, &strings(headers), body, b"1.1").unwrap()
}

/// `new Request('GET', $uri)` as a PHP object.
pub fn req(uri: &str) -> Value {
    request_value(get(uri))
}

/// `new Response($status, $headers, $body)`.
pub fn new_response(status: i64, headers: &[(&str, &str)], body: &str) -> Response {
    Response::new(status, &strings(headers), Some(body.into()), b"1.1", None).unwrap()
}

/// `new Response($status)` as a PHP object.
pub fn res(status: i64) -> Value {
    response_value(response(status))
}

/// `new Response($status, $headers, $body)` as a PHP object.
pub fn res_with(status: i64, headers: &[(&str, &str)], body: &str) -> Value {
    response_value(new_response(status, headers, body))
}

/// `$response->getStatusCode()`.
#[track_caller]
pub fn status(response: &Value) -> i64 {
    as_response(response).unwrap().get_status_code()
}

/// `$message->getHeaderLine($name)` of a request or a response.
#[track_caller]
pub fn header_line(message: &Value, name: &str) -> String {
    let name = name.as_bytes();
    as_request(message)
        .map(|m| m.get_header_line(name))
        .or_else(|| as_response(message).map(|m| m.get_header_line(name)))
        .unwrap()
        .to_string()
}

/// `(string) $request->getUri()`.
#[track_caller]
pub fn uri_of(request: &Value) -> String {
    as_request(request)
        .unwrap()
        .get_uri()
        .to_php_string()
        .to_string()
}

/// `new MockHandler($queue)`.
pub fn mock(queue: &[Value]) -> Arc<MockHandler> {
    MockHandler::new(Some(queue), None, None).unwrap()
}

/// `new HandlerStack($handler)` with the middleware pushed.
pub fn stack_of(handler: Value, middleware: &[Value]) -> Arc<HandlerStack> {
    let stack = HandlerStack::new(Some(handler));
    for middleware in middleware {
        stack.push(middleware.clone(), "");
    }
    stack
}

/// `$handler($request, $options)`: the promise.
#[track_caller]
pub fn send(handler: &Value, request: Value, options: PhpArray) -> Throws<PromiseRef> {
    let promise = php::call(handler, &[request, Value::Array(options)])?;
    Ok(guzzle_promises::as_promise(&promise).unwrap())
}

/// `new \stdClass()`.
pub fn std_class() -> Value {
    StdClass::object(PhpArray::new())
}

/// The variables of an environment.
pub type Environment<'a> = &'a [(&'a str, &'a str)];

/// Runs `check` with each value in its environment, without the other variables of
/// `names`, for upstream's `putenv()`.
///
/// Setting a variable is unsafe in Rust, so the test `test` runs itself in
/// a new process for each environment.
#[track_caller]
pub fn with_environments<T>(
    test: &str,
    names: &[&str],
    environments: &[(Environment<'_>, T)],
    check: impl Fn(&T),
) {
    const INDEX: &str = "GUZZLE_TEST_ENVIRONMENT";
    if let Ok(index) = env::var(INDEX) {
        check(&environments[index.parse::<usize>().unwrap()].1);
        return;
    }
    for (index, (variables, _)) in environments.iter().enumerate() {
        let mut command = Command::new(env::current_exe().unwrap());
        command.args([test, "--exact"]);
        for name in names {
            command.env_remove(name);
        }
        let output = command
            .envs(variables.iter().copied())
            .env(INDEX, index.to_string())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{variables:?}: {stdout}");
        assert!(stdout.contains("1 passed"), "{stdout}");
    }
}

/// The calls of a PHP closure, as `use (&$calls)` collects them.
#[derive(Clone, Default, Debug)]
pub struct Calls(Arc<Mutex<Vec<Vec<Value>>>>);

impl Calls {
    /// No calls yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// A closure that records its arguments and returns what `f` does.
    pub fn closure(&self, f: impl Fn(&[Value]) -> Throws<Value> + Send + Sync + 'static) -> Value {
        let calls = self.clone();
        callable(move |arguments| {
            calls.record(arguments);
            f(arguments)
        })
    }

    /// A closure that records its arguments and returns `value`.
    pub fn returning(&self, value: Value) -> Value {
        self.closure(move |_| Ok(value.clone()))
    }

    /// Records a call.
    pub fn record(&self, arguments: &[Value]) {
        self.0.lock().unwrap().push(arguments.to_vec());
    }

    /// The arguments of every call.
    pub fn all(&self) -> Vec<Vec<Value>> {
        self.0.lock().unwrap().clone()
    }

    /// How often the closure was called.
    pub fn count(&self) -> usize {
        self.0.lock().unwrap().len()
    }

    /// An argument of a call.
    #[track_caller]
    pub fn argument(&self, call: usize, argument: usize) -> Value {
        self.all()[call][argument].clone()
    }
}

/// `get_class($e->getPrevious())`.
pub fn previous_class(e: &Value) -> Option<String> {
    to_thrown(e).previous.map(|previous| previous.class)
}

/// `\tempnam(\sys_get_temp_dir(), ...)`: an empty file, removed when
/// dropped.
pub struct TempFile(PathBuf);

impl TempFile {
    /// Creates the file.
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let file = Self(env::temp_dir().join(format!("guzzle-test-{}-{next}", process::id())));
        file.write("");
        file
    }

    /// The path.
    pub fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }

    /// The path as PHP has it.
    pub fn name(&self) -> &[u8] {
        self.path().as_bytes()
    }

    /// `\file_put_contents($this->file, $contents)`.
    pub fn write(&self, contents: &str) {
        fs::write(&self.0, contents).unwrap();
    }

    /// `\file_get_contents($this->file)`.
    pub fn read(&self) -> String {
        fs::read_to_string(&self.0).unwrap()
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// `Utils::$defaultHandlerFactory` belongs to the process: tests that set
/// it, and tests that make a default handler, take turns.
static DEFAULT_HANDLER: Mutex<()> = Mutex::new(());

/// Keeps other tests from setting the default handler factory.
#[expect(
    clippy::disallowed_methods,
    reason = "a failed test must not fail others"
)]
pub fn default_handler() -> MutexGuard<'static, ()> {
    DEFAULT_HANDLER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// `new Client($config)` with the default handler.
#[track_caller]
pub fn default_client<const N: usize>(config: [(&str, Value); N]) -> Client {
    try_default_client(config).unwrap()
}

/// `new Client($config)` with the default handler, which may throw.
pub fn try_default_client<const N: usize>(config: [(&str, Value); N]) -> Throws<Client> {
    let _handler = default_handler();
    Client::new(arr(config))
}

/// `Server::$url`.
pub fn server_url(server: &Server) -> String {
    format!("http://127.0.0.1:{}/", server.port())
}

/// `self::setCurlVersionInfo(['version' => $version, 'features' => $features])`,
/// until the end of the test.
pub fn curl_version_info(version: &str, features: i64) {
    set_version_info(Some(Some(VersionInfo {
        version: version.to_owned(),
        features,
        ssl_version: String::new(),
    })));
}

/// `unserialize()` of an object of `class` throws the `LogicException` of
/// `NonSerializableTrait`.
#[track_caller]
pub fn assert_never_unserialized(class: &'static str) {
    let mut classes = Classes::new();
    allow_classes(&mut classes);
    let message = format!("{class} should never be unserialized");
    assert_unserialize_throws(&classes, &serialized_object(class, &[]), &message);
}

/// The same for a class that extends one of the package.
#[track_caller]
pub fn assert_subclass_never_unserialized(class: &'static str) {
    let mut classes = Classes::new();
    allow_class(&mut classes, class);
    let message = format!("{class} should never be unserialized");
    assert_unserialize_throws(&classes, &serialized_object(class, &[]), &message);
}

/// `self::serializedObjectWithProperties($class, $properties)`: the values
/// are serialized.
pub fn serialized_object(class: &str, properties: &[(&str, String)]) -> String {
    let mut body = String::new();
    for (name, value) in properties {
        write!(body, "s:{}:\"{name}\";{value}", name.len()).unwrap();
    }
    let count = properties.len();
    format!("O:{}:\"{class}\":{count}:{{{body}}}", class.len())
}

/// `unserialize($data)` throws a `LogicException`.
#[track_caller]
pub fn assert_unserialize_throws(classes: &Classes, data: &str, message: &str) {
    let constants = Registry::default();
    let result = Unserializer::new(classes, &constants).unserialize(data.as_bytes());
    let thrown = result.unwrap_err();
    assert_eq!(thrown.class, "LogicException");
    assert_eq!(thrown.message, message);
}
