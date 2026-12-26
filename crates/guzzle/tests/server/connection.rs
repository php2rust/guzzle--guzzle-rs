//! One connection of the test server, with the framing of node's `http`.
//!
//! Upstream: none

use std::io::{self, ErrorKind, Read as _, Write as _};
use std::net::{Shutdown, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use php2rs_compatibility_tools::value::clock::time;
use php2rs_compatibility_tools::value::datetime::gmdate;

use super::digest::SecureArea;
use super::message::Head;
use super::{Header, Part, Queued, State};

/// `server.keepAliveTimeout`, with the second node adds.
const KEEP_ALIVE: Duration = Duration::from_secs(6);
/// How long a request may take (`server.requestTimeout`).
const REQUEST: Duration = Duration::from_secs(300);
/// The pause between the pieces of a dripping response.
const DRIP: Duration = Duration::from_millis(100);
/// How long a response of `read-timeout` stalls.
const STALL: Duration = Duration::from_secs(60);

// What zlib makes of the gzip bodies of the script.

/// `zlib.gzipSync('hi there ... this gzip body arrives slowly\n'.repeat(64))`.
const DRIP_GZIP: &str = "1f8b0800000000000003edcac109c0200c05d07ba7f81364a74a8309084a228a9dbe63f4f2dff999639a86424430cd13f5f581d29f833bc29726b2f5ddce65acacacacacacacacacac7fd70f53694e35c00a0000";
/// The first half of
/// `zlib.gzipSync('hi there ... this gzip body never finishes\n'.repeat(64))`.
const STALLED_GZIP: &str =
    "1f8b0800000000000003edcab10d80301003c09e293cc10f8530f89b80f21152323d63d0f8ea536288";

fn unhex(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect()
}

/// Whether the connection goes on after a response.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    Request,
    Close,
}

/// How the body of a response is sent.
#[derive(Clone, Copy)]
enum Framing {
    /// `HEAD` and statuses without a body.
    NoBody,
    Plain,
    Chunked,
}

/// A response whose head is sent.
#[derive(Clone, Copy)]
struct Body {
    framing: Framing,
    next: Next,
}

pub struct Connection {
    stream: TcpStream,
    /// Read, but not used.
    buffer: Vec<u8>,
    state: Arc<State>,
}

impl Connection {
    pub const fn new(stream: TcpStream, state: Arc<State>) -> Self {
        Self {
            stream,
            buffer: Vec::new(),
            state,
        }
    }

    /// Answers requests until a side closes the connection.
    pub fn run(mut self) {
        // The client may go away at any time.
        let _ = self.serve().and_then(|()| self.close());
    }

    /// Sends the end of the stream and waits for the client's: closing a
    /// socket with unread data would reset the connection.
    fn close(&mut self) -> io::Result<()> {
        self.stream.shutdown(Shutdown::Write)?;
        let end = Instant::now() + KEEP_ALIVE;
        while self.fill(end)? {
            self.buffer.clear();
        }
        Ok(())
    }

    fn serve(&mut self) -> io::Result<()> {
        while let Some(head) = self.read_head()? {
            if head.method == "CONNECT" {
                break;
            }
            if head.http_1_1 && head.header("host").is_none() {
                let headers = [header("Connection", "close")];
                self.respond(&head, 400, "Bad Request", &headers, b"")?;
                break;
            }
            let next = match head.header("expect") {
                Some(expect) if !expect.eq_ignore_ascii_case("100-continue") => {
                    self.read_body(&head)?;
                    self.respond(&head, 417, "Expectation Failed", &[], b"")?
                }
                expect => {
                    if expect.is_some() {
                        self.stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
                    }
                    let body = self.read_body(&head)?;
                    self.answer(&head, &body)?
                }
            };
            if next == Next::Close {
                break;
            }
        }
        Ok(())
    }

    /// Reads more bytes until `end`: `false` when the client has closed
    /// the connection or the time is over.
    fn fill(&mut self, end: Instant) -> io::Result<bool> {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(false);
        }
        self.stream.set_read_timeout(Some(left))?;
        let mut bytes = [0; 8192];
        match self.stream.read(&mut bytes) {
            Ok(length) => {
                self.buffer.extend_from_slice(&bytes[..length]);
                Ok(length > 0)
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Reads more of a request that is not complete.
    fn fill_request(&mut self, end: Instant) -> io::Result<()> {
        if self.fill(end)? {
            Ok(())
        } else {
            Err(ErrorKind::UnexpectedEof.into())
        }
    }

    /// Waits while the client is connected; what it sends is kept.
    fn wait(&mut self, duration: Duration) -> io::Result<()> {
        let end = Instant::now() + duration;
        while self.fill(end)? {}
        if Instant::now() < end {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        Ok(())
    }

    fn read_head(&mut self) -> io::Result<Option<Head>> {
        let end = Instant::now() + KEEP_ALIVE;
        loop {
            match Head::parse(&self.buffer) {
                Ok(Some((head, length))) => {
                    self.buffer.drain(..length);
                    return Ok(Some(head));
                }
                Ok(None) => {
                    if !self.fill(end)? {
                        return Ok(None);
                    }
                }
                Err(_) => {
                    self.stream
                        .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")?;
                    return Ok(None);
                }
            }
        }
    }

    fn read_body(&mut self, head: &Head) -> io::Result<Vec<u8>> {
        let end = Instant::now() + REQUEST;
        if head.is_chunked() {
            return self.read_chunks(end);
        }
        let length = head.header("content-length").unwrap_or("0");
        self.take(length.parse().map_err(invalid)?, end)
    }

    fn take(&mut self, length: usize, end: Instant) -> io::Result<Vec<u8>> {
        while self.buffer.len() < length {
            self.fill_request(end)?;
        }
        Ok(self.buffer.drain(..length).collect())
    }

    fn read_chunks(&mut self, end: Instant) -> io::Result<Vec<u8>> {
        let mut body = Vec::new();
        loop {
            match httparse::parse_chunk_size(&self.buffer).map_err(invalid)? {
                httparse::Status::Partial => self.fill_request(end)?,
                httparse::Status::Complete((line, 0)) => {
                    self.buffer.drain(..line);
                    self.skip_trailers(end)?;
                    return Ok(body);
                }
                httparse::Status::Complete((line, size)) => {
                    self.buffer.drain(..line);
                    body.extend(self.take(usize::try_from(size).map_err(invalid)?, end)?);
                    self.take(2, end)?;
                }
            }
        }
    }

    fn skip_trailers(&mut self, end: Instant) -> io::Result<()> {
        loop {
            let mut lines = [httparse::EMPTY_HEADER; 32];
            let parsed = httparse::parse_headers(&self.buffer, &mut lines).map_err(invalid)?;
            if let httparse::Status::Complete((length, _)) = parsed {
                self.buffer.drain(..length);
                return Ok(());
            }
            self.fill_request(end)?;
        }
    }

    /// Answers a complete request.
    fn answer(&mut self, head: &Head, body: &[u8]) -> io::Result<Next> {
        let received = head.received(body);
        let url = match SecureArea::of(&received.uri) {
            None => head.target.as_str(),
            Some(area) if area.authorizes(head, &self.state) => area.path,
            Some(area) => {
                let headers = [
                    header("WWW-Authenticate", &area.challenge(&self.state)),
                    header("Content-Length", "0"),
                ];
                return self.respond(head, 401, "Unauthorized", &headers, b"");
            }
        };
        if let Some(name) = url.strip_prefix("/guzzle-server") {
            return self.control(head, name);
        }
        match self.state.serve(url, &received) {
            None => {
                let body = b"No responses in queue";
                self.respond(head, 500, "Internal Server Error", &[], body)
            }
            Some(Queued::Raw(parts)) => self.respond_raw(&parts),
            Some(Queued::Response {
                status,
                reason,
                headers,
                body,
            }) => self.respond(head, status, &reason, &headers, &body),
        }
    }

    /// Writes a raw response. The connection closes after it, or as soon
    /// as the client sends another request.
    fn respond_raw(&mut self, parts: &[Part]) -> io::Result<Next> {
        for part in parts {
            match part {
                Part::Bytes(bytes) => self.stream.write_all(bytes)?,
                Part::Delay(milliseconds) => {
                    let end = Instant::now() + Duration::from_millis(*milliseconds);
                    if !self.buffer.is_empty() || self.fill(end)? || Instant::now() < end {
                        break;
                    }
                }
                Part::UntilClosed => {
                    self.wait(REQUEST)?;
                }
            }
        }
        Ok(Next::Close)
    }

    /// The fixed responses, at `/guzzle-server/...`.
    fn control(&mut self, head: &Head, name: &str) -> io::Result<Next> {
        let sixteen = [header("Content-Length", "16")];
        let gzip = [header("Content-Encoding", "gzip")];
        match (name, head.method.as_str()) {
            ("/garbage", _) => {
                self.stream
                    .write_all(b"220 example.com ESMTP\r\n200 This is garbage\r\n\r\n")?;
                Ok(Next::Close)
            }
            ("/bad-status", _) => self.respond(head, 700, "BAD", &sixteen, b"Body of response"),
            ("/perf", _) => self.respond(head, 200, "OK", &sixteen, b"Body of response"),
            ("/read-timeout", "GET") => self.stall(head, &[], b"sleeping 60 seconds ...\n"),
            ("/read-timeout-gzip", "GET") => self.stall(head, &gzip, &unhex(STALLED_GZIP)),
            ("/drip-timeout", "GET") => self.drip(head, &[], &[b'.'; 20], 1),
            ("/drip-timeout-gzip", "GET") => self.drip(head, &gzip, &unhex(DRIP_GZIP), 5),
            ("/stall-brief", "GET") => {
                let body = self.send_head(head, 200, "OK", &[])?;
                self.send(body, b"partial-")?;
                self.wait(Duration::from_millis(1500))?;
                self.send(body, b"rest")?;
                self.finish(body)
            }
            ("/drip-timeout-headers", "GET") => {
                self.stream.write_all(b"HTTP/1.1 200 OK\r\n")?;
                for i in 0..8 {
                    self.wait(DRIP)?;
                    write!(self.stream, "X-Drip-{i}: {i}\r\n")?;
                }
                self.stream
                    .write_all(b"Content-Length: 2\r\nConnection: close\r\n\r\nok")?;
                Ok(Next::Close)
            }
            // The script does not answer.
            _ => Ok(Next::Request),
        }
    }

    /// Sends the start of a body and then nothing. The script sends the
    /// rest after a minute, which no test waits for.
    fn stall(&mut self, head: &Head, headers: &[Header], piece: &[u8]) -> io::Result<Next> {
        let body = self.send_head(head, 200, "OK", headers)?;
        self.send(body, piece)?;
        self.wait(STALL)?;
        Ok(Next::Close)
    }

    /// Sends a body in small pieces.
    fn drip(
        &mut self,
        head: &Head,
        headers: &[Header],
        content: &[u8],
        length: usize,
    ) -> io::Result<Next> {
        let body = self.send_head(head, 200, "OK", headers)?;
        for piece in content.chunks(length) {
            self.wait(DRIP)?;
            self.send(body, piece)?;
        }
        self.finish(body)
    }

    fn respond(
        &mut self,
        head: &Head,
        status: i64,
        reason: &str,
        headers: &[Header],
        content: &[u8],
    ) -> io::Result<Next> {
        let body = self.send_head(head, status, reason, headers)?;
        self.send(body, content)?;
        self.finish(body)
    }

    /// `res.writeHead()`: adds the headers that node adds.
    fn send_head(
        &mut self,
        head: &Head,
        status: i64,
        reason: &str,
        headers: &[Header],
    ) -> io::Result<Body> {
        let given = |name: &str| {
            let header = headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name));
            header.map(|(_, values)| values.join(", ").to_lowercase())
        };
        let coding = given("Transfer-Encoding");
        let is_chunked = coding.as_ref().is_some_and(|c| c.contains("chunked"));
        let has_length = given("Content-Length").is_some();
        let has_no_content = matches!(status, 204 | 304);

        let mut lines = vec![format!("HTTP/1.1 {status} {reason}")];
        for (name, values) in headers {
            lines.extend(values.iter().map(|value| format!("{name}: {value}")));
        }
        if given("Date").is_none() {
            let date = gmdate("D, d M Y H:i:s", time());
            lines.push(format!("Date: {date} GMT"));
        }
        let next = match given("Connection") {
            Some(connection) if connection.contains("close") => Next::Close,
            Some(_) => Next::Request,
            None if head.keeps_alive()
                && (has_length || head.http_1_1)
                && !(has_no_content && is_chunked) =>
            {
                lines.push("Connection: keep-alive".to_owned());
                lines.push("Keep-Alive: timeout=5".to_owned());
                Next::Request
            }
            None => {
                lines.push("Connection: close".to_owned());
                Next::Close
            }
        };
        let framing = if has_no_content || head.method == "HEAD" {
            Framing::NoBody
        } else if is_chunked {
            Framing::Chunked
        } else if has_length || coding.is_some() || !head.http_1_1 {
            Framing::Plain
        } else {
            lines.push("Transfer-Encoding: chunked".to_owned());
            Framing::Chunked
        };
        // Node writes headers in Latin-1.
        let lines = lines.join("\r\n") + "\r\n\r\n";
        let lines: Vec<u8> = lines.chars().map(|c| u8::try_from(c).unwrap()).collect();
        self.stream.write_all(&lines)?;
        Ok(Body { framing, next })
    }

    /// `res.write()`.
    fn send(&mut self, body: Body, piece: &[u8]) -> io::Result<()> {
        match body.framing {
            Framing::Chunked if !piece.is_empty() => {
                let size = format!("{:x}\r\n", piece.len());
                self.stream
                    .write_all(&[size.as_bytes(), piece, b"\r\n"].concat())
            }
            Framing::Plain => self.stream.write_all(piece),
            Framing::NoBody | Framing::Chunked => Ok(()),
        }
    }

    /// `res.end()`.
    fn finish(&mut self, body: Body) -> io::Result<Next> {
        if matches!(body.framing, Framing::Chunked) {
            self.stream.write_all(b"0\r\n\r\n")?;
        }
        Ok(body.next)
    }
}

fn invalid<E>(_: E) -> io::Error {
    ErrorKind::InvalidData.into()
}

fn header(name: &str, value: &str) -> Header {
    (name.to_owned(), vec![value.to_owned()])
}
