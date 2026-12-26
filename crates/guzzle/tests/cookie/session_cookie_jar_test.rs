//! Upstream: guzzlehttp/guzzle tests/Cookie/SessionCookieJarTest.php

use std::sync::{Arc, Mutex};

use guzzle_promises::exception::Throws;
use php2rs_compatibility_tools::value::serialize::Classes;
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Thrown, Value};
use php2rs_guzzle_guzzle::cookie::cookie_jar::snapshot;
use php2rs_guzzle_guzzle::cookie::{CookieJarInterface, Session, SessionCookieJar};
use php2rs_guzzle_guzzle::non_serializable_trait::allow_classes;
use rstest::rstest;

use super::{INVALID_JSON, in_seconds, store};
use crate::support::{
    arr, assert_never_unserialized, assert_subclass_never_unserialized, assert_unserialize_throws,
    expect_thrown, previous_class, serialized_object, thrown_message,
};

const SESSION_VAR: &str = "sessionKey";

/// `$_SESSION` with this value under the key.
fn session(value: Option<Value>) -> Session {
    let session = value.map_or_else(PhpArray::new, |value| arr([(SESSION_VAR, value)]));
    Arc::new(Mutex::new(session))
}

/// `$_SESSION[$this->sessionVar]`.
fn stored(session: &Session) -> Option<Value> {
    session
        .lock()
        .unwrap()
        .get(&Key::from(SESSION_VAR))
        .cloned()
}

/// `new SessionCookieJar($this->sessionVar, $storeSessionCookies)`.
fn open(session: &Session, store_session_cookies: bool) -> Throws<SessionCookieJar> {
    SessionCookieJar::new(
        Arc::clone(session),
        SESSION_VAR.as_bytes(),
        store_session_cookies,
    )
}

/// The session data is rejected, and kept.
#[track_caller]
fn assert_rejected(data: Value) -> Value {
    let session = session(Some(data.clone()));
    let e = expect_thrown(open(&session, false), "RuntimeException", "");
    assert_eq!(thrown_message(&e), "Invalid cookie data");
    assert_eq!(stored(&session), Some(data));
    e
}

#[test]
fn test_rejects_invalid_cookie_session() {
    assert_rejected(Value::Array(PhpArray::new()));
    assert_rejected(Value::from(""));
    for json in INVALID_JSON {
        assert_rejected(Value::from(json));
    }
}

#[test]
fn test_rejects_malformed_cookie_session_with_json_exception() {
    let e = assert_rejected(Value::from("["));
    assert_eq!(previous_class(&e).as_deref(), Some("JsonException"));
}

#[test]
fn test_validates_cookie_session_json_encoding() {
    let jar = open(&session(None), true).unwrap();
    let value = Value::String(PhpString::from(b"\x99".to_vec()));
    store(
        &jar,
        &[("Name", "foo"), ("Domain", "foo.com")],
        [("Value", value), ("Expires", in_seconds(1000))],
    );
    let e = expect_thrown(jar.save(), "RuntimeException", "");
    assert_eq!(thrown_message(&e), "Unable to encode cookie data");
    assert_eq!(previous_class(&e).as_deref(), Some("JsonException"));
    jar.clear(None, None, None);
}

#[test]
fn test_loads_without_session_data() {
    assert!(open(&session(None), false).unwrap().cookies().is_empty());
}

#[test]
fn test_loads_null_session_data_as_empty() {
    let session = session(Some(Value::Null));
    assert!(open(&session, false).unwrap().cookies().is_empty());
}

#[test]
fn test_loads_empty_json_list() {
    let session = session(Some(Value::from(" \n[]")));
    assert!(open(&session, false).unwrap().cookies().is_empty());
    assert_eq!(stored(&session), Some(Value::from("[]")));
}

#[test]
fn test_loads_cookie_records_using_existing_validation() {
    let json = r#"[{"HostOnly":false},{"Name":"loaded","Value":"cookie","Domain":"example.com","HostOnly":false}]"#;
    let jar = open(&session(Some(Value::from(json))), false).unwrap();
    assert_eq!(jar.count(), 1);
    assert!(jar.jar().get_cookie_by_name(b"loaded").is_some());
}

#[rstest]
#[case(false, 2)]
#[case(true, 3)]
fn test_persists_to_session(#[case] store_session_cookies: bool, #[case] expected: usize) {
    let session = session(None);
    let jar = open(&session, store_session_cookies).unwrap();
    for name in ["foo", "baz"] {
        store(
            &jar,
            &[("Name", name), ("Value", "bar"), ("Domain", "foo.com")],
            [("Expires", in_seconds(1000))],
        );
    }
    store(
        &jar,
        &[("Name", "boo"), ("Value", "bar"), ("Domain", "foo.com")],
        [],
    );
    assert_eq!(jar.count(), 3);
    drop(jar);
    assert!(matches!(stored(&session), Some(Value::String(s)) if !s.as_bytes().is_empty()));
    assert_eq!(open(&session, false).unwrap().count(), expected);
}

#[test]
fn test_persists_cookie_without_domain() {
    let session = session(None);
    let jar = open(&session, false).unwrap();
    store(
        &jar,
        &[("Name", "foo"), ("Value", "bar")],
        [("Expires", in_seconds(1000))],
    );
    jar.save().unwrap();
    let reloaded = open(&session, false).unwrap();
    let cookie = snapshot(&reloaded.jar().get_cookie_by_name(b"foo").unwrap());
    assert_eq!(cookie.get_domain(), None);
    assert!(!cookie.get_host_only());
}

#[test]
fn test_persists_host_only_cookie() {
    let session = session(None);
    let jar = open(&session, false).unwrap();
    store(
        &jar,
        &[("Name", "foo"), ("Value", "bar"), ("Domain", "example.com")],
        [
            ("HostOnly", Value::Bool(true)),
            ("Expires", in_seconds(1000)),
        ],
    );
    jar.save().unwrap();
    let reloaded = open(&session, false).unwrap();
    let cookie = snapshot(&reloaded.jar().get_cookie_by_name(b"foo").unwrap());
    assert_eq!(cookie.get_domain().unwrap().as_bytes(), b"example.com");
    assert!(cookie.get_host_only());
}

/// A class whose `__unserialize()` and `__toString()` are watched.
const STRINGABLE: &str = "GuzzleHttp\\Tests\\Cookie\\SessionCookieJarTestStringable";

/// PHP builds the properties of an object before the object, so
/// `__unserialize()` of the property throws first, and no jar is made.
#[test]
fn test_does_not_save_unserialized_jar_on_destruct() {
    let mut classes = Classes::new();
    allow_classes(&mut classes);
    let blocked = format!("{STRINGABLE} blocked unserialization");
    let message = blocked.clone();
    classes.allow_with_try(
        STRINGABLE,
        Arc::new(move |_| Err(Thrown::new("LogicException", message.clone(), 0))),
    );
    let property = format!("\0{}\0sessionKey", SessionCookieJar::CLASS);
    let data = serialized_object(
        SessionCookieJar::CLASS,
        &[(&property, serialized_object(STRINGABLE, &[]))],
    );

    let session = session(None);
    assert_unserialize_throws(&classes, &data, &blocked);

    assert_eq!(stored(&session), None);
}

#[test]
fn test_rejects_native_php_unserialization() {
    assert_never_unserialized(SessionCookieJar::CLASS);
}

#[test]
fn test_rejects_native_php_unserialization_with_runtime_class_name() {
    assert_subclass_never_unserialized(
        "GuzzleHttp\\Tests\\Cookie\\SessionCookieJarSerializationTestDouble",
    );
}
