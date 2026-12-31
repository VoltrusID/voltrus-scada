//! How an on/off tag reads (the web client's `tagKind.ts`): a pump runs, a
//! valve is open, a fault bit is tripped. What it is comes from its name.

use crate::api::DataSource;

/// The words of an on/off tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Words {
    Running,
    Open,
    Tripped,
    On,
}

impl Words {
    /// First match wins: a pump's fault bit says nothing about the pump
    /// running. English, Indonesian, German and Chinese, as on the web.
    pub fn of(name: &str) -> Self {
        const TRIPPED: &[&str] = &[
            "trip", "tripped", "fault", "alarm", "fail", "failure", "failed", "gangguan", "störung",
        ];
        const OPEN: &[&str] = &["valve", "katup", "ventil"];
        const RUNNING: &[&str] = &[
            "dosing",
            "dosierpumpe",
            "dosis",
            "blower",
            "fan",
            "kipas",
            "gebläse",
            "ventilator",
            "compressor",
            "kompresor",
            "kompressor",
            "conveyor",
            "konveyor",
            "förderband",
            "pump",
            "pompa",
            "pumpe",
            "motor",
            "mixer",
            "agitator",
            "drive",
            "rake",
            "pengaduk",
            "rührwerk",
            "antrieb",
        ];
        let name = name.to_lowercase();
        let words: Vec<&str> = name
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .collect();
        let any = |list: &[&str]| words.iter().any(|word| list.contains(word));
        let has = |list: &[&str]| list.iter().any(|part| name.contains(part));
        if any(TRIPPED) || has(&["故障", "报警"]) {
            Self::Tripped
        } else if any(&["dosing", "dosis"]) || has(&["加药", "风机", "压缩机", "输送"]) {
            Self::Running
        } else if any(OPEN) || has(&["阀"]) {
            Self::Open
        } else if any(RUNNING) || has(&["泵", "电机", "搅拌"]) || name.contains("pumpe") {
            Self::Running
        } else {
            Self::On
        }
    }

    pub fn text(self, on: bool) -> &'static str {
        match (self, on) {
            (Self::Running, true) => "Running",
            (Self::Running, false) => "Stopped",
            (Self::Open, true) => "Open",
            (Self::Open, false) => "Closed",
            (Self::Tripped, true) => "Tripped",
            (Self::Tripped, false) => "OK",
            (Self::On, true) => "On",
            (Self::On, false) => "Off",
        }
    }
}

/// 0 or 1 in whole numbers without a unit.
pub fn is_on_off(tag: &DataSource) -> bool {
    tag.min_val == 0.0 && tag.max_val == 1.0 && tag.decimals == 0 && tag.unit.trim().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_says_what_on_means() {
        for (name, on, off) in [
            ("Intake Pump P-101A", "Running", "Stopped"),
            ("Intake Pump P-101B Trip", "Tripped", "OK"),
            ("Intake Valve XV-101", "Open", "Closed"),
            ("Pompa Air Baku", "Running", "Stopped"),
            ("Dosierpumpe 2", "Running", "Stopped"),
            ("进水泵", "Running", "Stopped"),
            ("Door contact", "On", "Off"),
            // Whole words only: no fan in "infant", no trip in "strip".
            ("Infant strip", "On", "Off"),
        ] {
            let words = Words::of(name);
            assert_eq!((words.text(true), words.text(false)), (on, off), "{name}");
        }
    }
}
