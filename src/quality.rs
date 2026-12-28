//! Per-value data quality, after the OPC UA Good / Uncertain / Bad model.
//!
//! A value that is not `Good` must not drive alarms or interlocks: drivers
//! mark what they know (a failed item, a device exception, a lost connection)
//! and the cache marks values that stopped updating as stale. History keeps
//! `Good` and `Uncertain` samples (an uncertain reading is still data) and
//! drops bad and stale ones, so the trend shows a gap (docs/historian.md).

use serde::{Deserialize, Serialize};

/// The quality of one cached value. Serialized as a snake_case string so
/// clients can test the family with a prefix (`bad*`, `uncertain*`).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    #[default]
    Good,
    /// The source says the value is usable but not trustworthy.
    Uncertain,
    /// The value was read once but has not been refreshed for several poll intervals.
    UncertainStale,
    /// The source says the value is unusable, for no reason we know more about.
    Bad,
    /// The device cannot be reached; the value is the last one read.
    BadCommFailure,
    /// The device answered this item with an error.
    BadDeviceError,
    /// The item is configured in a way the device or driver cannot serve.
    BadConfigError,
    /// Never read since the server started, on a device that is not known to
    /// be offline: it was not tried yet, or answers without this item.
    BadNoValue,
}

impl Quality {
    pub fn is_good(self) -> bool {
        self == Quality::Good
    }

    pub fn is_bad(self) -> bool {
        matches!(
            self,
            Quality::Bad
                | Quality::BadCommFailure
                | Quality::BadDeviceError
                | Quality::BadConfigError
                | Quality::BadNoValue
        )
    }

    pub fn is_uncertain(self) -> bool {
        matches!(self, Quality::Uncertain | Quality::UncertainStale)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Quality::Good => "good",
            Quality::Uncertain => "uncertain",
            Quality::UncertainStale => "uncertain_stale",
            Quality::Bad => "bad",
            Quality::BadCommFailure => "bad_comm_failure",
            Quality::BadDeviceError => "bad_device_error",
            Quality::BadConfigError => "bad_config_error",
            Quality::BadNoValue => "bad_no_value",
        }
    }

    /// Rank for "worst of": bad > uncertain > good.
    fn severity(self) -> u8 {
        if self.is_bad() {
            2
        } else if self.is_uncertain() {
            1
        } else {
            0
        }
    }

    /// The worse of two qualities (the first one on a tie).
    pub fn worst(self, other: Quality) -> Quality {
        if other.severity() > self.severity() {
            other
        } else {
            self
        }
    }

    /// The quality a driver implies by handing over a value without saying:
    /// NaN and infinities are how drivers have always reported "no value".
    pub fn implied_by(value: f64) -> Quality {
        if value.is_finite() {
            Quality::Good
        } else {
            Quality::Bad
        }
    }
}

/// A value is stale after this many poll intervals without a refresh.
pub const STALE_POLL_INTERVALS: i64 = 3;
/// Floor for the stale window, so a fast poller that hiccups once or a slow
/// cache reader does not flicker values to stale.
pub const MIN_STALE_MS: i64 = 5_000;

/// How long a value read every `interval_ms` stays fresh.
pub fn stale_after_ms(interval_ms: u64) -> i64 {
    (interval_ms as i64)
        .saturating_mul(STALE_POLL_INTERVALS)
        .max(MIN_STALE_MS)
}

/// The quality of a value when it is read at `now_ms`: a good value that is
/// older than the stale window becomes `UncertainStale`. Without a known poll
/// interval (report-by-exception sources such as OPC UA subscriptions, where
/// an unchanged value is not re-sent) age says nothing, so nothing goes stale.
pub fn effective(
    stored: Quality,
    ts_ms: i64,
    now_ms: i64,
    poll_interval_ms: Option<u64>,
) -> Quality {
    match poll_interval_ms {
        Some(interval) if stored.is_good() && now_ms - ts_ms > stale_after_ms(interval) => {
            Quality::UncertainStale
        }
        _ => stored,
    }
}

/// Quality detail: why a value has the quality it has, as protocol flags say it. The enum above
/// stays the summary everything else uses; these bits keep what it cannot say, such as "substituted
/// by the RTU" versus "invalid". Stored per metric in the cache and per event.
pub mod detail {
    /// IEC 104 IV, DNP3 flags without ONLINE.
    pub const INVALID: u16 = 0x0001;
    /// IEC 104 NT: not topical (not updated within the station's own time limit).
    pub const NOT_TOPICAL: u16 = 0x0002;
    /// IEC 104 SB: substituted by an operator or an automatic source.
    pub const SUBSTITUTED: u16 = 0x0004;
    /// IEC 104 BL: blocked for transmission.
    pub const BLOCKED: u16 = 0x0008;
    /// IEC 104 OV: overflow.
    pub const OVERFLOW: u16 = 0x0010;
    /// IEC 104 EI: elapsed time invalid (protection events).
    pub const ELAPSED_INVALID: u16 = 0x0020;
    /// The device marked its time stamp invalid (CP56Time2a IV).
    pub const TIME_INVALID: u16 = 0x0040;
    /// DNP3 LOCAL_FORCED.
    pub const LOCAL_FORCED: u16 = 0x0080;
    /// DNP3 REMOTE_FORCED.
    pub const REMOTE_FORCED: u16 = 0x0100;
    /// DNP3 RESTART.
    pub const RESTART: u16 = 0x0200;
    /// DNP3 COMM_LOST.
    pub const COMM_LOST: u16 = 0x0400;
    /// DNP3 analog OVER_RANGE / counter ROLLOVER / binary CHATTER_FILTER (bit 5 of the flags).
    pub const FLAG_BIT5: u16 = 0x0800;
    /// DNP3 analog REFERENCE_ERR / counter DISCONTINUITY (bit 6 of the flags).
    pub const FLAG_BIT6: u16 = 0x1000;

    const NAMES: [(u16, &str); 13] = [
        (INVALID, "IV"),
        (NOT_TOPICAL, "NT"),
        (SUBSTITUTED, "SB"),
        (BLOCKED, "BL"),
        (OVERFLOW, "OV"),
        (ELAPSED_INVALID, "EI"),
        (TIME_INVALID, "TIME_IV"),
        (LOCAL_FORCED, "LOCAL_FORCED"),
        (REMOTE_FORCED, "REMOTE_FORCED"),
        (RESTART, "RESTART"),
        (COMM_LOST, "COMM_LOST"),
        (FLAG_BIT5, "FLAG_BIT5"),
        (FLAG_BIT6, "FLAG_BIT6"),
    ];

    /// Names of the bits set in `bits`.
    pub fn names(bits: u16) -> Vec<&'static str> {
        NAMES
            .iter()
            .filter(|(b, _)| bits & b != 0)
            .map(|(_, n)| *n)
            .collect()
    }

    /// The detail bits a DNP3 point flags octet implies (bit 0 ONLINE, 1 RESTART, 2 COMM_LOST,
    /// 3 REMOTE_FORCED, 4 LOCAL_FORCED, 5 and 6 type-specific).
    pub fn from_dnp3_flags(flags: u8) -> u16 {
        let mut d = 0;
        if flags & 0x01 == 0 {
            d |= INVALID;
        }
        for (bit, detail) in [
            (0x02, RESTART),
            (0x04, COMM_LOST),
            (0x08, REMOTE_FORCED),
            (0x10, LOCAL_FORCED),
            (0x20, FLAG_BIT5),
            (0x40, FLAG_BIT6),
        ] {
            if flags & bit != 0 {
                d |= detail;
            }
        }
        d
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn dnp3_flags_map_to_detail_bits() {
            assert_eq!(from_dnp3_flags(0x01), 0);
            assert_eq!(from_dnp3_flags(0x00), INVALID);
            assert_eq!(
                from_dnp3_flags(0x01 | 0x10 | 0x20),
                LOCAL_FORCED | FLAG_BIT5
            );
            assert_eq!(
                names(INVALID | SUBSTITUTED | COMM_LOST),
                ["IV", "SB", "COMM_LOST"]
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_as_snake_case_strings() {
        assert_eq!(
            serde_json::to_string(&Quality::BadCommFailure).unwrap(),
            "\"bad_comm_failure\""
        );
        for q in [
            Quality::Good,
            Quality::Uncertain,
            Quality::UncertainStale,
            Quality::Bad,
            Quality::BadCommFailure,
            Quality::BadDeviceError,
            Quality::BadConfigError,
            Quality::BadNoValue,
        ] {
            assert_eq!(
                serde_json::to_string(&q).unwrap(),
                format!("\"{}\"", q.as_str())
            );
        }
    }

    #[test]
    fn families() {
        assert!(Quality::Good.is_good());
        assert!(Quality::BadDeviceError.is_bad());
        assert!(!Quality::BadDeviceError.is_uncertain());
        assert!(Quality::UncertainStale.is_uncertain());
        assert!(!Quality::UncertainStale.is_good());
    }

    #[test]
    fn worst_prefers_bad_then_uncertain() {
        assert_eq!(Quality::Good.worst(Quality::Uncertain), Quality::Uncertain);
        assert_eq!(Quality::Bad.worst(Quality::Uncertain), Quality::Bad);
        assert_eq!(
            Quality::UncertainStale.worst(Quality::BadCommFailure),
            Quality::BadCommFailure
        );
    }

    #[test]
    fn nan_implies_bad() {
        assert_eq!(Quality::implied_by(1.5), Quality::Good);
        assert_eq!(Quality::implied_by(f64::NAN), Quality::Bad);
        assert_eq!(Quality::implied_by(f64::INFINITY), Quality::Bad);
    }

    #[test]
    fn stale_after_three_intervals_with_a_floor() {
        assert_eq!(stale_after_ms(1000), 5_000);
        assert_eq!(stale_after_ms(10_000), 30_000);
        let now = 1_000_000;
        // 1 s poll: fresh at 5 s old, stale past it.
        assert_eq!(
            effective(Quality::Good, now - 5_000, now, Some(1000)),
            Quality::Good
        );
        assert_eq!(
            effective(Quality::Good, now - 5_001, now, Some(1000)),
            Quality::UncertainStale
        );
        // 10 s poll: 20 s old is still fresh.
        assert_eq!(
            effective(Quality::Good, now - 20_000, now, Some(10_000)),
            Quality::Good
        );
    }

    #[test]
    fn stale_never_hides_bad_and_needs_an_interval() {
        let now = 1_000_000;
        assert_eq!(
            effective(Quality::BadCommFailure, 0, now, Some(1000)),
            Quality::BadCommFailure
        );
        assert_eq!(effective(Quality::Good, 0, now, None), Quality::Good);
    }
}
