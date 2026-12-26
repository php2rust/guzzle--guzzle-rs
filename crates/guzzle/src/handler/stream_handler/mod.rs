//! Port of Handler/StreamHandler.php: sends each request with PHP's HTTP
//! stream wrapper, which php2rust-http-stream is.
//!
//! PHP 8.6's structured stream errors and TLS session API are not there,
//! as in PHP 8.4: the branches for them never run, and
//! [`StreamTlsSessionCache::is_supported`] is `false`.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/StreamHandler.php

mod context;
mod open;
mod proxy;
mod response;

use std::fmt;
#[expect(clippy::disallowed_types, reason = "every copy is the same handler")]
use std::sync::Arc;

use guzzle_promises::PromiseRef;
use guzzle_promises::create::rejection_for;
use guzzle_promises::exception::Throws;
use guzzle_psr7::utils::caseless_contains;
use guzzle_psr7::{Request, diagnostic_value};
use php2rs_compatibility_tools::value as php_value;
use php2rs_compatibility_tools::value::{PhpArray, PhpObject, Thrown, Value};
use psr_http_message::{MessageInterface as _, RequestInterface as _};

pub use self::context::{
    Notifications, add_default_tls_minimum, add_proxy_tls_maximum, apply_handler_options,
    array_replace_recursive, assert_tls_version_range_for_options, get_default_context,
    reject_crypto_groups,
};
pub use self::open::{
    assert_request_uri_supported, canonical_connection_host, replace_resolver, resolve_addresses,
    resolve_host,
};
pub use self::proxy::{ParsedProxy, apply_proxy, apply_proxy_tls, parse_proxy};
pub use self::response::{Transport, create_response_for};
use super::clock;
use super::curl_share_handle_state::CurlShareHandleState;
use super::request_framing::RequestFraming;
use super::stream_tls_session_cache::StreamTlsSessionCache;
use crate::exception::{
    NetworkClass, TRANSFER_EXCEPTION, TransferClass, TransferException, instance_of,
    invalid_argument,
};
use crate::non_serializable_trait::serialize_exception;
use crate::php::{self, Invokable, as_request, call, get, is_callable, isset, to_float, to_thrown};
use crate::transfer_stats::TransferStats;
use crate::{multiplexing, transport_sharing};

const KNOWN_CONSTRUCTOR_OPTIONS: [&str; 3] = [
    "max_host_connections",
    "max_total_connections",
    "transport_sharing",
];

/// Peers of the TLS session cache, as libcurl's share handle has.
const TLS_SESSION_CACHE_MAX_KEYS: i64 = 25;

// Each phrase has a space, which Psr7\Uri keeps out of the URL PHP quotes.
const CONNECTION_ERRORS: [&str; 13] = [
    "php_network_getaddresses: ",
    "gethostbyname failed",
    "Unable to connect to",
    "Connection refused",
    "No connection could be made because the target machine actively refused it",
    "connection attempt failed",
    "connect() failed",
    "Network is unreachable",
    "No route to host",
    "Host is unreachable",
    "Host is down",
    "Cannot connect to HTTPS server through proxy",
    "Failed to enable crypto",
];

/// The `connect()` errors after which the next address is tried.
const ADDRESS_ERRORS: [&str; 6] = [
    "Connection refused",
    "No connection could be made because the target machine actively refused it",
    "Network is unreachable",
    "No route to host",
    "Host is unreachable",
    "Host is down",
];

const CONNECT_TIMEOUT_ERRORS: [&str; 4] = [
    "Connection timed out",
    "Operation timed out",
    "SSL: Handshake timed out",
    "did not properly respond after a period of time",
];

const NETWORK_ERRORS: [&str; 4] = [
    "HTTP request failed!",
    "SSL: Connection reset by peer",
    "SSL: Broken pipe",
    "unexpected eof while reading",
];

/// Structured error codes of PHP 8.6 that mean the connection broke.
const STRUCTURED_NETWORK_ERROR_CODES: [&str; 1] = ["NetworkSendFailed"];

/// Structured error codes of PHP 8.6 that mean there was no connection.
const STRUCTURED_CONNECTION_ERROR_CODES: [&str; 1] = ["SslNotSupported"];

/// The idle timeout in milliseconds without the `read_timeout` option:
/// PHP's default of `default_socket_timeout`, which is never read.
const DEFAULT_IDLE_TIMEOUT_MS: i64 = 60_000;

/// How many milliseconds before the deadline an open may end and still
/// count as timed out: PHP can end a wait a little early.
const TIMER_SLACK_MS: i64 = 50;

/// What a step of a transfer throws.
pub(super) enum Failure {
    /// What the `on_stats` callable threw, which goes on unchanged.
    Stats(Value),
    /// Any other exception.
    Thrown(Value),
}

impl From<Value> for Failure {
    fn from(exception: Value) -> Self {
        Self::Thrown(exception)
    }
}

type Step<T> = Result<T, Failure>;

/// `GuzzleHttp\Handler\StreamHandler`.
pub struct StreamHandler {
    transport_sharing_mode: &'static str,
    connection_caps_configured: bool,
}

impl StreamHandler {
    /// `GuzzleHttp\Handler\StreamHandler`.
    pub const CLASS: &'static str = "GuzzleHttp\\Handler\\StreamHandler";

    /// `new StreamHandler($options)`, with the options
    /// `max_host_connections`, `max_total_connections` (a cap only refuses
    /// the `stream` request option) and `transport_sharing`.
    ///
    /// # Errors
    ///
    /// The `InvalidArgumentException` for an unknown or invalid option.
    #[expect(clippy::disallowed_types, reason = "every copy is the same handler")]
    pub fn new(options: &PhpArray) -> Throws<Arc<Self>> {
        for name in options.keys() {
            let name = name.bytes();
            if !KNOWN_CONSTRUCTOR_OPTIONS
                .iter()
                .any(|known| known.as_bytes() == &*name)
            {
                let name = diagnostic_value::escape(&name);
                let message = format!("Invalid StreamHandler constructor option \"{name}\".");
                return Err(invalid_argument(message, 0, None));
            }
        }
        let sharing = get(options, "transport_sharing").unwrap_or(&Value::Null);
        let transport_sharing_mode =
            CurlShareHandleState::normalize_mode(sharing, "transport_sharing")?;

        let mut connection_caps_configured = false;
        for cap in ["max_host_connections", "max_total_connections"] {
            match get(options, cap) {
                None | Some(Value::Null) => {}
                Some(Value::Int(value)) if *value >= 1 => connection_caps_configured = true,
                Some(_) => {
                    let message = format!("{cap} must be a positive integer.");
                    return Err(invalid_argument(message, 0, None));
                }
            }
        }
        Ok(Arc::new(Self {
            transport_sharing_mode,
            connection_caps_configured,
        }))
    }

    /// `$handler($request, $options)`.
    ///
    /// # Errors
    ///
    /// Invalid options, requests the handler cannot send, what `on_stats`
    /// throws and any `\Error`; failed transfers reject the promise.
    pub fn invoke(&self, request: &Request, options: &PhpArray) -> Throws<PromiseRef> {
        if let Some(delay) = get(options, "delay").filter(|_| isset(options, "delay")) {
            #[expect(clippy::cast_possible_truncation, reason = "PHP's (int) cast")]
            clock::sleep((to_float(delay) * 1000.0) as i64);
        }
        check_multiplex(request, options)?;

        if !is_token(&request.get_method()) {
            return Err(request_exception(
                "HTTP method must be a valid HTTP token.",
                request,
            ));
        }
        check_protocol_version(request)?;

        let on_stats = get(options, "on_stats").filter(|_| isset(options, "on_stats"));
        if on_stats.is_some_and(|on_stats| !is_callable(on_stats)) {
            return Err(invalid_argument("on_stats must be callable", 0, None));
        }
        let start_time = on_stats.map(|_| clock::now());

        context::reject_unsupported_request_options(request, options)?;
        self.reject_streaming_with_connection_caps(options)?;
        self.assert_transport_sharing_supported()?;

        // The stream wrapper sends the bodies of HEAD requests, so their
        // framing is checked as any other.
        let framing = RequestFraming::analyze(&request.without_header(b"Expect"), true)?;
        let mut request = framing.request.clone();

        match self.send(&mut request, &framing, options, start_time) {
            Ok(promise) => Ok(promise),
            Err(Failure::Stats(exception)) => Err(exception),
            Err(Failure::Thrown(exception)) => {
                if instance_of(&exception, "InvalidArgumentException")
                    || !instance_of(&exception, "Exception")
                {
                    return Err(exception);
                }
                let exception = if instance_of(&exception, TRANSFER_EXCEPTION) {
                    exception
                } else {
                    let message = to_thrown(&exception).message;
                    TransferException::new(
                        TransferClass::Request,
                        message,
                        request.clone(),
                        0,
                        Some(exception),
                    )
                    .into_value()
                };
                let stats = Stats {
                    options,
                    request: &request,
                    start_time,
                };
                match stats.invoke(None, Some(&exception)) {
                    Err(Failure::Stats(e) | Failure::Thrown(e)) => Err(e),
                    Ok(()) => Ok(rejection_for(exception)),
                }
            }
        }
    }

    /// The `try` block of `__invoke()`.
    fn send(
        &self,
        request: &mut Request,
        framing: &RequestFraming,
        options: &PhpArray,
        start_time: Option<f64>,
    ) -> Step<PromiseRef> {
        assert_request_uri_supported(request, options)?;
        let body = framing.materialize()?;
        let method = request.get_method();
        let is_put_or_post = method.as_bytes() == b"PUT" || method.as_bytes() == b"POST";
        if framing.content_length.is_none() && (!body.is_empty() || is_put_or_post) {
            let length = Value::from(body.len().to_string());
            *request = request
                .with_header_value(b"Content-Length", &length)
                .map_err(php::from_thrown)?;
        }

        let opened = self.create_stream(request, options, body.as_bytes())?;
        let offset = php_value::stream::ftell(&opened.resource)
            .ok()
            .flatten()
            .unwrap_or(0);
        let stats = Stats {
            options,
            request,
            start_time,
        };
        response::create_response(&stats, opened, offset)
    }

    /// `rejectStreamingWithConnectionCaps($options)`.
    fn reject_streaming_with_connection_caps(&self, options: &PhpArray) -> Throws<()> {
        if self.connection_caps_configured && !php::empty(options, "stream") {
            let message = "Enabling the \"stream\" request option on a stream handler configured \
                           with the \"max_host_connections\" or \"max_total_connections\" option \
                           is not supported because streamed connections cannot be capped.";
            return Err(invalid_argument(message, 0, None));
        }
        Ok(())
    }

    /// `assertTransportSharingSupported()`.
    fn assert_transport_sharing_supported(&self) -> Throws<()> {
        if self.transport_sharing_mode == transport_sharing::PERSISTENT_REQUIRE {
            let message = "The \"transport_sharing\" option requires persistent transport \
                           sharing, which is only available through cURL share handles. The \
                           stream handler can only share handler-lifetime TLS sessions.";
            return Err(invalid_argument(message, 0, None));
        }
        if self.transport_sharing_mode == transport_sharing::HANDLER_REQUIRE
            && !StreamTlsSessionCache::is_supported()
        {
            let message = "The \"transport_sharing\" option requires handler-lifetime transport \
                           sharing, but the stream handler only supports it through TLS session \
                           resumption on PHP 8.6+ with the OpenSSL session API.";
            return Err(invalid_argument(message, 0, None));
        }
        Ok(())
    }

    /// `transportSharingRequested()`.
    fn transport_sharing_requested(&self) -> bool {
        self.transport_sharing_mode != transport_sharing::NONE
            && self.transport_sharing_mode != transport_sharing::PERSISTENT_REQUIRE
    }

    /// `transportSharingRequired()`.
    fn transport_sharing_required(&self) -> bool {
        self.transport_sharing_mode == transport_sharing::HANDLER_REQUIRE
    }

    /// `sessionCache()`: the handler's TLS session cache, `None` without
    /// sharing or without PHP 8.6's session API.
    #[doc(hidden)]
    pub fn session_cache(&self) -> Option<StreamTlsSessionCache> {
        if !self.transport_sharing_requested() || !StreamTlsSessionCache::is_supported() {
            return None;
        }
        StreamTlsSessionCache::new(TLS_SESSION_CACHE_MAX_KEYS).ok()
    }
}

/// The options, request and start time that `invokeStats()` reports.
pub(super) struct Stats<'a> {
    pub options: &'a PhpArray,
    pub request: &'a Request,
    pub start_time: Option<f64>,
}

impl Stats<'_> {
    /// `invokeStats($options, $request, $startTime, $response, $error)`.
    pub fn invoke(
        &self,
        response: Option<&guzzle_psr7::Response>,
        error: Option<&Value>,
    ) -> Step<()> {
        let Some(on_stats) =
            get(self.options, "on_stats").filter(|_| isset(self.options, "on_stats"))
        else {
            return Ok(());
        };
        let time = clock::now() - self.start_time.unwrap_or_default();
        let stats = TransferStats::new(
            self.request.clone(),
            response.cloned(),
            Some(time),
            error.cloned().unwrap_or_default(),
            PhpArray::new(),
        );
        call(on_stats, &[stats.into_value()]).map_err(Failure::Stats)?;
        Ok(())
    }
}

/// `new RequestException($message, $request)`.
pub(super) fn request_exception(
    message: impl Into<php_value::PhpString>,
    request: &Request,
) -> Value {
    TransferException::new(TransferClass::Request, message, request.clone(), 0, None).into_value()
}

/// The `multiplex` option: any `Multiplexing` constant, and none that
/// requires multiplexing.
fn check_multiplex(request: &Request, options: &PhpArray) -> Throws<()> {
    let multiplex = get(options, "multiplex").unwrap_or(&Value::Null);
    let known = [
        multiplexing::NONE,
        multiplexing::EAGER,
        multiplexing::WAIT,
        multiplexing::REQUIRE_EAGER,
        multiplexing::REQUIRE_WAIT,
    ];
    let name = match multiplex {
        Value::Null => return Ok(()),
        Value::String(name) => known
            .iter()
            .find(|known| known.as_bytes() == name.as_bytes()),
        _ => None,
    };
    let Some(name) = name else {
        let message = format!(
            "The \"multiplex\" option must be null or a GuzzleHttp\\Multiplexing::* constant; \
             received {}.",
            multiplex.debug_type()
        );
        return Err(invalid_argument(message, 0, None));
    };
    if [multiplexing::REQUIRE_EAGER, multiplexing::REQUIRE_WAIT].contains(name) {
        let message = "The stream handler cannot guarantee a multiplexed protocol; required \
                       multiplexing needs a cURL handler.";
        return Err(request_exception(message, request));
    }
    Ok(())
}

/// The protocol version: `1.0` or `1.1`.
fn check_protocol_version(request: &Request) -> Throws<()> {
    let version = request.get_protocol_version();
    let version = version.as_bytes();
    if version.is_empty() {
        let message = "HTTP protocol version must not be empty.";
        return Err(request_exception(message, request));
    }
    if !is_version_number(version) {
        let message = "HTTP protocol version must be a valid HTTP version number.";
        return Err(request_exception(message, request));
    }
    if version != b"1.0" && version != b"1.1" {
        let version = String::from_utf8_lossy(version);
        let message = format!("HTTP/{version} is not supported by the stream handler.");
        return Err(request_exception(message, request));
    }
    Ok(())
}

/// `/^\d+(?:\.\d+)?$/D`.
fn is_version_number(version: &[u8]) -> bool {
    let mut parts = version.splitn(2, |&byte| byte == b'.');
    let is_digits = |part: &[u8]| !part.is_empty() && part.iter().all(u8::is_ascii_digit);
    parts.next().is_some_and(is_digits) && parts.next().is_none_or(is_digits)
}

/// The pattern of an HTTP token: letters, digits and the marks below.
pub(super) fn is_token(name: &[u8]) -> bool {
    !name.is_empty()
        && name
            .iter()
            .all(|&byte| byte.is_ascii_alphanumeric() || b"'`#$%&*+.^_|~!-".contains(&byte))
}

fn contains_any(message: &[u8], phrases: &[&str]) -> bool {
    phrases
        .iter()
        .any(|phrase| caseless_contains(message, phrase.as_bytes()))
}

/// `isConnectTimeoutError($message)`.
#[doc(hidden)]
pub fn is_connect_timeout_error(message: &[u8]) -> bool {
    contains_any(message, &CONNECT_TIMEOUT_ERRORS)
}

/// `isConnectionError($message)`.
#[doc(hidden)]
pub fn is_connection_error(message: &[u8]) -> bool {
    contains_any(message, &CONNECTION_ERRORS)
}

/// `isAddressError($message)`: nothing was sent, and the next address may
/// answer.
#[doc(hidden)]
pub fn is_address_error(message: &[u8]) -> bool {
    // Reported on its own, the connect failed and nothing was sent.
    if !has_one_error(message) {
        return false;
    }
    // PHP 8.5 and older quote the URL in front of the reason, and the file
    // path follows it.
    let find = |text: &[u8], phrase: &[u8], from_end: bool| {
        let mut windows = text.windows(phrase.len());
        if from_end {
            windows.rposition(|window| window == phrase)
        } else {
            windows.position(|window| window == phrase)
        }
    };
    let start = find(message, b"open stream: ", true).unwrap_or(0);
    let reason = &message[start..];
    find(reason, b"; [file] ", false)
        .is_some_and(|end| contains_any(&reason[..end], &ADDRESS_ERRORS))
}

/// Whether `createResource()` reports one error.
fn has_one_error(message: &[u8]) -> bool {
    let errors = message.windows(9).filter(|window| window == b"[message]");
    errors.count() == 1
}

/// `isSendError($message)`: a failed write means a connection was there.
#[doc(hidden)]
pub fn is_send_error(message: &[u8]) -> bool {
    caseless_contains(message, b"bytes failed with errno=")
}

/// `isNetworkError($message)`.
#[doc(hidden)]
pub fn is_network_error(message: &[u8]) -> bool {
    contains_any(message, &NETWORK_ERRORS)
}

/// `isNoResponseError($message)`: PHP names no cause for the missing
/// response.
#[doc(hidden)]
pub fn is_no_response_error(message: &[u8]) -> bool {
    has_one_error(message) && caseless_contains(message, b"HTTP request failed!")
}

fn has_stream_error_code(stream_error_codes: &[&str], codes: &[&str]) -> bool {
    stream_error_codes.iter().any(|code| codes.contains(code))
}

/// `createStreamFailureException($message, $request, $previous,
/// $streamErrorCodes)`: the exception for a failed stream, by its message.
#[doc(hidden)]
pub fn create_stream_failure_exception(
    message: &[u8],
    request: &Request,
    previous: Value,
    stream_error_codes: &[&str],
) -> Value {
    let network = |class| {
        TransferException::network(class, message, request.clone(), Some(previous.clone()))
            .into_value()
    };
    if is_send_error(message)
        || has_stream_error_code(stream_error_codes, &STRUCTURED_NETWORK_ERROR_CODES)
    {
        return if is_connect_timeout_error(message) {
            network(NetworkClass::NetworkTimeout)
        } else {
            network(NetworkClass::Network)
        };
    }
    if is_connect_timeout_error(message) {
        return network(NetworkClass::ConnectTimeout);
    }
    if has_stream_error_code(stream_error_codes, &STRUCTURED_CONNECTION_ERROR_CODES)
        || is_connection_error(message)
    {
        return network(NetworkClass::Connect);
    }
    if is_network_error(message) {
        return network(NetworkClass::Network);
    }
    TransferException::new(
        TransferClass::Request,
        message,
        request.clone(),
        0,
        Some(previous),
    )
    .into_value()
}

impl Invokable for StreamHandler {
    fn invoke(&self, arguments: &[Value]) -> Throws<Value> {
        let (request, options) = php::request_and_options(arguments)?;
        let Some(request) = as_request(&request) else {
            return Ok(Value::Null);
        };
        Self::invoke(self, request, &options).map(|promise| promise.to_value())
    }
}

impl PhpObject for StreamHandler {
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
        if !name.eq_ignore_ascii_case("__invoke") {
            return None;
        }
        Some(Invokable::invoke(self, arguments).map_err(|e| to_thrown(&e)))
    }
}

impl fmt::Debug for StreamHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamHandler")
            .field("transport_sharing_mode", &self.transport_sharing_mode)
            .field(
                "connection_caps_configured",
                &self.connection_caps_configured,
            )
            .finish()
    }
}
