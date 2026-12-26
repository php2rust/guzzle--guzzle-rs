//! Port of AuthMiddleware.php: adds the credentials of the `auth` option
//! to requests, with HTTP Basic or Digest authentication.
//!
//! Upstream: guzzlehttp/guzzle src/AuthMiddleware.php

use std::fmt;
use std::sync::{Arc, Mutex};

use guzzle_promises::create::rejection_for;
use guzzle_promises::exception::Throws;
use guzzle_promises::{PromiseRef, callback};
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::lazy_open_stream::LazyOpenStream;
use guzzle_psr7::utils::{
    StreamSource, ascii_to_lower, caseless_equals, copy_to_stream, stream_for, stream_from_value,
};
use guzzle_psr7::{HttpFactory, Request, Response, Uri, message, uri_comparator};
use php2rs_compatibility_tools::hash::{Output, hash_hmac};
use php2rs_compatibility_tools::value::random::random_array;
use php2rs_compatibility_tools::value::url::bin2hex;
use php2rs_compatibility_tools::value::{
    Key, PhpArray, PhpObject, PhpString, Thrown, Value, base64,
};
use psr_http_factory::StreamFactoryInterface;
use psr_http_message::{
    MessageInterface, RequestInterface, ResponseInterface, Stream as PsrStream, Uri as PsrUri,
};
use symfony_deprecation_contracts::{Deprecation, with_handler};

use crate::auth::digest_auth::{self, DigestChallenge};
use crate::exception::{
    ResponseClass, TransferException, as_transfer_exception, instance_of, invalid_argument,
};
use crate::php::{
    self, Invokable, as_request, as_response, callable, catch_exception, error, from_thrown, get,
    request_value, response_value, to_thrown,
};
use crate::redirect_middleware::check_factory;
use crate::{host_identity, request_options};

const DIGEST_MAX_RETRIES: i64 = 2;
const CHALLENGE_CACHE_LIMIT: usize = 32;
const DIGEST_RETRIES_OPTION: &str = "__guzzle_digest_retries";
const DIGEST_NONCE_COUNTS_OPTION: &str = "__guzzle_digest_nonce_counts";
const ORIGINAL_SINK_OPTION: &str = "__guzzle_auth_original_sink";
const DIGEST_PROBE_PAYLOAD_HEADERS: [&[u8]; 9] = [
    b"Transfer-Encoding",
    b"Expect",
    b"Trailer",
    b"Content-Range",
    b"Content-Encoding",
    b"Content-MD5",
    b"Digest",
    b"Content-Digest",
    b"Repr-Digest",
];

/// A remembered challenge, to authenticate the next request without a
/// probe.
#[derive(Clone)]
struct Entry {
    challenge: DigestChallenge,
    credentials: Vec<u8>,
    next_nc: i64,
}

/// `$credentialHashSecret` and `$digestChallenges`, oldest first.
#[derive(Default)]
struct State {
    secret: Option<[u8; 32]>,
    challenges: Vec<(Vec<u8>, Entry)>,
}

struct Inner {
    next_handler: Value,
    cnonce_generator: Value,
    reuse_challenges: bool,
    state: Mutex<State>,
}

/// `GuzzleHttp\AuthMiddleware`: the callbacks of its promises share it.
#[expect(
    clippy::disallowed_types,
    reason = "promise callbacks keep `$this`, the same PHP object"
)]
#[derive(Clone)]
pub struct AuthMiddleware(Arc<Inner>);

/// A username and a password.
#[derive(Clone)]
struct Credentials {
    username: Vec<u8>,
    password: Vec<u8>,
}

/// The authentication scheme of the `auth` option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuthType {
    Basic,
    Digest,
}

impl AuthMiddleware {
    /// `GuzzleHttp\AuthMiddleware`.
    pub const CLASS: &'static str = "GuzzleHttp\\AuthMiddleware";

    /// `new AuthMiddleware($nextHandler, $cnonceGenerator,
    /// $reuseChallenges)`: the generator is a callable `fn(): string`, by
    /// default 16 random bytes in hex.
    #[expect(
        clippy::disallowed_types,
        reason = "promise callbacks keep `$this`, the same PHP object"
    )]
    pub fn new(
        next_handler: Value,
        cnonce_generator: Option<Value>,
        reuse_challenges: bool,
    ) -> Self {
        let cnonce_generator = cnonce_generator.unwrap_or_else(|| {
            callable(|_| {
                let bytes = random_array::<16>().map_err(from_thrown)?;
                Ok(Value::String(PhpString::from(bin2hex(&bytes))))
            })
        });
        Self(Arc::new(Inner {
            next_handler,
            cnonce_generator,
            reuse_challenges,
            state: Mutex::default(),
        }))
    }

    /// `$middleware($request, $options)`.
    pub fn invoke(&self, request: &Value, options: &PhpArray) -> Throws<Value> {
        let auth = match get(options, "auth") {
            None | Some(Value::Null | Value::Bool(false) | Value::String(_)) => {
                return self.next(request.clone(), options.clone());
            }
            Some(Value::Array(a)) if a.is_empty() => {
                return self.next(request.clone(), options.clone());
            }
            Some(Value::Array(a)) => a,
            Some(other) => {
                return Err(error(
                    "TypeError",
                    format!(
                        "GuzzleHttp\\AuthMiddleware::normalizeAuth(): Argument #1 ($auth) must be of type array, {} given",
                        other.debug_type()
                    ),
                ));
            }
        };
        let Some((credentials, auth_type)) = normalize_auth(auth)? else {
            return self.next(request.clone(), options.clone());
        };
        let Some(typed) = as_request(request) else {
            return self.next(request.clone(), options.clone());
        };
        match auth_type {
            AuthType::Basic => self.send_basic(typed, options.clone(), &credentials),
            AuthType::Digest => Ok(self.send_digest(typed, options, credentials)?.to_value()),
        }
    }

    fn next(&self, request: Value, options: PhpArray) -> Throws<Value> {
        php::call(&self.0.next_handler, &[request, Value::Array(options)])
    }

    fn send_basic(
        &self,
        request: &Request,
        mut options: PhpArray,
        Credentials { username, password }: &Credentials,
    ) -> Throws<Value> {
        if username.contains(&b':') {
            return Err(invalid_argument(
                "Basic authentication username must not contain a colon",
                0,
                None,
            ));
        }
        if username.iter().chain(password).any(u8::is_ascii_control) {
            return Err(invalid_argument(
                "Basic authentication credentials must not contain ASCII control characters",
                0,
                None,
            ));
        }
        options.remove(&Key::from("auth"));
        let credentials = [username.as_slice(), b":", password].concat();
        let header = format!("Basic {}", base64::encode(&credentials));
        let request = request
            .with_header(b"Authorization", PhpString::from(header).into())
            .map_err(from_thrown)?;
        self.next(request_value(request), options)
    }

    fn send_digest(
        &self,
        request: &Request,
        options: &PhpArray,
        credentials: Credentials,
    ) -> Throws<PromiseRef> {
        let preemptive = if self.0.reuse_challenges {
            self.preemptive_digest_request(request, &credentials)?
        } else {
            None
        };
        let is_preemptive = preemptive.is_some();
        let mut sent_options = withhold_sink(options.clone());
        sent_options.remove(&Key::from("auth"));
        let (sent_request, body_withheld) = match preemptive {
            Some(preemptive) => (preemptive, false),
            None => probe_request(request, options)?,
        };
        if body_withheld {
            sent_options.insert(request_options::EXPECT, Value::Bool(false));
        }
        let promise = php::handle(
            &self.0.next_handler,
            &request_value(sent_request),
            &sent_options,
        )?;
        let on_fulfilled = {
            let (this, request, options) = (self.clone(), request.clone(), options.clone());
            let sent_options = sent_options.clone();
            callback(move |response| {
                let response = response_argument(&response)?;
                let status = response.get_status_code();
                if is_preemptive && status >= 400 && status != 401 {
                    this.clear_digest_challenge(&request);
                }
                this.handle_digest_response(
                    &request,
                    &options,
                    &sent_options,
                    response,
                    &credentials,
                    body_withheld,
                )
            })
        };
        let on_rejected = {
            let (this, request) = (self.clone(), request.clone());
            callback(move |reason| {
                Ok(this
                    .handle_digest_rejection(&request, &sent_options, reason, is_preemptive)
                    .to_value())
            })
        };
        Ok(promise.then(Some(on_fulfilled), Some(on_rejected)))
    }

    /// A request with the `Authorization` header of a remembered
    /// challenge, when one covers the request and it has no body.
    fn preemptive_digest_request(
        &self,
        request: &Request,
        credentials: &Credentials,
    ) -> Throws<Option<Request>> {
        if known_size(&request.get_body())? != Some(0) {
            return Ok(None);
        }
        let Some(key) = digest_cache_key(request) else {
            return Ok(None);
        };
        let Some(entry) = self.entry(&key) else {
            return Ok(None);
        };
        if entry.credentials != self.digest_credential_key(credentials)?
            || !challenge_covers_request(&entry.challenge, request)?
        {
            return Ok(None);
        }
        let Some(authorization) =
            self.authorization(request, &entry.challenge, credentials, entry.next_nc)?
        else {
            return Ok(None);
        };
        if let Some((_, entry)) = php::lock(&self.0.state)
            .challenges
            .iter_mut()
            .find(|(k, _)| *k == key)
        {
            entry.next_nc += 1;
        }
        request
            .with_header(b"Authorization", authorization.into())
            .map(Some)
            .map_err(from_thrown)
    }

    /// `DigestAuth::authorizationHeader()` with a new cnonce.
    fn authorization(
        &self,
        request: &Request,
        challenge: &DigestChallenge,
        credentials: &Credentials,
        nc: i64,
    ) -> Throws<Option<PhpString>> {
        let cnonce = php::call(&self.0.cnonce_generator, &[])?;
        let Value::String(cnonce) = cnonce else {
            return Err(error(
                "TypeError",
                format!(
                    "GuzzleHttp\\Auth\\DigestAuth::authorizationHeader(): Argument #5 ($cnonce) must be of type string, {} given",
                    cnonce.debug_type()
                ),
            ));
        };
        digest_auth::authorization_header(
            request,
            challenge,
            &credentials.username,
            &credentials.password,
            cnonce.as_bytes(),
            format!("{nc:08x}").as_bytes(),
        )
    }

    /// `handleDigestResponse()`: the response, or the promise of the
    /// request sent again with the answer to its challenge.
    fn handle_digest_response(
        &self,
        request: &Request,
        options: &PhpArray,
        probe_options: &PhpArray,
        response: &Response,
        credentials: &Credentials,
        body_withheld: bool,
    ) -> Throws<Value> {
        let restored =
            || restore_original_sink(request, response, probe_options).map(response_value);
        let status = response.get_status_code();
        if status != 401 {
            if self.0.reuse_challenges && response.has_header(b"Authentication-Info") {
                self.clear_digest_challenge(request);
            }
            let response = restore_original_sink(request, response, probe_options)?;
            if body_withheld && status != 407 && !is_redirect_like_response(&response) {
                return Err(response_exception(
                    "Digest authentication failed because the server did not issue a challenge; the request was probed without its body",
                    request,
                    &response,
                    None,
                ));
            }
            return Ok(response_value(response));
        }
        let mut previous_entry = None;
        if self.0.reuse_challenges {
            previous_entry = digest_cache_key(request).and_then(|key| self.entry(&key));
            self.clear_digest_challenge(request);
        }
        let Some(challenge) = digest_auth::select_challenge(response) else {
            return restored();
        };
        let retries = match get(options, DIGEST_RETRIES_OPTION) {
            Some(Value::Int(retries)) => *retries,
            _ => 0,
        };
        if (retries > 0 && !challenge.stale) || retries >= DIGEST_MAX_RETRIES {
            return restored();
        }
        if let Err(thrown) = rewind_body_for_retry(request, body_withheld) {
            let e = catch_exception(thrown)?;
            let response = restore_original_sink(request, response, probe_options)?;
            return Err(response_exception(
                "Digest authentication failed because the request body could not be rewound",
                request,
                &response,
                Some(e),
            ));
        }
        let mut nonce_counts = digest_nonce_counts_from_options(options);
        if let Some(previous) = previous_entry
            && previous.credentials == self.digest_credential_key(credentials)?
        {
            remember_digest_nonce_count(&mut nonce_counts, &previous.challenge, previous.next_nc);
        }
        let nc = match nonce_counts.get(&digest_nonce_count_key(&challenge)) {
            Some(Value::Int(nc)) if challenge.qop.is_some() => *nc,
            _ => 1,
        };
        let Some(authorization) = self.authorization(request, &challenge, credentials, nc)? else {
            return restored();
        };
        response.get_body().close().map_err(from_thrown)?;
        remember_digest_nonce_count(&mut nonce_counts, &challenge, nc + 1);

        let mut retry_options = options.clone();
        retry_options.insert(DIGEST_RETRIES_OPTION, Value::Int(retries + 1));
        retry_options.insert(DIGEST_NONCE_COUNTS_OPTION, Value::Array(nonce_counts));
        let mut downstream_options = retry_options.clone();
        downstream_options.remove(&Key::from(DIGEST_NONCE_COUNTS_OPTION));
        downstream_options.remove(&Key::from(request_options::DELAY));
        let mut downstream_options = withhold_sink(downstream_options);
        downstream_options.remove(&Key::from("auth"));
        let retry_request = request
            .with_header(b"Authorization", authorization.into())
            .map_err(from_thrown)?;
        self.send_digest_retry(
            retry_request,
            retry_options,
            downstream_options,
            credentials.clone(),
            challenge,
            nc,
        )
        .map(|promise| promise.to_value())
    }

    /// The end of `handleDigestResponse()`: sends the request with the
    /// answer to `challenge`.
    fn send_digest_retry(
        &self,
        retry_request: Request,
        retry_options: PhpArray,
        downstream_options: PhpArray,
        credentials: Credentials,
        challenge: DigestChallenge,
        nc: i64,
    ) -> Throws<PromiseRef> {
        let promise = php::handle(
            &self.0.next_handler,
            &request_value(retry_request.clone()),
            &downstream_options,
        )?;
        let on_fulfilled = {
            let this = self.clone();
            let (retry_request, downstream_options) =
                (retry_request.clone(), downstream_options.clone());
            callback(move |response| {
                let response = response_argument(&response)?;
                if this.0.reuse_challenges && is_cacheable_digest_success(response) {
                    this.store_digest_challenge(&retry_request, &challenge, &credentials, nc + 1)?;
                }
                this.handle_digest_response(
                    &retry_request,
                    &retry_options,
                    &downstream_options,
                    response,
                    &credentials,
                    false,
                )
            })
        };
        let on_rejected = {
            let this = self.clone();
            callback(move |reason| {
                Ok(this
                    .handle_digest_rejection(&retry_request, &downstream_options, reason, false)
                    .to_value())
            })
        };
        Ok(promise.then(Some(on_fulfilled), Some(on_rejected)))
    }

    fn handle_digest_rejection(
        &self,
        request: &Request,
        options: &PhpArray,
        reason: Value,
        preemptive: bool,
    ) -> PromiseRef {
        if self.0.reuse_challenges
            && let Some(response) =
                as_transfer_exception(&reason).and_then(TransferException::get_response)
            && (response.get_status_code() == 401
                || response.has_header(b"Authentication-Info")
                || (preemptive && response.get_status_code() >= 400))
        {
            self.clear_digest_challenge(request);
        }
        restore_original_sink_on_rejection(options, reason)
    }

    fn entry(&self, key: &[u8]) -> Option<Entry> {
        php::lock(&self.0.state)
            .challenges
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, entry)| entry.clone())
    }

    fn store_digest_challenge(
        &self,
        request: &Request,
        challenge: &DigestChallenge,
        credentials: &Credentials,
        next_nc: i64,
    ) -> Throws<()> {
        let Some(key) = digest_cache_key(request) else {
            return Ok(());
        };
        if challenge.qop.is_none() {
            return Ok(());
        }
        let entry = Entry {
            challenge: challenge.clone(),
            credentials: self.digest_credential_key(credentials)?,
            next_nc,
        };
        let mut state = php::lock(&self.0.state);
        state.challenges.retain(|(k, _)| *k != key);
        if state.challenges.len() >= CHALLENGE_CACHE_LIMIT {
            state.challenges.remove(0);
        }
        state.challenges.push((key, entry));
        drop(state);
        Ok(())
    }

    fn clear_digest_challenge(&self, request: &Request) {
        if let Some(key) = digest_cache_key(request) {
            php::lock(&self.0.state)
                .challenges
                .retain(|(k, _)| *k != key);
        }
    }

    /// `digestCredentialKey()`: an HMAC of the credentials, so that the
    /// cache does not hold them.
    fn digest_credential_key(&self, credentials: &Credentials) -> Throws<Vec<u8>> {
        let known = php::lock(&self.0.state).secret;
        let secret = if let Some(secret) = known {
            secret
        } else {
            let secret = random_array().map_err(from_thrown)?;
            *php::lock(&self.0.state).secret.get_or_insert(secret)
        };
        let data = [
            credentials.username.as_slice(),
            b"\0",
            &credentials.password,
        ]
        .concat();
        let hash = hash_hmac(b"sha256", &data, &secret, Output::Binary).map_err(from_thrown)?;
        Ok(hash.as_bytes().to_vec())
    }
}

/// The `ResponseInterface $response` argument of a promise callback.
fn response_argument(value: &Value) -> Throws<&Response> {
    as_response(value).ok_or_else(|| {
        error(
            "TypeError",
            format!(
                "GuzzleHttp\\AuthMiddleware::GuzzleHttp\\{{closure}}(): Argument #1 ($response) must be of type Psr\\Http\\Message\\ResponseInterface, {} given",
                value.debug_type()
            ),
        )
    })
}

fn response_exception(
    message: impl Into<PhpString>,
    request: &Request,
    response: &Response,
    previous: Option<Value>,
) -> Value {
    TransferException::response(
        ResponseClass::Response,
        message,
        request.clone(),
        response.clone(),
        previous,
    )
    .into_value()
}

/// `probeRequest()`: the request without its body, to ask for a
/// challenge, and whether a body was withheld.
fn probe_request(request: &Request, options: &PhpArray) -> Throws<(Request, bool)> {
    let mut probe = request.without_header(b"Authorization");
    if known_size(&probe.get_body())? == Some(0) {
        return Ok((probe, false));
    }
    probe = probe
        .with_body(empty_stream(options)?)
        .and_then(|probe| probe.with_header(b"Content-Length", PhpString::from("0").into()))
        .map_err(from_thrown)?;
    for header in DIGEST_PROBE_PAYLOAD_HEADERS {
        probe = probe.without_header(header);
    }
    Ok((probe, true))
}

/// A new `php://temp` stream of the `stream_factory` option.
fn empty_stream(options: &PhpArray) -> Throws<PsrStream> {
    check_factory(
        options,
        request_options::STREAM_FACTORY,
        "Psr\\Http\\Message\\StreamFactoryInterface",
    )?;
    HttpFactory::new().create_stream(b"").map_err(from_thrown)
}

fn is_cacheable_digest_success(response: &Response) -> bool {
    (200..400).contains(&response.get_status_code()) && !response.has_header(b"Authentication-Info")
}

fn digest_nonce_counts_from_options(options: &PhpArray) -> PhpArray {
    let mut normalized = PhpArray::new();
    if let Some(Value::Array(counts)) = get(options, DIGEST_NONCE_COUNTS_OPTION) {
        for (key, next_nc) in counts.iter() {
            if !matches!(key, Key::Int(_))
                && matches!(next_nc, Value::Int(nc) if *nc > 0 && *nc < i64::MAX)
            {
                normalized.insert(key.clone(), next_nc.clone());
            }
        }
    }
    normalized
}

fn digest_nonce_count_key(challenge: &DigestChallenge) -> Key {
    let qop = challenge
        .qop
        .as_ref()
        .map_or(b"".as_slice(), PhpString::as_bytes);
    let parts = [
        challenge.realm.as_bytes(),
        challenge.nonce.as_bytes(),
        qop,
        challenge.algorithm.header.as_bytes(),
    ];
    Key::from_bytes(&parts.join(b"\0".as_slice()))
}

fn remember_digest_nonce_count(counts: &mut PhpArray, challenge: &DigestChallenge, next_nc: i64) {
    if challenge.qop.is_none() {
        return;
    }
    let key = digest_nonce_count_key(challenge);
    let current = match counts.get(&key) {
        Some(Value::Int(nc)) => *nc,
        _ => 1,
    };
    counts.insert(key, Value::Int(current.max(next_nc)));
}

/// `digestCacheKey()`: the origin and `Host` header of an HTTP request.
fn digest_cache_key(request: &Request) -> Option<Vec<u8>> {
    let uri = request.get_uri();
    let scheme = ascii_to_lower(uri.get_scheme().as_bytes());
    let host = host_identity::canonical_host(uri.get_host().as_bytes());
    let default_port = match scheme.as_slice() {
        b"http" => 80,
        b"https" => 443,
        _ => return None,
    };
    if host.is_empty() {
        return None;
    }
    let port = uri.get_port().unwrap_or(default_port).to_string();
    let host_header =
        host_identity::canonical_host_header(request.get_header_line(b"Host").as_bytes());
    let mut key = scheme;
    key.extend_from_slice(b"://");
    key.extend_from_slice(&host);
    key.push(b':');
    key.extend_from_slice(port.as_bytes());
    key.push(b'|');
    key.extend_from_slice(&host_header);
    Some(key)
}

fn challenge_covers_request(challenge: &DigestChallenge, request: &Request) -> Throws<bool> {
    if challenge.domain.is_empty() {
        return Ok(true);
    }
    let target = request.get_request_target();
    for space in &challenge.domain {
        if let Some(prefix) = protection_space_path(space.as_bytes(), request)?
            && target.as_bytes().starts_with(&prefix)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `Ok(None)` for an `\InvalidArgumentException`, which upstream catches.
fn unless_invalid<T>(result: Result<T, Thrown>) -> Throws<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(thrown) => {
            let e = from_thrown(thrown);
            if instance_of(&e, "InvalidArgumentException") {
                Ok(None)
            } else {
                Err(e)
            }
        }
    }
}

/// `protectionSpacePath()`: the path prefix that a URI of the
/// challenge's `domain` covers on the request's origin.
fn protection_space_path(space: &[u8], request: &Request) -> Throws<Option<Vec<u8>>> {
    if space.is_empty() {
        return Ok(None);
    }
    if space.starts_with(b"/") {
        return Ok(Some(space.to_vec()));
    }
    let uri = with_handler(|_: &Deprecation| {}, || Uri::new(space));
    let Some(uri) = unless_invalid(uri)? else {
        return Ok(None);
    };
    if uri_comparator::is_cross_origin(&*uri, &*effective_request_uri(request)?) {
        return Ok(None);
    }
    let mut prefix = uri.get_path().as_bytes().to_vec();
    if prefix.is_empty() {
        prefix.push(b'/');
    }
    let query = uri.get_query();
    if !query.as_bytes().is_empty() {
        prefix.push(b'?');
        prefix.extend_from_slice(query.as_bytes());
    }
    Ok(Some(prefix))
}

/// `effectiveRequestUri()`: the request's URI with the authority of its
/// `Host` header.
fn effective_request_uri(request: &Request) -> Throws<PsrUri> {
    let uri = request.get_uri();
    let host = request.get_header_line(b"Host");
    if host.as_bytes().is_empty() || caseless_equals(host.as_bytes(), uri.get_host().as_bytes()) {
        return Ok(uri);
    }
    let authority = Uri::new(&[b"//", host.as_bytes()].concat());
    let effective = authority.and_then(|authority| {
        if authority.get_host().as_bytes().is_empty() {
            return Ok(uri.clone());
        }
        uri.with_host(authority.get_host().as_bytes())?
            .with_port(authority.get_port())
    });
    Ok(unless_invalid(effective)?.unwrap_or(uri))
}

fn is_redirect_like_response(response: &Response) -> bool {
    response.has_header(b"Location")
        && matches!(response.get_status_code(), 301 | 302 | 303 | 307 | 308)
}

/// The size of the body, `None` when it is unknown or asking for it
/// throws an `\Exception`.
fn known_size(body: &PsrStream) -> Throws<Option<i64>> {
    body.get_size()
        .or_else(|thrown| catch_exception(thrown).map(|_| None))
}

fn rewind_body_for_retry(request: &Request, body_withheld: bool) -> Result<(), Thrown> {
    let body = request.get_body();
    if !body_withheld {
        match body.get_size() {
            Ok(Some(0)) => return Ok(()),
            Err(thrown) => {
                catch_exception(thrown).map_err(|e| to_thrown(&e))?;
            }
            Ok(_) => {}
        }
        return message::rewind_body(request);
    }
    if body.is_seekable() {
        body.rewind()?;
    }
    Ok(())
}

/// `withholdSink()`: the response to a probe must not reach the `sink`
/// option.
///
/// Without a sink every handler call buffers into a stream of its own, so a
/// call repeated below this middleware cannot add to an earlier body.
fn withhold_sink(mut options: PhpArray) -> PhpArray {
    // A key inherited from above is not this call's sink to restore.
    options.remove(&Key::from(ORIGINAL_SINK_OPTION));
    if matches!(
        get(&options, request_options::SINK),
        None | Some(Value::Null)
    ) {
        return options;
    }
    if let Some(sink) = options.remove(&Key::from(request_options::SINK)) {
        options.insert(ORIGINAL_SINK_OPTION, sink);
    }
    options
}

fn restore_original_sink(
    request: &Request,
    response: &Response,
    options: &PhpArray,
) -> Throws<Response> {
    let Some(sink) = get(options, ORIGINAL_SINK_OPTION) else {
        return Ok(response.clone());
    };
    copy_to_original_sink(response, sink).map_err(|e| {
        if !instance_of(&e, "Exception") {
            return e;
        }
        let message = to_thrown(&e).message;
        let message = if message.as_bytes().is_empty() {
            PhpString::from("Failed to write the response body")
        } else {
            message
        };
        response_exception(message, request, response, Some(e))
    })
}

fn copy_to_original_sink(response: &Response, sink: &Value) -> Throws<Response> {
    let source = response.get_body();
    if source.is_seekable() {
        source.rewind().map_err(from_thrown)?;
    }
    let target = stream_for_original_sink(sink)?;
    copy_to_stream(&*source, &*target, -1).map_err(from_thrown)?;
    if target.is_seekable() {
        target.rewind().map_err(from_thrown)?;
    }
    response.with_body(target).map_err(from_thrown)
}

fn restore_original_sink_on_rejection(options: &PhpArray, reason: Value) -> PromiseRef {
    if get(options, ORIGINAL_SINK_OPTION).is_none() {
        return rejection_for(reason);
    }
    let replaced = as_transfer_exception(&reason).and_then(|e| {
        let response = e.get_response()?;
        // A transfer that fails before a body byte leaves the sink
        // untouched.
        let body = response.get_body();
        if !body.is_readable() {
            return None;
        }
        match body.get_size().map_err(from_thrown) {
            Ok(Some(0)) => return None,
            // PHP catches an `\Exception` and copies.
            Err(e) if !instance_of(&e, "Exception") => return Some(e),
            Ok(_) | Err(_) => {}
        }
        Some(
            restore_original_sink(e.get_request(), response, options)
                .and_then(|response| e.with_response(response, None))
                .map_or_else(|thrown| thrown, TransferException::into_value),
        )
    });
    rejection_for(replaced.unwrap_or(reason))
}

/// `streamForOriginalSink()`: closing the stream of a resource leaves the
/// resource open.
fn stream_for_original_sink(sink: &Value) -> Throws<PsrStream> {
    if let Value::String(filename) = sink {
        return Ok(LazyOpenStream::new(filename.as_bytes(), b"w+"));
    }
    if matches!(sink, Value::Resource(_)) {
        let stream =
            stream_for(StreamSource::Value(sink.clone()), &PhpArray::new()).map_err(from_thrown)?;
        let detached = stream.clone();
        let methods = FnMethods::new().close(move || {
            detached.detach();
            Ok(())
        });
        return Ok(FnStream::decorate(&stream, methods));
    }
    stream_from_value(sink).ok_or_else(|| {
        invalid_argument(
            "sink must be a resource, string, or Psr\\Http\\Message\\StreamInterface",
            0,
            None,
        )
    })
}

/// `AuthMiddleware::normalizeAuth($auth)`: the username, password and
/// type; `None` for a type this middleware does not handle.
fn normalize_auth(auth: &PhpArray) -> Throws<Option<(Credentials, AuthType)>> {
    let name = match auth.get(&Key::Int(2)) {
        None | Some(Value::Null) => b"basic".to_vec(),
        Some(Value::String(name)) => ascii_to_lower(name.as_bytes()),
        Some(_) => return Err(invalid_argument("auth type must be a string", 0, None)),
    };
    let auth_type = match name.as_slice() {
        b"basic" => AuthType::Basic,
        b"digest" => AuthType::Digest,
        _ => return Ok(None),
    };
    let (Some(Value::String(username)), Some(Value::String(password))) =
        (auth.get(&Key::Int(0)), auth.get(&Key::Int(1)))
    else {
        return Err(invalid_argument(
            "auth must contain username and password strings",
            0,
            None,
        ));
    };
    let credentials = Credentials {
        username: username.as_bytes().to_vec(),
        password: password.as_bytes().to_vec(),
    };
    Ok(Some((credentials, auth_type)))
}

impl Invokable for AuthMiddleware {
    fn invoke(&self, arguments: &[Value]) -> Throws<Value> {
        let (request, options) = php::request_and_options(arguments)?;
        Self::invoke(self, &request, &options)
    }
}

impl PhpObject for AuthMiddleware {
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

impl fmt::Debug for AuthMiddleware {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthMiddleware").finish_non_exhaustive()
    }
}
