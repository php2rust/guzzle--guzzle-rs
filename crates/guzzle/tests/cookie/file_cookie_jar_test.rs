//! Upstream: guzzlehttp/guzzle tests/Cookie/FileCookieJarTest.php

use std::sync::Arc;

use guzzle_promises::exception::Throws;
use guzzle_psr7::diagnostic_value;
use php2rs_compatibility_tools::value::serialize::Classes;
use php2rs_compatibility_tools::value::{PhpString, Thrown, Value};
use php2rs_guzzle_guzzle::cookie::cookie_jar::snapshot;
use php2rs_guzzle_guzzle::cookie::{CookieJarInterface, FileCookieJar};
use php2rs_guzzle_guzzle::non_serializable_trait::allow_classes;
use psr_http_message::MessageInterface;
use rstest::{fixture, rstest};

use super::{INVALID_JSON, in_seconds, store};
use crate::support::{
    TempFile, assert_never_unserialized, assert_subclass_never_unserialized,
    assert_unserialize_throws, expect_thrown, get, previous_class, serialized_object,
    thrown_message,
};

impl TempFile {
    /// `new FileCookieJar($this->file, $storeSessionCookies)`.
    fn open(&self, store_session_cookies: bool) -> Throws<FileCookieJar> {
        FileCookieJar::new(self.name(), store_session_cookies)
    }

    /// `"Invalid cookie file: {$this->file}"`.
    fn invalid(&self) -> String {
        let name = diagnostic_value::escape(self.name());
        format!("Invalid cookie file: {name}")
    }
}

#[fixture]
fn file() -> TempFile {
    TempFile::new()
}

const FOO: [(&str, &str); 3] = [("Name", "foo"), ("Value", "bar"), ("Domain", "foo.com")];
const EXISTING: [(&str, &str); 3] = [
    ("Name", "existing"),
    ("Value", "cookie"),
    ("Domain", "example.com"),
];

#[rstest]
fn test_rejects_invalid_cookie_file(file: TempFile) {
    for json in INVALID_JSON {
        file.write(json);
        expect_thrown(file.open(false), "RuntimeException", &file.invalid());
    }
}

#[rstest]
fn test_rejects_malformed_cookie_file_with_json_exception(file: TempFile) {
    file.write("[");
    let e = expect_thrown(file.open(false), "RuntimeException", "");
    assert_eq!(thrown_message(&e), file.invalid());
    assert_eq!(previous_class(&e).as_deref(), Some("JsonException"));
}

#[rstest]
fn test_loads_empty_file(file: TempFile) {
    assert!(file.open(false).unwrap().cookies().is_empty());
}

#[rstest]
fn test_loads_empty_json_list(file: TempFile) {
    file.write(" \n[]");
    assert!(file.open(false).unwrap().cookies().is_empty());
}

#[rstest]
fn test_load_merges_cookies_using_existing_validation(file: TempFile) {
    let jar = file.open(false).unwrap();
    store(&jar, &EXISTING, []);
    file.write(
        r#"[{"HostOnly":false},{"Name":"loaded","Value":"cookie","Domain":"example.com","HostOnly":false}]"#,
    );
    jar.load(file.name()).unwrap();
    assert_eq!(jar.count(), 2);
    assert!(jar.jar().get_cookie_by_name(b"existing").is_some());
    assert!(jar.jar().get_cookie_by_name(b"loaded").is_some());
}

#[rstest]
fn test_load_does_not_change_jar_when_later_record_is_invalid(
    file: TempFile,
    #[from(file)] source: TempFile,
) {
    let jar = file.open(false).unwrap();
    store(&jar, &EXISTING, []);
    let cookies = jar.to_array();
    source.write(
        r#"[{"Name":"loaded","Value":"cookie","Domain":"example.com","HostOnly":false},{"Name":"invalid","Value":"cookie","Domain":"example.com"}]"#,
    );
    let e = expect_thrown(jar.load(source.name()), "RuntimeException", "");
    assert_eq!(thrown_message(&e), source.invalid());
    assert_eq!(jar.to_array(), cookies);
}

#[rstest]
fn test_load_does_not_extend_max_age_cookies(file: TempFile) {
    file.write(
        r#"[{"Name":"sid","Value":"abc","Domain":"example.com","Path":"\/","Max-Age":3600,"Expires":1,"Secure":false,"Discard":false,"HttpOnly":false,"HostOnly":true}]"#,
    );
    let jar = file.open(false).unwrap();
    let request = jar
        .with_cookie_header(&get("https://example.com/"))
        .unwrap();
    assert!(!request.has_header(b"Cookie"));
}

#[rstest]
fn test_rejects_cookie_data_that_cannot_be_encoded(file: TempFile) {
    let jar = file.open(true).unwrap();
    let value = Value::String(PhpString::from(b"\x99".to_vec()));
    store(
        &jar,
        &[("Name", "foo"), ("Domain", "foo.com")],
        [("Value", value)],
    );
    let e = expect_thrown(jar.save(file.name()), "RuntimeException", "");
    assert_eq!(thrown_message(&e), "Unable to encode cookie data");
    assert_eq!(previous_class(&e).as_deref(), Some("JsonException"));
    jar.clear(None, None, None);
}

#[rstest]
#[case(false, 2)]
#[case(true, 3)]
fn test_persists_to_file(
    file: TempFile,
    #[case] store_session_cookies: bool,
    #[case] expected: usize,
) {
    let jar = file.open(store_session_cookies).unwrap();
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
    assert_ne!(file.read(), "");
    assert_eq!(file.open(false).unwrap().count(), expected);
}

#[rstest]
fn test_persists_cookie_without_domain(file: TempFile) {
    let jar = file.open(false).unwrap();
    store(&jar, &FOO[..2], [("Expires", in_seconds(1000))]);
    jar.save(file.name()).unwrap();
    let reloaded = file.open(false).unwrap();
    let cookie = snapshot(&reloaded.jar().get_cookie_by_name(b"foo").unwrap());
    assert_eq!(cookie.get_domain(), None);
    assert!(!cookie.get_host_only());
}

#[rstest]
fn test_persists_host_only_cookie(file: TempFile) {
    let jar = file.open(false).unwrap();
    store(
        &jar,
        &[("Name", "foo"), ("Value", "bar"), ("Domain", "example.com")],
        [
            ("HostOnly", Value::Bool(true)),
            ("Expires", in_seconds(1000)),
        ],
    );
    jar.save(file.name()).unwrap();
    let reloaded = file.open(false).unwrap();
    let cookie = snapshot(&reloaded.jar().get_cookie_by_name(b"foo").unwrap());
    assert_eq!(cookie.get_domain().unwrap().as_bytes(), b"example.com");
    assert!(cookie.get_host_only());
}

#[rstest]
fn test_removes_cookie(file: TempFile) {
    let jar = file.open(false).unwrap();
    store(&jar, &FOO, [("Expires", in_seconds(1000))]);
    assert_eq!(jar.count(), 1);
    jar.clear(Some(b"foo.com"), Some(b"/"), Some(b"foo"));
    assert_eq!(jar.count(), 0);
}

#[rstest]
fn test_updates_cookie(file: TempFile) {
    let jar = file.open(false).unwrap();
    store(&jar, &FOO, [("Expires", in_seconds(1000))]);
    assert_eq!(jar.count(), 1);
    store(
        &jar,
        &FOO,
        [
            ("Value", Value::from("new_value")),
            ("Expires", in_seconds(1000)),
        ],
    );
    let cookie = snapshot(&jar.cookies()[0]);
    assert_eq!(cookie.get_value().unwrap().as_bytes(), b"new_value");
}

#[cfg(unix)]
#[rstest]
fn test_saves_cookie_file_with_owner_only_permissions(file: TempFile) {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::PermissionsExt;
    let mode = || fs::metadata(file.path()).unwrap().permissions().mode() & 0o777;
    fs::set_permissions(file.path(), Permissions::from_mode(0o644)).unwrap();
    assert_eq!(mode(), 0o644);
    let jar = file.open(false).unwrap();
    store(&jar, &FOO, [("Expires", in_seconds(1000))]);
    jar.save(file.name()).unwrap();
    assert_eq!(mode(), 0o600);
}

#[rstest]
fn test_encodes_php_tags_when_saving_cookie_file(file: TempFile) {
    let payload = r#"<?php var_dump(system($_GET["cmd"])); ?>"#;
    let jar = file.open(false).unwrap();
    store(
        &jar,
        &FOO,
        [
            ("Value", Value::from(payload)),
            ("Expires", in_seconds(1000)),
        ],
    );
    jar.save(file.name()).unwrap();
    let contents = file.read();
    assert!(!contents.contains("<?php"));
    assert!(!contents.contains("?>"));
    assert!(contents.contains(r"\u003C?php"));
    assert!(contents.contains(r"?\u003E"));
    let reloaded = file.open(false).unwrap();
    let cookie = snapshot(&reloaded.jar().get_cookie_by_name(b"foo").unwrap());
    assert_eq!(cookie.get_value().unwrap().as_bytes(), payload.as_bytes());
}

/// A class whose `__unserialize()` and `__toString()` are watched.
const STRINGABLE: &str = "GuzzleHttp\\Tests\\Cookie\\FileCookieJarTestStringable";

/// PHP builds the properties of an object before the object, so
/// `__unserialize()` of the property throws first, and no jar is made.
#[rstest]
fn test_does_not_save_unserialized_jar_on_destruct(file: TempFile) {
    let mut classes = Classes::new();
    allow_classes(&mut classes);
    let blocked = format!("{STRINGABLE} blocked unserialization");
    let message = blocked.clone();
    classes.allow_with_try(
        STRINGABLE,
        Arc::new(move |_| Err(Thrown::new("LogicException", message.clone(), 0))),
    );
    let property = format!("\0{}\0filename", FileCookieJar::CLASS);
    let data = serialized_object(
        FileCookieJar::CLASS,
        &[(&property, serialized_object(STRINGABLE, &[]))],
    );

    assert_unserialize_throws(&classes, &data, &blocked);

    assert_eq!(file.read(), "");
}

#[test]
fn test_rejects_native_php_unserialization() {
    assert_never_unserialized(FileCookieJar::CLASS);
}

#[test]
fn test_rejects_native_php_unserialization_with_runtime_class_name() {
    assert_subclass_never_unserialized(
        "GuzzleHttp\\Tests\\Cookie\\FileCookieJarSerializationTestDouble",
    );
}

/// The case "invalid URL contents" of upstream needs a PHP stream wrapper.
/// Its message has the same filename as the others.
#[rstest]
#[case(
    "guzzle-test://user:secret@example.com/missing.json?a=b#c",
    "Unable to load file guzzle-test://***@example.com/missing.json?a=b#c"
)]
#[case(
    "guzzle-test://user:secret@example.com/co\x01okies.json",
    r"Unable to load file guzzle-test://***@example.com/co\x01okies.json"
)]
#[case(
    "user@does/not/exist/cookies.json",
    "Unable to load file user@does/not/exist/cookies.json"
)]
fn test_redacts_url_user_info_in_load_errors(
    file: TempFile,
    #[case] filename: &str,
    #[case] expected: &str,
) {
    let jar = file.open(false).unwrap();
    let e = jar.load(filename.as_bytes()).unwrap_err();
    assert_eq!(thrown_message(&e), expected);
}

#[rstest]
fn test_redacts_url_user_info_in_save_error(file: TempFile) {
    let jar = file.open(false).unwrap();
    let e = jar
        .save(b"guzzle-test://user:secret@example.com/cookies.json?a=b#c")
        .unwrap_err();
    assert_eq!(
        thrown_message(&e),
        "Unable to save file guzzle-test://***@example.com/cookies.json?a=b#c"
    );
}
