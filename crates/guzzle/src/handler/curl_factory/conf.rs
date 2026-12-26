//! The part of CurlFactory.php that turns a request and its options into
//! cURL options.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/CurlFactory.php

use std::path::PathBuf;
use std::{fs, mem};

use guzzle_promises::exception::Throws;
use guzzle_psr7::exception::TIMEOUT_EXCEPTION;
use guzzle_psr7::utils::{ascii_to_upper, caseless_equals};
use guzzle_psr7::{Request, diagnostic_value};
use php2rs_compatibility_tools::curl::constants::{
    CURL_HTTP_VERSION_1_0, CURL_HTTP_VERSION_1_1, CURL_HTTP_VERSION_2_0,
    CURL_HTTP_VERSION_2_PRIOR_KNOWLEDGE, CURL_HTTP_VERSION_3, CURL_HTTP_VERSION_3ONLY,
    CURL_IPRESOLVE_V4, CURL_IPRESOLVE_V6, CURL_SSLVERSION_DEFAULT, CURL_SSLVERSION_MAX_TLSv1_0,
    CURL_SSLVERSION_MAX_TLSv1_1, CURL_SSLVERSION_MAX_TLSv1_2, CURL_SSLVERSION_MAX_TLSv1_3,
    CURL_SSLVERSION_TLSv1_0, CURL_SSLVERSION_TLSv1_1, CURL_SSLVERSION_TLSv1_2,
    CURL_SSLVERSION_TLSv1_3, CURLOPT_CAINFO, CURLOPT_CAPATH, CURLOPT_CONNECTTIMEOUT_MS,
    CURLOPT_CUSTOMREQUEST, CURLOPT_ENCODING, CURLOPT_HEADER, CURLOPT_HTTP_VERSION,
    CURLOPT_HTTPHEADER, CURLOPT_INFILESIZE, CURLOPT_IPRESOLVE, CURLOPT_KEYPASSWD, CURLOPT_NOBODY,
    CURLOPT_NOPROGRESS, CURLOPT_NOPROXY, CURLOPT_NOSIGNAL, CURLOPT_PIPEWAIT, CURLOPT_POSTFIELDS,
    CURLOPT_PROTOCOLS, CURLOPT_PROTOCOLS_STR, CURLOPT_PROXY, CURLOPT_PROXY_CAINFO,
    CURLOPT_PROXY_CAPATH, CURLOPT_PROXY_SSL_VERIFYHOST, CURLOPT_PROXY_SSL_VERIFYPEER,
    CURLOPT_READFUNCTION, CURLOPT_RETURNTRANSFER, CURLOPT_SSL_EC_CURVES, CURLOPT_SSL_OPTIONS,
    CURLOPT_SSL_VERIFYHOST, CURLOPT_SSL_VERIFYPEER, CURLOPT_SSLCERT, CURLOPT_SSLCERTTYPE,
    CURLOPT_SSLKEY, CURLOPT_SSLKEYTYPE, CURLOPT_SSLVERSION, CURLOPT_STDERR, CURLOPT_TIMEOUT_MS,
    CURLOPT_UPLOAD, CURLOPT_URL, CURLOPT_VERBOSE, CURLOPT_WRITEFUNCTION, CURLOPT_XFERINFOFUNCTION,
    CURLPROTO_HTTP, CURLPROTO_HTTPS,
};
use php2rs_compatibility_tools::value::numeric::int_cast;
use php2rs_compatibility_tools::value::path::{pathinfo_extension, to_path};
use php2rs_compatibility_tools::value::string::trim;
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Value};
use psr_http_message::{MessageInterface as _, RequestInterface as _};

use super::callbacks;
use super::finish::caught;
use super::proxy::{self, request_error};
use crate::exception::{TransferClass, TransferException, instance_of, invalid_argument};
use crate::handler::easy_handle::EasyRef;
use crate::handler::proxy_tls::Verify;
use crate::handler::request_framing::RequestFraming;
use crate::handler::{
    curl_version, debug_resource, protocols, proxy_env, proxy_tls, timeout, tls_groups, tls_version,
};
use crate::php::{get, is_callable, isset};
use crate::{multiplexing, proxy_options, request_options};

/// Milliseconds before a connection attempt ends, instead of libcurl's 300
/// seconds.
const DEFAULT_CONNECT_TIMEOUT_MS: i64 = 60_000;
/// libcurl takes 0 for its own default, so no timeout is the largest value
/// of a 32-bit long.
const CONNECT_TIMEOUT_DISABLED_MS: i64 = 2_147_483_647;
/// libcurl's `CURLSSLOPT_EARLYDATA`.
const CURLSSLOPT_EARLYDATA: i64 = 64;

fn invalid(message: impl Into<PhpString>) -> Value {
    invalid_argument(message, 0, None)
}

/// `$options[$name]`, when it is set and not null.
fn set<'a>(options: &'a PhpArray, name: &str) -> Option<&'a Value> {
    get(options, name).filter(|value| !matches!(value, Value::Null))
}

/// Whether a `multiplex` mode must not fall back to a connection of its
/// own.
pub fn is_required(multiplex: &str) -> bool {
    [multiplexing::REQUIRE_EAGER, multiplexing::REQUIRE_WAIT].contains(&multiplex)
}

/// `normalizeMultiplex($options)`.
pub fn normalize_multiplex(options: &PhpArray) -> Throws<&'static str> {
    let Some(value) = set(options, "multiplex") else {
        return Ok(multiplexing::WAIT);
    };
    let modes = [
        multiplexing::NONE,
        multiplexing::EAGER,
        multiplexing::WAIT,
        multiplexing::REQUIRE_EAGER,
        multiplexing::REQUIRE_WAIT,
    ];
    let mode = modes
        .into_iter()
        .find(|mode| matches!(value, Value::String(value) if value.as_bytes() == mode.as_bytes()));
    mode.ok_or_else(|| {
        invalid(format!(
            "The \"multiplex\" option must be null or a GuzzleHttp\\Multiplexing::* constant; \
             received {}.",
            value.debug_type()
        ))
    })
}

/// The cURL options of one request while they are put together.
#[derive(Debug)]
pub struct Conf {
    /// `$conf`.
    pub options: PhpArray,
    /// `$conf['_headers']`.
    headers: Vec<(PhpString, Vec<PhpString>)>,
}

impl Conf {
    fn set(&mut self, option: i64, value: impl Into<Value>) {
        self.options.insert(Key::Int(option), value.into());
    }

    fn unset(&mut self, option: i64) {
        let _ = self.options.remove(&Key::Int(option));
    }

    /// `$conf[CURLOPT_HTTPHEADER][] = $line`.
    fn push_header(&mut self, line: impl Into<PhpString>) {
        let line = Value::String(line.into());
        let key = Key::Int(CURLOPT_HTTPHEADER);
        if let Some(Value::Array(lines)) = self.options.get_mut(&key) {
            let _ = lines.push(line);
        } else {
            let lines = PhpArray::list([line]);
            self.options.insert(key, Value::Array(lines));
        }
    }

    /// `removeHeader($name, $conf)`.
    fn remove_header(&mut self, name: &[u8]) {
        self.headers
            .retain(|(other, _)| !caseless_equals(other.as_bytes(), name));
    }

    /// `getDefaultConf($easy)`.
    pub fn new(request: &Request, options: &PhpArray) -> Throws<Self> {
        let uri = request.get_uri();
        let protocols = match set(options, "protocols") {
            Some(protocols) => protocols::normalize(protocols)?,
            None => PhpArray::list(["http", "https"].map(Value::from)),
        };
        let protocols: Vec<_> = protocols
            .values()
            .filter_map(Value::to_php_string)
            .collect();
        let scheme = uri.get_scheme();
        if !protocols.contains(&scheme) {
            let scheme = diagnostic_value::escape(scheme.as_bytes());
            let message =
                format!("The scheme \"{scheme}\" is not allowed by the protocols request option.");
            return Err(request_error(message, request));
        }
        if uri.get_host().is_empty() {
            return Err(request_error(super::NO_HOST, request));
        }

        let mut conf = Self {
            options: PhpArray::new(),
            headers: request.get_headers(),
        };
        conf.set(CURLOPT_CUSTOMREQUEST, request.get_method());
        conf.set(CURLOPT_URL, uri.with_fragment(b"").to_php_string());
        conf.set(CURLOPT_RETURNTRANSFER, false);
        conf.set(CURLOPT_HEADER, false);
        conf.set(CURLOPT_CONNECTTIMEOUT_MS, DEFAULT_CONNECT_TIMEOUT_MS);
        if curl_version::supports_protocols_str() {
            let names: Vec<_> = protocols.iter().map(PhpString::as_bytes).collect();
            conf.set(
                CURLOPT_PROTOCOLS_STR,
                PhpString::from(names.join(&b","[..])),
            );
        } else {
            let mask = protocols
                .iter()
                .fold(0, |mask, name| match name.as_bytes() {
                    b"http" => mask | CURLPROTO_HTTP,
                    b"https" => mask | CURLPROTO_HTTPS,
                    _ => mask,
                });
            conf.set(CURLOPT_PROTOCOLS, mask);
        }

        let multiplex = normalize_multiplex(options)?;
        let version = http_version(request, options, multiplex)?;
        conf.set(CURLOPT_HTTP_VERSION, version);
        let is_multiplexed = [
            CURL_HTTP_VERSION_2_0,
            CURL_HTTP_VERSION_2_PRIOR_KNOWLEDGE,
            CURL_HTTP_VERSION_3,
            CURL_HTTP_VERSION_3ONLY,
        ]
        .contains(&version);
        if [multiplexing::WAIT, multiplexing::REQUIRE_WAIT].contains(&multiplex)
            && curl_version::supports_multiplex()
            && is_multiplexed
        {
            // Wait until a connection in progress to the same origin shows
            // whether it can be shared, instead of opening another one
            conf.set(CURLOPT_PIPEWAIT, true);
        }
        Ok(conf)
    }

    /// `applyMethod($easy, $conf, $framing)`.
    pub fn apply_method(&mut self, easy: &EasyRef, framing: &RequestFraming) -> Throws<()> {
        let request = &framing.request;
        if request.get_method().as_bytes() != b"HEAD" {
            if framing.body_size != Some(0) && framing.content_length != Some(0) {
                self.apply_body(easy, framing)?;
            }
            return Ok(());
        }

        // libcurl ends at the headers of a HEAD response only with
        // CURLOPT_NOBODY, which also sends no request body
        self.set(CURLOPT_CUSTOMREQUEST, Value::Null);
        self.set(CURLOPT_NOBODY, true);
        let header = |name: &[u8]| request.get_header_line(name);
        if trim(header(b"Content-Length").as_bytes()) != b"0" {
            self.remove_header(b"Content-Length");
        }
        self.remove_header(b"Transfer-Encoding");
        if caseless_equals(trim(header(b"Expect").as_bytes()), b"100-continue") {
            self.remove_header(b"Expect");
        }
        Ok(())
    }

    /// `applyBody($easy, $conf, $framing)`: the body as a string when it is
    /// smaller than 1 MB or the option says so, else as an upload.
    fn apply_body(&mut self, easy: &EasyRef, framing: &RequestFraming) -> Throws<()> {
        let request = &framing.request;
        let as_string = {
            let mut easy = easy.lock();
            easy.sends_body = true;
            get(&easy.options, "_body_as_string").is_some_and(Value::is_truthy)
        };
        if as_string || framing.body_size.is_some_and(|size| size < 1_000_000) {
            self.set(CURLOPT_POSTFIELDS, framing.materialize()?);
            self.remove_header(b"Content-Length");
            self.remove_header(b"Transfer-Encoding");
        } else {
            self.set(CURLOPT_UPLOAD, true);
            if let Some(length) = framing.content_length {
                // cURL writes the header itself, from the size of the upload
                self.remove_header(b"Content-Length");
                if cfg!(windows) && length > i64::from(i32::MAX) {
                    let message = "Content-Length exceeds the maximum cURL upload size supported \
                                   by this PHP build";
                    return Err(request_error(message, request));
                }
                self.set(CURLOPT_INFILESIZE, length);
            }
            let body = request.get_body();
            if body.is_seekable()
                && let Err(thrown) = body.rewind()
            {
                let (message, previous) = caught(thrown, "Failed to rewind the request body")?;
                let message = if instance_of(&previous, TIMEOUT_EXCEPTION) {
                    PhpString::from("Timed out while rewinding the request body")
                } else {
                    message
                };
                let class = TransferClass::Request;
                let request = request.clone();
                let error = TransferException::new(class, message, request, 0, Some(previous));
                return Err(error.into_value());
            }
            let read = callbacks::read_body(easy, body, framing.content_length);
            self.set(CURLOPT_READFUNCTION, read);
        }

        // Keep cURL from adding these
        for name in ["Expect", "Content-Type"] {
            if !request.has_header(name.as_bytes()) {
                self.push_header(format!("{name}:"));
            }
        }
        Ok(())
    }

    /// `applyHeaders($easy, $conf)`.
    pub fn apply_headers(&mut self, request: &Request) -> Throws<()> {
        for (name, values) in mem::take(&mut self.headers) {
            // This one is for the proxy only
            if caseless_equals(name.as_bytes(), b"Proxy-Authorization") {
                continue;
            }
            for value in values {
                let field = [name.as_bytes(), value.as_bytes()].concat();
                if field.contains(&0) {
                    let message = "Request header fields must not contain a NUL byte.";
                    return Err(request_error(message, request));
                }
                // normalize_header_lines() refuses a line break
                let has_line_break = field.iter().any(|b| matches!(b, b'\r' | b'\n'));
                if !has_line_break && !super::is_token(name.as_bytes()) {
                    let message = "Request header names must be valid HTTP tokens.";
                    return Err(request_error(message, request));
                }
                // cURL has a form of its own for empty headers
                self.push_header(if value.is_empty() {
                    [name.as_bytes(), b";"].concat()
                } else {
                    [name.as_bytes(), b": ", value.as_bytes()].concat()
                });
            }
        }
        if !request.has_header(b"Accept") {
            self.push_header("Accept:");
        }
        Ok(())
    }

    /// `applyHandlerOptions($easy, $conf)`.
    pub fn apply_handler_options(
        &mut self,
        easy: &EasyRef,
        request: &Request,
        options: &PhpArray,
    ) -> Throws<()> {
        self.apply_verify(options)?;
        self.apply_decode_content(request, options);

        let sink = super::sink::create(request, options)?;
        easy.lock().sink = Some(sink.clone());
        self.set(CURLOPT_WRITEFUNCTION, callbacks::write_body(easy, sink));

        self.apply_timeouts(options)?;

        // Always set, so that libcurl does not read the environment itself
        let proxy_option = get(options, "proxy").unwrap_or(&Value::Null);
        let selection = proxy_env::resolve_proxy_selection(&*request.get_uri(), proxy_option)?;
        if let Some(selected) = selection.get_proxy() {
            proxy::assert_supported(Some(selected), request)?;
            self.set(CURLOPT_PROXY, selected.clone());
            self.set(CURLOPT_NOPROXY, "");
        } else {
            self.set(CURLOPT_PROXY, "");
            let no_proxy = if selection.is_bypassed() { "*" } else { "" };
            self.set(CURLOPT_NOPROXY, no_proxy);
        }

        self.apply_proxy_tls(request, options)?;
        self.apply_tls_groups(request, options)?;
        self.apply_tls_version_range(request, options)?;
        self.apply_certificate(options)?;
        self.apply_key(options)?;

        let progress = set(options, "progress");
        if progress.is_some_and(|progress| !is_callable(progress)) {
            return Err(invalid("progress client option must be callable"));
        }
        let reads_body = self.options.contains_key(&Key::Int(CURLOPT_READFUNCTION));
        if progress.is_some() || reads_body {
            self.set(CURLOPT_NOPROGRESS, false);
            let progress = callbacks::progress(easy, progress.cloned());
            self.set(CURLOPT_XFERINFOFUNCTION, progress);
        }

        if let Some(debug) = get(options, "debug").filter(|debug| debug.is_truthy()) {
            self.set(CURLOPT_STDERR, debug_resource::from(Some(debug)));
            self.set(CURLOPT_VERBOSE, true);
        }
        Ok(())
    }

    fn apply_verify(&mut self, options: &PhpArray) -> Throws<()> {
        let Some(verify) = set(options, "verify") else {
            return Ok(());
        };
        if matches!(verify, Value::Bool(false)) {
            self.unset(CURLOPT_CAINFO);
            self.set(CURLOPT_SSL_VERIFYHOST, 0);
            self.set(CURLOPT_SSL_VERIFYPEER, false);
            return Ok(());
        }
        self.set(CURLOPT_SSL_VERIFYHOST, 2);
        self.set(CURLOPT_SSL_VERIFYPEER, true);
        if let Value::String(file) = verify {
            let path = ca_path(file)?;
            let is_directory =
                path.is_dir() || fs::read_link(&path).is_ok_and(|target| target.is_dir());
            let option = if is_directory {
                CURLOPT_CAPATH
            } else {
                CURLOPT_CAINFO
            };
            self.set(option, file.clone());
        }
        Ok(())
    }

    /// `applyProxyTls($easy, $conf)`: libcurl uses the proxy's TLS options
    /// for the connection to an HTTPS proxy only.
    fn apply_proxy_tls(&mut self, request: &Request, options: &PhpArray) -> Throws<()> {
        let Some(proxy_tls) = set(options, request_options::PROXY_TLS) else {
            return Ok(());
        };
        let Some(verify) = proxy_tls::verify(proxy_tls)? else {
            return Ok(());
        };
        let Some(proxy) = proxy::effective(&self.options) else {
            return Ok(());
        };
        if proxy_options::proxy_scheme(proxy.as_bytes())?.as_bytes() != b"https" {
            return Ok(());
        }
        // Older libcurl reuses a proxy connection for such a request whatever
        // its TLS settings.
        if verify != Verify::Default
            && !is_https(request)
            && !curl_version::supports_proxy_tls_reuse_matching()
        {
            return Err(request_error(
                "Invalid proxy_tls request option: libcurl 8.5.0 or newer is required for HTTP \
                 requests sent through an HTTPS proxy",
                request,
            ));
        }
        if verify == Verify::Disabled {
            self.set(CURLOPT_PROXY_SSL_VERIFYHOST, 0);
            self.set(CURLOPT_PROXY_SSL_VERIFYPEER, false);
            return Ok(());
        }
        self.set(CURLOPT_PROXY_SSL_VERIFYHOST, 2);
        self.set(CURLOPT_PROXY_SSL_VERIFYPEER, true);
        if let Verify::With(file) = verify {
            let option = if ca_path(file)?.is_dir() {
                CURLOPT_PROXY_CAPATH
            } else {
                CURLOPT_PROXY_CAINFO
            };
            self.set(option, file.clone());
        }
        Ok(())
    }

    fn apply_decode_content(&mut self, request: &Request, options: &PhpArray) {
        let own_encoding = raw_option(options, CURLOPT_ENCODING);
        let decodes = set(options, "decode_content")
            .is_some_and(|decode| !matches!(decode, Value::Bool(false)));
        if own_encoding.is_some_and(|value| !matches!(value, Value::Null)) || !decodes {
            return;
        }
        let accept = request.get_header_line(b"Accept-Encoding");
        // The empty string stands for every decoder libcurl has. It would
        // also send the header, which the caller did not ask for.
        let is_empty = accept.is_empty();
        self.set(CURLOPT_ENCODING, accept);
        if is_empty {
            self.push_header("Accept-Encoding:");
        }
    }

    fn apply_timeouts(&mut self, options: &PhpArray) -> Throws<()> {
        let mut is_short = false;
        if let Some(value) = set(options, "timeout") {
            let timeout = timeout::to_milliseconds(value, "timeout")?;
            is_short = (1..1000).contains(&timeout);
            self.set(CURLOPT_TIMEOUT_MS, timeout);
        }
        if let Some(Value::String(version)) = get(options, "force_ip_resolve") {
            match version.as_bytes() {
                b"v4" => self.set(CURLOPT_IPRESOLVE, CURL_IPRESOLVE_V4),
                b"v6" => self.set(CURLOPT_IPRESOLVE, CURL_IPRESOLVE_V6),
                _ => {}
            }
        }
        if let Some(value) = set(options, "connect_timeout") {
            let timeout = timeout::to_milliseconds(value, "connect_timeout")?;
            is_short |= (1..1000).contains(&timeout);
            let timeout = if timeout > 0 {
                timeout
            } else {
                CONNECT_TIMEOUT_DISABLED_MS
            };
            self.set(CURLOPT_CONNECTTIMEOUT_MS, timeout);
        }
        if is_short && !cfg!(windows) {
            self.set(CURLOPT_NOSIGNAL, true);
        }
        Ok(())
    }

    /// `applyTlsGroups($easy, $conf)`.
    fn apply_tls_groups(&mut self, request: &Request, options: &PhpArray) -> Throws<()> {
        let Some(groups) = set(options, "crypto_groups") else {
            return Ok(());
        };
        let groups = tls_groups::normalize(groups)?;
        tls_groups::assert_range(get(options, "crypto_method_max"))?;

        // A raw value, even null, would replace the groups
        if raw_option(options, CURLOPT_SSL_EC_CURVES).is_some() {
            return Err(invalid(
                "The CURLOPT_SSL_EC_CURVES cURL option cannot be combined with the \
                 \"crypto_groups\" request option.",
            ));
        }
        // Early data goes out before the handshake ends
        let has_early_data = match raw_option(options, CURLOPT_SSL_OPTIONS) {
            None | Some(Value::Null) => false,
            Some(Value::Array(_) | Value::Object(_) | Value::Resource(_)) => true,
            Some(value) => int_cast(value) & CURLSSLOPT_EARLYDATA != 0,
        };
        if has_early_data {
            return Err(invalid(
                "The CURLSSLOPT_EARLYDATA bit of the CURLOPT_SSL_OPTIONS cURL option cannot be \
                 combined with the \"crypto_groups\" request option.",
            ));
        }
        if !is_https(request) {
            return Ok(());
        }
        if !curl_version::supports_tls_groups() {
            return Err(request_error(
                "Invalid crypto_groups request option: TLS groups require PHP 8.2 or newer and \
                 libcurl 7.73.0 or newer built with OpenSSL 1.1.1 or newer",
                request,
            ));
        }
        if version_of(request) == Some(3) && !curl_version::supports_http3_tls_groups() {
            return Err(request_error(
                "Invalid crypto_groups request option: TLS groups require libcurl 8.16.0 or \
                 newer for HTTP/3 requests",
                request,
            ));
        }
        self.set(CURLOPT_SSL_EC_CURVES, groups.join(":"));
        Ok(())
    }

    /// `applyTlsVersionRange($easy, $conf)`.
    fn apply_tls_version_range(&mut self, request: &Request, options: &PhpArray) -> Throws<()> {
        const TLS_1_2: Value = Value::Int(tls_version::STREAM_CRYPTO_METHOD_TLSV1_2_CLIENT);
        const TLS_1_3: Value = Value::Int(tls_version::STREAM_CRYPTO_METHOD_TLSV1_3_CLIENT);
        let mut min = set(options, "crypto_method").cloned();
        let max = set(options, "crypto_method_max");
        if min.is_none() && is_https(request) {
            min = Some(TLS_1_2);
        }
        // TLS 1.2 and older can do a handshake without a group
        if isset(options, "crypto_groups")
            && is_https(request)
            && let Some(method) = &min
            && tls_version::ordinal("crypto_method", method)? < 13
        {
            min = Some(TLS_1_3);
        }
        if min.is_none() && max.is_none() {
            return Ok(());
        }

        if version_of(request).is_some() {
            if let Some(max) = max
                && tls_version::ordinal("crypto_method_max", max)? < 12
            {
                return Err(invalid(
                    "Invalid crypto_method_max request option: HTTP/2 and HTTP/3 require TLS \
                     1.2 or higher",
                ));
            }
            if let Some(method) = &min
                && tls_version::ordinal("crypto_method", method)? < 12
            {
                min = Some(TLS_1_2);
            }
        }
        tls_version::assert_range(min.as_ref(), max)?;

        let lowest = match &min {
            None => CURL_SSLVERSION_DEFAULT,
            Some(method) => match tls_version::ordinal("crypto_method", method)? {
                10 => CURL_SSLVERSION_TLSv1_0,
                11 => CURL_SSLVERSION_TLSv1_1,
                12 => CURL_SSLVERSION_TLSv1_2,
                _ if curl_version::supports_tls13() => CURL_SSLVERSION_TLSv1_3,
                _ => {
                    return Err(request_error(
                        "Invalid crypto_method request option: TLS 1.3 not supported by your \
                         version of cURL",
                        request,
                    ));
                }
            },
        };
        let highest = match max {
            None => 0,
            Some(method) => match tls_version::ordinal("crypto_method_max", method)? {
                10 => CURL_SSLVERSION_MAX_TLSv1_0,
                11 => CURL_SSLVERSION_MAX_TLSv1_1,
                12 => CURL_SSLVERSION_MAX_TLSv1_2,
                _ => CURL_SSLVERSION_MAX_TLSv1_3,
            },
        };
        self.set(CURLOPT_SSLVERSION, lowest | highest);
        Ok(())
    }

    /// The `cert_type` and `cert` options.
    fn apply_certificate(&mut self, options: &PhpArray) -> Throws<()> {
        let has_type = if let Some(kind) = set(options, "cert_type") {
            self.set(CURLOPT_SSLCERTTYPE, normalize_file_type("cert_type", kind)?);
            true
        } else {
            false
        };
        let Some(cert) = set(options, "cert") else {
            return Ok(());
        };
        let (cert, password) = file_and_password("cert", cert)?;
        if let Some(password) = password {
            self.set(CURLOPT_KEYPASSWD, password);
        }
        if !file_exists(&cert) {
            let cert = diagnostic_value::escape(cert.as_bytes());
            return Err(invalid(format!("SSL certificate not found: {cert}")));
        }
        let extension = ascii_to_upper(pathinfo_extension(cert.as_bytes()));
        if !has_type && matches!(extension.as_slice(), b"DER" | b"P12") {
            self.set(CURLOPT_SSLCERTTYPE, PhpString::from(extension));
        }
        self.set(CURLOPT_SSLCERT, cert);
        Ok(())
    }

    /// The `ssl_key_type` and `ssl_key` options.
    fn apply_key(&mut self, options: &PhpArray) -> Throws<()> {
        let mut is_file = true;
        if let Some(kind) = set(options, "ssl_key_type") {
            let kind = normalize_file_type("ssl_key_type", kind)?;
            is_file = !matches!(kind.as_bytes(), b"ENG" | b"PROV");
            self.set(CURLOPT_SSLKEYTYPE, kind);
        }
        let Some(key) = set(options, "ssl_key") else {
            return Ok(());
        };
        let (key, password) = file_and_password("ssl_key", key)?;
        if let Some(password) = password {
            self.set(CURLOPT_KEYPASSWD, password);
        }
        if is_file && !file_exists(&key) {
            let key = diagnostic_value::escape(key.as_bytes());
            return Err(invalid(format!("SSL private key not found: {key}")));
        }
        self.set(CURLOPT_SSLKEY, key);
        Ok(())
    }
}

/// `$options['curl'][$option]`.
fn raw_option(options: &PhpArray, option: i64) -> Option<&Value> {
    match get(options, "curl") {
        Some(Value::Array(raw)) => raw.get(&Key::Int(option)),
        _ => None,
    }
}

fn file_exists(file: &PhpString) -> bool {
    to_path(file.as_bytes()).is_some_and(|path| path.exists())
}

/// The path of a CA file or directory that must exist.
fn ca_path(file: &PhpString) -> Throws<PathBuf> {
    to_path(file.as_bytes())
        .filter(|path| path.exists())
        .ok_or_else(|| {
            let file = diagnostic_value::escape(file.as_bytes());
            invalid(format!("SSL CA bundle not found: {file}"))
        })
}

fn is_https(request: &Request) -> bool {
    request.get_uri().get_scheme().as_bytes() == b"https"
}

/// 2 for a request with HTTP/2 and 3 for one with HTTP/3.
pub fn version_of(request: &Request) -> Option<u8> {
    match request.get_protocol_version().as_bytes() {
        b"2" | b"2.0" => Some(2),
        b"3" | b"3.0" => Some(3),
        _ => None,
    }
}

/// The `CURLOPT_HTTP_VERSION` of `getDefaultConf()`.
fn http_version(request: &Request, options: &PhpArray, multiplex: &str) -> Throws<i64> {
    let is_required = is_required(multiplex);
    let selection = || {
        let proxy = get(options, "proxy").unwrap_or(&Value::Null);
        proxy_env::resolve_proxy_selection(&*request.get_uri(), proxy)
    };
    match version_of(request) {
        Some(3) => {
            let proxy = selection()?;
            if !is_required {
                return Ok(match (proxy.has_proxy(), curl_version::supports_http2()) {
                    (false, _) => CURL_HTTP_VERSION_3,
                    (true, true) => CURL_HTTP_VERSION_2_0,
                    (true, false) => CURL_HTTP_VERSION_1_1,
                });
            }
            proxy::assert_supported(proxy.get_proxy(), request)?;
            if proxy.has_proxy() {
                return Err(request_error(
                    "Required multiplexing cannot be guaranteed for HTTP/3 requests sent \
                     through a proxy.",
                    request,
                ));
            }
            if !curl_version::supports_required_http3_multiplex() {
                return Err(request_error(super::HTTP_3_MULTIPLEX, request));
            }
            Ok(CURL_HTTP_VERSION_3ONLY)
        }
        Some(_) if is_required => {
            // assertRequiredMultiplexSupported($easy)
            if !curl_version::supports_required_http2_multiplex() {
                return Err(request_error(super::HTTP_2_MULTIPLEX, request));
            }
            let proxy = selection()?;
            proxy::assert_supported(proxy.get_proxy(), request)?;
            if !is_https(request) && proxy.has_proxy() {
                return Err(request_error(
                    "Required multiplexing cannot be guaranteed for cleartext requests sent \
                     through a proxy.",
                    request,
                ));
            }
            Ok(CURL_HTTP_VERSION_2_PRIOR_KNOWLEDGE)
        }
        Some(_) => Ok(CURL_HTTP_VERSION_2_0),
        None => {
            let version = request.get_protocol_version();
            if is_required {
                let message = format!(
                    "The \"multiplex\" request option cannot be required for HTTP/{version} \
                     requests; use protocol version 2 or 3."
                );
                return Err(request_error(message, request));
            }
            Ok(if version.as_bytes() == b"1.1" {
                CURL_HTTP_VERSION_1_1
            } else {
                CURL_HTTP_VERSION_1_0
            })
        }
    }
}

/// `normalizeTlsFileType($option, $type)`.
fn normalize_file_type(option: &str, kind: &Value) -> Throws<PhpString> {
    match kind {
        Value::String(kind) if !kind.is_empty() => {
            Ok(PhpString::from(ascii_to_upper(kind.as_bytes())))
        }
        _ => Err(invalid(format!("{option} must be a non-empty string"))),
    }
}

/// The file of a `cert` or `ssl_key` option, and its password when the
/// option is an array of both.
fn file_and_password(option: &str, value: &Value) -> Throws<(PhpString, Option<PhpString>)> {
    let error = || invalid(format!("Invalid {option} request option"));
    match value {
        Value::String(file) => Ok((file.clone(), None)),
        Value::Array(parts) => {
            let Some(Value::String(file)) = parts.get(&Key::Int(0)) else {
                return Err(error());
            };
            match parts.get(&Key::Int(1)) {
                None | Some(Value::Null) => Ok((file.clone(), None)),
                Some(Value::String(password)) => Ok((file.clone(), Some(password.clone()))),
                Some(_) => Err(error()),
            }
        }
        _ => Err(error()),
    }
}
