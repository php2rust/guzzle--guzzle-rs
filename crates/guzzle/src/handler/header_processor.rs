//! Port of Handler/HeaderProcessor.php: parsing response header blocks and
//! checking the framing headers of requests and responses.
//!
//! Header arrays are PHP arrays (`name => [values]`), as upstream keeps
//! them: a numeric name becomes an integer key.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/HeaderProcessor.php

use guzzle_promises::Exception;
use guzzle_psr7::diagnostic_value;
use guzzle_psr7::utils::{ascii_to_lower, caseless_equals};
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Value, numeric};

use crate::php::{error, to_thrown};

/// `" \n\r\t\0\x0B"`, the characters `trim()` removes by default.
const TRIM_DEFAULT: &[u8] = b" \n\r\t\0\x0B";

/// `trim($s, $chars)`.
pub(crate) fn trim<'a>(s: &'a [u8], chars: &[u8]) -> &'a [u8] {
    let start = s.iter().position(|b| !chars.contains(b)).unwrap_or(s.len());
    let end = s
        .iter()
        .rposition(|b| !chars.contains(b))
        .map_or(start, |e| e + 1);
    &s[start..end.max(start)]
}

/// `rtrim($s, $chars)`.
fn rtrim<'a>(s: &'a [u8], chars: &[u8]) -> &'a [u8] {
    let end = s
        .iter()
        .rposition(|b| !chars.contains(b))
        .map_or(0, |e| e + 1);
    &s[..end]
}

/// A `tchar` of RFC 9110.
fn is_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"'`#$%&*+.^_|~!-".contains(&b)
}

/// `$name` is a non-empty token.
fn is_token(name: &[u8]) -> bool {
    !name.is_empty() && name.iter().all(|&b| is_tchar(b))
}

/// The header data of a response: version, status, reason and headers.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedHeaders {
    /// The HTTP version, such as `1.1`.
    pub version: PhpString,
    /// The status code.
    pub status: i64,
    /// The reason phrase, when the status line has one.
    pub reason: Option<PhpString>,
    /// The headers, `name => [values]`.
    pub headers: PhpArray,
}

/// `HeaderProcessor::parseHeaders($headers)`: the last header block of
/// the lines of a response.
pub fn parse_headers(headers: &[PhpString]) -> Result<ParsedHeaders, Value> {
    let empty = || {
        error(
            "RuntimeException",
            "Expected a non-empty array of header data",
        )
    };
    if headers.is_empty() {
        return Err(empty());
    }
    let block = last_header_block(headers)?;
    let Some((status_line, headers)) = block.split_first() else {
        return Err(empty());
    };
    let mut parts = status_line.as_bytes().splitn(3, |&b| b == b' ');
    let protocol = parts.next().unwrap_or_default();
    if !caseless_equals(&protocol[..protocol.len().min(5)], b"HTTP/") {
        return Err(error(
            "RuntimeException",
            "HTTP version missing from header data",
        ));
    }
    let version = &protocol[5..];
    if !is_version(version) {
        return Err(error("RuntimeException", "HTTP version is invalid"));
    }
    let Some(status) = parts.next() else {
        return Err(error(
            "RuntimeException",
            "HTTP status code missing from header data",
        ));
    };
    if !(status.len() == 3
        && (b'1'..=b'5').contains(&status[0])
        && status[1..].iter().all(u8::is_ascii_digit))
    {
        return Err(error("RuntimeException", "HTTP status code is invalid"));
    }
    let reason = parts.next().map(|reason| {
        let end = reason.iter().rposition(|b| !matches!(b, b' ' | b'\t'));
        &reason[..end.map_or(0, |end| end + 1)]
    });
    if let Some(reason) = reason
        && !reason
            .iter()
            .all(|&b| b == b'\t' || (0x20..=0x7e).contains(&b) || b >= 0x80)
    {
        return Err(error("RuntimeException", "HTTP reason phrase is invalid"));
    }

    let mut lines: Vec<Vec<u8>> = Vec::new();
    let mut folds: Vec<(usize, Vec<&[u8]>)> = Vec::new();
    let mut foldable = false;
    for header in headers {
        let header = header.as_bytes();
        if header.is_empty() || header[0] == b' ' || header[0] == b'\t' {
            if !foldable {
                return Err(error("RuntimeException", "HTTP header line is invalid"));
            }
            let continuation = trim(header, b" \t");
            if !continuation.is_empty() {
                let index = lines.len() - 1;
                match folds.last_mut() {
                    Some((i, c)) if *i == index => c.push(continuation),
                    _ => folds.push((index, vec![continuation])),
                }
            }
            continue;
        }
        let name_end = header
            .iter()
            .position(|&b| !is_tchar(b))
            .unwrap_or(header.len());
        if name_end == 0 || header.get(name_end) != Some(&b':') {
            return Err(error("RuntimeException", "HTTP header line is invalid"));
        }
        let name = ascii_to_lower(&header[..name_end]);
        foldable = name != b"content-length" && name != b"transfer-encoding";
        lines.push(header.to_vec());
    }
    for (index, continuations) in folds {
        let mut line = rtrim(&lines[index], b" \t").to_vec();
        line.push(b' ');
        line.extend_from_slice(&continuations.join(&b' '));
        lines[index] = line;
    }
    let lines: Vec<PhpString> = lines.into_iter().map(PhpString::from).collect();
    Ok(ParsedHeaders {
        version: PhpString::from(version),
        status: i64::from(status[0] - b'0') * 100
            + i64::from(status[1] - b'0') * 10
            + i64::from(status[2] - b'0'),
        reason: reason.map(PhpString::from),
        headers: headers_from_lines(&lines),
    })
}

/// `/^\d+(?:\.\d+)?$/D`.
fn is_version(version: &[u8]) -> bool {
    let mut parts = version.splitn(2, |&b| b == b'.');
    let digits = |p: &[u8]| !p.is_empty() && p.iter().all(u8::is_ascii_digit);
    parts.next().is_some_and(digits) && parts.next().is_none_or(digits)
}

/// `HeaderProcessor::headersFromLines($lines)`: `name => [values]`; a
/// line without a colon gives a `null` value.
pub fn headers_from_lines(lines: &[PhpString]) -> PhpArray {
    let mut headers = PhpArray::new();
    for line in lines {
        let line = line.as_bytes();
        let mut parts = line.splitn(2, |&b| b == b':');
        let name = parts.next().unwrap_or_default();
        let value = parts.next().map_or(Value::Null, |value| {
            Value::String(PhpString::from(trim(value, TRIM_DEFAULT)))
        });
        let key = Key::from_bytes(trim(name, TRIM_DEFAULT));
        match headers.get_mut(&key) {
            Some(Value::Array(values)) => {
                let _ = values.push(value);
            }
            _ => headers.insert(key, Value::Array(PhpArray::list([value]))),
        }
    }
    headers
}

/// `HeaderProcessor::isStatusLineCandidate($line)`:
/// `/^HTTP\/[0-9]+(?:\.[0-9]+)? [0-9]{3}(?: [^\r\n]*)?(?:\r\n|\r|\n)?$/iD`.
pub fn is_status_line_candidate(line: &[u8]) -> bool {
    let line = strip_eol(line);
    if line.len() < 5 || !caseless_equals(&line[..5], b"HTTP/") {
        return false;
    }
    let rest = &line[5..];
    let Some(space) = rest.iter().position(|&b| b == b' ') else {
        return false;
    };
    if !is_version(&rest[..space]) {
        return false;
    }
    let rest = &rest[space + 1..];
    if rest.len() < 3 || !rest[..3].iter().all(u8::is_ascii_digit) {
        return false;
    }
    match rest.get(3) {
        None => true,
        Some(b' ') => !rest[4..].iter().any(|&b| b == b'\r' || b == b'\n'),
        Some(_) => false,
    }
}

/// The line without one trailing `\r\n`, `\r` or `\n`.
fn strip_eol(line: &[u8]) -> &[u8] {
    line.strip_suffix(b"\r\n")
        .or_else(|| line.strip_suffix(b"\r"))
        .or_else(|| line.strip_suffix(b"\n"))
        .unwrap_or(line)
}

/// `HeaderProcessor::isValidHeaderFieldLine($line)`: a trailer field line.
pub fn is_valid_header_field_line(line: &[u8]) -> bool {
    let Some(colon) = line.iter().position(|&b| b == b':') else {
        return false;
    };
    if !is_token(&line[..colon]) {
        return false;
    }
    let value = strip_eol(trim(&line[colon + 1..], b" \t"));
    value
        .iter()
        .all(|&b| b == b' ' || b == b'\t' || (0x21..=0x7e).contains(&b) || b >= 0x80)
}

/// `HeaderProcessor::parseContentLength($values)`: the one length the
/// values give, without leading zeros; `None` when there is none.
pub fn parse_content_length(values: &[PhpString]) -> Result<Option<PhpString>, Value> {
    let mut length: Option<Vec<u8>> = None;
    for value in values {
        for part in value.as_bytes().split(|&b| b == b',') {
            let part = trim(part, b" \t");
            if part.is_empty() || !part.iter().all(u8::is_ascii_digit) {
                return Err(error(
                    "RuntimeException",
                    "value is not a non-negative decimal integer",
                ));
            }
            let start = part.iter().position(|&b| b != b'0').unwrap_or(part.len());
            let part = if start == part.len() {
                b"0"
            } else {
                &part[start..]
            };
            if length.as_deref().is_some_and(|l| l != part) {
                return Err(error("RuntimeException", "values conflict"));
            }
            length = Some(part.to_vec());
        }
    }
    Ok(length.map(PhpString::from))
}

/// `HeaderProcessor::contentLengthToInt($length)`: `None` past
/// `PHP_INT_MAX`.
pub fn content_length_to_int(length: Option<&[u8]>) -> Option<i64> {
    let length = length?;
    let max = i64::MAX.to_string();
    if length.len() > max.len() || (length.len() == max.len() && length > max.as_bytes()) {
        return None;
    }
    Some(numeric::string_to_int(length))
}

/// `HeaderProcessor::assertContentLengthWithinPlatformLimit($length)`.
pub fn assert_content_length_within_platform_limit(length: Option<&[u8]>) -> Result<(), Value> {
    if length.is_none() || content_length_to_int(length).is_some() {
        return Ok(());
    }
    Err(error(
        "OverflowException",
        "Content-Length exceeds the maximum integer size supported on this platform",
    ))
}

/// The values of a header array entry.
fn values_of(values: &Value) -> Vec<PhpString> {
    match values {
        Value::Array(a) => a.values().filter_map(Value::to_php_string).collect(),
        other => other.to_php_string().into_iter().collect(),
    }
}

/// `HeaderProcessor::validateResponseFraming($method, $status,
/// $headers)`: the `Content-Length` of a response that can have a body.
pub fn validate_response_framing(
    method: &[u8],
    status: i64,
    headers: &PhpArray,
) -> Result<Option<PhpString>, Value> {
    if !response_can_have_body(method, status) {
        return Ok(None);
    }
    let normalized = normalize_header_keys(headers);
    let mut headers = headers.clone();
    let content_length = remove_header(b"Content-Length", &mut headers);
    let length = parse_content_length(&content_length).map_err(|e| {
        let message = to_thrown(&e).message;
        Exception::new(
            "RuntimeException",
            [
                b"Invalid Content-Length response header: ".as_slice(),
                message.as_bytes(),
            ]
            .concat(),
        )
        .with_previous(e)
        .into_value()
    })?;
    if length.is_some() && normalized.contains_key(&Key::from("transfer-encoding")) {
        return Err(error(
            "RuntimeException",
            "A response must not contain both Content-Length and Transfer-Encoding",
        ));
    }
    parse_transfer_encoding(&headers)?;
    Ok(length)
}

/// `HeaderProcessor::parseTransferEncoding($headers)`: whether the
/// response is chunked.
pub fn parse_transfer_encoding(headers: &PhpArray) -> Result<bool, Value> {
    let mut chunked = false;
    for (name, values) in headers.iter() {
        if !caseless_equals(&name.bytes(), b"Transfer-Encoding") {
            continue;
        }
        for value in values_of(values) {
            let mut after_chunked = false;
            for coding in value.as_bytes().split(|&b| b == b',') {
                let coding = trim(coding, b" \t");
                if coding.is_empty() {
                    continue;
                }
                if caseless_equals(coding, b"chunked") {
                    chunked = true;
                    after_chunked = true;
                } else if after_chunked {
                    return Err(error(
                        "RuntimeException",
                        "Invalid Transfer-Encoding response header: chunked is not the final transfer coding",
                    ));
                } else if !caseless_equals(coding, b"identity") {
                    return Err(error(
                        "RuntimeException",
                        format!(
                            "Invalid Transfer-Encoding response header: unsupported transfer coding \"{}\"",
                            diagnostic_value::escape(coding)
                        ),
                    ));
                }
            }
        }
    }
    Ok(chunked)
}

/// `HeaderProcessor::removeHeader($name, $headers)`: removes the header
/// in any case and gives its values.
pub fn remove_header(name: &[u8], headers: &mut PhpArray) -> Vec<PhpString> {
    let keys: Vec<Key> = headers
        .keys()
        .filter(|k| caseless_equals(&k.bytes(), name))
        .cloned()
        .collect();
    let mut values = Vec::new();
    for key in keys {
        if let Some(v) = headers.remove(&key) {
            values.extend(values_of(&v));
        }
    }
    values
}

/// `HeaderProcessor::normalizeHeaderKeys($headers)`: lower-case name =>
/// name.
pub fn normalize_header_keys(headers: &PhpArray) -> PhpArray {
    let mut result = PhpArray::new();
    for key in headers.keys() {
        result.insert(
            Key::from_bytes(&ascii_to_lower(&key.bytes())),
            key.to_value(),
        );
    }
    result
}

/// `HeaderProcessor::responseCanHaveBody($method, $status)`.
pub fn response_can_have_body(method: &[u8], status: i64) -> bool {
    method != b"HEAD"
        && !(method == b"CONNECT" && (200..300).contains(&status))
        && status >= 200
        && status != 204
        && status != 304
}

/// The lines from the last status line on.
fn last_header_block(headers: &[PhpString]) -> Result<&[PhpString], Value> {
    let mut last = 0;
    for (index, line) in headers.iter().enumerate().skip(1) {
        if is_status_line_candidate(line.as_bytes()) {
            let previous = headers[last].as_bytes();
            if !previous.is_empty() && !is_interim_status_line(previous) {
                return Err(error("RuntimeException", "HTTP header line is invalid"));
            }
            last = index;
        }
    }
    Ok(&headers[last..])
}

/// `/^HTTP\/[0-9]+(?:\.[0-9]+)? (?:100|10[2-9]|1[1-9][0-9])(?: |$)/iD`.
fn is_interim_status_line(line: &[u8]) -> bool {
    if line.len() < 5 || !caseless_equals(&line[..5], b"HTTP/") {
        return false;
    }
    let rest = &line[5..];
    let Some(space) = rest.iter().position(|&b| b == b' ') else {
        return false;
    };
    if !is_version(&rest[..space]) {
        return false;
    }
    let rest = &rest[space + 1..];
    if rest.len() < 3 || !rest[..3].iter().all(u8::is_ascii_digit) {
        return false;
    }
    let code = &rest[..3];
    let interim = code[0] == b'1' && code != b"101";
    interim && matches!(rest.get(3), None | Some(b' '))
}
