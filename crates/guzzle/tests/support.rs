//! Shared fixtures of the tests.
//!
//! Upstream: none

use std::sync::Arc;

use guzzle::exception::{self, TransferException};
use guzzle_promises::exception::Exception;
use guzzle_psr7::{Request, Response};
use php_value::{PhpArray, Value};
use psr_http_message::{MessageInterface, RequestInterface, ResponseInterface};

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
