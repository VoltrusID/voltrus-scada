//! Built-in HTTPS (`tls:` in config.yaml, docs/https.md).
//!
//! One port serves both: a connection that starts with a TLS handshake is
//! HTTPS; a plain one is served only to this computer (health checks, the
//! station console, a reverse proxy) and otherwise redirected to HTTPS, so a
//! password never crosses the network in the clear.
//!
//! Handshakes run beside each other, each with a time limit, so a client that
//! connects and says nothing holds up nobody. The certificate files are read
//! again when they change: a renewed one needs no restart.

use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime};

use anyhow::Context as _;
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc};
use tokio_rustls::rustls::server::{ClientHello, ResolvesServerCert};
use tokio_rustls::rustls::sign::CertifiedKey;
use tokio_rustls::rustls::{self, ServerConfig};
use tokio_rustls::server::TlsStream;

/// `tls:` in config.yaml. Present, even empty, it turns HTTPS on.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TlsConfig {
    /// The certificate chain (PEM), the server's own first. With neither
    /// file named, the server makes a self-signed one beside the database.
    pub cert_file: Option<PathBuf>,
    /// Its private key (PEM: PKCS#8, PKCS#1 or SEC1).
    pub key_file: Option<PathBuf>,
    /// More names and addresses for the self-signed certificate; this
    /// computer's name and `localhost` are always in it.
    pub hosts: Vec<String>,
}

/// How long a new connection may take to say what it is and finish its
/// handshake.
const HANDSHAKE_LIMIT: Duration = Duration::from_secs(10);
/// Handshakes under way at once; more wait in the system's queue.
const HANDSHAKES: usize = 256;
/// How often the certificate files are looked at.
const RELOAD_EVERY: Duration = Duration::from_secs(60);
/// The first byte of a TLS handshake record.
const TLS_HANDSHAKE: u8 = 0x16;
/// The longest request head read to answer with a redirect.
const HEAD_LIMIT: usize = 8 * 1024;

/// A self-signed certificate is made again at a start once it is this old;
/// it lasts [`OWN_DAYS`].
const RENEW_OWN_AFTER: Duration = Duration::from_secs(300 * 24 * 3600);
/// The longest browsers accept.
const OWN_DAYS: i64 = 397;

/// Whether this process serves HTTPS itself.
static SERVING: AtomicBool = AtomicBool::new(false);

/// Requests from the network come over HTTPS from here on (see [`covers`]).
pub fn mark_serving() {
    SERVING.store(true, Ordering::Relaxed);
}

/// Whether a request from `peer` came over the built-in HTTPS: with it on,
/// only this computer is served in the clear.
pub fn covers(peer: &SocketAddr) -> bool {
    SERVING.load(Ordering::Relaxed) && !is_local(peer)
}

fn is_local(peer: &SocketAddr) -> bool {
    peer.ip().to_canonical().is_loopback()
}

// ── Certificates ──────────────────────────────────────────────────────────

/// The certificate in use, replaced when its files change.
#[derive(Debug)]
struct Certificate {
    cert_file: PathBuf,
    key_file: PathBuf,
    current: RwLock<Arc<CertifiedKey>>,
    /// When the files changed last, read before they were loaded: a change
    /// in between is then seen as one.
    loaded: [Option<SystemTime>; 2],
}

impl ResolvesServerCert for Certificate {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(
            self.current
                .read()
                .unwrap_or_else(|held| held.into_inner())
                .clone(),
        )
    }
}

fn load(cert_file: &Path, key_file: &Path) -> anyhow::Result<CertifiedKey> {
    let read = |path: &Path, what: &str| {
        std::fs::read(path)
            .with_context(|| format!("tls: cannot read the {what} {}", path.display()))
    };
    let chain = rustls_pemfile::certs(&mut read(cert_file, "certificate")?.as_slice())
        .collect::<Result<Vec<_>, _>>()
        .with_context(|| format!("tls: {} is not a PEM certificate", cert_file.display()))?;
    anyhow::ensure!(
        !chain.is_empty(),
        "tls: no certificate in {}",
        cert_file.display()
    );
    let key = rustls_pemfile::private_key(&mut read(key_file, "private key")?.as_slice())
        .with_context(|| format!("tls: {} is not a PEM key", key_file.display()))?
        .with_context(|| format!("tls: no private key in {}", key_file.display()))?;
    let key = rustls::crypto::ring::sign::any_supported_type(&key)
        .with_context(|| format!("tls: the key in {} is not supported", key_file.display()))?;
    let certified = CertifiedKey::new(chain, key);
    match certified.keys_match() {
        // Unknown: a key type that cannot tell. The handshake will.
        Ok(()) | Err(rustls::Error::InconsistentKeys(rustls::InconsistentKeys::Unknown)) => {
            Ok(certified)
        }
        Err(_) => anyhow::bail!(
            "tls: {} does not belong to the certificate {}",
            key_file.display(),
            cert_file.display()
        ),
    }
}

fn changed_at(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
}

impl Certificate {
    fn open(cert_file: PathBuf, key_file: PathBuf) -> anyhow::Result<Self> {
        let loaded = [changed_at(&cert_file), changed_at(&key_file)];
        Ok(Self {
            current: RwLock::new(Arc::new(load(&cert_file, &key_file)?)),
            cert_file,
            key_file,
            loaded,
        })
    }

    /// Take the files as they are now. A pair that does not load (half
    /// written, wrong key) leaves the running one in place.
    fn reload(&self) -> bool {
        match load(&self.cert_file, &self.key_file) {
            Ok(certified) => {
                *self
                    .current
                    .write()
                    .unwrap_or_else(|held| held.into_inner()) = Arc::new(certified);
                tracing::info!("HTTPS: certificate {} reloaded", self.cert_file.display());
                true
            }
            Err(error) => {
                tracing::warn!("HTTPS: keeping the certificate in use: {error:#}");
                false
            }
        }
    }

    async fn watch(self: Arc<Self>, every: Duration) {
        let mut seen = self.loaded;
        loop {
            tokio::time::sleep(every).await;
            let now = [changed_at(&self.cert_file), changed_at(&self.key_file)];
            if now != seen && self.reload() {
                seen = now;
            }
        }
    }
}

/// Where the self-signed pair is kept: `tls/` beside the database.
fn own_files(db_path: &str) -> (PathBuf, PathBuf) {
    let dir = Path::new(db_path)
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join("tls");
    (dir.join("server.crt"), dir.join("server.key"))
}

/// The pair to serve with: the configured files, or the server's own, made
/// on the first start and kept, so browsers that trusted it still do.
fn files(config: &TlsConfig, db_path: &str) -> anyhow::Result<(PathBuf, PathBuf)> {
    match (&config.cert_file, &config.key_file) {
        (Some(cert), Some(key)) => Ok((cert.clone(), key.clone())),
        (None, None) => {
            let (cert, key) = own_files(db_path);
            let old = changed_at(&cert)
                .and_then(|made| made.elapsed().ok())
                .is_some_and(|age| age > RENEW_OWN_AFTER);
            if old || !(cert.exists() && key.exists()) {
                make_own(&config.hosts, &cert, &key)?;
            }
            Ok((cert, key))
        }
        _ => anyhow::bail!("tls: set both cert_file and key_file, or neither"),
    }
}

fn make_own(hosts: &[String], cert_file: &Path, key_file: &Path) -> anyhow::Result<()> {
    let mut names = vec!["localhost".to_owned(), "127.0.0.1".into(), "::1".into()];
    names.extend(sysinfo::System::host_name());
    names.extend(hosts.iter().map(|host| host.trim().to_owned()));
    names.retain(|name| !name.is_empty());
    let mut seen = std::collections::HashSet::new();
    names.retain(|name| seen.insert(name.to_lowercase()));

    let mut params = rcgen::CertificateParams::new(names.clone())
        .context("tls: a name in hosts is not valid")?;
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "Voltrus SCADA");
    params.not_before = time::OffsetDateTime::now_utc() - time::Duration::days(1);
    params.not_after = params.not_before + time::Duration::days(OWN_DAYS);
    params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let key = rcgen::KeyPair::generate().context("tls: could not make a key")?;
    let cert = params
        .self_signed(&key)
        .context("tls: could not make a certificate")?;

    let dir = cert_file.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)
        .with_context(|| format!("tls: cannot create {}", dir.display()))?;
    write_private(key_file, key.serialize_pem().as_bytes())
        .with_context(|| format!("tls: cannot write {}", key_file.display()))?;
    std::fs::write(cert_file, cert.pem())
        .with_context(|| format!("tls: cannot write {}", cert_file.display()))?;
    tracing::info!(
        "HTTPS: made a self-signed certificate for {} in {}",
        names.join(", "),
        dir.display()
    );
    Ok(())
}

/// A file only this account can read, from its first byte on.
fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)?.write_all(data)
}

// ── Connections ───────────────────────────────────────────────────────────

/// A connection as the web server sees it: HTTPS, or plain from this
/// computer (and from anywhere when HTTPS is off).
pub enum Stream {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

macro_rules! on_stream {
    ($self:ident, $stream:ident => $call:expr) => {
        match $self.get_mut() {
            Self::Plain($stream) => $call,
            Self::Tls($stream) => $call,
        }
    };
}

impl AsyncRead for Stream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        on_stream!(self, stream => Pin::new(stream).poll_read(cx, buf))
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        on_stream!(self, stream => Pin::new(stream).poll_write(cx, buf))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        on_stream!(self, stream => Pin::new(stream).poll_flush(cx))
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        on_stream!(self, stream => Pin::new(stream).poll_shutdown(cx))
    }
}

/// The server's listener, with or without HTTPS.
pub enum Listener {
    Plain(TcpListener),
    Tls {
        ready: mpsc::Receiver<(Stream, SocketAddr)>,
        addr: SocketAddr,
    },
}

/// Listen on `addr`: HTTPS with a `tls` block, else plain.
pub async fn bind(addr: &str, tls: Option<&TlsConfig>, db_path: &str) -> anyhow::Result<Listener> {
    let Some(config) = tls else {
        return Ok(Listener::Plain(TcpListener::bind(addr).await?));
    };
    let (cert_file, key_file) = files(config, db_path)?;
    let certificate = Arc::new(Certificate::open(cert_file, key_file)?);
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut server = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .context("tls: no usable protocol version")?
        .with_no_client_auth()
        .with_cert_resolver(certificate.clone());
    // WebSockets need HTTP/1.1.
    server.alpn_protocols = vec![b"http/1.1".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));

    let listener = TcpListener::bind(addr).await?;
    let addr = listener.local_addr()?;
    let (tx, ready) = mpsc::channel(64);
    tokio::spawn(async move {
        tokio::select! {
            () = accept_loop(listener, acceptor, tx.clone()) => {}
            () = certificate.watch(RELOAD_EVERY) => {}
            // The server stopped listening.
            () = tx.closed() => {}
        }
    });
    Ok(Listener::Tls { ready, addr })
}

async fn accept_loop(
    listener: TcpListener,
    acceptor: tokio_rustls::TlsAcceptor,
    ready: mpsc::Sender<(Stream, SocketAddr)>,
) {
    let slots = Arc::new(Semaphore::new(HANDSHAKES));
    loop {
        let Ok(slot) = slots.clone().acquire_owned().await else {
            return;
        };
        let (tcp, peer) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(error) => {
                // Out of file handles, most likely: give it a moment.
                tracing::warn!("HTTPS: could not accept a connection: {error}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        let (acceptor, ready) = (acceptor.clone(), ready.clone());
        tokio::spawn(async move {
            let _slot = slot;
            match tokio::time::timeout(HANDSHAKE_LIMIT, open(tcp, peer, &acceptor)).await {
                Ok(Ok(Some(stream))) => {
                    let _ = ready.send((stream, peer)).await;
                }
                Ok(Ok(None)) => {}
                Ok(Err(error)) => tracing::debug!("HTTPS: {peer}: {error}"),
                Err(_) => tracing::debug!("HTTPS: {peer} did not finish its handshake"),
            }
        });
    }
}

/// The connection ready to serve; `None` when it was answered here.
async fn open(
    mut tcp: TcpStream,
    peer: SocketAddr,
    acceptor: &tokio_rustls::TlsAcceptor,
) -> io::Result<Option<Stream>> {
    let _ = tcp.set_nodelay(true);
    let mut first = [0u8; 1];
    if tcp.peek(&mut first).await? == 0 {
        return Ok(None);
    }
    if first[0] == TLS_HANDSHAKE {
        let stream = acceptor.accept(tcp).await?;
        return Ok(Some(Stream::Tls(Box::new(stream))));
    }
    if is_local(&peer) {
        return Ok(Some(Stream::Plain(tcp)));
    }
    let head = read_head(&mut tcp).await?;
    tcp.write_all(redirect(&head).as_bytes()).await?;
    tcp.shutdown().await?;
    Ok(None)
}

async fn read_head(tcp: &mut TcpStream) -> io::Result<String> {
    let mut head = Vec::new();
    let mut chunk = [0u8; 1024];
    while head.len() < HEAD_LIMIT && !head.windows(4).any(|end| end == b"\r\n\r\n") {
        match tcp.read(&mut chunk).await? {
            0 => break,
            n => head.extend_from_slice(&chunk[..n]),
        }
    }
    Ok(String::from_utf8_lossy(&head).into_owned())
}

/// The answer to a plain request from the network: the same address over
/// HTTPS for a page, a refusal for anything that carries data, whose body
/// (a password, a write) has then already crossed the network once.
fn redirect(head: &str) -> String {
    let mut lines = head.split("\r\n");
    let mut request = lines.next().unwrap_or("").split(' ');
    let (method, path) = (request.next().unwrap_or(""), request.next().unwrap_or(""));
    let host = lines
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("host"))
        .map(|(_, value)| value.trim())
        // Only what a host can be: it goes into a header.
        .filter(|host| {
            !host.is_empty()
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._:[]".contains(&b))
        });
    let path_ok = path.starts_with('/') && path.bytes().all(|b| (0x21..0x7f).contains(&b));
    let body = "This server only answers over HTTPS. Use https:// in the address.\n";
    match host {
        Some(host) if path_ok && matches!(method, "GET" | "HEAD") => format!(
            "HTTP/1.1 308 Permanent Redirect\r\nLocation: https://{host}{path}\r\nCache-Control: no-store\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ),
        _ => format!(
            "HTTP/1.1 426 Upgrade Required\r\nUpgrade: TLS/1.2, HTTP/1.1\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    }
}

impl axum::serve::Listener for Listener {
    type Io = Stream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Stream, SocketAddr) {
        match self {
            Self::Plain(listener) => {
                let (tcp, peer) = axum::serve::Listener::accept(listener).await;
                if let Err(error) = tcp.set_nodelay(true) {
                    tracing::debug!("failed to set TCP_NODELAY on accepted socket: {error}");
                }
                (Stream::Plain(tcp), peer)
            }
            Self::Tls { ready, .. } => match ready.recv().await {
                Some(accepted) => accepted,
                // The accept loop never ends while this end is open.
                None => std::future::pending().await,
            },
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        match self {
            Self::Plain(listener) => listener.local_addr(),
            Self::Tls { addr, .. } => Ok(*addr),
        }
    }
}

#[cfg(test)]
#[path = "tls_listener_tests.rs"]
mod tests;
