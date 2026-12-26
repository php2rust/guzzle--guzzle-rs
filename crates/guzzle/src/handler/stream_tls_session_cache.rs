//! Port of Handler/StreamTlsSessionCache.php: the identity of a TLS session
//! that the stream handler may resume, and the checks of the contexts that
//! may share one.
//!
//! The sessions themselves need PHP 8.6's `Openssl\Session`, which PHP 8.4
//! and php2rust-http-stream do not have: [`StreamTlsSessionCache::is_supported`]
//! is `false`, so `find()` and `store()` are left out, as no session can
//! reach them. The pure parts (keys, context checks, lifetimes) are here.
//!
//! Upstream: guzzlehttp/guzzle src/Handler/StreamTlsSessionCache.php

use std::{env, fs};

use guzzle_promises::exception::Throws;
use guzzle_psr7::{diagnostic_value, rfc3986};
use php2rs_compatibility_tools::hash::Output;
use php2rs_compatibility_tools::value::path::{from_path, to_path};
use php2rs_compatibility_tools::value::serialize::serialize;
use php2rs_compatibility_tools::value::{Key, PhpArray, PhpString, Value};
use php2rs_compatibility_tools::{
    hash as php_hash, http_stream as php_http_stream, value as php_value,
};

use crate::exception::invalid_argument;
use crate::host_identity;
use crate::php::{from_thrown, get};

/// The PHP version the behaviour comes from, `PHP_VERSION_ID`.
const PHP_VERSION_ID: i64 = 80427;

/// TLS 1.3 tickets live at most as long as RFC 8446 allows.
const MAX_TLS13_LIFETIME: i64 = 604_800;
/// Every session before TLS 1.3 has libcurl's one-day cap.
const MAX_PRE_TLS13_LIFETIME: i64 = 86_400;

const USER_MANAGED_SESSION_OPTIONS: [&str; 9] = [
    "session_cache",
    "session_cache_size",
    "session_data",
    "session_get_cb",
    "session_id_context",
    "session_new_cb",
    "session_remove_cb",
    "session_stream",
    "session_timeout",
];

const USER_MANAGED_PSK_OPTIONS: [&str; 2] = ["psk_client_cb", "psk_server_cb"];

/// Early data (0-RTT) is never shared: a resumed session would send the
/// replayable payload ahead of the request.
const USER_MANAGED_EARLY_DATA_OPTIONS: [&str; 3] =
    ["early_data", "early_data_cb", "max_early_data"];

/// Options of files and paths, whose contents can change outside the
/// handler.
const PATH_OPTIONS: [&str; 6] = [
    "SNI_server_certs",
    "cafile",
    "capath",
    "dh_param",
    "local_cert",
    "local_pk",
];

const CERT_CAPTURE_OPTIONS: [&str; 2] = ["capture_peer_cert", "capture_peer_cert_chain"];

/// Custom scalar options that are safe in the identity.
const CUSTOM_SCALAR_KEYABLE_OPTIONS: [&str; 13] = [
    "SNI_enabled",
    "allow_self_signed",
    "alpn_protocols",
    "ciphers",
    "crypto_method",
    "disable_compression",
    "max_proto_version",
    "min_proto_version",
    "peer_name",
    "security_level",
    "verify_depth",
    "verify_peer",
    "verify_peer_name",
];

const INVALID_PEER_FINGERPRINT_REASON: &str = "the SSL context option \"peer_fingerprint\" must \
     be a string or a non-empty, flat array with string algorithm names and string fingerprints.";

/// `GuzzleHttp\Handler\StreamTlsSessionCache`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamTlsSessionCache {
    max_keys: i64,
}

impl StreamTlsSessionCache {
    /// `GuzzleHttp\Handler\StreamTlsSessionCache`.
    pub const CLASS: &'static str = "GuzzleHttp\\Handler\\StreamTlsSessionCache";

    /// `StreamTlsSessionCache::MAX_SESSIONS_PER_KEY`.
    pub const MAX_SESSIONS_PER_KEY: i64 = 2;

    /// `new StreamTlsSessionCache($maxKeys)`.
    ///
    /// # Errors
    ///
    /// The `InvalidArgumentException` for fewer than one key.
    pub fn new(max_keys: i64) -> Throws<Self> {
        if max_keys < 1 {
            let message = "maxKeys must be a positive integer.";
            return Err(invalid_argument(message, 0, None));
        }
        Ok(Self { max_keys })
    }

    /// `$maxKeys`.
    pub const fn max_keys(&self) -> i64 {
        self.max_keys
    }

    /// `StreamTlsSessionCache::isSupported()`: PHP 8.6's session API, which
    /// is not there.
    pub const fn is_supported() -> bool {
        false
    }

    /// `StreamTlsSessionCache::unsupportedContextReason($ssl, $customSsl)`:
    /// why the context cannot share sessions, or `None`.
    pub fn unsupported_context_reason(ssl: &PhpArray, custom_ssl: &PhpArray) -> Option<String> {
        for key in custom_ssl.keys() {
            let name = key.bytes();
            let known = [
                CUSTOM_SCALAR_KEYABLE_OPTIONS.as_slice(),
                &PATH_OPTIONS,
                &USER_MANAGED_SESSION_OPTIONS,
                &USER_MANAGED_PSK_OPTIONS,
                &USER_MANAGED_EARLY_DATA_OPTIONS,
                &CERT_CAPTURE_OPTIONS,
                &["no_ticket", "peer_fingerprint"],
            ]
            .iter()
            .any(|options| is_in(options, &name));
            if !known {
                return Some(format!(
                    "the custom SSL context option \"{}\" is not known to be safe for TLS \
                     session sharing.",
                    diagnostic_value::escape(&name)
                ));
            }
        }

        for (key, value) in ssl.iter() {
            let name = key.bytes();
            if let Some(reason) = unsupported_value_reason(&name, value) {
                return Some(reason);
            }
        }
        None
    }

    /// `StreamTlsSessionCache::peerKey($host, $port, $ssl)`: the hash of the
    /// peer and every TLS parameter but the secrets.
    ///
    /// # Errors
    ///
    /// The `InvalidArgumentException` for a host or peer name that is not an
    /// RFC 3986 host, and for a value that cannot be in the identity.
    pub fn peer_key(host: &[u8], port: Option<i64>, ssl: &PhpArray) -> Throws<String> {
        let mut peer = PhpArray::new();
        peer.insert("host", Value::from(PhpString::from(canonical_host(host)?)));
        peer.insert("port", port.map_or(Value::Null, Value::Int));

        let mut identity = PhpArray::new();
        identity.insert("schema", Value::from("guzzle-stream-tls-session-v1"));
        identity.insert("runtime", Value::Array(runtime_identity()));
        identity.insert("peer", Value::Array(peer));
        identity.insert("ssl", Value::Array(canonical_peer_ssl_context(ssl)?));
        sha256(&serialize(&Value::Array(identity)))
    }

    /// `StreamTlsSessionCache::credentialFingerprint($ssl)`: the hash of the
    /// client certificate, key and passphrase.
    ///
    /// # Errors
    ///
    /// None in practice: what `hash()` throws.
    pub fn credential_fingerprint(ssl: &PhpArray) -> Throws<String> {
        let path = |key: &str| match get(ssl, key) {
            Some(Value::String(path)) => Value::Array(path_identity(path.as_bytes())),
            _ => Value::Null,
        };
        let mut material = PhpArray::new();
        material.insert("local_cert", path("local_cert"));
        material.insert("local_pk", path("local_pk"));
        let passphrase = match get(ssl, "passphrase") {
            Some(passphrase @ Value::String(_)) => passphrase.clone(),
            _ => Value::Null,
        };
        material.insert("passphrase", passphrase);
        sha256(&serialize(&Value::Array(material)))
    }

    /// `expiryFromLifetimes(...)`: when a session expires, or `None` when it
    /// must not be kept.
    #[doc(hidden)]
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the two facts of a session"
    )]
    pub fn expiry_from_lifetimes(
        is_tls13: bool,
        has_ticket: bool,
        ticket_lifetime_hint: Option<i64>,
        timeout: i64,
        (created_at, now): (i64, i64),
    ) -> Option<i64> {
        if timeout <= 0 {
            return None;
        }
        let cap = if is_tls13 {
            MAX_TLS13_LIFETIME
        } else {
            MAX_PRE_TLS13_LIFETIME
        };
        let mut lifetime = timeout.min(cap);
        let hint = ticket_lifetime_hint
            .filter(|&hint| hint > 0)
            .filter(|_| has_ticket);
        if is_tls13 {
            lifetime = lifetime.min(hint?);
        } else if let Some(hint) = hint {
            lifetime = lifetime.min(hint);
        }
        let expires_at = created_at.saturating_add(lifetime);
        (expires_at > now).then_some(expires_at)
    }
}

/// The checks of `unsupportedContextReason()` for one option of `$ssl`.
fn unsupported_value_reason(name: &[u8], value: &Value) -> Option<String> {
    let escaped = || diagnostic_value::escape(name);
    if is_in(&PATH_OPTIONS, name) {
        return Some(format!(
            "the SSL context option \"{}\" uses file or path state that cannot be safely shared.",
            escaped()
        ));
    }
    let user_managed = [
        (USER_MANAGED_SESSION_OPTIONS.as_slice(), "TLS session state"),
        (&USER_MANAGED_PSK_OPTIONS, "TLS PSK state"),
        (&USER_MANAGED_EARLY_DATA_OPTIONS, "TLS early data state"),
    ];
    for (options, what) in user_managed {
        if is_in(options, name) {
            let escaped = escaped();
            return Some(format!(
                "the SSL context option \"{escaped}\" is user-managed {what}."
            ));
        }
    }
    if is_in(&CERT_CAPTURE_OPTIONS, name) && value.is_truthy() {
        return Some(format!(
            "the SSL context option \"{}\" requires a fresh peer certificate handshake.",
            escaped()
        ));
    }
    if name == b"no_ticket" && value.is_truthy() {
        return Some(
            "the SSL context option \"no_ticket\" disables TLS ticket sharing.".to_owned(),
        );
    }
    if name == b"peer_fingerprint" {
        return (!is_peer_fingerprint(value)).then(|| INVALID_PEER_FINGERPRINT_REASON.to_owned());
    }
    (!is_canonical_scalar(value)).then(|| {
        format!(
            "the SSL context option \"{}\" cannot be safely included in the TLS session cache \
             identity.",
            escaped()
        )
    })
}

fn is_in(options: &[&str], name: &[u8]) -> bool {
    options.iter().any(|option| option.as_bytes() == name)
}

fn sha256(data: &[u8]) -> Throws<String> {
    let hash = php_hash::hash(b"sha256", data, Output::Hex).map_err(from_thrown)?;
    Ok(String::from_utf8_lossy(hash.as_bytes()).into_owned())
}

/// `runtimeIdentity()`: the PHP build and the trust settings around it.
fn runtime_identity() -> PhpArray {
    let ini = php_http_stream::ini();
    let text = |value: Option<Vec<u8>>| Value::from(PhpString::from(value.unwrap_or_default()));
    let getenv = |name: &[u8]| Value::from(php_value::env::getenv(name).unwrap_or_default());
    let mut trust = PhpArray::new();
    trust.insert("openssl.cafile", text(ini.cafile));
    trust.insert("openssl.capath", text(ini.capath));
    trust.insert("SSL_CERT_FILE", getenv(b"SSL_CERT_FILE"));
    trust.insert("SSL_CERT_DIR", getenv(b"SSL_CERT_DIR"));
    let cwd = env::current_dir().map_or(Value::Bool(false), |cwd| {
        Value::from(PhpString::from(from_path(&cwd)))
    });
    trust.insert("cwd", cwd);

    let mut runtime = PhpArray::new();
    runtime.insert("php", Value::Int(PHP_VERSION_ID));
    // php2rust-http-stream is not OpenSSL: no OPENSSL_VERSION_NUMBER.
    runtime.insert("openssl", Value::Null);
    runtime.insert("trust", Value::Array(trust));
    runtime
}

/// `canonicalHost($host)`.
fn canonical_host(host: &[u8]) -> Throws<Vec<u8>> {
    if !rfc3986::is_valid_host(host) {
        let message = "Hosts used in the TLS session cache identity must be valid RFC 3986 hosts.";
        return Err(invalid_argument(message, 0, None));
    }
    Ok(host_identity::canonical_host(host))
}

/// `canonicalPeerSslContext($ssl)`.
fn canonical_peer_ssl_context(ssl: &PhpArray) -> Throws<PhpArray> {
    let mut context = PhpArray::new();
    for (key, value) in ssl.iter() {
        let name = key.bytes();
        let left_out = [
            USER_MANAGED_SESSION_OPTIONS.as_slice(),
            &USER_MANAGED_PSK_OPTIONS,
            &USER_MANAGED_EARLY_DATA_OPTIONS,
            &["passphrase"],
        ];
        if left_out.iter().any(|options| is_in(options, &name)) {
            continue;
        }
        let canonical = match (&*name, value) {
            (b"peer_name", Value::String(peer_name)) => {
                // PHP takes an IPv6 peer name without brackets.
                let name = peer_name.as_bytes();
                let host = match rfc3986::try_canonicalize_ipv6(name) {
                    Some(address) => address.into_bytes(),
                    None => canonical_host(name)?,
                };
                pair("string", Value::from(PhpString::from(host)))
            }
            (b"peer_fingerprint", _) => canonical_peer_fingerprint(value)?,
            (b"cafile" | b"capath" | b"local_cert" | b"local_pk", Value::String(path)) => {
                path_identity(path.as_bytes())
            }
            _ => canonical_scalar(value)?,
        };
        context.insert(key.clone(), Value::Array(canonical));
    }
    context.ksort();
    Ok(context)
}

/// `pathIdentity($path)`: `realpath()` when there is one.
fn path_identity(path: &[u8]) -> PhpArray {
    let real = to_path(path)
        .and_then(|path| fs::canonicalize(path).ok())
        .map_or_else(|| path.to_vec(), |real| from_path(&real));
    pair("path", Value::from(PhpString::from(real)))
}

fn pair(kind: &str, value: Value) -> PhpArray {
    PhpArray::list([Value::from(kind), value])
}

const fn is_canonical_scalar(value: &Value) -> bool {
    matches!(
        value,
        Value::Null | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::String(_)
    )
}

fn is_peer_fingerprint(value: &Value) -> bool {
    match value {
        Value::String(_) => true,
        Value::Array(map) => {
            !map.is_empty()
                && map
                    .iter()
                    .all(|(key, value)| key.as_str().is_some() && matches!(value, Value::String(_)))
        }
        _ => false,
    }
}

/// `canonicalScalar($value)`; a float is its eight bytes, so no precision
/// setting changes it.
fn canonical_scalar(value: &Value) -> Throws<PhpArray> {
    Ok(match value {
        Value::Null => pair("null", Value::Null),
        Value::Bool(_) => pair("bool", value.clone()),
        Value::Int(_) => pair("int", value.clone()),
        Value::Float(float) => {
            let hex = format!("{:016x}", float.to_bits());
            pair("float", Value::from(hex))
        }
        Value::String(_) => pair("string", value.clone()),
        _ => {
            let message = "SSL context values used in the TLS session cache identity must be \
                           scalar or null.";
            return Err(invalid_argument(message, 0, None));
        }
    })
}

/// `canonicalPeerFingerprint($value)`.
fn canonical_peer_fingerprint(value: &Value) -> Throws<PhpArray> {
    if !is_peer_fingerprint(value) {
        return Err(invalid_argument(INVALID_PEER_FINGERPRINT_REASON, 0, None));
    }
    let Value::Array(map) = value else {
        return Ok(pair("string", value.clone()));
    };
    let mut items: Vec<(Key, Value)> = map
        .iter()
        .map(|(algorithm, fingerprint)| {
            let item = pair("string", fingerprint.clone());
            (algorithm.clone(), Value::Array(item))
        })
        .collect();
    // ksort($items, SORT_STRING)
    items.sort_by(|(a, _), (b, _)| a.bytes().cmp(&b.bytes()));
    let mut sorted = PhpArray::new();
    for (algorithm, item) in items {
        sorted.insert(algorithm, item);
    }
    Ok(pair("map", Value::Array(sorted)))
}
