//! Upstream: guzzlehttp/guzzle tests/Handler/ProtocolsTest.php

use guzzle::handler::protocols::normalize;
use php_value::Value;

use crate::support::{expect_thrown, list};

#[test]
fn test_normalize_protocols_accepts_lowercase_protocols() {
    assert_eq!(
        normalize(&list(&["http", "https", "http"])).map(Value::Array),
        Ok(list(&["http", "https"]))
    );
}

#[test]
fn test_normalize_protocols_rejects_uppercase_protocols() {
    expect_thrown(
        normalize(&list(&["HTTPS"])),
        "GuzzleHttp\\Exception\\InvalidArgumentException",
        "protocols may only contain \"http\" and \"https\"",
    );
}
