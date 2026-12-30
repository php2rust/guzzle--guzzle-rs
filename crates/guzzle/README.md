<a href="https://php2rust.io"><img src="https://raw.githubusercontent.com/php2rust/.github/main/php2rust.svg" alt="php2rust — PHP to Rust" width="360" height="88"></a>

[Website](https://php2rust.io) · [All projects](https://github.com/php2rust)

_php2rust is an independent project. It is not affiliated with, or endorsed by, the authors of the original PHP software._

# guzzlehttp/guzzle

A port of `guzzlehttp/guzzle` 8.9.1 (`69dc6662`). MIT; guzzlehttp/guzzle copyright Michael Dowling, Graham Campbell and the
other authors in `LICENSE-UPSTREAM`. Unofficial, not affiliated with
or endorsed by the Guzzle project.

The HTTP client `Client` with its request options, the handler stack and its
middleware (redirect, retry, cookies, Basic and Digest login), the cookie jars,
`Pool`, `MessageFormatter`, and the handlers: `CurlHandler`,
`CurlMultiHandler`, `StreamHandler` and `MockHandler`. `Client::new()` chooses
the handler as upstream does. Handlers, middleware and options are PHP values;
exceptions are PHP objects.

Upstream tests: 2063, of which 1981 are ported and 82 are not applicable. The differences from PHP, with their reasons and tests, are in
[`docs/differences.md`](https://github.com/php2rust/guzzle--guzzle-rs/blob/main/docs/differences.md).
