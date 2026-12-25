//! Port of RequestOptions.php: the names of the request options.
//!
//! Upstream: guzzlehttp/guzzle src/RequestOptions.php

/// `RequestOptions::ALLOW_REDIRECTS`.
pub const ALLOW_REDIRECTS: &str = "allow_redirects";

/// `RequestOptions::AUTH`.
pub const AUTH: &str = "auth";

/// `RequestOptions::BODY`.
pub const BODY: &str = "body";

/// `RequestOptions::CERT`.
pub const CERT: &str = "cert";

/// `RequestOptions::CERT_TYPE`.
pub const CERT_TYPE: &str = "cert_type";

/// `RequestOptions::COOKIES`.
pub const COOKIES: &str = "cookies";

/// `RequestOptions::CONNECT_TIMEOUT`.
pub const CONNECT_TIMEOUT: &str = "connect_timeout";

/// `RequestOptions::CRYPTO_GROUPS`.
pub const CRYPTO_GROUPS: &str = "crypto_groups";

/// `RequestOptions::CRYPTO_METHOD`.
pub const CRYPTO_METHOD: &str = "crypto_method";

/// `RequestOptions::CRYPTO_METHOD_MAX`.
pub const CRYPTO_METHOD_MAX: &str = "crypto_method_max";

/// `RequestOptions::CURL`.
pub const CURL: &str = "curl";

/// `RequestOptions::DEBUG`.
pub const DEBUG: &str = "debug";

/// `RequestOptions::DECODE_CONTENT`.
pub const DECODE_CONTENT: &str = "decode_content";

/// `RequestOptions::DELAY`.
pub const DELAY: &str = "delay";

/// `RequestOptions::EXPECT`.
pub const EXPECT: &str = "expect";

/// `RequestOptions::FORM_PARAMS`.
pub const FORM_PARAMS: &str = "form_params";

/// `RequestOptions::HEADERS`.
pub const HEADERS: &str = "headers";

/// `RequestOptions::HTTP_ERRORS`.
pub const HTTP_ERRORS: &str = "http_errors";

/// `RequestOptions::IDN_CONVERSION`.
pub const IDN_CONVERSION: &str = "idn_conversion";

/// `RequestOptions::JSON`.
pub const JSON: &str = "json";

/// `RequestOptions::MULTIPART`.
pub const MULTIPART: &str = "multipart";

/// `RequestOptions::MULTIPLEX`.
pub const MULTIPLEX: &str = "multiplex";

/// `RequestOptions::ON_HEADERS`.
pub const ON_HEADERS: &str = "on_headers";

/// `RequestOptions::ON_STATS`.
pub const ON_STATS: &str = "on_stats";

/// `RequestOptions::ON_TRAILERS`.
pub const ON_TRAILERS: &str = "on_trailers";

/// `RequestOptions::PROGRESS`.
pub const PROGRESS: &str = "progress";

/// `RequestOptions::PROTOCOLS`.
pub const PROTOCOLS: &str = "protocols";

/// `RequestOptions::PROXY`.
pub const PROXY: &str = "proxy";

/// `RequestOptions::PROXY_TLS`: an array with the TLS settings for the
/// connection to a proxy.
///
/// Its `verify` key takes the values of the `verify` option and applies them
/// to the certificate of the HTTPS proxy of the request. The option has no
/// effect without a proxy that uses TLS. A `verify` other than `true` needs
/// libcurl 8.5.0 for HTTP requests through an HTTPS proxy.
pub const PROXY_TLS: &str = "proxy_tls";

/// `RequestOptions::QUERY`.
pub const QUERY: &str = "query";

/// `RequestOptions::REQUEST_FACTORY`.
pub const REQUEST_FACTORY: &str = "request_factory";

/// `RequestOptions::STREAM_FACTORY`.
pub const STREAM_FACTORY: &str = "stream_factory";

/// `RequestOptions::RESPONSE_FACTORY`.
pub const RESPONSE_FACTORY: &str = "response_factory";

/// `RequestOptions::SINK`.
pub const SINK: &str = "sink";

/// `RequestOptions::SYNCHRONOUS`.
pub const SYNCHRONOUS: &str = "synchronous";

/// `RequestOptions::SSL_KEY`.
pub const SSL_KEY: &str = "ssl_key";

/// `RequestOptions::SSL_KEY_TYPE`.
pub const SSL_KEY_TYPE: &str = "ssl_key_type";

/// `RequestOptions::STREAM`.
pub const STREAM: &str = "stream";

/// `RequestOptions::STREAM_CONTEXT`.
pub const STREAM_CONTEXT: &str = "stream_context";

/// `RequestOptions::VERIFY`.
pub const VERIFY: &str = "verify";

/// `RequestOptions::TIMEOUT`.
pub const TIMEOUT: &str = "timeout";

/// `RequestOptions::READ_TIMEOUT`.
pub const READ_TIMEOUT: &str = "read_timeout";

/// `RequestOptions::RETRIES`.
pub const RETRIES: &str = "retries";

/// `RequestOptions::URI_FACTORY`.
pub const URI_FACTORY: &str = "uri_factory";

/// `RequestOptions::VERSION`.
pub const VERSION: &str = "version";

/// `RequestOptions::FORCE_IP_RESOLVE`.
pub const FORCE_IP_RESOLVE: &str = "force_ip_resolve";
