//! Port of Handler/EasyHandle.php: a curl handle and the data of its
//! transfer.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/EasyHandle.php

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use guzzle_promises::exception::Throws;
use guzzle_psr7::utils::caseless_contains;
use guzzle_psr7::{HttpFactory, Request, Response};
use php2rs_compatibility_tools::curl::CurlHandle;
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Value};
use psr_http_factory::ResponseFactoryInterface;
use psr_http_message::{MessageInterface as _, RequestInterface as _, Stream};

use super::header_processor::{self, ParsedHeaders};
use crate::exception::{ResponseClass, TransferException, instance_of, invalid_argument};
use crate::php::{as_response, error, from_thrown, get, isset, lock, to_thrown};
use crate::request_options;

/// `GuzzleHttp\Handler\EasyHandle`.
#[expect(
    clippy::struct_excessive_bools,
    reason = "upstream's public properties, each a fact about the transfer"
)]
#[derive(Clone)]
pub struct EasyHandle {
    /// `$handle`; `None` when it has been released ([`Self::handle`]).
    pub handle: Option<CurlHandle>,
    /// `$sink`: where the response body goes; `None` until it is set.
    pub sink: Option<Stream>,
    /// `$request`.
    pub request: Request,
    /// `$headers`: the header lines received so far.
    pub headers: Vec<PhpString>,
    /// `$trailers`: the valid trailer lines, kept for `on_trailers` only.
    pub trailers: Vec<PhpString>,
    /// `$usesPipewait`: `CURLOPT_PIPEWAIT` is set.
    pub uses_pipewait: bool,
    /// `$requestsHttp2Upgrade`: libcurl asks for a cleartext HTTP/2 upgrade.
    pub requests_http2_upgrade: bool,
    /// `$sendsBody`.
    pub sends_body: bool,
    /// `$deferredSettled`: the multi handler has settled the promise.
    pub deferred_settled: bool,
    /// `$response`.
    pub response: Option<Response>,
    /// `$clearedResponse`: the response that a later header block replaced.
    pub cleared_response: Option<Response>,
    /// `$responseAttempt`: libcurl's redirect time at the end of the
    /// response's headers.
    pub response_attempt: Option<f64>,
    /// `$options`.
    pub options: PhpArray,
    /// `$errno`.
    pub errno: i64,
    /// `$interrupted`: an exception came out of `curl_exec()`.
    pub interrupted: bool,
    /// `$effectiveProxy`: the `CURLOPT_PROXY` of the handle.
    pub effective_proxy: Option<PhpString>,
    /// `$proxyTunnelSignature`: keeps connections through different proxy
    /// tunnels apart.
    pub proxy_tunnel_signature: Option<PhpString>,
    /// `$progressAborted`: the progress callback asked for it.
    pub progress_aborted: bool,
    /// `$bodyRewindSkipped`: libcurl sent the body again without a rewind.
    pub body_rewind_skipped: bool,
    /// `$bodyRewindPending`: libcurl may still want to rewind the body.
    pub body_rewind_pending: bool,
    /// `$sinkWriteIncomplete`: the sink took another number of bytes.
    pub sink_write_incomplete: bool,
    /// `$responseBodyBytes`: how many bytes the sink took.
    pub response_body_bytes: i64,
    /// What was thrown while libcurl ran.
    pub failures: Failures,
}

impl fmt::Debug for EasyHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EasyHandle")
            .field("handle", &self.handle)
            .field("errno", &self.errno)
            .finish_non_exhaustive()
    }
}

/// An [`EasyHandle`] that its factory, its handler and the callbacks of
/// its transfer share. Nobody holds the lock while code of the caller
/// runs.
#[expect(
    clippy::disallowed_types,
    reason = "upstream passes the object around: every copy is the same handle"
)]
#[derive(Debug, Clone)]
pub struct EasyRef(Arc<Mutex<EasyHandle>>);

impl EasyRef {
    /// Shares a handle.
    #[expect(clippy::disallowed_types, reason = "see the type")]
    pub fn new(easy: EasyHandle) -> Self {
        Self(Arc::new(Mutex::new(easy)))
    }

    /// The handle, for this thread.
    pub fn lock(&self) -> MutexGuard<'_, EasyHandle> {
        lock(&self.0)
    }

    /// A reference for the callbacks that the curl handle keeps, which must
    /// not keep the curl handle in turn.
    pub(crate) fn downgrade(&self) -> WeakEasy {
        #[expect(clippy::disallowed_types, reason = "see the type")]
        WeakEasy(Arc::downgrade(&self.0))
    }
}

/// What [`EasyRef::downgrade`] gives.
#[derive(Debug, Clone)]
pub(crate) struct WeakEasy(Weak<Mutex<EasyHandle>>);

impl WeakEasy {
    /// Runs `f` with the handle; `None` when nobody uses it any more.
    pub fn with<T>(&self, f: impl FnOnce(&mut EasyHandle) -> T) -> Option<T> {
        self.0.upgrade().map(|easy| f(&mut lock(&easy)))
    }
}

/// The exception properties of [`EasyHandle`].
#[derive(Debug, Clone, Default)]
pub struct Failures {
    /// `$onHeadersException`.
    pub on_headers: Option<Value>,
    /// `$progressException`.
    pub progress: Option<Value>,
    /// `$createResponseException`.
    pub create_response: Option<Value>,
    /// `$responseHeaderException`.
    pub response_header: Option<Value>,
    /// `$bodyReadTimeoutException`.
    pub body_read_timeout: Option<Value>,
    /// `$bodyRewindTimeoutException`.
    pub body_rewind_timeout: Option<Value>,
    /// `$bodyRewindException`.
    pub body_rewind: Option<Value>,
    /// `$bodyReadException`.
    pub body_read: Option<Value>,
    /// `$sinkWriteTimeoutException`.
    pub sink_write_timeout: Option<Value>,
    /// `$sinkWriteException`.
    pub sink_write: Option<Value>,
    /// `$responseBodySizeException`.
    pub response_body_size: Option<Value>,
}

impl EasyHandle {
    /// `new EasyHandle()` with its `$request`.
    pub fn new(request: Request) -> Self {
        Self {
            handle: None,
            sink: None,
            request,
            headers: Vec::new(),
            trailers: Vec::new(),
            uses_pipewait: false,
            requests_http2_upgrade: false,
            sends_body: false,
            deferred_settled: false,
            response: None,
            cleared_response: None,
            response_attempt: None,
            options: PhpArray::new(),
            errno: 0,
            interrupted: false,
            effective_proxy: None,
            proxy_tunnel_signature: None,
            progress_aborted: false,
            body_rewind_skipped: false,
            body_rewind_pending: false,
            sink_write_incomplete: false,
            response_body_bytes: 0,
            failures: Failures::default(),
        }
    }

    /// `$easy->handle`, which throws once it has been released.
    pub fn handle(&self) -> Throws<&CurlHandle> {
        self.handle.as_ref().ok_or_else(|| {
            let message = "The EasyHandle has been released";
            error("BadMethodCallException", message)
        })
    }

    /// `createResponse()`: makes the response of the header lines. An interim
    /// response gives none.
    pub fn create_response(&mut self) -> Throws<()> {
        self.response = None;
        self.response_body_bytes = 0;
        self.failures.response_body_size = None;
        self.failures.response_header = None;

        let ParsedHeaders {
            version,
            status,
            reason,
            mut headers,
        } = header_processor::parse_headers(&self.headers)?;
        let normalized = header_processor::normalize_header_keys(&headers);
        let find = |name: &str| {
            let key = normalized.get(&Key::from(name))?.to_php_string()?;
            Some(Key::from_bytes(key.as_bytes()))
        };

        // A 101 to h2c answers the upgrade that libcurl itself asked for;
        // any other 101 is the end of the HTTP exchange
        let upgrades_to_http2 = self.requests_http2_upgrade
            && find("upgrade").is_some_and(|key| {
                let values = headers.get(&key).map(joined);
                values.is_some_and(|values| caseless_contains(&values, b"h2c"))
            });
        if status < 200 && (status != 101 || upgrades_to_http2) {
            return Ok(());
        }

        let method = self.request.get_method();
        let framing =
            header_processor::validate_response_framing(method.as_bytes(), status, &headers)
                .and_then(|length| {
                    let length = length.as_ref().map(PhpString::as_bytes);
                    header_processor::assert_content_length_within_platform_limit(length)
                });
        let framing_failure = match framing {
            Err(e) if !instance_of(&e, "RuntimeException") => return Err(e),
            framing => framing.err(),
        };

        let decodes = get(&self.options, request_options::DECODE_CONTENT)
            .is_some_and(|decode| !matches!(decode, Value::Bool(false)));
        if framing_failure.is_none() && decodes && find("content-encoding").is_some() {
            let encoding = header_processor::remove_header(b"Content-Encoding", &mut headers);
            let encoding = PhpArray::list(encoding.into_iter().map(Value::String));
            headers.insert("x-encoded-content-encoding", Value::Array(encoding));
            let length = header_processor::remove_header(b"Content-Length", &mut headers);
            if !length.is_empty() {
                let length = PhpArray::list(length.into_iter().map(Value::String));
                headers.insert("x-encoded-content-length", Value::Array(length));
            }
        }

        let reason = reason.unwrap_or_default();
        let mut response = new_response(&self.options, status, &reason)?
            .with_protocol_version(version.as_bytes())
            .map_err(from_thrown)?;
        for (name, value) in headers.iter() {
            response = response
                .with_added_header_value(&name.bytes(), value)
                .map_err(from_thrown)?;
        }
        let sink = self.sink.clone().ok_or_else(|| {
            let message = "Typed property GuzzleHttp\\Handler\\EasyHandle::$sink must not be \
                           accessed before initialization";
            error("Error", message)
        })?;
        let response = response.with_body(sink).map_err(from_thrown)?;
        self.response = Some(response.clone());

        self.failures.response_header = framing_failure.map(|failure| {
            let class = if instance_of(&failure, "OverflowException") {
                ResponseClass::Response
            } else {
                ResponseClass::ResponseTransfer
            };
            let message = to_thrown(&failure).message;
            let request = self.request.clone();
            TransferException::response(class, message, request, response, Some(failure))
                .into_value()
        });
        Ok(())
    }
}

/// `implode(',', $values)`.
fn joined(values: &Value) -> Vec<u8> {
    let Value::Array(values) = values else {
        return Vec::new();
    };
    let values: Vec<_> = values.values().filter_map(Value::to_php_string).collect();
    let values: Vec<_> = values.iter().map(PhpString::as_bytes).collect();
    values.join(&b","[..])
}

/// `createResponse($status, $reason)` of the `response_factory`.
fn new_response(options: &PhpArray, status: i64, reason: &PhpString) -> Throws<Response> {
    let factory = get(options, request_options::RESPONSE_FACTORY)
        .filter(|_| isset(options, request_options::RESPONSE_FACTORY));
    let Some(factory) = factory else {
        let response = HttpFactory::new().create_response(status, Some(reason.as_bytes()));
        return response.map_err(from_thrown);
    };
    let interface = "Psr\\Http\\Message\\ResponseFactoryInterface";
    let arguments = [Value::Int(status), Value::String(reason.clone())];
    let response = match factory {
        Value::Object(factory) if factory.instance_of(interface) => {
            factory.call_method("createResponse", &arguments)
        }
        _ => None,
    };
    let Some(response) = response else {
        let option = request_options::RESPONSE_FACTORY;
        let message = format!("{option} must be an instance of {interface}");
        return Err(invalid_argument(message, 0, None));
    };
    let response = response.map_err(from_thrown)?;
    as_response(&response).cloned().ok_or_else(|| {
        let message = "only guzzle-psr7's Response is supported as a response";
        error("LogicException", message)
    })
}
