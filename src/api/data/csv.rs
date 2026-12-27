//! Tag history as a CSV file.
use std::borrow::Cow;
use std::fmt::Write as _;

use super::history::TagSeries;

/// Most cells (rows times columns) of one file: about 20 MB when most are empty.
const MAX_CELLS: usize = 20_000_000;

/// One row per time at which any tag has a point, one column per tag (three
/// with a min/max band). A tag without a point at a row's time has an empty
/// cell: samples are never repeated or interpolated.
pub(crate) fn history_csv(keys: &[&str], series: &[TagSeries]) -> Result<String, String> {
    let mut times: Vec<i64> = series
        .iter()
        .flat_map(|s| s.points.iter().map(|p| p.timestamp))
        .collect();
    times.sort_unstable();
    times.dedup();
    if times.len().saturating_mul(series.len()) > MAX_CELLS {
        return Err(format!(
            "The export would have {} rows of {} tags: ask for fewer tags (sensor, device, screen) or a shorter range",
            times.len(),
            series.len()
        ));
    }

    let mut out = String::from("timestamp");
    for (key, tag) in keys.iter().zip(series) {
        let _ = write!(out, ",{}", field(key));
        if tag.band.is_some() {
            for edge in ["min", "max"] {
                let _ = write!(out, ",{}", field(&format!("{key}.{edge}")));
            }
        }
    }
    out.push('\n');

    let mut next = vec![0_usize; series.len()];
    for time in times {
        let _ = write!(out, "{time}");
        for (tag, next) in series.iter().zip(&mut next) {
            let at = (tag.points.get(*next)).filter(|p| p.timestamp == time);
            cell(&mut out, at.map(|p| p.value));
            if let Some((lows, highs)) = &tag.band {
                cell(&mut out, at.map(|_| lows[*next]));
                cell(&mut out, at.map(|_| highs[*next]));
            }
            *next += usize::from(at.is_some());
        }
        out.push('\n');
    }
    Ok(out)
}

fn cell(out: &mut String, value: Option<f64>) {
    out.push(',');
    if let Some(value) = value.filter(|v| v.is_finite()) {
        let _ = write!(out, "{value}");
    }
}

/// A text as a CSV field: quoted when it holds a comma, a quote or a line break,
/// and with a leading `'` when a spreadsheet would read it as a formula. Every
/// CSV the server writes puts its texts through this or [`inside_quotes`].
pub(crate) fn field(text: &str) -> String {
    let inner = inside_quotes(text);
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{inner}\"")
    } else {
        inner
    }
}

/// [`field`] for a format that quotes every text itself: what goes between the
/// quotes. A number is no formula and stays one, also when it is negative.
pub(crate) fn inside_quotes(text: &str) -> String {
    no_formula(text).replace('"', "\"\"")
}

/// The text with a leading `'` when a spreadsheet would read it as a formula, for
/// a CSV writer that does the quoting.
pub(crate) fn no_formula(text: &str) -> Cow<'_, str> {
    if text.starts_with(['=', '+', '-', '@', '\t', '\r']) && text.parse::<f64>().is_err() {
        Cow::Owned(format!("'{text}"))
    } else {
        Cow::Borrowed(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::DataPoint;

    #[test]
    fn texts_cannot_shift_columns_or_start_a_formula() {
        for (text, expected) in [
            ("plain", "plain"),
            ("Tank 1, level", "\"Tank 1, level\""),
            ("say \"hi\"", "\"say \"\"hi\"\"\""),
            ("two\nlines", "\"two\nlines\""),
            ("=1+1", "'=1+1"),
            ("-cmd,x", "\"'-cmd,x\""),
            ("-5.5", "-5.5"),
            ("", ""),
        ] {
            assert_eq!(field(text), expected);
        }
        assert_eq!(inside_quotes("@a\"b"), "'@a\"\"b");
    }

    #[test]
    fn a_file_too_large_to_build_is_refused() {
        // 5000 tags, each with a sample of its own time.
        let series: Vec<TagSeries> = (0..5000)
            .map(|i| TagSeries {
                points: vec![DataPoint {
                    timestamp: i,
                    value: 1.0,
                }],
                ..Default::default()
            })
            .collect();
        let keys = vec!["k"; series.len()];
        assert!(
            history_csv(&keys, &series)
                .unwrap_err()
                .contains("5000 rows of 5000 tags")
        );
        assert!(history_csv(&keys[..2], &series[..2]).is_ok());
    }
}
