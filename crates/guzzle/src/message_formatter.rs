//! Port of MessageFormatter.php and MessageFormatterInterface.php: log
//! messages for requests and responses from a template.
//!
//! Upstream: guzzlehttp/guzzle src/MessageFormatter.php src/MessageFormatterInterface.php

use std::collections::HashMap;

use guzzle_promises::exception::Throws;
use guzzle_psr7::{Request, Response, message};
use php2rs_compatibility_tools::value::clock::time;
use php2rs_compatibility_tools::value::datetime::{
    DateTimeImmutable, date_default_timezone_get, gmdate,
};
use php2rs_compatibility_tools::value::string::{trim, truthy};
use php2rs_compatibility_tools::value::{PhpString, Value};
use psr_http_message::{
    MessageInterface, RequestInterface, ResponseInterface, Stream as PsrStream,
};

use crate::php::{from_thrown, to_thrown};
use crate::stand_ins::gethostname;

/// `GuzzleHttp\MessageFormatterInterface`.
pub trait MessageFormatterInterface {
    /// `format($request, $response, $error)`: the message; `error` is the
    /// exception received.
    fn format(
        &self,
        request: &Request,
        response: Option<&Response>,
        error: Option<&Value>,
    ) -> Throws<PhpString>;
}

/// `GuzzleHttp\MessageFormatter`.
///
/// A template holds these variables in braces:
///
/// - `request`, `response`: the whole message;
/// - `ts`, `date_iso_8601`: the date in GMT; `date_common_log`: the date of
///   the Apache common log format, in the configured timezone;
/// - `host`: the `Host` header of the request; `method`, `uri`, `url`,
///   `target`, `version` and `req_version` of the request;
/// - `code`, `phrase`, `res_version`: the status of the response;
/// - `error`: the message of the exception;
/// - `req_header_*`, `res_header_*`: a header of the request or response;
/// - `req_headers`, `res_headers`, `req_body`, `res_body`;
/// - `hostname`: the name of the machine.
#[derive(Debug, Clone)]
pub struct MessageFormatter {
    template: PhpString,
}

impl MessageFormatter {
    /// `GuzzleHttp\MessageFormatter`.
    pub const CLASS: &'static str = "GuzzleHttp\\MessageFormatter";

    /// `MessageFormatter::CLF`: the Apache common log format.
    pub const CLF: &'static str = "{hostname} {req_header_User-Agent} - [{date_common_log}] \"{method} {target} HTTP/{version}\" {code} {res_header_Content-Length}";

    /// `MessageFormatter::DEBUG`.
    pub const DEBUG: &'static str = ">>>>>>>>\n{request}\n<<<<<<<<\n{response}\n--------\n{error}";

    /// `MessageFormatter::SHORT`.
    pub const SHORT: &'static str = "[{ts}] \"{method} {target} HTTP/{version}\" {code}";

    /// `new MessageFormatter($template)`; [`CLF`](Self::CLF) for `null` and
    /// an empty template.
    pub fn new(template: Option<&[u8]>) -> Self {
        let template = template.filter(|template| truthy(template));
        Self {
            template: template.map_or_else(|| PhpString::from(Self::CLF), PhpString::from),
        }
    }
}

impl Default for MessageFormatter {
    fn default() -> Self {
        Self::new(None)
    }
}

impl MessageFormatterInterface for MessageFormatter {
    fn format(
        &self,
        request: &Request,
        response: Option<&Response>,
        error: Option<&Value>,
    ) -> Throws<PhpString> {
        let mut cache: HashMap<&[u8], Vec<u8>> = HashMap::new();
        let mut result = Vec::new();
        let mut rest = self.template.as_bytes();
        while let Some(start) = rest.iter().position(|&b| b == b'{') {
            result.extend_from_slice(&rest[..start]);
            rest = &rest[start..];
            let Some((name, after)) = variable(rest) else {
                result.push(b'{');
                rest = &rest[1..];
                continue;
            };
            rest = after;
            if let Some(value) = cache.get(name) {
                result.extend_from_slice(value);
                continue;
            }
            let value = value_of(name, request, response, error)?;
            result.extend_from_slice(&value);
            cache.insert(name, value);
        }
        result.extend_from_slice(rest);
        Ok(PhpString::from(result))
    }
}

/// A match of `/{\s*([A-Za-z_\-\.0-9]+)\s*}/` at the start of the text: the
/// name, and the text after it.
fn variable(text: &[u8]) -> Option<(&[u8], &[u8])> {
    let text = skip_space(text.strip_prefix(b"{")?);
    let is_name = |b: &u8| b.is_ascii_alphanumeric() || b"_-.".contains(b);
    let (name, rest) = text.split_at(text.iter().take_while(|b| is_name(b)).count());
    let rest = skip_space(rest).strip_prefix(b"}")?;
    (!name.is_empty()).then_some((name, rest))
}

/// `\s*` of PCRE, which has the vertical tab.
fn skip_space(text: &[u8]) -> &[u8] {
    let space = |b: &&u8| b.is_ascii_whitespace() || **b == 0x0b;
    &text[text.iter().take_while(space).count()..]
}

/// The value of a variable; `NULL` for one of a missing response or
/// exception.
fn value_of(
    name: &[u8],
    request: &Request,
    response: Option<&Response>,
    error: Option<&Value>,
) -> Throws<Vec<u8>> {
    let of_response = |value: fn(&Response) -> Vec<u8>| response.map_or_else(null, value);
    Ok(match name {
        b"request" => to_string(request.into())?,
        b"response" => response.map_or_else(|| Ok(Vec::new()), |r| to_string(r.into()))?,
        b"req_headers" => request_head(request),
        b"res_headers" => of_response(response_head),
        b"req_body" => body_text(&request.get_body())?,
        b"res_body" => response.map_or_else(|| Ok(null()), response_body)?,
        b"ts" | b"date_iso_8601" => gmdate("c", time()).into_bytes(),
        b"date_common_log" => {
            DateTimeImmutable::from_timestamp(time(), 0, date_default_timezone_get())
                .format("d/M/Y:H:i:s O")
                .into_bytes()
        }
        b"method" => request.get_method().to_vec(),
        b"version" | b"req_version" => request.get_protocol_version().to_vec(),
        b"uri" | b"url" => request.get_uri().to_php_string().to_vec(),
        b"target" => request.get_request_target().to_vec(),
        b"res_version" => of_response(|r| r.get_protocol_version().to_vec()),
        b"host" => request.get_header_line(b"Host").to_vec(),
        b"hostname" => gethostname().to_vec(),
        b"code" => of_response(|r| r.get_status_code().to_string().into_bytes()),
        b"phrase" => of_response(|r| r.get_reason_phrase().to_vec()),
        b"error" => error.map_or_else(null, |e| to_thrown(e).message.to_vec()),
        _ => match (
            name.strip_prefix(b"req_header_"),
            name.strip_prefix(b"res_header_"),
        ) {
            (Some(header), _) => request.get_header_line(header).to_vec(),
            (_, Some(header)) => response.map_or_else(null, |r| r.get_header_line(header).to_vec()),
            _ => Vec::new(),
        },
    })
}

fn null() -> Vec<u8> {
    b"NULL".to_vec()
}

/// `Psr7\Message::toString($message)`.
fn to_string(message: message::AnyMessage<'_>) -> Throws<Vec<u8>> {
    message::to_string(message)
        .map(|text| text.to_vec())
        .map_err(from_thrown)
}

fn request_head(request: &Request) -> Vec<u8> {
    let (method, target) = (request.get_method(), request.get_request_target());
    let line = [method.as_bytes(), target.as_bytes()].join(&b' ');
    let version = request.get_protocol_version();
    [
        trim(&line),
        b" HTTP/",
        version.as_bytes(),
        b"\r\n",
        &headers(request),
    ]
    .concat()
}

fn response_head(response: &Response) -> Vec<u8> {
    let code = response.get_status_code().to_string();
    [
        b"HTTP/",
        response.get_protocol_version().as_bytes(),
        b" ",
        code.as_bytes(),
        b" ",
        response.get_reason_phrase().as_bytes(),
        b"\r\n",
        &headers(response),
    ]
    .concat()
}

fn response_body(response: &Response) -> Throws<Vec<u8>> {
    let body = response.get_body();
    if body.is_seekable() {
        body_text(&body)
    } else {
        Ok(b"RESPONSE_NOT_LOGGEABLE".to_vec())
    }
}

/// `$body->__toString()`.
fn body_text(body: &PsrStream) -> Throws<Vec<u8>> {
    let text = body.to_php_string().map_err(from_thrown)?;
    Ok(text.to_vec())
}

/// `headers($message)`: the header lines.
fn headers(message: &dyn MessageInterface) -> Vec<u8> {
    let mut lines = Vec::new();
    for (name, values) in message.get_headers() {
        let values: Vec<&[u8]> = values.iter().map(PhpString::as_bytes).collect();
        lines.extend_from_slice(name.as_bytes());
        lines.extend_from_slice(b": ");
        lines.extend_from_slice(&values.join(&b", "[..]));
        lines.extend_from_slice(b"\r\n");
    }
    trim(&lines).to_vec()
}
