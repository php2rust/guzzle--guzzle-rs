//! Upstream: guzzlehttp/guzzle tests/Handler/MockHandlerTest.php

use std::sync::Arc;
use std::{env, fs, process, slice};

use guzzle_promises::create::promise_for;
use guzzle_promises::{callback, utils};
use guzzle_psr7::stream::Stream;
use guzzle_psr7::utils::stream_to_value;
use php2rs_compatibility_tools::value::stream::{stream_get_meta_data, tmpfile};
use php2rs_compatibility_tools::value::{Key, PhpArray, Value};
use php2rs_guzzle_guzzle::exception::{
    BAD_RESPONSE_EXCEPTION, REQUEST_EXCEPTION, RESPONSE_EXCEPTION, instance_of,
};
use php2rs_guzzle_guzzle::handler::MockHandler;
use php2rs_guzzle_guzzle::php::{as_request, as_response};
use php2rs_guzzle_guzzle::transfer_stats::{TransferStats, as_transfer_stats};

use crate::support::{
    Calls, arr, expect_thrown, header_line, mock, req, res, res_with, same_object, same_request,
    same_response, throwable, thrown_message, transfer_exception,
};

const URI: &str = "http://example.com";
const ON_HEADERS_ERROR: &str = "An error was encountered during the on_headers event";

/// The statistics the `on_stats` closure got.
fn with_stats<T>(calls: &Calls, f: impl FnOnce(&TransferStats) -> T) -> T {
    let stats = calls.argument(0, 0);
    f(as_transfer_stats(&stats).unwrap())
}

#[test]
fn test_returns_mock_response() {
    let response = res(200);
    let mock = mock(slice::from_ref(&response));
    let promise = mock.invoke(&req(URI), &PhpArray::new()).unwrap();
    assert!(same_object(&response, Some(&promise.wait(true).unwrap())));
}

#[test]
fn test_is_countable() {
    let response = res(200);
    assert_eq!(mock(&[response.clone(), response]).count(), 2);
}

#[test]
fn test_empty_handler_is_countable() {
    assert_eq!(MockHandler::new(None, None, None).unwrap().count(), 0);
}

#[test]
fn test_ensures_each_append_on_creation_is_valid() {
    expect_thrown(
        MockHandler::new(Some(&[Value::from("a")]), None, None),
        "TypeError",
        "",
    );
}

#[test]
fn test_ensures_each_append_is_valid() {
    let mock = mock(&[]);
    let queued = Value::Array(PhpArray::list([Value::from("a")]));
    expect_thrown(mock.append(&[queued]), "TypeError", "");
}

#[test]
fn test_can_queue_exceptions() {
    let e = throwable("Exception", "a");
    let mock = mock(slice::from_ref(&e));
    let promise = mock.invoke(&req(URI), &PhpArray::new()).unwrap();
    assert!(same_object(&e, Some(&promise.wait(true).unwrap_err())));
}

#[test]
fn test_can_get_last_request_and_options() {
    let mock = mock(&[res(200)]);
    let request = req(URI);
    let options = arr([("foo", Value::from("bar"))]);
    mock.invoke(&request, &options).unwrap();
    assert!(same_object(&request, mock.get_last_request().as_ref()));
    assert_eq!(mock.get_last_options(), options);
}

#[test]
fn test_sink_filename() {
    let filename = env::temp_dir().join(format!("mock_test_{}", process::id()));
    let mock = mock(&[res_with(200, &[], "TEST CONTENT")]);
    let options = arr([("sink", Value::from(filename.to_str().unwrap()))]);
    let promise = mock.invoke(&req("/"), &options).unwrap();
    promise.wait(true).unwrap();
    let contents = fs::read(&filename);
    let _ = fs::remove_file(&filename);
    assert_eq!(contents.unwrap(), b"TEST CONTENT");
}

/// `assertStringEqualsFile($uri, 'TEST CONTENT')`.
#[track_caller]
fn assert_file_contents(uri: &Value) {
    let uri = uri.to_php_string().unwrap().to_string();
    assert_eq!(fs::read(uri).unwrap(), b"TEST CONTENT");
}

#[test]
fn test_sink_resource() {
    let file = tmpfile().unwrap();
    let meta = stream_get_meta_data(&file).unwrap();
    let mock = mock(&[res_with(200, &[], "TEST CONTENT")]);
    let options = arr([("sink", Value::Resource(file))]);
    mock.invoke(&req("/"), &options)
        .unwrap()
        .wait(true)
        .unwrap();
    assert_file_contents(meta.get(&Key::from("uri")).unwrap());
}

#[test]
fn test_sink_stream() {
    let stream = Stream::new(&Value::Resource(tmpfile().unwrap()), &PhpArray::new()).unwrap();
    let mock = mock(&[res_with(200, &[], "TEST CONTENT")]);
    let options = arr([("sink", stream_to_value(Arc::clone(&stream)))]);
    mock.invoke(&req("/"), &options)
        .unwrap()
        .wait(true)
        .unwrap();
    assert_file_contents(&stream.get_metadata(Some(b"uri")));
}

#[test]
fn test_can_enqueue_callables() {
    let response = res(200);
    let mock = mock(&[Calls::new().returning(response.clone())]);
    let options = arr([("foo", Value::from("bar"))]);
    let promise = mock.invoke(&req(URI), &options).unwrap();
    assert!(same_object(&response, Some(&promise.wait(true).unwrap())));
}

#[test]
fn test_queued_callable_can_return_promise() {
    let response = res(201);
    let promise = promise_for(response.clone()).to_value();
    let mock = mock(&[Calls::new().returning(promise)]);
    let promise = mock.invoke(&req(URI), &PhpArray::new()).unwrap();
    assert!(same_object(&response, Some(&promise.wait(true).unwrap())));
}

#[test]
fn test_queued_callable_can_return_throwable() {
    let reason = throwable("RuntimeException", "failed");
    let mock = mock(&[Calls::new().returning(reason)]);
    let promise = mock.invoke(&req(URI), &PhpArray::new()).unwrap();
    expect_thrown(promise.wait(true), "RuntimeException", "failed");
}

#[test]
fn test_ensures_on_headers_is_callable() {
    let options = arr([("on_headers", Value::from("error!"))]);
    expect_thrown(
        mock(&[res(200)]).invoke(&req(URI), &options),
        "InvalidArgumentException",
        "",
    );
}

/// A closure that throws `new $class('test')`.
fn throwing(class: &'static str) -> Value {
    Calls::new().closure(move |_| Err(throwable(class, "test")))
}

#[test]
fn test_rejects_promise_when_on_headers_fails() {
    let options = arr([("on_headers", throwing("Exception"))]);
    let promise = mock(&[res(200)]).invoke(&req(URI), &options).unwrap();
    expect_thrown(promise.wait(true), REQUEST_EXCEPTION, ON_HEADERS_ERROR);
}

#[test]
fn test_rejects_promise_when_on_headers_throws_throwable() {
    let options = arr([("on_headers", throwing("Error"))]);
    let promise = mock(&[res(200)]).invoke(&req(URI), &options).unwrap();
    let e = expect_thrown(promise.wait(true), RESPONSE_EXCEPTION, "");
    assert_eq!(thrown_message(&e), ON_HEADERS_ERROR);
    let previous = transfer_exception(&e).get_previous().unwrap();
    assert!(instance_of(previous, "Error"));
}

/// The assertions of the tests whose `on_headers` fails: the exception
/// the promise throws is the one `on_stats` got.
fn assert_stats_of_failed_on_headers(queued: Value, response: &Value) {
    let request = req(URI);
    let stats = Calls::new();
    let options = arr([
        ("on_headers", throwing("RuntimeException")),
        ("on_stats", stats.returning(Value::Null)),
    ]);
    let promise = mock(&[queued]).invoke(&request, &options).unwrap();
    let e = expect_thrown(promise.wait(true), RESPONSE_EXCEPTION, "");
    assert_eq!(thrown_message(&e), ON_HEADERS_ERROR);
    let response = as_response(response).unwrap();
    assert!(same_response(
        response,
        transfer_exception(&e).get_response()
    ));
    with_stats(&stats, |stats| {
        assert!(same_request(
            as_request(&request).unwrap(),
            stats.get_request()
        ));
        assert!(stats.has_response());
        assert!(same_response(response, stats.get_response()));
        assert!(same_object(&e, Some(stats.get_handler_error_data())));
    });
}

#[test]
fn test_invokes_on_stats_when_on_headers_fails() {
    let response = res(200);
    assert_stats_of_failed_on_headers(response.clone(), &response);
}

#[test]
fn test_invokes_on_headers_with_response_and_request() {
    let response = res_with(201, &[("X-Foo", "bar")], "");
    let request = req(URI);
    let calls = Calls::new();
    let options = arr([(
        "on_headers",
        calls.closure(|arguments| {
            assert_eq!(header_line(&arguments[0], "X-Foo"), "bar");
            Ok(Value::Null)
        }),
    )]);
    let promise = mock(slice::from_ref(&response))
        .invoke(&request, &options)
        .unwrap();
    assert!(same_object(&response, Some(&promise.wait(true).unwrap())));
    assert!(same_object(&response, Some(&calls.argument(0, 0))));
    assert!(same_object(&request, Some(&calls.argument(0, 1))));
}

/// The assertions of the tests whose queued value gives `response`.
fn assert_on_headers_gets_response(queued: Value, response: &Value) {
    let calls = Calls::new();
    let options = arr([("on_headers", calls.returning(Value::Null))]);
    let promise = mock(&[queued]).invoke(&req(URI), &options).unwrap();
    assert!(same_object(response, Some(&promise.wait(true).unwrap())));
    assert!(same_object(response, Some(&calls.argument(0, 0))));
}

#[test]
fn test_invokes_on_headers_with_queued_promise_response() {
    let response = res_with(202, &[("X-Foo", "bar")], "");
    assert_on_headers_gets_response(promise_for(response.clone()).to_value(), &response);
}

#[test]
fn test_invokes_on_headers_after_queued_callable_returns_response() {
    let response = res_with(203, &[("X-Foo", "bar")], "");
    assert_on_headers_gets_response(Calls::new().returning(response.clone()), &response);
}

#[test]
fn test_invokes_on_headers_after_queued_callable_returns_promise() {
    let response = res_with(204, &[("X-Foo", "bar")], "");
    let promise = promise_for(response.clone()).to_value();
    assert_on_headers_gets_response(Calls::new().returning(promise), &response);
}

#[test]
fn test_does_not_invoke_on_headers_for_queued_throwable() {
    let reason = throwable("RuntimeException", "failed");
    let calls = Calls::new();
    let options = arr([("on_headers", calls.returning(Value::Null))]);
    let promise = mock(slice::from_ref(&reason))
        .invoke(&req(URI), &options)
        .unwrap();
    assert!(same_object(&reason, Some(&promise.wait(true).unwrap_err())));
    assert_eq!(calls.count(), 0);
}

#[test]
fn test_invokes_on_stats_when_promise_on_headers_fails() {
    let response = res(200);
    assert_stats_of_failed_on_headers(promise_for(response.clone()).to_value(), &response);
}

#[test]
fn test_invokes_on_fulfilled() {
    let response = res(200);
    let calls = Calls::new();
    let mock = MockHandler::new(
        Some(slice::from_ref(&response)),
        Some(calls.returning(Value::Null)),
        None,
    )
    .unwrap();
    mock.invoke(&req(URI), &PhpArray::new())
        .unwrap()
        .wait(true)
        .unwrap();
    assert!(same_object(&response, Some(&calls.argument(0, 0))));
}

#[test]
fn test_invokes_on_rejected() {
    let e = throwable("Exception", "a");
    let calls = Calls::new();
    let on_rejected = calls.returning(Value::Null);
    let mock = MockHandler::new(Some(slice::from_ref(&e)), None, Some(on_rejected)).unwrap();
    let promise = mock.invoke(&req(URI), &PhpArray::new()).unwrap();
    promise.wait(false).unwrap();
    assert!(same_object(&e, Some(&calls.argument(0, 0))));
}

#[test]
fn test_late_rejected_handler_receives_rejected_reason() {
    let e = throwable("Exception", "a");
    let promise = mock(slice::from_ref(&e))
        .invoke(&req(URI), &PhpArray::new())
        .unwrap();
    promise.wait(false).unwrap();
    let calls = Calls::new();
    let recorded = calls.clone();
    promise.then(
        None,
        Some(callback(move |reason| {
            recorded.record(&[reason]);
            Ok(Value::Null)
        })),
    );
    utils::queue().run().unwrap();
    assert!(same_object(&e, Some(&calls.argument(0, 0))));
}

#[test]
fn test_throws_when_no_more_responses() {
    expect_thrown(
        mock(&[]).invoke(&req(URI), &PhpArray::new()),
        "OutOfBoundsException",
        "",
    );
}

#[test]
fn test_can_create_with_default_middleware() {
    let stack = MockHandler::create_with_middleware(Some(&[res(500)]), None, None).unwrap();
    let options = arr([("http_errors", Value::Bool(true))]);
    let promise = stack.invoke(&req(URI), &options).unwrap();
    let promise = guzzle_promises::as_promise(&promise).unwrap();
    expect_thrown(promise.wait(true), BAD_RESPONSE_EXCEPTION, "");
}

#[test]
fn test_invokes_on_stats_function_for_response() {
    let (request, response) = (req(URI), res(200));
    let calls = Calls::new();
    let options = arr([("on_stats", calls.returning(Value::Null))]);
    let promise = mock(slice::from_ref(&response))
        .invoke(&request, &options)
        .unwrap();
    promise.wait(true).unwrap();
    with_stats(&calls, |stats| {
        assert!(same_response(
            as_response(&response).unwrap(),
            stats.get_response()
        ));
        assert!(same_request(
            as_request(&request).unwrap(),
            stats.get_request()
        ));
    });
}

#[test]
fn test_rejects_non_callable_on_stats() {
    let options = arr([("on_stats", Value::Bool(false))]);
    let result = mock(&[res(200)])
        .invoke(&req(URI), &options)
        .and_then(|promise| promise.wait(true));
    expect_thrown(
        result,
        "InvalidArgumentException",
        "on_stats must be callable",
    );
}

/// Sends a request whose queued exception rejects it, with the options:
/// the calls of `on_stats`.
fn stats_for_error(request: &Value, e: &Value, mut options: PhpArray) -> Calls {
    let calls = Calls::new();
    options.insert("on_stats", calls.returning(Value::Null));
    let promise = mock(slice::from_ref(e)).invoke(request, &options).unwrap();
    promise.wait(false).unwrap();
    calls
}

#[test]
fn test_invokes_on_stats_function_for_error() {
    let request = req(URI);
    let e = throwable("Exception", "a");
    let calls = stats_for_error(&request, &e, PhpArray::new());
    with_stats(&calls, |stats| {
        assert!(same_object(&e, Some(stats.get_handler_error_data())));
        assert!(stats.get_response().is_none());
        assert!(same_request(
            as_request(&request).unwrap(),
            stats.get_request()
        ));
    });
}

/// `$stats->getTransferTime()` with the `transfer_time` option.
fn transfer_time(value: Value) -> Option<f64> {
    let e = throwable("Exception", "a");
    let calls = stats_for_error(&req(URI), &e, arr([("transfer_time", value)]));
    with_stats(&calls, TransferStats::get_transfer_time)
}

#[test]
fn test_transfer_time() {
    assert_eq!(transfer_time(Value::Float(0.4)), Some(0.4));
}

#[test]
fn test_transfer_time_accepts_numeric_string() {
    assert_eq!(transfer_time(Value::from("0.4")), Some(0.4));
}

#[test]
fn test_reset_queue() {
    let mock = mock(&[res(200), res(204)]);
    assert_eq!(mock.count(), 2);
    mock.reset();
    assert_eq!(mock.count(), 0);
    mock.append(&[res(500)]).unwrap();
    assert_eq!(mock.count(), 1);
}
