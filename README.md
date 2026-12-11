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
| guzzlehttp/guzzle | 2017 | 19 | 0 | 1998 |
| **Total** | 2017 | 19 | 0 | 1998 |

The crate `guzzle` (`crates/guzzle`) ports the parts that
symfony/http-client's `GuzzleHttpHandler` uses, in steps. Ported now: the
exceptions (`TransferException` and its subclasses, as one Rust type that
knows its class, and `InvalidArgumentException`) and `TransferStats`.
Exceptions are PHP objects (`php_value::Value`), as promises are rejected
with them. Requests and responses are the types of the `guzzle-psr7`
crate. `RequestException::create()` is pending: it needs `BodySummarizer`
and guzzlehttp/psr7's `Message::bodySummary()`.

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

Not affiliated with or endorsed by the Guzzle project. See LICENSE and LICENSE-UPSTREAM for copyright and license notices.

