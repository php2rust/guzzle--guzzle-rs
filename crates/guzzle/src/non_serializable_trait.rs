//! Port of NonSerializableTrait.php: clients, handlers, middleware and
//! cookie jars with a store refuse to be serialized or unserialized.
//!
//! PHP's `serialize()` calls `__serialize()`: here an object of these
//! classes answers with [`serialize_exception`]
//! (`PhpObject::serialize_exception()`). PHP's `unserialize()` finds every
//! declared class; php-value's knows only the classes of its table, to
//! which [`allow_classes`] adds these and [`allow_class`] a subclass.
//!
//! Upstream: guzzlehttp/guzzle src/NonSerializableTrait.php

#[expect(
    clippy::disallowed_types,
    reason = "php-value's class table shares its constructors"
)]
use std::sync::Arc;

use php2rs_compatibility_tools::value::Thrown;
use php2rs_compatibility_tools::value::serialize::Classes;

use crate::auth_middleware::AuthMiddleware;
use crate::cookie::{FileCookieJar, SessionCookieJar};
use crate::handler::curl_factory::CurlFactory;
use crate::handler::curl_share_handle_state::CurlShareHandleState;
use crate::handler::{
    CurlHandler, CurlMultiHandler, MockHandler, StreamHandler, StreamTlsSessionCache,
};
use crate::prepare_body_middleware::PrepareBodyMiddleware;
use crate::redirect_middleware::RedirectMiddleware;
use crate::retry_middleware::RetryMiddleware;
use crate::{Client, HandlerStack, Pool};

/// What `__serialize()` throws in an object of `class`.
pub fn serialize_exception(class: &str) -> Thrown {
    let message = format!("{class} should never be serialized");
    Thrown::new("LogicException", message, 0)
}

/// What `__unserialize()` throws in an object of `class`.
pub fn unserialize_exception(class: &str) -> Thrown {
    let message = format!("{class} should never be unserialized");
    Thrown::new("LogicException", message, 0)
}

/// Adds a class that uses the trait to the table of `unserialize()`: its
/// `__unserialize()` throws.
#[expect(
    clippy::disallowed_types,
    reason = "php-value's class table shares its constructors"
)]
pub fn allow_class(classes: &mut Classes, class: &'static str) {
    let constructor = Arc::new(move |_| Err(unserialize_exception(class)));
    classes.allow_with_try(class, constructor);
}

/// Adds the classes of this package that use the trait.
pub fn allow_classes(classes: &mut Classes) {
    let of_package = [
        AuthMiddleware::CLASS,
        Client::CLASS,
        FileCookieJar::CLASS,
        SessionCookieJar::CLASS,
        CurlFactory::CLASS,
        CurlHandler::CLASS,
        CurlMultiHandler::CLASS,
        CurlShareHandleState::CLASS,
        MockHandler::CLASS,
        StreamHandler::CLASS,
        StreamTlsSessionCache::CLASS,
        HandlerStack::CLASS,
        Pool::CLASS,
        PrepareBodyMiddleware::CLASS,
        RedirectMiddleware::CLASS,
        RetryMiddleware::CLASS,
    ];
    for class in of_package {
        allow_class(classes, class);
    }
}
