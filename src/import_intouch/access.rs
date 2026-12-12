//! InTouch access names: which I/O server each tag is read through.
//!
//! An access name has an application (the I/O server, optionally behind a
//! `\\node\` prefix) and a topic. They come from the `:IOAccess` section of
//! the DBDump and, for files without it, from `dde.cfg`, the plain-text
//! access-name file in the application folder:
//!
//! ```text
//! Begin DDE Source Definition.
//!     Source Name:        PLC_A
//!     Application Name:   DASSIDirect
//!     Topic Name:         PLC_A
//!     ...
//! End DDE Source Definition.
//! ```

use std::collections::BTreeMap;

use super::dbdump::DbDump;

/// What kind of I/O server an access name points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Server {
    /// Siemens S7 (S7 DAServer, SIDirect).
    S7,
    /// Modbus TCP DAServer.
    ModbusTcp,
    /// An OPC or OPC UA gateway; items are kept as node ids for review.
    Opc,
    /// A Galaxy (Application Server) reference.
    Galaxy,
    /// Another InTouch node (`VIEW`).
    InTouchView,
    /// The classic historical log (`HistData`).
    HistData,
    /// Anything else.
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessName {
    pub name: String,
    pub application: String,
    pub topic: String,
    pub server: Server,
}

/// The application without its `\\node\` prefix.
fn bare_application(app: &str) -> &str {
    let app = app.trim();
    if let Some(rest) = app.strip_prefix("\\\\") {
        return rest.rsplit('\\').next().unwrap_or(rest);
    }
    app
}

/// Classify an access name by its application and DDE protocol cell.
pub fn classify(application: &str, protocol: &str) -> Server {
    let raw = application.trim();
    if protocol.eq_ignore_ascii_case("mx") || raw.eq_ignore_ascii_case("\\\\NA\\NA") {
        return Server::Galaxy;
    }
    let app = bare_application(raw).to_ascii_lowercase();
    match app.as_str() {
        "dassidirect" | "sidirect" | "s7" | "s7_tcp" | "dass7" => Server::S7,
        "dasmbtcp" | "mbtcp" | "modbus" => Server::ModbusTcp,
        "view" => Server::InTouchView,
        "histdata" => Server::HistData,
        a if a.contains("gateway") || a.starts_with("opc") || a.contains("kepserver") => {
            Server::Opc
        }
        _ => Server::Unsupported,
    }
}

/// Access names of a DBDump, by lower-case name.
pub fn from_dbdump(dump: &DbDump) -> BTreeMap<String, AccessName> {
    let mut out = BTreeMap::new();
    for r in dump.section("IOAccess") {
        let name = r.name().to_string();
        if name.is_empty() {
            continue;
        }
        let application = r.get("Application").to_string();
        let server = classify(&application, r.get("DDEProtocol"));
        out.insert(
            name.to_ascii_lowercase(),
            AccessName {
                topic: r.get("Topic").to_string(),
                application,
                server,
                name,
            },
        );
    }
    out
}

/// Access names of a `dde.cfg`, by lower-case name.
pub fn from_dde_cfg(text: &str) -> BTreeMap<String, AccessName> {
    let mut out = BTreeMap::new();
    let mut name = String::new();
    let mut application = String::new();
    let mut topic = String::new();
    let mut inside = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("Begin DDE Source Definition") {
            inside = true;
            name.clear();
            application.clear();
            topic.clear();
            continue;
        }
        if line.starts_with("End DDE Source Definition") {
            if inside && !name.is_empty() {
                out.insert(
                    name.to_ascii_lowercase(),
                    AccessName {
                        name: name.clone(),
                        server: classify(&application, ""),
                        application: application.clone(),
                        topic: topic.clone(),
                    },
                );
            }
            inside = false;
            continue;
        }
        if !inside {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim().to_string();
        match key.trim().to_ascii_lowercase().as_str() {
            "source name" => name = value,
            "application name" => application = value,
            "topic name" => topic = value,
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_are_recognised_with_or_without_a_node_prefix() {
        assert_eq!(classify("DASSIDirect", "No"), Server::S7);
        assert_eq!(classify("\\\\SCADA-01\\DASSIDIRECT", "No"), Server::S7);
        assert_eq!(classify("\\\\10.0.0.5\\DASMBTCP", ""), Server::ModbusTcp);
        assert_eq!(classify("\\\\NA\\NA", "MX"), Server::Galaxy);
        assert_eq!(classify("Anything", "MX"), Server::Galaxy);
        assert_eq!(classify("\\\\OTHER-HMI\\VIEW", ""), Server::InTouchView);
        assert_eq!(classify("HistData", ""), Server::HistData);
        assert_eq!(classify("\\\\localhost\\FSGateway", ""), Server::Opc);
        assert_eq!(classify("OI.GATEWAY.3", ""), Server::Opc);
        assert_eq!(classify("EXCEL", ""), Server::Unsupported);
    }

    #[test]
    fn dde_cfg_blocks() {
        let text = "Begin DDE Information.\n    Last DDE Source:\t2\nEnd DDE Information.\n\
Begin DDE Source Definition.\n    DDE Source ID:\t1\n    Source Name:\t\tLINE_1\n\
    Application Name:\t\tDASSIDirect\n    Topic Name:\t\t\tLINE_1\n    Begin DDE Points\n\
        T1;1:  DB1,REAL0\n    End DDE Points\nEnd DDE Source Definition.\n\
Begin DDE Source Definition.\n    Source Name:\t\tVIEWER\n    Application Name:\t\t\\\\HMI2\\VIEW\n\
    Topic Name:\t\t\tTAGNAME\nEnd DDE Source Definition.\n";
        let names = from_dde_cfg(text);
        assert_eq!(names.len(), 2);
        assert_eq!(names["line_1"].server, Server::S7);
        assert_eq!(names["line_1"].topic, "LINE_1");
        assert_eq!(names["viewer"].server, Server::InTouchView);
    }
}
