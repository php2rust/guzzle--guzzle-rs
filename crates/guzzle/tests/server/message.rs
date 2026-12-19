//! Requests as node.js's `http` module gives them to the script.
//!
//! Upstream: none

use super::Header;

/// The methods node's parser knows (`http.METHODS` of node 24).
const METHODS: &str = "ACL BIND CHECKOUT CONNECT COPY DELETE GET HEAD LINK LOCK M-SEARCH MERGE \
    MKACTIVITY MKCALENDAR MKCOL MOVE NOTIFY OPTIONS PATCH POST PROPFIND PROPPATCH PURGE PUT \
    QUERY REBIND REPORT SEARCH SOURCE SUBSCRIBE TRACE UNBIND UNLINK UNLOCK UNSUBSCRIBE";

/// The headers of which node keeps only the first.
const SINGLE_HEADERS: &str = "age authorization content-length content-type etag expires from host \
    if-modified-since if-unmodified-since last-modified location max-forwards \
    proxy-authorization referer retry-after server user-agent";

/// A request as the script records it. Only `set-cookie` has several
/// values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Received {
    pub http_method: String,
    pub uri: String,
    pub query_string: Option<String>,
    pub headers: Vec<Header>,
    pub version: &'static str,
    pub body: String,
}

/// The start of a request, before its body.
pub struct Head {
    pub method: String,
    /// `req.url`.
    pub target: String,
    pub http_1_1: bool,
    /// The names are in lower case.
    headers: Vec<Header>,
}

impl Head {
    /// The head of a request at the start of the bytes and its length;
    /// `None` when it is not complete.
    pub fn parse(bytes: &[u8]) -> Result<Option<(Self, usize)>, httparse::Error> {
        let mut lines = [httparse::EMPTY_HEADER; 128];
        let mut request = httparse::Request::new(&mut lines);
        let httparse::Status::Complete(length) = request.parse(bytes)? else {
            return Ok(None);
        };
        let method = request.method.unwrap_or_default();
        let target = request.path.unwrap_or_default();
        if !METHODS.split(' ').any(|known| known == method) || !target.is_ascii() {
            return Err(httparse::Error::Token);
        }
        let mut headers = Vec::new();
        for line in request.headers.iter() {
            add_header(&mut headers, &line.name.to_lowercase(), latin1(line.value));
        }
        let head = Self {
            method: method.to_owned(),
            target: target.to_owned(),
            http_1_1: request.version == Some(1),
            headers,
        };
        Ok(Some((head, length)))
    }

    /// The first value of a header.
    pub fn header(&self, name: &str) -> Option<&str> {
        let (_, values) = self.headers.iter().find(|(n, _)| n == name)?;
        values.first().map(String::as_str)
    }

    /// Whether a comma-separated header has this element.
    fn has_token(&self, name: &str, token: &str) -> bool {
        self.header(name).is_some_and(|value| {
            let mut tokens = value.split(',').map(str::trim);
            tokens.any(|t| t.eq_ignore_ascii_case(token))
        })
    }

    pub fn is_chunked(&self) -> bool {
        self.has_token("transfer-encoding", "chunked")
    }

    /// Whether the client keeps the connection open.
    pub fn keeps_alive(&self) -> bool {
        if self.http_1_1 {
            !self.has_token("connection", "close")
        } else {
            self.has_token("connection", "keep-alive")
        }
    }

    /// What the script records of the request.
    pub fn received(&self, body: &[u8]) -> Received {
        let (uri, query_string) = split_target(&self.target);
        Received {
            http_method: self.method.clone(),
            uri,
            query_string,
            headers: self.headers.clone(),
            version: if self.http_1_1 { "1.1" } else { "1.0" },
            body: String::from_utf8_lossy(body).into_owned(),
        }
    }
}

/// The text of bytes in Latin-1, as node reads headers.
pub fn latin1(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}

/// Adds a line to `req.headers`.
fn add_header(headers: &mut Vec<Header>, name: &str, value: String) {
    let Some((_, values)) = headers.iter_mut().find(|(n, _)| n == name) else {
        headers.push((name.to_owned(), vec![value]));
        return;
    };
    if name == "set-cookie" {
        values.push(value);
    } else if !SINGLE_HEADERS.split(' ').any(|single| single == name) {
        let separator = if name == "cookie" { "; " } else { ", " };
        *values = vec![format!("{}{separator}{value}", values.concat())];
    }
}

/// The `pathname` and `query` of `url.parse(target)`.
fn split_target(target: &str) -> (String, Option<String>) {
    let target = target.split_once('#').map_or(target, |(before, _)| before);
    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path, Some(query.to_owned())),
        None => (target, None),
    };
    let path = match path.split_once("://") {
        Some((_, rest)) if !path.starts_with('/') => rest.find('/').map_or("/", |at| &rest[at..]),
        _ => path,
    };
    (path.replace('\\', "/"), query)
}
