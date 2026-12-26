//! Port of RedirectMiddleware.php: follows redirect responses when the
//! `allow_redirects` option asks for it.
//!
//! Only guzzle-psr7's `HttpFactory` creates the redirect URI and body: a
//! `uri_factory` or `stream_factory` option that is another PSR-17
//! factory is not supported yet (guzzle-psr7 has no factory objects as
//! PHP values).
//!
//! Upstream: guzzlehttp/guzzle src/RedirectMiddleware.php

use std::fmt;

use guzzle_promises::exception::Throws;
use guzzle_promises::{PromiseRef, callback};
use guzzle_psr7::utils::{ModifyRequestChanges, modify_request};
use guzzle_psr7::{
    HttpFactory, Request, Response, message, uri_comparator, uri_redactor, uri_resolver,
};
use php2rs_compatibility_tools::value::{
    Key, PhpArray, PhpObject, PhpString, Thrown, Value, numeric,
};
use psr_http_factory::{StreamFactoryInterface, UriFactoryInterface};
use psr_http_message::{MessageInterface, RequestInterface, ResponseInterface, Uri as PsrUri};
use symfony_deprecation_contracts::{Deprecation, with_handler};

use crate::exception::{ResponseClass, TransferException, instance_of, invalid_argument};
use crate::php::{
    self, Invokable, as_request, as_response, empty, error, from_thrown, get, request_value,
    response_value, to_thrown, uri_value,
};
use crate::{idn, request_options};

/// `RedirectMiddleware::HISTORY_HEADER`.
pub const HISTORY_HEADER: &str = "X-Guzzle-Redirect-History";
/// `RedirectMiddleware::STATUS_HISTORY_HEADER`.
pub const STATUS_HISTORY_HEADER: &str = "X-Guzzle-Redirect-Status-History";

/// `CURLOPT_HTTPAUTH`.
const CURLOPT_HTTPAUTH: i64 = 107;
/// `CURLOPT_USERPWD`.
const CURLOPT_USERPWD: i64 = 10_005;

/// `RedirectMiddleware::DEFAULT_SETTINGS`.
pub fn default_settings() -> PhpArray {
    let mut settings = PhpArray::new();
    settings.insert("max", Value::Int(5));
    settings.insert(
        "protocols",
        Value::Array(PhpArray::list([Value::from("http"), Value::from("https")])),
    );
    settings.insert("strict", Value::Bool(false));
    settings.insert("referer", Value::Bool(false));
    settings.insert("track_redirects", Value::Bool(false));
    settings
}

/// `GuzzleHttp\RedirectMiddleware`.
#[derive(Clone)]
pub struct RedirectMiddleware {
    next_handler: Value,
}

/// `$options['allow_redirects']` as an array.
fn redirect_settings(options: &PhpArray) -> PhpArray {
    match get(options, "allow_redirects") {
        Some(Value::Array(a)) => a.clone(),
        _ => PhpArray::new(),
    }
}

impl RedirectMiddleware {
    /// `GuzzleHttp\RedirectMiddleware`.
    pub const CLASS: &'static str = "GuzzleHttp\\RedirectMiddleware";

    /// `new RedirectMiddleware($nextHandler)`.
    pub const fn new(next_handler: Value) -> Self {
        Self { next_handler }
    }

    /// `$middleware($request, $options)`.
    pub fn invoke(&self, request: &Value, options: &PhpArray) -> Throws<Value> {
        let fn_ = &self.next_handler;
        if empty(options, "allow_redirects") {
            return php::call(fn_, &[request.clone(), Value::Array(options.clone())]);
        }
        let mut options = options.clone();
        match get(&options, "allow_redirects") {
            Some(Value::Bool(true)) => {
                options.insert("allow_redirects", Value::Array(default_settings()));
            }
            Some(Value::Array(settings)) => {
                let mut settings = settings.clone();
                settings.union(&default_settings());
                options.insert("allow_redirects", Value::Array(settings));
            }
            _ => {
                return Err(invalid_argument(
                    "allow_redirects must be true, false, or array",
                    0,
                    None,
                ));
            }
        }
        if empty(&redirect_settings(&options), "max") {
            return php::call(fn_, &[request.clone(), Value::Array(options)]);
        }
        let promise = php::handle(fn_, request, &options)?;
        let this = self.clone();
        let request = request.clone();
        Ok(promise
            .then(
                Some(callback(move |response| {
                    this.check_redirect(&request, options.clone(), &response)
                })),
                None,
            )
            .to_value())
    }

    /// `checkRedirect($request, $options, $response)`: the response, or
    /// the promise of the redirected request.
    pub fn check_redirect(
        &self,
        request_value_: &Value,
        mut options: PhpArray,
        response_value_: &Value,
    ) -> Throws<Value> {
        let (Some(request), Some(response)) =
            (as_request(request_value_), as_response(response_value_))
        else {
            return Err(error(
                "TypeError",
                "GuzzleHttp\\RedirectMiddleware::checkRedirect(): Argument #3 ($response) must be of type Psr\\Http\\Message\\ResponseInterface",
            ));
        };
        if !is_redirect_status_code(response.get_status_code()) || !response.has_header(b"Location")
        {
            return Ok(response_value_.clone());
        }
        guard_max(request, response, &mut options)?;
        let next_request = self.modify_request(request, &options, response)?;
        if uri_comparator::is_cross_origin(&*request.get_uri(), &*next_request.get_uri()) {
            options.remove(&Key::from("auth"));
            options.remove(&Key::from("__guzzle_digest_retries"));
            if let Some(Value::Array(curl)) = options.get_mut(&Key::from("curl")) {
                curl.remove(&Key::Int(CURLOPT_HTTPAUTH));
                curl.remove(&Key::Int(CURLOPT_USERPWD));
            }
        }
        let settings = redirect_settings(&options);
        if let Some(on_redirect) = settings.get(&Key::from("on_redirect"))
            && !matches!(on_redirect, Value::Null)
        {
            php::call(
                on_redirect,
                &[
                    request_value_.clone(),
                    response_value_.clone(),
                    uri_value(next_request.get_uri()),
                ],
            )?;
        }
        options.remove(&Key::from("delay"));
        let uri = next_request.get_uri().to_php_string();
        let promise = self.invoke(&request_value(next_request), &options)?;
        if !empty(&settings, "track_redirects") {
            let Some(promise) = guzzle_promises::as_promise(&promise) else {
                return Ok(promise);
            };
            return Ok(with_tracking(&promise, uri, response.get_status_code()).to_value());
        }
        Ok(promise)
    }

    /// `modifyRequest($request, $options, $response)`: the request to
    /// send to the redirect location.
    #[expect(clippy::unused_self, reason = "an instance method upstream")]
    pub fn modify_request(
        &self,
        request: &Request,
        options: &PhpArray,
        response: &Response,
    ) -> Throws<Request> {
        let settings = redirect_settings(options);
        let changes = redirect_request_modifiers(request, &settings, options, response)?;
        let has_body = changes.iter().any(|(k, _)| *k == "body");
        let protocols: Vec<PhpString> = match settings.get(&Key::from("protocols")) {
            Some(Value::Array(p)) => p.values().filter_map(Value::to_php_string).collect(),
            _ => Vec::new(),
        };
        check_factory(
            options,
            request_options::URI_FACTORY,
            "Psr\\Http\\Message\\UriFactoryInterface",
        )?;
        let uri = with_handler(
            |_: &Deprecation| {},
            || -> Throws<PsrUri> {
                let uri = redirect_uri(request, response, &protocols)?;
                let idn_options = idn::normalize_conversion_option(
                    get(options, "idn_conversion").unwrap_or(&Value::Null),
                )?;
                match idn_options {
                    None => Ok(uri),
                    Some(o) => idn::convert_uri(uri, o),
                }
            },
        )?;
        if !has_body && let Err(e) = message::rewind_body(request) {
            let e = from_thrown(e);
            if instance_of(&e, "Exception") {
                return Err(TransferException::response(
                    ResponseClass::Response,
                    "Redirect failed because the request body could not be rewound",
                    request.clone(),
                    response.clone(),
                    Some(e),
                )
                .into_value());
            }
            return Err(e);
        }
        let cross_origin = uri_comparator::is_cross_origin(&*request.get_uri(), &*uri);
        let referer = redirect_referer(request, &settings, &uri, cross_origin)?;
        let mut modify = ModifyRequestChanges::new();
        let mut remove_headers = Vec::new();
        for (key, value) in changes {
            modify = match value {
                Modifier::Method(m) => modify.with(key, Value::String(m)),
                Modifier::Body(b) => modify.with(key, b),
                Modifier::Headers(names) => {
                    remove_headers.extend(names.iter().map(|name| Value::from(*name)));
                    modify
                }
            };
        }
        let mut set_headers = PhpArray::new();
        if let Some(referer) = referer {
            set_headers.insert("Referer", Value::String(referer));
        } else {
            remove_headers.push(Value::from("Referer"));
        }
        if cross_origin {
            remove_headers.push(Value::from("Authorization"));
            remove_headers.push(Value::from("Cookie"));
        }
        if !set_headers.is_empty() {
            modify = modify.with("set_headers", set_headers);
        }
        modify = modify
            .with("uri", uri)
            .with("remove_headers", PhpArray::list(remove_headers));
        with_handler(|_: &Deprecation| {}, || modify_request(request, modify)).map_err(|t| {
            let e = from_thrown(t);
            if instance_of(&e, "InvalidArgumentException") {
                bad_response(
                    format!(
                        "Redirect URI, {}, is invalid.",
                        uri_redactor::redact_uri_string_for_message(
                            response.get_header_line(b"Location").as_bytes()
                        )
                    ),
                    request,
                    response,
                    Some(e),
                )
            } else {
                e
            }
        })
    }
}

/// A change of `getRedirectRequestModifiers()`.
enum Modifier {
    Method(PhpString),
    Body(psr_http_message::Stream),
    Headers(Vec<&'static str>),
}

fn bad_response(
    message: impl Into<PhpString>,
    request: &Request,
    response: &Response,
    previous: Option<Value>,
) -> Value {
    TransferException::response(
        ResponseClass::BadResponse,
        message,
        request.clone(),
        response.clone(),
        previous,
    )
    .into_value()
}

/// Throws when a factory option is set to a value that is not the
/// factory interface; any other factory than guzzle-psr7's is not
/// supported yet.
pub(crate) fn check_factory(options: &PhpArray, option: &str, interface: &str) -> Throws<()> {
    match get(options, option) {
        None | Some(Value::Null) => Ok(()),
        Some(Value::Object(o)) if o.instance_of(interface) => Err(error(
            "LogicException",
            format!("{option}: only guzzlehttp/psr7's HttpFactory is supported"),
        )),
        Some(_) => Err(invalid_argument(
            format!("{option} must be an instance of {interface}"),
            0,
            None,
        )),
    }
}

/// The `Referer` of the redirected request, when the settings ask for one
/// and the scheme stays the same.
fn redirect_referer(
    request: &Request,
    settings: &PhpArray,
    uri: &PsrUri,
    cross_origin: bool,
) -> Throws<Option<PhpString>> {
    let request_uri = request.get_uri();
    let wanted = settings
        .get(&Key::from("referer"))
        .is_some_and(Value::is_truthy);
    if !wanted || uri.get_scheme() != request_uri.get_scheme() {
        return Ok(None);
    }
    let mut referer = request_uri
        .with_user_info(b"", None)
        .map_err(from_thrown)?
        .with_fragment(b"");
    if cross_origin {
        referer = referer
            .with_path(b"/")
            .and_then(|r| r.with_query(b""))
            .map_err(from_thrown)?;
    }
    Ok(Some(referer.to_php_string()))
}

const fn is_redirect_status_code(status_code: i64) -> bool {
    matches!(status_code, 301 | 302 | 303 | 307 | 308)
}

fn guard_max(request: &Request, response: &Response, options: &mut PhpArray) -> Throws<()> {
    let current = match get(options, "__redirect_count") {
        Some(Value::Int(i)) => *i,
        _ => 0,
    };
    options.insert("__redirect_count", Value::Int(current + 1));
    let max = redirect_settings(options)
        .get(&Key::from("max"))
        .cloned()
        .unwrap_or_default();
    let max_int = match &max {
        Value::Int(i) => *i,
        other => other
            .to_php_string()
            .map_or(0, |s| numeric::string_to_int(s.as_bytes())),
    };
    if current + 1 > max_int {
        let max = max.to_php_string().unwrap_or_default();
        return Err(TransferException::response(
            ResponseClass::TooManyRedirects,
            [
                b"Will not follow more than ".as_slice(),
                max.as_bytes(),
                b" redirects",
            ]
            .concat(),
            request.clone(),
            response.clone(),
            None,
        )
        .into_value());
    }
    Ok(())
}

fn redirect_request_modifiers(
    request: &Request,
    settings: &PhpArray,
    options: &PhpArray,
    response: &Response,
) -> Throws<Vec<(&'static str, Modifier)>> {
    let status_code = response.get_status_code();
    let strict = settings
        .get(&Key::from("strict"))
        .is_some_and(Value::is_truthy);
    if status_code != 303 && (status_code > 302 || strict) {
        return Ok(Vec::new());
    }
    let method = request.get_method();
    if method.as_bytes() == b"QUERY" && matches!(status_code, 301 | 302) {
        return Ok(Vec::new());
    }
    check_factory(
        options,
        request_options::STREAM_FACTORY,
        "Psr\\Http\\Message\\StreamFactoryInterface",
    )?;
    let body = HttpFactory::new().create_stream(b"").map_err(from_thrown)?;
    let method = if matches!(method.as_bytes(), b"GET" | b"HEAD" | b"OPTIONS") {
        method
    } else {
        PhpString::from("GET")
    };
    Ok(vec![
        ("method", Modifier::Method(method)),
        ("body", Modifier::Body(body)),
        (
            "remove_headers",
            Modifier::Headers(vec!["Content-Length", "Transfer-Encoding"]),
        ),
    ])
}

fn redirect_uri(request: &Request, response: &Response, protocols: &[PhpString]) -> Throws<PsrUri> {
    let location = response.get_header_line(b"Location");
    let resolved = HttpFactory::new()
        .create_uri(location.as_bytes())
        .and_then(|location_uri| uri_resolver::resolve(&request.get_uri(), &location_uri));
    let resolved = match resolved {
        Ok(uri) => uri,
        Err(t) => {
            let e = from_thrown(t);
            if !instance_of(&e, "InvalidArgumentException") {
                return Err(e);
            }
            return Err(bad_response(
                format!(
                    "Redirect URI, {}, is invalid.",
                    uri_redactor::redact_uri_string_for_message(location.as_bytes())
                ),
                request,
                response,
                Some(e),
            ));
        }
    };
    let scheme = resolved.get_scheme();
    if !protocols.iter().any(|p| p.as_bytes() == scheme.as_bytes()) {
        let protocols: Vec<String> = protocols
            .iter()
            .map(|p| String::from_utf8_lossy(p.as_bytes()).into_owned())
            .collect();
        return Err(bad_response(
            format!(
                "Redirect URI, {}, does not use one of the allowed redirect protocols: {}",
                uri_redactor::redact_uri_for_message(&resolved),
                protocols.join(", ")
            ),
            request,
            response,
            None,
        ));
    }
    Ok(resolved)
}

fn with_tracking(promise: &PromiseRef, uri: PhpString, status_code: i64) -> PromiseRef {
    promise.then(
        Some(callback(move |response| {
            let Some(res) = as_response(&response) else {
                return Err(error(
                    "TypeError",
                    "{closure}(): Argument #1 ($response) must be of type Psr\\Http\\Message\\ResponseInterface",
                ));
            };
            let mut history = res.get_header(HISTORY_HEADER.as_bytes());
            let mut statuses = res.get_header(STATUS_HISTORY_HEADER.as_bytes());
            history.insert(0, uri.clone());
            statuses.insert(0, PhpString::from(status_code.to_string()));
            let res = res
                .with_header(HISTORY_HEADER.as_bytes(), history.into())
                .and_then(|r| r.with_header(STATUS_HISTORY_HEADER.as_bytes(), statuses.into()))
                .map_err(from_thrown)?;
            Ok(response_value(res))
        })),
        None,
    )
}

impl Invokable for RedirectMiddleware {
    fn invoke(&self, arguments: &[Value]) -> Throws<Value> {
        let (request, options) = php::request_and_options(arguments)?;
        Self::invoke(self, &request, &options)
    }
}

impl PhpObject for RedirectMiddleware {
    fn class(&self) -> &str {
        Self::CLASS
    }

    fn properties(&self) -> PhpArray {
        PhpArray::new()
    }

    fn methods(&self) -> Vec<String> {
        vec!["__invoke".to_owned()]
    }

    fn call_method(&self, name: &str, arguments: &[Value]) -> Option<Result<Value, Thrown>> {
        name.eq_ignore_ascii_case("__invoke")
            .then(|| Invokable::invoke(self, arguments).map_err(|e| to_thrown(&e)))
    }
}

impl fmt::Debug for RedirectMiddleware {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RedirectMiddleware").finish_non_exhaustive()
    }
}
