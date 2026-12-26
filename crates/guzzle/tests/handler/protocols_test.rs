//! Upstream: guzzlehttp/guzzle tests/Handler/ProtocolsTest.php

use php2rs_compatibility_tools::value::Value;
use php2rs_guzzle_guzzle::handler::protocols::normalize;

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
