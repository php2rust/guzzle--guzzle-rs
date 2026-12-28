//! `wait()`: it runs the handler for its own request only, and says why it
//! cannot.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlMultiHandlerTest.php

use std::mem;
use std::time::Instant;

use guzzle_promises::exception::Throws;
use guzzle_promises::promise::Promise;
use guzzle_promises::promise_interface::same_promise;
use guzzle_promises::task_queue::task;
use guzzle_promises::utils::queue;
use guzzle_promises::{PromiseInterface as _, PromiseRef, callback};
use php2rs_compatibility_tools::curl::constants::{CURLOPT_HEADERFUNCTION, CURLOPT_WRITEFUNCTION};
use php2rs_compatibility_tools::curl::{curl_init, curl_multi_add_handle, curl_setopt};
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Value};
use php2rs_guzzle_guzzle::handler::curl_multi_handler::{Entry, Token};
use php2rs_guzzle_guzzle::handler::easy_handle::{EasyHandle, EasyRef};
use php2rs_guzzle_guzzle::php::{as_response, callable, response_value, to_thrown};
use rstest::rstest;

use super::settle::with_failing_stats;
use super::{
    CANCELLATION, Handler, REQUEST_EXCEPTION, RESPONSE_EXCEPTION, Slot, URL, assert_closed,
    assert_no_requests, assert_ok, assert_prompt, call, default_handler, delay, drive_until_active,
    handler, is_fulfilled, is_pending, is_rejected, only_id, read_timeout_url, selecting, send,
    send_delayed, send_plain, server, tick_until, tick_until_settled, url,
};
use crate::support::{
    arr, expect_thrown, get, previous_class, response, response_with_body, same_object,
    same_request, same_response, status, throwable, thrown_message, transfer_exception,
};

fn synchronous() -> PhpArray {
    arr([("synchronous", Value::Bool(true))])
}

fn capped() -> Handler {
    handler(&arr([("max_host_connections", Value::Int(2))]))
}

#[rstest]
#[case::execute(true)]
#[case::wait(false)]
fn test_ready_transfer_runs_before_sleeping_for_delayed_sibling(#[case] executes: bool) {
    let server = server(2);
    let handler = selecting(5);
    let delayed = send_delayed(&handler, &url(&server), 5000);
    let ready = send_plain(&handler, &url(&server));
    let to_cancel = delayed.clone();
    ready.then(
        Some(callback(move |_| {
            to_cancel.cancel()?;
            Ok(Value::Null)
        })),
        None,
    );

    let start = Instant::now();
    if executes {
        handler.execute().unwrap();
    } else {
        delayed.wait(false).unwrap();
    }

    assert_prompt(start);
    assert!(is_fulfilled(&ready));
    assert!(is_rejected(&delayed));
    assert_eq!(server.received().len(), 1);
    handler.close().unwrap();
}

#[test]
fn test_running_server_push_is_driven_before_sleeping_for_delayed_request() {
    let server = server(0);
    server.enqueue(&[response_with_body(200, "pushed")]);
    let handler = selecting(5);
    let delayed = send_delayed(&handler, &url(&server), 5000);

    // Stands in for an accepted server push, which libcurl attaches itself.
    let pushed = curl_init(Some(&PhpString::from(url(&server)))).unwrap();
    let to_cancel = delayed.clone();
    let write = callable(move |arguments| {
        to_cancel.cancel()?;
        let length = arguments[1].to_php_string().unwrap().as_bytes().len();
        Ok(Value::Int(i64::try_from(length).unwrap()))
    });
    curl_setopt(&pushed, CURLOPT_WRITEFUNCTION, &write).unwrap();
    curl_multi_add_handle(&handler.multi_handle().unwrap(), &pushed).unwrap();
    handler.state().active = 1;

    let start = Instant::now();
    handler.execute().unwrap();
    assert!(is_rejected(&delayed));
    assert_prompt(start);
    handler.close().unwrap();
}

/// `P\Utils::queue()->add(...)`.
fn enqueue(f: impl Fn() -> Throws<()> + Send + Sync + 'static) {
    queue().add(task(f));
}

#[test]
fn test_synchronous_requests_do_not_wait_for_other_transfers() {
    let server = server(1);
    let handler = capped();
    let delayed = send_delayed(&handler, &url(&server), 2000);
    assert_ok(&send(&handler, &url(&server), &synchronous()));
    assert!(is_pending(&delayed));
    delayed.cancel().unwrap();
}

#[test]
fn test_asynchronous_waits_do_not_wait_for_other_transfers() {
    let server = server(1);
    let handler = default_handler();
    let delayed = send_delayed(&handler, &url(&server), 2000);
    assert_ok(&send_plain(&handler, &url(&server)));
    assert!(is_pending(&delayed));
    delayed.cancel().unwrap();
}

#[test]
fn test_sibling_transfer_completes_when_waited_after_targeted_wait() {
    let server = server(2);
    let handler = default_handler();
    let delayed = send_delayed(&handler, &url(&server), 1);
    let immediate = send_plain(&handler, &url(&server));
    assert_ok(&immediate);
    assert_ok(&delayed);
}

#[test]
fn test_synchronous_wait_does_not_follow_reused_handle_from_completion_callback() {
    let server = server(2);
    let handler = capped();
    let spawned = Slot::new();
    let mut options = synchronous();
    let on_trailers = {
        let (handler, spawned, url) = (handler.clone(), spawned.clone(), url(&server));
        call(move || spawned.set(send_delayed(&handler, &url, 2000)))
    };
    options.insert("on_trailers", on_trailers);
    assert_ok(&send(&handler, &url(&server), &options));
    assert!(is_pending(&spawned.get()));
    spawned.get().cancel().unwrap();
}

#[test]
fn test_synchronous_wait_does_not_block_on_sibling_after_target_completion() {
    let server = server(1);
    let handler = selecting(5);
    let sibling = send_plain(&handler, &read_timeout_url(&server));
    let target = send(&handler, &url(&server), &synchronous());
    // The target's message is there and only the sibling runs
    drive_until_active(&handler, 1);
    let start = Instant::now();
    assert_ok(&target);
    assert_prompt(start);
    assert!(is_pending(&sibling));
    sibling.cancel().unwrap();
    handler.close().unwrap();
}

#[test]
fn test_synchronous_wait_stops_after_target_cancellation_from_task_queue() {
    let server = server(0);
    let handler = selecting(5);
    let sibling = send_plain(&handler, &read_timeout_url(&server));
    let target = send(&handler, &url(&server), &synchronous());
    cancel_from_queue(&target);

    let start = Instant::now();
    expect_thrown(target.wait(true), CANCELLATION, "");
    assert_prompt(start);
    assert!(is_rejected(&target));
    assert_eq!(handler.state().active, 1);
    assert!(is_pending(&sibling));
    sibling.cancel().unwrap();
    handler.close().unwrap();
}

fn cancel_from_queue(promise: &PromiseRef) {
    let promise = promise.clone();
    enqueue(move || {
        promise.cancel().unwrap();
        Ok(())
    });
}

/// A task that throws a `RuntimeException`.
fn interrupt() -> Value {
    let failure = throwable("RuntimeException", "Interrupted.");
    let thrown = failure.clone();
    enqueue(move || Err(thrown.clone()));
    failure
}

#[test]
fn test_synchronous_wait_interrupted_by_throwable_cancels_the_transfer() {
    let server = server(0);
    let handler = default_handler();
    let target = send_plain(&handler, &read_timeout_url(&server));
    drive_until_active(&handler, 1);
    let failure = interrupt();
    let thrown = target.wait(true).unwrap_err();
    assert!(same_object(&failure, Some(&thrown)));
    assert!(is_rejected(&target));
    assert_eq!(handler.state().handles.len(), 0);
    handler.close().unwrap();
}

#[test]
fn test_synchronous_wait_interrupted_by_throwable_never_sends_a_delayed_request() {
    let server = server(1);
    let handler = default_handler();
    let target = send_delayed(&handler, &url(&server), 100);
    interrupt();
    expect_thrown(target.wait(true), "RuntimeException", "Interrupted.");
    handler.execute().unwrap();
    assert_eq!(server.received().len(), 0);
    handler.close().unwrap();
}

/// PHP 8.6 aborts the transfers whose callbacks it skipped; this is 8.4.
#[test]
fn test_throwable_leaving_multi_exec_fails_transfers_in_flight() {
    let server = server(1);
    let handler = default_handler();
    let drained = Slot::new();
    let progress = {
        let (handler, drained) = (handler.clone(), drained.clone());
        call(move || {
            let is_finishing = handler.state().is_finishing;
            if is_finishing {
                // The last update, before the wait has rejected its promise
                drained.set(());
                handler.tick().unwrap();
            }
        })
    };
    let sibling = send(
        &handler,
        &read_timeout_url(&server),
        &arr([("progress", progress)]),
    );
    let delayed = send_delayed(&handler, &url(&server), 10_000);
    let failure = throwable("Error", "callback failed");
    drive_until_active(&handler, 1);

    let target = send_plain(&handler, &url(&server));
    let easy = {
        let state = handler.state();
        state.handles.values().last().unwrap().easy.clone()
    };
    let handle = easy.lock().handle().unwrap().clone();
    let thrown = failure.clone();
    let callback_option = callable(move |_| Err(thrown.clone()));
    curl_setopt(&handle, CURLOPT_HEADERFUNCTION, &callback_option).unwrap();
    let reason = target.otherwise(callback(Ok)).wait(true).unwrap();

    assert_eq!(to_thrown(&reason), to_thrown(&failure));
    assert!(is_rejected(&sibling));
    assert!(is_pending(&delayed));
    assert_eq!(handler.state().handles.len(), 1);
    drive_until_active(&handler, 0);

    let message = "A throwable interrupted the cURL multi handler before it finished the \
                   transfer; PHP skips cURL callbacks while a throwable is pending.";
    let thrown = expect_thrown(sibling.wait(true), REQUEST_EXCEPTION, message);
    assert_eq!(thrown_message(&thrown), message);
    assert_eq!(previous_class(&thrown).as_deref(), Some("Error"));
    assert!(drained.is_set());
    handler.close().unwrap();
}

#[test]
fn test_delayed_synchronous_wait_is_not_bound_to_sibling_select_timeout() {
    let server = server(1);
    let handler = selecting(5);
    let sibling = send_plain(&handler, &read_timeout_url(&server));
    drive_until_active(&handler, 1);
    let mut options = synchronous();
    options.insert("delay", Value::Int(100));
    let target = send(&handler, &url(&server), &options);
    let start = Instant::now();
    assert_ok(&target);
    assert_prompt(start);
    assert!(is_pending(&sibling));
    handler.close().unwrap();
}

#[test]
fn test_delayed_request_attaches_before_sibling_select_timeout_when_ticking() {
    let server = server(1);
    let handler = selecting(5);
    let sibling = send_plain(&handler, &read_timeout_url(&server));
    drive_until_active(&handler, 1);
    let delayed = send_delayed(&handler, &url(&server), 100);
    let start = Instant::now();
    tick_until(&handler, || handler.state().delays.is_empty());
    assert_prompt(start);
    assert_ok(&delayed);
    assert!(is_pending(&sibling));
    handler.close().unwrap();
}

#[test]
fn test_delayed_request_attaches_before_sibling_select_timeout_when_executing() {
    let server = server(1);
    let handler = selecting(5);
    let sibling = send_plain(&handler, &read_timeout_url(&server));
    drive_until_active(&handler, 1);
    let delayed = send_delayed(&handler, &url(&server), 100);
    cancel_after(&delayed, &sibling);
    let start = Instant::now();
    handler.execute().unwrap();
    assert!(is_fulfilled(&delayed));
    assert_prompt(start);
    handler.close().unwrap();
}

/// `$promise->then(static function () use ($other) { $other->cancel(); })`.
fn cancel_after(promise: &PromiseRef, other: &PromiseRef) {
    let other = other.clone();
    let cancel = callback(move |_| {
        other.cancel().unwrap();
        Ok(Value::Null)
    });
    drop(promise.then(Some(cancel), None));
}

/// Makes the request look like a later one with the same handle.
fn replace(entry: &mut Entry) {
    entry.token = Token::new();
    entry.deferred = Promise::pending();
}

/// A delayed request of a handler, and the number of its handle.
#[track_caller]
fn delayed_request(handler: &Handler) -> (PromiseRef, i64) {
    let promise = send_delayed(handler, URL, 2000);
    (promise, only_id(handler))
}

/// `setMultiProperty('handles', [])` and the same for `delays`.
fn forget_requests(handler: &Handler) {
    let forgotten = {
        let mut state = handler.state();
        state.delays.clear();
        mem::take(&mut state.handles)
    };
    drop(forgotten);
}

fn removed(id: i64) -> String {
    format!(
        "Waiting on cURL multi handler transfer {id} cannot make progress (its entry was removed \
         without settling)."
    )
}

#[test]
fn test_stale_promise_cancellation_does_not_cancel_replacement_request() {
    let handler = selecting(2);
    let (promise, id) = delayed_request(&handler);
    replace(&mut handler.state().handles[0]);
    promise.cancel().unwrap();
    assert!(is_rejected(&promise));
    assert!(handler.state().handles.contains_key(&id));
    handler.close().unwrap();
}

#[test]
fn test_synchronous_wait_on_untracked_transfer_rejects_with_attributable_failure() {
    let handler = selecting(2);
    let request = get(URL);
    let promise = handler.invoke(&request, &delay(2000)).unwrap();
    let id = only_id(&handler);
    forget_requests(&handler);
    let thrown = expect_thrown(promise.wait(true), REQUEST_EXCEPTION, "");
    assert_eq!(thrown_message(&thrown), removed(id));
    let thrown = transfer_exception(&thrown);
    assert!(same_request(&request, thrown.get_request()));
    assert!(thrown.get_response().is_none());
    handler.close().unwrap();
}

#[test]
fn test_synchronous_wait_on_replaced_transfer_rejects_with_attributable_failure() {
    let handler = selecting(2);
    let (promise, id) = delayed_request(&handler);
    replace(&mut handler.state().handles[0]);
    let thrown = expect_thrown(promise.wait(true), REQUEST_EXCEPTION, "");
    let expected = format!(
        "Waiting on cURL multi handler transfer {id} cannot make progress (its native cURL \
         handle ID was reused by another request)."
    );
    assert_eq!(thrown_message(&thrown), expected);
    // The other request is left alone
    let deferred = handler.state().handles[&id].deferred.clone();
    assert!(is_pending(&deferred));
    handler.close().unwrap();
}

#[test]
fn test_synchronous_wait_on_untracked_transfer_reports_the_response_when_one_arrived() {
    let server = server(1);
    let handler = selecting(2);
    let id = Slot::new();
    let on_headers = {
        let (handler, id) = (handler.clone(), id.clone());
        call(move || {
            id.set(only_id(&handler));
            forget_requests(&handler);
        })
    };
    let request = get(&url(&server));
    let promise = handler
        .invoke(&request, &arr([("on_headers", on_headers)]))
        .unwrap();
    let thrown = expect_thrown(promise.wait(true), RESPONSE_EXCEPTION, "");
    assert_eq!(thrown_message(&thrown), removed(id.get()));
    let thrown = transfer_exception(&thrown);
    assert!(same_request(&request, thrown.get_request()));
    let response = response_value(thrown.get_response().unwrap().clone());
    assert_eq!(status(&response), 200);
    handler.close().unwrap();
}

#[test]
fn test_synchronous_wait_reports_why_it_stopped_rather_than_later_queued_activity() {
    let handler = selecting(2);
    let (promise, id) = delayed_request(&handler);
    let entry = handler.state().handles[&id].clone();
    forget_requests(&handler);
    let replaced = handler.clone();
    enqueue(move || {
        let mut entry = entry.clone();
        replace(&mut entry);
        replaced.state().handles.insert(id, entry);
        Ok(())
    });
    let thrown = expect_thrown(promise.wait(true), REQUEST_EXCEPTION, "");
    assert_eq!(thrown_message(&thrown), removed(id));
    handler.close().unwrap();
}

/// Takes the request with this promise out of the handler: its number.
#[track_caller]
fn forget(handler: &Handler, promise: &PromiseRef) -> i64 {
    let (id, entry) = {
        let mut state = handler.state();
        let same = |entry: &Entry| same_promise(&entry.deferred, promise);
        let index = state.handles.values().position(same).unwrap();
        state.delays.clear();
        state.handles.shift_remove_index(index).unwrap()
    };
    drop(entry);
    id
}

#[test]
fn test_nested_synchronous_wait_on_untracked_transfer_rejects_with_attributable_failure() {
    let server = server(1);
    let handler = selecting(2);
    let request = get(&url(&server));
    let delayed = handler.invoke(&request, &delay(2000)).unwrap();
    let failure = Slot::new();
    let on_headers = {
        let (handler, failure) = (handler.clone(), failure.clone());
        call(move || {
            // libcurl is running, so the wait finds nothing to fail
            let id = forget(&handler, &delayed);
            failure.set((id, delayed.wait(true)));
        })
    };
    assert_ok(&send(
        &handler,
        &url(&server),
        &arr([("on_headers", on_headers)]),
    ));
    let (id, result) = failure.get();
    let thrown = expect_thrown(result, REQUEST_EXCEPTION, "");
    assert_eq!(thrown_message(&thrown), removed(id));
    assert!(same_request(
        &request,
        transfer_exception(&thrown).get_request()
    ));
    handler.close().unwrap();
}

#[test]
fn test_nested_synchronous_wait_does_not_report_a_transfer_the_queue_still_settles() {
    let server = server(1);
    let handler = selecting(2);
    let delayed = send_delayed(&handler, &url(&server), 2000);
    let settled = Slot::new();
    let on_headers = {
        let (handler, settled) = (handler.clone(), settled.clone());
        call(move || {
            forget(&handler, &delayed);
            let promise = delayed.clone();
            enqueue(move || promise.resolve(response_value(response(204))));
            settled.set(delayed.wait(true).unwrap());
        })
    };
    assert_ok(&send(
        &handler,
        &url(&server),
        &arr([("on_headers", on_headers)]),
    ));
    assert_eq!(status(&settled.get()), 204);
    handler.close().unwrap();
}

#[test]
fn test_synchronous_wait_interrupted_by_close_keeps_the_handler_closed_rejection() {
    let server = server(1);
    let handler = selecting(0);
    let timeout = ("timeout", Value::Int(10));
    let slow = read_timeout_url(&server);
    let promise = send(&handler, &slow, &arr([timeout.clone()]));
    let on_stats = {
        let handler = handler.clone();
        call(move || handler.close().unwrap())
    };
    send(
        &handler,
        &url(&server),
        &arr([timeout, ("on_stats", on_stats)]),
    );
    drop(promise.wait(true));
    assert_closed(&promise, &slow);
}

#[test]
fn test_synchronous_wait_stops_after_cancellation_from_sibling_completion() {
    let server = server(1);
    let handler = selecting(5);
    let target = send(&handler, &read_timeout_url(&server), &synchronous());
    let sibling = send_plain(&handler, &url(&server));
    cancel_after(&sibling, &target);
    drive_until_active(&handler, 1);
    let start = Instant::now();
    expect_thrown(target.wait(true), CANCELLATION, "");
    assert_prompt(start);
    assert!(is_fulfilled(&sibling));
    handler.close().unwrap();
}

#[test]
fn test_completion_callback_cancellation_of_original_does_not_double_settle() {
    let server = server(2);
    let handler = selecting(5);
    let (original, spawned) = (Slot::<PromiseRef>::new(), Slot::new());
    let on_trailers = {
        let (handler, original, spawned) = (handler.clone(), original.clone(), spawned.clone());
        let url = url(&server);
        call(move || {
            spawned.set(send_delayed(&handler, &url, 2000));
            original.get().cancel().unwrap();
        })
    };
    original.set(send(
        &handler,
        &url(&server),
        &arr([("on_trailers", on_trailers)]),
    ));
    tick_until_settled(&handler, &original.get());
    assert!(is_rejected(&original.get()));
    assert!(is_pending(&spawned.get()));
    spawned.get().cancel().unwrap();
    handler.close().unwrap();
}

#[test]
fn test_delayed_synchronous_wait_runs_queued_cancellation_before_sleeping() {
    let handler = selecting(5);
    let mut options = synchronous();
    options.insert("delay", Value::Int(5000));
    let target = send(&handler, URL, &options);
    cancel_from_queue(&target);
    let start = Instant::now();
    expect_thrown(target.wait(true), CANCELLATION, "");
    assert_prompt(start);
    handler.close().unwrap();
}

#[test]
fn test_execute_runs_queued_cancellation_before_sleeping_for_delays() {
    let handler = selecting(5);
    let delayed = send_delayed(&handler, URL, 5000);
    cancel_from_queue(&delayed);
    let start = Instant::now();
    handler.execute().unwrap();
    assert!(is_rejected(&delayed));
    assert_prompt(start);
    handler.close().unwrap();
}

#[test]
fn test_wait_treats_a_deferred_resolved_with_a_pending_retry_promise_as_progress() {
    let handler = selecting(0);
    let promise = send_delayed(&handler, URL, 3_600_000);
    let entry = handler.state().handles[0].clone();
    let answer = response(200);
    let retry = {
        let answer = answer.clone();
        let wait = move |retry: &Promise| retry.resolve(response_value(answer.clone()));
        Promise::with_self(Some(wait), None::<fn(&Promise) -> Throws<()>>)
    };
    // As after a retry with a rewound body
    entry.easy.lock().deferred_settled = true;
    entry.deferred.resolve(retry.to_value()).unwrap();
    let settled = promise.wait(true).unwrap();
    assert!(same_response(&answer, as_response(&settled)));
}

#[test]
fn test_re_registering_a_tracked_handle_id_settles_the_displaced_transfer() {
    let handler = selecting(2);
    let request = get(URL);
    let promise = handler.invoke(&request, &delay(2000)).unwrap();
    let id = only_id(&handler);
    let tracked = handler.state().handles[0].easy.clone();

    let mut replacement = EasyHandle::new(get(URL));
    replacement.handle = tracked.lock().handle.clone();
    replacement.options = delay(2000);
    let token = Token::new();
    let added = handler.add_request(Entry {
        easy: EasyRef::new(replacement),
        deferred: Promise::pending(),
        token,
        attached: false,
    });
    added.unwrap();

    let thrown = expect_thrown(promise.wait(true), REQUEST_EXCEPTION, "");
    let expected = format!(
        "cURL multi handler transfer {id} was displaced by another request that reused its \
         native cURL handle ID."
    );
    assert_eq!(thrown_message(&thrown), expected);
    assert!(same_request(
        &request,
        transfer_exception(&thrown).get_request()
    ));
    assert_eq!(handler.state().handles[&id].token, token);
}

#[test]
fn test_nested_synchronous_wait_fails_promptly() {
    let server = server(1);
    let handler = default_handler();
    let failure = Slot::new();
    let on_headers = {
        let (handler, failure, url) = (handler.clone(), failure.clone(), url(&server));
        call(move || failure.set(send_plain(&handler, &url).wait(true)))
    };
    assert_ok(&send(
        &handler,
        &url(&server),
        &arr([("on_headers", on_headers)]),
    ));
    expect_thrown(failure.get(), REQUEST_EXCEPTION, "inside a cURL callback");
    assert_no_requests(&handler);
    handler.close().unwrap();
}

#[test]
fn test_nested_wait_on_responded_transfer_rejects_with_response_exception() {
    let server = server(1);
    let handler = default_handler();
    let delayed = send_delayed(&handler, &url(&server), 3_600_000);
    let easy = handler.state().handles[0].easy.clone();
    easy.lock().response = Some(response(203));
    let failure = Slot::new();
    let mut options = synchronous();
    let on_headers = {
        let failure = failure.clone();
        call(move || failure.set(delayed.wait(true)))
    };
    options.insert("on_headers", on_headers);
    assert_ok(&send(&handler, &url(&server), &options));
    let thrown = expect_thrown(failure.get(), RESPONSE_EXCEPTION, "inside a cURL callback");
    let answer = transfer_exception(&thrown).get_response().unwrap().clone();
    assert_eq!(status(&response_value(answer)), 203);
    handler.close().unwrap();
}

#[test]
fn test_wait_false_rejects_promise_when_finish_throws() {
    let server = server(1);
    let handler = selecting(0);
    let (promise, previous) = with_failing_stats(&handler, &server);
    promise.wait(false).unwrap();
    assert!(is_rejected(&promise));
    let thrown = promise.wait(true).unwrap_err();
    assert!(same_object(&previous, Some(&thrown)));
    handler.close().unwrap();
}
