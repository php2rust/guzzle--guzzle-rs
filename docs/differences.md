# Differences from PHP

This is the list of the known differences between `php2rs-guzzle-guzzle` and `guzzlehttp/guzzle` 8.8.1.
Each one has its reason, and the test that fixes the behaviour of the port.
"Types" in the last column means that the compiler enforces it.

Review: the list was made from the source, the notes and the tests of the port on
2026-12-26. It waits for the approval of the owner.

| No. | In PHP | In this port | Reason | Test |
|---|---|---|---|---|
| 1 | A handler, a middleware and a client accept a request of any class that implements `RequestInterface`. | The request is always the `Request` of guzzle-psr7. This class refuses a bad method, header or protocol version when it is made, so a handler never gets one. | A request is a Rust value. 19 upstream tests with a custom request class are n/a. | Types |
| 2 | The name of a function (`'strlen'`) and `[$object, 'method']` are callables. | Only a closure and an object with `__invoke()` are callables. | The port has no table of PHP functions. 2 upstream tests of `HandlerStack::remove()` are n/a. | `handler_stack_test.rs` |
| 3 | `CURLOPT_SEEKFUNCTION`, persistent share handles, structured stream errors and the TLS session API are used on the PHP versions that have them. | They are never used. `persistent_prefer` works as `handler_prefer`, and `persistent_require` throws. The stream handler does not reuse TLS sessions. | The port follows PHP 8.4, which does not have them. Upstream skips its tests of them on PHP 8.4. | `handler/curl_share_handle_state_test.rs`, `utils_test.rs` |
| 4 | `detach()` of a `ChunkedBodyStream` that is not read to its end gives the connection itself, with the `dechunk` filter of PHP on it. `detach()` of an `InflateBodyStream` gives a resource with a zlib filter. | Both give a resource that reads through the decoder of Guzzle. The bytes are the same, but it is another resource. For a compressed body it is a user stream, with other metadata. | The port has no stream filters. | `handler/chunked_body_stream_test.rs`, `handler/inflate_body_stream_test.rs` |
| 5 | The functions of the curl extension and `allow_url_fopen` can be missing. | They are always there, so the checks for them are left out. | They are part of the port. | `utils_test.rs` |
| 6 | An exception that a callable of a `Pool`, or a stream, throws arrives as the same object. | A copy arrives, with the same class, message, code and previous exceptions, but without the request and the response. | An iterator and a stream of the port throw a value, not a PHP object. | None |
| 7 | `isSeekable()` of a body can throw. | It cannot. | The method of the PSR-7 trait has no `Result`. 1 upstream test is n/a. | Types |
| 8 | `Env` and `ProxyEnv` read `$_SERVER` first, then the environment of the process. | They read the environment of the process only. | Rust has no superglobals. On the command line, the two are the same. | `proxy_env_test.rs` |
| 9 | `SessionCookieJar` uses `$_SESSION`. | The caller shares a `Session` with the jar. | Rust has no superglobals. | `cookie/session_cookie_jar_test.rs` |
| 10 | A cookie with an `Expires` text such as `10:00 PM`, `10th November 2024` or `2021-W05` expires. | The text is dropped without an error, and the cookie does not expire. | `strtotime()` of compatibility-tools does not read these three rare forms (issue 14). | None |
| 11 | `Middleware::log()` gives the bytes of the message to the logger. | Bytes that are not UTF-8 become U+FFFD. | A PSR-3 message is text in Rust. | None |
| 12 | The garbage collector ends a `CurlMultiHandler` that has no more users while its transfers run. | The handler lives until its promises are settled or gone, or until `close()`. | Rust has no garbage collector for objects that refer to each other. | `handler/curl_multi_handler_test/close.rs` |
| 13 | Two transfers can run in Fibers and stop in a callback. | There are no Fibers. A second thread can run a second transfer. | Rust has no Fibers. 2 upstream tests are n/a. | None |
| 14 | `unserialize()` finds each class of Guzzle, and the class throws. | `unserialize()` knows only the classes in its table. `non_serializable_trait::allow_classes()` adds the classes of Guzzle, which then throw the same exception. | The port of `unserialize()` never makes an object of a class that the caller did not allow. | `support.rs::assert_never_unserialized` |
| 15 | NTLM works if libcurl has it. | An application must set `CFLAGS` as in `.cargo/config.toml` of this repository. Without it, `CURLAUTH_NTLM` is refused. | The build of the bundled libcurl does not turn NTLM on. | `handler/curl_factory_test/http_version.rs` |
| 16 | An argument of a wrong type gives an exception. | It does not compile. | Rust types. 3 upstream tests are n/a. | Types |

The differences of the parts below Guzzle are in the documents of those parts:

- [guzzlehttp/psr7](https://github.com/php2rust/guzzle--psr7-rs/blob/main/docs/differences.md);
- [guzzlehttp/promises](https://github.com/php2rust/guzzle--promises-rs/blob/main/docs/differences.md);
- [the curl extension](https://github.com/php2rust/compatibility-tools/blob/main/crates/php2rs-compatibility-tools/docs/curl.md);
- [the HTTP stream wrapper](https://github.com/php2rust/compatibility-tools/blob/main/crates/php2rs-compatibility-tools/docs/http-stream.md);
- [`idn_to_ascii()`](https://github.com/php2rust/compatibility-tools/blob/main/crates/php2rs-compatibility-tools/docs/intl.md).
