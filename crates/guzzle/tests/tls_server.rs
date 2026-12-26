//! The HTTPS server of the TLS tests: what tls-http-server.php and
//! `TlsHttpServerFixtureTrait` are for upstream.
//!
//! Every connection gets the body `ok`. A tunnel accepts `CONNECT` as an
//! HTTP proxy, then answers as the origin with the two request heads. A
//! chunked server sends the pieces of its response when the test says so,
//! and keeps the connection open.
//!
//! Upstream: none

use std::io::{Read, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use rcgen::{BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, KeyPair};
use rustls::crypto::aws_lc_rs;
use rustls::crypto::aws_lc_rs::kx_group::SECP256R1;
use rustls::pki_types::PrivateKeyDer;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde_json::json;

use crate::support::TempFile;

/// The name of the certificate in a `capath`: OpenSSL's hash of the
/// subject `CN=127.0.0.1`.
pub const CERTIFICATE_HASH: &str = "88d0bdcb";

/// The pieces of the chunked response.
const PIECES: [&str; 3] = [
    "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n1\r\na\r\n",
    "1\r\nb\r\n",
    "1\r\nc\r\n0\r\n\r\n",
];

/// What the server does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Origin,
    Tunnel,
    Chunked,
}

/// A running server.
pub struct TlsServer {
    port: u16,
    /// The file with its certificate.
    pub certificate: TempFile,
    releases: Sender<()>,
}

impl TlsServer {
    /// `startTlsHttpServer()`.
    pub fn start() -> Self {
        Self::with(Mode::Origin, false)
    }

    /// `startTlsHttpServer(null, 'P-256')`.
    pub fn with_p256_only() -> Self {
        Self::with(Mode::Origin, true)
    }

    /// `startTlsHttpServer('tunnel')`.
    pub fn tunnel() -> Self {
        Self::with(Mode::Tunnel, false)
    }

    /// `startTlsHttpServer('chunked')`.
    pub fn chunked() -> Self {
        Self::with(Mode::Chunked, false)
    }

    fn with(mode: Mode, p256_only: bool) -> Self {
        let certificate = TempFile::new();
        let config = Arc::new(config(&certificate, p256_only));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (releases, pieces) = mpsc::channel();
        thread::spawn(move || {
            for connection in listener.incoming() {
                serve(connection.unwrap(), &config, mode, &pieces);
            }
        });
        Self {
            port,
            certificate,
            releases,
        }
    }

    /// `$address`: `127.0.0.1` and the port.
    pub fn address(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    /// The address with another name for the host.
    pub fn address_of(&self, host: &str) -> String {
        format!("{host}:{}", self.port)
    }

    /// `fwrite($pipes[0], "\n")`: sends the next piece.
    pub fn release(&self) {
        self.releases.send(()).unwrap();
    }
}

/// The certificate of `LoopbackTlsSession::createSelfSignedCertificate()`:
/// it has a common name and no alternative names.
fn config(certificate: &TempFile, p256_only: bool) -> ServerConfig {
    let mut params = CertificateParams::new(Vec::new()).unwrap();
    params.distinguished_name = DistinguishedName::new();
    params
        .distinguished_name
        .push(DnType::CommonName, "127.0.0.1");
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let key = KeyPair::generate().unwrap();
    let signed = params.self_signed(&key).unwrap();
    certificate.write(&signed.pem());

    let mut provider = aws_lc_rs::default_provider();
    if p256_only {
        provider.kx_groups = vec![SECP256R1];
    }
    let key = PrivateKeyDer::Pkcs8(key.serialize_der().into());
    ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![signed.der().clone()], key)
        .unwrap()
}

/// Reads up to the empty line. A client that does not trust the certificate
/// ends the handshake here.
fn read_head(stream: &mut impl Read) -> Option<String> {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).ok()? == 0 {
            return None;
        }
        head.push(byte[0]);
    }
    String::from_utf8(head).ok()
}

/// One connection. The client may go at any time, so failures end it.
fn serve(
    mut socket: TcpStream,
    config: &Arc<ServerConfig>,
    mode: Mode,
    pieces: &Receiver<()>,
) -> Option<()> {
    let mut connect = String::new();
    if mode == Mode::Tunnel {
        connect = read_head(&mut socket)?;
        let established = b"HTTP/1.1 200 Connection established\r\n\r\n";
        socket.write_all(established).ok()?;
    }
    let session = ServerConnection::new(Arc::clone(config)).unwrap();
    let mut stream = StreamOwned::new(session, socket);
    let request = read_head(&mut stream)?;
    if mode == Mode::Chunked {
        for piece in PIECES {
            pieces.recv().ok()?;
            stream.write_all(piece.as_bytes()).ok()?;
            stream.flush().ok()?;
        }
        // Open until the test is over.
        return pieces.recv().ok();
    }
    let body = match mode {
        Mode::Tunnel => json!({"connect": connect, "request": request}).to_string(),
        _ => "ok".to_owned(),
    };
    let length = body.len();
    let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
    stream.write_all((head + &body).as_bytes()).ok()?;
    stream.conn.send_close_notify();
    stream.flush().ok()
}
