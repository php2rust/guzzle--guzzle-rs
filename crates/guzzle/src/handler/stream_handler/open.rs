//! The part of StreamHandler.php that opens the stream: `createStream()`,
//! `createResource()`, `readResponseHeaders()`, `resolveHost()` and the
//! checks of the request URI.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/StreamHandler.php

use std::cell::{Cell, RefCell};
use std::net::ToSocketAddrs as _;
#[expect(
    clippy::disallowed_types,
    reason = "a flag and a resolver have several owners"
)]
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use guzzle_promises::exception::Throws;
use guzzle_psr7::error_scope::ErrorScope;
use guzzle_psr7::{Request, diagnostic_value};
use php2rs_compatibility_tools::http_stream as php_http_stream;
use php2rs_compatibility_tools::http_stream::{Ini, Notifier};
use php2rs_compatibility_tools::value::net::{inet_ntop, validate_ip};
use php2rs_compatibility_tools::value::stream::{
    Resource, StreamError, fclose, ftell, stream_context_create, stream_get_line,
    stream_get_meta_data, stream_set_timeout,
};
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Value};
use psr_http_message::{MessageInterface as _, RequestInterface as _, Uri as PsrUri, UriInterface};

use super::context::{self, Notifications, PROGRESS_CALLBACK_EXCEPTION};
use super::{
    DEFAULT_IDLE_TIMEOUT_MS, StreamHandler, TIMER_SLACK_MS, create_stream_failure_exception,
    is_address_error, is_no_response_error, proxy, request_exception,
};
use crate::exception::{
    NetworkClass, TRANSFER_EXCEPTION, TransferClass, TransferException, instance_of,
    invalid_argument,
};
use crate::handler::{clock, header_processor, host_validator, protocols, timeout, uri_diagnostic};
use crate::host_identity;
use crate::php::{empty, error, from_thrown, get, is_callable, isset, to_thrown};

/// The context timeout, in seconds, for transfers without a limit.
const NO_TIMEOUT: i64 = 31_536_000;

thread_local! {
    /// `self::$fromBlankDepth`: the transfers opening now, which share the
    /// `from` setting.
    static FROM_BLANK_DEPTH: Cell<u32> = const { Cell::new(0) };
    /// `self::$fromToRestore`: `None` for `false`.
    #[expect(
        clippy::option_option,
        reason = "ini_get() can say that there is no setting"
    )]
    static FROM_TO_RESTORE: RefCell<Option<Option<Vec<u8>>>> = const { RefCell::new(None) };
}

/// The stream `createStream()` opened, the header lines of the response,
/// and the deadline of the `timeout` option.
pub(super) struct Opened {
    pub resource: Resource,
    pub headers: Vec<PhpString>,
    pub deadline: Option<f64>,
}

/// `$timeout / 1000`: an int when it divides, else a float.
pub(super) fn seconds_of(milliseconds: i64) -> Value {
    if milliseconds % 1000 == 0 {
        Value::Int(milliseconds / 1000)
    } else {
        #[expect(clippy::cast_precision_loss, reason = "PHP's int / int")]
        Value::Float(milliseconds as f64 / 1000.0)
    }
}

fn milliseconds_option(options: &PhpArray, name: &str, default: i64) -> Throws<i64> {
    let value = get(options, name).filter(|_| isset(options, name));
    value.map_or(Ok(default), |value| timeout::to_milliseconds(value, name))
}

impl StreamHandler {
    /// `createStream($request, $options, $body, &$deadline, &$headers)`.
    #[expect(clippy::too_many_lines, reason = "upstream's method, in its order")]
    #[expect(
        clippy::disallowed_types,
        reason = "the progress callback reads the flag that this method changes"
    )]
    pub(super) fn create_stream(
        &self,
        request: &Request,
        options: &PhpArray,
        body: &[u8],
    ) -> Throws<Opened> {
        // SSL is verified by default.
        let mut options = options.clone();
        if !isset(&options, "verify") {
            options.insert("verify", Value::Bool(true));
        }

        let mut params = Notifications::default();
        let mut context = context::get_default_context(request, body)?;
        let mut custom_ssl_context = PhpArray::new();

        if get(&options, "on_headers")
            .filter(|_| isset(&options, "on_headers"))
            .is_some_and(|on_headers| !is_callable(on_headers))
        {
            return Err(invalid_argument("on_headers must be callable", 0, None));
        }

        let idle_timeout = milliseconds_option(&options, "read_timeout", DEFAULT_IDLE_TIMEOUT_MS)?;
        let mut timeout = milliseconds_option(&options, "timeout", 0)?;

        context::assert_tls_version_range_for_options(request, &options)?;
        let wrap_progress_failures = Arc::new(AtomicBool::new(true));
        context::apply_handler_options(
            request,
            &mut context,
            &options,
            &mut params,
            &wrap_progress_failures,
        )?;

        // The proxy option first, then the environment, so that a proxy of
        // the environment applies without the option too.
        let proxy = get(&options, "proxy").unwrap_or(&Value::Null);
        proxy::apply_proxy(request, &mut context, proxy)?;
        proxy::apply_proxy_tls(request, &mut context, &options)?;

        context::reject_crypto_groups(request, &options)?;

        if let Some(stream_context) =
            get(&options, "stream_context").filter(|_| isset(&options, "stream_context"))
        {
            let Value::Array(stream_context) = stream_context else {
                return Err(invalid_argument("stream_context must be an array", 0, None));
            };
            context::reject_conflicting_stream_context_options(stream_context)?;
            context::reject_unsupported_stream_context_options(stream_context)?;
            context = context::array_replace_recursive(&context, stream_context);
            if let Some(Value::Array(ssl)) = get(stream_context, "ssl") {
                custom_ssl_context = ssl.clone();
            }
        }

        context::add_default_tls_minimum(request, &mut context);
        context::add_proxy_tls_maximum(request, &mut context)?;

        self.apply_tls_session_resumption(request, &context, &custom_ssl_context)?;

        // With "request_fulluri" PHP sends the URI as it is given.
        let mut uri = resolve_host(request)?
            .with_user_info(b"", None)
            .map_err(from_thrown)?;

        // PHP connects to the proxy when there is one.
        let proxy = match context::lookup(&context, "http", "proxy") {
            Some(Value::String(proxy)) => split_proxy(proxy.as_bytes()),
            _ => None,
        };
        let host = uri.get_host();
        let connects_to = proxy
            .as_ref()
            .map_or(host.as_bytes(), |(_, host, _)| host.as_slice());
        let mut addresses = resolve_addresses(request, &options, connects_to)?.into_iter();

        let mut deadline = None;
        let (resource, headers) = loop {
            match (addresses.next(), &proxy) {
                (Some(address), Some((before, host, after))) => {
                    let url = [before.as_slice(), address.as_bytes(), after].concat();
                    let url = Value::String(PhpString::from(url));
                    context::set(&mut context, "http", "proxy", url);
                    // PHP would check a TLS proxy against the address.
                    if uri.get_scheme().as_bytes() != b"https" {
                        let name = host.as_slice();
                        let end = name.iter().rposition(|&byte| byte != b'.');
                        let name = &name[..end.map_or(0, |end| end + 1)];
                        let name = Value::String(PhpString::from(name));
                        context::set(&mut context, "ssl", "peer_name", name);
                    }
                }
                (Some(address), None) => {
                    uri = uri.with_host(address.as_bytes()).map_err(from_thrown)?;
                }
                (None, _) => {}
            }

            let attempt = Attempt {
                request,
                uri: &uri,
                notifier: params.notifier(),
                idle_timeout,
                timeout,
                has_next_address: addresses.len() > 0,
            };
            if let Some(opened) = attempt.open_stream(&mut context, &mut deadline)? {
                break opened;
            }

            // Like PHP's own loop, the next address gets what is left.
            if let Some(deadline) = deadline {
                #[expect(clippy::cast_possible_truncation, reason = "PHP's (int) cast")]
                let left = ((deadline - clock::now()) * 1000.0) as i64;
                timeout = left.max(1);
            }
        };

        // The caller reads a streamed body and gets what the callback throws.
        wrap_progress_failures.store(empty(&options, "stream"), Ordering::Relaxed);

        Ok(Opened {
            resource,
            headers,
            deadline,
        })
    }
}

/// `~^(.+://)(\[.+\]|[^:/]+)(.*)$~D`: what stands before the host of a proxy,
/// the host, and what follows it.
fn split_proxy(proxy: &[u8]) -> Option<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    if proxy.contains(&b'\n') {
        return None;
    }
    let start = proxy.windows(3).rposition(|window| window == b"://")? + 3;
    if start == 3 {
        return None;
    }
    let rest = &proxy[start..];
    let bracket = rest.iter().rposition(|&byte| byte == b']');
    let end = match bracket.filter(|&end| rest.starts_with(b"[") && end > 1) {
        Some(end) => end + 1,
        None => rest
            .iter()
            .position(|byte| b":/".contains(byte))
            .unwrap_or(rest.len()),
    };
    if end == 0 {
        return None;
    }
    Some((
        proxy[..start].to_vec(),
        rest[..end].to_vec(),
        rest[end..].to_vec(),
    ))
}

/// The arguments of `openStream()` that it does not change.
struct Attempt<'a> {
    request: &'a Request,
    uri: &'a PsrUri,
    notifier: Option<Notifier>,
    idle_timeout: i64,
    timeout: i64,
    has_next_address: bool,
}

impl Attempt<'_> {
    /// `openStream()`: opens the stream and reads the response headers.
    /// `None` when PHP could not connect and another address is left.
    fn open_stream(
        &self,
        context: &mut PhpArray,
        deadline: &mut Option<f64>,
    ) -> Throws<Option<(Resource, Vec<PhpString>)>> {
        let (idle_timeout, timeout) = (self.idle_timeout, self.timeout);
        // The context timeout bounds connecting and the gaps of the header
        // phase: the idle timeout, or the deadline when that is lower. It is
        // always there, so default_socket_timeout is never read.
        let http_timeout = if timeout > 0 && (idle_timeout <= 0 || timeout < idle_timeout) {
            seconds_of(timeout)
        } else if idle_timeout > 0 {
            seconds_of(idle_timeout)
        } else {
            // PHP only tries one address with -1.
            Value::Int(NO_TIMEOUT)
        };
        context::set(context, "http", "timeout", http_timeout);

        // PHP 8.4 has no structured stream errors: no error handler.
        let context_resource = create_resource(
            || {
                stream_context_create(context)
                    .map(Some)
                    .map_err(from_thrown)
            },
            None,
        )?;

        let mut failed_to_open = false;
        let opened = create_resource(
            || {
                let opened = self.open(&context_resource, deadline)?;
                failed_to_open = opened.is_none();
                Ok(opened)
            },
            Some(&**self.uri),
        );
        let e = match opened {
            Ok(opened) => return Ok(Some(opened)),
            Err(e) => e,
        };
        let request = self.request.clone();
        if instance_of(&e, PROGRESS_CALLBACK_EXCEPTION) {
            let message = "An error was encountered during the progress event";
            let class = TransferClass::Request;
            let previous = to_thrown(&e).previous.map(|thrown| from_thrown(*thrown));
            return Err(TransferException::new(class, message, request, 0, previous).into_value());
        }
        if instance_of(&e, TRANSFER_EXCEPTION) || !instance_of(&e, "RuntimeException") {
            return Err(e);
        }

        let message = to_thrown(&e).message;
        let message = message.as_bytes();
        // PHP does not say why no response came, so only the deadline makes
        // it a timeout.
        #[expect(clippy::cast_precision_loss, reason = "PHP's int / int")]
        let slack = TIMER_SLACK_MS as f64 / 1000.0;
        if is_no_response_error(message)
            && deadline.is_some_and(|deadline| clock::now() >= deadline - slack)
        {
            let message = "Timed out while receiving the response headers";
            let class = NetworkClass::NetworkTimeout;
            return Err(TransferException::network(class, message, request, Some(e)).into_value());
        }

        // What a callback throws during the open is not a failed connect,
        // and no address is tried past the deadline.
        if self.has_next_address
            && failed_to_open
            && is_address_error(message)
            && deadline.is_none_or(|deadline| clock::now() < deadline)
        {
            return Ok(None);
        }
        Err(create_stream_failure_exception(message, &request, e, &[]))
    }

    /// The callable of `createStream()` that `createResource()` runs: `fopen()`
    /// with the `from` setting blanked, then the header blocks after it.
    fn open(
        &self,
        context: &Resource,
        deadline: &mut Option<f64>,
    ) -> Throws<Option<(Resource, Vec<PhpString>)>> {
        #[expect(clippy::cast_precision_loss, reason = "PHP's int / int")]
        let seconds = self.timeout as f64 / 1000.0;
        if deadline.is_none() {
            *deadline = (self.timeout > 0).then(|| clock::now() + seconds);
        }

        // The from setting is blanked for the transfer, so that ambient
        // configuration cannot leak into a From header. Overlapping transfers
        // share it: only the first saves it, only the last restores it.
        let ini = php_http_stream::ini();
        let ini_from = if ini.from.as_deref().is_some_and(|from| !from.is_empty()) {
            let blanked = Ini {
                from: Some(Vec::new()),
                ..ini
            };
            php_http_stream::set_ini(blanked).from
        } else {
            None
        };
        if FROM_BLANK_DEPTH.replace(FROM_BLANK_DEPTH.get() + 1) == 0 {
            FROM_TO_RESTORE.set(ini_from.map(Some));
        }
        let url = self.uri.with_fragment(b"").to_php_string();
        let opened =
            php_http_stream::fopen(url.as_bytes(), b"r", Some(context), self.notifier.as_ref());
        let depth = FROM_BLANK_DEPTH.get().saturating_sub(1);
        FROM_BLANK_DEPTH.set(depth);
        if depth == 0
            && let Some(from) = FROM_TO_RESTORE.take()
        {
            php_http_stream::set_ini(Ini {
                from,
                ..php_http_stream::ini()
            });
        }

        let resource = match opened {
            Ok(Some(resource)) => resource,
            Ok(None) => return Ok(None),
            Err(StreamError::Thrown(thrown)) => return Err(from_thrown(thrown)),
            Err(StreamError::Unsupported(what)) => {
                let message =
                    format!("php2rust-http-stream cannot open this URL as PHP does: {what}");
                return Err(error("LogicException", message));
            }
        };

        // PHP's wrapper takes the end of the stream for the end of the head.
        if meta_flag(&resource, "eof")? {
            let message =
                "The connection closed before a complete response header block was received";
            let request = self.request.clone();
            return Err(
                TransferException::network(NetworkClass::Network, message, request, None)
                    .into_value(),
            );
        }

        // Any further header blocks are read under the context timeout.
        let headers = match read_response_headers(self.request, &resource, *deadline) {
            Ok(headers) => headers,
            Err(e) => {
                let _ = fclose(&resource);
                return Err(e);
            }
        };

        // Reads wait the idle timeout, instead of the deadline the context may
        // have had; -1 is no limit.
        let set = if self.idle_timeout > 0 {
            stream_set_timeout(
                &resource,
                self.idle_timeout / 1000,
                (self.idle_timeout % 1000) * 1000,
            )
        } else {
            stream_set_timeout(&resource, -1, 0)
        };
        set.map_err(from_thrown)?;
        Ok(Some((resource, headers)))
    }
}

fn meta_flag(resource: &Resource, key: &str) -> Throws<bool> {
    let meta = stream_get_meta_data(resource).map_err(from_thrown)?;
    Ok(get(&meta, key).is_some_and(Value::is_truthy))
}

/// `createResource($callback, $diagnosticUri)`: what the callable gives,
/// or a `RuntimeException` with the errors PHP raised.
pub(super) fn create_resource<T>(
    callback: impl FnOnce() -> Throws<Option<T>>,
    diagnostic_uri: Option<&dyn UriInterface>,
) -> Throws<T> {
    let scope = ErrorScope::default();
    if let Some(resource) = scope.run(callback).map_err(from_thrown)?? {
        return Ok(resource);
    }
    let mut details = Vec::new();
    for error in scope.get_errors().values() {
        let Value::Array(error) = error else {
            continue;
        };
        for (key, value) in error.iter() {
            let key = key.bytes();
            let value = value.to_php_string().unwrap_or_default();
            let rendered = match diagnostic_uri {
                Some(uri) if &*key == b"message" => {
                    uri_diagnostic::redact_in_message(value.as_bytes(), uri)
                }
                _ => diagnostic_value::escape(value.as_bytes()),
            };
            details.push(format!("[{}] {rendered}", String::from_utf8_lossy(&key)));
        }
    }
    let mut message = "Error creating resource".to_owned();
    if !details.is_empty() {
        message.push_str(": ");
        message.push_str(&details.join("; "));
    }
    Err(error("RuntimeException", message))
}

/// `readResponseHeaders($request, $stream, $deadline)`: the header lines of
/// the response. PHP's wrapper skips only the first interim response, so
/// those after it are read past here.
///
/// # Errors
///
/// A `NetworkException` when no complete final response follows.
pub(super) fn read_response_headers(
    request: &Request,
    stream: &Resource,
    deadline: Option<f64>,
) -> Throws<Vec<PhpString>> {
    let meta = stream_get_meta_data(stream).map_err(from_thrown)?;
    let mut block: Vec<PhpString> = match get(&meta, "wrapper_data") {
        Some(Value::Array(lines)) => lines
            .values()
            .map(|line| line.to_php_string().unwrap_or_default())
            .collect(),
        _ => Vec::new(),
    };

    loop {
        let status = match header_processor::parse_headers(&block) {
            Ok(parsed) => parsed.status,
            // Left for createResponse() to reject.
            Err(e) if instance_of(&e, "RuntimeException") => return Ok(block),
            Err(e) => return Err(e),
        };
        if status >= 200 || status == 101 {
            return Ok(block);
        }

        block = Vec::new();
        loop {
            // stream_get_line() drops the line feed, so only the position
            // tells a complete line from the last bytes of the stream.
            let position = ftell(stream).map_err(from_thrown)?.unwrap_or(0);
            let line = if deadline.is_none_or(|deadline| clock::now() < deadline) {
                stream_get_line(stream, i64::MAX, b"\n").map_err(from_thrown)?
            } else {
                None
            };
            let after = ftell(stream).map_err(from_thrown)?.unwrap_or(0);
            let Some(mut line) = line.filter(|line| {
                i64::try_from(line.len()).is_ok_and(|length| after == position + length + 1)
            }) else {
                let (class, message) = if meta_flag(stream, "eof")? {
                    let message = "The connection closed before a complete response header \
                                   block was received";
                    (NetworkClass::Network, message)
                } else {
                    let message = "Timed out while receiving the response headers";
                    (NetworkClass::NetworkTimeout, message)
                };
                let request = request.clone();
                return Err(TransferException::network(class, message, request, None).into_value());
            };

            // Only the line ending goes: the parser reads leading white
            // space as a fold, and a stray CR stays visible.
            if line.as_bytes().ends_with(b"\r") {
                line = PhpString::from(&line.as_bytes()[..line.len() - 1]);
            }
            let is_blank = line.is_empty();
            if !is_blank {
                block.push(line);
            }
            if is_blank && !block.is_empty() {
                break;
            }
        }
    }
}

/// `assertRequestUriSupported($request, $options)`.
///
/// # Errors
///
/// The `RequestException` for a URI without scheme or host, a scheme other
/// than `http` and `https` or one the `protocols` option leaves out, and an
/// invalid host.
pub fn assert_request_uri_supported(request: &Request, options: &PhpArray) -> Throws<()> {
    let uri = request.get_uri();
    let scheme = uri.get_scheme();
    let no_scheme_or_host = "URI must include a scheme and host. Use an absolute URI, a \
                             network-path reference starting with //, or configure a base_uri.";
    if scheme.is_empty() {
        return Err(request_exception(no_scheme_or_host, request));
    }
    let escaped = || diagnostic_value::escape(scheme.as_bytes());
    if scheme.as_bytes() != b"http" && scheme.as_bytes() != b"https" {
        let message = format!("The scheme '{}' is not supported.", escaped());
        return Err(request_exception(message, request));
    }

    let default = || Value::Array(PhpArray::list([Value::from("http"), Value::from("https")]));
    let option = get(options, "protocols")
        .filter(|_| isset(options, "protocols"))
        .cloned()
        .unwrap_or_else(default);
    let protocols = protocols::normalize(&option)?;
    let allowed = protocols
        .values()
        .any(|protocol| matches!(protocol, Value::String(p) if p.as_bytes() == scheme.as_bytes()));
    if !allowed {
        let message = format!(
            "The scheme \"{}\" is not allowed by the protocols request option.",
            escaped()
        );
        return Err(request_exception(message, request));
    }

    if uri.get_host().is_empty() {
        return Err(request_exception(no_scheme_or_host, request));
    }
    host_validator::assert_request_host(request)
}

/// `resolveHost($request)`: the URI to open, with a numeric IPv4 host
/// folded.
///
/// # Errors
///
/// What `withHost()` throws.
#[doc(hidden)]
pub fn resolve_host(request: &Request) -> Throws<PsrUri> {
    let uri = request.get_uri();
    let host = uri.get_host();

    // A numeric IPv4 spelling is folded to the dotted quad libcurl connects
    // to, instead of leaving it to the resolver of the platform.
    let canonical = canonical_connection_host(host.as_bytes());
    if canonical == host.as_bytes() {
        return Ok(uri);
    }
    uri.with_host(&canonical).map_err(from_thrown)
}

/// `resolveAddresses($request, $options, $host)`: the addresses the system
/// resolver has for the host in the family that the `force_ip_resolve`
/// option names, and none when no family is forced or the host is an IP
/// address.
///
/// # Errors
///
/// The `ConnectException` for a host without an address in the family.
#[doc(hidden)]
pub fn resolve_addresses(
    request: &Request,
    options: &PhpArray,
    host: &[u8],
) -> Throws<Vec<String>> {
    let brackets = host.strip_prefix(b"[").and_then(|h| h.strip_suffix(b"]"));
    let for_ip_check = brackets.map_or_else(|| canonical_connection_host(host), <[u8]>::to_vec);
    let force = get(options, "force_ip_resolve").filter(|_| isset(options, "force_ip_resolve"));
    let Some(Value::String(force)) = force.filter(|_| !validate_ip(&for_ip_check, false, false))
    else {
        return Ok(Vec::new());
    };
    let (is_v4, family) = match force.as_bytes() {
        b"v4" => (true, "IPv4"),
        b"v6" => (false, "IPv6"),
        _ => return Ok(Vec::new()),
    };
    let resolver = RESOLVER.with_borrow(Clone::clone);
    let addresses = resolver.map_or_else(
        || system_addresses(host, is_v4),
        |resolver| resolver(host, is_v4),
    );
    if addresses.is_empty() {
        let message = format!(
            "Could not resolve {family} address for host '{}'",
            diagnostic_value::escape(host)
        );
        let class = NetworkClass::Connect;
        return Err(TransferException::network(class, message, request.clone(), None).into_value());
    }
    if is_v4 {
        return Ok(addresses);
    }
    let in_brackets = addresses.iter().map(|address| format!("[{address}]"));
    Ok(in_brackets.collect())
}

/// Gives the addresses of a host: IPv4 when the second argument is `true`,
/// else IPv6.
#[expect(clippy::disallowed_types, reason = "a transfer uses it while it runs")]
type Resolver = Arc<dyn Fn(&[u8], bool) -> Vec<String>>;

thread_local! {
    static RESOLVER: RefCell<Option<Resolver>> = const { RefCell::new(None) };
}

/// Puts `resolver` in the place of the system resolver, in this thread:
/// what the function `GuzzleHttp\Handler\gethostbynamel()` of upstream's
/// tests does. `None` brings the system resolver back.
#[doc(hidden)]
pub fn replace_resolver(resolver: Option<Resolver>) {
    RESOLVER.set(resolver);
}

/// `gethostbynamel($host)` (`is_v4`), and the IPv6 addresses of
/// `socket_addrinfo_lookup()`.
fn system_addresses(host: &[u8], is_v4: bool) -> Vec<String> {
    let addresses = str::from_utf8(host)
        .ok()
        .and_then(|host| (host, 0).to_socket_addrs().ok());
    addresses
        .into_iter()
        .flatten()
        .map(|address| address.ip())
        .filter(|ip| ip.is_ipv4() == is_v4)
        .map(|ip| ip.to_string())
        .collect()
}

/// `canonicalConnectionHost($host)`: a numeric IPv4 spelling as the dotted
/// quad of libcurl's `ipv4_normalize()`, any other host unchanged.
pub fn canonical_connection_host(host: &[u8]) -> Vec<u8> {
    host_identity::numeric_ipv4_to_binary(host)
        .and_then(|binary| inet_ntop(&binary))
        .map_or_else(|| host.to_vec(), String::into_bytes)
}
