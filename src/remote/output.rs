//! Output of the client commands: a table for people, JSON or CSV for
//! scripts. JSON keeps the server's field names (and adds none that change
//! between versions), so scripts can rely on it.

use serde_json::Value;

use super::client::{CliError, CliResult};
use super::exit;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum, Default)]
pub enum Format {
    /// Aligned columns for people (the default)
    #[default]
    Table,
    /// JSON: one document, or one object per line for streams (watch, follow)
    Json,
    /// Comma-separated values with a header row
    Csv,
}

/// One column: the JSON key and the heading shown in a table.
pub type Col<'a> = (&'a str, &'a str);

/// A cell of a table or CSV row: text as it is, numbers and booleans as
/// JSON writes them, nothing as `-` (table) or empty (CSV).
pub fn cell(v: Option<&Value>, csv: bool) -> String {
    match v {
        None | Some(Value::Null) => {
            if csv {
                String::new()
            } else {
                "-".into()
            }
        }
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => match n.as_f64() {
            Some(f) if n.is_f64() && !csv => format_float(f),
            _ => n.to_string(),
        },
        Some(other) => other.to_string(),
    }
}

/// A float for a table: at most 4 decimals, no trailing zeros.
pub fn format_float(f: f64) -> String {
    if !f.is_finite() {
        return f.to_string();
    }
    let s = format!("{f:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

/// A value by key; `a.b` reads nested objects.
pub fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    let mut cur = v;
    for part in key.split('.') {
        cur = cur.get(part)?;
    }
    Some(cur)
}

/// Print a list of records.
pub fn records(fmt: Format, items: &[Value], cols: &[Col]) -> CliResult<()> {
    match fmt {
        Format::Json => println_json(&Value::Array(items.to_vec())),
        Format::Csv => {
            let mut w = csv::Writer::from_writer(std::io::stdout());
            w.write_record(cols.iter().map(|(k, _)| *k))
                .map_err(csv_err)?;
            for it in items {
                w.write_record(cols.iter().map(|(k, _)| cell(field(it, k), true)))
                    .map_err(csv_err)?;
            }
            w.flush()?;
        }
        Format::Table => {
            let rows: Vec<Vec<String>> = items
                .iter()
                .map(|it| {
                    cols.iter()
                        .map(|(k, _)| cell(field(it, k), false))
                        .collect()
                })
                .collect();
            table(&cols.iter().map(|(_, h)| *h).collect::<Vec<_>>(), &rows);
        }
    }
    Ok(())
}

/// Print one record: `Label: value` lines in a table, the object in JSON,
/// one row in CSV.
pub fn object(fmt: Format, v: &Value, cols: &[Col]) -> CliResult<()> {
    match fmt {
        Format::Json => println_json(v),
        Format::Csv => records(Format::Csv, std::slice::from_ref(v), cols)?,
        Format::Table => {
            let width = cols
                .iter()
                .map(|(_, h)| h.chars().count())
                .max()
                .unwrap_or(0);
            for (k, h) in cols {
                println!("{h:<width$}  {}", cell(field(v, k), false));
            }
        }
    }
    Ok(())
}

pub fn println_json(v: &Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
}

/// One JSON object per line (streams).
pub fn println_json_line(v: &Value) {
    println!("{}", serde_json::to_string(v).unwrap_or_default());
}

fn csv_err(e: csv::Error) -> CliError {
    CliError::new(exit::ERROR, format!("cannot write CSV: {e}"))
}

/// Print rows under headings, columns padded to their widest cell.
pub fn table(headers: &[&str], rows: &[Vec<String>]) {
    let n = headers.len();
    let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for r in rows {
        for (i, c) in r.iter().enumerate().take(n) {
            widths[i] = widths[i].max(c.chars().count());
        }
    }
    let line = |cells: Vec<&str>| {
        let mut out = String::new();
        for (i, c) in cells.iter().enumerate() {
            if i + 1 == cells.len() {
                out.push_str(c);
            } else {
                out.push_str(c);
                let pad = widths[i] - c.chars().count() + 2;
                out.extend(std::iter::repeat_n(' ', pad));
            }
        }
        println!("{}", out.trim_end());
    };
    line(headers.to_vec());
    for r in rows {
        line(r.iter().map(String::as_str).collect());
    }
}

// ── Time ──

/// Unix seconds or milliseconds (told apart by size) as local time for a table.
pub fn local_time(ts: i64) -> String {
    let secs = if ts.abs() > 100_000_000_000 {
        ts / 1000
    } else {
        ts
    };
    let offset = crate::flow_engine::cron::local_offset_secs(secs);
    let Ok(t) = time::OffsetDateTime::from_unix_timestamp(secs + offset) else {
        return ts.to_string();
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.year(),
        t.month() as u8,
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

/// Add a `<key>_local` text next to time fields for the table, keeping the
/// numbers in JSON. Returns the key to show.
pub fn with_local_time(v: &mut Value, key: &str) {
    if let Some(ts) = v.get(key).and_then(Value::as_i64) {
        let text = local_time(ts);
        if let Some(o) = v.as_object_mut() {
            o.insert(format!("{key}_local"), Value::String(text));
        }
    }
}

/// Parse a duration such as `90s`, `15m`, `2h`, `7d`, `1w` (a bare number is seconds).
pub fn parse_duration(s: &str) -> Result<i64, String> {
    let s = s.trim();
    let (num, unit) = match s.find(|c: char| !c.is_ascii_digit() && c != '.') {
        Some(i) => (&s[..i], &s[i..]),
        None => (s, "s"),
    };
    let n: f64 = num
        .parse()
        .map_err(|_| format!("{s:?} is not a duration (examples: 90s, 15m, 2h, 7d)"))?;
    let mult = match unit.trim() {
        "s" | "sec" | "secs" => 1.0,
        "m" | "min" | "mins" => 60.0,
        "h" | "hr" | "hour" | "hours" => 3600.0,
        "d" | "day" | "days" => 86400.0,
        "w" | "week" | "weeks" => 604800.0,
        _ => return Err(format!("{s:?}: unknown unit (use s, m, h, d or w)")),
    };
    Ok((n * mult).round() as i64)
}

/// Parse a point in time to unix seconds: `now`, a duration ago (`1h`,
/// `-1h`, `30m ago`), RFC 3339 (`2026-12-30T08:00:00Z`, `…+07:00`), a date
/// and time in local time (`2026-12-30 08:00`), a date (`2026-12-30`, local
/// midnight) or unix seconds / milliseconds.
pub fn parse_time(s: &str, now: i64) -> Result<i64, String> {
    use time::format_description::well_known::Rfc3339;
    let t = s.trim();
    if t == "now" {
        return Ok(now);
    }
    if t.chars().all(|c| c.is_ascii_digit()) && t.len() >= 9 {
        let n: i64 = t.parse().map_err(|_| format!("{t:?} is not a time"))?;
        return Ok(if n > 100_000_000_000 { n / 1000 } else { n });
    }
    let rel = t.trim_start_matches('-').trim_end_matches("ago").trim();
    if rel.chars().next().is_some_and(|c| c.is_ascii_digit())
        && rel.chars().any(|c| c.is_ascii_alphabetic())
        && !rel.contains(':')
        && !rel.contains('-')
        && let Ok(d) = parse_duration(rel)
    {
        return Ok(now - d);
    }
    if let Ok(dt) = time::OffsetDateTime::parse(t, &Rfc3339) {
        return Ok(dt.unix_timestamp());
    }
    // Local date / date and time.
    let norm = t.replace('T', " ");
    let (date, clock) = match norm.split_once(' ') {
        Some((d, c)) => (d.to_string(), c.to_string()),
        None => (norm.clone(), "00:00:00".to_string()),
    };
    let dparts: Vec<&str> = date.split('-').collect();
    let cparts: Vec<&str> = clock.split(':').collect();
    if dparts.len() == 3 && (2..=3).contains(&cparts.len()) {
        let num = |x: &str| x.parse::<i64>().map_err(|_| format!("{t:?} is not a time"));
        let (y, mo, d) = (num(dparts[0])?, num(dparts[1])?, num(dparts[2])?);
        let (h, mi) = (num(cparts[0])?, num(cparts[1])?);
        let sec = if cparts.len() == 3 {
            num(cparts[2])?
        } else {
            0
        };
        let month = time::Month::try_from(mo as u8).map_err(|_| format!("{t:?}: bad month"))?;
        let date = time::Date::from_calendar_date(y as i32, month, d as u8)
            .map_err(|_| format!("{t:?}: bad date"))?;
        let clock = time::Time::from_hms(h as u8, mi as u8, sec as u8)
            .map_err(|_| format!("{t:?}: bad time of day"))?;
        let naive = time::PrimitiveDateTime::new(date, clock)
            .assume_utc()
            .unix_timestamp();
        let offset = crate::flow_engine::cron::local_offset_secs(naive);
        return Ok(naive - offset);
    }
    Err(format!(
        "{t:?} is not a time (examples: now, 1h, 2026-12-30, 2026-12-30 08:00, 2026-12-30T08:00:00Z)"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration("90").unwrap(), 90);
        assert_eq!(parse_duration("15m").unwrap(), 900);
        assert_eq!(parse_duration("2h").unwrap(), 7200);
        assert_eq!(parse_duration("1.5h").unwrap(), 5400);
        assert_eq!(parse_duration("7d").unwrap(), 604800);
        assert!(parse_duration("3y").is_err());
    }

    #[test]
    fn times() {
        let now = 1_800_000_000;
        assert_eq!(parse_time("now", now).unwrap(), now);
        assert_eq!(parse_time("1h", now).unwrap(), now - 3600);
        assert_eq!(parse_time("-30m", now).unwrap(), now - 1800);
        assert_eq!(parse_time("2h ago", now).unwrap(), now - 7200);
        assert_eq!(
            parse_time("2026-12-30T00:00:00Z", now).unwrap(),
            1_798_588_800
        );
        assert_eq!(
            parse_time("2026-12-30T07:00:00+07:00", now).unwrap(),
            1_798_588_800
        );
        assert_eq!(parse_time("1798588800", now).unwrap(), 1_798_588_800);
        assert_eq!(parse_time("1798588800000", now).unwrap(), 1_798_588_800);
        assert!(parse_time("2026-12-30", now).is_ok());
        assert!(parse_time("2026-12-30 08:15", now).is_ok());
        assert!(parse_time("yesterday", now).is_err());
    }

    #[test]
    fn cells() {
        assert_eq!(cell(Some(&serde_json::json!(1.5)), false), "1.5");
        assert_eq!(
            cell(Some(&serde_json::json!(6.769177867506527)), false),
            "6.7692"
        );
        assert_eq!(cell(Some(&serde_json::json!(3)), false), "3");
        assert_eq!(cell(None, false), "-");
        assert_eq!(cell(None, true), "");
        assert_eq!(cell(Some(&serde_json::json!("x")), true), "x");
    }
}
