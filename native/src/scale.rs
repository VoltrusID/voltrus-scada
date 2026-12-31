//! The scale of a tag as gauges, meters and bars draw it (the web client's
//! `tagScale.ts`): where a value lies, which stretches are outside its
//! limits, and round figures for the axis.

use serde_json::Value;

/// The limits that raise a tag's alarms.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Limits {
    pub high_warn: Option<f64>,
    pub high_crit: Option<f64>,
    pub low_warn: Option<f64>,
    pub low_crit: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Out {
    Warning,
    Critical,
}

/// A stretch outside the limits, as fractions (0 to 1) of the scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Band {
    pub from: f64,
    pub to: f64,
    pub out: Out,
}

impl Limits {
    /// By the server's rule (`alarm_eval::high_limit`): a high limit counts
    /// when its flag says so, or without a flag when it is above zero, as
    /// unset ones are stored as 0. Low limits are in the tag's config.
    pub fn of(warn: f64, crit: f64, source_config: &str) -> Self {
        // Drawn on every frame: only a config that says something is parsed.
        let config = if source_config.contains("low_") || source_config.contains("_enabled") {
            serde_json::from_str(source_config).unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        let high = |value: f64, flag: &str| match config.get(flag).and_then(Value::as_bool) {
            Some(true) => Some(value),
            Some(false) => None,
            None => (value > 0.0).then_some(value),
        };
        let low = |key: &str| config.get(key).and_then(Value::as_f64);
        Self {
            high_warn: high(warn, "warn_enabled"),
            high_crit: high(crit, "crit_enabled"),
            low_warn: low("low_warn"),
            low_crit: low("low_crit"),
        }
    }

    /// The stretches outside the limits, low end first; none for a tag
    /// without limits.
    pub fn bands(&self, min: f64, max: f64) -> Vec<Band> {
        let at = |value: f64| crate::mimic::fraction(value, min, max);
        let low_crit = self.low_crit.map_or(0.0, at);
        let high_crit = self.high_crit.map_or(1.0, at);
        [
            Some((0.0, low_crit, Out::Critical)),
            self.low_warn.map(|low| (low_crit, at(low), Out::Warning)),
            self.high_warn
                .map(|high| (at(high), high_crit, Out::Warning)),
            Some((high_crit, 1.0, Out::Critical)),
        ]
        .into_iter()
        .flatten()
        .filter(|(from, to, _)| to - from > 1e-6)
        .map(|(from, to, out)| Band { from, to, out })
        .collect()
    }
}

/// Round figures within `min..=max`, at most about `count` steps apart: each
/// one's place (0 to 1) and text, with just enough decimals to differ.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn nice_ticks(min: f64, max: f64, count: f64) -> Vec<(f64, String)> {
    let span = max - min;
    if !span.is_finite() || span <= 0.0 {
        return Vec::new();
    }
    let raw = span / count;
    let pow = 10f64.powf(raw.log10().floor());
    let step = pow
        * [1.0, 2.0, 2.5, 5.0, 10.0]
            .into_iter()
            .find(|m| m * pow >= raw * 0.999)
            .unwrap_or(10.0);
    let digits = (0..=6)
        .find(|digits| {
            let shifted = step * 10f64.powi(*digits);
            (shifted - shifted.round()).abs() < 1e-6
        })
        .unwrap_or(6) as usize;
    let first = (min / step - 1e-9).ceil();
    (0..=(count as usize * 3))
        .map(|i| (first + i as f64) * step)
        .take_while(|value| *value <= max + step * 1e-9)
        .map(|value| ((value - min) / span, figure(value, Some(digits))))
        .collect()
}

/// An end of the scale, as short as it can be said: `0`, `7.5`, `10 k`,
/// `2.5 M`.
pub fn figure(value: f64, digits: Option<usize>) -> String {
    let short = |value: f64, digits: usize| {
        let text = format!("{value:.digits$}");
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            text
        }
    };
    // No "-0".
    let value = if value == 0.0 { 0.0 } else { value };
    if value.abs() >= 1_000_000.0 {
        format!("{} M", short(value / 1_000_000.0, 2))
    } else if value.abs() >= 10_000.0 {
        format!("{} k", short(value / 1000.0, 1))
    } else {
        digits.map_or_else(|| short(value, 2), |digits| format!("{value:.digits$}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_without_limits_has_no_bands() {
        assert_eq!(Limits::of(0.0, 0.0, "{}").bands(0.0, 100.0), []);
        assert_eq!(Limits::of(0.0, 0.0, "").bands(0.0, 100.0), []);
        assert_eq!(Limits::of(0.0, 0.0, "not json low_").bands(0.0, 1.0), []);
    }

    #[test]
    fn the_flag_decides_a_high_limit_and_without_one_zero_is_unset() {
        let limits = Limits::of(0.0, 5.0, r#"{"warn_enabled":true,"crit_enabled":false}"#);
        assert_eq!((limits.high_warn, limits.high_crit), (Some(0.0), None));
        assert_eq!(Limits::of(-5.0, 9.0, "{}").high_warn, None);
        assert_eq!(Limits::of(-5.0, 9.0, "{}").high_crit, Some(9.0));
    }

    #[test]
    fn low_and_high_bands_run_from_the_low_end() {
        let limits = Limits::of(80.0, 90.0, r#"{"low_warn":20,"low_crit":10}"#);
        let bands: Vec<_> = limits
            .bands(0.0, 100.0)
            .into_iter()
            .map(|band| (band.from, band.to, band.out))
            .collect();
        assert_eq!(
            bands,
            [
                (0.0, 0.1, Out::Critical),
                (0.1, 0.2, Out::Warning),
                (0.8, 0.9, Out::Warning),
                (0.9, 1.0, Out::Critical)
            ]
        );
        // A warning without a critical limit runs to the end.
        let bands = Limits::of(80.0, 0.0, "{}").bands(0.0, 100.0);
        assert_eq!((bands.len(), bands[0].to), (1, 1.0));
    }

    #[test]
    fn ticks_are_round_and_never_repeat() {
        let texts = |min, max| -> Vec<String> {
            nice_ticks(min, max, 5.0)
                .into_iter()
                .map(|(_, text)| text)
                .collect()
        };
        assert_eq!(texts(0.0, 100.0), ["0", "20", "40", "60", "80", "100"]);
        assert_eq!(texts(6.5, 8.5), ["6.5", "7.0", "7.5", "8.0", "8.5"]);
        assert_eq!(texts(0.0, 50_000.0)[1], "10 k");
        assert!(nice_ticks(5.0, 5.0, 5.0).is_empty());
        assert!(nice_ticks(0.0, f64::INFINITY, 5.0).is_empty());
    }

    #[test]
    fn figures_are_short() {
        assert_eq!(figure(0.0, None), "0");
        assert_eq!(figure(-0.0, Some(0)), "0");
        assert_eq!(figure(7.5, None), "7.5");
        assert_eq!(figure(100.0, None), "100");
        assert_eq!(figure(2_500_000.0, None), "2.5 M");
    }
}
