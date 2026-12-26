//! The closures of CurlFactory.php that libcurl calls during a transfer.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/CurlFactory.php

use std::sync::Mutex;

use guzzle_promises::exception::Throws;
use guzzle_psr7::exception::TIMEOUT_EXCEPTION;
use guzzle_psr7::utils::caseless_equals;
use php2rs_compatibility_tools::curl::constants::{
    CURLINFO_HTTP_CODE, CURLINFO_REDIRECT_TIME, CURLINFO_SIZE_UPLOAD, CURLOPT_FORBID_REUSE,
};
use php2rs_compatibility_tools::value::functions::rtrim;
use php2rs_compatibility_tools::value::string::trim;
use php2rs_compatibility_tools::value::version::version_compare;
use php2rs_compatibility_tools::value::{PhpString, Thrown, Value};
use psr_http_message::{MessageInterface as _, ResponseInterface as _, Stream};

use super::finish::{expects_continue, is_same_attempt, redirect_time};
use crate::exception::instance_of;
use crate::handler::easy_handle::{EasyHandle, EasyRef, Failures};
use crate::handler::transfer_byte_counter::{add, progress_value_to_int};
use crate::handler::{curl_functions, curl_version, header_processor};
use crate::php::{as_int, call, callable, error, from_thrown, lock, request_value, response_value};

/// libcurl's `CURL_READFUNC_ABORT`.
const CURL_READFUNC_ABORT: i64 = 0x1000_0000;

/// What a callback that could not do its work left in the handle.
type Failure = fn(&mut Failures) -> &mut Option<Value>;

/// Keeps an exception of a stream: a timeout in one property, anything
/// else in the other.
fn keep(easy: &mut EasyHandle, thrown: Thrown, timeout: Failure, other: Failure) {
    let thrown = from_thrown(thrown);
    let failure = if instance_of(&thrown, TIMEOUT_EXCEPTION) {
        timeout
    } else {
        other
    };
    *failure(&mut easy.failures) = Some(thrown);
}

/// The string in argument `index`.
fn string(arguments: &[Value], index: usize) -> &[u8] {
    match arguments.get(index) {
        Some(Value::String(string)) => string.as_bytes(),
        _ => b"",
    }
}

/// How far `CURLOPT_READFUNCTION` has read.
struct Upload {
    /// What is left of the declared length.
    remaining: Option<i64>,
    /// The redirect time of the attempt that read last: a restart of the
    /// request changes it.
    attempt: Option<f64>,
}

/// The `CURLOPT_READFUNCTION` of an upload.
pub fn read_body(easy: &EasyRef, body: Stream, content_length: Option<i64>) -> Value {
    let easy = easy.downgrade();
    let upload = Mutex::new(Upload {
        remaining: content_length,
        attempt: None,
    });
    callable(move |arguments| {
        let length = arguments.get(2).and_then(as_int).unwrap_or_default();
        let mut upload = lock(&upload);
        let started: Option<Throws<_>> = easy.with(|easy| {
            easy.body_rewind_pending = true;
            let attempt = redirect_time(easy)?;
            // libcurl 8.7.0 to 8.13.0 go on with a body they could not
            // rewind
            easy.body_rewind_skipped |= upload
                .attempt
                .is_some_and(|last| !is_same_attempt(last, attempt));
            Ok((attempt, easy.body_rewind_skipped))
        });
        let Some(started) = started else {
            return Ok(Value::Int(CURL_READFUNC_ABORT));
        };
        let (attempt, is_skipped) = started?;
        if is_skipped {
            return Ok(Value::Int(CURL_READFUNC_ABORT));
        }
        if upload.remaining == Some(0) {
            return Ok(Value::from(""));
        }

        let limit = upload.remaining.map_or(length, |left| left.min(length));
        let data = match body.read(limit) {
            Ok(data) => data,
            Err(thrown) => {
                let _ = easy.with(|easy| {
                    keep(
                        easy,
                        thrown,
                        |failures| &mut failures.body_read_timeout,
                        |failures| &mut failures.body_read,
                    );
                });
                return Ok(Value::Int(CURL_READFUNC_ABORT));
            }
        };
        let read = data.as_bytes().len().try_into().unwrap_or(i64::MAX);
        let problem = if read > limit {
            Some("Request body stream returned more bytes than requested")
        } else if read == 0 && upload.remaining.is_some() {
            Some("Request body ended before the declared Content-Length was reached")
        } else {
            None
        };
        if let Some(message) = problem {
            let _ = easy.with(|easy| {
                easy.failures.body_read = Some(error("RuntimeException", message));
            });
            return Ok(Value::Int(CURL_READFUNC_ABORT));
        }
        upload.remaining = upload.remaining.map(|left| left - read);
        if read > 0 {
            upload.attempt = Some(attempt);
        }
        drop(upload);
        Ok(Value::String(data))
    })
}

/// The `CURLOPT_WRITEFUNCTION`: writes the response body to the sink.
pub fn write_body(easy: &EasyRef, sink: Stream) -> Value {
    let easy = easy.downgrade();
    callable(move |arguments| {
        let data = string(arguments, 1);
        let length = data.len().try_into().unwrap_or(i64::MAX);
        let total = easy.with(|easy| {
            let message =
                "Response body exceeds the maximum integer size supported on this platform";
            add(easy.response_body_bytes, length, message)
                .map_err(|thrown| easy.failures.response_body_size = Some(from_thrown(thrown)))
        });
        let Some(Ok(total)) = total else {
            return Ok(Value::Int(0));
        };
        let written = sink.write(data);
        let taken = easy.with(|easy| match written {
            Ok(written) if written == length => {
                easy.response_body_bytes = total;
                written
            }
            Ok(_) => {
                easy.sink_write_incomplete = true;
                0
            }
            Err(thrown) => {
                keep(
                    easy,
                    thrown,
                    |failures| &mut failures.sink_write_timeout,
                    |failures| &mut failures.sink_write,
                );
                0
            }
        });
        Ok(Value::Int(taken.unwrap_or_default()))
    })
}

/// The `CURLOPT_XFERINFOFUNCTION`: calls the `progress` option, and ends a
/// transfer whose request body failed.
pub fn progress(easy: &EasyRef, progress: Option<Value>) -> Value {
    let easy = easy.downgrade();
    callable(move |arguments| {
        let body_failed = easy.with(|easy| {
            let failures = &easy.failures;
            failures.body_read_timeout.is_some()
                || failures.body_rewind_timeout.is_some()
                || failures.body_rewind.is_some()
                || failures.body_read.is_some()
                || easy.body_rewind_skipped
        });
        if body_failed != Some(false) {
            return Ok(Value::Int(1));
        }
        let Some(progress) = &progress else {
            return Ok(Value::Int(0));
        };
        let numbers: Result<Vec<_>, _> = arguments
            .iter()
            .skip(1)
            .map(|number| progress_value_to_int(number).map(Value::Int))
            .collect();
        let result = numbers
            .map_err(from_thrown)
            .and_then(|numbers| call(progress, &numbers));
        let aborts = easy.with(|easy| match result {
            Ok(result) => {
                easy.progress_aborted |= result.is_truthy();
                result.is_truthy()
            }
            Err(thrown) => {
                easy.failures.progress = Some(thrown);
                true
            }
        });
        Ok(Value::Int(i64::from(aborts != Some(false))))
    })
}

/// Where the header callback is in the response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Position {
    /// In a header block.
    Headers,
    /// After the empty line of one.
    Body,
    /// After a trailer field.
    Trailers,
}

struct Headers {
    position: Position,
    /// A `100 Continue` has come for this attempt.
    continue_received: bool,
}

/// `createHeaderFn($easy)`: the `CURLOPT_HEADERFUNCTION`.
pub fn headers(easy: &EasyRef, on_headers: Option<Value>, keeps_trailers: bool) -> Value {
    let easy = easy.downgrade();
    let state = Mutex::new(Headers {
        position: Position::Headers,
        continue_received: false,
    });
    callable(move |arguments| {
        let line = string(arguments, 1);
        let length = Value::Int(line.len().try_into().unwrap_or(i64::MAX));
        let mut state = lock(&state);
        if matches!(line, b"\r\n" | b"\n" | b"\r" | b"") {
            if state.position != Position::Headers {
                return Ok(length);
            }
            state.position = Position::Body;
            let is_accepted = easy.with(|easy| end_headers(easy, &mut state));
            drop(state);
            if !is_accepted.transpose()?.unwrap_or_default() {
                return Ok(Value::Int(-1));
            }
            let response = easy.with(|easy| Some((easy.response.clone()?, easy.request.clone())));
            if let (Some(on_headers), Some(Some((response, request)))) = (&on_headers, response) {
                let arguments = [response_value(response), request_value(request)];
                if let Err(thrown) = call(on_headers, &arguments) {
                    let _ = easy.with(|easy| easy.failures.on_headers = Some(thrown));
                    return Ok(Value::Int(-1));
                }
            }
            return Ok(length);
        }
        let _ = easy.with(|easy| {
            if state.position == Position::Headers {
                // Leading whitespace marks a folded line
                let header = Value::from(PhpString::from(line));
                let header = rtrim(&header, None).unwrap_or_else(|_| PhpString::from(line));
                easy.headers.push(header);
                return;
            }
            let is_status_line = caseless_equals(line.get(..5).unwrap_or(line), b"HTTP/");
            if easy.response.is_some() && !is_status_line {
                state.position = Position::Trailers;
                if keeps_trailers && header_processor::is_valid_header_field_line(line) {
                    easy.trailers.push(PhpString::from(trim(line)));
                }
            } else {
                state.position = Position::Headers;
                easy.trailers.clear();
                easy.headers = vec![PhpString::from(trim(line))];
                // The earlier response is not the outcome if this block is
                // cut off
                if let Some(response) = easy.response.take() {
                    easy.cleared_response = Some(response);
                }
            }
        });
        Ok(length)
    })
}

/// The end of a header block: makes the response; `false` ends the
/// transfer.
fn end_headers(easy: &mut EasyHandle, state: &mut Headers) -> Result<bool, Value> {
    if let Err(thrown) = easy.create_response() {
        easy.response = None;
        easy.failures.create_response = Some(thrown);
        return Ok(false);
    }
    let handle = easy.handle()?.clone();
    let info = |option| curl_functions::curl_getinfo(&handle, option);
    let attempt = match info(CURLINFO_REDIRECT_TIME) {
        Value::Float(attempt) => attempt,
        _ => 0.0,
    };
    // A 100 response to an attempt that libcurl gave up does not count
    let is_same = easy
        .response_attempt
        .is_some_and(|last| is_same_attempt(last, attempt));
    state.continue_received &= is_same;
    easy.response_attempt = Some(attempt);
    if easy.failures.response_header.is_some() {
        return Ok(false);
    }

    let body_unsent = || matches!(info(CURLINFO_SIZE_UPLOAD), Value::Float(sent) if sent == 0.0);
    if leaves_request_body_unsent(easy, state.continue_received, body_unsent) {
        // libcurl keeps the connection although the server can still be
        // waiting for the body on it
        curl_functions::curl_setopt(&handle, CURLOPT_FORBID_REUSE, &Value::Bool(true))?;
    }
    state.continue_received = easy.response.is_none()
        && (state.continue_received || matches!(info(CURLINFO_HTTP_CODE), Value::Int(100)));
    Ok(true)
}

/// `leavesRequestBodyUnsent($easy, $continueReceived)`.
fn leaves_request_body_unsent(
    easy: &EasyHandle,
    continue_received: bool,
    body_unsent: impl FnOnce() -> bool,
) -> bool {
    let Some(response) = &easy.response else {
        return false;
    };
    let version = response.get_protocol_version();
    if version_compare(version.as_bytes(), b"2") >= 0 || !expects_continue(&easy.request) {
        return false;
    }
    match response.get_status_code() {
        417 => true,
        200..300 => {
            !curl_version::supports_connection_reuse_after_success_before_request_body()
                && !continue_received
                && easy.sends_body
                && body_unsent()
        }
        _ => false,
    }
}
