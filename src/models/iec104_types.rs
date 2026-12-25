//! Configuration of IEC 60870-5-104 controlled stations (docs/iec104.md).

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// One controlled station (or substation gateway), as stored and as the project file has it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Iec104Station {
    pub name: String,
    /// `host:port` of the station (port 2404 when left out). Several entries are tried in turn
    /// when the connection is lost (a station with two network interfaces, or two gateways).
    pub endpoints: Vec<String>,
    /// Common addresses (CA) behind this connection; interrogations go to each.
    #[serde(default = "default_cas")]
    pub common_addresses: Vec<u16>,
    /// Originator address in requests; also tells the station's log which node sent a command.
    #[serde(default)]
    pub originator_address: u8,
    #[serde(default = "default_k")]
    pub k: u16,
    #[serde(default = "default_w")]
    pub w: u16,
    #[serde(default = "default_t0")]
    pub t0_secs: u64,
    #[serde(default = "default_t1")]
    pub t1_secs: u64,
    #[serde(default = "default_t2")]
    pub t2_secs: u64,
    #[serde(default = "default_t3")]
    pub t3_secs: u64,
    /// General interrogation after STARTDT and after the station's end of initialisation.
    #[serde(default = "default_true")]
    pub gi_on_connect: bool,
    /// Periodic general interrogation, a safety net for missed spontaneous data; 0 = off.
    #[serde(default = "default_gi_interval")]
    pub gi_interval_secs: u64,
    /// Periodic counter interrogation (general, read); 0 = off.
    #[serde(default)]
    pub counter_interrogation_secs: u64,
    /// Clock synchronisation (C_CS_NA_1) period; 0 = off (the station keeps time by NTP/GPS).
    #[serde(default)]
    pub clock_sync_secs: u64,
    /// The zone the station's time tags are in, minutes east of UTC (0 = UTC).
    #[serde(default)]
    pub station_utc_offset_minutes: i32,
    /// A station time more than this far ahead of the server's clock is flagged and not used as
    /// the value's time (it is kept in the event record). Also how far behind the station's clock
    /// may be: a time-tagged value up to this much older than an interrogation answer still
    /// replaces it (`DeviceCache::merge_detailed`).
    #[serde(default = "default_skew")]
    pub max_clock_skew_secs: u64,
    /// Close the connection on protocol errors.
    #[serde(default = "default_true")]
    pub strict: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub points: Vec<Iec104Point>,
}

fn default_cas() -> Vec<u16> {
    vec![1]
}
fn default_k() -> u16 {
    12
}
fn default_w() -> u16 {
    8
}
fn default_t0() -> u64 {
    30
}
fn default_t1() -> u64 {
    15
}
fn default_t2() -> u64 {
    10
}
fn default_t3() -> u64 {
    20
}
fn default_true() -> bool {
    true
}
fn default_gi_interval() -> u64 {
    900
}
fn default_skew() -> u64 {
    5
}

/// A monitored point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Iec104Point {
    /// Metric name in the cache (unique per station).
    pub name: String,
    #[serde(default)]
    pub display_name: String,
    pub ca: u16,
    pub ioa: u32,
    /// Multiplier for numeric values (1 by default).
    #[serde(default = "default_scale")]
    pub scale: f64,
    #[serde(default)]
    pub offset: f64,
    /// Keep every change in the events table. `None` means the default: on for single, double
    /// and protection points, and for other points only when the station sends them with a time
    /// tag.
    #[serde(default)]
    pub soe: Option<bool>,
}

fn default_scale() -> f64 {
    1.0
}

impl Iec104Station {
    /// The problems with this configuration, if any.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.name.trim().is_empty() {
            out.push("name is empty".into());
        }
        if self.endpoints.is_empty() {
            out.push("at least one endpoint (host:port) is needed".into());
        }
        for e in &self.endpoints {
            if split_endpoint(e).is_none() {
                out.push(format!("endpoint '{e}' is not host or host:port"));
            }
        }
        if self.common_addresses.is_empty() {
            out.push("at least one common address is needed".into());
        }
        if !(1..=32_767).contains(&self.k)
            || !(1..=32_767).contains(&self.w)
            || u32::from(self.w) * 3 > u32::from(self.k) * 2
        {
            out.push(format!(
                "k = {} and w = {}: both 1-32767 and w at most 2/3 of k",
                self.k, self.w
            ));
        }
        if self.t2_secs >= self.t1_secs
            || self.t1_secs == 0
            || self.t3_secs == 0
            || self.t0_secs == 0
        {
            out.push("timers: t0, t1, t3 above 0 and t2 shorter than t1".into());
        }
        let mut names = std::collections::HashSet::new();
        let mut addresses = std::collections::HashSet::new();
        for p in &self.points {
            if p.name.trim().is_empty() {
                out.push(format!("point at CA {} IOA {} has no name", p.ca, p.ioa));
            }
            if !names.insert(p.name.as_str()) {
                out.push(format!("point name '{}' is used twice", p.name));
            }
            if !addresses.insert((p.ca, p.ioa)) {
                out.push(format!("CA {} IOA {} is listed twice", p.ca, p.ioa));
            }
            if p.ioa > 0xFF_FFFF {
                out.push(format!("IOA {} does not fit three octets", p.ioa));
            }
        }
        out
    }
}

/// `(host, port)` of an endpoint; the port defaults to 2404. IPv6 needs brackets with a port.
pub fn split_endpoint(e: &str) -> Option<(String, u16)> {
    let e = e.trim();
    if e.is_empty() {
        return None;
    }
    if let Some(rest) = e.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(p) => p.parse().ok()?,
            None if after.is_empty() => 2404,
            None => return None,
        };
        return Some((host.to_string(), port));
    }
    match e.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => Some((host.to_string(), port.parse().ok()?)),
        Some(_) => Some((e.to_string(), 2404)), // bare IPv6
        None => Some((e.to_string(), 2404)),
    }
}

/// A stored station.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Iec104Device {
    pub id: i64,
    #[serde(flatten)]
    pub station: Iec104Station,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Iec104Device {
    /// The cache device id of this station.
    pub fn cache_id(&self) -> String {
        format!("iec104_{}", self.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn station() -> Iec104Station {
        serde_json::from_str(r#"{"name":"GI 150kV","endpoints":["10.0.0.5"],"points":[{"name":"cb","ca":1,"ioa":1001}]}"#).unwrap()
    }

    #[test]
    fn defaults_follow_the_standard() {
        let s = station();
        assert_eq!(
            (s.k, s.w, s.t0_secs, s.t1_secs, s.t2_secs, s.t3_secs),
            (12, 8, 30, 15, 10, 20)
        );
        assert_eq!(s.common_addresses, [1]);
        assert_eq!(
            s.points[0].scale, 1.0,
            "a point without scale reads the raw value"
        );
        assert!(s.problems().is_empty());
    }

    #[test]
    fn problems_are_reported() {
        let mut s = station();
        s.w = 12;
        s.t2_secs = 20;
        s.points.push(s.points[0].clone());
        s.endpoints.push("host:notaport".into());
        let p = s.problems();
        assert!(p.iter().any(|m| m.contains("2/3")));
        assert!(p.iter().any(|m| m.contains("t2")));
        assert!(p.iter().any(|m| m.contains("used twice")));
        assert!(p.iter().any(|m| m.contains("notaport")));
        assert!(
            serde_json::from_str::<Iec104Station>(r#"{"name":"x","endpoints":[],"typo":1}"#)
                .is_err()
        );
    }

    #[test]
    fn endpoints_parse_with_and_without_port() {
        assert_eq!(split_endpoint("10.0.0.5"), Some(("10.0.0.5".into(), 2404)));
        assert_eq!(
            split_endpoint("rtu.example:2405"),
            Some(("rtu.example".into(), 2405))
        );
        assert_eq!(
            split_endpoint("[fe80::1]:2404"),
            Some(("fe80::1".into(), 2404))
        );
        assert_eq!(split_endpoint("fe80::1"), Some(("fe80::1".into(), 2404)));
        assert_eq!(split_endpoint("x:y"), None);
    }
}
