//! Port of guzzlehttp/guzzle 8.8.1: the parts that symfony/http-client's
//! `GuzzleHttpHandler` uses.
//!
//! Ported now: the exceptions, `TransferStats`, the handler stack and its
//! middleware (`HandlerStack`, `Middleware`, `PrepareBodyMiddleware`,
//! `RedirectMiddleware`, `RetryMiddleware`, `AuthMiddleware`),
//! `MockHandler`, the cookie jars, `Client`, `Pool`, `MessageFormatter`,
//! the proxy options and the handler helpers that need no network. The transports (cURL, PHP streams) are pending (see
//! `parity/classes/`): a client needs a `handler`.
//!
//! Requests and responses are the `guzzle-psr7` types. Upstream passes
//! PHP values around: handlers, middleware and callbacks are callables,
//! options are an array, promises are fulfilled with response objects and
//! rejected with exception objects. Here these are php-value
//! [`Value`](php_value::Value)s; [`php`] holds the glue.
//!
//! guzzlehttp/guzzle copyright (c) 2011-2016 Michael Dowling, Jeremy Lindblom,
//! Graham Campbell, Márk Sági-Kazár, Tobias Schultze, Tobias Nyholm and
//! George Mponos; MIT.
//!
//! Upstream: none

#![forbid(unsafe_code)]

pub mod auth;
pub mod auth_middleware;
pub mod body_summarizer;
pub mod client;
pub mod cookie;
mod env;
pub mod exception;
pub mod factory;
pub mod handler;
pub mod handler_stack;
pub mod host_identity;
pub mod idn;
pub mod message_formatter;
pub mod middleware;
pub mod multiplexing;
pub mod non_serializable_trait;
mod option_types;
pub mod php;
pub mod pool;
pub mod prepare_body_middleware;
pub mod proxy_options;
pub mod proxy_selection;
pub mod redirect_middleware;
pub mod request_options;
pub mod retry_middleware;
mod stand_ins;
pub mod transfer_stats;
pub mod transport_sharing;
pub mod utils;

pub use client::Client;
pub use handler_stack::HandlerStack;
pub use message_formatter::MessageFormatter;
pub use pool::Pool;
pub use proxy_selection::ProxySelection;
pub use transfer_stats::TransferStats;
