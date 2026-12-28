//! The part of CurlFactory.php after a transfer: the promise for its
//! outcome.
//!
//! The branches for PHP before 8.1.17 and 8.2.4 are left out.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/CurlFactory.php

use guzzle_promises::create::{promise_for, rejection_for};
use guzzle_promises::exception::Throws;
use guzzle_promises::promise_interface::PromiseRef;
use guzzle_psr7::uri_redactor::{redact_uri_for_message, redact_user_info_in_string};
use guzzle_psr7::utils::{ascii_to_lower, caseless_contains};
use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::curl::constants::{
    CURLE_ABORTED_BY_CALLBACK, CURLE_OPERATION_TIMEOUTED, CURLE_TOO_MANY_REDIRECTS,
    CURLINFO_APPCONNECT_TIME, CURLINFO_HEADER_SIZE, CURLINFO_REDIRECT_TIME,
};
use php2rs_compatibility_tools::curl::{curl_error, curl_getinfo};
use php2rs_compatibility_tools::value as php_value;
use php2rs_compatibility_tools::value::string::trim;
use php2rs_compatibility_tools::value::url::rawurldecode;
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Thrown, Value};
use psr_http_message::{MessageInterface as _, RequestInterface as _, ResponseInterface as _};

use super::CurlFactoryInterface;
use crate::exception::{NetworkClass, ResponseClass, TransferClass, TransferException};
use crate::handler::easy_handle::{EasyHandle, EasyRef, Failures};
use crate::handler::uri_diagnostic;
use crate::php::{
    as_int, call, catch_exception, get, isset, request_value, response_value, to_thrown,
};
use crate::transfer_stats::TransferStats;

/// A handler to send a request again with.
pub type Handler<'a> = &'a dyn Fn(&Request, &PhpArray) -> Throws<PromiseRef>;

/// libcurl's `CURLE_SEND_FAIL_REWIND`.
pub(super) const CURLE_SEND_FAIL_REWIND: i64 = 65;

/// The option in which a request that is sent again counts the attempts.
const CURL_RETRIES: &str = "_curl_retries";

/// `CURL_CONNECTION_ERRORS`: no connection to the proxy or the host, and
/// the TLS errors of the handshake.
const CONNECTION_ERRORS: [i64; 13] = [5, 6, 7, 35, 51, 60, 83, 90, 91, 96, 97, 98, 101];
/// `CURL_NETWORK_ERRORS`: the connection broke.
const NETWORK_ERRORS: [i64; 7] = [16, 18, 52, 55, 56, 92, 95];
/// `CURL_RESPONSE_TRANSFER_ERRORS`: the response could not be read.
const RESPONSE_TRANSFER_ERRORS: [i64; 3] = [8, 23, 61];

const CONNECT_TIMEOUT_ERRORS: [&str; 7] = [
    "Connection timed out",
    "Connection timeout",
    "Connection time-out",
    "Resolving timed out",
    "name lookup timed out",
    "Proxy CONNECT aborted due to timeout",
    "SSL connection timeout",
];

/// `createErrorContext($easy)`.
pub struct ErrorContext {
    /// libcurl's message.
    pub error: Vec<u8>,
    /// `CURLINFO_HEADER_SIZE`.
    pub header_size: i64,
}

/// `CurlFactory::finish($handler, $easy, $factory)`: gives the handle back
/// to the factory and makes the promise of the outcome.
pub fn finish(
    handler: Handler<'_>,
    easy_ref: &EasyRef,
    factory: &dyn CurlFactoryInterface,
) -> Throws<PromiseRef> {
    let easy = {
        let mut easy = easy_ref.lock();
        settle(&mut easy)?;
        easy.clone()
    };

    let on_stats = get(&easy.options, "on_stats")
        .filter(|_| isset(&easy.options, "on_stats"))
        .cloned();
    let stats = match on_stats {
        Some(on_stats) => Some((on_stats, create_stats(&easy)?)),
        None => None,
    };

    let is_failure = easy.errno != 0 || has_local_failure(&easy);
    let Some(response) = easy.response.clone().filter(|_| !is_failure) else {
        return finish_error(handler, easy, easy_ref, factory, stats);
    };
    factory.release(easy_ref)?;

    if let Some(failure) = finalize(&easy, &response)? {
        let reason = failure.into_value();
        if let Some((on_stats, stats)) = stats {
            // The exception instead of errno 0, as the stream handler does
            let stats = TransferStats::new(
                easy.request.clone(),
                Some(response),
                stats.get_transfer_time(),
                reason.clone(),
                stats.get_handler_stats().clone(),
            );
            call(&on_stats, &[stats.into_value()])?;
        }
        return Ok(rejection_for(reason));
    }

    report(stats)?;
    Ok(promise_for(response_value(response)))
}

/// `$onStats($stats)`.
fn report(stats: Option<(Value, TransferStats)>) -> Throws<()> {
    if let Some((on_stats, stats)) = stats {
        call(&on_stats, &[stats.into_value()])?;
    }
    Ok(())
}

/// The first part of `finish()`: what the transfer's outcome is.
fn settle(easy: &mut EasyHandle) -> Throws<()> {
    if easy.errno == 0 {
        // libcurl leaves no rewind pending when it completes a transfer
        easy.body_rewind_pending = false;
    }
    if is_refused_expect_replay(easy) {
        // The 417 response is the outcome, less the body libcurl discarded
        let response = easy.response.take();
        easy.response = response.map(|response| {
            let response = response.without_header(b"Content-Length");
            response.without_header(b"Content-Encoding")
        });
        easy.errno = 0;
    }
    if easy.body_rewind_skipped {
        // The failure that libcurl did not report
        easy.errno = CURLE_SEND_FAIL_REWIND;
    }
    if easy.errno == CURLE_SEND_FAIL_REWIND {
        // A later header block may have cleared the response by now
        if easy.response.is_none() {
            easy.response.clone_from(&easy.cleared_response);
        }
        return Ok(());
    }
    // libcurl restarted the request after this response if its redirect
    // time has moved. A failed rewind may still be about that response.
    if easy.failures.body_rewind.is_none()
        && easy.failures.body_rewind_timeout.is_none()
        && let Some(attempt) = easy.response_attempt
        && !is_same_attempt(attempt, redirect_time(easy)?)
    {
        easy.response = None;
    }
    Ok(())
}

/// `===` of two redirect times that libcurl gave.
pub(super) const fn is_same_attempt(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits()
}

/// `curl_getinfo($easy->handle, CURLINFO_REDIRECT_TIME)`.
pub(super) fn redirect_time(easy: &EasyHandle) -> Throws<f64> {
    let time = curl_getinfo(easy.handle()?, Some(CURLINFO_REDIRECT_TIME));
    Ok(match time {
        Value::Float(time) => time,
        _ => 0.0,
    })
}

/// The last steps of a good response: rewinds its body and calls
/// `on_trailers`. Gives the exception of a step that failed.
fn finalize(easy: &EasyHandle, response: &Response) -> Throws<Option<TransferException>> {
    let exception = |message: PhpString, previous: Value| {
        TransferException::response(
            ResponseClass::Response,
            message,
            easy.request.clone(),
            response.clone(),
            Some(previous),
        )
    };

    let body = response.get_body();
    if body.is_seekable()
        && let Err(thrown) = body.rewind()
    {
        let (message, thrown) = caught(thrown, "Failed to rewind the response body")?;
        return Ok(Some(exception(message, thrown)));
    }

    let on_trailers = get(&easy.options, "on_trailers");
    if let Some(on_trailers) = on_trailers.filter(|_| isset(&easy.options, "on_trailers")) {
        let arguments = [
            Value::Array(headers_from_trailer_lines(&easy.trailers)),
            response_value(response.clone()),
            request_value(easy.request.clone()),
        ];
        if let Err(thrown) = call(on_trailers, &arguments) {
            let message = "An error was encountered during the on_trailers event";
            return Ok(Some(exception(message.into(), thrown)));
        }
    }
    Ok(None)
}

/// `catch (\Exception $e)`: the exception and its message, or `default`
/// for an empty one. An `\Error` goes on.
pub(super) fn caught(thrown: Thrown, default: &str) -> Throws<(PhpString, Value)> {
    let message = or_default(thrown.message.clone(), default);
    Ok((message, catch_exception(thrown)?))
}

fn or_default(message: PhpString, default: &str) -> PhpString {
    if message.is_empty() {
        default.into()
    } else {
        message
    }
}

/// `headersFromTrailerLines($lines)`.
fn headers_from_trailer_lines(lines: &[PhpString]) -> PhpArray {
    let mut headers = PhpArray::new();
    for line in lines {
        let mut parts = line.as_bytes().splitn(2, |&b| b == b':');
        let name = trim(parts.next().unwrap_or_default());
        let key = Key::from_bytes(&ascii_to_lower(name));
        let value = Value::from(PhpString::from(trim(parts.next().unwrap_or_default())));
        if let Some(Value::Array(values)) = headers.get_mut(&key) {
            let _ = values.push(value);
        } else {
            headers.insert(key, Value::Array(PhpArray::list([value])));
        }
    }
    headers
}

/// `createStats($easy)`.
fn create_stats(easy: &EasyHandle) -> Throws<TransferStats> {
    let handle = easy.handle()?;
    let mut stats = match curl_getinfo(handle, None) {
        Value::Array(stats) => stats,
        _ => PhpArray::new(),
    };
    let total_time = stats.get(&Key::from("total_time")).cloned();
    let total_time = total_time.unwrap_or_default();
    let appconnect_time = curl_getinfo(handle, Some(CURLINFO_APPCONNECT_TIME));
    if easy.failures.create_response.is_some() {
        stats = PhpArray::new();
        stats.insert("total_time", total_time.clone());
    }
    stats.insert("appconnect_time", appconnect_time);

    let error_data = match &easy.failures {
        Failures {
            response_header: Some(e),
            ..
        }
        | Failures {
            response_body_size: Some(e),
            ..
        } => e.clone(),
        _ => Value::Int(easy.errno),
    };
    Ok(TransferStats::new(
        easy.request.clone(),
        easy.response.clone(),
        match total_time {
            Value::Float(time) => Some(time),
            _ => None,
        },
        error_data,
        redact_handler_stats(stats),
    ))
}

/// `redactHandlerStats($stats)`.
pub fn redact_handler_stats(mut stats: PhpArray) -> PhpArray {
    for key in ["url", "redirect_url"].map(Key::from) {
        if let Some(Value::String(url)) = stats.get_mut(&key) {
            *url = PhpString::from(redact_url_user_info(url.as_bytes()));
        }
    }
    stats
}

/// `redactUrlUserInfo($url)`.
fn redact_url_user_info(url: &[u8]) -> Vec<u8> {
    let authority_end = |part: &[u8]| {
        part.iter()
            .position(|b| b"/?#".contains(b))
            .unwrap_or(part.len())
    };
    // A redirect URL without a scheme is a Location libcurl could not parse
    let scheme = match find(url, b"://") {
        Some(scheme) if scheme <= authority_end(url) => scheme,
        _ => return url.to_vec(),
    };
    let (scheme, rest) = url.split_at(scheme + 3);
    let authority = &rest[..authority_end(rest)];
    match authority.iter().rposition(|&b| b == b'@') {
        None | Some(0) => url.to_vec(),
        Some(at) => [scheme, b"***", &rest[at..]].concat(),
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// `finishError($handler, $easy, $factory, $stats, $onStats)`.
fn finish_error(
    handler: Handler<'_>,
    mut easy: EasyHandle,
    easy_ref: &EasyRef,
    factory: &dyn CurlFactoryInterface,
    stats: Option<(Value, TransferStats)>,
) -> Throws<PromiseRef> {
    let handle = easy.handle()?;
    let header_size = curl_getinfo(handle, Some(CURLINFO_HEADER_SIZE));
    let mut context = ErrorContext {
        error: curl_error(handle).as_bytes().to_vec(),
        header_size: as_int(&header_size).unwrap_or_default(),
    };

    if should_retry_failed_rewind(&easy, &context) {
        // Released after the retry has been sent, so that the new transfer
        // cannot get this handle
        let result = report(stats).and_then(|()| retry_failed_rewind(handler, &mut easy, context));
        factory.release(easy_ref)?;
        return result;
    }
    easy.handle = None;
    factory.release(easy_ref)?;
    report(stats)?;

    if is_response_rewind_failure(&easy) {
        let code = easy.response.as_ref().map(Response::get_status_code);
        context.error = if matches!(code, Some(401 | 407)) {
            "The server issued an authentication challenge after the request body had already \
             been sent, and the body could not be rewound to resend it. The request was not \
             retried because a retry replays the same challenge. See \
             https://bugs.php.net/bug.php?id=47204 for more information."
        } else {
            "The server responded after the request body had already been sent, and the body \
             could not be rewound for libcurl's automatic retry. The request was not retried \
             because a retry replays the same response. See \
             https://bugs.php.net/bug.php?id=47204 for more information."
        }
        .into();
    } else if easy.errno == 0 && easy.response.is_none() {
        context.error =
            "The connection closed before a complete response header block was received".into();
    }
    Ok(rejection(&easy, &context, None))
}

/// `hasLocalFailure($easy)`.
const fn has_local_failure(easy: &EasyHandle) -> bool {
    let failures = &easy.failures;
    failures.body_read_timeout.is_some()
        || failures.body_rewind_timeout.is_some()
        || failures.body_rewind.is_some()
        || failures.body_read.is_some()
        || failures.response_header.is_some()
        || failures.sink_write_timeout.is_some()
        || failures.sink_write.is_some()
        || easy.sink_write_incomplete
        || failures.response_body_size.is_some()
}

/// `shouldRetryFailedRewind($easy)`: a reused connection died before any
/// response, and libcurl could not rewind the body to send it again.
/// Without a response libcurl before 7.61.1 reports success instead.
const fn should_retry_failed_rewind(easy: &EasyHandle, context: &ErrorContext) -> bool {
    if has_local_failure(easy) || is_response_rewind_failure(easy) {
        return false;
    }
    easy.errno == CURLE_SEND_FAIL_REWIND
        || (easy.errno == 0
            && easy.headers.is_empty()
            && easy.response_body_bytes == 0
            && context.header_size == 0)
}

/// `isResponseRewindFailure($easy)`: libcurl could not send the body again
/// in reply to a response; a retry would get the same response.
const fn is_response_rewind_failure(easy: &EasyHandle) -> bool {
    easy.errno == CURLE_SEND_FAIL_REWIND && easy.response.is_some() && !has_local_failure(easy)
}

/// Whether the request has an `Expect: 100-continue`.
pub(super) fn expects_continue(request: &Request) -> bool {
    let expect = request.get_header_line(b"Expect");
    caseless_contains(expect.as_bytes(), b"100-continue")
}

/// `isRefusedExpectReplay($easy)`: the redirect limit kept libcurl from
/// sending the request again after a 417.
fn is_refused_expect_replay(easy: &EasyHandle) -> bool {
    let status = easy.response.as_ref().map(Response::get_status_code);
    easy.errno == CURLE_TOO_MANY_REDIRECTS
        && status == Some(417)
        && easy.failures.progress.is_none()
        && !easy.progress_aborted
        && expects_continue(&easy.request)
}

/// `createRejection($easy, $ctx, $previous)`.
pub fn rejection(easy: &EasyHandle, context: &ErrorContext, previous: Option<Value>) -> PromiseRef {
    if let Some(reason) = local_rejection(easy) {
        return rejection_for(reason);
    }

    let request = || easy.request.clone();
    let message = error_message(easy, &context.error);
    let network =
        |class| TransferException::network(class, message.clone(), request(), previous.clone());
    let error = match &easy.response {
        Some(response) => {
            let class = if easy.errno == CURLE_OPERATION_TIMEOUTED {
                ResponseClass::ResponseTimeout
            } else if is_response_transfer_error(easy.errno) {
                ResponseClass::ResponseTransfer
            } else {
                ResponseClass::Response
            };
            let response = response.clone();
            TransferException::response(class, message, request(), response, previous)
        }
        None if easy.errno == CURLE_OPERATION_TIMEOUTED => {
            network(if is_connect_timeout_error(&context.error) {
                NetworkClass::ConnectTimeout
            } else {
                NetworkClass::NetworkTimeout
            })
        }
        None if CONNECTION_ERRORS.contains(&easy.errno) => network(NetworkClass::Connect),
        // libcurl reports no error when the connection closes inside a
        // header block
        None if NETWORK_ERRORS.contains(&easy.errno)
            || (easy.errno == 0 && easy.response_body_bytes == 0 && context.header_size > 0) =>
        {
            network(NetworkClass::Network)
        }
        None => TransferException::new(TransferClass::Request, message, request(), 0, previous),
    };
    rejection_for(error.into_value())
}

/// The exception of a failure on this side of libcurl, the first one in
/// upstream's order.
fn local_rejection(easy: &EasyHandle) -> Option<Value> {
    let failures = &easy.failures;
    if let Some(previous) = &failures.create_response {
        let error = TransferException::new(
            TransferClass::Request,
            "An error was encountered while creating the response",
            easy.request.clone(),
            0,
            Some(previous.clone()),
        );
        return Some(error.into_value());
    }
    if let Some(failure) = &failures.response_header {
        return Some(failure.clone());
    }

    let fixed = |previous: &Option<Value>, message: &str| {
        previous
            .clone()
            .map(|e| (PhpString::from(message), Some(e)))
    };
    let own = |previous: &Option<Value>, default: &str| {
        previous
            .clone()
            .map(|e| (or_default(to_thrown(&e).message, default), Some(e)))
    };
    let headers = "An error was encountered during the on_headers event";
    let progress = "An error was encountered during the progress event";
    let read_timeout = "Timed out while reading the request body";
    let rewind_timeout = "Timed out while rewinding the request body";
    let write_timeout = "Timed out while writing the response body";
    let (message, previous) = fixed(&failures.on_headers, headers)
        .or_else(|| fixed(&failures.progress, progress))
        .or_else(|| fixed(&failures.body_read_timeout, read_timeout))
        .or_else(|| fixed(&failures.body_rewind_timeout, rewind_timeout))
        .or_else(|| own(&failures.body_rewind, "Failed to rewind the request body"))
        .or_else(|| own(&failures.body_read, "Failed to read the request body"))
        .or_else(|| fixed(&failures.sink_write_timeout, write_timeout))
        .or_else(|| own(&failures.sink_write, "Failed to write the response body"))
        .or_else(|| {
            let message = "Unable to write to stream";
            easy.sink_write_incomplete.then(|| (message.into(), None))
        })
        .or_else(|| own(&failures.response_body_size, ""))
        .or_else(|| {
            let message = "The transfer was aborted by the progress callback";
            let aborted = easy.progress_aborted && easy.errno == CURLE_ABORTED_BY_CALLBACK;
            aborted.then(|| (message.into(), None))
        })?;

    let request = easy.request.clone();
    let error = match &easy.response {
        Some(response) => {
            let class = ResponseClass::Response;
            TransferException::response(class, message, request, response.clone(), previous)
        }
        None => TransferException::new(TransferClass::Request, message, request, 0, previous),
    };
    Some(error.into_value())
}

/// The message for an error of libcurl, without secrets.
fn error_message(easy: &EasyHandle, error: &[u8]) -> String {
    let uri = easy.request.get_uri();
    let error = if error.is_empty() {
        String::new()
    } else {
        let error = redact_proxy_user_info(error, easy.effective_proxy.as_ref());
        uri_diagnostic::redact_in_message(&error, &*uri)
    };
    let errno = easy.errno;
    let help = "see https://curl.se/libcurl/c/libcurl-errors.html";
    let message = format!("cURL error {errno}: {error} ({help})");
    let uri = redact_uri_for_message(&uri);
    if error.is_empty() || uri.is_empty() || error.contains(&uri) {
        message
    } else {
        format!("{message} for {uri}")
    }
}

/// `isResponseTransferError($errno)`.
fn is_response_transfer_error(errno: i64) -> bool {
    CONNECTION_ERRORS.contains(&errno)
        || NETWORK_ERRORS.contains(&errno)
        || RESPONSE_TRANSFER_ERRORS.contains(&errno)
}

/// `isConnectTimeoutError($error)`.
pub fn is_connect_timeout_error(error: &[u8]) -> bool {
    let contains = |text: &str| caseless_contains(error, text.as_bytes());
    CONNECT_TIMEOUT_ERRORS.into_iter().any(contains)
        || (contains("Failed to resolve") && contains("timeout"))
}

/// `redactProxyUserInfo($error, $proxy)`.
pub fn redact_proxy_user_info(error: &[u8], proxy: Option<&PhpString>) -> Vec<u8> {
    let Some(proxy) = proxy.filter(|proxy| !proxy.is_empty()) else {
        return error.to_vec();
    };
    let proxy = proxy.as_bytes();
    let authority = find(proxy, b"://").map_or(proxy, |at| &proxy[at + 3..]);
    let at = authority.iter().rposition(|&b| b == b'@');
    let user_info = &authority[..at.unwrap_or_default()];
    let error = redact_truncated_user_info(error, user_info);
    let error = redact_user_info_named_as_host(error, user_info);
    redact_user_info_in_string(&error, proxy)
}

/// `redactTruncatedProxyUserInfo($error, $userInfo)`: libcurl cuts errors
/// at 255 bytes, which can drop the "@" after the user info.
fn redact_truncated_user_info(error: &[u8], user_info: &[u8]) -> Vec<u8> {
    if error.len() != 255 || find(error, &[user_info, b"@"].concat()).is_some() {
        return error.to_vec();
    }
    let cut = (1..=user_info.len().min(255))
        .rev()
        .find(|&length| error.ends_with(&user_info[..length]));
    cut.map_or_else(
        || error.to_vec(),
        |length| [&error[..error.len() - length], b"***"].concat(),
    )
}

/// `redactProxyUserInfoNamedAsHost($error, $userInfo)`: older libcurl
/// takes what follows the first "@" for the proxy's host.
fn redact_user_info_named_as_host(error: Vec<u8>, user_info: &[u8]) -> Vec<u8> {
    let Some(at) = user_info.iter().position(|&b| b == b'@') else {
        return error;
    };
    let (head, rest) = user_info.split_at(at);
    let skipped = rest.iter().take_while(|&&b| b == b'@').count();
    let rest = &rest[skipped..];
    if rest.is_empty()
        || find(&error, b"://").is_some()
        || find(&error, &[head, b"@"].concat()).is_some()
    {
        return error;
    }
    // libcurl 7.80.0 to 7.83.0 percent-decode the host twice
    let decoded = rawurldecode(rest);
    let twice = rawurldecode(&decoded);
    [rest, &decoded, &twice]
        .into_iter()
        .fold(error, |error, host| {
            php_value::string::str_replace(&[host, b"@"].concat(), b"***@", &error).0
        })
}

/// `retryFailedRewind($handler, $easy, $ctx)`: sends the request again, up
/// to three times.
fn retry_failed_rewind(
    handler: Handler<'_>,
    easy: &mut EasyHandle,
    mut context: ErrorContext,
) -> Throws<PromiseRef> {
    // Only rewind if the body has been read from
    let body = easy.request.get_body();
    let rewound = body
        .tell()
        .and_then(|position| if position > 0 { body.rewind() } else { Ok(()) });
    if let Err(thrown) = rewound {
        let (_, previous) = caught(thrown, "")?;
        context.error = "The connection unexpectedly failed without providing an error. The \
                         request would have been retried, but attempting to rewind the request \
                         body failed."
            .into();
        return Ok(rejection(easy, &context, Some(previous)));
    }

    let retries = get(&easy.options, CURL_RETRIES).and_then(as_int);
    if retries == Some(2) {
        context.error = "The cURL request was retried 3 times and did not succeed. The most \
                         likely reason for the failure is that cURL was unable to rewind the \
                         body of the request and subsequent retries resulted in the same error. \
                         Turn on the debug option to see what went wrong. See \
                         https://bugs.php.net/bug.php?id=47204 for more information."
            .into();
        return Ok(rejection(easy, &context, None));
    }
    let retries = Value::Int(retries.unwrap_or_default() + 1);
    easy.options.insert(CURL_RETRIES, retries);
    // The delay applies once, before the first attempt.
    easy.options.remove(&Key::from("delay"));
    handler(&easy.request, &easy.options)
}
