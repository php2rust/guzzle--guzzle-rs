//! The part of StreamHandler.php that opens the stream: `createStream()`,
//! `createResource()`, `readResponseHeaders()`, `resolveHost()` and the
//! checks of the request URI.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/StreamHandler.php

use std::cell::{Cell, RefCell};
use std::net::ToSocketAddrs as _;

use guzzle_promises::exception::Throws;
use guzzle_psr7::error_scope::ErrorScope;
use guzzle_psr7::{Request, diagnostic_value};
use php_http_stream::{Ini, Notifier};
use php_value::net::{inet_ntop, validate_ip};
use php_value::stream::{
    Resource, StreamError, fclose, ftell, stream_context_create, stream_get_line,
    stream_get_meta_data, stream_set_timeout,
};
use php_value::{PhpArray, PhpString, Value};
use psr_http_message::{MessageInterface as _, RequestInterface as _, Uri as PsrUri, UriInterface};

use super::context::{self, Notifications};
use super::{
    DEFAULT_IDLE_TIMEOUT_MS, StreamHandler, TIMER_SLACK_MS, create_stream_failure_exception,
    is_no_response_error, proxy, request_exception,
};
use crate::exception::{
    NetworkClass, TRANSFER_EXCEPTION, TransferException, instance_of, invalid_argument,
};
use crate::handler::{clock, header_processor, host_validator, protocols, timeout, uri_diagnostic};
use crate::host_identity;
use crate::php::{error, from_thrown, get, is_callable, isset, to_thrown};

thread_local! {
    /// `self::$fromBlankDepth`: the transfers opening now, which share the
    /// `from` setting.
    static FROM_BLANK_DEPTH: Cell<u32> = const { Cell::new(0) };
    /// `self::$fromToRestore`: `None` for `false`.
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
    match get(options, name).filter(|_| isset(options, name)) {
        Some(value) => timeout::to_milliseconds(value, name),
        None => Ok(default),
    }
}

impl StreamHandler {
    /// `createStream($request, $options, $body, &$deadline, &$headers)`.
    pub(super) fn create_stream(
        &self,
        caller_request: &Request,
        options: &PhpArray,
        body: &[u8],
    ) -> Throws<Opened> {
        // HTTP/1.1 through the stream wrapper needs Connection: close.
        let mut request = caller_request.clone();
        if request.get_protocol_version().as_bytes() == b"1.1" && !request.has_header(b"Connection")
        {
            request = request
                .with_header_value(b"Connection", &Value::from("close"))
                .map_err(from_thrown)?;
        }

        // SSL is verified by default.
        let mut options = options.clone();
        if !isset(&options, "verify") {
            options.insert("verify", Value::Bool(true));
        }

        let mut params = Notifications::default();
        let mut context = context::get_default_context(&request, body)?;
        let mut custom_ssl_context = PhpArray::new();

        if get(&options, "on_headers")
            .filter(|_| isset(&options, "on_headers"))
            .is_some_and(|on_headers| !is_callable(on_headers))
        {
            return Err(invalid_argument("on_headers must be callable", 0, None));
        }

        let idle_timeout = milliseconds_option(&options, "read_timeout", DEFAULT_IDLE_TIMEOUT_MS)?;
        let timeout = milliseconds_option(&options, "timeout", 0)?;

        context::assert_tls_version_range_for_options(&request, &options)?;
        context::apply_handler_options(&request, &mut context, &options, &mut params)?;

        // The proxy option first, then the environment, so that a proxy of
        // the environment applies without the option too.
        let proxy = get(&options, "proxy").unwrap_or(&Value::Null);
        proxy::apply_proxy(&request, &mut context, proxy)?;

        context::reject_crypto_groups(caller_request, &options)?;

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

        context::add_default_tls_minimum(&request, &mut context);
        context::add_proxy_tls_maximum(&request, &mut context)?;

        self.apply_tls_session_resumption(&request, &context, &custom_ssl_context)?;

        // The context timeout bounds connecting and the gaps of the header
        // phase: the idle timeout, or the deadline when that is lower; -1
        // keeps default_socket_timeout from being read.
        let http_timeout = if timeout > 0 && (idle_timeout <= 0 || timeout < idle_timeout) {
            seconds_of(timeout)
        } else if idle_timeout > 0 {
            seconds_of(idle_timeout)
        } else {
            Value::Int(-1)
        };
        context::set(&mut context, "http", "timeout", http_timeout);

        // PHP 8.4 has no structured stream errors: no error handler.
        let mut uri = resolve_host(&request, &options)?;

        // PHP before 7.4.4 can miss the header and add the URI credentials too.
        if !request.get_header(b"Authorization").is_empty() {
            uri = uri.with_user_info(b"", None);
        }

        let context_resource = create_resource(
            || {
                stream_context_create(&context)
                    .map(Some)
                    .map_err(from_thrown)
            },
            None,
        )?;
        let notifier = params.notifier();

        let mut deadline = None;
        let opened = create_resource(
            || {
                open(
                    &uri,
                    &context_resource,
                    notifier.as_ref(),
                    (idle_timeout, timeout),
                    &mut deadline,
                    caller_request,
                )
            },
            Some(&*uri),
        );
        let (resource, headers) = match opened {
            Ok(opened) => opened,
            // An exception that a notification callback threw is already a
            // transfer failure of its own request: it goes on unchanged.
            Err(e) if instance_of(&e, TRANSFER_EXCEPTION) => return Err(e),
            Err(e) if instance_of(&e, "RuntimeException") => {
                // PHP does not say why no response came, so only the
                // deadline makes it a timeout.
                let message = to_thrown(&e).message;
                #[expect(clippy::cast_precision_loss, reason = "PHP's int / int")]
                let slack = TIMER_SLACK_MS as f64 / 1000.0;
                if is_no_response_error(message.as_bytes())
                    && deadline.is_some_and(|deadline| clock::now() >= deadline - slack)
                {
                    let message = "Timed out while receiving the response headers";
                    let class = NetworkClass::NetworkTimeout;
                    let request = caller_request.clone();
                    return Err(
                        TransferException::network(class, message, request, Some(e)).into_value()
                    );
                }
                return Err(create_stream_failure_exception(
                    message.as_bytes(),
                    caller_request,
                    e,
                    &[],
                ));
            }
            Err(e) => return Err(e),
        };
        Ok(Opened {
            resource,
            headers,
            deadline,
        })
    }
}

/// The callable of `createStream()` that `createResource()` runs: `fopen()`
/// with the `from` setting blanked, then the header blocks after it.
fn open(
    uri: &PsrUri,
    context: &Resource,
    notifier: Option<&Notifier>,
    (idle_timeout, timeout): (i64, i64),
    deadline: &mut Option<f64>,
    caller_request: &Request,
) -> Throws<Option<(Resource, Vec<PhpString>)>> {
    #[expect(clippy::cast_precision_loss, reason = "PHP's int / int")]
    let seconds = timeout as f64 / 1000.0;
    *deadline = (timeout > 0).then(|| clock::now() + seconds);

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
    let url = uri.with_fragment(b"").to_php_string();
    let opened = php_http_stream::fopen(url.as_bytes(), b"r", Some(context), notifier);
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
            let message = format!("php2rust-http-stream cannot open this URL as PHP does: {what}");
            return Err(error("LogicException", message));
        }
    };

    // PHP's wrapper takes the end of the stream for the end of the head.
    if meta_flag(&resource, "eof")? {
        let message = "The connection closed before a complete response header block was received";
        let request = caller_request.clone();
        return Err(
            TransferException::network(NetworkClass::Network, message, request, None).into_value(),
        );
    }

    // Any further header blocks are read under the context timeout.
    let headers = match read_response_headers(caller_request, &resource, *deadline) {
        Ok(headers) => headers,
        Err(e) => {
            let _ = fclose(&resource);
            return Err(e);
        }
    };

    // Reads wait the idle timeout, instead of the deadline the context may
    // have had; -1 is no limit.
    let set = if idle_timeout > 0 {
        stream_set_timeout(&resource, idle_timeout / 1000, (idle_timeout % 1000) * 1000)
    } else {
        stream_set_timeout(&resource, -1, 0)
    };
    set.map_err(from_thrown)?;
    Ok(Some((resource, headers)))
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

/// `resolveHost($request, $options)`: the URI to open, with a numeric IPv4
/// host folded and the `force_ip_resolve` option applied.
#[doc(hidden)]
pub fn resolve_host(request: &Request, options: &PhpArray) -> Throws<PsrUri> {
    let mut uri = request.get_uri();
    let mut host = uri.get_host().as_bytes().to_vec();

    // A numeric IPv4 spelling is folded to the dotted quad libcurl connects
    // to, instead of leaving it to the resolver of the platform.
    let canonical = canonical_connection_host(&host);
    if canonical != host {
        uri = uri.with_host(&canonical).map_err(from_thrown)?;
        host = canonical;
    }

    let host_for_ip_check = match host.strip_prefix(b"[").and_then(|h| h.strip_suffix(b"]")) {
        Some(address) => address,
        None => &host,
    };
    let force = get(options, "force_ip_resolve").filter(|_| isset(options, "force_ip_resolve"));
    let Some(Value::String(force)) =
        force.filter(|_| !validate_ip(host_for_ip_check, false, false))
    else {
        return Ok(uri);
    };
    let name = uri.get_host();
    let (is_v4, family) = match force.as_bytes() {
        b"v4" => (true, "IPv4"),
        b"v6" => (false, "IPv6"),
        _ => return Ok(uri),
    };
    let Some(address) = dns_address(name.as_bytes(), is_v4) else {
        let message = format!(
            "Could not resolve {family} address for host '{}'",
            diagnostic_value::escape(name.as_bytes())
        );
        let request = request.clone();
        return Err(
            TransferException::network(NetworkClass::Connect, message, request, None).into_value(),
        );
    };
    let address = if is_v4 {
        address
    } else {
        format!("[{address}]")
    };
    uri.with_host(address.as_bytes()).map_err(from_thrown)
}

/// The first A (`is_v4`) or AAAA record of `host`: `dns_get_record()`,
/// which php-value does not have, through the resolver of the system.
fn dns_address(host: &[u8], is_v4: bool) -> Option<String> {
    let host = std::str::from_utf8(host).ok()?;
    let addresses = (host, 0).to_socket_addrs().ok()?;
    addresses
        .map(|address| address.ip())
        .find(|ip| ip.is_ipv4() == is_v4)
        .map(|ip| ip.to_string())
}

/// `canonicalConnectionHost($host)`: a numeric IPv4 spelling as the dotted
/// quad of libcurl's `ipv4_normalize()`, any other host unchanged.
pub fn canonical_connection_host(host: &[u8]) -> Vec<u8> {
    host_identity::numeric_ipv4_to_binary(host)
        .and_then(|binary| inet_ntop(&binary))
        .map_or_else(|| host.to_vec(), String::into_bytes)
}
