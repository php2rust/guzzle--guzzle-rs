//! The tests of guzzlehttp/guzzle, one binary.
//!
//! Upstream: none

#![expect(clippy::unwrap_used, reason = "tests")]
#![expect(
    clippy::disallowed_types,
    reason = "PHP objects and PSR-7 URIs and streams are Arc handles: the tests compare them"
)]

mod body_streams;
mod factories;
mod foreign_uri;
mod server;
mod support;
mod tls_server;

mod auth;
mod auth_middleware_test;
mod body_summarizer_test;
mod client_test;
mod cookie;
mod digest_auth_integration_test;
mod exception;
mod handler;
mod handler_stack_test;
mod host_identity_test;
mod idn_test;
mod message_formatter_test;
mod middleware_test;
mod pool_test;
mod prepare_body_middleware_test;
mod proxy_options_test;
mod redirect_middleware_test;
mod retry_middleware_test;
mod server_test;
mod transfer_stats_test;
mod utils_test;
