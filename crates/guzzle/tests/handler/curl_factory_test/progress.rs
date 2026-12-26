//! The `progress` option.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlFactoryTest.php

use php2rs_compatibility_tools::curl::constants::{
    CURL_PREREQFUNC_OK, CURLE_ABORTED_BY_CALLBACK, CURLOPT_PREREQFUNCTION,
    CURLOPT_PROGRESSFUNCTION, CURLOPT_XFERINFOFUNCTION,
};
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::handler::curl_factory::CurlFactoryInterface as _;
use php2rs_guzzle_guzzle::handler::easy_handle::EasyRef;
use php2rs_guzzle_guzzle::php::{self, as_int, callable};

use super::{REQUEST_EXCEPTION, URL, assert_invalid, curl, factory, finish, no_retry, raw};
use crate::support::{
    Calls, arr, expect_thrown, get, same_object, strings, throwable, thrown_message,
    transfer_exception,
};

const ABORTED: &str = "The transfer was aborted by the progress callback";
const FAILED: &str = "An error was encountered during the progress event";

/// `['progress' => $callback]`.
fn progress(callback: Value) -> PhpArray {
    arr([("progress", callback)])
}

/// `$callback($easy->handle, ...$numbers)`.
#[track_caller]
pub(super) fn call_progress(easy: &EasyRef, numbers: [f64; 4]) -> Value {
    let callback = curl(CURLOPT_XFERINFOFUNCTION).unwrap();
    let mut arguments = vec![easy.lock().handle().unwrap().to_value()];
    arguments.extend(numbers.map(Value::Float));
    php::call(&callback, &arguments).unwrap()
}

#[test]
fn test_validates_progress() {
    let message = "progress client option must be callable";
    assert_invalid(URL, &strings(&[("progress", "foo")]), &[message]);
}

#[test]
fn test_uses_xfer_info_function_for_progress_when_available() {
    let factory = factory(3);
    let options = progress(callable(|_| Ok(Value::Null)));
    let easy = factory.create(&get(URL), &options).unwrap();
    assert!(curl(CURLOPT_XFERINFOFUNCTION).is_some());
    assert_eq!(curl(CURLOPT_PROGRESSFUNCTION), None);
    factory.release(&easy).unwrap();
}

#[test]
fn test_progress_return_value_controls_curl_abort() {
    let factory = factory(3);
    let called = Calls::new();
    let callback = called.closure(|arguments| {
        let downloaded = as_int(&arguments[1]).unwrap();
        Ok(Value::Bool(downloaded > 0))
    });
    let easy = factory.create(&get(URL), &progress(callback)).unwrap();
    let assert_call = |numbers, result, is_aborted, arguments: [i64; 4]| {
        assert_eq!(call_progress(&easy, numbers), Value::Int(result));
        let easy = easy.lock();
        assert_eq!(easy.progress_aborted, is_aborted);
        assert_eq!(easy.failures.progress, None);
        assert_eq!(called.all().last().unwrap(), &arguments.map(Value::Int));
    };
    assert_call([10.0, 0.0, 2.0, 0.0], 0, false, [10, 0, 2, 0]);
    assert_call([10.0, 1.0, 2.0, 0.0], 1, true, [10, 1, 2, 0]);
    factory.release(&easy).unwrap();
}

#[test]
fn test_progress_overflow_value_aborts_curl_transfer() {
    let factory = factory(3);
    let called = Calls::new();
    let options = progress(called.returning(Value::Null));
    let easy = factory.create(&get(URL), &options).unwrap();
    let result = call_progress(&easy, [f64::INFINITY, 0.0, 0.0, 0.0]);
    assert_eq!(result, Value::Int(1));
    assert_eq!(called.count(), 0);
    let failure = {
        let easy = easy.lock();
        assert!(!easy.progress_aborted);
        easy.failures.progress.clone().unwrap()
    };
    assert_eq!(failure.debug_type(), "OverflowException");
    factory.release(&easy).unwrap();
}

/// The transfer ends with `CURLE_ABORTED_BY_CALLBACK` and is rejected.
#[track_caller]
fn reject_aborted(factory: &super::CurlFactory, easy: &EasyRef, message: &str) -> Value {
    easy.lock().errno = CURLE_ABORTED_BY_CALLBACK;
    expect_thrown(finish(&no_retry, easy, factory), REQUEST_EXCEPTION, message)
}

#[test]
fn test_progress_abort_rejects_with_request_exception() {
    let factory = factory(1);
    let options = progress(callable(|_| Ok(Value::Bool(true))));
    let easy = factory.create(&get(URL), &options).unwrap();
    assert_eq!(call_progress(&easy, [0.0; 4]), Value::Int(1));
    let thrown = reject_aborted(&factory, &easy, "");
    assert_eq!(thrown_message(&thrown), ABORTED);
}

/// The exception of the callback is the previous one of the rejection.
#[track_caller]
fn assert_progress_failure(thrown: &Value, previous: &Value) {
    assert_eq!(thrown_message(thrown), FAILED);
    let actual = transfer_exception(thrown).get_previous();
    assert!(same_object(previous, actual));
}

#[test]
fn test_progress_throwable_rejects_with_request_exception() {
    let factory = factory(1);
    let previous = throwable("Error", "boom");
    let thrown = previous.clone();
    let options = progress(callable(move |_| Err(thrown.clone())));
    let easy = factory.create(&get(URL), &options).unwrap();
    assert_eq!(call_progress(&easy, [0.0; 4]), Value::Int(1));
    assert_progress_failure(&reject_aborted(&factory, &easy, ""), &previous);
}

#[test]
fn test_progress_exception_wins_over_abort_marker() {
    let factory = factory(1);
    let previous = throwable("RuntimeException", "boom");
    let easy = factory.create(&get(URL), &PhpArray::new()).unwrap();
    {
        let mut easy = easy.lock();
        easy.progress_aborted = true;
        easy.failures.progress = Some(previous.clone());
    }
    assert_progress_failure(&reject_aborted(&factory, &easy, ""), &previous);
}

#[test]
fn test_aborted_by_callback_without_progress_marker_uses_generic_curl_error() {
    let factory = factory(1);
    let easy = factory.create(&get(URL), &PhpArray::new()).unwrap();
    let message = thrown_message(&reject_aborted(&factory, &easy, ""));
    let start = format!("cURL error {CURLE_ABORTED_BY_CALLBACK}:");
    assert!(message.starts_with(&start), "{message}");
}

/// Releasing a handle takes its callbacks away.
#[track_caller]
fn assert_release_clears(max_handles: usize) {
    let ok = callable(|_| Ok(Value::Int(CURL_PREREQFUNC_OK)));
    let mut options = raw(CURLOPT_PREREQFUNCTION, ok);
    options.insert("progress", callable(|_| Ok(Value::Null)));
    let factory = factory(max_handles);
    let easy = factory.create(&get(URL), &options).unwrap();
    factory.release(&easy).unwrap();
    assert_eq!(curl(CURLOPT_XFERINFOFUNCTION), None);
    assert_eq!(curl(CURLOPT_PREREQFUNCTION), None);
    assert_eq!(factory.idle_handles(), max_handles);
}

#[test]
fn test_release_clears_xfer_info_callback_before_discarding_handle() {
    assert_release_clears(0);
}

#[test]
fn test_release_clears_xfer_info_callback_before_reusing_handle() {
    assert_release_clears(1);
}
