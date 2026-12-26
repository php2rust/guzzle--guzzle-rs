//! The area of the test server behind Digest authentication.
//!
//! Upstream: none

use php2rs_compatibility_tools::hash::{Output, hash};
use php2rs_compatibility_tools::value::random::random_array;

use super::State;
use super::message::Head;

const REALM: &str = "Digest Test";
const LOGIN: &str = "me";
const PASSWORD: &str = "test";

/// A path `/secure/by-digest[/qop-<qop>]<path>`.
pub struct SecureArea<'a> {
    qop: Option<&'a str>,
    /// What the request is for once it is authorized.
    pub path: &'a str,
}

impl<'a> SecureArea<'a> {
    pub fn of(path: &'a str) -> Option<Self> {
        let rest = path.strip_prefix("/secure/by-digest")?;
        if let Some(rest) = rest.strip_prefix("/qop-")
            && let Some(slash) = rest.find('/')
        {
            let (qop, path) = rest.split_at(slash);
            let qop = Some(qop).filter(|qop| !qop.is_empty());
            return Some(Self { qop, path });
        }
        let path = Some(rest).filter(|rest| rest.starts_with('/'))?;
        Some(Self { qop: None, path })
    }

    /// The `WWW-Authenticate` header, with a new nonce.
    pub(super) fn challenge(&self, state: &State) -> String {
        let nonce = u128::from_be_bytes(random_array().unwrap());
        let nonce = format!("{nonce:032x}");
        let qop = self.qop.map(|qop| format!(", qop=\"{qop}\""));
        let header = format!(
            "Digest realm=\"{REALM}\", nonce=\"{nonce}\", algorithm=MD5{}",
            qop.unwrap_or_default()
        );
        state.nonces.lock().unwrap().insert(nonce);
        header
    }

    /// Whether the `Authorization` header of the request is right.
    pub(super) fn authorizes(&self, head: &Head, state: &State) -> bool {
        let header = head.header("authorization").unwrap_or_default();
        parameters(header).is_some_and(|params| self.accepts(&params, head, state))
    }

    fn accepts(&self, params: &[(String, String)], head: &Head, state: &State) -> bool {
        let param = |name: &str| {
            let param = params.iter().find(|(n, _)| n == name);
            param.map_or("", |(_, value)| value.as_str())
        };
        let mut known = vec!["username", "realm", "nonce", "uri", "response", "algorithm"];
        if self.qop.is_some() {
            known.extend(["qop", "nc", "cnonce"]);
        }
        let nonce = param("nonce");
        if params.iter().any(|(name, _)| !known.contains(&&**name))
            || param("username") != LOGIN
            || param("realm") != REALM
            || param("uri") != head.target
            || !param("algorithm").eq_ignore_ascii_case("MD5")
            || !state.nonces.lock().unwrap().contains(nonce)
        {
            return false;
        }
        let ha1 = md5(&format!("{LOGIN}:{REALM}:{PASSWORD}"));
        let ha2 = md5(&format!("{}:{}", head.method, head.target));
        let Some(qop) = self.qop else {
            let expected = md5(&format!("{ha1}:{nonce}:{ha2}"));
            return param("response").eq_ignore_ascii_case(&expected);
        };
        let (count, cnonce) = (param("nc"), param("cnonce"));
        let expected = md5(&format!("{ha1}:{nonce}:{count}:{cnonce}:{qop}:{ha2}"));
        param("qop") == qop
            && count.len() == 8
            && count.bytes().all(|b| b.is_ascii_hexdigit())
            && count != "00000000"
            && !cnonce.is_empty()
            && param("response").eq_ignore_ascii_case(&expected)
    }
}

/// `md5($text)`.
pub fn md5(text: &str) -> String {
    let digest = hash(b"md5", text.as_bytes(), Output::Hex);
    digest.unwrap().to_string()
}

/// The parameters of a `Digest` header with lower-case names; `None` when
/// it is malformed or has one twice.
fn parameters(header: &str) -> Option<Vec<(String, String)>> {
    const SPACE: [char; 2] = [' ', '\t'];
    let (scheme, mut rest) = header.split_once(SPACE)?;
    if !scheme.eq_ignore_ascii_case("Digest") {
        return None;
    }
    let mut params: Vec<(String, String)> = Vec::new();
    loop {
        let (name, after) = rest.trim_start_matches(SPACE).split_once('=')?;
        let name = name.to_ascii_lowercase();
        let is_token = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
        let is_new = params.iter().all(|(known, _)| *known != name);
        if name.is_empty() || !name.bytes().all(is_token) || !is_new {
            return None;
        }
        let (value, after) = if let Some(quoted) = after.strip_prefix('"') {
            unquote(quoted)?
        } else {
            let end = after.find([',', ' ', '\t']).unwrap_or(after.len());
            (after[..end].to_owned(), &after[end..])
        };
        params.push((name, value));
        let after = after.trim_start_matches(SPACE);
        if after.is_empty() {
            return Some(params);
        }
        rest = after.strip_prefix(',').filter(|rest| !rest.is_empty())?;
    }
}

/// The text of a quoted string after its first quote, and what follows.
fn unquote(quoted: &str) -> Option<(String, &str)> {
    let mut value = String::new();
    let mut chars = quoted.char_indices();
    while let Some((at, char)) = chars.next() {
        match char {
            '"' => return Some((value, &quoted[at + 1..])),
            '\\' => value.push(chars.next()?.1),
            _ => value.push(char),
        }
    }
    None
}
