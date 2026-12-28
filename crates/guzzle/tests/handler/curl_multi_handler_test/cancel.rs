//! Cancelling transfers, also from the callbacks of libcurl.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlMultiHandlerTest.php

use guzzle_promises::PromiseRef;
use php2rs_compatibility_tools::curl::constants::{
    CURLOPT_PREREQFUNCTION, CURLOPT_PROGRESSFUNCTION, CURLOPT_READFUNCTION,
    CURLOPT_XFERINFOFUNCTION,
};
use php2rs_compatibility_tools::value::Value;

use super::{
    Slot, URL, are_set, assert_ok, call, default_handler, is_fulfilled, is_rejected,
    large_response, large_server, limited, on_download, selecting, send, send_plain, server,
    tick_until, tick_until_settled, url, with_callbacks,
};
use crate::server::Server;
use crate::support::{new_request, response};

#[test]
fn test_can_cancel() {
    let server = server(10);
    let handler = default_handler();
    for _ in 0..10 {
        let promise = send_plain(&handler, &url(&server));
        promise.cancel().unwrap();
        assert!(is_rejected(&promise));
    }
}

/// PHP 8.4 has no `CURLOPT_SEEKFUNCTION`.
#[test]
fn test_cancel_clears_callbacks() {
    let handler = default_handler();
    let body = "x".repeat(1_000_000);
    let headers = [("Content-Length", "1000000")];
    let request = new_request("PUT", URL, &headers, Some(body.as_str().into()));
    let promise = handler.invoke(&request, &with_callbacks()).unwrap();
    let callbacks = [
        CURLOPT_XFERINFOFUNCTION,
        CURLOPT_READFUNCTION,
        CURLOPT_PREREQFUNCTION,
    ];
    assert_eq!(are_set(callbacks), [true; 3]);

    promise.cancel().unwrap();
    assert!(is_rejected(&promise));
    assert_eq!(are_set(callbacks), [false; 3]);
    assert_eq!(are_set([CURLOPT_PROGRESSFUNCTION]), [false]);
}

#[test]
fn test_can_cancel_from_progress_callback() {
    let server = large_server(1, 0);
    let handler = selecting(0);
    let (promise, cancelled) = (Slot::<PromiseRef>::new(), Slot::new());
    let progress = {
        let (promise, cancelled) = (promise.clone(), cancelled.clone());
        call(move || {
            if cancelled.set_once(()) {
                promise.get().cancel().unwrap();
            }
        })
    };
    promise.set(send(
        &handler,
        &url(&server),
        &limited("progress", progress),
    ));
    tick_until_settled(&handler, &promise.get());
    assert!(cancelled.is_set());
    assert!(is_rejected(&promise.get()));
    handler.close().unwrap();
}

#[test]
fn test_can_cancel_from_progress_callback_after_nested_tick() {
    // The cancelled request may not reach the server, so the next one can get
    // either response
    let server = Server::start();
    server.enqueue(&[large_response(), response(200)]);
    let handler = selecting(0);
    let (promise, cancelled) = (Slot::<PromiseRef>::new(), Slot::new());
    let progress = {
        let (handler, promise) = (handler.clone(), promise.clone());
        let cancelled = cancelled.clone();
        call(move || {
            if cancelled.set_once(()) {
                // The nested tick leaves the guard of the outer call
                handler.tick().unwrap();
                promise.get().cancel().unwrap();
            }
        })
    };
    promise.set(send(
        &handler,
        &url(&server),
        &limited("progress", progress),
    ));
    tick_until_settled(&handler, &promise.get());
    assert!(cancelled.is_set());
    assert!(is_rejected(&promise.get()));

    // The handler stays usable
    assert_ok(&send_plain(&handler, &url(&server)));
    handler.close().unwrap();
}

#[test]
fn test_cannot_cancel_finished() {
    let server = server(1);
    let handler = default_handler();
    let promise = send_plain(&handler, &url(&server));
    promise.wait(true).unwrap();
    promise.cancel().unwrap();
    assert!(is_fulfilled(&promise));
}

#[test]
fn test_request_created_during_premature_removal_is_deferred() {
    let server = large_server(1, 1);
    let handler = selecting(0);
    let (started, canceling, nested) = (Slot::new(), Slot::new(), Slot::new());
    let options = {
        let (handler, url) = (handler.clone(), url(&server));
        let (started, canceling) = (started.clone(), canceling.clone());
        let nested = nested.clone();
        on_download(move || {
            started.set(());
            if canceling.is_set() && !nested.is_set() {
                let depth = handler.state().exec_depth;
                let promise = send_plain(&handler, &url);
                nested.set((depth, promise, handler.state().deferred_adds.len()));
            }
        })
    };
    let promise = send(&handler, &url(&server), &options);
    tick_until(&handler, || started.is_set());
    canceling.set(());
    promise.cancel().unwrap();

    let (depth, nested, deferred) = nested.get();
    assert_eq!(
        depth, 1,
        "the removal runs under the guard of libcurl's calls"
    );
    assert_eq!(deferred, 1, "the request waits for the removal");
    assert_ok(&nested);
    handler.close().unwrap();
}

#[test]
fn test_cancel_chained_from_premature_removal_is_drained() {
    let server = large_server(2, 0);
    let handler = selecting(0);
    let (first, second) = (Slot::<PromiseRef>::new(), Slot::<PromiseRef>::new());
    let (started, chained) = (Slot::new(), Slot::new());
    let options = {
        let (handler, first, second) = (handler.clone(), first.clone(), second.clone());
        let (started, chained) = (started.clone(), chained.clone());
        on_download(move || {
            if started.set_once(()) {
                first.get().cancel().unwrap();
                return;
            }
            let is_finishing = handler.state().is_finishing;
            if is_finishing && chained.set_once(()) {
                // The deferred cancels that are running do not have this one
                second.get().cancel().unwrap();
            }
        })
    };
    first.set(send(&handler, &url(&server), &options));
    let timeout = limited("timeout", Value::Int(5));
    second.set(send(&handler, &url(&server), &timeout));
    tick_until(&handler, || started.is_set());

    assert!(chained.is_set());
    assert_eq!(handler.state().deferred_cancels.len(), 0);
    assert!(is_rejected(&second.get()));
    handler.close().unwrap();
}
