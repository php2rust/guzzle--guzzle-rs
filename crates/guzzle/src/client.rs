//! Port of Client.php: sends requests with the configured handler.
//!
//! Differences from upstream:
//! - The PSR-17 factory options are checked, but only guzzle-psr7's
//!   `HttpFactory` is used, and `getConfig()` does not list the default
//!   factories (guzzle-psr7 has no factory objects as PHP values).
//! - A `body` that is already a `MultipartStream` gets no `Content-Type`:
//!   guzzle-psr7 cannot tell a `MultipartStream` from another stream. The
//!   `multipart` option does set it.
//!
//! Upstream: guzzlehttp/guzzle src/Client.php

use std::fmt;

use guzzle_promises::PromiseRef;
use guzzle_promises::create::{promise_for, rejection_for};
use guzzle_promises::exception::{Exception, Throws};
use guzzle_psr7::diagnostic_value::escape;
use guzzle_psr7::multipart_stream::MultipartStream;
use guzzle_psr7::utils::{
    ModifyRequestChanges, StreamSource, ascii_to_lower, caseless_remove, modify_request,
    stream_for, stream_from_value, stream_to_value,
};
use guzzle_psr7::{HttpFactory, Request, rfc3986, uri_resolver};
use php_value::json::{self, EncodeFailure, JSON_THROW_ON_ERROR};
use php_value::url::{QueryEncoding, http_build_query_with};
use php_value::{Key, PhpArray, PhpObject, PhpString, Thrown, Value};
use psr_http_factory::UriFactoryInterface;
use psr_http_message::{MessageInterface, RequestInterface, Stream as PsrStream, Uri as PsrUri};
use symfony_deprecation_contracts::trigger_deprecation;

use crate::cookie::CookieJar;
use crate::exception::{TransferClass, TransferException, invalid_argument};
use crate::handler::header_processor::trim;
use crate::handler_stack::HandlerStack;
use crate::php::{
    self, as_uri, empty, from_thrown, get, is_callable, isset, request_value, to_thrown,
};
use crate::redirect_middleware::{self, check_factory};
use crate::stand_ins::getenv;
use crate::{idn, option_types, request_options, utils};

/// `GuzzleHttp\Client`.
#[derive(Clone)]
pub struct Client {
    config: PhpArray,
}

fn invalid(message: impl Into<PhpString>) -> Value {
    invalid_argument(message, 0, None)
}

impl Client {
    /// `GuzzleHttp\Client`.
    pub const CLASS: &'static str = "GuzzleHttp\\Client";

    /// `new Client($config)`.
    pub fn new(mut config: PhpArray) -> Throws<Self> {
        let mut handler_options = PhpArray::new();
        for option in [
            "max_host_connections",
            "max_idle_handles",
            "max_total_connections",
        ] {
            if let Some(value) = config.remove(&Key::from(option))
                && !matches!(value, Value::Null)
            {
                handler_options.insert(option, value);
            }
        }
        let multiplex_none =
            matches!(get(&config, "multiplex"), Some(Value::String(m)) if m.as_bytes() == b"none");
        let sharing = transport_sharing_mode(config.remove(&Key::from("transport_sharing")))?;
        if isset(&config, "handler") {
            check_custom_handler(&config, &handler_options, sharing)?;
        } else {
            if sharing != "none" {
                handler_options.insert("transport_sharing", Value::from(sharing));
            }
            if multiplex_none {
                handler_options.insert("multiplex", Value::from("none"));
            }
            let handler = if handler_options.is_empty() {
                None
            } else {
                Some(utils::choose_handler(&handler_options)?)
            };
            config.insert("handler", Value::Object(HandlerStack::create(handler)?));
        }
        for (option, interface) in [
            (request_options::REQUEST_FACTORY, "RequestFactoryInterface"),
            (
                request_options::RESPONSE_FACTORY,
                "ResponseFactoryInterface",
            ),
            (request_options::STREAM_FACTORY, "StreamFactoryInterface"),
            (request_options::URI_FACTORY, "UriFactoryInterface"),
        ] {
            check_psr_factory(&config, option, interface)?;
        }
        if let Some(base_uri) = get(&config, "base_uri")
            && !matches!(base_uri, Value::Null)
        {
            let base_uri = create_uri(base_uri, None)?;
            config.insert("base_uri", php::uri_value(base_uri));
        }
        Ok(Self {
            config: configure_defaults(config)?,
        })
    }

    /// `sendAsync($request, $options)`.
    pub fn send_async(&self, request: &Request, options: PhpArray) -> Throws<PromiseRef> {
        let options = self.prepare_defaults(options)?;
        let uri = build_uri(request.get_uri(), &options)?;
        let request = request.with_uri(uri, should_preserve_host(request));
        self.transfer(&request, options)
    }

    /// `send($request, $options)`: the response.
    pub fn send(&self, request: &Request, mut options: PhpArray) -> Throws<Value> {
        options.insert(request_options::SYNCHRONOUS, Value::Bool(true));
        self.send_async(request, options)?.wait(true)
    }

    /// `sendRequest($request)`: PSR-18, with neither redirects nor
    /// exceptions for error responses.
    pub fn send_request(&self, request: &Request) -> Throws<Value> {
        let mut options = PhpArray::new();
        options.insert(request_options::SYNCHRONOUS, Value::Bool(true));
        options.insert(request_options::ALLOW_REDIRECTS, Value::Bool(false));
        options.insert(request_options::HTTP_ERRORS, Value::Bool(false));
        self.send_async(request, options)?.wait(true)
    }

    /// `requestAsync($method, $uri, $options)`: the URI is a string or a
    /// URI object.
    pub fn request_async(
        &self,
        method: &[u8],
        uri: &Value,
        options: PhpArray,
    ) -> Throws<PromiseRef> {
        let mut options = self.prepare_defaults(options)?;
        let version = match options.remove(&Key::from("version")) {
            None | Some(Value::Null) => PhpString::from("1.1"),
            Some(version) => normalize_protocol_version(&version)?,
        };
        if matches!(get(&options, "body"), Some(Value::Array(_))) {
            return Err(invalid_body());
        }
        check_psr_factory(
            &options,
            request_options::URI_FACTORY,
            "UriFactoryInterface",
        )?;
        check_psr_factory(
            &options,
            request_options::REQUEST_FACTORY,
            "RequestFactoryInterface",
        )?;
        let idn_options = idn_options(&options)?;
        let given = create_uri(uri, idn_options)?;
        let mut built = build_uri(given.clone(), &options)?;
        if matches!(uri, Value::String(_))
            && built.to_php_string().as_bytes() != given.to_php_string().as_bytes()
        {
            let host = built.get_host();
            if !rfc3986::is_valid_host(host.as_bytes()) {
                return Err(invalid(
                    [
                        b"Invalid host: ".as_slice(),
                        escape(host.as_bytes()).as_ref(),
                    ]
                    .concat(),
                ));
            }
            built = create_uri(&Value::String(built.to_php_string()), None)?;
        }
        let request = Request::new(method, built, &PhpArray::new(), None, b"1.1")
            .and_then(|request| {
                let changes = ModifyRequestChanges::new().with("version", Value::String(version));
                modify_request(&request, changes)
            })
            .map_err(from_thrown)?;
        self.transfer(&request, options)
    }

    /// `request($method, $uri, $options)`: the response.
    pub fn request(&self, method: &[u8], uri: &Value, mut options: PhpArray) -> Throws<Value> {
        options.insert(request_options::SYNCHRONOUS, Value::Bool(true));
        self.request_async(method, uri, options)?.wait(true)
    }

    /// `getConfig($option)`: the option, or all of them.
    pub fn get_config(&self, option: Option<&str>) -> Value {
        option.map_or_else(
            || Value::Array(self.config.clone()),
            |option| get(&self.config, option).cloned().unwrap_or_default(),
        )
    }

    /// `prepareDefaults($options)`: the options merged into the client's.
    fn prepare_defaults(&self, mut options: PhpArray) -> Throws<PhpArray> {
        if isset(&options, "handler") {
            return Err(invalid(
                "The \"handler\" request option is not supported; configure the handler when creating the client, or use a separate client instance for requests that need a different handler.",
            ));
        }
        let mut defaults = self.config.clone();
        if !empty(&defaults, "headers")
            && let Some(headers) = defaults.remove(&Key::from("headers"))
        {
            // The default headers are only added when they are not present.
            defaults.insert("_conditional", headers);
        }
        match get(&options, "headers") {
            None | Some(Value::Array(_)) => {}
            Some(Value::Null) => {
                // Allows the default headers to be unset.
                defaults.insert("_conditional", Value::Array(PhpArray::new()));
                options.remove(&Key::from("headers"));
            }
            Some(_) => return Err(invalid("headers must be an array")),
        }
        options.union(&defaults);
        // A null option removes the default.
        let mut result = PhpArray::new();
        for (key, value) in options.iter() {
            if !matches!(value, Value::Null) {
                result.insert(key.clone(), value.clone());
            }
        }
        option_types::assert_request_option_types(&result)?;
        Ok(result)
    }

    /// `transfer($request, $options)`: what the handler throws rejects
    /// the promise.
    fn transfer(&self, request: &Request, mut options: PhpArray) -> Throws<PromiseRef> {
        let request = apply_options(request, &mut options)?;
        let handler = get(&self.config, "handler").cloned().unwrap_or_default();
        let result = assert_request_protocol_version(&request)
            .and_then(|()| php::call(&handler, &[request_value(request), Value::Array(options)]));
        Ok(match result {
            Ok(value) => promise_for(value),
            Err(e) => rejection_for(e),
        })
    }
}

/// `CurlShareHandleState::normalizeMode($sharing, 'transport_sharing')`.
fn transport_sharing_mode(sharing: Option<Value>) -> Throws<&'static str> {
    let sharing = sharing.unwrap_or_default();
    let mode = match &sharing {
        Value::Null => Some("none"),
        Value::String(mode) => [
            "none",
            "handler_prefer",
            "handler_require",
            "persistent_prefer",
            "persistent_require",
        ]
        .into_iter()
        .find(|m| m.as_bytes() == mode.as_bytes()),
        _ => None,
    };
    mode.ok_or_else(|| {
        invalid(format!(
            "The \"transport_sharing\" option must be null or a GuzzleHttp\\TransportSharing::* constant; received {}.",
            sharing.debug_type()
        ))
    })
}

fn check_custom_handler(
    config: &PhpArray,
    handler_options: &PhpArray,
    sharing: &str,
) -> Throws<()> {
    let message = if !get(config, "handler").is_some_and(is_callable) {
        "handler must be a callable"
    } else if isset(handler_options, "max_idle_handles") {
        "The \"max_idle_handles\" client option requires Guzzle to create the default handler. Configure the option on the CurlHandler or CurlMultiHandler constructor when providing a custom handler."
    } else if !handler_options.is_empty() {
        "The \"max_host_connections\" and \"max_total_connections\" client options require Guzzle to create the default handler. Configure the options on the CurlMultiHandler constructor for numeric enforcement, or on the StreamHandler constructor to reject enabled response streaming, when providing a custom handler."
    } else if sharing == "handler_require" {
        "The \"transport_sharing\" client option can only require sharing when Guzzle creates the default handler. Configure the \"transport_sharing\" option on CurlHandler, CurlMultiHandler, or StreamHandler when providing a custom handler."
    } else if sharing == "persistent_require" {
        "The \"transport_sharing\" client option can only require sharing when Guzzle creates the default handler. Configure the \"transport_sharing\" option on CurlHandler or CurlMultiHandler when providing a custom handler."
    } else {
        return Ok(());
    };
    Err(invalid(message))
}

fn check_psr_factory(options: &PhpArray, option: &str, interface: &str) -> Throws<()> {
    check_factory(options, option, &format!("Psr\\Http\\Message\\{interface}"))
}

/// The `proxy` default, from the `HTTP_PROXY`, `HTTPS_PROXY` and
/// `NO_PROXY` environment variables.
fn proxy_defaults() -> PhpArray {
    let mut proxy = PhpArray::new();
    for (scheme, name) in [("http", "HTTP_PROXY"), ("https", "HTTPS_PROXY")] {
        if let Some(value) = getenv(name).map(Value::String)
            && value.is_truthy()
        {
            proxy.insert(scheme, value);
        }
    }
    if let Some(no_proxy) = getenv("NO_PROXY") {
        let areas: Vec<Value> = no_proxy
            .as_bytes()
            .split(|b| b.is_ascii_whitespace() || *b == b',' || *b == 0x0b)
            .map(|area| trim(area, b" \n\r\t\0\x0B"))
            .filter(|area| !area.is_empty())
            .map(|area| Value::String(PhpString::from(area)))
            .collect();
        if !areas.is_empty() {
            proxy.insert("no", Value::Array(PhpArray::list(areas)));
        }
    }
    proxy
}

/// `configureDefaults($config)`.
fn configure_defaults(mut config: PhpArray) -> Throws<PhpArray> {
    let mut defaults = PhpArray::new();
    defaults.insert(
        "allow_redirects",
        Value::Array(redirect_middleware::default_settings()),
    );
    defaults.insert("http_errors", Value::Bool(true));
    defaults.insert("decode_content", Value::Bool(true));
    defaults.insert("verify", Value::Bool(true));
    defaults.insert("cookies", Value::Bool(false));
    defaults.insert("idn_conversion", Value::Bool(false));
    defaults.insert(
        "protocols",
        Value::Array(PhpArray::list([Value::from("http"), Value::from("https")])),
    );
    let proxy = proxy_defaults();
    if !proxy.is_empty() {
        defaults.insert("proxy", Value::Array(proxy));
    }
    config.union(&defaults);
    if matches!(get(&config, "cookies"), Some(Value::Bool(true))) {
        config.insert("cookies", Value::new_object(CookieJar::default()));
    }
    let mut headers = match get(&config, "headers") {
        None | Some(Value::Null) => PhpArray::new(),
        Some(headers) => option_types::assert_header_option_types(headers)?.clone(),
    };
    let has_user_agent = headers
        .keys()
        .any(|name| ascii_to_lower(&name.bytes()) == b"user-agent");
    if !has_user_agent {
        headers.insert("User-Agent", Value::from(default_user_agent()));
    }
    config.insert("headers", Value::Array(headers));
    Ok(config)
}

/// `Client::defaultUserAgent()`.
fn default_user_agent() -> String {
    format!("GuzzleHttp/{}", utils::MAJOR_VERSION)
}

fn idn_options(options: &PhpArray) -> Throws<Option<i64>> {
    idn::normalize_conversion_option(get(options, "idn_conversion").unwrap_or(&Value::Null))
}

fn build_uri(mut uri: PsrUri, options: &PhpArray) -> Throws<PsrUri> {
    let idn_options = idn_options(options)?;
    if let Some(base_uri) = get(options, "base_uri")
        && !matches!(base_uri, Value::Null)
    {
        check_psr_factory(options, request_options::URI_FACTORY, "UriFactoryInterface")?;
        let base_uri = create_uri(base_uri, idn_options)?;
        uri = uri_resolver::resolve(&base_uri, &uri).map_err(from_thrown)?;
    }
    if let Some(idn_options) = idn_options {
        uri = idn::convert_uri(uri, idn_options)?;
    }
    if uri.get_scheme().as_bytes().is_empty() && !uri.get_host().as_bytes().is_empty() {
        uri = uri.with_scheme(b"http").map_err(from_thrown)?;
    }
    Ok(uri)
}

fn should_preserve_host(request: &Request) -> bool {
    if !request.has_header(b"Host") {
        return false;
    }
    let uri = request.get_uri();
    let mut host = uri.get_host().as_bytes().to_vec();
    if let Some(port) = uri.get_port() {
        host.extend_from_slice(format!(":{port}").as_bytes());
    }
    host != request.get_header_line(b"Host").as_bytes()
}

/// `preg_match('%\A[^:/?#]++:[0-9]{1,5}+(?:/|\z)%', $uri)`.
fn starts_with_host_and_port(uri: &[u8]) -> bool {
    let Some(end) = uri.iter().position(|b| b":/?#".contains(b)) else {
        return false;
    };
    let Some((b':', rest)) = uri.get(end..).and_then(<[u8]>::split_first) else {
        return false;
    };
    let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    end > 0 && (1..=5).contains(&digits) && matches!(rest.get(digits), None | Some(b'/'))
}

/// `createUri($uri, $uriFactory, $idnOptions)`. Without ext-intl a
/// conversion of the string never succeeds here, as upstream then goes on
/// with the factory.
fn create_uri(uri: &Value, _idn_options: Option<i64>) -> Throws<PsrUri> {
    if let Some(uri) = as_uri(uri) {
        return Ok(uri.clone());
    }
    let Value::String(uri) = uri else {
        return Err(invalid(
            "URI must be a string or Psr\\Http\\Message\\UriInterface",
        ));
    };
    if starts_with_host_and_port(uri.as_bytes()) {
        trigger_deprecation(
            b"guzzlehttp/guzzle",
            b"8.6",
            b"Passing a URI that starts with a host and port, such as \"example.com:8080\", is deprecated and will be rejected in 9.0. Start it with a scheme or with \"//\".",
        );
    }
    HttpFactory::new()
        .create_uri(uri.as_bytes())
        .map_err(from_thrown)
}

/// `createBodyStream($body, $streamFactory)`.
fn create_body_stream(body: &Value) -> Throws<PsrStream> {
    if let Some(stream) = stream_from_value(body) {
        return Ok(stream);
    }
    let source = match body {
        Value::Resource(_) | Value::Null | Value::String(_) => StreamSource::Value(body.clone()),
        Value::Object(_) => {
            if let Some(text) = body.to_php_string() {
                StreamSource::Value(Value::String(text))
            } else if is_callable(body) {
                let body = body.clone();
                StreamSource::Callable(Box::new(move |length| {
                    match php::call(&body, &[Value::Int(length)]).map_err(|e| to_thrown(&e))? {
                        Value::Null | Value::Bool(false) => Ok(None),
                        data => Ok(data.to_php_string()),
                    }
                }))
            } else {
                return Err(invalid_body_type(body));
            }
        }
        _ => return Err(invalid_body_type(body)),
    };
    stream_for(source, &PhpArray::new()).map_err(from_thrown)
}

fn invalid_body_type(body: &Value) -> Value {
    invalid(format!(
        "Passing {} to request option \"body\" is invalid; expected resource|string|null|StreamInterface|callable&object|Iterator|Stringable.",
        body.debug_type()
    ))
}

fn invalid_body() -> Value {
    invalid(
        "Passing in the \"body\" request option as an array to send a request is not supported. Please use the \"form_params\" request option to send a application/x-www-form-urlencoded request, or the \"multipart\" request option to send a multipart/form-data request.",
    )
}

/// The `_conditional` headers with `name` set to `value`, under any case.
fn set_conditional(options: &mut PhpArray, name: &str, value: Option<Value>) {
    let conditional = match get(options, "_conditional") {
        Some(Value::Array(conditional)) => conditional.clone(),
        _ => PhpArray::new(),
    };
    let mut conditional = caseless_remove(&PhpArray::list([Value::from(name)]), &conditional);
    if let Some(value) = value {
        conditional.insert(name, value);
    }
    options.insert("_conditional", Value::Array(conditional));
}

fn json_body(value: &Value) -> Throws<Value> {
    let error = match json::encode(value, JSON_THROW_ON_ERROR, 512) {
        Ok(json::Encoded {
            json: Some(json), ..
        }) => return Ok(Value::from(json)),
        Ok(json::Encoded { error, .. }) => error,
        Err(EncodeFailure::Json { error, .. }) => Some(error),
        Err(EncodeFailure::Thrown(thrown)) => return Err(from_thrown(thrown)),
    };
    let (message, code) = error.map_or(("Unknown error", 0), |e| (e.message(), e.code()));
    let previous = Exception::new("JsonException", message)
        .with_code(code)
        .into_value();
    Err(invalid_argument(
        format!("json_encode error: {message}"),
        0,
        Some(previous),
    ))
}

/// The `body` that the `form_params`, `multipart` and `json` options make.
fn apply_body_options(options: &mut PhpArray) -> Throws<Option<String>> {
    let mut multipart_type = None;
    if let Some(Value::Array(form_params)) = get(options, "form_params") {
        if isset(options, "multipart") {
            return Err(invalid(
                "You cannot use form_params and multipart at the same time. Use the form_params option if you want to send application/x-www-form-urlencoded requests, and the multipart option to send multipart/form-data requests.",
            ));
        }
        let body =
            http_build_query_with(form_params, b"&", QueryEncoding::Rfc1738).unwrap_or_default();
        options.insert("body", Value::String(PhpString::from(body)));
        options.remove(&Key::from("form_params"));
        set_conditional(
            options,
            "Content-Type",
            Some(Value::from("application/x-www-form-urlencoded")),
        );
    }
    if let Some(Value::Array(multipart)) = get(options, "multipart") {
        let body = MultipartStream::new(multipart, None).map_err(from_thrown)?;
        multipart_type = Some(multipart_content_type(body.get_boundary()));
        let body: PsrStream = body;
        options.insert("body", stream_to_value(body));
        options.remove(&Key::from("multipart"));
    }
    if let Some(json) = get(options, "json")
        && !matches!(json, Value::Null)
    {
        let body = json_body(json)?;
        multipart_type = None;
        options.insert("body", body);
        options.remove(&Key::from("json"));
        set_conditional(
            options,
            "Content-Type",
            Some(Value::from("application/json")),
        );
    }
    Ok(multipart_type)
}

/// `applyOptions($request, $options)`.
fn apply_options(request: &Request, options: &mut PhpArray) -> Throws<Request> {
    check_psr_factory(
        options,
        request_options::RESPONSE_FACTORY,
        "ResponseFactoryInterface",
    )?;
    check_psr_factory(
        options,
        request_options::STREAM_FACTORY,
        "StreamFactoryInterface",
    )?;
    let mut set_headers = match options.remove(&Key::from("headers")) {
        Some(Value::Array(headers)) if headers.is_list() && !headers.is_empty() => {
            return Err(invalid("The headers array must have header name as keys."));
        }
        Some(Value::Array(headers)) => headers,
        _ => PhpArray::new(),
    };
    let multipart_type = apply_body_options(options)?;
    if let Some(Value::String(encoding)) = get(options, "decode_content") {
        let encoding = Value::String(encoding.clone());
        set_conditional(options, "Accept-Encoding", None);
        set_headers.insert("Accept-Encoding", encoding);
    }
    let mut changes = ModifyRequestChanges::new().with("set_headers", set_headers);
    match options.remove(&Key::from("body")) {
        None | Some(Value::Null) => {}
        Some(Value::Array(_)) => return Err(invalid_body()),
        Some(body) => changes = changes.with("body", create_body_stream(&body)?),
    }
    match options.remove(&Key::from("query")) {
        None | Some(Value::Null) => {}
        Some(Value::String(query)) => changes = changes.with("query", Value::String(query)),
        Some(Value::Array(query)) => {
            option_types::assert_finite_floats(&query, b"query")?;
            let query =
                http_build_query_with(&query, b"&", QueryEncoding::Rfc3986).unwrap_or_default();
            changes = changes.with("query", Value::String(PhpString::from(query)));
        }
        Some(_) => return Err(invalid("query must be a string or array")),
    }
    if let Some(version) = get(options, "version") {
        let version = normalize_protocol_version(version)?;
        changes = changes.with("version", Value::String(version));
    }
    let request = modify_request(request, changes).map_err(from_thrown)?;
    if let Some(content_type) = multipart_type {
        set_conditional(options, "Content-Type", Some(Value::from(content_type)));
    }
    let Some(Value::Array(conditional)) = options.remove(&Key::from("_conditional")) else {
        return Ok(request);
    };
    let mut set_headers = PhpArray::new();
    for (name, value) in conditional.iter() {
        if !request.has_header(&name.bytes()) {
            set_headers.insert(name.clone(), value.clone());
        }
    }
    if set_headers.is_empty() {
        return Ok(request);
    }
    let changes = ModifyRequestChanges::new().with("set_headers", set_headers);
    modify_request(&request, changes).map_err(from_thrown)
}

/// `getMultipartContentType($body)`.
fn multipart_content_type(boundary: &[u8]) -> String {
    let boundary = String::from_utf8_lossy(boundary);
    if boundary.contains(|c| "()<>@,;:\\\"/[]?= ".contains(c)) {
        format!("multipart/form-data; boundary=\"{boundary}\"")
    } else {
        format!("multipart/form-data; boundary={boundary}")
    }
}

/// Why a protocol version is refused: `/^\d+(?:\.\d+)?$/D`.
fn protocol_version_error(version: &[u8]) -> Option<&'static str> {
    if version.is_empty() {
        return Some("HTTP protocol version must not be empty.");
    }
    let is_number = |part: &[u8]| !part.is_empty() && part.iter().all(u8::is_ascii_digit);
    let mut parts = version.splitn(2, |b| *b == b'.');
    parts
        .any(|part| !is_number(part))
        .then_some("HTTP protocol version must be a valid HTTP version number.")
}

fn normalize_protocol_version(version: &Value) -> Throws<PhpString> {
    let version = match version {
        Value::Float(version) => PhpString::from(format!("{version:.1}")),
        other => other.to_php_string().unwrap_or_default(),
    };
    protocol_version_error(version.as_bytes()).map_or(Ok(version), |message| Err(invalid(message)))
}

fn assert_request_protocol_version(request: &Request) -> Throws<()> {
    let Some(message) = protocol_version_error(request.get_protocol_version().as_bytes()) else {
        return Ok(());
    };
    let class = TransferClass::Request;
    Err(TransferException::new(class, message, request.clone(), 0, None).into_value())
}

impl PhpObject for Client {
    fn class(&self) -> &str {
        Self::CLASS
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn instance_of(&self, class: &str) -> bool {
        matches!(
            class.trim_start_matches('\\'),
            Self::CLASS | "GuzzleHttp\\ClientInterface" | "Psr\\Http\\Client\\ClientInterface"
        )
    }

    fn call_method(&self, name: &str, arguments: &[Value]) -> Option<Result<Value, Thrown>> {
        name.eq_ignore_ascii_case("getConfig").then(|| {
            let option = arguments.first().and_then(Value::to_php_string);
            let option = option.map(|o| String::from_utf8_lossy(o.as_bytes()).into_owned());
            Ok(self.get_config(option.as_deref()))
        })
    }
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client").finish_non_exhaustive()
    }
}
