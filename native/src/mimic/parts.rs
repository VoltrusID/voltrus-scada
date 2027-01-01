//! Screens drawn from free parts (docs/screen-format.md): what a `shape` or
//! `text` part looks like, how any part moves and blinks, the screen's own
//! settings (design size, colour, popup or not) and what a click on a part
//! does. Follows `client/src/scada2` (`parts.ts`, `format.ts`,
//! `animation.ts`, `screen.ts`, `actions.ts`); `parts.json`, written by the
//! web code, checks the two agree. Plain data, no UI.

use serde_json::Value;

use super::{Layout, STAGE_H, STAGE_W, Widget, WidgetKind};
use crate::designer::expr::{js_number, js_round, to_fixed};

// ── Values as text (`format.ts`) ──────────────────────────────────────────

/// Width and precision are capped here, formats at [`MAX_FORMAT`].
const MAX_WIDTH: usize = 32;
const MAX_FORMAT: usize = 256;

/// A value as a number for a numeric conversion (`toNumber`).
fn numeric(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64().filter(|x| x.is_finite()),
        Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
        Value::String(text) if !text.trim().is_empty() => {
            text.trim().parse().ok().filter(|x: &f64| x.is_finite())
        }
        _ => None,
    }
}

/// A value as JavaScript's `String()` writes it.
fn plain(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Number(number) => number.as_f64().map_or_else(String::new, js_number),
        other => other.to_string(),
    }
}

fn pad(text: String, width: usize, left: bool, zero: bool) -> String {
    let length = text.chars().count();
    if length >= width {
        return text;
    }
    let fill = width - length;
    if left {
        return text + &" ".repeat(fill);
    }
    if !zero {
        return " ".repeat(fill) + &text;
    }
    // Zeros go after the sign and the 0x, 0o or 0b.
    let sign = usize::from(text.starts_with(['-', '+', ' ']));
    let rest = &text[sign..];
    let prefix = if ["0x", "0X", "0o", "0b"].iter().any(|p| rest.starts_with(p)) {
        2
    } else {
        0
    };
    let (head, body) = text.split_at(sign + prefix);
    format!("{head}{}{body}", "0".repeat(fill))
}

/// `toExponential` with the two-digit exponent the format writes.
fn exponential(x: f64, precision: usize) -> String {
    let text = format!("{x:.precision$e}");
    let (digits, exponent) = text.split_once('e').unwrap_or((&text, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let sign = if exponent < 0 { '-' } else { '+' };
    format!("{digits}e{sign}{:02}", exponent.abs())
}

/// One conversion of a format.
struct Spec<'a> {
    flags: &'a str,
    width: usize,
    precision: Option<usize>,
    conversion: char,
}

impl<'a> Spec<'a> {
    /// The conversion `text` starts with (after its `%`), and its length.
    fn parse(text: &'a str) -> Option<(Self, usize)> {
        let bytes = text.as_bytes();
        let run = |from: usize, most: usize, ok: fn(&u8) -> bool| {
            bytes[from..]
                .iter()
                .take(most)
                .take_while(|b| ok(b))
                .count()
        };
        let flags = run(0, usize::MAX, |b| b"-+ 0#".contains(b));
        let mut at = flags;
        let digits = run(at, 2, u8::is_ascii_digit);
        let width = text[at..at + digits].parse().unwrap_or(0);
        at += digits;
        let mut precision = None;
        if bytes.get(at) == Some(&b'.') {
            let digits = run(at + 1, 2, u8::is_ascii_digit);
            if digits > 0 {
                precision = text[at + 1..=at + digits].parse().ok();
                at += 1 + digits;
            }
        }
        let conversion = *bytes.get(at)? as char;
        "diFfEeGgXxobs%".contains(conversion).then_some((
            Self {
                flags: &text[..flags],
                width: width.min(MAX_WIDTH),
                precision: precision.map(|p: usize| p.min(MAX_WIDTH)),
                conversion,
            },
            at + 1,
        ))
    }

    fn write(&self, value: &Value) -> String {
        let left = self.flags.contains('-');
        if self.conversion == 's' {
            let text = match value {
                Value::Number(number) => number
                    .as_f64()
                    .map_or_else(String::new, |x| js_number(js_round(x * 1e6) / 1e6)),
                other => plain(other),
            };
            let text = match self.precision {
                Some(most) => text.chars().take(most).collect(),
                None => text,
            };
            return pad(text, self.width, left, false);
        }
        let Some(x) = numeric(value) else {
            return String::new();
        };
        let plus = if self.flags.contains('+') {
            "+"
        } else if self.flags.contains(' ') {
            " "
        } else {
            ""
        };
        let signed =
            |body: String, negative: bool| format!("{}{body}", if negative { "-" } else { plus });
        let upper = |text: String, yes: bool| if yes { text.to_uppercase() } else { text };
        let size = x.abs();
        #[allow(clippy::cast_precision_loss)]
        let out = match self.conversion {
            'd' | 'i' => {
                let whole = js_round(size);
                signed(js_number(whole), x < 0.0 && whole != 0.0)
            }
            'f' | 'F' => {
                let text = to_fixed(size, self.precision.unwrap_or(6) as f64);
                let zero = text.parse::<f64>().is_ok_and(|shown| shown == 0.0);
                signed(text, x < 0.0 && !zero)
            }
            'e' | 'E' => signed(
                upper(
                    exponential(size, self.precision.unwrap_or(6)),
                    self.conversion == 'E',
                ),
                x < 0.0,
            ),
            'g' | 'G' => {
                let digits = self.precision.unwrap_or(6).max(1);
                let shown = format!("{size:.*e}", digits - 1).parse().unwrap_or(size);
                signed(upper(js_number(shown), self.conversion == 'G'), x < 0.0)
            }
            _ => self.whole(x),
        };
        pad(out, self.width, left, self.flags.contains('0') && !left)
    }

    /// `x X o b`: the whole part, a negative one as 32-bit two's complement.
    fn whole(&self, x: f64) -> String {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_lossless
        )]
        let whole: u128 = if x.trunc() < 0.0 {
            // `>>> 0`: modulo 2^32.
            x.trunc().rem_euclid(4_294_967_296.0) as u128
        } else {
            x.trunc() as u128
        };
        let (digits, prefix) = match self.conversion {
            'o' => (format!("{whole:o}"), "0o"),
            'b' => (format!("{whole:b}"), "0b"),
            'X' => (format!("{whole:X}"), "0X"),
            _ => (format!("{whole:x}"), "0x"),
        };
        if self.flags.contains('#') && whole != 0 {
            format!("{prefix}{digits}")
        } else {
            digits
        }
    }
}

/// `format` (printf style) with its conversions filled from `value`; any
/// other `%` stays as written.
pub fn format_value(format: &str, value: &Value) -> String {
    let end = format
        .char_indices()
        .nth(MAX_FORMAT)
        .map_or(format.len(), |(at, _)| at);
    let mut rest = &format[..end];
    let mut out = String::new();
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        match Spec::parse(rest) {
            Some((spec, length)) => {
                if spec.conversion == '%' {
                    out.push('%');
                } else {
                    out.push_str(&spec.write(value));
                }
                rest = &rest[length..];
            }
            None => out.push('%'),
        }
    }
    out.push_str(rest);
    out
}

/// What a text part shows: its (bound) value through its format when it has
/// one, else its text.
pub fn display_text(widget: &Widget) -> String {
    let value = widget.get("value").filter(|v| v.as_str() != Some(""));
    match value {
        Some(value) => {
            let format = widget.text("format").filter(|f| !f.is_empty());
            format_value(format.unwrap_or("%s"), value)
        }
        None => widget.get("text").map_or_else(String::new, plain),
    }
}

// ── Geometry (`parts.ts`) ─────────────────────────────────────────────────

/// The valid points of a line, polyline or polygon, in the part's pixels.
pub fn points(widget: &Widget) -> Vec<(f64, f64)> {
    let pair = |point: &Value| {
        let x = point.get(0)?.as_f64()?;
        let y = point.get(1)?.as_f64()?;
        Some((x, y))
    };
    widget
        .get("points")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |points| points.iter().filter_map(pair).collect())
}

/// Scale a shape's points with its box, so a resize keeps the drawing in it.
pub(super) fn scale_points(widget: &mut Widget, sx: f64, sy: f64) {
    if widget.kind != WidgetKind::Shape || !widget.get("points").is_some_and(Value::is_array) {
        return;
    }
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    let scaled: Vec<Value> = points(widget)
        .into_iter()
        .map(|(x, y)| Value::from(vec![round(x * sx), round(y * sy)]))
        .collect();
    widget.config.insert("points".into(), Value::from(scaled));
}

/// On, off, on, … lengths of a line style, in multiples of the line width.
pub fn dash_array(dash: Option<&str>, width: f64) -> Vec<f64> {
    let u = width.max(1.0);
    let units: &[f64] = match dash {
        Some("dash") => &[6.0, 3.0],
        Some("dot") => &[1.0, 2.0],
        Some("dash_dot") => &[6.0, 2.0, 1.0, 2.0],
        Some("dash_dot_dot") => &[6.0, 2.0, 1.0, 2.0, 1.0, 2.0],
        _ => &[],
    };
    units.iter().map(|n| n * u).collect()
}

/// The filled part `(x, y, width, height)` of a `w` × `h` box.
pub fn fill_clip(percent: f64, direction: Option<&str>, w: f64, h: f64) -> (f64, f64, f64, f64) {
    let p = percent.clamp(0.0, 100.0) / 100.0;
    match direction {
        Some("down") => (0.0, 0.0, w, h * p),
        Some("right") => (0.0, 0.0, w * p, h),
        Some("left") => (w * (1.0 - p), 0.0, w * p, h),
        _ => (0.0, h * (1.0 - p), w, h * p),
    }
}

/// A colour as written: a literal, or a theme variable by its name.
#[derive(Debug, Clone, PartialEq)]
pub enum Color {
    /// Red, green, blue and opacity, 0 to 1.
    Rgba([f32; 4]),
    /// `var(--hmi-stroke)` → `hmi-stroke`.
    Var(String),
}

/// The colours pages name most; anything rarer is written `#rrggbb`.
const NAMED: [(&str, u32); 18] = [
    ("black", 0x00_00_00),
    ("white", 0xff_ff_ff),
    ("red", 0xff_00_00),
    ("green", 0x00_80_00),
    ("lime", 0x00_ff_00),
    ("blue", 0x00_00_ff),
    ("yellow", 0xff_ff_00),
    ("orange", 0xff_a5_00),
    ("gray", 0x80_80_80),
    ("grey", 0x80_80_80),
    ("silver", 0xc0_c0_c0),
    ("cyan", 0x00_ff_ff),
    ("magenta", 0xff_00_ff),
    ("navy", 0x00_00_80),
    ("maroon", 0x80_00_00),
    ("purple", 0x80_00_80),
    ("teal", 0x00_80_80),
    ("olive", 0x80_80_00),
];

fn rgb(value: u32) -> Color {
    #[allow(clippy::cast_precision_loss)]
    let channel = |shift: u32| (value >> shift & 0xff) as f32 / 255.0;
    Color::Rgba([channel(16), channel(8), channel(0), 1.0])
}

/// A CSS colour; `None` for one this console cannot read.
pub fn parse_color(text: &str) -> Option<Color> {
    let text = text.trim();
    if let Some(name) = text.strip_prefix("var(") {
        // A fallback after a comma is not needed: unknown names have one.
        let name = name.trim_end_matches(')').split(',').next()?.trim();
        return Some(Color::Var(name.strip_prefix("--")?.to_owned()));
    }
    if let Some(hex) = text.strip_prefix('#') {
        if !hex.is_ascii() {
            return None;
        }
        let digits: String = if hex.len() <= 4 {
            hex.chars().flat_map(|c| [c, c]).collect()
        } else {
            hex.to_owned()
        };
        let value = u32::from_str_radix(&digits, 16).ok()?;
        return match digits.len() {
            6 => Some(rgb(value)),
            8 => {
                let Color::Rgba([r, g, b, _]) = rgb(value >> 8) else {
                    return None;
                };
                #[allow(clippy::cast_precision_loss)]
                let alpha = (value & 0xff) as f32 / 255.0;
                Some(Color::Rgba([r, g, b, alpha]))
            }
            _ => None,
        };
    }
    if let Some(list) = text
        .strip_prefix("rgba(")
        .or_else(|| text.strip_prefix("rgb("))
    {
        let parts: Vec<&str> = list
            .trim_end_matches(')')
            .split([',', '/', ' '])
            .filter(|part| !part.is_empty())
            .collect();
        let part = |at: usize, full: f32| -> Option<f32> {
            let text: &str = parts.get(at)?;
            let value = match text.strip_suffix('%') {
                Some(percent) => percent.parse::<f32>().ok()? / 100.0,
                None => text.parse::<f32>().ok()? / full,
            };
            Some(value.clamp(0.0, 1.0))
        };
        let alpha = if parts.len() > 3 { part(3, 1.0)? } else { 1.0 };
        return Some(Color::Rgba([
            part(0, 255.0)?,
            part(1, 255.0)?,
            part(2, 255.0)?,
            alpha,
        ]));
    }
    let name = text.to_ascii_lowercase();
    NAMED
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, value)| rgb(*value))
}

/// A colour setting that draws nothing.
pub fn is_none(setting: &str) -> bool {
    matches!(setting.trim(), "" | "none" | "transparent")
}

// ── Animation (`animation.ts`) ────────────────────────────────────────────

/// How a part is moved, turned and stretched from where it was drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    pub dx: f64,
    pub dy: f64,
    pub sx: f64,
    pub sy: f64,
    /// Degrees, clockwise.
    pub turn: f64,
    /// The point it scales and turns about, as a fraction of the box.
    pub origin: (f64, f64),
}

/// The motion of a widget, `None` where it sits as designed. `live` leaves
/// out the animation (the Designer draws parts where they are edited).
pub fn motion(widget: &Widget, live: bool) -> Option<Motion> {
    let animated = |key: &str, rest: f64| {
        if live {
            widget.number(key).unwrap_or(rest)
        } else {
            rest
        }
    };
    let still = if widget.kind.is_part() {
        widget.number("rotation").unwrap_or(0.0)
    } else {
        0.0
    };
    let motion = Motion {
        dx: animated("offsetX", 0.0),
        dy: animated("offsetY", 0.0),
        sx: animated("scaleX", 1.0).max(0.0),
        sy: animated("scaleY", 1.0).max(0.0),
        turn: animated("rotateBy", 0.0) + still,
        origin: (
            animated("originX", 0.5).clamp(0.0, 1.0),
            animated("originY", 0.5).clamp(0.0, 1.0),
        ),
    };
    let rest = motion.dx == 0.0
        && motion.dy == 0.0
        && motion.sx == 1.0
        && motion.sy == 1.0
        && motion.turn == 0.0;
    (!rest).then_some(motion)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blink {
    No,
    /// Hidden half of each period.
    Flash,
    /// Alternates with its blink colours.
    Colours,
}

pub fn blink(widget: &Widget) -> Blink {
    let set = |key: &str| widget.flag(key) == Some(true);
    if widget.get("blink") != Some(&Value::Bool(true)) {
        return Blink::No;
    }
    let colours = match widget.kind {
        WidgetKind::Shape => set("blinkFill") || set("blinkStroke"),
        WidgetKind::Text => set("blinkColor"),
        _ => false,
    };
    if colours {
        Blink::Colours
    } else {
        Blink::Flash
    }
}

/// Seconds of one on and off.
pub fn blink_period(widget: &Widget) -> f32 {
    match widget.text("blinkSpeed") {
        Some("slow") => 2.0,
        Some("fast") => 0.5,
        _ => 1.0,
    }
}

// ── The screen's settings (`screen.ts`) ───────────────────────────────────

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ScreenKind {
    /// Fills the page.
    #[default]
    Replace,
    Overlay,
    Popup,
}

/// The settings row (`equipment_type: screen`) of a screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub kind: ScreenKind,
    /// Where an overlay or popup opens, on the stage it opens over.
    pub at: (f64, f64),
    /// The design size.
    pub size: (f64, f64),
    pub modal: bool,
    pub title_bar: bool,
    pub title: String,
    pub close_on_outside: bool,
    pub background: Option<String>,
    /// A 3D plant layout (`view: 3d`), which this console does not draw.
    pub three_d: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            kind: ScreenKind::Replace,
            at: (0.0, 0.0),
            size: (STAGE_W, STAGE_H),
            modal: false,
            title_bar: true,
            title: String::new(),
            close_on_outside: false,
            background: None,
            three_d: false,
        }
    }
}

impl Layout {
    /// The screen's settings, `None` when it has no row for them.
    pub fn settings(&self) -> Option<Settings> {
        let row = self.widgets.iter().find(|w| w.is_screen_settings())?;
        let side = |size: f64, default: f64| {
            let size = if size.is_finite() { size } else { default };
            size.round().clamp(40.0, 7680.0)
        };
        let yes = |key: &str| row.get(key) == Some(&Value::Bool(true));
        Some(Settings {
            kind: match row.text("kind") {
                Some("overlay") => ScreenKind::Overlay,
                Some("popup") => ScreenKind::Popup,
                _ => ScreenKind::Replace,
            },
            at: (row.x.round(), row.y.round()),
            size: (side(row.width, STAGE_W), side(row.height, STAGE_H)),
            modal: yes("modal"),
            title_bar: row.get("titleBar") != Some(&Value::Bool(false)),
            title: row.text("title").unwrap_or_default().to_owned(),
            close_on_outside: yes("closeOnOutside"),
            background: row
                .text("background")
                .filter(|color| !is_none(color))
                .map(str::to_owned),
            three_d: row.text("view") == Some("3d"),
        })
    }

    /// Whether anything is drawn on the screen.
    pub fn is_blank(&self) -> bool {
        self.widgets.iter().all(Widget::is_screen_settings)
    }
}

// ── Actions (`actions.ts`) ────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenAs {
    /// As the screen's own settings say.
    Auto,
    Replace,
    Overlay,
    Popup,
}

/// One thing a click on a part does.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Open {
        screen: String,
        how: OpenAs,
        at: (Option<f64>, Option<f64>),
        /// Close it when it is open already.
        toggle: bool,
    },
    /// Close that popup, or the one the part is in.
    Close { screen: Option<String> },
    /// Writes a tag or runs a script: not offered by this console.
    Operate,
}

const MAX_ACTIONS: usize = 16;

/// What a click on `widget` does, in order; nothing while it is disabled.
pub fn actions(widget: &Widget) -> Vec<Action> {
    let Some(list) = widget.get("actions").and_then(Value::as_array) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|action| {
            let text = |key: &str| {
                let text = action.get(key)?.as_str()?;
                (!text.is_empty()).then(|| text.to_owned())
            };
            let number = |key: &str| action.get(key).and_then(Value::as_f64);
            match action.get("do")?.as_str()? {
                name @ ("open" | "toggle") => Some(Action::Open {
                    screen: text("screen")?,
                    how: match text("as").as_deref() {
                        Some("replace") => OpenAs::Replace,
                        Some("overlay") => OpenAs::Overlay,
                        Some("popup") => OpenAs::Popup,
                        _ => OpenAs::Auto,
                    },
                    at: (number("x"), number("y")),
                    toggle: name == "toggle",
                }),
                "close" => Some(Action::Close {
                    screen: text("screen"),
                }),
                "write" | "input" | "script" => Some(Action::Operate),
                _ => None,
            }
        })
        .take(MAX_ACTIONS)
        .collect()
}

/// Whether the part has click actions, disabled or not.
pub fn has_actions(widget: &Widget) -> bool {
    !actions(widget).is_empty()
}

/// Whether its actions do nothing now (`disabled`).
pub fn disabled(widget: &Widget) -> bool {
    widget.get("disabled") == Some(&Value::Bool(true))
}

#[cfg(test)]
mod tests {
    use serde_json::{Map, json};

    use super::*;

    fn part(kind: WidgetKind, config: &Value) -> Widget {
        Widget {
            id: "p".into(),
            kind,
            name: String::new(),
            tags: Vec::new(),
            signals: Vec::new(),
            x: 10.0,
            y: 20.0,
            width: 100.0,
            height: 50.0,
            config: config.as_object().cloned().unwrap_or_else(Map::new),
        }
    }

    #[test]
    fn the_web_parts_agree() {
        let fixture: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/designer/parts.json")).unwrap();
        let rows = |key: &str| fixture[key].as_array().unwrap().clone();
        let mut wrong = Vec::new();
        for row in rows("format") {
            let got = format_value(row[0].as_str().unwrap(), &row[1]);
            if got != row[2].as_str().unwrap() {
                wrong.push(format!("{row} gave {got:?}"));
            }
        }
        for row in rows("texts") {
            let got = display_text(&part(WidgetKind::Text, &row[0]));
            if got != row[1].as_str().unwrap() {
                wrong.push(format!("{row} gave {got:?}"));
            }
        }
        for row in rows("fills") {
            let percent = row[0].as_f64().unwrap_or(100.0);
            let (x, y, w, h) = fill_clip(percent, row[1].as_str(), 200.0, 80.0);
            let want: Vec<f64> = serde_json::from_value(row[2].clone()).unwrap();
            if [x, y, w, h]
                .iter()
                .zip(&want)
                .any(|(a, b)| (a - b).abs() > 1e-9)
            {
                wrong.push(format!("{row} gave {x} {y} {w} {h}"));
            }
        }
        for row in rows("dashes") {
            let got = dash_array(row[0].as_str(), row[1].as_f64().unwrap());
            let want: Vec<f64> = row[2]
                .as_str()
                .map(|text| text.split(' ').map(|n| n.parse().unwrap()).collect())
                .unwrap_or_default();
            if got != want {
                wrong.push(format!("{row} gave {got:?}"));
            }
        }
        for row in rows("blinks") {
            let widget = part(WidgetKind::parse(row[0].as_str().unwrap()), &row[1]);
            let got = match blink(&widget) {
                Blink::No => "none",
                Blink::Flash => "flash",
                Blink::Colours => "colours",
            };
            if got != row[2].as_str().unwrap()
                || f64::from(blink_period(&widget) * 1000.0) != row[3].as_f64().unwrap()
            {
                wrong.push(format!("{row} gave {got}"));
            }
        }
        assert!(wrong.is_empty(), "{} differ: {wrong:#?}", wrong.len());
    }

    #[test]
    fn colours_read_as_css_writes_them() {
        let rgba = |text: &str| match parse_color(text) {
            Some(Color::Rgba(c)) => c.map(|v| (v * 255.0).round()),
            other => panic!("{text}: {other:?}"),
        };
        assert_eq!(rgba("#dcdfe3"), [220.0, 223.0, 227.0, 255.0]);
        assert_eq!(rgba("#F00"), [255.0, 0.0, 0.0, 255.0]);
        assert_eq!(rgba("#11223380"), [17.0, 34.0, 51.0, 128.0]);
        assert_eq!(rgba("rgba(10, 20, 30, .5)"), [10.0, 20.0, 30.0, 128.0]);
        assert_eq!(rgba("rgb(10 20 30 / 50%)"), [10.0, 20.0, 30.0, 128.0]);
        assert_eq!(rgba("White"), [255.0; 4]);
        assert_eq!(
            parse_color("var(--hmi-stroke, #000)"),
            Some(Color::Var("hmi-stroke".into()))
        );
        for bad in [
            "#12",
            "#ggg",
            "#é12",
            "rgb(1,2)",
            "chartreuse-ish",
            "var(x)",
        ] {
            assert_eq!(parse_color(bad), None, "{bad}");
        }
    }

    #[test]
    fn motion_is_live_but_rotation_is_drawn_always() {
        let moved = json!({"offsetX": 12, "scaleY": 0.4, "originY": 1, "rotation": 30});
        let shape = part(WidgetKind::Shape, &moved);
        let live = motion(&shape, true).unwrap();
        assert_eq!((live.dx, live.sy, live.turn), (12.0, 0.4, 30.0));
        assert_eq!(live.origin, (0.5, 1.0));
        let drawn = motion(&shape, false).unwrap();
        assert_eq!((drawn.dx, drawn.sy, drawn.turn), (0.0, 1.0, 30.0));
        // A symbol turns itself.
        let symbol = part(WidgetKind::Symbol, &json!({"rotation": 90}));
        assert_eq!(motion(&symbol, true), None);
    }

    #[test]
    fn settings_come_from_the_screen_row() {
        let mut layout = Layout {
            widgets: vec![part(WidgetKind::Shape, &json!({}))],
            connections: Vec::new(),
        };
        assert_eq!(layout.settings(), None);
        assert!(!layout.is_blank());
        let mut row = part(
            WidgetKind::Other("screen".into()),
            &json!({"kind": "popup", "title": "FIC-111", "closeOnOutside": true, "background": "#eceef1"}),
        );
        (row.width, row.height) = (560.0, 9000.0);
        layout.widgets = vec![row];
        let settings = layout.settings().unwrap();
        assert_eq!(settings.kind, ScreenKind::Popup);
        assert_eq!(
            (settings.at, settings.size),
            ((10.0, 20.0), (560.0, 7680.0))
        );
        assert!(settings.title_bar && settings.close_on_outside && !settings.modal);
        assert!(!settings.three_d && layout.is_blank());
    }

    #[test]
    fn actions_keep_what_this_console_can_do_apart() {
        let button = part(
            WidgetKind::Shape,
            &json!({"actions": [
                {"do": "open", "screen": "cip", "as": "popup", "x": 40},
                {"do": "toggle", "screen": "nh3"},
                {"do": "close"},
                {"do": "write", "tag": "p/run", "mode": "set"},
                {"do": "open"}, {"do": "dance"}, 7,
            ]}),
        );
        assert_eq!(
            actions(&button),
            [
                Action::Open {
                    screen: "cip".into(),
                    how: OpenAs::Popup,
                    at: (Some(40.0), None),
                    toggle: false,
                },
                Action::Open {
                    screen: "nh3".into(),
                    how: OpenAs::Auto,
                    at: (None, None),
                    toggle: true,
                },
                Action::Close { screen: None },
                Action::Operate,
            ]
        );
        assert!(!has_actions(&part(
            WidgetKind::Shape,
            &json!({"actions": []})
        )));
        assert!(disabled(&part(
            WidgetKind::Text,
            &json!({"disabled": true})
        )));
    }
}
