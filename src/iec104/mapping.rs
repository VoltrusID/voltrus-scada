//! From IEC 104 information objects to tag values: value, quality, quality detail, time and the
//! event record (docs/specs/iec104-driver.md section 3).

use mt_iec104::elements::quality as q;
use mt_iec104::{Asdu, Dpi, InfoObject, ObjectData, cause};

use crate::events::{EventRecord, flags};
use crate::models::{Iec104Point, Iec104Station};
use crate::quality::{Quality, detail};

/// One value for the cache.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub name: String,
    pub value: f64,
    pub quality: Quality,
    pub detail: u16,
    /// The station's time, when the object carried a valid one within the allowed skew.
    pub source_ms: Option<i64>,
}

/// The raw number of monitored data. Double points are their DPI (0 intermediate, 1 off/open,
/// 2 on/closed, 3 faulty), single points 0/1, counters the count. Commands and system data give
/// nothing.
pub fn raw_value(data: &ObjectData) -> Option<f64> {
    mt_iec104::object_value(data).map(|(v, _)| v)
}

/// Quality and detail bits of an object. IV → Bad; NT → UncertainStale; OV, SB or BL → Uncertain;
/// the most severe wins. EI (protection) and the counter's IV are kept as detail too.
pub fn quality_of(data: &ObjectData) -> (Quality, u16) {
    let (qd, ov_ei_bits) = match data {
        ObjectData::Single { quality, .. } | ObjectData::Double { quality, .. } => (*quality, 0),
        ObjectData::Step { quality, .. }
        | ObjectData::Bitstring { quality, .. }
        | ObjectData::Scaled { quality, .. }
        | ObjectData::Float { quality, .. }
        | ObjectData::PackedSingle { quality, .. } => (*quality, *quality & q::OV),
        ObjectData::Normalized { quality, .. } => {
            (quality.unwrap_or(0), quality.unwrap_or(0) & q::OV)
        }
        ObjectData::ProtectionEvent { quality, .. }
        | ObjectData::ProtectionStart { quality, .. }
        | ObjectData::ProtectionOutput { quality, .. } => (*quality, *quality & q::EI),
        ObjectData::Counter { reading } => (if reading.invalid { q::IV } else { 0 }, 0),
        _ => (0, 0),
    };
    let mut d = 0u16;
    for (bit, det) in [
        (q::IV, detail::INVALID),
        (q::NT, detail::NOT_TOPICAL),
        (q::SB, detail::SUBSTITUTED),
        (q::BL, detail::BLOCKED),
    ] {
        if qd & bit != 0 {
            d |= det;
        }
    }
    if ov_ei_bits & q::OV != 0 {
        d |= detail::OVERFLOW;
    }
    if ov_ei_bits & q::EI != 0 {
        d |= detail::ELAPSED_INVALID;
    }
    let quality = if d & detail::INVALID != 0 {
        Quality::Bad
    } else if d & detail::NOT_TOPICAL != 0 {
        Quality::UncertainStale
    } else if d
        & (detail::OVERFLOW | detail::SUBSTITUTED | detail::BLOCKED | detail::ELAPSED_INVALID)
        != 0
    {
        Quality::Uncertain
    } else {
        Quality::Good
    };
    (quality, d)
}

/// Whether a point keeps every change in the events table by default.
fn soe_by_default(data: &ObjectData, time_tagged: bool) -> bool {
    matches!(
        data,
        ObjectData::Single { .. }
            | ObjectData::Double { .. }
            | ObjectData::ProtectionEvent { .. }
            | ObjectData::ProtectionStart { .. }
            | ObjectData::ProtectionOutput { .. }
    ) || time_tagged
}

/// The station time of an object as Unix ms and the event flags it implies.
fn station_time(
    obj: &InfoObject,
    station: &Iec104Station,
    recv_ms: i64,
) -> (Option<i64>, Option<i64>, u16) {
    let Some(t) = obj.time else {
        return (None, None, 0);
    };
    if t.invalid {
        return (
            t.to_unix_ms(station.station_utc_offset_minutes),
            None,
            flags::TIME_INVALID,
        );
    }
    let Some(ms) = t.to_unix_ms(station.station_utc_offset_minutes) else {
        return (None, None, flags::TIME_INVALID);
    };
    if ms > recv_ms + station.max_clock_skew_secs as i64 * 1000 {
        // Kept in the event record, not used as the value's time.
        return (Some(ms), None, flags::CLOCK_SUSPECT);
    }
    (Some(ms), Some(ms), 0)
}

/// The configured point at (CA, IOA).
fn point(station: &Iec104Station, ca: u16, ioa: u32) -> Option<&Iec104Point> {
    station.points.iter().find(|p| p.ca == ca && p.ioa == ioa)
}

/// Readings for the cache and records for the events table from one monitor-direction ASDU.
/// Objects at addresses no point is configured for are skipped.
pub fn map_asdu(
    station: &Iec104Station,
    cache_id: &str,
    asdu: &Asdu,
    recv_ms: i64,
) -> (Vec<Reading>, Vec<EventRecord>) {
    let mut readings = Vec::new();
    let mut events = Vec::new();
    if !(1..=40).contains(&asdu.type_id.0) {
        return (readings, events);
    }
    for obj in &asdu.objects {
        let Some(p) = point(station, asdu.ca, obj.ioa) else {
            continue;
        };
        let Some(raw) = raw_value(&obj.data) else {
            continue;
        };
        let value = raw * p.scale + p.offset;
        let (quality, mut d) = quality_of(&obj.data);
        let (event_time, value_time, event_flags) = station_time(obj, station, recv_ms);
        if event_flags & flags::TIME_INVALID != 0 {
            d |= detail::TIME_INVALID;
        }
        readings.push(Reading {
            name: p.name.clone(),
            value,
            quality,
            detail: d,
            source_ms: value_time,
        });
        let keep = p
            .soe
            .unwrap_or_else(|| soe_by_default(&obj.data, obj.time.is_some()));
        // Interrogation answers are states, not events; keep them only for points that are
        // explicitly on (to see what each GI reported).
        let is_change = matches!(
            asdu.cot.cause,
            cause::SPONTANEOUS | cause::RETURN_REMOTE | cause::RETURN_LOCAL
        ) || obj.time.is_some();
        if keep && (is_change || p.soe == Some(true)) {
            events.push(EventRecord {
                device_id: cache_id.to_string(),
                metric: p.name.clone(),
                source_ts_ms: event_time,
                recv_ts_ms: recv_ms,
                value,
                quality,
                quality_detail: d,
                cause: mt_iec104::Cot::cause_name(asdu.cot.cause),
                flags: event_flags,
            });
        }
    }
    (readings, events)
}

/// Label of a double point state, for logs.
pub fn dpi_label(v: f64) -> &'static str {
    match Dpi::from_bits(v as u8) {
        Dpi::Intermediate => "intermediate",
        Dpi::Off => "off",
        Dpi::On => "on",
        Dpi::Indeterminate => "faulty",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mt_iec104::elements::Cp56Time2a;
    use mt_iec104::{Cot, TypeId};

    fn station() -> Iec104Station {
        serde_json::from_str(
            r#"{"name":"S","endpoints":["127.0.0.1"],"station_utc_offset_minutes":420,
                "points":[{"name":"cb","ca":1,"ioa":1001},
                          {"name":"p","ca":1,"ioa":3001,"scale":1000,"offset":0},
                          {"name":"u","ca":1,"ioa":3002,"soe":true},
                          {"name":"kwh","ca":1,"ioa":5001}]}"#,
        )
        .unwrap()
    }

    fn asdu(type_id: TypeId, cause: u8, objects: Vec<InfoObject>) -> Asdu {
        Asdu {
            type_id,
            sequence: false,
            cot: Cot::new(cause),
            ca: 1,
            objects,
        }
    }

    fn obj(ioa: u32, data: ObjectData, time: Option<Cp56Time2a>) -> InfoObject {
        InfoObject { ioa, data, time }
    }

    #[test]
    fn quality_bits_map_to_quality_and_detail() {
        let f = |quality| ObjectData::Float {
            value: 1.0,
            quality,
        };
        assert_eq!(quality_of(&f(0)), (Quality::Good, 0));
        assert_eq!(
            quality_of(&f(q::IV | q::SB)),
            (Quality::Bad, detail::INVALID | detail::SUBSTITUTED)
        );
        assert_eq!(
            quality_of(&f(q::NT)),
            (Quality::UncertainStale, detail::NOT_TOPICAL)
        );
        assert_eq!(
            quality_of(&f(q::OV)),
            (Quality::Uncertain, detail::OVERFLOW)
        );
        assert_eq!(quality_of(&f(q::BL)), (Quality::Uncertain, detail::BLOCKED));
        // In a single point bit 1 is the value, not OV.
        assert_eq!(
            quality_of(&ObjectData::Single {
                value: true,
                quality: 0
            }),
            (Quality::Good, 0)
        );
        let ev = ObjectData::ProtectionEvent {
            state: Dpi::On,
            quality: q::EI,
            elapsed_ms: 10,
        };
        assert_eq!(
            quality_of(&ev),
            (Quality::Uncertain, detail::ELAPSED_INVALID)
        );
    }

    #[test]
    fn spontaneous_time_tagged_changes_become_events_in_station_time() {
        let s = station();
        // 2026-12-07 17:15:30.250 at the station (UTC+7) = 10:15:30.250 UTC.
        let t = Cp56Time2a::from_unix_ms(1_796_638_530_250, 420);
        let recv = 1_796_638_531_000;
        let a = asdu(
            TypeId::M_DP_TB_1,
            cause::SPONTANEOUS,
            vec![
                obj(
                    1001,
                    ObjectData::Double {
                        value: Dpi::Intermediate,
                        quality: 0,
                    },
                    Some(t),
                ),
                obj(
                    1001,
                    ObjectData::Double {
                        value: Dpi::On,
                        quality: 0,
                    },
                    Some(t),
                ),
            ],
        );
        let (readings, events) = map_asdu(&s, "iec104_1", &a, recv);
        assert_eq!(readings.len(), 2);
        assert_eq!(events.len(), 2, "both changes of the breaker are kept");
        assert_eq!(events[0].source_ts_ms, Some(1_796_638_530_250));
        assert_eq!((events[1].value, events[1].cause.as_str()), (2.0, "spont"));
        assert_eq!(readings[1].source_ms, Some(1_796_638_530_250));
        assert_eq!(dpi_label(readings[1].value), "on");
    }

    #[test]
    fn interrogation_answers_update_values_without_events_unless_asked() {
        let s = station();
        let a = asdu(
            TypeId::M_ME_NC_1,
            cause::INTERROGATED_STATION,
            vec![
                obj(
                    3001,
                    ObjectData::Float {
                        value: 4.2,
                        quality: 0,
                    },
                    None,
                ),
                obj(
                    3002,
                    ObjectData::Float {
                        value: 20.4,
                        quality: q::SB,
                    },
                    None,
                ),
                obj(
                    9999,
                    ObjectData::Float {
                        value: 1.0,
                        quality: 0,
                    },
                    None,
                ),
            ],
        );
        let (readings, events) = map_asdu(&s, "iec104_1", &a, 1_000);
        assert_eq!(readings.len(), 2, "unconfigured IOA 9999 is skipped");
        assert!((readings[0].value - 4200.0).abs() < 1e-3, "scale applied");
        assert_eq!(readings[1].detail, detail::SUBSTITUTED);
        assert_eq!(events.len(), 1, "only the point with soe = true");
        assert_eq!(events[0].metric, "u");
        assert_eq!(events[0].cause, "inrogen");
    }

    #[test]
    fn future_and_invalid_station_times_are_flagged() {
        let s = station();
        let recv = 1_796_638_530_000;
        let future = Cp56Time2a::from_unix_ms(recv + 60_000, 420);
        let a = asdu(
            TypeId::M_SP_TB_1,
            cause::SPONTANEOUS,
            vec![obj(
                1001,
                ObjectData::Single {
                    value: true,
                    quality: 0,
                },
                Some(future),
            )],
        );
        // IOA 1001 is configured as "cb"; a single point there is still mapped by address.
        let (readings, events) = map_asdu(&s, "iec104_1", &a, recv);
        assert_eq!(readings[0].source_ms, None, "not used as the value's time");
        assert_eq!(events[0].flags, flags::CLOCK_SUSPECT);
        assert_eq!(
            events[0].source_ts_ms,
            Some(recv + 60_000),
            "kept in the event"
        );
        let invalid = Cp56Time2a {
            invalid: true,
            ..Cp56Time2a::from_unix_ms(recv, 420)
        };
        let a = asdu(
            TypeId::M_SP_TB_1,
            cause::SPONTANEOUS,
            vec![obj(
                1001,
                ObjectData::Single {
                    value: false,
                    quality: 0,
                },
                Some(invalid),
            )],
        );
        let (readings, events) = map_asdu(&s, "iec104_1", &a, recv);
        assert_eq!(readings[0].detail, detail::TIME_INVALID);
        assert_eq!(events[0].flags, flags::TIME_INVALID);
    }

    #[test]
    fn commands_and_system_data_are_not_values() {
        let s = station();
        let a = asdu(
            TypeId::C_IC_NA_1,
            cause::ACTIVATION_CON,
            vec![obj(0, ObjectData::Interrogation { qoi: 20 }, None)],
        );
        assert_eq!(map_asdu(&s, "iec104_1", &a, 0), (vec![], vec![]));
        let counter = ObjectData::Counter {
            reading: mt_iec104::CounterReading {
                value: 7,
                sequence: 1,
                carry: false,
                adjusted: false,
                invalid: true,
            },
        };
        assert_eq!(quality_of(&counter), (Quality::Bad, detail::INVALID));
    }
}
