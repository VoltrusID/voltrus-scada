use super::*;
use axum::serve::{Listener as _, ListenerExt as _};
use tokio_rustls::rustls::pki_types::ServerName;

fn paths(dir: &tempfile::TempDir) -> (PathBuf, PathBuf) {
    (dir.path().join("c.pem"), dir.path().join("k.pem"))
}

/// A client that trusts exactly the certificate in `cert_file`.
fn trusting(cert_file: &Path) -> tokio_rustls::TlsConnector {
    let mut roots = rustls::RootCertStore::empty();
    for cert in rustls_pemfile::certs(&mut std::fs::read(cert_file).unwrap().as_slice()) {
        roots.add(cert.unwrap()).unwrap();
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    tokio_rustls::TlsConnector::from(Arc::new(config))
}

async fn get(mut stream: impl AsyncRead + AsyncWrite + Unpin) -> String {
    stream
        .write_all(b"GET /who HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer).await;
    String::from_utf8_lossy(&answer).into_owned()
}

/// A server on `tls: {}` that answers with the peer it saw.
async fn serving(dir: &tempfile::TempDir) -> (SocketAddr, PathBuf) {
    let db = dir.path().join("data.db");
    let listener = bind(
        "127.0.0.1:0",
        Some(&TlsConfig::default()),
        db.to_str().unwrap(),
    )
    .await
    .unwrap();
    let addr = listener.local_addr().unwrap();
    let app = axum::Router::new().route(
        "/who",
        axum::routing::get(
            |axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<SocketAddr>| async move {
                format!("peer {}", peer.ip())
            },
        ),
    );
    tokio::spawn(async move {
        axum::serve(
            listener.tap_io(|_| {}),
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
    });
    (addr, own_files(db.to_str().unwrap()).0)
}

#[tokio::test]
async fn an_empty_block_serves_https_with_a_certificate_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let (addr, cert) = serving(&dir).await;
    let tcp = TcpStream::connect(addr).await.unwrap();
    let name = ServerName::try_from("localhost").unwrap();
    let tls = trusting(&cert).connect(name, tcp).await.unwrap();
    let answer = get(tls).await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.ends_with("peer 127.0.0.1"), "{answer}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(dir.path().join("tls/server.key"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "only this account reads the key");
    }
}

#[tokio::test]
async fn this_computer_may_still_use_plain_http_on_the_same_port() {
    let dir = tempfile::tempdir().unwrap();
    let (addr, _) = serving(&dir).await;
    let answer = get(TcpStream::connect(addr).await.unwrap()).await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
}

#[tokio::test]
async fn a_client_that_says_nothing_holds_up_nobody() {
    let dir = tempfile::tempdir().unwrap();
    let (addr, cert) = serving(&dir).await;
    let mut silent = Vec::new();
    for _ in 0..20 {
        silent.push(TcpStream::connect(addr).await.unwrap());
    }
    let tcp = TcpStream::connect(addr).await.unwrap();
    let name = ServerName::try_from("localhost").unwrap();
    let answer = tokio::time::timeout(Duration::from_secs(5), async {
        get(trusting(&cert).connect(name, tcp).await.unwrap()).await
    })
    .await
    .expect("served while the others wait");
    assert!(answer.starts_with("HTTP/1.1 200"));
}

#[tokio::test]
async fn a_renewed_certificate_is_taken_and_a_broken_one_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let (cert, key) = paths(&dir);
    make_own(&[], &cert, &key).unwrap();
    let certificate = Arc::new(Certificate::open(cert.clone(), key.clone()).unwrap());
    let first = certificate.current.read().unwrap().cert[0].clone();
    std::fs::write(&cert, "half a file").unwrap();
    assert!(!certificate.reload());
    assert_eq!(certificate.current.read().unwrap().cert[0], first);
    make_own(&[], &cert, &key).unwrap();
    let watcher = tokio::spawn(certificate.clone().watch(Duration::from_millis(20)));
    // Its time of change moves on, whatever the file system's resolution.
    let later = SystemTime::now() + Duration::from_secs(5);
    std::fs::File::options()
        .write(true)
        .open(&cert)
        .unwrap()
        .set_modified(later)
        .unwrap();
    for _ in 0..100 {
        if certificate.current.read().unwrap().cert[0] != first {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_ne!(certificate.current.read().unwrap().cert[0], first);
    watcher.abort();
}

#[test]
fn the_files_are_checked_before_the_server_starts() {
    let dir = tempfile::tempdir().unwrap();
    let (cert, key) = paths(&dir);
    make_own(&["scada.plant".into(), " 10.0.0.5 ".into()], &cert, &key).unwrap();
    assert!(load(&cert, &key).is_ok());
    let other = dir.path().join("other.key");
    make_own(&[], &dir.path().join("other.crt"), &other).unwrap();
    let error = load(&cert, &other).unwrap_err().to_string();
    assert!(error.contains("does not belong"), "{error}");
    let error = load(&dir.path().join("none.pem"), &key)
        .unwrap_err()
        .to_string();
    assert!(error.contains("cannot read the certificate"), "{error}");
    let one = TlsConfig {
        cert_file: Some(cert),
        ..TlsConfig::default()
    };
    assert!(files(&one, "").unwrap_err().to_string().contains("both"));
}

#[test]
fn its_own_certificate_is_kept_and_made_again_when_old() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("data.db");
    let db = db.to_str().unwrap();
    let (cert, _) = files(&TlsConfig::default(), db).unwrap();
    let first = std::fs::read(&cert).unwrap();
    files(&TlsConfig::default(), db).unwrap();
    assert_eq!(
        std::fs::read(&cert).unwrap(),
        first,
        "browsers that trusted it still do"
    );
    let old = SystemTime::now() - RENEW_OWN_AFTER - Duration::from_secs(60);
    std::fs::File::options()
        .write(true)
        .open(&cert)
        .unwrap()
        .set_modified(old)
        .unwrap();
    files(&TlsConfig::default(), db).unwrap();
    assert_ne!(std::fs::read(&cert).unwrap(), first);
}

#[test]
fn a_page_is_redirected_and_data_is_refused() {
    let to = |head: &str| redirect(head);
    let page = to("GET /alarms?x=1 HTTP/1.1\r\nHost: scada.plant:3000\r\n\r\n");
    assert!(page.starts_with("HTTP/1.1 308"), "{page}");
    assert!(page.contains("\r\nLocation: https://scada.plant:3000/alarms?x=1\r\n"));
    assert!(
        to("GET / HTTP/1.1\r\nhost: [fe80::1]:3000\r\n\r\n").contains("https://[fe80::1]:3000/")
    );
    for head in [
        "POST /api/v1/auth/login HTTP/1.1\r\nHost: a\r\n\r\n",
        "GET / HTTP/1.1\r\n\r\n",
        "GET / HTTP/1.1\r\nHost: a/evil\r\n\r\n",
        "GET http://evil/ HTTP/1.1\r\nHost: a\r\n\r\n",
        "",
    ] {
        let answer = to(head);
        assert!(answer.starts_with("HTTP/1.1 426"), "{head:?}: {answer}");
        assert!(!answer.contains("Location"), "{head:?}");
    }
}

#[test]
fn the_config_block_is_strict() {
    let parse = |text: &str| serde_yaml_neo::from_str::<TlsConfig>(text);
    assert_eq!(parse("{}").unwrap(), TlsConfig::default());
    assert!(parse("cert_file: a\nkey_file: b\nhosts: [scada.plant]").is_ok());
    assert!(
        parse("certificate: a").is_err(),
        "a typo must not turn into self-signed"
    );
}
