//! The connection to the broker: connect, send the queue in order, wait for
//! the acknowledgements, reconnect with a backoff when anything goes wrong.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

use super::packet::{self, CONNACK, PINGRESP, PUBACK, Packet};
use super::{CONNECTED, MqttPublisherConfig, Shared};

/// Longest wait between two connection attempts.
const MAX_BACKOFF: Duration = Duration::from_secs(5);
/// How long the broker may take to acknowledge a batch or answer a ping.
const ACK_TIMEOUT: Duration = Duration::from_secs(10);

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

struct Conn {
    io: Box<dyn Io>,
    buf: Vec<u8>,
    next_pkid: u16,
}

impl Conn {
    async fn send(&mut self, bytes: &[u8]) -> Result<()> {
        self.io
            .write_all(bytes)
            .await
            .context("write to the broker")
    }

    /// The next whole packet from the broker.
    async fn read(&mut self) -> Result<Packet> {
        loop {
            if let Some(p) = packet::parse(&mut self.buf)? {
                return Ok(p);
            }
            let mut chunk = [0u8; 4096];
            let n = self
                .io
                .read(&mut chunk)
                .await
                .context("read from the broker")?;
            if n == 0 {
                bail!("the broker closed the connection");
            }
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }

    fn pkid(&mut self) -> u16 {
        self.next_pkid = self.next_pkid.wrapping_add(1).max(1);
        self.next_pkid
    }
}

pub(super) async fn run(config: Arc<MqttPublisherConfig>, shared: Arc<Shared>) {
    let mut backoff = Duration::from_millis(500);
    let mut last_error = String::new();
    loop {
        match connect(&config).await {
            Ok(mut conn) => {
                CONNECTED.store(true, Ordering::Relaxed);
                tracing::info!("MQTT publisher: connected to {}", config.host);
                backoff = Duration::from_millis(500);
                last_error.clear();
                let e = serve(&config, &shared, &mut conn).await;
                CONNECTED.store(false, Ordering::Relaxed);
                tracing::warn!(
                    "MQTT publisher: connection lost ({e:#}); messages wait in the spool"
                );
            }
            Err(e) => {
                let msg = format!("{e:#}");
                if msg != last_error {
                    tracing::warn!("MQTT publisher: cannot connect to {}: {msg}", config.host);
                    last_error = msg;
                }
            }
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

async fn connect(config: &MqttPublisherConfig) -> Result<Conn> {
    let port = config.port.unwrap_or(if config.tls { 8883 } else { 1883 });
    let tcp = tokio::time::timeout(
        Duration::from_secs(10),
        TcpStream::connect((config.host.as_str(), port)),
    )
    .await
    .context("connect timed out")??;
    tcp.set_nodelay(true).ok();
    let io: Box<dyn Io> = if config.tls {
        Box::new(tls(config, tcp).await?)
    } else {
        Box::new(tcp)
    };
    let mut conn = Conn {
        io,
        buf: Vec::new(),
        next_pkid: 0,
    };
    let client_id = config.client_id.clone().unwrap_or_else(|| {
        format!(
            "voltrus-{}",
            sysinfo::System::host_name().unwrap_or_else(|| "scada".into())
        )
    });
    conn.send(&packet::connect(
        &client_id,
        config.keep_alive_secs,
        config.username.as_deref(),
        config.password.as_deref(),
    ))
    .await?;
    let ack = tokio::time::timeout(ACK_TIMEOUT, conn.read())
        .await
        .context("no CONNACK")??;
    if ack.kind != CONNACK || ack.body.len() < 2 {
        bail!("unexpected answer to CONNECT");
    }
    match ack.body[1] {
        0 => Ok(conn),
        4 => bail!("bad user name or password"),
        5 => bail!("not authorised"),
        rc => bail!("connection refused (code {rc})"),
    }
}

async fn tls(
    config: &MqttPublisherConfig,
    tcp: TcpStream,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>> {
    let mut roots = tokio_rustls::rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(ca) = &config.ca_file {
        let pem = std::fs::read(ca).with_context(|| format!("read {ca}"))?;
        for cert in rustls_pemfile::certs(&mut pem.as_slice()) {
            roots.add(cert?).context("add the CA certificate")?;
        }
    }
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let tls = tokio_rustls::rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = tokio_rustls::rustls::pki_types::ServerName::try_from(config.host.clone())
        .context("broker host name")?;
    tokio_rustls::TlsConnector::from(Arc::new(tls))
        .connect(name, tcp)
        .await
        .context("TLS handshake with the broker")
}

/// Send the queue while the connection lasts; returns why it ended.
async fn serve(config: &MqttPublisherConfig, shared: &Shared, conn: &mut Conn) -> anyhow::Error {
    let ping_every = Duration::from_secs((config.keep_alive_secs.max(2) / 2) as u64);
    loop {
        // Register for a wake-up before looking, so a push in between is not missed.
        let notified = shared.notified();
        if let Some((seq, batch)) = shared.front() {
            if let Err(e) = send_batch(config, conn, &batch).await {
                return e;
            }
            shared.delivered(seq, batch.len());
            continue;
        }
        tokio::select! {
            _ = notified => {}
            _ = tokio::time::sleep(ping_every) => {
                if let Err(e) = ping(conn).await {
                    return e;
                }
            }
            p = conn.read() => {
                // Nothing is expected while idle; a closed socket ends here.
                if let Err(e) = p {
                    return e;
                }
            }
        }
    }
}

async fn ping(conn: &mut Conn) -> Result<()> {
    conn.send(&packet::pingreq()).await?;
    tokio::time::timeout(ACK_TIMEOUT, async {
        loop {
            if conn.read().await?.kind == PINGRESP {
                return Ok::<_, anyhow::Error>(());
            }
        }
    })
    .await
    .context("no answer to a ping")?
}

/// Publish one batch, in order, and wait until the broker acknowledged all of
/// it (QoS 1).
async fn send_batch(
    config: &MqttPublisherConfig,
    conn: &mut Conn,
    batch: &[super::Message],
) -> Result<()> {
    let mut waiting = std::collections::HashSet::new();
    let mut out = Vec::new();
    for m in batch {
        let pkid = (config.qos == 1).then(|| conn.pkid());
        if let Some(id) = pkid {
            waiting.insert(id);
        }
        out.extend_from_slice(&packet::publish(&m.topic, &m.payload, pkid, config.retain));
    }
    conn.send(&out).await?;
    if waiting.is_empty() {
        return Ok(());
    }
    tokio::time::timeout(ACK_TIMEOUT, async {
        while !waiting.is_empty() {
            let p = conn.read().await?;
            if p.kind == PUBACK
                && let Some(id) = p.pkid()
            {
                waiting.remove(&id);
            }
        }
        Ok::<_, anyhow::Error>(())
    })
    .await
    .context("the broker did not acknowledge in time")?
}
