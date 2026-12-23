# guzzle--guzzle-rs

<a href="https://www.php2rust.io/"><img src="php2rust.svg" alt="php2rust — PHP to Rust" width="360" height="88"></a>

[Website](https://www.php2rust.io/) · [All projects](https://github.com/php2rust)

## Purpose

The main purpose of php2rust is to support the migration of applications
built on PHP's Symfony framework to Rust. The long-term goal is to replace
all non-Rust code in those applications while preserving application behavior.

Dependencies are ported as separate projects to keep the code modular,
reduce complexity, and make each component easier to develop and maintain.

**These ports are migration components, not drop-in replacements for PHP
packages.** They provide building blocks for converting applications to Rust;
they are not intended to be installed in an existing PHP application as
package substitutes. Supported behavior is limited to each project's
documented scope.

An unofficial Rust port of [guzzlehttp/guzzle](https://github.com/guzzle/guzzle) 8.7.0, the HTTP client (the parts symfony/http-client's GuzzleHttpHandler uses). The upstream revision is pinned in `parity/packages.tsv`; `parity/classes/` lists every upstream file and whether it is ported yet.

## Status

| Package | Tests | Ported | n/a | Pending |
|---|---:|---:|---:|---:|
| guzzlehttp/guzzle | 2017 | 1782 | 0 | 235 |
| **Total** | 2017 | 1782 | 0 | 235 |

The crate `guzzle` (`crates/guzzle`) ports the package in steps. Ported now:

- the exceptions (`TransferException` and its subclasses, as one Rust type
  that knows its class, and `InvalidArgumentException`), `BodySummarizer`
  and `TransferStats`;
- `Client` and its request options, with the handler given in the
  configuration;
- `HandlerStack`, `Middleware` and the prepare body,
  redirect, retry and auth (Basic and Digest) middleware;
- `MockHandler`, the cookie jars, and `HeaderProcessor`, `RequestFraming`
  and `Clock`;
- the checks and choices every transport makes: `ProxyOptions`,
  `ProxySelection`, `ProxyEnv`, `Env`, `HostValidator`, `HostIdentity`,
  `Protocols` and `UriDiagnostic`;
- `Pool`, `MessageFormatter`, `Idn` and `Utils`;
- the streams of response bodies: `ChunkedBodyStream`,
  `DeadlineSourceStream`, `DeclaredLengthStream`, `EncodedBodyStream`,
  `InflateBodyStream`, `TransportStream` and `TransferByteCounter`;
- the cURL transport over compatibility-tools' `php2rust-curl`:
  `CurlFactory`, `CurlHandler`, `CurlMultiHandler`, `CurlShareHandleState`,
  `CurlVersion`, `EasyHandle`, `TlsVersion`, `TlsGroups` and `Timeout`;
- the PHP stream transport over compatibility-tools' `php2rust-http-stream`:
  `StreamHandler` and `StreamTlsSessionCache`.

Pending: the choice of the default handler. Of the `StreamHandler` and
`StreamTlsSessionCache` tests, these stay pending: the ones that need PHP
8.6 (the OpenSSL session API, structured stream errors), a TLS test server,
PSR-17 spy factories as PHP objects, requests of a custom
`RequestInterface` class, Fibers, `fgets()`, or `disable_functions`.

### Contract

| PHP | Rust |
|---|---|
| handlers, middleware and callbacks (callables) | `php_value::Value` holding a closure (`guzzle::php::callable`) or an object with `__invoke()` |
| options and configuration arrays | `php_value::PhpArray` |
| requests, responses and URIs | `guzzle_psr7` types; `guzzle::php::{request_value, response_value, uri_value}` make them PHP objects |
| promises | `guzzle_promises::PromiseRef`, fulfilled and rejected with `Value`s |
| exceptions | PHP objects (`Value`); `Result::Err` is a throw |
| `$_SESSION` of `SessionCookieJar` | the `Session` the caller shares with the jar |

### Known differences

- `new Client()` without a `handler` throws: the choice of the default
  handler is not ported yet. Give a handler, or a factory for it with
  `Utils::setDefaultHandlerFactory()`.
- NTLM needs a build setting in the root workspace of the application, as in
  this repository's `.cargo/config.toml`; see the README of `php2rust-curl`.
- As on PHP 8.4, there are no persistent cURL share handles.
- A `CurlMultiHandler` that is dropped while promises of its transfers are
  still in use lives until they are gone.
- `Middleware::log()` gives the logger text: bytes of the message that are
  not UTF-8 become U+FFFD.
- The PSR-17 factory options accept no object yet, as guzzle-psr7 has no
  factories as PHP objects: its `HttpFactory` is always used, another
  factory throws a `LogicException`, and `getConfig()` does not list the
  default factories.
- `idn_conversion` uses php2rust-intl's `idn_to_ascii()`, whose README
  names its few differences from ICU 72.1.
- An exception that a callable of a `Pool` throws arrives as a copy of the
  object, without its request and response.
- A `MultipartStream` given as the body gets no `Content-Type`; the
  `multipart` option sets it. An `\Iterator` cannot be a body.
- Function names and `[$object, 'method']` arrays are not callable.
- An exception thrown by a stream arrives as a copy of the object: its
  class, message, code and previous exceptions are the same.
- A cookie's `Expires` text that PHP's `strtotime()` reads but
  compatibility-tools' does not is dropped without an error, so the cookie
  does not expire. For example, `new SetCookie(['Expires' => 'November 20,
  1984'])` has expired in PHP; here `get_expires()` is `None` and
  `is_expired()` is `false`. The usual HTTP date formats and `Max-Age`
  work.
- `Env` and `ProxyEnv` read the variables of the process only, as PHP's
  command line does; there is no `$_SERVER` of a web request to prefer.
- `detach()` of an `InflateBodyStream`, and of a `ChunkedBodyStream` before
  its end, gives no resource: php-value has neither resources over a
  stream object nor the `dechunk` filter.
- `unserialize()` of a handler stack or a cookie jar is not refused with
  upstream's exception.
- The ini settings the `StreamHandler` reads (`user_agent`, `from`,
  `default_socket_timeout`, `openssl.cafile` and `openssl.capath`) are
  php2rust-http-stream's `ini()` and `set_ini()`, which hold them per
  thread. `html_errors` is not a setting: messages are plain text.
- As on PHP 8.4, the `StreamHandler` shares no TLS sessions: a required
  `transport_sharing` is refused.
- TLS of the `StreamHandler` is rustls through php2rust-http-stream, whose
  README lists where it is stricter than OpenSSL, for example X.509 v1
  server certificates are refused.

## Checks

There is no hosted CI. Run every gate locally, from any directory:

```sh
python scripts/port_check.py
```

It runs `cargo +nightly fmt --check` (rustfmt.toml has nightly-only options),
clippy with `-D warnings` (the workspace has no optional features, so
this covers `--all-features`), `cargo test --workspace --all-features`,
the script tests and the sources, parity and classes checks.
It reuses `dev_check.py full`, which runs the same with
the pinned toolchain's `cargo fmt`. Every check runs even after a
failure; the failures are listed at the end.

The handler tests run against an HTTP server in Rust (`tests/server`) in
place of upstream's node.js script (guzzlehttp/test-server), each on its own
port. `server_test` compares its answers with those of the real script,
recorded with node 24.

Not affiliated with or endorsed by the Guzzle project. See LICENSE and LICENSE-UPSTREAM for copyright and license notices.

