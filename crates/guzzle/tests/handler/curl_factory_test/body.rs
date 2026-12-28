//! Timeouts, the framing of the request body, and the pool.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use guzzle_promises::PromiseRef;
use guzzle_promises::create::promise_for;
use guzzle_promises::exception::Throws;
use guzzle_psr7::Request;
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::utils::{StreamSource, caseless_contains, stream_for};
use php2rs_compatibility_tools::curl::constants::{
    CURL_VERSION_SSL, CURLE_OPERATION_TIMEOUTED, CURLE_TOO_MANY_REDIRECTS,
    CURLOPT_CONNECTTIMEOUT_MS, CURLOPT_HTTPHEADER, CURLOPT_INFILESIZE, CURLOPT_NOSIGNAL,
    CURLOPT_POSTFIELDS, CURLOPT_READFUNCTION, CURLOPT_TIMEOUT_MS, CURLOPT_UPLOAD,
};
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::handler::curl_factory::CurlFactoryInterface as _;
use php2rs_guzzle_guzzle::php;
use psr_http_message::Stream;
use rstest::rstest;

use super::{
    REQUEST_EXCEPTION, URL, assert_invalid, create, curl, curl_version, factory, finish, try_create,
};
use crate::support::{
    arr, expect_thrown, get, list, new_request, previous_class, response, same_request, strings,
    thrown_message, transfer_exception,
};

#[track_caller]
fn assert_int(option: i64, expected: i64) {
    assert_eq!(curl(option), Some(Value::Int(expected)));
}

/// The `timeout` and `connect_timeout` options.
fn timeouts(timeout: impl Into<Value>, connect_timeout: impl Into<Value>) -> PhpArray {
    arr([
        ("timeout", timeout.into()),
        ("connect_timeout", connect_timeout.into()),
    ])
}

#[test]
fn test_adds_timeouts() {
    create(URL, &timeouts(0.1, 0.2));
    assert_int(CURLOPT_TIMEOUT_MS, 100);
    assert_int(CURLOPT_CONNECTTIMEOUT_MS, 200);
}

#[test]
fn test_adds_zero_timeouts() {
    create(URL, &timeouts(0, 0));
    assert_int(CURLOPT_TIMEOUT_MS, 0);
    assert_int(CURLOPT_CONNECTTIMEOUT_MS, 2_147_483_647);
    assert_eq!(curl(CURLOPT_NOSIGNAL), None);
}

#[test]
fn test_truncates_timeouts_to_milliseconds() {
    create(URL, &timeouts(0.0015, 0.0025));
    assert_int(CURLOPT_TIMEOUT_MS, 1);
    assert_int(CURLOPT_CONNECTTIMEOUT_MS, 2);
}

#[rstest]
#[case("timeout", 0.0001.into())]
#[case("timeout", Value::Int(-1))]
#[case("connect_timeout", 0.0001.into())]
#[case("connect_timeout", Value::Int(-1))]
fn test_rejects_invalid_curl_timeouts(#[case] option: &str, #[case] value: Value) {
    let message = format!("{option} must be 0 or greater than or equal to 0.001 seconds");
    assert_invalid(URL, &arr([(option, value)]), &[&message]);
}

/// A body that does not know its size.
fn unsized_body(contents: &str) -> Stream {
    let body = stream_for(contents.into(), &PhpArray::new()).unwrap();
    FnStream::decorate(&body, FnMethods::new().get_size(|| Ok(None)))
}

/// `new Request('PUT', Server::$url, $headers, $body)`.
fn put(headers: &PhpArray, body: impl Into<StreamSource>) -> Request {
    Request::new(b"PUT", URL, headers, Some(body.into()), b"1.1").unwrap()
}

/// Creates the handle of a request without options.
#[track_caller]
fn create_request(request: &Request) {
    factory(3).create(request, &PhpArray::new()).unwrap();
}

/// The body goes out through `CURLOPT_READFUNCTION`, with this length.
#[track_caller]
fn assert_upload(size: Option<i64>) {
    assert!(curl(CURLOPT_UPLOAD).unwrap().is_truthy());
    let read = curl(CURLOPT_READFUNCTION).unwrap();
    assert_eq!(read.debug_type(), "Closure");
    assert_eq!(curl(CURLOPT_INFILESIZE), size.map(Value::Int));
    assert_eq!(curl(CURLOPT_POSTFIELDS), None);
}

#[rstest]
#[case::below_threshold(999_999, false)]
#[case::at_threshold(1_000_000, true)]
#[case::above_threshold(1_000_001, true)]
fn test_selects_curl_body_mode_from_known_body_size(
    #[case] size: usize,
    #[case] is_streamed: bool,
) {
    create_request(&put(&PhpArray::new(), "x".repeat(size).as_str()));
    if is_streamed {
        assert_upload(Some(size.try_into().unwrap()));
    } else {
        assert_eq!(curl(CURLOPT_UPLOAD), None);
        assert_eq!(curl(CURLOPT_READFUNCTION), None);
        assert!(curl(CURLOPT_POSTFIELDS).is_some());
    }
}

/// `['Content-Length' => $length]`.
fn content_length(length: Value) -> PhpArray {
    arr([("Content-Length", length)])
}

#[rstest]
#[case::plain("1000000".into())]
#[case::leading_zeros("001000000".into())]
#[case::comma_equivalent("001000000, 1000000".into())]
#[case::duplicate_equivalent(list(&["001000000", "1000000"]))]
fn test_uses_parsed_request_content_length_for_curl_upload(#[case] length: Value) {
    create_request(&put(&content_length(length), unsized_body("foo")));
    assert_upload(Some(1_000_000));
}

#[test]
fn test_unknown_body_with_small_content_length_uses_streaming_callback() {
    create_request(&put(&content_length("3".into()), unsized_body("foo")));
    assert_upload(Some(3));
}

/// The lines of `CURLOPT_HTTPHEADER`.
#[track_caller]
fn header_lines() -> Vec<String> {
    let Some(Value::Array(lines)) = curl(CURLOPT_HTTPHEADER) else {
        panic!("no CURLOPT_HTTPHEADER");
    };
    let lines = lines.values().filter_map(Value::to_php_string);
    lines.map(|line| line.to_string()).collect()
}

#[track_caller]
fn assert_no_header(name: &str) {
    for line in header_lines() {
        assert!(
            !caseless_contains(line.as_bytes(), name.as_bytes()),
            "{line}"
        );
    }
}

#[test]
fn test_unknown_body_with_zero_content_length_is_not_read() {
    let body = stream_for("payload".into(), &PhpArray::new()).unwrap();
    let methods = FnMethods::new()
        .get_size(|| Ok(None))
        .is_seekable(|| panic!("the zero-length body must not be inspected"))
        .read(|_| panic!("the zero-length body must not be read"));
    let body: Stream = FnStream::decorate(&body, methods);
    create_request(&put(&content_length("0".into()), body));
    for option in [CURLOPT_UPLOAD, CURLOPT_READFUNCTION, CURLOPT_POSTFIELDS] {
        assert_eq!(curl(option), None, "{option}");
    }
    assert!(header_lines().contains(&"Content-Length: 0".to_owned()));
}

#[test]
fn test_normalizes_equivalent_request_content_length_for_curl_headers() {
    let headers = content_length(list(&["0000", "0"]));
    create_request(&Request::new(b"GET", URL, &headers, None, b"1.1").unwrap());
    let lines = header_lines();
    assert!(lines.contains(&"Content-Length: 0".to_owned()));
    assert!(!lines.contains(&"Content-Length: 0000".to_owned()));
}

#[test]
fn test_removes_provisional_chunked_header_before_curl_serialization() {
    create_request(&put(&strings(&[("Transfer-Encoding", "ChUnKeD")]), "foo"));
    assert_eq!(curl(CURLOPT_POSTFIELDS), Some(Value::from("foo")));
    assert_no_header("Transfer-Encoding:");
}

#[test]
fn test_lets_curl_frame_unknown_http11_body() {
    let headers = strings(&[("Transfer-Encoding", "chunked")]);
    create_request(&put(&headers, unsized_body("foo")));
    assert_upload(None);
    assert_no_header("Content-Length:");
    assert_no_header("Transfer-Encoding:");
}

const INVALID_LENGTH: &str = "Invalid Content-Length request header";

#[rstest]
#[case::empty("".into())]
#[case::empty_comma_member("3,".into())]
#[case::non_digit("abc".into())]
#[case::partial_numeric("3abc".into())]
#[case::signed("-1".into())]
#[case::decimal("3.0".into())]
#[case::conflicting_comma("3, 5".into())]
#[case::conflicting_duplicate(list(&["3", "5"]))]
fn test_rejects_invalid_curl_request_content_length(#[case] length: Value) {
    let request = put(&content_length(length), "foo");
    let result = factory(3).create(&request, &PhpArray::new());
    expect_thrown(result, REQUEST_EXCEPTION, INVALID_LENGTH);
}

#[test]
fn test_rejects_unrepresentable_request_content_length_for_curl_upload() {
    let request = put(&content_length("92233720368547758070".into()), "foo");
    let result = factory(3).create(&request, &PhpArray::new());
    let thrown = expect_thrown(result, REQUEST_EXCEPTION, "");
    let message = "Content-Length exceeds the maximum integer size supported on this platform";
    assert_eq!(thrown_message(&thrown), message);
    assert!(same_request(
        transfer_exception(&thrown).get_request(),
        &request
    ));
    assert_eq!(
        previous_class(&thrown).as_deref(),
        Some("OverflowException")
    );
}

#[test]
fn test_rejects_invalid_curl_request_content_length_with_empty_body() {
    let request = new_request("POST", URL, &[("Content-Length", "abc")], None);
    let result = factory(3).create(&request, &PhpArray::new());
    expect_thrown(result, REQUEST_EXCEPTION, INVALID_LENGTH);
}

#[test]
fn test_ensures_dir_exists_before_throwing_warning() {
    expect_thrown(
        try_create(URL, &strings(&[("sink", "/does/not/exist/so/error.txt")])),
        "RuntimeException",
        "Directory /does/not/exist/so does not exist for sink value of \
         /does/not/exist/so/error.txt",
    );
}

#[rstest]
#[case::user_and_password(
    "guzzle-test://user:secret@example.com/so/error.txt?a=b#c",
    "Directory guzzle-test://***@example.com/so does not exist for sink value of \
     guzzle-test://***@example.com/so/error.txt?a=b#c"
)]
#[case::control_byte_in_the_path(
    "guzzle-test://user:secret@example.com/s\x01o/error.txt",
    "Directory guzzle-test://***@example.com/s\\x01o does not exist for sink value of \
     guzzle-test://***@example.com/s\\x01o/error.txt"
)]
#[case::slash_in_the_password(
    "guzzle-test://user:se/cret@example.com",
    "Directory guzzle-test: does not exist for sink value of guzzle-test://***@example.com"
)]
#[case::no_authority(
    "guzzle-test:///does/not/user@exist/error.txt",
    "Directory guzzle-test:///does/not/user@exist does not exist for sink value of \
     guzzle-test:///does/not/user@exist/error.txt"
)]
#[case::drive_letter(
    "C://user@does/not/exist/error.txt",
    "Directory C://user@does/not/exist does not exist for sink value of \
     C://user@does/not/exist/error.txt"
)]
#[case::relative_path(
    "user@does/not/exist/error.txt",
    "Directory user@does/not/exist does not exist for sink value of \
     user@does/not/exist/error.txt"
)]
fn test_redacts_url_user_info_in_missing_sink_directory_error(
    #[case] sink: &str,
    #[case] expected: &str,
) {
    let e = try_create(URL, &strings(&[("sink", sink)])).unwrap_err();
    assert_eq!(thrown_message(&e), expected);
}

#[test]
fn test_closes_idle_handles() {
    let factory = factory(3);
    let create = || factory.create(&get(URL), &PhpArray::new()).unwrap();
    let easy = create();
    let pooled = easy.lock().handle.clone();
    factory.release(&easy).unwrap();
    assert_eq!(factory.idle_handles(), 1);
    let easy = create();
    assert_eq!(easy.lock().handle, pooled);
    let others = [create(), create(), create()];
    factory.release(&easy).unwrap();
    assert_eq!(factory.idle_handles(), 1);
    for (easy, idle) in others.iter().zip([2, 3, 3]) {
        factory.release(easy).unwrap();
        assert_eq!(factory.idle_handles(), idle);
    }
}

#[rstest]
#[case::libcurl_that_keeps_failing("8.14.1", 0)]
#[case::libcurl_that_forgets_the_rewind("8.16.0", 1)]
fn test_pools_handle_after_failed_rewind_unless_libcurl_keeps_failing(
    #[case] version: &str,
    #[case] pooled: usize,
) {
    curl_version(version, CURL_VERSION_SSL);
    let factory = factory(3);
    let easy = factory.create(&get(URL), &PhpArray::new()).unwrap();
    easy.lock().errno = 65;
    factory.release(&easy).unwrap();
    assert_eq!(factory.idle_handles(), pooled);
}

/// How a streamed upload ended.
struct Outcome {
    reads_body: bool,
    errno: i64,
    status: Option<i64>,
}

const fn outcome(reads_body: bool, errno: i64, status: Option<i64>) -> Outcome {
    Outcome {
        reads_body,
        errno,
        status,
    }
}

#[rstest]
#[case::completed("8.14.1", outcome(true, 0, Some(200)), 1)]
#[case::failed("8.14.1", outcome(true, CURLE_OPERATION_TIMEOUTED, None), 0)]
#[case::replay_refused("8.14.1", outcome(true, CURLE_TOO_MANY_REDIRECTS, Some(417)), 0)]
#[case::replay_refused_before_the_body_was_read(
    "8.14.1",
    outcome(false, CURLE_TOO_MANY_REDIRECTS, Some(417)),
    1
)]
#[case::failed_on_a_libcurl_that_forgets_the_rewind(
    "8.16.0",
    outcome(true, CURLE_OPERATION_TIMEOUTED, None),
    1
)]
fn test_pools_handle_unless_libcurl_may_keep_rewind_pending(
    #[case] version: &str,
    #[case] outcome: Outcome,
    #[case] pooled: usize,
) {
    curl_version(version, CURL_VERSION_SSL);
    let factory = factory(3);
    let request = put(
        &strings(&[("Expect", "100-Continue")]),
        unsized_body("test"),
    );
    let easy = factory.create(&request, &PhpArray::new()).unwrap();
    if outcome.reads_body {
        let read = curl(CURLOPT_READFUNCTION).unwrap();
        let handle = easy.lock().handle().unwrap().to_value();
        php::call(&read, &[handle, Value::Null, Value::Int(2)]).unwrap();
    }
    {
        let mut easy = easy.lock();
        easy.errno = outcome.errno;
        easy.response = outcome.status.map(response);
    }
    let retry = |_: &Request, _: &PhpArray| -> Throws<PromiseRef> {
        Ok(promise_for(php::response_value(response(200))))
    };
    // Only the pool matters here
    let _ = finish(&retry, &easy, &factory);
    assert_eq!(factory.idle_handles(), pooled);
}
