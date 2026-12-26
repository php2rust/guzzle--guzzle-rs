//! Upstream: guzzlehttp/guzzle tests/BodySummarizerTest.php

use std::sync::Arc;

use guzzle_psr7::Response;
use guzzle_psr7::fn_stream::{FnMethods, FnStream};
use guzzle_psr7::utils::{StreamSource, stream_for};
use php2rs_compatibility_tools::value::{PhpArray, Thrown};
use php2rs_guzzle_guzzle::body_summarizer::{BodySummarizer, BodySummarizerInterface};
use php2rs_guzzle_guzzle::php::to_thrown;
use psr_http_message::{Stream as PsrStream, Whence};

use crate::support::{expect_thrown, same_object, throwable};

fn abcdef() -> PsrStream {
    stream_for("abcdef".into(), &PhpArray::new()).unwrap()
}

fn response(body: PsrStream) -> Response {
    let body = Some(StreamSource::Stream(body));
    Response::new(200, &PhpArray::new(), body, b"1.1", None).unwrap()
}

/// `$summarizer->summarize($response)` of a body whose cursor is at 3,
/// which it must be at again after the call.
fn summarize_from_middle(summarizer: BodySummarizer) -> String {
    let body = abcdef();
    body.seek(3, Whence::Set).unwrap();
    let summary = summarizer
        .summarize(&response(Arc::clone(&body)))
        .unwrap()
        .unwrap();
    assert_eq!(body.tell().unwrap(), 3);
    summary.to_string()
}

#[test]
fn test_summarize_reads_from_start_and_restores_body_cursor() {
    assert_eq!(summarize_from_middle(BodySummarizer::default()), "abcdef");
}

#[test]
fn test_summarize_with_custom_truncation_restores_body_cursor() {
    assert_eq!(
        summarize_from_middle(BodySummarizer::new(Some(3))),
        "abc (truncated...)"
    );
}

#[test]
fn test_summarize_returns_null_when_body_summary_fails() {
    let methods = FnMethods::new().tell(|| Err(Thrown::new("Exception", "tell failed", 0)));
    let response = response(FnStream::decorate(&abcdef(), methods));
    let summary = BodySummarizer::default().summarize(&response).unwrap();
    assert!(summary.is_none());
}

#[test]
fn test_summarize_propagates_body_summary_error() {
    let previous = throwable("Error", "tell bug");
    let thrown = to_thrown(&previous);
    let methods = FnMethods::new().tell(move || Err(thrown.clone()));
    let response = response(FnStream::decorate(&abcdef(), methods));
    let result = BodySummarizer::default().summarize(&response);
    let thrown = expect_thrown(result, "Error", "");
    assert!(same_object(&previous, Some(&thrown)));
}
