//! Upstream: guzzlehttp/guzzle tests/HandlerStackTest.php

use std::sync::Arc;

use php2rs_compatibility_tools::value::object::StdClass;
use php2rs_compatibility_tools::value::{PhpArray, Value};
use php2rs_guzzle_guzzle::HandlerStack;
use php2rs_guzzle_guzzle::cookie::CookieJar;
use php2rs_guzzle_guzzle::php::{self, callable};

use crate::support::{
    Calls, arr, assert_never_unserialized, assert_subclass_never_unserialized, expect_thrown,
    header_line, mock, req, res, res_with, send, status, uri_of,
};

/// `getFunctions()`: the calls, the handler and the middleware `a`, `b`
/// and `c`, which append 1, 2 and 3 to the value.
fn functions() -> (Calls, Value, [Value; 3]) {
    let calls = Calls::new();
    let middleware = [("a", "1"), ("b", "2"), ("c", "3")].map(|(name, suffix)| {
        let calls = calls.clone();
        callable(move |arguments| {
            let next = arguments[0].clone();
            let calls = calls.clone();
            Ok(callable(move |arguments| {
                calls.record(&[Value::from(name), arguments[0].clone()]);
                let value = format!("{}{suffix}", text(&arguments[0]));
                php::call(&next, &[Value::from(value)])
            }))
        })
    });
    let handler = callable(|arguments| Ok(Value::from(format!("Hello - {}", text(&arguments[0])))));
    (calls, handler, middleware)
}

fn text(value: &Value) -> String {
    value.to_php_string().unwrap().to_string()
}

fn nothing() -> Value {
    callable(|_| Ok(Value::Null))
}

/// `$builder->resolve()('test')`.
fn compose(builder: &HandlerStack) -> String {
    let composed = builder.resolve().unwrap();
    text(&php::call(&composed, &[Value::from("test")]).unwrap())
}

fn assert_calls(calls: &Calls, expected: &[(&str, &str)]) {
    let actual: Vec<(String, String)> = calls
        .all()
        .iter()
        .map(|call| (text(&call[0]), text(&call[1])))
        .collect();
    let expected: Vec<(String, String)> = expected
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn test_sets_handler_in_ctor() {
    assert!(HandlerStack::new(Some(nothing())).has_handler());
}

#[test]
fn test_can_set_different_handler_after_construction() {
    let stack = HandlerStack::new(None);
    stack.set_handler(nothing());
    stack.resolve().unwrap();
}

#[test]
fn test_ensures_handler_is_set() {
    expect_thrown(HandlerStack::new(None).resolve(), "LogicException", "");
}

#[test]
fn test_resolve_rejects_non_callable_handler() {
    let stack = HandlerStack::new(None);
    stack.set_handler_unchecked(Value::from("id"));
    expect_thrown(
        stack.resolve(),
        "LogicException",
        "Handler must be callable",
    );
}

#[test]
fn test_resolve_rejects_non_callable_middleware() {
    let stack = HandlerStack::new(Some(callable(|a| Ok(a[0].clone()))));
    stack.set_stack_unchecked(vec![(Value::Null, Some("bad".to_owned()))]);
    expect_thrown(
        stack.resolve(),
        "LogicException",
        "Middleware must be callable",
    );
}

#[test]
fn test_resolve_rejects_middleware_returning_non_callable() {
    let stack = HandlerStack::new(Some(callable(|a| Ok(a[0].clone()))));
    stack.push(callable(|_| Ok(Value::from("not callable"))), "");
    expect_thrown(
        stack.resolve(),
        "LogicException",
        "Middleware must return a callable",
    );
}

#[test]
fn test_push_in_order() {
    let (calls, handler, middleware) = functions();
    let builder = HandlerStack::new(None);
    builder.set_handler(handler);
    for m in middleware {
        builder.push(m, "");
    }
    assert_eq!(compose(&builder), "Hello - test123");
    assert_calls(&calls, &[("a", "test"), ("b", "test1"), ("c", "test12")]);
}

#[test]
fn test_unshifts_in_reverse_order() {
    let (calls, handler, middleware) = functions();
    let builder = HandlerStack::new(None);
    builder.set_handler(handler);
    for m in middleware {
        builder.unshift(m, None);
    }
    assert_eq!(compose(&builder), "Hello - test321");
    assert_calls(&calls, &[("c", "test"), ("b", "test3"), ("a", "test32")]);
}

#[test]
fn test_can_remove_middleware_by_instance() {
    let (_, handler, [a, b, c]) = functions();
    let builder = HandlerStack::new(None);
    builder.set_handler(handler);
    for m in [&a, &a, &b, &c, &a] {
        builder.push(m.clone(), "");
    }
    builder.remove(&b).unwrap();
    assert_eq!(compose(&builder), "Hello - test1131");
}

#[test]
fn test_can_remove_middleware_by_callable_string_name() {
    let (calls, handler, [a, ..]) = functions();
    let builder = HandlerStack::new(None);
    builder.set_handler(handler);
    builder.push(a, "strlen");
    builder.remove(&Value::from("strlen")).unwrap();
    assert_eq!(compose(&builder), "Hello - test");
    assert_eq!(calls.count(), 0);
}

#[test]
fn test_remove_rejects_non_string_non_callable() {
    let stack = HandlerStack::new(None);
    let object = StdClass::object(PhpArray::new());
    expect_thrown(stack.remove(&object), "TypeError", "");
}

#[test]
fn test_can_add_before_by_name() {
    let (calls, handler, [a, b, c]) = functions();
    let builder = HandlerStack::new(None);
    builder.set_handler(handler);
    builder.push(a, "foo");
    builder.before("foo", b, "baz").unwrap();
    builder.before("baz", c.clone(), "bar").unwrap();
    builder.before("baz", c, "qux").unwrap();
    assert_eq!(compose(&builder), "Hello - test3321");
    assert_calls(
        &calls,
        &[
            ("c", "test"),
            ("c", "test3"),
            ("b", "test33"),
            ("a", "test332"),
        ],
    );
}

#[test]
fn test_ensures_handler_exists_by_name() {
    let builder = HandlerStack::new(None);
    expect_thrown(
        builder.before("foo", nothing(), ""),
        "InvalidArgumentException",
        "",
    );
}

#[test]
fn test_can_add_after_by_name() {
    let (calls, handler, [a, b, c]) = functions();
    let builder = HandlerStack::new(None);
    builder.set_handler(handler);
    builder.push(a, "a");
    builder.push(b, "b");
    builder.after("a", c.clone(), "c").unwrap();
    builder.after("b", c, "d").unwrap();
    assert_eq!(compose(&builder), "Hello - test1323");
    assert_calls(
        &calls,
        &[
            ("a", "test"),
            ("c", "test1"),
            ("b", "test13"),
            ("c", "test132"),
        ],
    );
}

#[test]
fn test_picks_up_cookies_from_redirects() {
    let redirect = res_with(
        301,
        &[
            ("Location", "http://foo.com/baz"),
            ("Set-Cookie", "foo=bar; Domain=foo.com"),
        ],
        "",
    );
    let mock = mock(&[redirect, res(200)]);
    let stack = HandlerStack::create(Some(Value::Object(Arc::clone(&mock) as _))).unwrap();
    let options = arr([
        ("allow_redirects", Value::Bool(true)),
        ("cookies", Value::new_object(CookieJar::default())),
    ]);
    let promise = send(&Value::Object(stack), req("http://foo.com/bar"), options).unwrap();
    assert_eq!(status(&promise.wait(true).unwrap()), 200);
    let last_request = mock.get_last_request().unwrap();
    assert_eq!(uri_of(&last_request), "http://foo.com/baz");
    assert_eq!(header_line(&last_request, "Cookie"), "foo=bar");
}

#[test]
fn test_rejects_native_php_unserialization() {
    assert_never_unserialized(HandlerStack::CLASS);
}

#[test]
fn test_rejects_native_php_unserialization_with_runtime_class_name() {
    assert_subclass_never_unserialized("GuzzleHttp\\Tests\\HandlerStackSerializationTestDouble");
}
