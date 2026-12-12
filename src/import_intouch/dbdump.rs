//! Reader for the tag database CSV that InTouch's DBDump utility writes.
//!
//! The file is a sequence of sections. A section starts with a header row
//! whose first cell is `:<Section>` (`:IOAccess`, `:IODisc`, `:IOReal`, ...)
//! followed by its column names; every row after it, up to the next header,
//! is one entry whose first cell is its name. `:mode=ask|replace|update`
//! lines are load instructions for DBLoad and carry no data.
//!
//! What real files do that the reader tolerates:
//! * UTF-8 (with or without BOM), UTF-16 with BOM, or a Windows code page;
//! * header and data rows padded with empty cells by spreadsheet editors,
//!   and data rows shorter than their header;
//! * yes/no and on/off values in any letter case (`Yes`, `YES`, `yes`).

use std::collections::BTreeMap;
use std::sync::Arc;

/// One entry of a section: the cells of a data row with the section's columns.
#[derive(Debug, Clone)]
pub struct Record {
    /// Line of the row in the file (1-based), for messages.
    pub line: usize,
    columns: Arc<Columns>,
    cells: Vec<String>,
}

#[derive(Debug)]
struct Columns {
    /// Lower-case column name -> cell index.
    index: BTreeMap<String, usize>,
}

impl Record {
    /// The entry's name (the first cell).
    pub fn name(&self) -> &str {
        self.cells.first().map(|s| s.trim()).unwrap_or("")
    }

    /// A cell by column name (case-insensitive), trimmed; empty when the
    /// column is missing or the row is short.
    pub fn get(&self, column: &str) -> &str {
        self.columns
            .index
            .get(&column.to_ascii_lowercase())
            .and_then(|&i| self.cells.get(i))
            .map(|s| s.trim())
            .unwrap_or("")
    }

    /// A yes/on cell (any case).
    pub fn flag(&self, column: &str) -> bool {
        matches!(
            self.get(column).to_ascii_lowercase().as_str(),
            "yes" | "on" | "true" | "1"
        )
    }

    /// A numeric cell; `None` when empty or not a number.
    pub fn number(&self, column: &str) -> Option<f64> {
        self.get(column)
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
    }

    /// A numeric cell, 0 when empty or not a number.
    pub fn number_or_zero(&self, column: &str) -> f64 {
        self.number(column).unwrap_or(0.0)
    }
}

/// A parsed DBDump file: the entries of each section, in file order.
#[derive(Debug, Default)]
pub struct DbDump {
    /// Section name as written (`IODisc`) -> entries.
    pub sections: BTreeMap<String, Vec<Record>>,
    /// Rows that came before any section header.
    pub stray_rows: usize,
}

impl DbDump {
    /// Entries of one section (case-insensitive name).
    pub fn section(&self, name: &str) -> &[Record] {
        self.sections
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_slice())
            .unwrap_or(&[])
    }

    /// Number of entries per section.
    pub fn counts(&self) -> BTreeMap<String, usize> {
        self.sections
            .iter()
            .map(|(k, v)| (k.clone(), v.len()))
            .collect()
    }
}

/// Decode the bytes of a text file InTouch or Windows tools wrote.
pub fn decode_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        // A Windows code page: keep every byte as the Latin-1 character.
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

/// Parse a DBDump CSV.
pub fn parse(text: &str) -> anyhow::Result<DbDump> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());
    let mut dump = DbDump::default();
    let mut current: Option<(String, Arc<Columns>)> = None;
    let mut saw_header = false;
    for row in reader.records() {
        let row = row.map_err(|e| anyhow::anyhow!("not a readable CSV file: {e}"))?;
        let line = row.position().map(|p| p.line() as usize).unwrap_or(0);
        let first = row.get(0).unwrap_or("").trim();
        if row.iter().all(|c| c.trim().is_empty()) {
            continue;
        }
        if let Some(header) = first.strip_prefix(':') {
            if header.to_ascii_lowercase().starts_with("mode") {
                continue;
            }
            saw_header = true;
            let mut index = BTreeMap::new();
            for (i, cell) in row.iter().enumerate().skip(1) {
                let name = cell.trim();
                if !name.is_empty() {
                    index.entry(name.to_ascii_lowercase()).or_insert(i);
                }
            }
            let name = header.trim().to_string();
            dump.sections.entry(name.clone()).or_default();
            current = Some((name, Arc::new(Columns { index })));
            continue;
        }
        match &current {
            Some((section, columns)) => {
                let cells: Vec<String> = row.iter().map(str::to_string).collect();
                dump.sections
                    .get_mut(section)
                    .expect("section created with its header")
                    .push(Record {
                        line,
                        columns: columns.clone(),
                        cells,
                    });
            }
            None => dump.stray_rows += 1,
        }
    }
    if !saw_header {
        anyhow::bail!(
            "no DBDump section found: the file should contain header rows such as ':IODisc,Group,Comment,...'"
        );
    }
    Ok(dump)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = ":mode=ask\r\n\
:IOAccess,Application,Topic,AdviseActive,DDEProtocol,SecApplication,SecTopic,SecAdviseActive,SecDDEProtocol,FailoverExpression,FailoverDeadband,DFOFlag,FBDFlag,FailbackDeadband,,,\r\n\
PLC_A,DASSIDirect,PLC_A,Yes,No,,,,,,,,,,,,\r\n\
:IODisc,Group,Comment,Logged,EventLogged,EventLoggingPriority,RetentiveValue,InitialDisc,OffMsg,OnMsg,AlarmState,AlarmPri,DConversion,AccessName,ItemUseTagname,ItemName,ReadOnly,AlarmComment,AlarmAckModel,DSCAlarmDisable,DSCAlarmInhibitor,SymbolicName\r\n\
PUMP_RUN,$System,\"Pump, running\",NO,No,0,No,Off,,,none,1,Direct,PLC_A,No,\"DB1,X0.0\",YES,,0,0,,\r\n\
SHORT_ROW,$System,Short\r\n";

    #[test]
    fn sections_columns_and_quoted_cells() {
        let dump = parse(SAMPLE).unwrap();
        assert_eq!(dump.section("ioaccess").len(), 1);
        let disc = dump.section("IODisc");
        assert_eq!(disc.len(), 2);
        assert_eq!(disc[0].name(), "PUMP_RUN");
        assert_eq!(disc[0].get("comment"), "Pump, running");
        assert_eq!(disc[0].get("ItemName"), "DB1,X0.0");
        assert!(disc[0].flag("ReadOnly"));
        assert!(!disc[0].flag("Logged"));
        // A short row reads empty cells, not a panic.
        assert_eq!(disc[1].get("ItemName"), "");
        assert_eq!(disc[1].number("AlarmPri"), None);
    }

    #[test]
    fn utf16_and_latin1_files_decode() {
        let text = ":IODisc,Group\r\nTÄG,$System\r\n";
        let mut utf16 = vec![0xFF, 0xFE];
        for u in text.encode_utf16() {
            utf16.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(decode_text(&utf16), text);
        let latin1: Vec<u8> = text.chars().map(|c| c as u32 as u8).collect();
        assert_eq!(decode_text(&latin1), text);
    }

    #[test]
    fn a_file_without_sections_is_refused() {
        assert!(parse("name,value\na,1\n").is_err());
    }
}
