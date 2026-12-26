//! Port of PrepareBodyMiddleware.php: adds the `Content-Type`,
//! `Content-Length`, `Transfer-Encoding` and `Expect` headers a request
//! body needs.
//!
//! Upstream: guzzlehttp/guzzle src/PrepareBodyMiddleware.php

use std::fmt;

use guzzle_promises::exception::Throws;
use guzzle_psr7::utils::{ModifyRequestChanges, modify_request};
use guzzle_psr7::{Request, mime_type};
use php2rs_compatibility_tools::value::{PhpArray, PhpObject, PhpString, Thrown, Value, numeric};
use psr_http_message::MessageInterface;

use crate::handler::request_framing::RequestFraming;
use crate::non_serializable_trait::serialize_exception;
use crate::php::{self, Invokable, as_request, from_thrown, get, request_value, to_thrown};

/// `GuzzleHttp\PrepareBodyMiddleware`.
pub struct PrepareBodyMiddleware {
    next_handler: Value,
}

impl PrepareBodyMiddleware {
    /// `GuzzleHttp\PrepareBodyMiddleware`.
    pub const CLASS: &'static str = "GuzzleHttp\\PrepareBodyMiddleware";

    /// `new PrepareBodyMiddleware($nextHandler)`.
    pub const fn new(next_handler: Value) -> Self {
        Self { next_handler }
    }

    /// `$middleware($request, $options)`.
    pub fn invoke(&self, request: &Value, options: &PhpArray) -> Throws<Value> {
        let call = |request: Value| {
            php::call(
                &self.next_handler,
                &[request, Value::Array(options.clone())],
            )
        };
        let Some(typed) = as_request(request) else {
            return call(request.clone());
        };
        let body_size = RequestFraming::body_size(typed)?;
        if body_size == Some(0) {
            return call(request.clone());
        }
        let mut set_headers = PhpArray::new();
        if !typed.has_header(b"Content-Type")
            && let Value::String(uri) = typed.get_body().get_metadata(Some(b"uri"))
            && Value::String(uri.clone()).is_truthy()
            && let Some(mime) = mime_type::from_filename(uri.as_bytes())
        {
            set_headers.insert("Content-Type", Value::String(PhpString::from(mime)));
        }
        if !typed.has_header(b"Content-Length") && !typed.has_header(b"Transfer-Encoding") {
            if let Some(size) = body_size {
                set_headers.insert("Content-Length", Value::from(size.to_string()));
            } else if typed.get_protocol_version().as_bytes() == b"1.1" {
                set_headers.insert("Transfer-Encoding", Value::from("chunked"));
            }
        }
        add_expect_header(typed, options, &mut set_headers, body_size);
        let changes = if set_headers.is_empty() {
            ModifyRequestChanges::new()
        } else {
            ModifyRequestChanges::new().with("set_headers", set_headers)
        };
        let modified: Request = modify_request(typed, changes).map_err(from_thrown)?;
        call(request_value(modified))
    }
}

fn add_expect_header(
    request: &Request,
    options: &PhpArray,
    set_headers: &mut PhpArray,
    body_size: Option<i64>,
) {
    if request.has_header(b"Expect") {
        return;
    }
    let expect = get(options, "expect").cloned().unwrap_or_default();
    if matches!(expect, Value::Bool(false)) || request.get_protocol_version().as_bytes() != b"1.1" {
        return;
    }
    if matches!(expect, Value::Bool(true)) {
        set_headers.insert("Expect", Value::from("100-Continue"));
        return;
    }
    let expect = match &expect {
        Value::Null => 1_048_576,
        Value::Int(i) => *i,
        other => other
            .to_php_string()
            .map_or(0, |s| numeric::string_to_int(s.as_bytes())),
    };
    let seekable = request.get_body().is_seekable();
    if body_size.is_none_or(|size| size >= expect) || !seekable {
        set_headers.insert("Expect", Value::from("100-Continue"));
    }
}

impl Invokable for PrepareBodyMiddleware {
    fn invoke(&self, arguments: &[Value]) -> Throws<Value> {
        let (request, options) = php::request_and_options(arguments)?;
        Self::invoke(self, &request, &options)
    }
}

impl PhpObject for PrepareBodyMiddleware {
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

impl fmt::Debug for PrepareBodyMiddleware {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PrepareBodyMiddleware")
            .finish_non_exhaustive()
    }
}
