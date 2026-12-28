//! The part of StreamHandler.php that builds the stream context: the
//! default context, the request options as context options, the TLS
//! defaults, the `stream_context` option and its allow-list, the
//! notification callbacks and TLS session sharing.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/StreamHandler.php src/Handler/ProgressCallbackException.php

use std::fmt;
#[expect(
    clippy::disallowed_types,
    reason = "one callback runs in each notifier"
)]
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use guzzle_promises::exception::{Exception, Throws};
use guzzle_psr7::uri_redactor::{redact_user_info, redact_user_info_in_filename};
use guzzle_psr7::utils::{ascii_to_upper, caseless_equals};
use guzzle_psr7::{Request, diagnostic_value};
use php2rs_compatibility_tools::http_stream::{Notification, Notifier, NotifyCode};
use php2rs_compatibility_tools::value as php_value;
use php2rs_compatibility_tools::value::functions::rtrim;
use php2rs_compatibility_tools::value::net::validate_ip;
use php2rs_compatibility_tools::value::path::to_path;
use php2rs_compatibility_tools::value::url::rawurldecode;
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Value};
use psr_http_message::{MessageInterface as _, RequestInterface as _};

use super::{StreamHandler, is_token, request_exception};
use crate::exception::{instance_of, invalid_argument};
use crate::handler::stream_tls_session_cache::StreamTlsSessionCache;
use crate::handler::tls_version::{
    self, STREAM_CRYPTO_METHOD_TLSV1_2_CLIENT, STREAM_CRYPTO_METHOD_TLSV1_3_CLIENT,
    STREAM_CRYPTO_PROTO_TLSV1_2, STREAM_CRYPTO_PROTO_TLSV1_3,
};
use crate::handler::{debug_resource, tls_groups, transfer_byte_counter};
use crate::php::{call, error, from_thrown, get, is_callable, isset, to_thrown};
use crate::proxy_options;

/// `GuzzleHttp\Handler\ProgressCallbackException`: carries what a `progress`
/// callback threw, as its previous exception, to the stream handler.
pub(super) const PROGRESS_CALLBACK_EXCEPTION: &str =
    "GuzzleHttp\\Handler\\ProgressCallbackException";

/// One callback of the context parameter `notification`.
#[expect(
    clippy::disallowed_types,
    reason = "one callback runs in each notifier"
)]
type Callback = Arc<dyn Fn(&Notification) -> Throws<()> + Send + Sync>;

/// `$params['notification']`: the callbacks `addNotification()` adds, which
/// run in order (`callArray()`).
#[derive(Default, Clone)]
pub struct Notifications(Vec<Callback>);

impl Notifications {
    /// No callback: `$params === []`.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `addNotification($params, $notify)`.
    #[expect(
        clippy::disallowed_types,
        reason = "one callback runs in each notifier"
    )]
    fn add(&mut self, notify: impl Fn(&Notification) -> Throws<()> + Send + Sync + 'static) {
        self.0.push(Arc::new(notify));
    }

    /// Calls each callback with `notification`, as the stream does.
    ///
    /// # Errors
    ///
    /// What a callback throws; those after it do not run.
    pub fn notify(&self, notification: &Notification) -> Throws<()> {
        self.0.iter().try_for_each(|notify| notify(notification))
    }

    /// The callback for php2rust-http-stream, `None` without one.
    pub fn notifier(&self) -> Option<Notifier> {
        if self.is_empty() {
            return None;
        }
        let notifications = self.clone();
        Some(Notifier::new(move |notification| {
            notifications
                .notify(notification)
                .map_err(|e| to_thrown(&e))
        }))
    }
}

impl fmt::Debug for Notifications {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Notifications({})", self.0.len())
    }
}

/// `$context[$wrapper][$option] = $value`.
pub fn set(context: &mut PhpArray, wrapper: &str, option: &str, value: Value) {
    let key = Key::from(wrapper);
    if !matches!(context.get(&key), Some(Value::Array(_))) {
        context.insert(key.clone(), Value::Array(PhpArray::new()));
    }
    if let Some(Value::Array(options)) = context.get_mut(&key) {
        options.insert(option, value);
    }
}

/// `$context[$wrapper][$option]`.
pub(super) fn lookup<'a>(context: &'a PhpArray, wrapper: &str, option: &str) -> Option<&'a Value> {
    match get(context, wrapper) {
        Some(Value::Array(options)) => get(options, option),
        _ => None,
    }
}

/// `$context['ssl']`, when it is an array.
fn ssl(context: &PhpArray) -> Option<&PhpArray> {
    match get(context, "ssl") {
        Some(Value::Array(ssl)) => Some(ssl),
        _ => None,
    }
}

fn is_https(request: &Request) -> bool {
    request.get_uri().get_scheme().as_bytes() == b"https"
}

/// `getDefaultContext($request, $body)`.
///
/// # Errors
///
/// The `RequestException` for a header with CR, LF or NUL, and for a
/// header name that is not a token.
pub fn get_default_context(request: &Request, body: &[u8]) -> Throws<PhpArray> {
    let uri = request.get_uri();
    let mut headers = Vec::new();
    for (name, values) in request.get_headers() {
        // Proxy-Authorization never goes into the header block: PHP has no
        // header channel for the proxy alone (see applyProxy()).
        if caseless_equals(name.as_bytes(), b"Proxy-Authorization") {
            continue;
        }
        for value in values {
            let field = [name.as_bytes(), value.as_bytes()].concat();
            if field.iter().any(|byte| b"\r\n\0".contains(byte)) {
                let message = "Request header fields must not contain a carriage return, line \
                               feed or NUL byte.";
                return Err(request_exception(message, request));
            }
            if !is_token(name.as_bytes()) {
                let message = "Request header names must be valid HTTP tokens.";
                return Err(request_exception(message, request));
            }
            headers
                .extend_from_slice(&[name.as_bytes(), b": ", value.as_bytes(), b"\r\n"].concat());
        }
    }

    let user_info = uri.get_user_info();
    if !user_info.is_empty() && !request.has_header(b"Authorization") {
        let mut credentials = user_info.to_vec();
        if !credentials.contains(&b':') {
            credentials.push(b':');
        }
        let encoded = php_value::base64::encode(&rawurldecode(&credentials));
        headers
            .extend_from_slice(&[b"Authorization: Basic ", encoded.as_bytes(), b"\r\n"].concat());
    }
    // HTTP/1.1 through the stream wrapper needs Connection: close.
    if request.get_protocol_version().as_bytes() == b"1.1" && !request.has_header(b"Connection") {
        headers.extend_from_slice(b"Connection: close\r\n");
    }

    let mut http = PhpArray::new();
    http.insert("auto_decode", Value::Bool(false));
    http.insert("method", Value::from(request.get_method()));
    http.insert(
        "protocol_version",
        Value::from(request.get_protocol_version()),
    );
    http.insert("ignore_errors", Value::Bool(true));
    http.insert("follow_location", Value::Int(0));

    // An empty user_agent keeps the wrapper from adding the user_agent ini
    // setting, so a request without the header sends none.
    if !request.has_header(b"User-Agent") {
        http.insert("user_agent", Value::from(""));
    }
    if !body.is_empty() {
        http.insert("content", Value::from(PhpString::from(body)));
        // The wrapper would add a Content-Type header otherwise.
        if !request.has_header(b"Content-Type") {
            headers.extend_from_slice(b"Content-Type:\r\n");
        }
    }
    let header = Value::from(PhpString::from(headers));
    let header = rtrim(&header, Some(&Value::from("\r\n"))).map_err(from_thrown)?;
    http.insert("header", Value::from(header));

    let mut ssl = PhpArray::new();
    // An http request has no TLS peer but a proxy, which PHP checks against
    // the proxy's own host name.
    if is_https(request) {
        let host = super::canonical_connection_host(uri.get_host().as_bytes());
        // PHP takes an IPv6 peer name without brackets.
        let name = host
            .strip_prefix(b"[")
            .and_then(|host| host.strip_suffix(b"]"))
            .filter(|address| validate_ip(address, false, true))
            .unwrap_or(&host);
        ssl.insert("peer_name", Value::from(PhpString::from(name)));
    }

    let mut context = PhpArray::new();
    context.insert("http", Value::Array(http));
    context.insert("ssl", Value::Array(ssl));
    Ok(context)
}

/// `applyHandlerOptions($request, $context, $options, $params,
/// $wrapProgressFailures)`.
///
/// # Errors
///
/// What the options do not allow.
#[expect(
    clippy::disallowed_types,
    reason = "createStream() changes the flag that the callback reads"
)]
pub fn apply_handler_options(
    request: &Request,
    context: &mut PhpArray,
    options: &PhpArray,
    params: &mut Notifications,
    wrap_progress_failures: &Arc<AtomicBool>,
) -> Throws<()> {
    for (key, value) in options.iter() {
        let Some(key) = key.as_str() else {
            continue;
        };
        match key.as_bytes() {
            b"crypto_method" => apply_crypto_method_option(request, context, value)?,
            b"crypto_method_max" => {
                let version = tls_version::stream_protocol_version("crypto_method_max", value)?;
                set(context, "ssl", "max_proto_version", Value::Int(version));
            }
            b"verify" => apply_verify_option(context, value)?,
            b"cert" => apply_tls_file_option(context, value, "cert")?,
            b"cert_type" => assert_stream_tls_type("cert_type", value)?,
            b"ssl_key" => apply_tls_file_option(context, value, "ssl_key")?,
            b"ssl_key_type" => assert_stream_tls_type("ssl_key_type", value)?,
            b"progress" => apply_progress_option(value, params, wrap_progress_failures)?,
            b"debug" => apply_debug_option(request, value, params)?,
            _ => {}
        }
    }
    Ok(())
}

/// `applyCryptoMethodOption($request, $context, $value)`.
fn apply_crypto_method_option(
    request: &Request,
    context: &mut PhpArray,
    value: &Value,
) -> Throws<()> {
    // PHP lowers a minimum of TLS 1.3 to 1.2 when it has no TLS 1.3.
    if matches!(value, Value::Int(STREAM_CRYPTO_METHOD_TLSV1_3_CLIENT))
        && is_https(request)
        && !tls_version::stream_supports_tls13()
    {
        let message =
            "Invalid crypto_method request option: TLS 1.3 not supported by your version of PHP";
        return Err(request_exception(message, request));
    }
    let version = tls_version::stream_protocol_version("crypto_method", value)?;
    set(context, "ssl", "min_proto_version", Value::Int(version));
    Ok(())
}

/// `rejectCryptoGroups($request, $options)`: PHP cannot restrict the
/// groups of a handshake, and passes over context options it does not
/// know.
///
/// # Errors
///
/// What `TlsGroups` refuses, and the `RequestException` for HTTPS.
pub fn reject_crypto_groups(request: &Request, options: &PhpArray) -> Throws<()> {
    let Some(groups) = get(options, "crypto_groups").filter(|_| isset(options, "crypto_groups"))
    else {
        return Ok(());
    };
    tls_groups::normalize(groups)?;
    tls_groups::assert_range(get(options, "crypto_method_max"))?;
    if is_https(request) {
        let message = "Invalid crypto_groups request option: TLS groups not supported by the \
                       stream handler";
        return Err(request_exception(message, request));
    }
    Ok(())
}

/// `assertTlsVersionRangeForOptions($request, $options)`: HTTPS without
/// `crypto_method` has TLS 1.2 as its minimum.
///
/// # Errors
///
/// The `InvalidArgumentException` for an unknown version, and for a
/// maximum below the minimum.
pub fn assert_tls_version_range_for_options(request: &Request, options: &PhpArray) -> Throws<()> {
    let Some(max) =
        get(options, "crypto_method_max").filter(|_| isset(options, "crypto_method_max"))
    else {
        return Ok(());
    };
    let tls12 = Value::Int(STREAM_CRYPTO_METHOD_TLSV1_2_CLIENT);
    let min = match get(options, "crypto_method") {
        None | Some(Value::Null) if is_https(request) => Some(&tls12),
        min => min,
    };
    tls_version::assert_range(min, Some(max))
}

/// `applyVerifyOption($context, $value)`.
pub(super) fn apply_verify_option(context: &mut PhpArray, value: &Value) -> Throws<()> {
    match value {
        Value::Bool(false) => {
            set(context, "ssl", "verify_peer", Value::Bool(false));
            set(context, "ssl", "verify_peer_name", Value::Bool(false));
            return Ok(());
        }
        Value::String(cafile) => {
            let is_directory = to_path(cafile.as_bytes()).is_some_and(|path| path.is_dir());
            let option = if is_directory { "capath" } else { "cafile" };
            set(context, "ssl", option, value.clone());
            if !file_exists(cafile.as_bytes()) {
                let message = format!(
                    "SSL CA bundle not found: {}",
                    diagnostic_value::escape(&redact_user_info_in_filename(
                        cafile.as_bytes(),
                        cafile.as_bytes()
                    ))
                );
                return Err(error("RuntimeException", message));
            }
        }
        Value::Bool(true) => {}
        _ => return Err(invalid_argument("Invalid verify request option", 0, None)),
    }
    set(context, "ssl", "verify_peer", Value::Bool(true));
    set(context, "ssl", "verify_peer_name", Value::Bool(true));
    set(context, "ssl", "allow_self_signed", Value::Bool(false));
    Ok(())
}

/// `file_exists($path)`.
fn file_exists(path: &[u8]) -> bool {
    to_path(path).is_some_and(|path| path.exists())
}

/// `normalizeTlsFileOption($option, $value)`: the file, and the
/// passphrase of `[$file, $passphrase]`.
fn normalize_tls_file_option(
    option: &str,
    value: &Value,
) -> Throws<(PhpString, Option<PhpString>)> {
    let invalid = || invalid_argument(format!("Invalid {option} request option"), 0, None);
    let (file, passphrase) = match value {
        Value::Array(parts) => {
            let Some(Value::String(file)) = parts.get(&Key::from(0)) else {
                return Err(invalid());
            };
            let passphrase = match parts.get(&Key::from(1)) {
                None | Some(Value::Null) => None,
                Some(Value::String(passphrase)) => Some(passphrase.clone()),
                Some(_) => return Err(invalid()),
            };
            (file.clone(), passphrase)
        }
        Value::String(file) => (file.clone(), None),
        _ => return Err(invalid()),
    };
    Ok((file, passphrase))
}

/// `applyCertOption()` and `applySslKeyOption()`.
fn apply_tls_file_option(context: &mut PhpArray, value: &Value, option: &str) -> Throws<()> {
    let (file, passphrase) = normalize_tls_file_option(option, value)?;
    if !file_exists(file.as_bytes()) {
        let what = if option == "cert" {
            "SSL certificate"
        } else {
            "SSL private key"
        };
        let message = format!(
            "{what} not found: {}",
            diagnostic_value::escape(file.as_bytes())
        );
        return Err(error("RuntimeException", message));
    }
    if let Some(passphrase) = passphrase {
        // setTlsPassphrase()
        let earlier =
            lookup(context, "ssl", "passphrase").filter(|value| !matches!(value, Value::Null));
        if earlier.is_some_and(|earlier| !matches!(earlier, Value::String(p) if *p == passphrase)) {
            let message = format!(
                "Cannot use different passphrases for cert and ssl_key with the stream handler; \
                 {option} conflicts with an existing TLS passphrase."
            );
            return Err(invalid_argument(message, 0, None));
        }
        set(context, "ssl", "passphrase", Value::String(passphrase));
    }
    let key = if option == "cert" {
        "local_cert"
    } else {
        "local_pk"
    };
    set(context, "ssl", key, Value::String(file));
    Ok(())
}

/// `assertStreamTlsType($option, $value)`: only PEM.
fn assert_stream_tls_type(option: &str, value: &Value) -> Throws<()> {
    let Value::String(kind) = value.clone() else {
        let message = format!("{option} must be a non-empty string");
        return Err(invalid_argument(message, 0, None));
    };
    if kind.is_empty() {
        let message = format!("{option} must be a non-empty string");
        return Err(invalid_argument(message, 0, None));
    }
    if ascii_to_upper(kind.as_bytes()) != b"PEM" {
        let message =
            format!("The stream handler only supports \"PEM\" for the {option} request option.");
        return Err(invalid_argument(message, 0, None));
    }
    Ok(())
}

/// `applyProgressOption($value, $params)`: the download progress; the
/// upload progress is unknown, so 0 as cURL has it.
#[expect(
    clippy::disallowed_types,
    reason = "createStream() changes the flag that the callback reads"
)]
fn apply_progress_option(
    value: &Value,
    params: &mut Notifications,
    wrap_progress_failures: &Arc<AtomicBool>,
) -> Throws<()> {
    if !is_callable(value) {
        let message = "progress client option must be callable";
        return Err(invalid_argument(message, 0, None));
    }
    let progress = value.clone();
    let wrap_progress_failures = Arc::clone(wrap_progress_failures);
    params.add(move |notification| {
        if notification.code != NotifyCode::Progress {
            return Ok(());
        }
        let as_int = |bytes: i64| {
            transfer_byte_counter::progress_value_to_int(&Value::Int(bytes)).map_err(from_thrown)
        };
        let total = as_int(notification.bytes_max)?;
        let transferred = as_int(notification.bytes_transferred)?;
        let arguments = [total, transferred, 0, 0].map(Value::Int);
        call(&progress, &arguments).map(drop).map_err(|thrown| {
            if instance_of(&thrown, "Exception") && wrap_progress_failures.load(Ordering::Relaxed) {
                progress_callback_exception(thrown)
            } else {
                thrown
            }
        })
    });
    Ok(())
}

/// `new ProgressCallbackException($thrown)`.
fn progress_callback_exception(thrown: Value) -> Value {
    Exception::new(PROGRESS_CALLBACK_EXCEPTION, to_thrown(&thrown).message)
        .with_parents(&["RuntimeException", "Exception"])
        .with_previous(thrown)
        .into_value()
}

/// The names of the notification codes for `debug`.
const fn code_name(code: NotifyCode) -> &'static str {
    match code {
        NotifyCode::Connect => "CONNECT",
        NotifyCode::AuthRequired => "AUTH_REQUIRED",
        NotifyCode::AuthResult => "AUTH_RESULT",
        NotifyCode::MimeTypeIs => "MIME_TYPE_IS",
        NotifyCode::FileSizeIs => "FILE_SIZE_IS",
        NotifyCode::Redirected => "REDIRECTED",
        NotifyCode::Progress => "PROGRESS",
        NotifyCode::Failure => "FAILURE",
        NotifyCode::Completed => "COMPLETED",
    }
}

/// `applyDebugOption($request, $value, $params)`: each notification as a
/// line on the debug resource.
fn apply_debug_option(request: &Request, value: &Value, params: &mut Notifications) -> Throws<()> {
    if !value.is_truthy() {
        return Ok(());
    }
    let Value::Resource(resource) = debug_resource::from(Some(value)) else {
        return Ok(());
    };
    let uri = redact_user_info(&request.get_uri().with_fragment(b""))
        .map_err(from_thrown)?
        .to_php_string();
    let ident = [request.get_method().as_bytes(), b" ", uri.as_bytes()].concat();
    params.add(move |notification| {
        let mut line = [
            b"<",
            ident.as_slice(),
            b"> [",
            code_name(notification.code).as_bytes(),
            b"] ",
        ]
        .concat();
        let message = notification
            .message
            .clone()
            .map_or(Value::Null, Value::String);
        let passed = [
            ("severity", Value::Int(notification.severity as i64)),
            ("message", message),
            ("message_code", Value::Int(notification.message_code)),
            (
                "bytes_transferred",
                Value::Int(notification.bytes_transferred),
            ),
            ("bytes_max", Value::Int(notification.bytes_max)),
        ];
        // array_filter($passed)
        for (name, value) in passed.iter().filter(|(_, value)| value.is_truthy()) {
            let value = value.to_php_string().unwrap_or_default();
            line.extend_from_slice(&[name.as_bytes(), b": \"", value.as_bytes(), b"\" "].concat());
        }
        line.push(b'\n');
        php_value::stream::fwrite(&resource, &line).map_err(from_thrown)?;
        Ok(())
    });
    Ok(())
}

/// `addDefaultTlsMinimum($request, $context)`: TLS 1.2 for HTTPS without a
/// minimum.
pub fn add_default_tls_minimum(request: &Request, context: &mut PhpArray) {
    let Some(ssl) = ssl(context).filter(|_| is_https(request)) else {
        return;
    };
    if ssl.contains_key(&Key::from("crypto_method"))
        || ssl.contains_key(&Key::from("min_proto_version"))
    {
        return;
    }
    set(
        context,
        "ssl",
        "min_proto_version",
        Value::Int(STREAM_CRYPTO_PROTO_TLSV1_2),
    );
}

/// `addProxyTlsMaximum($request, $context)`: PHP caps a tunnel through a
/// proxy at TLS 1.2, so HTTPS through a tcp proxy gets TLS 1.3 as its
/// maximum.
///
/// # Errors
///
/// The `InvalidArgumentException` for an invalid proxy URL.
pub fn add_proxy_tls_maximum(request: &Request, context: &mut PhpArray) -> Throws<()> {
    let Some(ssl) = ssl(context).filter(|_| is_https(request)) else {
        return Ok(());
    };
    // PHP cannot tunnel through a TLS proxy, and would cap the handshake
    // with the proxy.
    let Some(Value::String(proxy)) = lookup(context, "http", "proxy") else {
        return Ok(());
    };
    if proxy_options::proxy_scheme(proxy.as_bytes())?.as_bytes() != b"tcp" {
        return Ok(());
    }
    if ssl.contains_key(&Key::from("crypto_method"))
        || ssl.contains_key(&Key::from("max_proto_version"))
    {
        return Ok(());
    }
    set(
        context,
        "ssl",
        "max_proto_version",
        Value::Int(STREAM_CRYPTO_PROTO_TLSV1_3),
    );
    Ok(())
}

impl StreamHandler {
    /// `applyTlsSessionResumption($request, $context, $customSslContext)`:
    /// the checks before TLS sessions are shared. Without PHP 8.6's
    /// session API no session is shared, so nothing is committed later.
    #[doc(hidden)]
    pub fn apply_tls_session_resumption(
        &self,
        request: &Request,
        context: &PhpArray,
        custom_ssl_context: &PhpArray,
    ) -> Throws<()> {
        if !self.transport_sharing_requested() {
            return Ok(());
        }
        let uri = request.get_uri();
        if uri.get_scheme().as_bytes() != b"https" {
            let reason = "handler-lifetime TLS session sharing only applies to HTTPS requests.";
            return self.fail_required_tls_sharing_for_request(request, reason);
        }

        // PHP opens a proxy with the whole context, so a TLS proxy would use
        // the sessions of the origin; only a tcp:// proxy keeps them apart.
        if let Some(Value::String(proxy)) = lookup(context, "http", "proxy")
            && proxy_options::proxy_scheme(proxy.as_bytes())?.as_bytes() != b"tcp"
        {
            let reason = "the proxy uses a TLS stream transport, which would mix proxy and origin \
                          TLS session state.";
            return self.fail_required_tls_sharing_for_request(request, reason);
        }

        let Some(ssl) = ssl(context) else {
            return self.fail_required_tls_sharing_for_configuration(
                "the final stream SSL context is not an array.",
            );
        };
        if let Some(reason) =
            StreamTlsSessionCache::unsupported_context_reason(ssl, custom_ssl_context)
        {
            return self.fail_required_tls_sharing_for_configuration(&reason);
        }
        if self.session_cache().is_none() {
            return self.fail_required_tls_sharing_for_configuration(
                "PHP 8.6+ with the OpenSSL session API is required.",
            );
        }
        Ok(())
    }

    /// `failRequiredTlsSharingForRequest($request, $reason)`.
    fn fail_required_tls_sharing_for_request(&self, request: &Request, reason: &str) -> Throws<()> {
        if self.transport_sharing_required() {
            let message = format!(
                "The \"transport_sharing\" option requires stream handler TLS session sharing, \
                 but {reason}"
            );
            return Err(request_exception(message, request));
        }
        Ok(())
    }

    /// `failRequiredTlsSharingForConfiguration($reason)`.
    fn fail_required_tls_sharing_for_configuration(&self, reason: &str) -> Throws<()> {
        if self.transport_sharing_required() {
            let message = format!(
                "The \"transport_sharing\" option requires stream handler TLS session sharing, \
                 but {reason}"
            );
            return Err(invalid_argument(message, 0, None));
        }
        Ok(())
    }
}

/// `rejectUnsupportedRequestOptions($request, $options)`.
pub(super) fn reject_unsupported_request_options(
    request: &Request,
    options: &PhpArray,
) -> Throws<()> {
    let curl = get(options, "curl");
    if curl.is_some_and(|curl| {
        !matches!(curl, Value::Null) && !matches!(curl, Value::Array(a) if a.is_empty())
    }) {
        let message = "Passing the \"curl\" request option to the stream handler is not \
                       supported because the stream handler ignores cURL options.";
        return Err(invalid_argument(message, 0, None));
    }
    if get(options, "expect").is_some_and(|expect| !matches!(expect, Value::Bool(false)))
        && request.has_header(b"Expect")
    {
        let message = "Passing the \"expect\" request option to the stream handler is not \
                       supported when it adds an Expect header because the stream handler does \
                       not support Expect: 100-Continue.";
        return Err(invalid_argument(message, 0, None));
    }
    if isset(options, "on_trailers") {
        let message = "Passing the \"on_trailers\" request option to the stream handler is not \
                       supported because the stream handler cannot observe trailers.";
        return Err(invalid_argument(message, 0, None));
    }
    Ok(())
}

/// `supportedStreamContextOptions()`.
const SUPPORTED_STREAM_CONTEXT_OPTIONS: [(&str, &[&str]); 3] = [
    ("http", &["request_fulluri"]),
    ("socket", &["bindto", "tcp_nodelay"]),
    (
        "ssl",
        &[
            "SNI_enabled",
            "capture_peer_cert",
            "capture_peer_cert_chain",
            "ciphers",
            "disable_compression",
            "no_ticket",
            "peer_fingerprint",
            "security_level",
            "verify_depth",
        ],
    ),
];

/// `conflictingStreamContextOptions()`: the options Guzzle sets, with the
/// request option to use instead.
const CONFLICTING_STREAM_CONTEXT_OPTIONS: [(&str, &[(&str, &str)]); 3] = [
    (
        "http",
        &[
            ("auto_decode", "Guzzle response framing and decoding"),
            ("content", "the request body"),
            ("follow_location", "the \"allow_redirects\" request option"),
            ("header", "the request headers"),
            ("max_redirects", "the \"allow_redirects\" request option"),
            ("method", "the request method"),
            ("protocol_version", "the request protocol version"),
            ("proxy", "the \"proxy\" request option"),
            (
                "timeout",
                "the \"timeout\" and \"read_timeout\" request options",
            ),
        ],
    ),
    (
        "ssl",
        &[
            ("allow_self_signed", "the \"verify\" request option"),
            ("cafile", "the \"verify\" request option"),
            ("capath", "the \"verify\" request option"),
            ("crypto_method", "the \"crypto_method\" request option"),
            ("local_cert", "the \"cert\" request option"),
            ("local_pk", "the \"ssl_key\" request option"),
            (
                "max_proto_version",
                "the \"crypto_method_max\" request option",
            ),
            ("min_proto_version", "the \"crypto_method\" request option"),
            ("passphrase", "the \"cert\" or \"ssl_key\" request option"),
            (
                "peer_name",
                "the request URI or the \"proxy\" request option",
            ),
            ("verify_peer", "the \"verify\" request option"),
            ("verify_peer_name", "the \"verify\" request option"),
        ],
    ),
    (
        "stream",
        &[
            ("error_handler", "Guzzle stream error handling"),
            ("error_mode", "Guzzle stream error handling"),
            ("error_store", "Guzzle stream error handling"),
        ],
    ),
];

/// The replacement of a conflicting option, when `wrapper` and `option`
/// are string keys.
fn conflicting(wrapper: &Key, option: &Key) -> Option<&'static str> {
    let (wrapper, option) = (wrapper.as_str()?, option.as_str()?);
    CONFLICTING_STREAM_CONTEXT_OPTIONS
        .iter()
        .find(|(name, _)| name.as_bytes() == wrapper.as_bytes())?
        .1
        .iter()
        .find(|(name, _)| name.as_bytes() == option.as_bytes())
        .map(|(_, replacement)| *replacement)
}

fn is_conflicting_wrapper(wrapper: &Key) -> bool {
    wrapper.as_str().is_some_and(|wrapper| {
        CONFLICTING_STREAM_CONTEXT_OPTIONS
            .iter()
            .any(|(name, _)| name.as_bytes() == wrapper.as_bytes())
    })
}

fn supported(wrapper: &Key) -> Option<&'static [&'static str]> {
    let wrapper = wrapper.as_str()?;
    SUPPORTED_STREAM_CONTEXT_OPTIONS
        .iter()
        .find(|(name, _)| name.as_bytes() == wrapper.as_bytes())
        .map(|(_, options)| *options)
}

/// `rejectConflictingStreamContextOptions($streamContext)`.
pub(super) fn reject_conflicting_stream_context_options(stream_context: &PhpArray) -> Throws<()> {
    for (wrapper, options) in stream_context.iter() {
        let Value::Array(options) = options else {
            continue;
        };
        if !is_conflicting_wrapper(wrapper) {
            continue;
        }
        for option in options.keys() {
            if let Some(replacement) = conflicting(wrapper, option) {
                let message = format!(
                    "Passing stream_context.{}.{} in the \"stream_context\" request option is \
                     not supported because it conflicts with Guzzle-managed request handling. \
                     Use {replacement} instead.",
                    diagnostic_value::escape(&wrapper.bytes()),
                    diagnostic_value::escape(&option.bytes())
                );
                return Err(invalid_argument(message, 0, None));
            }
        }
    }
    Ok(())
}

/// `rejectUnsupportedStreamContextOptions($streamContext)`.
pub(super) fn reject_unsupported_stream_context_options(stream_context: &PhpArray) -> Throws<()> {
    let unsupported = unsupported_stream_context_options(stream_context);
    if unsupported.is_empty() {
        return Ok(());
    }
    let message = format!(
        "Passing PHP stream context options outside the built-in stream handler allow-list to \
         the \"stream_context\" request option is not supported. Unsupported option{}: {}.",
        if unsupported.len() == 1 { "" } else { "s" },
        unsupported.join(", ")
    );
    Err(invalid_argument(message, 0, None))
}

/// `unsupportedStreamContextOptions($streamContext)`.
fn unsupported_stream_context_options(stream_context: &PhpArray) -> Vec<String> {
    let escape = |key: &Key| diagnostic_value::escape(&key.bytes());
    let mut unsupported = Vec::new();
    for (wrapper, options) in stream_context.iter() {
        let Some(allowed) = supported(wrapper) else {
            if let Value::Array(options) = options {
                for option in options.keys() {
                    if conflicting(wrapper, option).is_none() {
                        unsupported.push(format!(
                            "stream_context.{}.{}",
                            escape(wrapper),
                            escape(option)
                        ));
                    }
                }
            } else {
                unsupported.push(format!("stream_context.{}", escape(wrapper)));
            }
            continue;
        };
        let Value::Array(options) = options else {
            unsupported.push(format!("stream_context.{}", escape(wrapper)));
            continue;
        };
        for option in options.keys() {
            if conflicting(wrapper, option).is_some() {
                continue;
            }
            let is_allowed = option.as_str().is_some_and(|option| {
                allowed
                    .iter()
                    .any(|name| name.as_bytes() == option.as_bytes())
            });
            if !is_allowed {
                unsupported.push(format!(
                    "stream_context.{}.{}",
                    escape(wrapper),
                    escape(option)
                ));
            }
        }
    }
    unsupported
}

/// `array_replace_recursive($array, $replacements)`.
pub fn array_replace_recursive(array: &PhpArray, replacements: &PhpArray) -> PhpArray {
    let mut result = array.clone();
    for (key, value) in replacements.iter() {
        let merged = match (result.get(key), value) {
            (Some(Value::Array(old)), Value::Array(new)) => {
                Value::Array(array_replace_recursive(old, new))
            }
            _ => value.clone(),
        };
        result.insert(key.clone(), merged);
    }
    result
}
