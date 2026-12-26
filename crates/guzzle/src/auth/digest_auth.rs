//! Port of Auth/DigestAuth.php and Auth/DigestChallenge.php: parsing
//! `WWW-Authenticate` challenges and computing Digest `Authorization`
//! headers (RFC 7616).
//!
//! Upstream: guzzlehttp/guzzle src/Auth/DigestAuth.php src/Auth/DigestChallenge.php

use guzzle_promises::exception::Throws;
use guzzle_psr7::utils::{ascii_to_lower, ascii_to_upper, caseless_equals};
use php2rs_compatibility_tools::hash as php_hash;
use php2rs_compatibility_tools::hash::Output;
use php2rs_compatibility_tools::value::PhpString;
use psr_http_message::{RequestInterface, ResponseInterface};

use crate::handler::header_processor::trim;
use crate::php::from_thrown;

/// An entry of `DigestAuth::ALGORITHMS`, with its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Algorithm {
    /// The upper-case name, such as `MD5-SESS`.
    pub name: &'static str,
    /// The name for `hash()`.
    hash: &'static str,
    /// A `-sess` variant.
    pub sess: bool,
    /// The preference: the highest wins.
    pub rank: i64,
    /// The name in the `Authorization` header.
    pub header: &'static str,
}

const ALGORITHMS: [Algorithm; 6] = [
    Algorithm {
        name: "MD5",
        hash: "md5",
        sess: false,
        rank: 10,
        header: "MD5",
    },
    Algorithm {
        name: "MD5-SESS",
        hash: "md5",
        sess: true,
        rank: 11,
        header: "MD5-sess",
    },
    Algorithm {
        name: "SHA-256",
        hash: "sha256",
        sess: false,
        rank: 20,
        header: "SHA-256",
    },
    Algorithm {
        name: "SHA-256-SESS",
        hash: "sha256",
        sess: true,
        rank: 21,
        header: "SHA-256-sess",
    },
    Algorithm {
        name: "SHA-512-256",
        hash: "sha512/256",
        sess: false,
        rank: 30,
        header: "SHA-512-256",
    },
    Algorithm {
        name: "SHA-512-256-SESS",
        hash: "sha512/256",
        sess: true,
        rank: 31,
        header: "SHA-512-256-sess",
    },
];

const DIGEST_CHALLENGE_PARAMETER_NAMES: [&[u8]; 9] = [
    b"realm",
    b"domain",
    b"nonce",
    b"opaque",
    b"stale",
    b"algorithm",
    b"qop",
    b"charset",
    b"userhash",
];

/// `GuzzleHttp\Auth\DigestChallenge`.
#[expect(clippy::struct_excessive_bools, reason = "upstream's properties")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestChallenge {
    /// The algorithm.
    pub algorithm: Algorithm,
    /// The realm.
    pub realm: PhpString,
    /// The nonce.
    pub nonce: PhpString,
    /// The opaque value to send back.
    pub opaque: Option<PhpString>,
    /// The protection space.
    pub domain: Vec<PhpString>,
    /// `auth`, or `None` for RFC 2069 Digest.
    pub qop: Option<PhpString>,
    /// Whether the nonce was stale.
    pub stale: bool,
    /// Whether the username is hashed.
    pub userhash: bool,
}

/// One challenge of a `WWW-Authenticate` header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    /// The lower-case scheme.
    pub scheme: PhpString,
    /// The parameters, lower-case name => value, in order.
    pub params: Vec<(PhpString, PhpString)>,
    /// Whether the challenge is malformed.
    pub invalid: bool,
}

impl Challenge {
    fn param(&self, name: &str) -> Option<&PhpString> {
        self.params
            .iter()
            .find(|(n, _)| n.as_bytes() == name.as_bytes())
            .map(|(_, v)| v)
    }
}

/// `DigestAuth::selectChallenge($response)`: the strongest valid Digest
/// challenge.
pub fn select_challenge(response: &dyn ResponseInterface) -> Option<DigestChallenge> {
    let mut selected: Option<DigestChallenge> = None;
    for header in response.get_header(b"WWW-Authenticate") {
        for challenge in parse_authenticate_header(header.as_bytes()) {
            if challenge.scheme.as_bytes() != b"digest" || challenge.invalid {
                continue;
            }
            let Some(digest) = create_challenge(&challenge) else {
                continue;
            };
            if selected
                .as_ref()
                .is_none_or(|s| digest.algorithm.rank > s.algorithm.rank)
            {
                selected = Some(digest);
            }
        }
    }
    selected
}

/// `DigestAuth::authorizationHeader($request, $challenge, $username,
/// $password, $cnonce, $nc)`: `None` when the values cannot be sent.
pub fn authorization_header(
    request: &dyn RequestInterface,
    challenge: &DigestChallenge,
    username: &[u8],
    password: &[u8],
    cnonce: &[u8],
    nc: &[u8],
) -> Throws<Option<PhpString>> {
    if challenge.algorithm.sess && challenge.qop.is_none() {
        return Ok(None);
    }
    let target = request.get_request_target();
    let uri = if target.as_bytes().is_empty() {
        b"/".as_slice()
    } else {
        target.as_bytes()
    };
    let checked = [
        username,
        challenge.realm.as_bytes(),
        challenge.nonce.as_bytes(),
        uri,
        cnonce,
    ];
    if !checked.iter().all(|v| is_header_safe(v)) {
        return Ok(None);
    }
    if challenge
        .opaque
        .as_ref()
        .is_some_and(|o| !is_header_safe(o.as_bytes()))
    {
        return Ok(None);
    }
    if challenge.qop.is_some() && !is_nonce_count(nc) {
        return Ok(None);
    }
    let hash = |data: &[u8]| {
        let algorithm = challenge.algorithm.hash.as_bytes();
        php_hash::hash(algorithm, data, Output::Hex).map_err(from_thrown)
    };
    let join = |parts: &[&[u8]]| parts.join(b":".as_slice());
    let mut ha1 = hash(&join(&[username, challenge.realm.as_bytes(), password]))?;
    if challenge.algorithm.sess {
        ha1 = hash(&join(&[ha1.as_bytes(), challenge.nonce.as_bytes(), cnonce]))?;
    }
    let ha2 = hash(&join(&[request.get_method().as_bytes(), uri]))?;
    let (ha1, ha2) = (ha1.as_bytes(), ha2.as_bytes());
    let nonce = challenge.nonce.as_bytes();
    let response = hash(&challenge.qop.as_ref().map_or_else(
        || join(&[ha1, nonce, ha2]),
        |qop| join(&[ha1, nonce, nc, cnonce, qop.as_bytes(), ha2]),
    ))?;
    let header_username = if challenge.userhash {
        hash(&join(&[username, challenge.realm.as_bytes()]))?
    } else {
        PhpString::from(username)
    };
    let mut parts: Vec<Vec<u8>> = vec![
        [b"username=".as_slice(), &quote(header_username.as_bytes())].concat(),
        [b"realm=".as_slice(), &quote(challenge.realm.as_bytes())].concat(),
        [b"nonce=".as_slice(), &quote(challenge.nonce.as_bytes())].concat(),
        [b"uri=".as_slice(), &quote(uri)].concat(),
        [b"response=".as_slice(), &quote(response.as_bytes())].concat(),
        [
            b"algorithm=".as_slice(),
            challenge.algorithm.header.as_bytes(),
        ]
        .concat(),
    ];
    if let Some(opaque) = &challenge.opaque {
        parts.push([b"opaque=".as_slice(), &quote(opaque.as_bytes())].concat());
    }
    if let Some(qop) = &challenge.qop {
        parts.push([b"qop=".as_slice(), qop.as_bytes()].concat());
        parts.push([b"nc=".as_slice(), nc].concat());
        parts.push([b"cnonce=".as_slice(), &quote(cnonce)].concat());
    }
    if challenge.userhash {
        parts.push(b"userhash=true".to_vec());
    }
    Ok(Some(PhpString::from(
        [b"Digest ".as_slice(), &parts.join(b", ".as_slice())].concat(),
    )))
}

/// `DigestAuth::parseAuthenticateHeader($header)`: the challenges of a
/// `WWW-Authenticate` header value.
pub fn parse_authenticate_header(header: &[u8]) -> Vec<Challenge> {
    let length = header.len();
    let mut offset = 0;
    let mut challenges = Vec::new();
    loop {
        skip_separators(header, &mut offset);
        if offset >= length {
            break;
        }
        let Some(scheme) = read_token(header, &mut offset) else {
            break;
        };
        skip_whitespace(header, &mut offset);
        if skip_token68_challenge(header, &mut offset) {
            challenges.push(Challenge {
                scheme: PhpString::from(ascii_to_lower(scheme)),
                params: Vec::new(),
                invalid: false,
            });
            continue;
        }
        let mut params: Vec<(PhpString, PhpString)> = Vec::new();
        let mut invalid = false;
        while offset < length {
            skip_whitespace(header, &mut offset);
            if offset < length && header[offset] == b',' {
                if comma_starts_next_challenge(header, offset + 1) {
                    if caseless_equals(scheme, b"Digest")
                        && comma_starts_known_digest_parameter_without_value(header, offset + 1)
                    {
                        invalid = true;
                        break;
                    }
                    offset += 1;
                    break;
                }
                offset += 1;
                continue;
            }
            let Some(name) = read_token(header, &mut offset) else {
                if offset < length {
                    invalid = true;
                }
                break;
            };
            skip_whitespace(header, &mut offset);
            if offset >= length || header[offset] != b'=' {
                invalid = true;
                break;
            }
            offset += 1;
            skip_whitespace(header, &mut offset);
            let Some(value) = read_value(header, &mut offset) else {
                invalid = true;
                break;
            };
            let lower = PhpString::from(ascii_to_lower(name));
            match params.iter_mut().find(|(n, _)| *n == lower) {
                Some(entry) => {
                    invalid = true;
                    entry.1 = PhpString::from(value);
                }
                None => params.push((lower, PhpString::from(value))),
            }
            skip_whitespace(header, &mut offset);
            if offset >= length {
                break;
            }
            if header[offset] != b',' {
                invalid = true;
                break;
            }
        }
        challenges.push(Challenge {
            scheme: PhpString::from(ascii_to_lower(scheme)),
            params,
            invalid,
        });
    }
    challenges
}

fn create_challenge(challenge: &Challenge) -> Option<DigestChallenge> {
    let nonce = challenge
        .param("nonce")
        .filter(|n| !n.as_bytes().is_empty())?;
    if challenge
        .param("charset")
        .is_some_and(|c| !caseless_equals(c.as_bytes(), b"UTF-8"))
    {
        return None;
    }
    let algorithm = algorithm(challenge.param("algorithm").map(PhpString::as_bytes))?;
    let qop = select_qop(challenge.param("qop").map(PhpString::as_bytes)).ok()?;
    if algorithm.sess && qop.is_none() {
        return None;
    }
    let domain = challenge
        .param("domain")
        .map_or_default(PhpString::as_bytes)
        .split(|&b| b == b' ' || b == b'\t')
        .filter(|s| !s.is_empty() && *s != b"0")
        .map(PhpString::from)
        .collect();
    let is_true = |name: &str| {
        challenge
            .param(name)
            .is_some_and(|v| caseless_equals(v.as_bytes(), b"true"))
    };
    Some(DigestChallenge {
        algorithm,
        realm: challenge.param("realm").cloned().unwrap_or_default(),
        nonce: nonce.clone(),
        opaque: challenge.param("opaque").cloned(),
        domain,
        qop,
        stale: is_true("stale"),
        userhash: is_true("userhash"),
    })
}

fn algorithm(algorithm: Option<&[u8]>) -> Option<Algorithm> {
    let name = ascii_to_upper(algorithm.unwrap_or(b"MD5"));
    ALGORITHMS.into_iter().find(|a| a.name.as_bytes() == name)
}

/// `selectQop($qop)`: `Ok(None)` without one, `Err(())` (PHP's `false`)
/// when it does not offer `auth`.
fn select_qop(qop: Option<&[u8]>) -> Result<Option<PhpString>, ()> {
    let Some(qop) = qop else {
        return Ok(None);
    };
    if qop
        .split(|&b| b == b',')
        .any(|token| ascii_to_lower(trim(token, b" \t")) == b"auth")
    {
        Ok(Some(PhpString::from("auth")))
    } else {
        Err(())
    }
}

fn quote(value: &[u8]) -> Vec<u8> {
    let mut quoted = vec![b'"'];
    for &b in value {
        if b == b'\\' || b == b'"' {
            quoted.push(b'\\');
        }
        quoted.push(b);
    }
    quoted.push(b'"');
    quoted
}

fn is_header_safe(value: &[u8]) -> bool {
    value
        .iter()
        .all(|&b| b == b' ' || b == b'\t' || (0x21..=0x7e).contains(&b) || b >= 0x80)
}

fn is_nonce_count(nc: &[u8]) -> bool {
    nc != b"00000000"
        && nc.len() == 8
        && nc
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
}

fn comma_starts_next_challenge(header: &[u8], mut offset: usize) -> bool {
    skip_whitespace(header, &mut offset);
    if read_token(header, &mut offset).is_none() {
        return false;
    }
    skip_whitespace(header, &mut offset);
    offset >= header.len() || header[offset] != b'='
}

fn comma_starts_known_digest_parameter_without_value(header: &[u8], mut offset: usize) -> bool {
    skip_whitespace(header, &mut offset);
    let Some(name) = read_token(header, &mut offset) else {
        return false;
    };
    if !DIGEST_CHALLENGE_PARAMETER_NAMES.contains(&ascii_to_lower(name).as_slice()) {
        return false;
    }
    skip_whitespace(header, &mut offset);
    offset >= header.len() || header[offset] != b'='
}

const fn skip_token68_challenge(header: &[u8], offset: &mut usize) -> bool {
    let mut cursor = *offset;
    let mut has_value = false;
    while cursor < header.len() && is_token68_char(header[cursor]) {
        has_value = true;
        cursor += 1;
    }
    while cursor < header.len() && header[cursor] == b'=' {
        cursor += 1;
    }
    if !has_value {
        return false;
    }
    let mut after = cursor;
    skip_whitespace(header, &mut after);
    if after < header.len() && header[after] != b',' {
        return false;
    }
    *offset = after;
    true
}

const fn skip_separators(header: &[u8], offset: &mut usize) {
    while *offset < header.len() && (header[*offset] == b',' || is_whitespace(header[*offset])) {
        *offset += 1;
    }
}

const fn skip_whitespace(header: &[u8], offset: &mut usize) {
    while *offset < header.len() && is_whitespace(header[*offset]) {
        *offset += 1;
    }
}

const fn is_whitespace(b: u8) -> bool {
    b == b' ' || b == b'\t'
}

fn read_token<'a>(header: &'a [u8], offset: &mut usize) -> Option<&'a [u8]> {
    let start = *offset;
    while *offset < header.len() && is_token_char(header[*offset]) {
        *offset += 1;
    }
    (*offset > start).then(|| &header[start..*offset])
}

const fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

const fn is_token68_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'+' | b'/')
}

fn read_value(header: &[u8], offset: &mut usize) -> Option<Vec<u8>> {
    if *offset >= header.len() {
        return None;
    }
    if header[*offset] == b'"' {
        return read_quoted_string(header, offset);
    }
    read_token(header, offset).map(<[u8]>::to_vec)
}

fn read_quoted_string(header: &[u8], offset: &mut usize) -> Option<Vec<u8>> {
    *offset += 1;
    let mut value = Vec::new();
    let mut escaped = false;
    while *offset < header.len() {
        let b = header[*offset];
        *offset += 1;
        if escaped {
            value.push(b);
            escaped = false;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            continue;
        }
        if b == b'"' {
            return Some(value);
        }
        value.push(b);
    }
    None
}
