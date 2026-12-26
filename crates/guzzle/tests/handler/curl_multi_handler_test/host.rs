//! Hosts that are not transferred to.
//!
//! Upstream: guzzlehttp/guzzle tests/Handler/CurlMultiHandlerTest.php

use std::sync::{Arc, Mutex};

use guzzle_promises::exception::Throws;
use guzzle_psr7::Request;
use php2rs_compatibility_tools::value::{PhpArray, PhpString};
use php2rs_guzzle_guzzle::handler::curl_factory::{CurlFactoryInterface, FactoryObject};
use php2rs_guzzle_guzzle::handler::easy_handle::EasyRef;
use psr_http_message::{MessageInterface as _, RequestInterface as _};
use rstest::rstest;

use super::{REQUEST_EXCEPTION, default_handler, handler, send_plain, server, url};
use crate::foreign_uri::ForeignUri;
use crate::server::Server;
use crate::support::{arr, expect_thrown, get, status, throwable};

/// The handler rejects the request with `message` and does not connect.
#[track_caller]
fn assert_not_transferred(server: &Server, request: &Request, message: &str) {
    let result = default_handler().invoke(request, &PhpArray::new());
    let result = result.and_then(|promise| promise.wait(true));
    expect_thrown(result, REQUEST_EXCEPTION, message);
    assert_eq!(server.received().len(), 0);
}

#[test]
fn test_does_not_transfer_a_noncanonical_uri_host() {
    let server = server(1);
    let request = get(&format!("http://127.0.0.%31:{}/", server.port()));
    assert_not_transferred(&server, &request, "must not contain a percent escape");
}

#[test]
fn test_does_not_transfer_a_non_printable_ascii_uri_host() {
    let server = server(1);
    let host = "\u{FF11}\u{FF12}\u{FF17}\u{3002}\u{FF10}\u{3002}\u{FF10}\u{3002}\u{FF11}";
    let request = get(&format!("http://{host}:{}/", server.port()));
    let message = "must contain only printable ASCII characters";
    assert_not_transferred(&server, &request, message);
}

#[rstest]
#[case::loopback("127.0.0.1.")]
#[case::shortened("127.1.")]
#[case::integer("2130706433.")]
#[case::hexadecimal("0x7f000001.")]
#[case::octal("0177.0.0.1.")]
#[case::zero_padded("127.000.000.001.")]
#[case::zero_padded_octet("127.0.0.01.")]
fn test_does_not_transfer_a_numeric_ipv4_uri_host_with_a_trailing_root_dot(#[case] host: &str) {
    let server = server(1);
    let request = get(&format!("http://{host}:{}/", server.port()));
    let message = "must not be written as one to four decimal, octal or hexadecimal parts";
    assert_not_transferred(&server, &request, message);
}

#[test]
fn test_rejects_a_noncanonical_host_header_without_connecting() {
    let server = server(1);
    let request = get(&url(&server)).with_header(b"Host", "e\u{200B}vil.test".into());
    assert_not_transferred(&server, &request.unwrap(), "The request Host header");
}

/// A factory that must not be called.
#[derive(Default)]
struct UnusedFactory(Mutex<usize>);

impl CurlFactoryInterface for UnusedFactory {
    fn create(&self, _: &Request, _: &PhpArray) -> Throws<EasyRef> {
        *self.0.lock().unwrap() += 1;
        Err(throwable(
            "BadMethodCallException",
            "Unexpected create call.",
        ))
    }

    fn release(&self, _: &EasyRef) -> Throws<()> {
        *self.0.lock().unwrap() += 1;
        Err(throwable(
            "BadMethodCallException",
            "Unexpected release call.",
        ))
    }
}

#[test]
fn test_rejects_a_noncanonical_uri_host_with_a_custom_handle_factory() {
    let factory = Arc::new(UnusedFactory::default());
    let value = FactoryObject::value(Arc::<UnusedFactory>::clone(&factory));
    let handler = handler(&arr([("handle_factory", value)]));
    expect_thrown(
        handler.invoke(&get("http://%65vil.test:1/"), &PhpArray::new()),
        REQUEST_EXCEPTION,
        "must not contain a percent escape",
    );
    assert_eq!(*factory.0.lock().unwrap(), 0);
}

/// [`CurlFactoryInterface`] has no `close()`, so the handler cannot call
/// it: the factory is not the handler's and has not been used.
#[test]
fn test_close_does_not_close_injected_factory() {
    let factory = Arc::new(UnusedFactory::default());
    let value = FactoryObject::value(Arc::<UnusedFactory>::clone(&factory));
    let handler = handler(&arr([("handle_factory", value)]));
    handler.close().unwrap();
    assert!(handler.own_factory().is_none());
    assert_eq!(*factory.0.lock().unwrap(), 0);
}

#[test]
fn test_rejects_a_foreign_uri_host_with_an_authority_delimiter_without_connecting() {
    let server = server(1);
    let uri = ForeignUri {
        scheme: PhpString::from("http"),
        host: PhpString::from("blocked.example.com@127.0.0.1"),
        port: Some(server.port().into()),
        ..ForeignUri::default()
    };
    let request = get(&url(&server)).with_uri(Arc::new(uri), true).unwrap();
    assert_not_transferred(&server, &request, "must be a valid RFC 3986 host");
}

#[test]
fn test_rejects_a_noncanonical_host_before_an_unsupported_scheme() {
    expect_thrown(
        default_handler().invoke(&get("file://e\u{200B}vil.test/x"), &PhpArray::new()),
        REQUEST_EXCEPTION,
        "must contain only printable ASCII characters",
    );
}

#[test]
fn test_still_transfers_a_noncanonical_numeric_host() {
    let server = server(1);
    let host = format!("127.1:{}", server.port());
    let response = send_plain(&default_handler(), &format!("http://{host}/")).wait(true);
    assert_eq!(status(&response.unwrap()), 200);
    let received = &server.received()[0];
    assert_eq!(
        received.get_header_line(b"Host").as_bytes(),
        host.as_bytes()
    );
}
