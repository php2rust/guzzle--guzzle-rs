//! Upstream: guzzlehttp/guzzle tests/Exception/RequestExceptionTest.php

use guzzle_promises::exception::Throws;
use guzzle_psr7::{Request, Response, diagnostic_value};
use php2rs_compatibility_tools::value::{PhpArray, PhpString};
use php2rs_guzzle_guzzle::body_summarizer::BodySummarizerInterface;
use php2rs_guzzle_guzzle::exception::{
    CLIENT_EXCEPTION, NETWORK_EXCEPTION_INTERFACE, REQUEST_EXCEPTION, REQUEST_EXCEPTION_INTERFACE,
    RESPONSE_EXCEPTION, SERVER_EXCEPTION, TransferClass, TransferException,
};
use php2rs_guzzle_guzzle::php::from_thrown;
use psr_http_message::{MessageInterface, ResponseInterface};
use rstest::rstest;

use crate::support::{
    expect_thrown, get, is, message, new_request, new_response, response, response_with_body,
    same_request, same_response,
};

/// `RequestException::create($request, $response)`.
fn create(request: &Request, response: &Response) -> TransferException {
    TransferException::create(request, Some(response), None, None).unwrap()
}

/// The exception of a response with this status has the class, and these
/// texts in its message.
#[track_caller]
fn assert_created(status: i64, class: &str, texts: [&str; 2]) {
    let e = create(&get("/"), &response(status));
    let message = message(&e);
    assert!(texts.iter().all(|text| message.contains(text)), "{message}");
    assert!(is(&e, class));
}

#[test]
fn test_has_request() {
    let req = get("/");
    let e = TransferException::new(TransferClass::Request, "foo", req.clone(), 0, None);
    assert!(is(&e, REQUEST_EXCEPTION_INTERFACE));
    assert!(!is(&e, NETWORK_EXCEPTION_INTERFACE));
    assert!(same_request(&req, e.get_request()));
    assert_eq!("foo", message(&e));
    assert_eq!(0, e.get_code());
}

#[test]
fn test_creates_generate_exception() {
    let e = TransferException::create(&get("/"), None, None, None).unwrap();
    assert_eq!(message(&e), "Error completing request");
    assert!(is(&e, REQUEST_EXCEPTION));
}

#[test]
fn test_creates_client_error_response_exception() {
    assert_created(400, CLIENT_EXCEPTION, ["GET /", "400 Bad Request"]);
}

#[test]
fn test_creates_server_error_response_exception() {
    assert_created(
        500,
        SERVER_EXCEPTION,
        ["GET /", "500 Internal Server Error"],
    );
}

/// The anonymous summarizer of the next test.
struct UnsafeSummarizer;

impl BodySummarizerInterface for UnsafeSummarizer {
    fn summarize(&self, _: &dyn MessageInterface) -> Throws<Option<PhpString>> {
        Ok(Some(PhpString::from(b"summary\x1B\xFF".to_vec())))
    }
}

#[test]
fn test_escapes_unsafe_generated_response_diagnostics_without_changing_the_response() {
    let reason = "Internal \u{9B}Error".as_bytes();
    let body = Some("raw body".into());
    let response = Response::new(500, &PhpArray::new(), body, b"1.1", Some(reason)).unwrap();
    let e = TransferException::create(&get("/"), Some(&response), None, Some(&UnsafeSummarizer))
        .unwrap();
    assert_eq!(
        message(&e),
        r"Server error: `GET /` resulted in a `500 Internal \x9BError` response: summary\x1B\xFF"
    );
    assert!(same_response(&response, e.get_response()));
    let response = e.get_response().unwrap();
    assert_eq!(response.get_reason_phrase().as_bytes(), reason);
    assert_eq!(
        response.get_body().to_php_string().unwrap().as_bytes(),
        b"raw body"
    );
}

#[test]
fn test_creates_generic_error_response_exception() {
    assert_created(300, RESPONSE_EXCEPTION, ["GET /", "300 "]);
}

#[test]
fn test_throws_invalid_argument_exception_on_out_of_bounds_response_code() {
    let response = Response::new(600, &PhpArray::new(), None, b"1.1", None);
    expect_thrown(
        response.map_err(from_thrown),
        "InvalidArgumentException",
        "Status code must be an integer value between 1xx and 5xx.",
    );
}

#[rstest]
#[case("You broke the test!")]
#[case("<h1>zlomený zkouška</h1>")]
#[case(r#"{"tester": "Philépe Gonzalez"}"#)]
#[case("<xml>\n\t<text>Your friendly test</text>\n</xml>")]
#[case(r#"document.body.write("here comes a test");"#)]
#[case("body:before {\n\tcontent: 'test style';\n}")]
fn test_creates_exception_with_printable_body_summary(#[case] content: &str) {
    let e = create(&get("/"), &response_with_body(500, content));
    let escaped = diagnostic_value::escape(content.as_bytes());
    let message = message(&e);
    assert!(message.contains(&*escaped), "{message}");
    assert!(is(&e, REQUEST_EXCEPTION));
}

#[test]
fn test_creates_exception_with_truncated_summary() {
    let e = create(&get("/"), &response_with_body(500, &"+".repeat(121)));
    let expected = format!("{} (truncated...)", "+".repeat(120));
    assert!(message(&e).contains(&expected));
}

#[test]
fn test_exception_message_ignores_empty_body() {
    let e = create(&get("/"), &response(500));
    assert!(message(&e).ends_with("response"));
}

#[test]
fn test_has_status_code_as_exception_code() {
    assert_eq!(create(&get("/"), &response(442)).get_code(), 442);
}

/// The message for this URI does not have the user info.
#[track_caller]
fn assert_obfuscated(uri: &str, secret: &str) {
    let message = message(&create(&get(uri), &response(500)));
    assert!(message.contains("http://***@www.oo.com"), "{message}");
    assert!(!message.contains(secret), "{message}");
}

#[test]
fn test_obfuscate_url_with_token() {
    assert_obfuscated("http://secret-token@www.oo.com", "secret-token");
}

#[test]
fn test_obfuscate_url_with_username_and_password() {
    assert_obfuscated("http://user:password@www.oo.com", "password");
}

#[test]
fn test_redacts_sensitive_uri_components_without_removing_body_summary() {
    let uri = "https://user:password@example.test/token?tenant=acme&code=secret#trace";
    let request = new_request("POST", uri, &[], None);
    let body = r#"{"error":"BODY_PREFIX_MARKER"}"#;
    let response = new_response(401, &[], body);
    let e = create(&request, &response);
    assert_eq!(
        message(&e),
        r#"Client error: `POST https://***@example.test/token` resulted in a `401 Unauthorized` response: {"error":"BODY_PREFIX_MARKER"}"#
    );
    assert!(same_request(&request, e.get_request()));
    assert!(same_response(&response, e.get_response()));
    let stream = response.get_body();
    assert!(stream.is_readable());
    assert_eq!(stream.to_php_string().unwrap().as_bytes(), body.as_bytes());
}
