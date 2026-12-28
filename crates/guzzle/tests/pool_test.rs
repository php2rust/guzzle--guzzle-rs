//! Upstream: guzzlehttp/guzzle tests/PoolTest.php

use std::iter;
use std::sync::Arc;

use guzzle_promises::{Promise, PromiseInterface, PromisorInterface, State, Throws, as_promise};
use guzzle_psr7::{Request, Response};
use php2rs_compatibility_tools::value::iteration::Generator;
use php2rs_compatibility_tools::value::object::ArrayIterator;
use php2rs_compatibility_tools::value::{Key, PhpArray, Value};
use php2rs_guzzle_guzzle::exception::{
    CLIENT_EXCEPTION, INVALID_ARGUMENT_EXCEPTION, REQUEST_EXCEPTION, RESPONSE_EXCEPTION,
    instance_of,
};
use php2rs_guzzle_guzzle::handler::CurlMultiHandler;
use php2rs_guzzle_guzzle::php::{self, as_request, as_response, as_uri, callable, response_value};
use php2rs_guzzle_guzzle::{Client, HandlerStack, Pool};
use psr_http_message::RequestInterface;
use rstest::rstest;

use crate::server::Server;
use crate::support::{
    Calls, arr, expect_thrown, header_line, list, mock, req, res, res_with, same_object,
    server_url, status, strings, throwable, thrown_message, uri_of,
};

fn client_with(handler: Value) -> Client {
    Client::new(arr([("handler", handler)])).unwrap()
}

/// `new Client(['handler' => new MockHandler($queue)])`.
fn mock_client(queue: &[Value]) -> Client {
    client_with(Value::Object(mock(queue)))
}

/// `new Client(['handler' => HandlerStack::create(new MockHandler($queue))])`.
fn stack_client(queue: &[Value]) -> Client {
    let stack = HandlerStack::create(Some(Value::Object(mock(queue)))).unwrap();
    client_with(Value::Object(stack))
}

/// `['options' => $options]`.
fn with_options<const N: usize>(options: [(&str, Value); N]) -> PhpArray {
    arr([("options", Value::Array(arr(options)))])
}

fn requests<const N: usize>(requests: [(&str, Value); N]) -> Value {
    Value::Array(arr(requests))
}

fn request_list<const N: usize>(uris: [&str; N]) -> Value {
    Value::Array(PhpArray::list(uris.map(req)))
}

/// `(new Pool($client, $requests, $config))->promise()->wait()`.
#[track_caller]
fn run(client: &Client, requests: &Value, config: &PhpArray) {
    Pool::new(client, requests, config)
        .unwrap()
        .promise()
        .wait(true)
        .unwrap();
}

/// A promise that its wait function resolves with `new Response()`.
fn waitable() -> Value {
    Promise::with_self(
        Some(|promise: &Promise| promise.resolve(res(200))),
        None::<fn(&Promise) -> Throws<()>>,
    )
    .to_value()
}

/// A callback that returns nothing.
fn recorder(calls: &Calls) -> Value {
    calls.returning(Value::Null)
}

/// The last argument of every call.
fn keys(calls: &Calls) -> Vec<Value> {
    calls
        .all()
        .iter()
        .map(|arguments| arguments.last().cloned().unwrap())
        .collect()
}

#[test]
fn test_validates_each_element() {
    let client = mock_client(&[]);
    let requests = Value::new_object(ArrayIterator::new(PhpArray::list([Value::from("foo")])));
    let pool = Pool::new(&client, &requests, &PhpArray::new()).unwrap();
    expect_thrown(pool.promise().wait(true), "InvalidArgumentException", "");
}

#[test]
fn test_sends_and_realizes_future() {
    let client = mock_client(&[res(200)]);
    run(
        &client,
        &request_list(["http://example.com"]),
        &PhpArray::new(),
    );
}

#[test]
fn test_executes_pending_when_waiting() {
    let client = mock_client(&[waitable(), waitable(), waitable()]);
    run(
        &client,
        &request_list(["http://example.com"; 3]),
        &arr([("pool_size", Value::Int(2))]),
    );
}

#[test]
fn test_uses_request_options() {
    let calls = Calls::new();
    let client = mock_client(&[calls.returning(res(200))]);
    let headers = Value::Array(strings(&[("x-foo", "bar")]));
    run(
        &client,
        &request_list(["http://example.com"]),
        &with_options([("headers", headers)]),
    );
    assert_eq!(calls.count(), 1);
    assert_eq!(header_line(&calls.argument(0, 0), "x-foo"), "bar");
}

#[test]
fn test_on_headers_option_receives_current_pool_request() {
    let client = mock_client(&[
        res_with(200, &[("X-Request", "one")], ""),
        res_with(200, &[("X-Request", "two")], ""),
    ]);
    let calls = Calls::new();
    let mut config = with_options([("on_headers", recorder(&calls))]);
    config.insert("concurrency", Value::Int(1));
    run(
        &client,
        &request_list(["http://example.com/one", "http://example.com/two"]),
        &config,
    );
    let seen: Vec<_> = calls
        .all()
        .iter()
        .map(|a| (uri_of(&a[1]), header_line(&a[0], "X-Request")))
        .collect();
    assert_eq!(
        seen,
        [
            ("http://example.com/one".to_owned(), "one".to_owned()),
            ("http://example.com/two".to_owned(), "two".to_owned()),
        ]
    );
}

#[test]
fn test_on_headers_option_receives_string_pool_key() {
    let client = mock_client(&[
        res_with(200, &[("X-Num", "1")], ""),
        res_with(200, &[("X-Num", "2")], ""),
    ]);
    let calls = Calls::new();
    let mut config = with_options([("on_headers", recorder(&calls))]);
    config.insert("concurrency", Value::Int(1));
    let requests = requests([
        ("key_one", req("http://example.com/one")),
        ("key_two", req("http://example.com/two")),
    ]);
    run(&client, &requests, &config);
    let seen: Vec<_> = calls
        .all()
        .iter()
        .map(|a| (a[2].clone(), header_line(&a[0], "X-Num")))
        .collect();
    assert_eq!(
        seen,
        [
            (Value::from("key_one"), "1".to_owned()),
            (Value::from("key_two"), "2".to_owned()),
        ]
    );
}

#[test]
fn test_on_headers_option_receives_integer_pool_key() {
    let client = mock_client(&[res(200), res(200)]);
    let calls = Calls::new();
    let mut config = with_options([("on_headers", recorder(&calls))]);
    config.insert("concurrency", Value::Int(1));
    run(
        &client,
        &request_list(["http://example.com/one", "http://example.com/two"]),
        &config,
    );
    assert_eq!(keys(&calls), [Value::Int(0), Value::Int(1)]);
}

#[test]
fn test_on_headers_option_keeps_pool_key_for_concurrent_pending_requests() {
    let (first, second) = (Promise::pending(), Promise::pending());
    let client = mock_client(&[first.to_value(), second.to_value()]);
    let calls = Calls::new();
    let mut config = with_options([("on_headers", recorder(&calls))]);
    config.insert("concurrency", Value::Int(2));
    let requests = requests([
        ("first", req("http://example.com/first")),
        ("second", req("http://example.com/second")),
    ]);
    let promise = Pool::new(&client, &requests, &config).unwrap().promise();

    first
        .resolve(res_with(200, &[("X-Request", "first")], ""))
        .unwrap();
    second
        .resolve(res_with(200, &[("X-Request", "second")], ""))
        .unwrap();
    promise.wait(true).unwrap();

    let seen: Vec<_> = calls
        .all()
        .iter()
        .map(|a| (a[2].clone(), header_line(&a[0], "X-Request")))
        .collect();
    assert_eq!(
        seen,
        [
            (Value::from("first"), "first".to_owned()),
            (Value::from("second"), "second".to_owned()),
        ]
    );
}

/// A handler that calls an option with `arguments` and the response and
/// request, and returns the response.
fn calling_handler(option: &'static str, arguments: Vec<Value>, then: Vec<usize>) -> Value {
    callable(move |handler_arguments| {
        let [request, Value::Array(options)] = handler_arguments else {
            panic!("no request and options");
        };
        let response = res(200);
        if let Some(callback) = options.get(&Key::from(option)) {
            let objects = [response.clone(), request.clone()];
            let mut arguments = arguments.clone();
            arguments.extend(then.iter().map(|&index| objects[index].clone()));
            php::call(callback, &arguments)?;
        }
        Ok(response)
    })
}

#[test]
fn test_on_headers_option_receives_pool_key_with_custom_handler() {
    let client = client_with(calling_handler("on_headers", Vec::new(), vec![0, 1]));
    let calls = Calls::new();
    run(
        &client,
        &requests([("my_key", req("http://example.com"))]),
        &with_options([("on_headers", recorder(&calls))]),
    );
    assert_eq!(keys(&calls), [Value::from("my_key")]);
}

#[test]
fn test_on_headers_option_receives_pool_key_across_redirects() {
    let client = stack_client(&[
        res_with(301, &[("Location", "http://example.com/next")], ""),
        res(200),
    ]);
    let calls = Calls::new();
    run(
        &client,
        &requests([("redirect_key", req("http://example.com"))]),
        &with_options([("on_headers", recorder(&calls))]),
    );
    // on_headers fires once per handler dispatch: the 301 and the final 200.
    assert_eq!(
        keys(&calls),
        [Value::from("redirect_key"), Value::from("redirect_key")]
    );
}

#[test]
fn test_on_trailers_option_receives_pool_key() {
    let trailers = Value::Array(arr([("x-checksum", list(&["abc"]))]));
    let client = client_with(calling_handler(
        "on_trailers",
        vec![trailers.clone()],
        vec![0, 1],
    ));
    let calls = Calls::new();
    run(
        &client,
        &requests([("trailer_key", req("http://example.com"))]),
        &with_options([("on_trailers", recorder(&calls))]),
    );
    assert_eq!(calls.count(), 1);
    assert_eq!(calls.argument(0, 0), trailers);
    assert_eq!(keys(&calls), [Value::from("trailer_key")]);
}

#[test]
fn test_on_stats_option_receives_pool_key() {
    let client = mock_client(&[res(200)]);
    let calls = Calls::new();
    run(
        &client,
        &requests([("stats_key", req("http://example.com"))]),
        &with_options([("on_stats", recorder(&calls))]),
    );
    assert_eq!(calls.argument(0, 1), Value::from("stats_key"));
    assert_eq!(keys(&calls), [Value::from("stats_key")]);
}

#[test]
fn test_progress_option_receives_pool_key_and_forwards_return() {
    let numbers = [100, 50, 20, 10].map(Value::Int);
    let returned = Calls::new();
    let client = {
        let (numbers, returned) = (numbers.clone(), returned.clone());
        client_with(callable(move |arguments| {
            let Some(Value::Array(options)) = arguments.get(1) else {
                panic!("no options");
            };
            if let Some(progress) = options.get(&Key::from("progress")) {
                returned.record(&[php::call(progress, &numbers)?]);
            }
            Ok(res(200))
        }))
    };
    let calls = Calls::new();
    run(
        &client,
        &requests([("progress_key", req("http://example.com"))]),
        &with_options([("progress", calls.returning(Value::Int(0)))]),
    );
    let mut expected = numbers.to_vec();
    expected.push(Value::from("progress_key"));
    assert_eq!(calls.all(), [expected]);
    assert_eq!(returned.all(), [[Value::Int(0)]]);
}

#[test]
fn test_on_redirect_option_receives_pool_key() {
    let client = stack_client(&[
        res_with(301, &[("Location", "http://example.com/next")], ""),
        res(200),
    ]);
    let calls = Calls::new();
    let redirects = Value::Array(arr([("on_redirect", recorder(&calls))]));
    run(
        &client,
        &requests([("redirect_key", req("http://example.com"))]),
        &with_options([("allow_redirects", redirects)]),
    );
    assert_eq!(calls.count(), 1);
    let next = calls.argument(0, 2);
    let next = as_uri(&next).unwrap().to_php_string().to_string();
    assert_eq!(next, "http://example.com/next");
    assert_eq!(keys(&calls), [Value::from("redirect_key")]);
}

#[test]
fn test_on_headers_option_receives_pool_key_for_callable_requests() {
    let client = mock_client(&[res(200)]);
    let calls = Calls::new();
    let lazy = {
        let client = client.clone();
        callable(move |arguments| {
            let request = req("http://example.com");
            let Some(Value::Array(options)) = arguments.first() else {
                panic!("no options");
            };
            let request: &Request = as_request(&request).unwrap();
            Ok(client.send_async(request, options.clone())?.to_value())
        })
    };
    run(
        &client,
        &requests([("lazy", lazy)]),
        &with_options([("on_headers", recorder(&calls))]),
    );
    assert_eq!(keys(&calls), [Value::from("lazy")]);
}

#[rstest]
#[case::on_headers(
    "on_headers",
    "Passing string to request option \"on_headers\" is invalid; expected callable."
)]
#[case::on_stats(
    "on_stats",
    "Passing string to request option \"on_stats\" is invalid; expected callable."
)]
#[case::on_trailers(
    "on_trailers",
    "Passing string to request option \"on_trailers\" is invalid; expected callable."
)]
#[case::progress(
    "progress",
    "Passing string to request option \"progress\" is invalid; expected callable."
)]
#[case::allow_redirects_on_redirect(
    "allow_redirects.on_redirect",
    "Passing string to request option \"allow_redirects.on_redirect\" is invalid; expected callable."
)]
fn test_non_callable_observer_options_still_rejected_when_pooled(
    #[case] option: &str,
    #[case] message: &str,
) {
    let value = Value::from("not-a-callable");
    let options = match option.split_once('.') {
        Some((parent, option)) => [(parent, Value::Array(arr([(option, value)])))],
        None => [(option, value)],
    };
    let client = mock_client(&[res(200)]);
    let pool = Pool::new(
        &client,
        &request_list(["http://example.com"]),
        &with_options(options),
    )
    .unwrap();
    expect_thrown(
        pool.promise().wait(true),
        INVALID_ARGUMENT_EXCEPTION,
        message,
    );
}

/// `testCanProvideCallablesThatReturn...()`: the callable gets the options
/// and sends the request with `send`.
fn assert_callable_sends(send: fn(&Client, PhpArray) -> Value) {
    let handled = Calls::new();
    let client = mock_client(&[handled.returning(res(200))]);
    let history = Calls::new();
    let function = {
        let client = client.clone();
        history.closure(move |arguments| {
            let Some(Value::Array(options)) = arguments.first() else {
                panic!("no options");
            };
            Ok(send(&client, options.clone()))
        })
    };
    let headers = Value::Array(strings(&[("x-foo", "bar")]));
    let options = arr([("headers", headers)]);
    run(
        &client,
        &Value::Array(PhpArray::list([function])),
        &arr([("options", Value::Array(options.clone()))]),
    );
    assert_eq!(history.all(), [[Value::Array(options)]]);
    assert_eq!(handled.count(), 1);
    assert_eq!(header_line(&handled.argument(0, 0), "x-foo"), "bar");
}

#[test]
fn test_can_provide_callables_that_return_responses() {
    assert_callable_sends(|client, options| {
        client
            .request(b"GET", &Value::from("http://example.com"), options)
            .unwrap()
    });
}

#[test]
fn test_can_provide_callables_that_return_response_promises() {
    assert_callable_sends(|client, options| {
        client
            .request_async(b"GET", &Value::from("http://example.com"), options)
            .unwrap()
            .to_value()
    });
}

/// The requests `ok` and `fail`.
fn ok_and_fail() -> Value {
    requests([
        ("ok", req("http://example.com/ok")),
        ("fail", req("http://example.com/fail")),
    ])
}

#[test]
fn test_constructor_callbacks_can_receive_aggregate_promise() {
    let reason = throwable("RuntimeException", "failed");
    let client = mock_client(&[res(200), reason]);
    let (fulfilled, rejected) = (Calls::new(), Calls::new());
    let config = arr([
        ("fulfilled", recorder(&fulfilled)),
        ("rejected", recorder(&rejected)),
    ]);
    Pool::new(&client, &ok_and_fail(), &config)
        .unwrap()
        .promise()
        .wait(false)
        .unwrap();

    assert_eq!(fulfilled.argument(0, 1), Value::from("ok"));
    assert_eq!(status(&fulfilled.argument(0, 0)), 200);
    assert!(as_promise(&fulfilled.argument(0, 2)).is_some());
    assert_eq!(rejected.argument(0, 1), Value::from("fail"));
    assert_eq!(thrown_message(&rejected.argument(0, 0)), "failed");
    assert!(as_promise(&rejected.argument(0, 2)).is_some());
}

#[test]
fn test_batch_callbacks_can_receive_result_and_index() {
    let reason = throwable("RuntimeException", "failed");
    let client = mock_client(&[res(200), reason.clone()]);
    let (fulfilled, rejected) = (Calls::new(), Calls::new());
    let options = arr([
        ("fulfilled", recorder(&fulfilled)),
        ("rejected", recorder(&rejected)),
    ]);
    let results = Pool::batch(&client, &ok_and_fail(), &options).unwrap();

    assert_eq!(fulfilled.argument(0, 1), Value::from("ok"));
    assert_eq!(status(&fulfilled.argument(0, 0)), 200);
    assert_eq!(rejected.argument(0, 1), Value::from("fail"));
    assert_eq!(thrown_message(&rejected.argument(0, 0)), "failed");
    let ok = results.get(&Key::from("ok")).unwrap();
    assert!(as_response(ok).is_some());
    assert!(same_object(&reason, results.get(&Key::from("fail"))));
}

/// Answers with the status that is the path of the request.
fn status_of_path() -> Value {
    callable(|arguments| {
        let request = as_request(&arguments[0]).unwrap();
        let path = request.get_uri().get_path().to_string();
        let status = path[1..].parse().unwrap();
        let response = Response::new(status, &PhpArray::new(), None, b"1.1", None);
        Ok(response_value(response.unwrap()))
    })
}

#[test]
fn test_batches_results() {
    let requests = request_list([
        "http://foo.com/200",
        "http://foo.com/201",
        "http://foo.com/202",
        "http://foo.com/404",
    ]);
    let function = status_of_path();
    let client = stack_client(&[
        function.clone(),
        function.clone(),
        function.clone(),
        function,
    ]);
    let results = Pool::batch(&client, &requests, &PhpArray::new()).unwrap();
    assert_eq!(results.len(), 4);
    let keys: Vec<_> = results.keys().map(Key::as_int).collect();
    assert_eq!(keys, [Some(0), Some(1), Some(2), Some(3)]);
    let result = |key: i64| results.get(&Key::from(key)).unwrap();
    assert_eq!(status(result(0)), 200);
    assert_eq!(status(result(1)), 201);
    assert_eq!(status(result(2)), 202);
    assert!(instance_of(result(3), CLIENT_EXCEPTION));
}

/// A callable that returns the promise.
fn returning(promise: &Arc<Promise>) -> Value {
    let promise = promise.to_value();
    callable(move |_| Ok(promise.clone()))
}

#[test]
fn test_batch_keeps_request_order_when_responses_arrive_in_reverse() {
    let response = res(200);
    let reason = throwable("RuntimeException", "failed");
    let second = Promise::pending();
    let first = {
        let (second, response, reason) = (Arc::clone(&second), response.clone(), reason.clone());
        Promise::with_self(
            Some(move |first: &Promise| {
                second.reject(reason.clone())?;
                first.resolve(response.clone())
            }),
            None::<fn(&Promise) -> Throws<()>>,
        )
    };

    let mut requests = PhpArray::new();
    requests.insert(7, returning(&first));
    requests.insert(3, returning(&second));
    let client = mock_client(&[]);
    let results = Pool::batch(&client, &Value::Array(requests), &PhpArray::new()).unwrap();

    let keys: Vec<_> = results.keys().map(Key::as_int).collect();
    assert_eq!(keys, [Some(7), Some(3)]);
    assert!(same_object(&response, results.get(&Key::from(7))));
    assert!(same_object(&reason, results.get(&Key::from(3))));
}

#[test]
fn test_batch_reads_requests_lazily() {
    let first = Promise::with_self(
        Some(|first: &Promise| first.resolve(res(200))),
        None::<fn(&Promise) -> Throws<()>>,
    );
    let mut step = 0;
    let requests = Generator::object(iter::from_fn(move || {
        step += 1;
        match step {
            1 => Some(Ok((Value::from("z"), returning(&first)))),
            2 => {
                assert_eq!(first.get_state(), State::Fulfilled);
                Some(Ok((Value::from("a"), callable(|_| Ok(res(200))))))
            }
            _ => None,
        }
    }));

    let options = arr([("concurrency", Value::Int(1))]);
    let results = Pool::batch(&mock_client(&[]), &requests, &options).unwrap();

    let keys: Vec<_> = results.keys().cloned().collect();
    assert_eq!(keys, [Key::from("z"), Key::from("a")]);
}

#[test]
fn test_batches_results_with_callbacks() {
    let client = mock_client(&[status_of_path()]);
    let calls = Calls::new();
    let results = Pool::batch(
        &client,
        &request_list(["http://foo.com/200", "http://foo.com/201"]),
        &arr([("fulfilled", recorder(&calls))]),
    )
    .unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(calls.count(), 1);
}

#[test]
fn test_uses_yielded_key_in_fulfilled_callback() {
    let client = mock_client(&[waitable(), waitable(), waitable()]);
    let calls = Calls::new();
    let requests = requests([
        ("request_1", req("http://example.com")),
        ("request_2", req("http://example.com")),
        ("request_3", req("http://example.com")),
    ]);
    let config = arr([
        ("pool_size", Value::Int(2)),
        ("fulfilled", recorder(&calls)),
    ]);
    run(&client, &requests, &config);
    let keys: Vec<_> = calls.all().iter().map(|a| a[1].clone()).collect();
    assert_eq!(
        keys,
        ["request_1", "request_2", "request_3"].map(Value::from)
    );
}

#[test]
fn test_pool_handles_invalid_response_status_as_response_less_rejection() {
    let server = Server::start();
    let handler = Value::Object(CurlMultiHandler::new(&PhpArray::new()).unwrap());
    let stack = HandlerStack::create(Some(handler)).unwrap();
    let client = client_with(Value::Object(stack));
    let uri = format!("{}guzzle-server/bad-status", server_url(&server));
    let [fulfilled, rejected] = [Calls::new(), Calls::new()];

    run(
        &client,
        &request_list([&uri, &uri]),
        &arr([
            ("concurrency", Value::Int(2)),
            ("fulfilled", fulfilled.returning(Value::Null)),
            ("rejected", rejected.returning(Value::Null)),
        ]),
    );

    assert_eq!(fulfilled.count(), 0);
    assert_eq!(rejected.count(), 2);
    for call in rejected.all() {
        assert!(instance_of(&call[0], REQUEST_EXCEPTION));
        assert!(!instance_of(&call[0], RESPONSE_EXCEPTION));
    }
}
