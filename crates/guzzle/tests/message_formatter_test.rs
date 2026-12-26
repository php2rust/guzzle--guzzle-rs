//! Upstream: guzzlehttp/guzzle tests/MessageFormatterTest.php

use guzzle_psr7::{Request, Response, message};
use php2rs_compatibility_tools::value::Value;
use php2rs_guzzle_guzzle::MessageFormatter;
use php2rs_guzzle_guzzle::exception::{ResponseClass, TransferException};
use php2rs_guzzle_guzzle::message_formatter::MessageFormatterInterface as _;
use psr_http_message::{MessageInterface as _, RequestInterface as _, ResponseInterface as _};
use rstest::rstest;

use crate::support::{get, new_request, new_response};

/// `preg_replace('/\[[^\]]+\]/', '[date]', $line)` of a line with one date.
fn without_date(line: &str) -> String {
    let (before, rest) = line.split_once('[').unwrap();
    let (_, after) = rest.split_once(']').unwrap();
    format!("{before}[date]{after}")
}

#[test]
fn test_creates_with_clf_by_default() {
    let request = new_request(
        "GET",
        "http://example.com/foo",
        &[("User-Agent", "Guzzle")],
        None,
    );
    let response = new_response(200, &[("Content-Length", "0")], "");
    let format = |formatter: &MessageFormatter| {
        let line = formatter.format(&request, Some(&response), None).unwrap();
        without_date(&line.to_string())
    };
    let expected = format(&MessageFormatter::new(Some(
        MessageFormatter::CLF.as_bytes(),
    )));
    assert_eq!(format(&MessageFormatter::default()), expected);
    assert_eq!(format(&MessageFormatter::new(None)), expected);
}

/// The text with every digit as `9`, upper case letter as `A` and lower
/// case letter as `a`.
fn shape(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '0'..='9' => '9',
            'A'..='Z' => 'A',
            'a'..='z' => 'a',
            other => other,
        })
        .collect()
}

#[rstest]
#[case("{ts}", "9999-99-99")]
#[case("{date_iso_8601}", "9999-99-99")]
#[case("{date_common_log}", "99/Aaa/9999")]
fn test_formats_timestamps(#[case] format: &str, #[case] pattern: &str) {
    let formatter = MessageFormatter::new(Some(format.as_bytes()));
    let result = formatter.format(&get("/"), None, None).unwrap().to_string();
    assert!(shape(&result).starts_with(pattern), "{result}");
}

/// What a template gives for the request and the response.
type Expected = fn(&Request, &Response) -> String;

/// Gives a closure of a case its type.
const fn gives(expected: Expected) -> Expected {
    expected
}

fn request_text(request: &Request) -> String {
    message::to_string(request.into()).unwrap().to_string()
}

fn response_text(response: &Response) -> String {
    message::to_string(response.into()).unwrap().to_string()
}

fn hostname() -> String {
    gethostname::gethostname().into_string().unwrap()
}

/// The arguments of `format()`: the request alone, with the response, or
/// with the exception too.
#[derive(Clone, Copy)]
enum Arguments {
    Request,
    Response,
    Error,
}

#[rstest]
#[case("{request}", Arguments::Request, gives(|q, _| request_text(q)))]
#[case("{response}", Arguments::Response, gives(|_, r| response_text(r)))]
#[case("{request} {response}", Arguments::Response, gives(|q, r| format!("{} {}", request_text(q), response_text(r))))]
// Empty response yields no value
#[case("{request} {response}", Arguments::Request, gives(|q, _| format!("{} ", request_text(q))))]
#[case("{req_headers}", Arguments::Request, gives(|_, _| "PUT / HTTP/1.1\r\nx-test: abc".into()))]
#[case("{res_headers}", Arguments::Response, gives(|_, _| "HTTP/1.1 200 OK\r\nX-Baz: Bar".into()))]
#[case("{res_headers}", Arguments::Request, gives(|_, _| "NULL".into()))]
#[case("{req_body}", Arguments::Request, gives(|_, _| "foo".into()))]
#[case("{res_body}", Arguments::Response, gives(|_, _| "baz".into()))]
#[case("{res_body}", Arguments::Request, gives(|_, _| "NULL".into()))]
#[case("{method}", Arguments::Request, gives(|q, _| q.get_method().to_string()))]
#[case("{url}", Arguments::Request, gives(|q, _| q.get_uri().to_php_string().to_string()))]
#[case("{target}", Arguments::Request, gives(|q, _| q.get_request_target().to_string()))]
#[case("{req_version}", Arguments::Request, gives(|q, _| q.get_protocol_version().to_string()))]
#[case("{res_version}", Arguments::Response, gives(|_, r| r.get_protocol_version().to_string()))]
#[case("{res_version}", Arguments::Request, gives(|_, _| "NULL".into()))]
#[case("{host}", Arguments::Request, gives(|q, _| q.get_header_line(b"Host").to_string()))]
#[case("{hostname}", Arguments::Response, gives(|_, _| hostname()))]
#[case("{hostname}{hostname}", Arguments::Response, gives(|_, _| hostname().repeat(2)))]
#[case("{code}", Arguments::Response, gives(|_, r| r.get_status_code().to_string()))]
#[case("{code}", Arguments::Request, gives(|_, _| "NULL".into()))]
#[case("{phrase}", Arguments::Response, gives(|_, r| r.get_reason_phrase().to_string()))]
#[case("{phrase}", Arguments::Request, gives(|_, _| "NULL".into()))]
#[case("{error}", Arguments::Error, gives(|_, _| "Test".into()))]
#[case("{error}", Arguments::Request, gives(|_, _| "NULL".into()))]
#[case("{req_header_x-test}", Arguments::Request, gives(|_, _| "abc".into()))]
#[case("{req_header_x-not}", Arguments::Request, gives(|_, _| String::new()))]
#[case("{res_header_X-Baz}", Arguments::Response, gives(|_, _| "Bar".into()))]
#[case("{res_header_x-not}", Arguments::Response, gives(|_, _| String::new()))]
#[case("{res_header_X-Baz}", Arguments::Request, gives(|_, _| "NULL".into()))]
fn test_formats_messages(
    #[case] template: &str,
    #[case] arguments: Arguments,
    #[case] result: Expected,
) {
    let request = new_request("PUT", "/", &[("x-test", "abc")], Some("foo".into()));
    let response = new_response(200, &[("X-Baz", "Bar")], "baz");
    let (passed, error) = match arguments {
        Arguments::Request => (None, None),
        Arguments::Response => (Some(&response), None),
        Arguments::Error => (Some(&response), Some(error(&request, &response))),
    };
    let formatter = MessageFormatter::new(Some(template.as_bytes()));
    let text = formatter.format(&request, passed, error.as_ref()).unwrap();
    assert_eq!(text.to_string(), result(&request, &response));
}

/// `new ResponseException('Test', $request, $response)`.
fn error(request: &Request, response: &Response) -> Value {
    TransferException::response(
        ResponseClass::Response,
        "Test",
        request.clone(),
        response.clone(),
        None,
    )
    .into_value()
}

/// Recorded with PHP 8.4: spaces in the braces are ignored, an unknown
/// name is empty and other braces stay.
#[rstest]
#[case("{ method }|{\tmethod\n}", "GET|GET")]
#[case("a{unknown}b", "ab")]
#[case("{{method}}", "{GET}")]
#[case("{}{me thod}{method", "{}{me thod}{method")]
fn finds_variables_as_pcre(#[case] template: &str, #[case] expected: &str) {
    let formatter = MessageFormatter::new(Some(template.as_bytes()));
    let text = formatter.format(&get("/"), None, None).unwrap();
    assert_eq!(text.to_string(), expected);
}
