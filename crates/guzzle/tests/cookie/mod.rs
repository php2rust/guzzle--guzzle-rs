//! The tests of tests/Cookie/.
//!
//! Upstream: none

mod cookie_jar_test;
mod file_cookie_jar_test;
mod session_cookie_jar_test;
mod set_cookie_test;

use php2rs_compatibility_tools::value::{PhpArray, Value, clock};
use php2rs_guzzle_guzzle::cookie::{CookieJarInterface, CookieRef, SetCookie, cookie_ref};

use crate::support::strings;

/// An array of string attributes, with the others added.
fn attributes<const N: usize>(text: &[(&str, &str)], others: [(&str, Value); N]) -> PhpArray {
    let mut data = strings(text);
    for (name, value) in others {
        data.insert(name, value);
    }
    data
}

/// `new SetCookie($data)`.
#[track_caller]
fn set_cookie<const N: usize>(text: &[(&str, &str)], others: [(&str, Value); N]) -> SetCookie {
    SetCookie::new(&attributes(text, others)).unwrap()
}

/// Stores `new SetCookie($data)`: whether it was stored.
#[track_caller]
fn store<const N: usize>(
    jar: &dyn CookieJarInterface,
    text: &[(&str, &str)],
    others: [(&str, Value); N],
) -> bool {
    let cookie: CookieRef = cookie_ref(set_cookie(text, others));
    jar.set_cookie(&cookie).unwrap()
}

/// `\time() + $seconds`.
fn in_seconds(seconds: i64) -> Value {
    Value::Int(clock::time() + seconds)
}

/// Text that is not a valid list of cookies, of
/// `invalidCookieJarContent()` and `invalidCookieSessionProvider()`.
const INVALID_JSON: [&str; 6] = [
    "null",
    r#"{"0":{"Name":"foo","Value":"bar"}}"#,
    "[1]",
    r#"[{"Name":"foo","Value":"bar"}]"#,
    r#"[{"Name":"foo","Value":"bar","HostOnly":"false"}]"#,
    r#"[{"Name":false,"Value":"bar","HostOnly":false}]"#,
];
