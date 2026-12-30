//! `voltrus discover`: find devices on the network.
//!
//! Without `--protocol` (and without `-o`) it is the older Modbus TCP scan
//! and prints the same JSON as before. `--protocol` adds the other drivers'
//! cheap probes: S7 (ISO-on-TCP connect and setup), EtherNet/IP
//! (ListIdentity: vendor, product, serial), OPC UA (Hello/Acknowledge on the
//! endpoint), DNP3 (link status to the common outstation addresses) and
//! BACnet/IP (Who-Is broadcast on the local network). Probes only connect
//! and identify; none reads or writes process data.

use std::net::IpAddr;
use std::time::Duration;

use clap::Args;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::client::{CliError, CliResult};
use super::output;
use super::{Global, exit};

#[derive(Args, Debug)]
pub struct DiscoverArgs {
    /// Addresses to scan: a.b.c.d/nn (at most /24) or one address
    #[arg(long, value_name = "CIDR")]
    pub range: Option<String>,
    /// Port (default: each protocol's own: 502, 102, 44818, 4840, 20000, 47808)
    #[arg(long)]
    pub port: Option<u16>,
    /// Protocols, comma separated: modbus, s7, enip, opcua, dnp3, bacnet, or all
    #[arg(long, value_delimiter = ',', value_name = "LIST")]
    pub protocol: Vec<String>,
    /// Milliseconds to wait for each device
    #[arg(long, default_value_t = 500, value_name = "MS")]
    pub timeout_ms: u64,
    /// Accepted for compatibility; the scan reads no configuration
    #[arg(long, value_name = "PATH", hide = true)]
    pub config: Option<String>,
}

const ALL: &[&str] = &["modbus", "s7", "enip", "opcua", "dnp3", "bacnet"];

pub async fn run(g: &Global, a: DiscoverArgs) -> CliResult<i32> {
    let legacy = a.protocol.is_empty() && !output_flag_given();
    let mut protocols: Vec<String> = Vec::new();
    for p in &a.protocol {
        match p.to_ascii_lowercase().as_str() {
            "all" => protocols.extend(ALL.iter().map(|s| s.to_string())),
            "modbus" | "modbus-tcp" => protocols.push("modbus".into()),
            "s7" | "siemens" => protocols.push("s7".into()),
            "enip" | "ethernet-ip" | "ethernetip" | "cip" => protocols.push("enip".into()),
            "opcua" | "opc-ua" => protocols.push("opcua".into()),
            "dnp3" => protocols.push("dnp3".into()),
            "bacnet" => protocols.push("bacnet".into()),
            other => {
                return Err(CliError::usage(format!(
                    "unknown protocol {other:?} (modbus, s7, enip, opcua, dnp3, bacnet, all)"
                )));
            }
        }
    }
    if protocols.is_empty() {
        protocols.push("modbus".into());
    }
    protocols.dedup();
    let needs_range = protocols.iter().any(|p| p != "bacnet");
    if needs_range && a.range.is_none() {
        eprintln!("Usage: voltrus discover --range <CIDR> [--port PORT] [--protocol LIST]");
        return Ok(exit::ERROR);
    }
    if protocols.len() > 1 && a.port.is_some() {
        return Err(CliError::usage("--port goes with one protocol only"));
    }
    let addrs = match &a.range {
        Some(r) => addresses(r)?,
        None => Vec::new(),
    };
    let timeout = Duration::from_millis(a.timeout_ms.max(50));

    if legacy {
        // The older output, unchanged: pretty JSON of the Modbus devices.
        let range = a.range.clone().unwrap_or_default();
        let port = a.port.unwrap_or(502);
        eprintln!("Scanning {range} port {port} for Modbus TCP devices...");
        return match scan_modbus(addrs, port, a.timeout_ms).await {
            Ok(devices) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&devices).unwrap_or_default()
                );
                if devices.is_empty() {
                    eprintln!("No Modbus devices found on {range} port {port}");
                } else {
                    eprintln!("Found {} device(s)", devices.len());
                }
                Ok(exit::OK)
            }
            Err(e) => {
                eprintln!("Scan error: {e}");
                Ok(exit::ERROR)
            }
        };
    }

    let mut found: Vec<Value> = Vec::new();
    for p in &protocols {
        g.note(format!(
            "Scanning {} for {}...",
            if p == "bacnet" {
                "the local network (broadcast)".to_string()
            } else {
                a.range.clone().unwrap_or_default()
            },
            label(p)
        ));
        let mut rows = match p.as_str() {
            "modbus" => scan_modbus(addrs.clone(), a.port.unwrap_or(502), a.timeout_ms)
                .await
                .map_err(CliError::from)?
                .into_iter()
                .map(|d| {
                    json!({
                        "protocol": "modbus", "ip": d.ip, "port": d.port,
                        "detail": format!("unit {}, {} registers answered", d.unit_id, d.responsive_registers.len()),
                        "unit_id": d.unit_id,
                    })
                })
                .collect(),
            "s7" => probe_all(&addrs, a.port.unwrap_or(102), timeout, probe_s7).await,
            "enip" => probe_all(&addrs, a.port.unwrap_or(44818), timeout, probe_enip).await,
            "opcua" => probe_all(&addrs, a.port.unwrap_or(4840), timeout, probe_opcua).await,
            "dnp3" => scan_dnp3(a.range.as_deref().unwrap_or(""), a.port.unwrap_or(20000), a.timeout_ms).await?,
            "bacnet" => scan_bacnet(&addrs, timeout).await?,
            _ => Vec::new(),
        };
        found.append(&mut rows);
    }
    found.sort_by(|x, y| {
        let ip = |v: &Value| v["ip"].as_str().and_then(|s| s.parse::<IpAddr>().ok());
        ip(x)
            .cmp(&ip(y))
            .then_with(|| x["protocol"].as_str().cmp(&y["protocol"].as_str()))
    });
    output::records(
        g.output,
        &found,
        &[
            ("protocol", "PROTOCOL"),
            ("ip", "ADDRESS"),
            ("port", "PORT"),
            ("detail", "DETAIL"),
        ],
    )?;
    g.note(format!("Found {} device(s)", found.len()));
    Ok(exit::OK)
}

/// Whether `-o`/`--output`/`VOLTRUS_OUTPUT` chose a format (the older
/// output is kept only when nothing did).
fn output_flag_given() -> bool {
    std::env::var_os("VOLTRUS_OUTPUT").is_some()
        || std::env::args()
            .any(|a| a == "-o" || a.starts_with("--output") || (a.starts_with("-o") && a.len() > 2))
}

fn label(p: &str) -> &'static str {
    match p {
        "modbus" => "Modbus TCP",
        "s7" => "Siemens S7",
        "enip" => "EtherNet/IP",
        "opcua" => "OPC UA",
        "dnp3" => "DNP3",
        "bacnet" => "BACnet/IP",
        _ => "devices",
    }
}

/// The addresses of a CIDR range, or one address.
pub fn addresses(range: &str) -> CliResult<Vec<IpAddr>> {
    if let Ok(ip) = range.parse::<IpAddr>() {
        return Ok(vec![ip]);
    }
    if let Some(ip) = range
        .strip_suffix("/32")
        .and_then(|s| s.parse::<IpAddr>().ok())
    {
        return Ok(vec![ip]);
    }
    crate::discovery::parse_cidr(range).map_err(|e| CliError::usage(format!("--range: {e:#}")))
}

#[cfg(feature = "modbus")]
async fn scan_modbus(
    addrs: Vec<IpAddr>,
    port: u16,
    timeout_ms: u64,
) -> anyhow::Result<Vec<crate::discovery::DiscoveredDevice>> {
    crate::discovery::scan_addresses(addrs, port, timeout_ms).await
}

#[cfg(not(feature = "modbus"))]
async fn scan_modbus(
    _addrs: Vec<IpAddr>,
    _port: u16,
    _timeout_ms: u64,
) -> anyhow::Result<Vec<crate::discovery::DiscoveredDevice>> {
    anyhow::bail!("this build has no Modbus driver")
}

/// Probe every address (50 at a time).
async fn probe_all<F, Fut>(addrs: &[IpAddr], port: u16, timeout: Duration, probe: F) -> Vec<Value>
where
    F: Fn(IpAddr, u16, Duration) -> Fut + Copy + Send + 'static,
    Fut: std::future::Future<Output = Option<Value>> + Send + 'static,
{
    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(50));
    let mut handles = Vec::new();
    for ip in addrs.iter().copied() {
        let Ok(permit) = sem.clone().acquire_owned().await else {
            break;
        };
        handles.push(tokio::spawn(async move {
            let _p = permit;
            // A probe that hangs past its reads' timeouts is cut off here.
            tokio::time::timeout(timeout * 6, probe(ip, port, timeout))
                .await
                .ok()
                .flatten()
        }));
    }
    let mut out = Vec::new();
    for h in handles {
        if let Ok(Some(v)) = h.await {
            out.push(v);
        }
    }
    out
}

async fn connect(ip: IpAddr, port: u16, timeout: Duration) -> Option<TcpStream> {
    tokio::time::timeout(timeout, TcpStream::connect((ip, port)))
        .await
        .ok()?
        .ok()
}

async fn read_some(s: &mut TcpStream, buf: &mut [u8], timeout: Duration) -> Option<usize> {
    match tokio::time::timeout(timeout, s.read(buf)).await {
        Ok(Ok(n)) if n > 0 => Some(n),
        _ => None,
    }
}

/// S7: ISO-on-TCP connect and S7 setup communication (rack 0, slot 1, then 2, then 0).
async fn probe_s7(ip: IpAddr, port: u16, timeout: Duration) -> Option<Value> {
    // Nothing listening: no need to try the slots.
    drop(connect(ip, port, timeout).await?);
    #[cfg(feature = "s7")]
    for slot in [1u8, 2, 0] {
        let mut c = crate::s7::S7Client::new(&format!("{ip}:{port}"), 0, slot);
        if let Ok(Ok(())) = tokio::time::timeout(timeout * 2, c.connect()).await {
            let pdu = c.pdu_size();
            let _ = c.disconnect().await;
            return Some(json!({
                "protocol": "s7", "ip": ip.to_string(), "port": port,
                "detail": format!("S7 PLC, rack 0 slot {slot}, PDU {pdu} bytes"),
                "rack": 0, "slot": slot, "pdu_size": pdu,
            }));
        }
    }
    Some(json!({
        "protocol": "s7", "ip": ip.to_string(), "port": port,
        "detail": "port 102 open; no S7 answer on rack 0 slot 0-2 (another ISO-on-TCP device, or a protected PLC)",
    }))
}

/// EtherNet/IP ListIdentity.
async fn probe_enip(ip: IpAddr, port: u16, timeout: Duration) -> Option<Value> {
    let mut s = connect(ip, port, timeout).await?;
    // Encapsulation header: command 0x0063 ListIdentity, no data.
    let mut req = Vec::with_capacity(24);
    req.extend_from_slice(&0x0063u16.to_le_bytes());
    req.extend_from_slice(&[0u8; 22]);
    tokio::time::timeout(timeout, s.write_all(&req))
        .await
        .ok()?
        .ok()?;
    let mut buf = vec![0u8; 600];
    let mut n = read_some(&mut s, &mut buf, timeout).await?;
    // Read the rest the header announces.
    if n >= 4 {
        let want = 24 + u16::from_le_bytes([buf[2], buf[3]]) as usize;
        while n < want.min(buf.len()) {
            match read_some(&mut s, &mut buf[n..], timeout).await {
                Some(m) => n += m,
                None => break,
            }
        }
    }
    let id = parse_list_identity(&buf[..n])?;
    let mut v = id;
    v["protocol"] = json!("enip");
    v["ip"] = json!(ip.to_string());
    v["port"] = json!(port);
    Some(v)
}

/// The identity item of a ListIdentity answer.
pub fn parse_list_identity(b: &[u8]) -> Option<Value> {
    if b.len() < 26 || u16::from_le_bytes([b[0], b[1]]) != 0x0063 {
        return None;
    }
    let mut p = 24;
    let count = u16::from_le_bytes([b[p], b[p + 1]]);
    p += 2;
    if count == 0 || b.len() < p + 4 {
        return None;
    }
    let item_type = u16::from_le_bytes([b[p], b[p + 1]]);
    p += 4; // type, length
    if item_type != 0x0C {
        return None;
    }
    // version(2) + sockaddr(16)
    p += 18;
    if b.len() < p + 15 {
        return None;
    }
    let u16le = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let vendor = u16le(p);
    let device_type = u16le(p + 2);
    let product_code = u16le(p + 4);
    let (major, minor) = (b[p + 6], b[p + 7]);
    let serial = u32::from_le_bytes([b[p + 10], b[p + 11], b[p + 12], b[p + 13]]);
    let name_len = b[p + 14] as usize;
    let name = b
        .get(p + 15..p + 15 + name_len)
        .map(|n| String::from_utf8_lossy(n).trim().to_string())
        .unwrap_or_default();
    let vendor_name = match vendor {
        1 => "Rockwell Automation/Allen-Bradley",
        5 => "Omron",
        40 => "WAGO",
        44 => "Hilscher",
        47 => "Pepperl+Fuchs",
        58 => "Turck",
        90 => "HMS",
        108 => "Beckhoff",
        161 => "Schneider Electric",
        243 => "Phoenix Contact",
        283 => "Molex",
        678 => "Cognex",
        _ => "",
    };
    Some(json!({
        "detail": format!(
            "{}{} rev {major}.{minor}, serial {serial:08X}",
            name,
            if vendor_name.is_empty() { format!(" (vendor {vendor})") } else { format!(" ({vendor_name})") }
        ),
        "product_name": name,
        "vendor_id": vendor,
        "vendor": if vendor_name.is_empty() { Value::Null } else { json!(vendor_name) },
        "device_type": device_type,
        "product_code": product_code,
        "revision": format!("{major}.{minor}"),
        "serial": format!("{serial:08X}"),
    }))
}

/// OPC UA: Hello on the endpoint; an Acknowledge (or an Error message) means
/// an OPC UA server listens there.
async fn probe_opcua(ip: IpAddr, port: u16, timeout: Duration) -> Option<Value> {
    let mut s = connect(ip, port, timeout).await?;
    let url = format!("opc.tcp://{ip}:{port}");
    let mut body = Vec::new();
    for v in [0u32, 65536, 65536, 0, 0] {
        body.extend_from_slice(&v.to_le_bytes());
    }
    body.extend_from_slice(&(url.len() as i32).to_le_bytes());
    body.extend_from_slice(url.as_bytes());
    let mut msg = b"HELF".to_vec();
    msg.extend_from_slice(&((8 + body.len()) as u32).to_le_bytes());
    msg.extend_from_slice(&body);
    tokio::time::timeout(timeout, s.write_all(&msg))
        .await
        .ok()?
        .ok()?;
    let mut buf = [0u8; 64];
    let n = read_some(&mut s, &mut buf, timeout).await?;
    if n < 8 {
        return None;
    }
    let detail = match &buf[..3] {
        b"ACK" => format!("OPC UA server, endpoint {url}"),
        b"ERR" => format!("OPC UA server (answered Hello with an error), endpoint {url}"),
        _ => return None,
    };
    Some(
        json!({"protocol": "opcua", "ip": ip.to_string(), "port": port, "detail": detail, "endpoint": url}),
    )
}

#[cfg(feature = "dnp3")]
async fn scan_dnp3(range: &str, port: u16, timeout_ms: u64) -> CliResult<Vec<Value>> {
    let cidr = if range.contains('/') {
        range.to_string()
    } else {
        format!("{range}/32")
    };
    let found = crate::dnp3::discovery::scan_network(&cidr, port, timeout_ms)
        .await
        .map_err(CliError::from)?;
    Ok(found
        .into_iter()
        .map(|d| {
            json!({
                "protocol": "dnp3", "ip": d.ip, "port": d.port,
                "detail": format!("DNP3 outstation, address {}", d.outstation_address),
                "outstation_address": d.outstation_address,
            })
        })
        .collect())
}

#[cfg(not(feature = "dnp3"))]
async fn scan_dnp3(_: &str, _: u16, _: u64) -> CliResult<Vec<Value>> {
    Err(CliError::usage("this build has no DNP3 driver"))
}

#[cfg(feature = "bacnet")]
async fn scan_bacnet(addrs: &[IpAddr], timeout: Duration) -> CliResult<Vec<Value>> {
    let secs = (timeout.as_millis() as u64).div_ceil(1000).max(2);
    let found = crate::bacnet::discover_devices(secs)
        .await
        .map_err(CliError::from)?;
    Ok(found
        .into_iter()
        .filter(|d| addrs.is_empty() || d.ip.parse::<IpAddr>().is_ok_and(|ip| addrs.contains(&ip)))
        .map(|d| {
            json!({
                "protocol": "bacnet", "ip": d.ip, "port": d.port,
                "detail": format!(
                    "BACnet device {}{}",
                    d.device_instance,
                    d.vendor_name.as_ref().map(|v| format!(" ({v})")).unwrap_or_default()
                ),
                "device_instance": d.device_instance,
                "vendor": d.vendor_name,
            })
        })
        .collect())
}

#[cfg(not(feature = "bacnet"))]
async fn scan_bacnet(_: &[IpAddr], _: Duration) -> CliResult<Vec<Value>> {
    Err(CliError::usage("this build has no BACnet driver"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(addresses("10.0.0.5").unwrap().len(), 1);
        assert_eq!(addresses("10.0.0.5/32").unwrap().len(), 1);
        assert_eq!(addresses("10.0.0.0/30").unwrap().len(), 2);
        assert!(addresses("nonsense").is_err());
    }

    #[test]
    fn list_identity_answer() {
        let mut b = Vec::new();
        b.extend_from_slice(&0x0063u16.to_le_bytes());
        b.extend_from_slice(&[0u8; 22]);
        b.extend_from_slice(&1u16.to_le_bytes()); // count
        b.extend_from_slice(&0x0Cu16.to_le_bytes());
        let name = b"1769-L33ER/A LOGIX5333ER";
        let item_len = 2 + 16 + 2 + 2 + 2 + 2 + 2 + 4 + 1 + name.len() + 1;
        b.extend_from_slice(&(item_len as u16).to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes()); // version
        b.extend_from_slice(&[0u8; 16]);
        b.extend_from_slice(&1u16.to_le_bytes()); // vendor
        b.extend_from_slice(&14u16.to_le_bytes()); // device type
        b.extend_from_slice(&95u16.to_le_bytes()); // product code
        b.extend_from_slice(&[30, 11]); // revision
        b.extend_from_slice(&0u16.to_le_bytes()); // status
        b.extend_from_slice(&0x00C0FFEEu32.to_le_bytes());
        b.push(name.len() as u8);
        b.extend_from_slice(name);
        b.push(3);
        let len = (b.len() - 24) as u16;
        b[2..4].copy_from_slice(&len.to_le_bytes());
        let v = parse_list_identity(&b).unwrap();
        assert_eq!(v["product_name"], "1769-L33ER/A LOGIX5333ER");
        assert_eq!(v["vendor_id"], 1);
        assert_eq!(v["revision"], "30.11");
        assert_eq!(v["serial"], "00C0FFEE");
    }
}
