//! The steps before an OPC UA session: reaching the host, picking the server's
//! endpoint, and saying in plain words why a connection failed and what to do
//! next.
//!
//! Servers (Prosys OPC UA Simulation Server, KEPServerEX, PLC-embedded ones)
//! advertise their endpoints under the computer name they know themselves by,
//! which the SCADA host often cannot resolve. The session therefore always
//! keeps the host and port the device is configured with and takes only the
//! path, security and user-token policies from the server.

use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use opcua::types::{
    ApplicationDescription, EndpointDescription, MessageSecurityMode, StatusCode, UserTokenType,
};

/// The port an `opc.tcp://` URL without one means.
const DEFAULT_PORT: u16 = 4840;

/// How long one TCP connect may take before the next address (or a clear
/// error) is tried. Without it a host that drops packets keeps the connect
/// waiting for the operating system's limit.
const REACH_WAIT: Duration = Duration::from_secs(5);

/// An `opc.tcp://host:port/path` URL, split.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpcUrl {
    /// Host name or address, IPv6 without brackets.
    pub host: String,
    pub port: u16,
    /// The path with its leading `/`, or empty.
    pub path: String,
}

impl OpcUrl {
    pub fn parse(url: &str) -> Result<Self, String> {
        let trimmed = url.trim();
        let rest = trimmed
            .get(..10)
            .filter(|scheme| scheme.eq_ignore_ascii_case("opc.tcp://"))
            .map(|_| &trimmed[10..])
            .ok_or_else(|| {
                format!(
                    "\"{trimmed}\" is not an opc.tcp:// address (for example opc.tcp://192.168.1.20:4840)"
                )
            })?;
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            let (host, after) = v6
                .split_once(']')
                .ok_or_else(|| format!("\"{trimmed}\" has an unclosed [ in its address"))?;
            (host, after.strip_prefix(':'))
        } else {
            match authority.rsplit_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            }
        };
        if host.is_empty() {
            return Err(format!("\"{trimmed}\" has no host name or address"));
        }
        let port = match port {
            None | Some("") => DEFAULT_PORT,
            Some(port) => port
                .parse()
                .map_err(|_| format!("\"{port}\" in \"{trimmed}\" is not a port number"))?,
        };
        Ok(Self {
            host: host.to_string(),
            port,
            path: path.trim_end_matches('/').to_string(),
        })
    }

    pub fn host_port(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    pub fn to_url(&self) -> String {
        format!("opc.tcp://{}{}", self.host_port(), self.path)
    }

    /// The server's advertised endpoint URL with this URL's host and port: the
    /// path the server serves under, at the address this host can reach.
    pub fn with_path_of(&self, advertised: &str) -> String {
        let path = OpcUrl::parse(advertised)
            .map(|u| u.path)
            .unwrap_or_else(|_| self.path.clone());
        OpcUrl {
            path,
            ..self.clone()
        }
        .to_url()
    }
}

/// Resolve `url`'s host and open a TCP connection to it, trying every address
/// it resolves to (`localhost` is often `::1` first, while many servers listen
/// on IPv4 only). Returns the URL with the address that answered.
pub(crate) async fn reach(url: &OpcUrl) -> Result<OpcUrl, String> {
    let addrs: Vec<SocketAddr> = match tokio::net::lookup_host((url.host.as_str(), url.port)).await
    {
        Ok(addrs) => addrs.collect(),
        Err(_) => Vec::new(),
    };
    if addrs.is_empty() {
        return Err(format!(
            "OPC-UA connection failed: this computer cannot resolve the host name \"{}\". Use the \
             server's IP address instead (for example opc.tcp://192.168.1.20:{}{}), or add the \
             name to DNS or the hosts file",
            url.host, url.port, url.path
        ));
    }
    let mut refused = false;
    for addr in &addrs {
        match tokio::time::timeout(REACH_WAIT, tokio::net::TcpStream::connect(addr)).await {
            Ok(Ok(_stream)) => {
                // Keep a name when its first address works; else pin the address.
                if addr == &addrs[0] {
                    return Ok(url.clone());
                }
                return Ok(OpcUrl {
                    host: addr.ip().to_string(),
                    ..url.clone()
                });
            }
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => refused = true,
            _ => {}
        }
    }
    if refused {
        Err(format!(
            "OPC-UA connection failed: nothing is listening on {} (connection refused). Check that \
             the OPC UA server is running and the port is right",
            url.host_port()
        ))
    } else {
        Err(format!(
            "OPC-UA connection failed: {} did not answer within {} s. Check the address, the \
             network, and that a firewall on the server allows TCP port {}",
            url.host_port(),
            REACH_WAIT.as_secs(),
            url.port
        ))
    }
}

/// GetEndpoints failed although the port took the connection.
pub(crate) fn discovery_failed(url: &OpcUrl, error: &str) -> String {
    let hint = if url.path.is_empty() {
        " Some servers answer only at their full endpoint URL, path included \
         (for example opc.tcp://<host>:53530/OPCUA/SimulationServer)"
    } else {
        " Check the path after the port"
    };
    format!(
        "OPC-UA connection failed: {} took the connection but did not answer GetEndpoints \
         ({error}). Check that this is the OPC UA port.{hint}",
        url.host_port()
    )
}

pub(crate) fn mode_name(mode: MessageSecurityMode) -> &'static str {
    match mode {
        MessageSecurityMode::Sign => "Sign",
        MessageSecurityMode::SignAndEncrypt => "SignAndEncrypt",
        _ => "None",
    }
}

pub(crate) fn policy_name(uri: &str) -> &str {
    match uri.rsplit_once('#') {
        Some((_, name)) => name,
        None if uri.is_empty() => "None",
        None => uri,
    }
}

/// Whether GetEndpoints answered with discovery endpoints only: none takes any
/// login. Prosys OPC UA Simulation Server does this at a URL without its path
/// (one None endpoint at the root), and CreateSession there fails with
/// BadServiceUnsupported.
pub(crate) fn discovery_only(endpoints: &[EndpointDescription]) -> bool {
    !endpoints.is_empty()
        && endpoints
            .iter()
            .all(|e| e.user_identity_tokens.as_ref().is_none_or(|t| t.is_empty()))
}

/// The path of the server FindServers lists with a discovery URL that has one,
/// a URL on `port` first: where the server's own endpoints are.
pub(crate) fn server_path(servers: &[ApplicationDescription], port: u16) -> Option<String> {
    let urls: Vec<OpcUrl> = servers
        .iter()
        .flat_map(|s| s.discovery_urls.iter().flatten())
        .filter_map(|u| OpcUrl::parse(u.as_ref()).ok())
        .filter(|u| !u.path.is_empty())
        .collect();
    urls.iter()
        .find(|u| u.port == port)
        .or(urls.first())
        .map(|u| u.path.clone())
}

/// The server endpoint with `policy_uri` and `mode`, at the address in
/// `typed`. One whose path matches the typed URL wins; any path does when none
/// matches: a server that answered GetEndpoints on this port is the server
/// meant.
pub(crate) fn select_endpoint(
    endpoints: &[EndpointDescription],
    typed: &OpcUrl,
    policy_uri: &str,
    mode: MessageSecurityMode,
) -> Result<EndpointDescription, String> {
    let fits = |e: &&EndpointDescription| {
        e.security_mode == mode
            && e.security_policy_uri
                .as_ref()
                .eq_ignore_ascii_case(policy_uri)
    };
    let same_path = |e: &&EndpointDescription| {
        OpcUrl::parse(e.endpoint_url.as_ref())
            .is_ok_and(|u| u.path.eq_ignore_ascii_case(&typed.path))
    };
    let chosen = endpoints
        .iter()
        .filter(fits)
        .find(same_path)
        .or_else(|| endpoints.iter().find(fits));
    let Some(chosen) = chosen else {
        let mut offered: Vec<String> = endpoints
            .iter()
            .map(|e| {
                format!(
                    "{} / {}",
                    policy_name(e.security_policy_uri.as_ref()),
                    mode_name(e.security_mode)
                )
            })
            .collect();
        offered.sort();
        offered.dedup();
        return Err(format!(
            "OPC-UA connection failed: the server does not offer security {} / {} \
             (BadSecurityPolicyRejected). It offers: {}",
            policy_name(policy_uri),
            mode_name(mode),
            if offered.is_empty() {
                "no endpoints".to_string()
            } else {
                offered.join(", ")
            }
        ));
    };
    let mut endpoint = chosen.clone();
    endpoint.endpoint_url = typed.with_path_of(chosen.endpoint_url.as_ref()).into();
    Ok(endpoint)
}

/// Refuse up front a login the endpoint does not take, saying which it does.
pub(crate) fn check_login(endpoint: &EndpointDescription, user_name: bool) -> Result<(), String> {
    let offered: Vec<UserTokenType> = endpoint
        .user_identity_tokens
        .iter()
        .flatten()
        .map(|policy| policy.token_type)
        .collect();
    let wanted = if user_name {
        UserTokenType::UserName
    } else {
        UserTokenType::Anonymous
    };
    if offered.is_empty() || offered.contains(&wanted) {
        return Ok(());
    }
    let mut names: Vec<&str> = offered
        .iter()
        .map(|t| match t {
            UserTokenType::Anonymous => "anonymous",
            UserTokenType::UserName => "user name and password",
            UserTokenType::Certificate => "user certificate",
            _ => "issued token",
        })
        .collect();
    names.sort_unstable();
    names.dedup();
    Err(if user_name {
        format!(
            "OPC-UA connection refused: this endpoint does not take a user name and password \
             (BadIdentityTokenRejected). It accepts: {}",
            names.join(", ")
        )
    } else {
        format!(
            "OPC-UA connection refused: the server does not allow anonymous logins \
             (BadIdentityTokenRejected). Set a user name and password (it accepts: {})",
            names.join(", ")
        )
    })
}

/// What was being tried when a connection failed, for the explanation.
pub(crate) struct Attempt<'a> {
    pub address: &'a str,
    pub secure: bool,
    pub user_name: bool,
    pub pki_dir: &'a Path,
    /// The server certificate is already in `<pki_dir>/trusted`, so a
    /// certificate refusal came from the server, not from this side.
    pub server_trusted: bool,
}

fn is(status: StatusCode, code: StatusCode) -> bool {
    status.sub_code() == code.sub_code()
}

/// A failed connection's status in plain words, with the next step. The
/// status name stays in the text (logs and callers match on it).
pub(crate) fn explain(status: StatusCode, attempt: &Attempt<'_>) -> String {
    let code = format!("{status}");
    let name = code
        .split(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .unwrap_or(&code)
        .to_string();
    let trusted = attempt.pki_dir.join("trusted");
    let rejected = attempt.pki_dir.join("rejected");
    let own = attempt.pki_dir.join("own").join("cert.der");
    let refused_certificate = is(status, StatusCode::BadSecurityChecksFailed)
        || is(status, StatusCode::BadCertificateUntrusted)
        || is(status, StatusCode::BadCertificateInvalid)
        || is(status, StatusCode::BadCertificateUseNotAllowed)
        || is(status, StatusCode::BadCertificateChainIncomplete);
    if attempt.secure && refused_certificate && !attempt.server_trusted {
        return format!(
            "OPC-UA connection refused: the server certificate is not trusted ({name}). It was \
             saved to {}; check that it is this server's certificate, move it to {} and try again",
            rejected.display(),
            trusted.display()
        );
    }
    if attempt.secure && refused_certificate {
        return format!(
            "OPC-UA connection refused: the server rejected the Voltrus client certificate \
             ({name}). Servers turn away unknown client certificates on secure connections until \
             someone trusts them: trust it on the server (Prosys Simulation Server: Certificates \
             tab, right-click, Trust; other servers: move it from the server's PKI rejected folder \
             to trusted), then wait for the next retry. The Voltrus certificate is {}",
            own.display()
        );
    }
    if is(status, StatusCode::BadUserAccessDenied)
        || is(status, StatusCode::BadIdentityTokenRejected)
        || is(status, StatusCode::BadIdentityTokenInvalid)
    {
        return if attempt.user_name {
            format!(
                "OPC-UA connection refused: the server refused the user name or password \
                 ({name}). Check both (they are case sensitive) and that the user exists on the \
                 server"
            )
        } else {
            format!(
                "OPC-UA connection refused: the server refused an anonymous login ({name}). Set \
                 a user name and password the server knows"
            )
        };
    }
    if is(status, StatusCode::BadCertificateTimeInvalid)
        || is(status, StatusCode::BadCertificateIssuerTimeInvalid)
    {
        return format!(
            "OPC-UA connection refused: a certificate is outside its valid dates ({name}). Check \
             the clocks of this computer and of the server"
        );
    }
    if is(status, StatusCode::BadTooManySessions) || is(status, StatusCode::BadTcpServerTooBusy) {
        return format!(
            "OPC-UA connection refused: the server is at its session limit ({name}). Close other \
             clients' sessions or raise the limit on the server"
        );
    }
    if is(status, StatusCode::BadSecurityPolicyRejected)
        || is(status, StatusCode::BadSecurityModeRejected)
    {
        return format!(
            "OPC-UA connection refused: the server refused the security policy or mode ({name})"
        );
    }
    if is(status, StatusCode::BadConnectionClosed)
        || is(status, StatusCode::BadCommunicationError)
        || is(status, StatusCode::BadConnectionRejected)
    {
        let hint = if attempt.secure {
            format!(
                ". On a secure connection this often means the server rejected the Voltrus \
                 client certificate ({}): trust it on the server",
                own.display()
            )
        } else {
            String::new()
        };
        return format!(
            "OPC-UA connection failed: the server at {} closed the connection ({name}){hint}",
            attempt.address
        );
    }
    if attempt.secure {
        return format!(
            "OPC-UA connection failed: {code} (a secure endpoint needs the server certificate in \
             {}; a refused one is in {})",
            trusted.display(),
            rejected.display()
        );
    }
    format!("OPC-UA connection failed: {code}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use opcua::types::{UAString, UserTokenPolicy};

    fn endpoint(
        url: &str,
        policy: &str,
        mode: MessageSecurityMode,
        tokens: &[UserTokenType],
    ) -> EndpointDescription {
        EndpointDescription {
            endpoint_url: url.into(),
            security_policy_uri: policy.into(),
            security_mode: mode,
            user_identity_tokens: Some(
                tokens
                    .iter()
                    .map(|t| UserTokenPolicy {
                        token_type: *t,
                        policy_id: UAString::from("p"),
                        ..Default::default()
                    })
                    .collect(),
            ),
            ..Default::default()
        }
    }

    const NONE: &str = "http://opcfoundation.org/UA/SecurityPolicy#None";
    const B256: &str = "http://opcfoundation.org/UA/SecurityPolicy#Basic256Sha256";

    /// What Prosys OPC UA Simulation Server advertises from a computer called WIN11-VM.
    fn prosys() -> Vec<EndpointDescription> {
        let url = "opc.tcp://WIN11-VM:53530/OPCUA/SimulationServer";
        let all = [UserTokenType::Anonymous, UserTokenType::UserName];
        vec![
            endpoint(url, NONE, MessageSecurityMode::None, &all),
            endpoint(url, B256, MessageSecurityMode::Sign, &all),
            endpoint(url, B256, MessageSecurityMode::SignAndEncrypt, &all),
        ]
    }

    #[test]
    fn parses_opc_tcp_urls() {
        let u = OpcUrl::parse(" opc.tcp://10.211.55.3:53530/OPCUA/SimulationServer/ ").unwrap();
        assert_eq!(
            u,
            OpcUrl {
                host: "10.211.55.3".into(),
                port: 53530,
                path: "/OPCUA/SimulationServer".into()
            }
        );
        assert_eq!(OpcUrl::parse("opc.tcp://plc").unwrap().port, 4840);
        assert_eq!(OpcUrl::parse("OPC.TCP://plc:49320").unwrap().port, 49320);
        let v6 = OpcUrl::parse("opc.tcp://[fe80::1]:4840/x").unwrap();
        assert_eq!(v6.host, "fe80::1");
        assert_eq!(v6.to_url(), "opc.tcp://[fe80::1]:4840/x");
        assert!(OpcUrl::parse("http://plc:4840").is_err());
        assert!(OpcUrl::parse("opc.tcp://:4840").is_err());
        assert!(OpcUrl::parse("opc.tcp://plc:port").is_err());
    }

    #[test]
    fn keeps_the_configured_host_and_port_and_takes_the_servers_path() {
        let typed = OpcUrl::parse("opc.tcp://10.211.55.3:53530/OPCUA/SimulationServer").unwrap();
        let chosen =
            select_endpoint(&prosys(), &typed, B256, MessageSecurityMode::SignAndEncrypt).unwrap();
        assert_eq!(
            chosen.endpoint_url.as_ref(),
            "opc.tcp://10.211.55.3:53530/OPCUA/SimulationServer"
        );
        // A port forward (NAT, Docker, a VM) maps another port onto the server's.
        let forwarded = OpcUrl::parse("opc.tcp://localhost:15353").unwrap();
        let chosen =
            select_endpoint(&prosys(), &forwarded, NONE, MessageSecurityMode::None).unwrap();
        assert_eq!(
            chosen.endpoint_url.as_ref(),
            "opc.tcp://localhost:15353/OPCUA/SimulationServer"
        );
    }

    #[test]
    fn a_url_without_the_path_still_finds_the_endpoint() {
        let typed = OpcUrl::parse("opc.tcp://10.211.55.3:53530").unwrap();
        let chosen = select_endpoint(&prosys(), &typed, NONE, MessageSecurityMode::None).unwrap();
        assert_eq!(
            chosen.endpoint_url.as_ref(),
            "opc.tcp://10.211.55.3:53530/OPCUA/SimulationServer"
        );
    }

    #[test]
    fn a_matching_path_wins_over_another_one() {
        let mut endpoints = vec![endpoint(
            "opc.tcp://h:4840/other",
            NONE,
            MessageSecurityMode::None,
            &[],
        )];
        endpoints.extend(prosys());
        let typed = OpcUrl::parse("opc.tcp://h:53530/opcua/simulationserver").unwrap();
        let chosen = select_endpoint(&endpoints, &typed, NONE, MessageSecurityMode::None).unwrap();
        assert_eq!(
            chosen.endpoint_url.as_ref(),
            "opc.tcp://h:53530/OPCUA/SimulationServer"
        );
    }

    #[test]
    fn a_root_url_on_prosys_finds_the_server_path() {
        // What Prosys Simulation Server 2026.2.4 answers at opc.tcp://host:53530.
        let root = vec![endpoint(
            "opc.tcp://127.0.0.1:53530",
            NONE,
            MessageSecurityMode::None,
            &[],
        )];
        assert!(discovery_only(&root));
        assert!(!discovery_only(&prosys()));
        assert!(!discovery_only(&[]));
        let servers = vec![ApplicationDescription {
            discovery_urls: Some(vec![
                "opc.tcp://other:4840/elsewhere".into(),
                "opc.tcp://127.0.0.1:53530/OPCUA/SimulationServer".into(),
            ]),
            ..Default::default()
        }];
        assert_eq!(
            server_path(&servers, 53530).as_deref(),
            Some("/OPCUA/SimulationServer")
        );
        assert_eq!(server_path(&servers, 1).as_deref(), Some("/elsewhere"));
        assert_eq!(server_path(&[], 53530), None);
    }

    #[test]
    fn a_missing_security_mode_lists_what_the_server_offers() {
        let typed = OpcUrl::parse("opc.tcp://h:53530").unwrap();
        let err = select_endpoint(&prosys(), &typed, NONE, MessageSecurityMode::Sign).unwrap_err();
        assert!(err.contains("None / Sign"), "{err}");
        assert!(err.contains("Basic256Sha256 / SignAndEncrypt"), "{err}");
        assert!(err.contains("BadSecurityPolicyRejected"), "{err}");
    }

    #[test]
    fn a_login_the_endpoint_lacks_is_refused_up_front() {
        let users_only = endpoint(
            "opc.tcp://h:1/x",
            NONE,
            MessageSecurityMode::None,
            &[UserTokenType::UserName],
        );
        let err = check_login(&users_only, false).unwrap_err();
        assert!(err.contains("does not allow anonymous"), "{err}");
        assert!(check_login(&users_only, true).is_ok());
        let anonymous_only = endpoint(
            "opc.tcp://h:1/x",
            NONE,
            MessageSecurityMode::None,
            &[UserTokenType::Anonymous],
        );
        assert!(
            check_login(&anonymous_only, true)
                .unwrap_err()
                .contains("user name")
        );
    }

    fn attempt(secure: bool, user_name: bool, server_trusted: bool) -> Attempt<'static> {
        Attempt {
            address: "10.211.55.3:53530",
            secure,
            user_name,
            pki_dir: Path::new("pki"),
            server_trusted,
        }
    }

    #[test]
    fn a_certificate_refusal_names_the_side_that_refused() {
        // The server certificate is not trusted here yet: this side refused it.
        let text = explain(
            StatusCode::BadCertificateUntrusted,
            &attempt(true, false, false),
        );
        assert!(text.contains("server certificate is not trusted"), "{text}");
        assert!(
            text.contains("pki/rejected") && text.contains("pki/trusted"),
            "{text}"
        );
        // Trusted here, refused anyway: the server rejected the client certificate.
        let text = explain(
            StatusCode::BadSecurityChecksFailed,
            &attempt(true, false, true),
        );
        assert!(
            text.contains("rejected the Voltrus client certificate"),
            "{text}"
        );
        assert!(text.contains("pki/own/cert.der"), "{text}");
        assert!(text.contains("BadSecurityChecksFailed"), "{text}");
    }

    #[test]
    fn refused_logins_name_the_cause() {
        let text = explain(
            StatusCode::BadUserAccessDenied,
            &attempt(false, true, false),
        );
        assert!(text.contains("user name or password"), "{text}");
        assert!(text.contains("BadUserAccessDenied"), "{text}");
        let text = explain(
            StatusCode::BadIdentityTokenRejected,
            &attempt(false, false, false),
        );
        assert!(text.contains("anonymous"), "{text}");
    }

    #[test]
    fn other_statuses_keep_their_name() {
        let text = explain(StatusCode::BadNotSupported, &attempt(false, false, false));
        assert_eq!(text, "OPC-UA connection failed: BadNotSupported");
    }

    #[tokio::test]
    async fn an_unresolvable_host_says_to_use_the_ip() {
        let url =
            OpcUrl::parse("opc.tcp://prosys-vm.invalid:53530/OPCUA/SimulationServer").unwrap();
        let err = reach(&url).await.unwrap_err();
        assert!(
            err.contains("cannot resolve the host name \"prosys-vm.invalid\""),
            "{err}"
        );
    }

    #[tokio::test]
    async fn a_closed_port_says_nothing_listens() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let url = OpcUrl::parse(&format!("opc.tcp://127.0.0.1:{port}")).unwrap();
        let err = reach(&url).await.unwrap_err();
        assert!(err.contains("connection refused"), "{err}");
    }
}
