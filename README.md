<a href="https://php2rust.io"><img src="https://raw.githubusercontent.com/php2rust/.github/main/php2rust.svg" alt="php2rust — PHP to Rust" width="360" height="88"></a>

[Website](https://php2rust.io) · [All projects](https://github.com/php2rust)

_php2rust is an independent project. It is not affiliated with, or endorsed by, the authors of the original PHP software._

# guzzle--guzzle-rs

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

An unofficial Rust port of [guzzlehttp/guzzle](https://github.com/guzzle/guzzle) 8.9.1, the HTTP client. The upstream revision is pinned in `parity/packages.tsv`; `parity/classes/` lists every upstream file and whether it is ported yet.

## Status

| Package | Tests | Ported | n/a | Pending |
|---|---:|---:|---:|---:|
| guzzlehttp/guzzle | 2063 | 1981 | 82 | 0 |
| **Total** | 2063 | 1981 | 82 | 0 |

The crate `php2rs-guzzle-guzzle` (`crates/guzzle`) ports the whole package:

- the exceptions (`TransferException` and its subclasses, as one Rust type
  that knows its class, and `InvalidArgumentException`), `BodySummarizer`
  and `TransferStats`;
- `Client` and its request options, with the choice of the default handler
  and the PSR-17 factory options;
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
- the cURL transport over the curl module of compatibility-tools:
  `CurlFactory`, `CurlHandler`, `CurlMultiHandler`, `CurlShareHandleState`,
  `CurlVersion`, `EasyHandle`, `TlsVersion`, `TlsGroups` and `Timeout`;
- `StreamHandler` over the HTTP stream wrapper of compatibility-tools, with
  `StreamTlsSessionCache`.

Not applicable: tests of functions that PHP 8.4 does not have, tests with a
request of another class, and tests of values that the Rust types do not
permit. `parity/guzzlehttp/guzzle.tsv` has the reason for each test.

### Contract

| PHP | Rust |
|---|---|
| handlers, middleware and callbacks (callables) | `php2rs_compatibility_tools::value::Value` holding a closure (`php2rs_guzzle_guzzle::php::callable`) or an object with `__invoke()` |
| options and configuration arrays | `php2rs_compatibility_tools::value::PhpArray` |
| requests, responses and URIs | `guzzle_psr7` types; `php2rs_guzzle_guzzle::php::{request_value, response_value, uri_value}` make them PHP objects |
| promises | `guzzle_promises::PromiseRef`, fulfilled and rejected with `Value`s |
| exceptions | PHP objects (`Value`); `Result::Err` is a throw |
| `$_SESSION` of `SessionCookieJar` | the `Session` the caller shares with the jar |

The differences from PHP, with their reasons and tests, are in
[docs/differences.md](docs/differences.md).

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

