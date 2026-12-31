//! The mimic's non-symbol widgets (`scada2/widgets/*.tsx`): the process
//! area, gauges, bars, lights, labels, trends, tables, charts, the
//! annunciator, the PID faceplate and the operator controls, each in its
//! current state.
//!
//! Local units are the widget box's CSS pixels; the web's SVG view boxes are
//! fitted like `preserveAspectRatio="xMidYMid meet"` and its flex layouts
//! are laid out here by hand. Controls draw their state only: the page opens
//! a faceplate on a click.

use std::fmt::Write as _;

use gpui::Hsla;
use voltrus_scada_native::mimic::{Level, WidgetKind, fraction, is_on};
use voltrus_scada_native::scale::{self, Band, Out, nice_ticks};

use super::paint::{Align, Canvas, Hmi, Line, Paint, Shape, Text, Xf, fade};
use super::scene::{Item, TagView, motion};

/// Draw `item` (any widget but the library's equipment) in its box.
pub(crate) fn paint(canvas: &mut Canvas<'_>, item: &Item, xf: &Xf, t: f32) {
    match &item.widget.kind {
        WidgetKind::Area => area(canvas, item, xf),
        WidgetKind::Gauge => gauge(canvas, item, xf),
        WidgetKind::Indicator => indicator(canvas, item, xf),
        WidgetKind::Bar => bar(canvas, item, xf),
        WidgetKind::StatusLight => light(canvas, item, xf),
        WidgetKind::OnOff => on_off(canvas, item, xf),
        WidgetKind::Label => label(canvas, item, xf),
        WidgetKind::Trend => trend(canvas, item, xf),
        WidgetKind::BigNumber => big_number(canvas, item, xf),
        WidgetKind::DataTable => data_table(canvas, item, xf),
        WidgetKind::Slider => slider(canvas, item, xf),
        WidgetKind::NumberInput => number_input(canvas, item, xf),
        WidgetKind::Toggle => toggle(canvas, item, xf),
        WidgetKind::Meter => meter(canvas, item, xf),
        WidgetKind::SemicircleGauge => semicircle(canvas, item, xf),
        WidgetKind::Donut => donut(canvas, item, xf),
        WidgetKind::LedDisplay => led(canvas, item, xf),
        WidgetKind::PushButton => push_button(canvas, item, xf),
        WidgetKind::BarChart => bar_chart(canvas, item, xf),
        WidgetKind::PieChart => pie_chart(canvas, item, xf),
        WidgetKind::MultiTrend => multi_trend(canvas, item, xf),
        WidgetKind::Annunciator => annunciator(canvas, item, xf, t),
        WidgetKind::PidFaceplate => pid(canvas, item, xf),
        WidgetKind::ProgressBar => progress_bar(canvas, item, xf),
        _ => {}
    }
}

/// Whether the widget blinks (`hmi-blink`): an annunciator with a critical
/// window. The page schedules blink frames while any does.
pub(crate) fn blinking(item: &Item) -> bool {
    item.widget.kind == WidgetKind::Annunciator
        && item.tags.iter().any(|tag| tag.level == Level::Critical)
}

// ── Shared ────────────────────────────────────────────────────────────────

fn size(item: &Item) -> (f32, f32) {
    (item.widget.width as f32, item.widget.height as f32)
}

/// The bound tag's scale; 0 to 100 without one.
struct Scale<'a> {
    min: f64,
    max: f64,
    decimals: usize,
    unit: &'a str,
    name: &'a str,
    value: Option<f64>,
    level: Level,
    silent: bool,
    bands: Vec<Band>,
}

impl<'a> Scale<'a> {
    fn of(tag: Option<&'a TagView>) -> Self {
        match tag {
            Some(tag) => Self {
                min: tag.min,
                max: tag.max,
                decimals: tag.decimals,
                unit: tag.unit.as_str(),
                name: tag.name.as_str(),
                value: tag.value.filter(|value| value.is_finite()),
                level: tag.level,
                silent: tag.silent,
                bands: tag.limits.bands(tag.min, tag.max),
            },
            None => Self {
                min: 0.0,
                max: 100.0,
                decimals: 1,
                unit: "",
                name: "",
                value: None,
                level: Level::Normal,
                silent: false,
                bands: Vec::new(),
            },
        }
    }

    /// `data?.value ?? min`.
    fn shown(&self) -> f64 {
        self.value.unwrap_or(self.min)
    }

    fn at(&self, value: f64) -> f32 {
        fraction(value, self.min, self.max) as f32
    }

    /// Where the value lies, 0 to 1; 0 without one.
    fn pct(&self) -> f32 {
        self.value.map_or(0.0, |value| self.at(value))
    }

    /// The colour of the tag's alarm state, never a guess from the limits;
    /// `normal` when it has none.
    fn color(&self, hmi: &Hmi, normal: Hsla) -> Hsla {
        match self.level {
            _ if self.silent => hmi.fg_dim,
            Level::Normal => normal,
            level => level_color(hmi, level),
        }
    }

    /// The value with the tag's decimals, a dash without one.
    fn text(&self) -> String {
        self.value
            .map_or_else(|| "—".to_owned(), |v| format!("{v:.*}", self.decimals))
    }
}

/// A round gauge: a quiet track, the value as an arc in its state colour,
/// and outside it a thin line where the tag is out of limits. The figure
/// stands free in the middle, so nothing crosses it.
struct Dial {
    cx: f32,
    cy: f32,
    r: f32,
    width: f32,
    /// Degrees, clockwise on screen from 3 o'clock.
    start: f32,
    sweep: f32,
    ticks: bool,
}

impl Dial {
    fn paint(&self, c: &mut Canvas<'_>, v: &Xf, s: &Scale<'_>, color: Hsla) {
        let hmi = c.hmi;
        let (cx, cy, r, width) = (self.cx, self.cy, self.r, self.width);
        let at = |p: f32| self.start + self.sweep * p;
        let arc = |from: f32, to: f32, r: f32| Shape::arc(cx, cy, r, at(from), at(to));
        let round = Line::scaled(width).round();
        c.stroke(v, &arc(0.0, 1.0, r), hmi.track, round);
        let pct = s.pct();
        if s.value.is_some() {
            if pct > 0.002 {
                c.stroke(v, &arc(0.0, pct, r), color, round);
            }
            let (x, y) = polar(cx, cy, r, -at(pct));
            c.fill(
                v,
                &Shape::circle(x, y, (width / 2.0 - 3.0).max(2.0)),
                hmi.surface,
            );
        }
        for band in &s.bands {
            let rim = r + width / 2.0 + 4.5;
            c.stroke(
                v,
                &arc(band.from as f32, band.to as f32, rim),
                out_color(hmi, band.out),
                Line::scaled(3.0),
            );
        }
        if self.ticks {
            for (place, _) in nice_ticks(s.min, s.max, 5.0) {
                let angle = -at(place as f32);
                segment(
                    c,
                    v,
                    polar(cx, cy, r - width / 2.0 - 4.0, angle),
                    polar(cx, cy, r - width / 2.0 - 8.0, angle),
                    fade(hmi.fg_dim, 0.7),
                    Line::scaled(1.2).round(),
                );
            }
        }
    }
}

fn out_color(hmi: &Hmi, out: Out) -> Hsla {
    match out {
        Out::Warning => hmi.warning,
        Out::Critical => hmi.danger,
    }
}

/// A gauge's figure on the baseline `y`, as large as `size` and the room
/// between the arcs allow, with its unit under it.
fn figure(
    c: &mut Canvas<'_>,
    v: &Xf,
    s: &Scale<'_>,
    (x, y): (f32, f32),
    size: f32,
    room: f32,
    unit: (f32, f32),
) {
    let hmi = c.hmi;
    let text = s.text();
    let size = size.min(room / (text.chars().count().max(1) as f32 * 0.58));
    c.text(v, (x, base(y, size)), &text, Text::new(size, hmi.fg).bold());
    if !s.unit.is_empty() {
        c.text(
            v,
            (x, base(unit.0, unit.1)),
            s.unit,
            Text::new(unit.1, hmi.fg_dim),
        );
    }
}

/// The two ends of a gauge's scale.
fn ends(c: &mut Canvas<'_>, v: &Xf, s: &Scale<'_>, x1: f32, x2: f32, y: f32) {
    let style = Text::new(11.0, c.hmi.fg_dim);
    c.text(v, (x1, base(y, 11.0)), &scale::figure(s.min, None), style);
    c.text(v, (x2, base(y, 11.0)), &scale::figure(s.max, None), style);
}

/// A straight scale in the local box `(x, y, w, h)`, along its longer way:
/// the value as a filled bar, and a thin line beside it where the tag is
/// out of limits.
fn scale_bar(
    c: &mut Canvas<'_>,
    xf: &Xf,
    s: &Scale<'_>,
    (x, y, w, h): (f32, f32, f32, f32),
    (vertical, inverted): (bool, bool),
    color: Hsla,
) {
    let hmi = c.hmi;
    let thick = if vertical { w } else { h };
    // Along the scale: from the left, or from the bottom when upright.
    let along = |from: f32, to: f32, across: f32, size: f32| {
        let (from, to) = if inverted {
            (1.0 - to, 1.0 - from)
        } else {
            (from, to)
        };
        if vertical {
            (x + across, y + h * (1.0 - to), size, h * (to - from))
        } else {
            (x + w * from, y + across, w * (to - from), size)
        }
    };
    let radius = thick / 2.0;
    let track = Shape::round_rect(x, y, w, h, radius);
    c.fill(xf, &track, hmi.track);
    let pct = s.pct();
    if pct > 0.0 {
        let (fx, fy, fw, fh) = along(0.0, pct, 0.0, thick);
        let shape = Shape::round_rect(fx, fy, fw, fh, radius.min(fw / 2.0).min(fh / 2.0));
        c.fill(xf, &shape.within(&track), color);
    }
    for band in &s.bands {
        let place = along(band.from as f32, band.to as f32, thick + 3.0, 3.0);
        c.rect(xf, place, 1.5, out_color(hmi, band.out), None);
    }
}

/// A figure and its unit on one line, centred on `mid`: at `x`, or in the
/// middle when `centred` on it.
fn reading(
    c: &mut Canvas<'_>,
    xf: &Xf,
    s: &Scale<'_>,
    (x, mid): (f32, f32),
    (size, unit_size): (f32, f32),
    align: Align,
) -> f32 {
    let hmi = c.hmi;
    let text = s.text();
    let big = Text::new(size, if s.silent { hmi.fg_dim } else { hmi.fg })
        .bold()
        .align(Align::Start);
    let small = Text::new(unit_size, hmi.fg_dim).align(Align::Start);
    let vw = c.text_width(xf, &text, big);
    let uw = if s.unit.is_empty() {
        0.0
    } else {
        4.0 + c.text_width(xf, s.unit, small)
    };
    let left = match align {
        Align::Start => x,
        Align::Middle => x - (vw + uw) / 2.0,
        Align::End => x - vw - uw,
    };
    c.text(xf, (left, mid), &text, big);
    if uw > 0.0 {
        // On the figure's baseline.
        let at = mid + (size - unit_size) * 0.35;
        c.text(xf, (left + vw + 4.0, at), s.unit, small);
    }
    vw + uw
}

/// `--ok` / `--warn` / `--crit` for a band or a status.
fn level_color(hmi: &Hmi, level: Level) -> Hsla {
    match level {
        Level::Critical => hmi.danger,
        Level::Warning => hmi.warning,
        Level::Normal => hmi.ok,
    }
}

/// The CSS variable a colour setting names (`var(--ok)` → `ok`).
fn var_name(setting: &str) -> Option<&str> {
    setting
        .trim()
        .strip_prefix("var(--")?
        .strip_suffix(')')
        .map(str::trim)
}

/// A colour setting: a known theme variable as its token, anything else
/// (a literal colour) as the default.
fn token(hmi: &Hmi, setting: Option<&str>, default: Hsla) -> Hsla {
    let Some(name) = setting.and_then(var_name) else {
        return default;
    };
    match name {
        "ok" | "success" => hmi.ok,
        "warn" | "warning" => hmi.warning,
        "crit" | "danger" => hmi.danger,
        "cyan" | "accent" => hmi.accent,
        "muted" | "text-muted" => hmi.fg_muted,
        "text-dim" => hmi.fg_dim,
        "fg" | "text" => hmi.fg,
        "border" => hmi.border,
        "bg" => hmi.bg,
        "card" => hmi.surface,
        "hmi-run" => hmi.run,
        "hmi-fault" => hmi.fault,
        "hmi-warn" => hmi.warn,
        "hmi-stale" => hmi.stale,
        "hmi-stroke" => hmi.stroke,
        _ => default,
    }
}

/// `preserveAspectRatio="xMidYMid meet"`: the scale of a `view` box fitted
/// in `area`, and its offset.
fn meet(area: (f32, f32), view: (f32, f32)) -> (f32, f32, f32) {
    if view.0 <= 0.0 || view.1 <= 0.0 {
        return (0.0, 0.0, 0.0);
    }
    let scale = (area.0 / view.0).min(area.1 / view.1).max(0.0);
    (
        scale,
        (area.0 - view.0 * scale) / 2.0,
        (area.1 - view.1 * scale) / 2.0,
    )
}

/// The transform of an SVG view box drawn in a local rectangle.
fn view_box(xf: &Xf, (x, y, w, h): (f32, f32, f32, f32), view: (f32, f32)) -> Xf {
    let (scale, ox, oy) = meet((w, h), view);
    xf.then(&Xf::translate(x + ox, y + oy))
        .then(&Xf::scale(scale, scale))
}

/// The centre of SVG text whose baseline is at `y`.
fn base(y: f32, size: f32) -> f32 {
    y - size * 0.35
}

/// A number as JavaScript prints it (`${min}`).
fn js_num(value: f64) -> String {
    format!("{value}")
}

/// `toFixed(v % 1 === 0 ? 0 : 1)`.
fn auto_fixed(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

/// The first `keep` characters and `..` when longer than `limit`.
fn short(name: &str, limit: usize, keep: usize) -> String {
    if name.chars().count() > limit {
        name.chars().take(keep).collect::<String>() + ".."
    } else {
        name.to_owned()
    }
}

fn segment(c: &mut Canvas<'_>, xf: &Xf, from: (f32, f32), to: (f32, f32), color: Hsla, line: Line) {
    c.stroke(xf, &Shape::polyline(&[from, to], false), color, line);
}

/// Point at `degrees` (counter-clockwise, y up, as the web's gauges).
fn polar(cx: f32, cy: f32, r: f32, degrees: f32) -> (f32, f32) {
    let (sin, cos) = degrees.to_radians().sin_cos();
    (cx + r * cos, cy - r * sin)
}

/// A drop shadow under `shape`: the shape a unit lower, translucent black.
fn shadow(c: &mut Canvas<'_>, xf: &Xf, shape: &Shape, alpha: f32) {
    let black = c.hmi.black;
    c.fill(
        &xf.then(&Xf::translate(0.0, 1.0)),
        shape,
        fade(black, alpha),
    );
}

// ── Area ──────────────────────────────────────────────────────────────────

fn area(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let widget = &item.widget;
    let edge = Some((hmi.border, 1.0));
    c.rect(xf, (0.0, 0.0, w, h), 12.0, hmi.area, edge);
    let title = widget.text("title").unwrap_or("Process Area");
    let subtitle = widget.text("subtitle").unwrap_or("");
    let room = (w - 28.0).max(0.0);
    let title_style = Text::new(16.0, hmi.fg)
        .bold()
        .align(Align::Start)
        .max_width(room);
    let title_w = c.text_width(xf, title, title_style);
    c.text(xf, (14.0, 17.5), title, title_style);
    let left = room - title_w - 8.0;
    if !subtitle.is_empty() && left > 20.0 {
        let style = Text::new(13.0, hmi.fg_dim)
            .align(Align::Start)
            .max_width(left);
        c.text(xf, (14.0 + title_w + 8.0, 18.5), subtitle, style);
    }
}

// ── Gauges ────────────────────────────────────────────────────────────────

fn gauge(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let s = Scale::of(item.primary.as_ref());
    let labels = item.widget.flag("showLabels") != Some(false);
    let named = labels && !s.name.is_empty();
    let dial_h = if named { h - 18.0 } else { h };
    let v = view_box(xf, (0.0, 0.0, w, dial_h), (200.0, 176.0));
    let color = s.color(hmi, token(hmi, item.widget.text("arcColor"), hmi.ok));
    // 270 degrees, from the lower left over the top to the lower right.
    Dial {
        cx: 100.0,
        cy: 96.0,
        r: 80.0,
        width: 13.0,
        start: 135.0,
        sweep: 270.0,
        ticks: labels,
    }
    .paint(c, &v, &s, color);
    figure(c, &v, &s, (100.0, 107.0), 42.0, 118.0, (129.0, 15.0));
    if labels {
        ends(c, &v, &s, 43.0, 157.0, 172.0);
    }
    if named {
        c.text(
            xf,
            (w / 2.0, h - 9.0),
            s.name,
            Text::new(13.0, hmi.fg_muted).semibold().max_width(w),
        );
    }
}

fn semicircle(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let widget = &item.widget;
    let s = Scale::of(item.primary.as_ref());
    let width = widget.number("thickness").unwrap_or(14.0).clamp(4.0, 30.0) as f32;
    let v = view_box(xf, (0.0, 0.0, w, h), (200.0, 118.0));
    let (r, y) = (87.0 - width / 2.0, 94.0);
    Dial {
        cx: 100.0,
        cy: y,
        r,
        width,
        start: 180.0,
        sweep: 180.0,
        ticks: widget.flag("showTicks") != Some(false),
    }
    .paint(c, &v, &s, s.color(hmi, hmi.ok));
    let room = 2.0 * (r - width / 2.0) - 30.0;
    figure(c, &v, &s, (100.0, y - 6.0), 38.0, room, (y + 13.0, 13.0));
    ends(c, &v, &s, 100.0 - r, 100.0 + r, y + width / 2.0 + 13.0);
}

fn donut(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let widget = &item.widget;
    let s = Scale::of(item.primary.as_ref());
    let width = widget.number("thickness").unwrap_or(14.0).clamp(4.0, 30.0) as f32;
    // Only an explicit `true` shows the name.
    let named = widget.get("showName").and_then(|value| value.as_bool()) == Some(true)
        && !s.name.is_empty();
    let ring_h = if named { h - 18.0 } else { h };
    let v = view_box(xf, (0.0, 0.0, w, ring_h), (200.0, 200.0));
    let r = 88.0 - width / 2.0;
    Dial {
        cx: 100.0,
        cy: 100.0,
        r,
        width,
        start: -90.0,
        sweep: 360.0,
        ticks: false,
    }
    .paint(
        c,
        &v,
        &s,
        s.color(hmi, token(hmi, widget.text("fillColor"), hmi.accent)),
    );
    // A tag already in percent does not say it twice.
    let percent =
        widget.flag("showPercentage") != Some(false) && s.value.is_some() && s.unit.trim() != "%";
    let (y, unit) = if percent {
        (106.0, 127.0)
    } else {
        (112.0, 134.0)
    };
    let room = 2.0 * (r - width / 2.0) - 34.0;
    figure(c, &v, &s, (100.0, y), 42.0, room, (unit, 15.0));
    if percent {
        c.text(
            &v,
            (100.0, base(146.0, 13.0)),
            &format!("{:.0}%", s.pct() * 100.0),
            Text::new(13.0, hmi.fg_dim),
        );
    }
    if named {
        c.text(
            xf,
            (w / 2.0, h - 9.0),
            s.name,
            Text::new(13.0, hmi.fg_muted).semibold().max_width(w),
        );
    }
}

fn meter(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let widget = &item.widget;
    let s = Scale::of(item.primary.as_ref());
    let color = s.color(hmi, token(hmi, widget.text("fillColor"), hmi.ok));
    let ticks = widget.flag("showTicks") != Some(false);
    let size = (h * 0.34).clamp(16.0, 40.0);
    let (x, width) = (8.0, (w - 16.0).max(0.0));
    let total = size * 1.1 + 6.0 + 18.0 + if ticks { 6.0 + 12.0 } else { 0.0 };
    let mut y = (h - total) / 2.0;
    reading(
        c,
        xf,
        &s,
        (x, y + size * 0.55),
        (size, (size * 0.42).max(12.0)),
        Align::Start,
    );
    y += size * 1.1 + 6.0;
    scale_bar(c, xf, &s, (x, y, width, 12.0), (false, false), color);
    if ticks {
        let mid = y + 18.0 + 6.0 + 6.0;
        let style = Text::new(12.0, hmi.fg_dim);
        c.text(
            xf,
            (x, mid),
            &scale::figure(s.min, None),
            style.align(Align::Start),
        );
        c.text(
            xf,
            (x + width, mid),
            &scale::figure(s.max, None),
            style.align(Align::End),
        );
    }
}

fn progress_bar(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let widget = &item.widget;
    let s = Scale::of(item.primary.as_ref());
    let color = s.color(hmi, token(hmi, widget.text("fillColor"), hmi.ok));
    let direction = widget.text("direction").unwrap_or("up");
    let vertical = matches!(direction, "up" | "down");
    let inverted = matches!(direction, "down" | "left");
    let ticks = if widget.flag("showTicks") == Some(false) {
        Vec::new()
    } else {
        nice_ticks(s.min, s.max, 4.0)
    };
    let style = Text::new(12.0, hmi.fg_dim);
    let place = |at: f64| if inverted { 1.0 - at as f32 } else { at as f32 };
    if vertical {
        let thick = (w * 0.24).clamp(12.0, 32.0);
        let labels = ticks
            .iter()
            .map(|(_, text)| c.text_width(xf, text, style))
            .fold(0.0, f32::max);
        let beside = if ticks.is_empty() { 0.0 } else { 8.0 + labels };
        let x = (w - thick - 6.0 - beside) / 2.0;
        let (y, bar_h) = (8.0, (h - 8.0 - 8.0 - 23.0 - 4.0).max(10.0));
        scale_bar(c, xf, &s, (x, y, thick, bar_h), (true, inverted), color);
        for (at, text) in &ticks {
            c.text(
                xf,
                (x + thick + 14.0, y + bar_h * (1.0 - place(*at))),
                text,
                style.align(Align::Start),
            );
        }
        reading(c, xf, &s, (w / 2.0, h - 15.5), (20.0, 12.0), Align::Middle);
        return;
    }
    let (x, width) = (14.0, (w - 28.0).max(0.0));
    let total = 23.0 + 5.0 + 20.0 + if ticks.is_empty() { 0.0 } else { 5.0 + 12.0 };
    let y = (h - total) / 2.0;
    reading(c, xf, &s, (w / 2.0, y + 11.5), (20.0, 12.0), Align::Middle);
    let bar_y = y + 28.0;
    scale_bar(c, xf, &s, (x, bar_y, width, 14.0), (false, inverted), color);
    for (at, text) in &ticks {
        c.text(xf, (x + width * place(*at), bar_y + 31.0), text, style);
    }
}

// ── Values ────────────────────────────────────────────────────────────────

fn indicator(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let widget = &item.widget;
    let s = Scale::of(item.primary.as_ref());
    let font = widget.number("fontSize").unwrap_or(28.0) as f32;
    let unit_size = (font * 0.4).max(12.0);
    let show_unit = widget.flag("showUnit") != Some(false) && !s.unit.is_empty();
    let show_status = widget.flag("showStatus") != Some(false) && s.value.is_some();
    let value_h = font * 1.15;
    let unit_h = if show_unit {
        2.0 + unit_size * 1.2
    } else {
        0.0
    };
    let badge_h = if show_status { 4.0 + 20.0 } else { 0.0 };
    let mut y = (h - value_h - unit_h - badge_h) / 2.0;
    c.text(
        xf,
        (w / 2.0, y + value_h / 2.0),
        &s.text(),
        Text::new(font, s.color(hmi, hmi.fg))
            .bold()
            .max_width((w - 16.0).max(0.0)),
    );
    y += value_h;
    if show_unit {
        c.text(
            xf,
            (w / 2.0, y + 2.0 + unit_size * 0.6),
            s.unit,
            Text::new(unit_size, hmi.fg_dim),
        );
        y += unit_h;
    }
    if show_status {
        badge(c, xf, (w / 2.0, y + 14.0), &s);
    }
}

/// The tag's state in words on its tint, centred on `(x, mid)`.
fn badge(c: &mut Canvas<'_>, xf: &Xf, (x, mid): (f32, f32), s: &Scale<'_>) {
    let color = s.color(c.hmi, c.hmi.ok);
    let word = match s.level {
        _ if s.silent => "No data",
        Level::Critical => "Critical",
        Level::Warning => "Warning",
        Level::Normal => "OK",
    };
    let style = Text::new(12.0, color).semibold();
    let width = c.text_width(xf, word, style) + 20.0;
    c.rect(
        xf,
        (x - width / 2.0, mid - 10.0, width, 20.0),
        10.0,
        fade(color, 0.14),
        None,
    );
    c.text(xf, (x, mid), word, style);
}

fn bar(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let s = Scale::of(item.primary.as_ref());
    let color = s.color(hmi, token(hmi, item.widget.text("fillColor"), hmi.ok));
    let thick = (h * 0.22).clamp(6.0, 14.0);
    let valued = item.widget.flag("showValue") != Some(false);
    let (x, width) = (8.0, (w - 16.0).max(0.0));
    // Beside the bar when the widget is a strip, above it when there is
    // room.
    if h < 44.0 {
        let taken = if valued {
            reading(c, xf, &s, (x + width, h / 2.0), (14.0, 12.0), Align::End) + 10.0
        } else {
            0.0
        };
        let y = (h - thick - 6.0) / 2.0;
        let bar_w = (width - taken).max(0.0);
        scale_bar(c, xf, &s, (x, y, bar_w, thick), (false, false), color);
        return;
    }
    let size = (h * 0.38).min(26.0);
    let head = if valued { size * 1.1 + 6.0 } else { 0.0 };
    let y = (h - head - thick - 6.0) / 2.0;
    if valued {
        reading(c, xf, &s, (x, y + size * 0.55), (size, 12.0), Align::Start);
    }
    scale_bar(
        c,
        xf,
        &s,
        (x, y + head, width, thick),
        (false, false),
        color,
    );
}

fn light(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let tag = item.primary.as_ref();
    let s = Scale::of(tag);
    let threshold = item.widget.number("onThreshold").unwrap_or(0.5);
    let lit = lit(&s, tag.is_some_and(|tag| tag.digital), threshold);
    let color = s.color(hmi, if lit { hmi.ok } else { hmi.fg_dim });
    let d = w.min(h) * 0.6;
    let (cx, cy, r) = (w / 2.0, h / 2.0, d / 2.0);
    let rim = (d * 0.1).max(2.0);
    // Lit is filled with a soft rim, unlit is hollow: told apart without
    // colour.
    if lit {
        c.fill(xf, &Shape::circle(cx, cy, r), fade(color, 0.35));
        c.fill(xf, &Shape::circle(cx, cy, r - rim), color);
    } else {
        c.stroke(
            xf,
            &Shape::circle(cx, cy, r - rim / 2.0),
            color,
            Line::scaled(rim),
        );
    }
}

/// Whether a status light is lit: in alarm, or for an on/off tag while it
/// is on, or for any other while it reads normally.
fn lit(s: &Scale<'_>, digital: bool, threshold: f64) -> bool {
    match s.value {
        None => false,
        Some(_) if s.silent || s.level != Level::Normal || !digital => true,
        Some(value) => value > threshold,
    }
}

/// A state, not a control: a lamp and its word, so nobody tries to flip it.
fn on_off(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let widget = &item.widget;
    let value = item.primary.as_ref().and_then(|tag| tag.value);
    let on = is_on(value, widget.number("onThreshold").unwrap_or(0.5));
    let text = match value {
        Some(_) if on => widget.text("onLabel").unwrap_or("ON"),
        Some(_) => widget.text("offLabel").unwrap_or("Off"),
        None => "—",
    };
    let style = Text::new(14.0, if on { hmi.ok } else { hmi.fg_muted })
        .semibold()
        .align(Align::Start)
        .max_width((w - 46.0).max(0.0));
    let text_w = c.text_width(xf, text, style).min((w - 46.0).max(0.0));
    let width = 14.0 + 10.0 + 8.0 + text_w + 14.0;
    let (x, mid) = ((w - width) / 2.0, h / 2.0);
    let fill = if on { fade(hmi.ok, 0.14) } else { hmi.track };
    c.rect(xf, (x, mid - 15.0, width, 30.0), 15.0, fill, None);
    if on {
        c.fill(xf, &Shape::circle(x + 19.0, mid, 5.0), hmi.ok);
    } else {
        c.stroke(
            xf,
            &Shape::circle(x + 19.0, mid, 4.0),
            hmi.fg_dim,
            Line::scaled(2.0),
        );
    }
    c.text(xf, (x + 32.0, mid), text, style);
}

fn label(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let widget = &item.widget;
    let text = widget
        .text("text")
        .filter(|text| !text.is_empty())
        .or_else(|| item.primary.as_ref().map(|tag| tag.name.as_str()))
        .filter(|text| !text.is_empty())
        .unwrap_or("Label");
    let font = widget.number("fontSize").unwrap_or(14.0) as f32;
    let color = if widget.flag("muted") == Some(true) {
        hmi.fg_muted
    } else {
        hmi.fg
    };
    let mut style = Text::new(font, color).max_width((w - 16.0).max(0.0));
    if widget.flag("bold") == Some(true) {
        style = style.bold();
    }
    let (x, align) = match widget.text("align") {
        Some("left") => (8.0, Align::Start),
        Some("right") => (w - 8.0, Align::End),
        _ => (w / 2.0, Align::Middle),
    };
    c.text(xf, (x, h / 2.0), text, style.align(align));
}

fn big_number(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let widget = &item.widget;
    let mut s = Scale::of(item.primary.as_ref());
    if let Some(decimals) = widget.number("decimals") {
        s.decimals = decimals.clamp(0.0, 20.0) as usize;
    }
    if widget.flag("showUnit") == Some(false) {
        s.unit = "";
    }
    let font = widget.number("fontSize").unwrap_or(48.0) as f32;
    let named = widget.flag("showName") != Some(false) && !s.name.is_empty();
    let status = s.level != Level::Normal && !s.silent;
    let name_h = if named { 17.0 + 2.0 } else { 0.0 };
    let status_h = if status { 4.0 + 20.0 } else { 0.0 };
    let mut y = (h - name_h - font - status_h) / 2.0;
    if named {
        c.text(
            xf,
            (w / 2.0, y + 8.5),
            s.name,
            Text::new(13.0, hmi.fg_muted)
                .semibold()
                .max_width((w - 16.0).max(0.0)),
        );
        y += name_h;
    }
    reading(
        c,
        xf,
        &s,
        (w / 2.0, y + font / 2.0),
        (font, (font * 0.35).max(12.0)),
        Align::Middle,
    );
    if status {
        badge(c, xf, (w / 2.0, y + font + 14.0), &s);
    }
}

fn led(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let widget = &item.widget;
    let s = Scale::of(item.primary.as_ref());
    let color = token(hmi, widget.text("color"), hmi.accent);
    c.rect(xf, (0.0, 0.0, w, h), 10.0, hmi.bg, None);
    let named = widget.flag("showName") != Some(false) && !s.name.is_empty();
    let text = s.value.map_or_else(|| "--".to_owned(), |_| s.text());
    let (places, digits_w) = led_layout(&text);
    let unit_w = if s.unit.is_empty() {
        0.0
    } else {
        s.unit.chars().count() as f32 * 8.0 + 6.0
    };
    let view = (digits_w + unit_w, LED_H + 6.0);
    let room = h - 12.0 - if named { 18.0 } else { 0.0 };
    let v = view_box(xf, (10.0, 6.0, w - 20.0, room), view).then(&Xf::translate(4.0, 3.0));
    let line = Line::scaled(3.0).round();
    for (ch, ox) in text.chars().zip(places) {
        if ch == '.' {
            c.fill(&v, &Shape::circle(ox + 2.0, LED_H - 1.0, 2.4), color);
            continue;
        }
        for ((from, to), on) in led_lines(ox).into_iter().zip(segments(ch)) {
            let paint = if on { color } else { fade(hmi.track, 0.55) };
            segment(c, &v, from, to, paint, line);
        }
    }
    if !s.unit.is_empty() {
        c.text(
            &v,
            (digits_w, base(LED_H, 12.0)),
            s.unit,
            Text::new(12.0, hmi.fg_dim).align(Align::Start),
        );
    }
    if named {
        c.text(
            xf,
            (w / 2.0, h - 13.0),
            s.name,
            Text::new(12.5, hmi.fg_muted).max_width((w - 20.0).max(0.0)),
        );
    }
}

const LED_W: f32 = 22.0;
const LED_H: f32 = 38.0;

/// The seven lines of a digit whose left edge is `ox`: top, upper left,
/// upper right, middle, lower left, lower right, bottom.
fn led_lines(ox: f32) -> [((f32, f32), (f32, f32)); 7] {
    let (left, right, mid) = (ox - 1.0, ox + LED_W + 1.0, LED_H / 2.0);
    let across = |y: f32| ((ox + 3.0, y), (ox + LED_W - 3.0, y));
    let upper = |x: f32| ((x, 3.0), (x, mid - 1.0));
    let lower = |x: f32| ((x, mid + 1.0), (x, LED_H - 3.0));
    [
        across(1.0),
        upper(left),
        upper(right),
        across(mid),
        lower(left),
        lower(right),
        across(LED_H - 1.0),
    ]
}

/// The left edge of every character and the width of them all; a decimal
/// point is narrow.
fn led_layout(text: &str) -> (Vec<f32>, f32) {
    let mut x = 0.0;
    let places = text
        .chars()
        .map(|ch| {
            let here = x;
            x += if ch == '.' { 9.0 } else { LED_W + 9.0 };
            here
        })
        .collect();
    (places, x)
}

/// The lines lit for a character, in the order of [`led_lines`]; anything
/// but a digit or a minus is blank.
fn segments(ch: char) -> [bool; 7] {
    let lit = match ch {
        '0' => 0b111_0111,
        '1' => 0b001_0010,
        '2' => 0b101_1101,
        '3' => 0b101_1011,
        '4' => 0b011_1010,
        '5' => 0b110_1011,
        '6' => 0b110_1111,
        '7' => 0b101_0010,
        '8' => 0b111_1111,
        '9' => 0b111_1011,
        '-' => 0b000_1000,
        _ => 0u8,
    };
    std::array::from_fn(|at| lit >> (6 - at) & 1 == 1)
}

// ── Controls ──────────────────────────────────────────────────────────────

fn slider(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let widget = &item.widget;
    let s = Scale::of(item.primary.as_ref());
    let color = token(hmi, widget.text("sliderColor"), hmi.accent);
    let total = 15.6 + 2.0 + 22.0 + 2.0 + 10.8;
    let top = (h - total) / 2.0;
    let (left, width) = (10.0, (w - 20.0).max(0.0));
    let head = top + 7.8;
    c.text(
        xf,
        (left, head),
        s.name,
        Text::new(12.5, hmi.fg_muted)
            .align(Align::Start)
            .max_width(width * 0.6),
    );
    if widget.flag("showValue") != Some(false) {
        let mut text = format!("{:.*}", s.decimals, s.shown());
        if !s.unit.is_empty() {
            text = format!("{text} {}", s.unit);
        }
        c.text(
            xf,
            (left + width, head),
            &text,
            Text::new(13.0, hmi.fg).bold().align(Align::End),
        );
    }
    let mid = top + 15.6 + 2.0 + 11.0;
    let pct = s.pct();
    c.rect(xf, (left, mid - 3.0, width, 6.0), 3.0, hmi.border, None);
    if pct > 0.0 {
        c.rect(xf, (left, mid - 3.0, width * pct, 6.0), 3.0, color, None);
    }
    let knob = Shape::circle(left + width * pct, mid, 8.0);
    shadow(c, xf, &knob, 0.25);
    c.fill(xf, &knob, color);
    let foot = top + 15.6 + 2.0 + 22.0 + 2.0 + 5.4;
    let small = Text::new(12.0, hmi.fg_muted);
    c.text(xf, (left, foot), &js_num(s.min), small.align(Align::Start));
    c.text(
        xf,
        (left + width, foot),
        &js_num(s.max),
        small.align(Align::End),
    );
}

fn number_input(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let widget = &item.widget;
    let s = Scale::of(item.primary.as_ref());
    let buttons = widget.flag("showButtons") != Some(false);
    let name_h = if s.name.is_empty() { 0.0 } else { 12.0 };
    let value_h = 22.0 * 1.2 + 1.0;
    let buttons_h = if buttons { 4.0 + 24.0 } else { 0.0 };
    let mut y = (h - (name_h + 4.0 + value_h + buttons_h)) / 2.0;
    if name_h > 0.0 {
        c.text(
            xf,
            (w / 2.0, y + 6.0),
            s.name,
            Text::new(12.5, hmi.fg_muted).max_width((w - 12.0).max(0.0)),
        );
        y += name_h + 4.0;
    }
    let value_style = Text::new(
        22.0,
        if s.value.is_some() {
            hmi.fg
        } else {
            hmi.fg_muted
        },
    )
    .bold()
    .align(Align::Start);
    let unit_style = Text::new(12.0, hmi.fg_muted).align(Align::Start);
    let text = s.text();
    let vw = c.text_width(xf, &text, value_style);
    let uw = if s.unit.is_empty() {
        0.0
    } else {
        3.0 + c.text_width(xf, s.unit, unit_style)
    };
    let inner = (vw + uw).max(60.0);
    let x = (w - inner) / 2.0 + (inner - vw - uw) / 2.0;
    let mid = y + 13.2;
    c.text(xf, (x, mid), &text, value_style);
    if uw > 0.0 {
        let baseline = mid + 22.0 * 0.32;
        c.text(
            xf,
            (x + vw + 3.0, baseline - 12.0 * 0.32),
            s.unit,
            unit_style,
        );
    }
    let under = y + 26.4;
    let line_w = inner + 8.0;
    segment(
        c,
        xf,
        ((w - line_w) / 2.0, under + 0.5),
        ((w + line_w) / 2.0, under + 0.5),
        hmi.border,
        Line::scaled(1.0).dashed(3.0, 3.0, 0.0),
    );
    if buttons {
        let by = y + value_h + 4.0;
        for (bx, sign) in [(w / 2.0 - 30.0, "−"), (w / 2.0 + 2.0, "+")] {
            c.rect(
                xf,
                (bx, by, 28.0, 24.0),
                4.0,
                hmi.surface,
                Some((hmi.border, 1.0)),
            );
            c.text(
                xf,
                (bx + 14.0, by + 12.0),
                sign,
                Text::new(14.0, hmi.fg).bold(),
            );
        }
    }
}

fn toggle(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let widget = &item.widget;
    let tag = item.primary.as_ref();
    let name = tag.map_or("", |tag| tag.name.as_str());
    let value = tag.and_then(|tag| tag.value);
    let on = is_on(value, widget.number("onThreshold").unwrap_or(0.5));
    let name_h = if name.is_empty() { 0.0 } else { 12.0 + 6.0 };
    let mut y = (h - (name_h + 30.0 + 6.0 + 14.4)) / 2.0;
    if !name.is_empty() {
        c.text(
            xf,
            (w / 2.0, y + 6.0),
            name,
            Text::new(12.5, hmi.fg_muted).max_width(w),
        );
        y += name_h;
    }
    let left = (w - 56.0) / 2.0;
    c.rect(
        xf,
        (left, y, 56.0, 30.0),
        15.0,
        if on { hmi.ok } else { hmi.border },
        None,
    );
    let knob_x = left + if on { 29.0 } else { 3.0 };
    let knob = Shape::circle(knob_x + 12.0, y + 15.0, 12.0);
    shadow(c, xf, &knob, 0.3);
    c.fill(xf, &knob, hmi.white);
    let text = match value {
        Some(_) if on => widget.text("onLabel").unwrap_or("ON").to_owned(),
        Some(_) => widget.text("offLabel").unwrap_or("Off").to_owned(),
        None => "—".to_owned(),
    };
    c.text(
        xf,
        (w / 2.0, y + 36.0 + 7.2),
        &text,
        Text::new(12.0, if on { hmi.ok } else { hmi.fg_muted }).bold(),
    );
}

fn push_button(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let widget = &item.widget;
    let tag = item.primary.as_ref();
    let name = tag.map_or("", |tag| tag.name.as_str());
    let on_value = widget.number("onValue").unwrap_or(1.0);
    #[allow(clippy::float_cmp)]
    let active = tag.and_then(|tag| tag.value).is_some_and(|v| v == on_value);
    let accent = token(hmi, widget.text("buttonColor"), hmi.ok);
    let color = if active { accent } else { hmi.fg };
    let named = widget.flag("showLabel") != Some(false) && !name.is_empty();
    let d = w * 0.6;
    let top = (h - d - if named { 6.0 + 10.8 } else { 0.0 }) / 2.0;
    let (cx, cy, r) = (w / 2.0, top + d / 2.0, d / 2.0);
    let body = Shape::circle(cx, cy, r);
    if active {
        c.fill(xf, &Shape::circle(cx, cy, r + 6.0), fade(color, 0.08));
        c.fill(xf, &Shape::circle(cx, cy, r + 3.0), fade(color, 0.12));
    }
    let lower = xf.then(&Xf::translate(0.0, 2.0));
    c.fill(&lower, &body, fade(hmi.black, 0.1));
    c.fill(xf, &body, hmi.surface);
    if active {
        c.fill(xf, &body, fade(color, 0.13));
    }
    c.stroke(
        xf,
        &Shape::circle(cx, cy, (r - 1.5).max(0.0)),
        if active { color } else { hmi.border },
        Line::scaled(3.0),
    );
    let text = if active {
        widget.text("onLabel").unwrap_or("Start")
    } else {
        widget.text("offLabel").unwrap_or("Stop")
    };
    c.text(
        xf,
        (cx, cy),
        text,
        Text::new(11.0, color).bold().max_width((d - 6.0).max(0.0)),
    );
    if named {
        c.text(
            xf,
            (w / 2.0, top + d + 6.0 + 5.4),
            name,
            Text::new(12.0, hmi.fg_muted).max_width(w),
        );
    }
}

// ── Tables ────────────────────────────────────────────────────────────────

fn data_table(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let widget = &item.widget;
    c.rect(xf, (0.0, 0.0, w, h), 6.0, hmi.surface, None);
    if item.tags.is_empty() {
        c.text(
            xf,
            (w / 2.0, h / 2.0),
            "Drop tags to add rows",
            Text::new(12.0, hmi.fg_muted),
        );
        return;
    }
    let status = widget.flag("showStatus") != Some(false);
    let compact = widget.flag("compact") == Some(true);
    let font = if compact { 12.0 } else { 13.5 };
    let (px, py) = if compact { (6.0, 3.0) } else { (8.0, 5.0) };
    let status_w = if status { 16.0 + 2.0 * px } else { 0.0 };
    let value_style = Text::new(font, hmi.fg).align(Align::End);
    let unit_style = Text::new(font - 1.0, hmi.fg_muted).align(Align::End);
    let mut value_w: f32 = c.text_width(xf, "Value", unit_style);
    let cells: Vec<(String, f32)> = item
        .tags
        .iter()
        .map(|tag| {
            let text = tag.fixed(tag.decimals);
            let unit_w = if tag.unit.is_empty() {
                0.0
            } else {
                3.0 + c.text_width(xf, tag.unit.as_str(), unit_style)
            };
            value_w = value_w.max(c.text_width(xf, &text, value_style) + unit_w);
            (text, unit_w)
        })
        .collect();
    let name_x = status_w + px;
    let name_max = (w - status_w - 4.0 * px - value_w).max(0.0);
    let head_h = (font - 1.0) * 1.25 + 2.0 * py;
    let head = Text::new(font - 1.0, hmi.fg_muted).semibold();
    c.text(xf, (name_x, head_h / 2.0), "Tag", head.align(Align::Start));
    c.text(xf, (w - px, head_h / 2.0), "Value", head.align(Align::End));
    c.rect(xf, (0.0, head_h, w, 1.0), 0.0, hmi.border, None);
    let row_h = font * 1.25 + 2.0 * py;
    let mut y = head_h + 1.0;
    for (tag, (text, unit_w)) in item.tags.iter().zip(&cells) {
        if y > h {
            break;
        }
        let mid = y + row_h / 2.0;
        if status {
            c.fill(
                xf,
                &Shape::circle(px + 3.0, mid, 3.0),
                level_color(hmi, tag.level),
            );
        }
        c.text(
            xf,
            (name_x, mid),
            tag.name.as_str(),
            Text::new(font, hmi.fg)
                .align(Align::Start)
                .max_width(name_max),
        );
        let color = match tag.level {
            Level::Critical => hmi.danger,
            Level::Warning => hmi.warning,
            Level::Normal => hmi.fg,
        };
        if *unit_w > 0.0 {
            c.text(xf, (w - px, mid), tag.unit.as_str(), unit_style);
        }
        c.text(
            xf,
            (w - px - unit_w, mid),
            text,
            Text {
                color,
                ..value_style
            },
        );
        y += row_h;
        c.rect(xf, (0.0, y, w, 1.0), 0.0, hmi.border, None);
        y += 1.0;
    }
}

/// Columns of a `repeat(auto-fill, minmax(min, 1fr))` grid `width` wide
/// with `gap`, and their width.
fn grid_columns(width: f32, min: f32, gap: f32) -> (usize, f32) {
    let fit = ((width + gap) / (min + gap)).floor();
    if fit < 2.0 {
        return (1, width.max(min));
    }
    let columns = fit as usize;
    (columns, (width - gap * (fit - 1.0)) / fit)
}

fn annunciator(c: &mut Canvas<'_>, item: &Item, xf: &Xf, t: f32) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    if item.tags.is_empty() {
        c.text(
            xf,
            (w / 2.0, h / 2.0),
            "Drop tags here",
            Text::new(11.0, hmi.fg_muted),
        );
        return;
    }
    let gap = 4.0;
    let (columns, col_w) = grid_columns(w, 150.0, gap);
    let (name_h, row_h): (f32, f32) = (13.2, 14.0);
    let cell_h = (2.0 + 10.0 + name_h + 2.0 + row_h).max(40.0);
    for (index, tag) in item.tags.iter().enumerate() {
        let (col, row) = (index % columns, index / columns);
        let x = col as f32 * (col_w + gap);
        let y = row as f32 * (cell_h + gap);
        if y > h {
            break;
        }
        let draw = |c: &mut Canvas<'_>| {
            let color = match tag.level {
                Level::Critical => hmi.fault,
                Level::Warning => hmi.warn,
                Level::Normal => hmi.border,
            };
            let alarm = tag.level != Level::Normal;
            let fill = if alarm { fade(color, 0.2) } else { hmi.surface };
            c.rect(xf, (x, y, col_w, cell_h), 8.0, fill, Some((color, 1.0)));
            let inner = col_w - 18.0;
            let top = y + (cell_h - name_h - 2.0 - row_h) / 2.0;
            c.text(
                xf,
                (x + 9.0, top + name_h / 2.0),
                tag.name.as_str(),
                Text::new(11.0, if alarm { hmi.fg } else { hmi.fg_dim })
                    .semibold()
                    .align(Align::Start)
                    .max_width(inner.max(0.0)),
            );
            let mid = top + name_h + 2.0 + row_h / 2.0;
            let text = tag.value.map_or_else(
                || "—".to_owned(),
                |v| format!("{v:.*} {}", tag.decimals, tag.unit),
            );
            c.text(
                xf,
                (x + 9.0, mid),
                &text,
                Text::new(11.0, if alarm { hmi.fg } else { hmi.fg_muted })
                    .align(Align::Start)
                    .max_width(inner.max(0.0)),
            );
            if alarm {
                let word = if tag.level == Level::Critical {
                    "Critical"
                } else {
                    "Warning"
                };
                c.text(
                    xf,
                    (x + col_w - 9.0, mid),
                    word,
                    Text::new(11.5, color).bold().align(Align::End),
                );
            }
        };
        if tag.level == Level::Critical {
            c.faded(motion::blink(t), draw);
        } else {
            draw(c);
        }
    }
}

fn pid(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let widget = &item.widget;
    let s = Scale::of(item.primary.as_ref());
    let bars = widget.flag("showBars") != Some(false);
    let output_shown = widget.flag("showOutput") != Some(false);
    let value = s.shown();
    let pct = s.pct();
    let setpoint = widget.number("setpoint").unwrap_or((s.min + s.max) / 2.0);
    let sp_pct = s.at(setpoint);
    let out_pct = s.at(widget.number("output").unwrap_or(value));
    let value_color = s.color(hmi, hmi.fg);
    let mode = widget.text("mode").unwrap_or("AUTO");
    let (x0, width) = (6.0, (w - 12.0).max(0.0));
    // Heights: the title, the rows and bars, the gains, the mode pills.
    let header_h = 9.0 * 1.2 + 3.0 + 1.0;
    let mut body: Vec<f32> = vec![16.8];
    if bars {
        body.push(8.0);
    }
    body.push(12.0);
    if bars {
        body.push(8.0);
    }
    if output_shown {
        body.push(12.0);
        if bars {
            body.push(8.0);
        }
    }
    body.push(2.0 + 8.4);
    let body_h: f32 = body.iter().sum::<f32>() + 3.0 * (body.len() as f32 - 1.0);
    let pills_h = 2.0 + 10.4;
    let total = header_h + 4.0 + body_h + 4.0 + pills_h;
    let mut y = (h - total) / 2.0;
    let muted = |size: f32| Text::new(size, hmi.fg_muted);
    c.text(xf, (w / 2.0, y + 5.4), "PID", muted(9.0).bold());
    c.rect(
        xf,
        (x0, y + header_h - 1.0, width, 1.0),
        0.0,
        hmi.border,
        None,
    );
    y += header_h + 4.0;
    let pv = s.text();
    row3(
        c,
        xf,
        (x0, width, y + 8.4),
        "PV",
        &pv,
        Text::new(14.0, value_color).bold(),
        s.unit,
    );
    y += 16.8 + 3.0;
    if bars {
        c.rect(xf, (x0, y, width, 8.0), 4.0, hmi.border, None);
        if pct > 0.0 {
            c.rect(xf, (x0, y, width * pct, 8.0), 4.0, value_color, None);
        }
        c.rect(
            xf,
            (x0 + width * sp_pct, y - 2.0, 2.0, 12.0),
            0.0,
            fade(hmi.fg, 0.7),
            None,
        );
        y += 8.0 + 3.0;
    }
    let sp = format!("{setpoint:.*}", s.decimals);
    row3(
        c,
        xf,
        (x0, width, y + 6.0),
        "SP",
        &sp,
        Text::new(10.0, hmi.fg).semibold(),
        s.unit,
    );
    y += 12.0 + 3.0;
    if bars {
        c.rect(xf, (x0, y, width, 8.0), 4.0, hmi.border, None);
        if sp_pct > 0.0 {
            c.rect(
                xf,
                (x0, y, width * sp_pct, 8.0),
                4.0,
                fade(hmi.fg, 0.4),
                None,
            );
        }
        y += 8.0 + 3.0;
    }
    if output_shown {
        c.text(xf, (x0, y + 6.0), "Out", muted(8.0).align(Align::Start));
        c.text(
            xf,
            (x0 + width, y + 6.0),
            &format!("{:.1}%", out_pct * 100.0),
            Text::new(10.0, hmi.accent).semibold().align(Align::End),
        );
        y += 12.0 + 3.0;
        if bars {
            c.rect(xf, (x0, y, width, 8.0), 4.0, hmi.border, None);
            if out_pct > 0.0 {
                c.rect(
                    xf,
                    (x0, y, width * out_pct, 8.0),
                    4.0,
                    fade(hmi.accent, 0.6),
                    None,
                );
            }
            y += 8.0 + 3.0;
        }
    }
    let gain = |key: &str, default: &str| {
        widget.get(key).map_or_else(
            || default.to_owned(),
            |value| match value.as_f64() {
                Some(number) => js_num(number),
                None => value.as_str().unwrap_or(default).to_owned(),
            },
        )
    };
    let gains = format!(
        "P: {} I: {} D: {}",
        gain("pGain", "1.0"),
        gain("iGain", "0.1"),
        gain("dGain", "0.0")
    );
    let foot = y + 2.0 + 4.2;
    c.text(
        xf,
        (x0, foot),
        &format!("Mode: {mode}"),
        muted(7.0).align(Align::Start),
    );
    c.text(xf, (x0 + width, foot), &gains, muted(7.0).align(Align::End));
    y += 2.0 + 8.4 + 4.0 + 2.0;
    let pills = [
        ("AUTO", mode == "AUTO", hmi.ok),
        ("MAN", mode == "MAN", hmi.warning),
        ("CAS", mode == "CAS", hmi.accent),
    ];
    let style = Text::new(7.0, hmi.fg_muted).semibold();
    let widths: Vec<f32> = pills
        .iter()
        .map(|(text, _, _)| c.text_width(xf, text, style) + 12.0)
        .collect();
    let mut x = (w - widths.iter().sum::<f32>() - 12.0) / 2.0;
    for ((text, on, color), pill_w) in pills.iter().zip(widths) {
        let (fill, ink) = if *on {
            (*color, hmi.bg)
        } else {
            (hmi.border, hmi.fg_muted)
        };
        c.rect(xf, (x, y, pill_w, 10.4), 3.0, fill, None);
        c.text(
            xf,
            (x + pill_w / 2.0, y + 5.2),
            text,
            Text {
                color: ink,
                ..style
            },
        );
        x += pill_w + 6.0;
    }
}

/// A faceplate row: a label left, a value in the middle of the free space,
/// a unit right (`justify-content: space-between`).
fn row3(
    c: &mut Canvas<'_>,
    xf: &Xf,
    (x0, width, mid): (f32, f32, f32),
    label: &str,
    value: &str,
    value_style: Text,
    unit: &str,
) {
    let small = Text::new(8.0, c.hmi.fg_muted);
    let lw = c.text_width(xf, label, small);
    let vw = c.text_width(xf, value, value_style);
    let uw = if unit.is_empty() {
        0.0
    } else {
        c.text_width(xf, unit, small)
    };
    let free = ((width - lw - vw - uw) / 2.0).max(0.0);
    c.text(xf, (x0, mid), label, small.align(Align::Start));
    c.text(
        xf,
        (x0 + lw + free, mid),
        value,
        value_style.align(Align::Start),
    );
    if !unit.is_empty() {
        c.text(xf, (x0 + width, mid), unit, small.align(Align::End));
    }
}

// ── Charts ────────────────────────────────────────────────────────────────

/// Line and slice colours of charts with several tags, none of them an
/// alarm colour (`--series-1`..).
fn palette(hmi: &Hmi) -> [Hsla; 8] {
    hmi.chart
}

fn bar_chart(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    if item.tags.is_empty() {
        c.text(
            xf,
            (w / 2.0, h / 2.0),
            "Drop tags here",
            Text::new(11.0, hmi.fg_muted),
        );
        return;
    }
    let v = view_box(xf, (0.0, 0.0, w, h), (200.0, 120.0));
    let mut low = item
        .tags
        .iter()
        .map(|tag| tag.min)
        .fold(f64::INFINITY, f64::min);
    let high = item
        .tags
        .iter()
        .map(|tag| tag.max)
        .fold(f64::NEG_INFINITY, f64::max);
    if low > 0.0 {
        low = 0.0;
    }
    let span = if high - low == 0.0 { 1.0 } else { high - low };
    let (left, top) = (28.0, 10.0);
    let (chart_w, chart_h) = (200.0 - 28.0 - 8.0, 120.0 - 10.0 - 22.0);
    let n = item.tags.len() as f32;
    let gap = (chart_w / n * 0.15).clamp(2.0, 6.0);
    let bar_w = ((chart_w - gap * (n + 1.0)) / n).max(8.0);
    let grid = Line::scaled(0.4).dashed(2.0, 2.0, 0.0);
    let axis = Text::new(8.0, hmi.fg_dim).align(Align::End);
    for (place, text) in nice_ticks(low, low + span, 4.0) {
        let y = top + chart_h * (1.0 - place as f32);
        segment(
            c,
            &v,
            (left, y),
            (left + chart_w, y),
            fade(hmi.border, 0.6),
            grid,
        );
        c.text(&v, (left - 4.0, base(y + 3.0, 8.0)), &text, axis);
    }
    let show_values = item.widget.flag("showValues") != Some(false);
    for (index, tag) in item.tags.iter().enumerate() {
        let value = tag.value.unwrap_or(0.0);
        let pct = fraction(value, low, low + span) as f32;
        let bar_h = chart_h * pct;
        let x = left + gap + index as f32 * (bar_w + gap);
        let y = top + chart_h - bar_h;
        let color = if tag.value.is_some() {
            level_color(hmi, tag.level)
        } else {
            hmi.accent
        };
        c.fill(
            &v,
            &Shape::round_rect(x, top, bar_w, chart_h, 2.0),
            fade(hmi.border, 0.08),
        );
        if bar_h > 0.0 {
            c.fill(
                &v,
                &Shape::round_rect(x, y, bar_w, bar_h, 2.0),
                fade(color, 0.85),
            );
            c.fill(
                &v,
                &Shape::round_rect(x + 1.0, y, bar_w - 2.0, bar_h.min(3.0), 1.0),
                fade(hmi.white, 0.15),
            );
            if show_values {
                c.text(
                    &v,
                    (x + bar_w / 2.0, base(y - 3.0, 8.0)),
                    &format!("{value:.1}"),
                    Text::new(8.5, hmi.fg).semibold(),
                );
            }
        }
        c.text(
            &v,
            (x + bar_w / 2.0, base(top + chart_h + 11.0, 7.5)),
            tag.name.as_str(),
            Text::new(7.5, hmi.fg_muted).max_width(bar_w + gap - 2.0),
        );
    }
}

fn pie_chart(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    if item.tags.is_empty() {
        c.text(
            xf,
            (w / 2.0, h / 2.0),
            "Drop tags here",
            Text::new(11.0, hmi.fg_muted),
        );
        return;
    }
    let v = view_box(xf, (0.0, 0.0, w, h), (200.0, 170.0));
    let colors = palette(hmi);
    let values: Vec<f64> = item
        .tags
        .iter()
        .map(|tag| tag.value.unwrap_or(0.0).max(0.0))
        .collect();
    let sum: f64 = values.iter().sum();
    let total = if sum == 0.0 { 1.0 } else { sum };
    let (cx, cy, r, gap) = (100.0f32, 68.0f32, 60.0f32, 1.5f32);
    c.stroke(
        &v,
        &Shape::circle(cx, cy, r + 2.0),
        fade(hmi.black, 0.0),
        Line::scaled(4.0),
    );
    let mut done = 0.0f32;
    let mut labels = Vec::new();
    for (index, value) in values.iter().enumerate() {
        let pct = (value / total) as f32;
        let sweep = pct * 360.0;
        let start = done * 360.0 + gap / 2.0;
        let end = done * 360.0 + sweep - gap / 2.0;
        done += pct;
        let at = |deg: f32| {
            let (sin, cos) = (deg - 90.0).to_radians().sin_cos();
            (cx + r * cos, cy + r * sin)
        };
        let ((x1, y1), (x2, y2)) = (at(start), at(end));
        let large = u8::from(sweep - gap > 180.0);
        let path = if pct >= 0.99 {
            format!("M{cx} {} A{r} {r} 0 1 1 {} {} Z", cy - r, cx - 0.01, cy - r)
        } else {
            format!("M{cx} {cy} L{x1} {y1} A{r} {r} 0 {large} 1 {x2} {y2} Z")
        };
        let shape = Shape::svg_owned(&path);
        let color = colors[index % colors.len()];
        c.fill(&v, &shape, color);
        c.stroke(&v, &shape, hmi.bg, Line::scaled(1.5));
        let mid = ((start + end) / 2.0 - 90.0).to_radians();
        labels.push((pct, cx + r * 0.75 * mid.cos(), cy + r * 0.75 * mid.sin()));
    }
    c.fill(&v, &Shape::circle(cx, cy, r * 0.5), hmi.stage);
    for (pct, lx, ly) in &labels {
        if *pct <= 0.1 {
            continue;
        }
        c.text(
            &v,
            (*lx, *ly),
            &format!("{:.0}%", pct * 100.0),
            Text::new(9.0, hmi.bg).bold(),
        );
    }
    let columns = item.tags.len().min(2);
    let col_w = 200.0 / columns as f32;
    for (index, tag) in item.tags.iter().enumerate() {
        let x = (index % columns) as f32 * col_w + 4.0;
        let y = 145.0 + (index / columns) as f32 * 12.0;
        c.fill(
            &v,
            &Shape::round_rect(x, y, 6.0, 6.0, 1.5),
            colors[index % colors.len()],
        );
        c.text(
            &v,
            (x + 10.0, y + 3.0),
            tag.name.as_str(),
            Text::new(8.5, hmi.fg_muted)
                .align(Align::Start)
                .max_width(col_w - 18.0),
        );
    }
}

// ── Trends ────────────────────────────────────────────────────────────────

/// Cardinal-spline tension of the web's trends.
const TENSION: f32 = 0.3;

/// SVG path data of the web's smooth line through `points`.
fn spline(points: &[(f32, f32)]) -> String {
    let mut d = String::new();
    let Some(&(x0, y0)) = points.first() else {
        return d;
    };
    let _ = write!(d, "M{x0} {y0}");
    if points.len() == 2 {
        let (x, y) = points[1];
        let _ = write!(d, " L{x} {y}");
        return d;
    }
    let last = points.len() - 1;
    for (i, pair) in points.windows(2).enumerate() {
        let (p0, p1, p2, p3) = (
            points[i.saturating_sub(1)],
            pair[0],
            pair[1],
            points[(i + 2).min(last)],
        );
        // Kept between the two points: with uneven times the curve would
        // loop back.
        let c1 = (
            (p1.0 + (p2.0 - p0.0) * TENSION).min(p2.0),
            p1.1 + (p2.1 - p0.1) * TENSION,
        );
        let c2 = (
            (p2.0 - (p3.0 - p1.0) * TENSION).max(p1.0),
            p2.1 - (p3.1 - p1.1) * TENSION,
        );
        let _ = write!(d, " C{} {} {} {} {} {}", c1.0, c1.1, c2.0, c2.1, p2.0, p2.1);
    }
    d
}

/// Enough decimals that the five grid labels across `range` differ.
fn axis_decimals(range: f64) -> usize {
    (-(range / 4.0).log10()).ceil().clamp(0.0, 4.0) as usize
}

/// The trend's y range: the samples' extent, at least 5 % of the tag's
/// span (`span`) wide, with 5 % head room each way.
fn trend_range(values: &[f64], span: f64) -> (f64, f64) {
    let mut low = values.iter().copied().fold(f64::INFINITY, f64::min);
    let mut high = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let min_span = if span * 0.05 == 0.0 {
        1e-6
    } else {
        span * 0.05
    };
    if high - low < min_span {
        let mid = (high + low) / 2.0;
        low = mid - min_span / 2.0;
        high = mid + min_span / 2.0;
    }
    let range = high - low;
    (low - range * 0.05, high + range * 0.05)
}

#[derive(Clone, Copy)]
struct Plot {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
}

impl Plot {
    /// The samples as points, each at its own time between `from` and `to`,
    /// in pieces: a `NaN` (offline, or no data) ends one.
    fn points(
        &self,
        samples: &[(f64, f64)],
        (from, to): (f64, f64),
        low: f64,
        range: f64,
    ) -> Vec<Vec<(f32, f32)>> {
        let span = nonzero(to - from);
        samples
            .split(|(_, value)| !value.is_finite())
            .filter(|piece| !piece.is_empty())
            .map(|piece| {
                piece
                    .iter()
                    .map(|(at, value)| {
                        let x = ((at - from) / span) as f32;
                        let y = ((value - low) / range) as f32;
                        (
                            self.left + x * self.width,
                            self.top + self.height - y * self.height,
                        )
                    })
                    .collect()
            })
            .collect()
    }

    /// Four dashed grid lines and their labels.
    fn grid(
        &self,
        c: &mut Canvas<'_>,
        xf: &Xf,
        low: f64,
        range: f64,
        label: impl Fn(f64) -> String,
    ) {
        let hmi = c.hmi;
        let style = Text::new(11.0, hmi.fg_dim).align(Align::End);
        for i in 0..=4u8 {
            let p = f32::from(i) / 4.0;
            let y = self.top + self.height * (1.0 - p);
            segment(
                c,
                xf,
                (self.left, y),
                (self.left + self.width, y),
                hmi.border,
                Line::scaled(0.5).dashed(3.0, 3.0, 0.0),
            );
            let value = low + range * f64::from(p);
            c.text(xf, (self.left - 4.0, y), &label(value), style);
        }
    }

    /// Smooth lines with their fill and the last point's dot.
    fn line(
        &self,
        c: &mut Canvas<'_>,
        xf: &Xf,
        pieces: &[Vec<(f32, f32)>],
        color: Hsla,
        fill: (f32, f32),
    ) {
        let bottom = self.top + self.height;
        for points in pieces {
            let (Some(first), Some(last)) = (points.first(), points.last()) else {
                continue;
            };
            if points.len() == 1 {
                // A sample on its own between two gaps.
                c.fill(xf, &Shape::circle(first.0, first.1, 0.75), color);
                continue;
            }
            let d = spline(points);
            let area = format!("{d} L{} {bottom} L{} {bottom} Z", last.0, first.0);
            let paint = Paint::gradient(
                180.0,
                (fade(color, fill.0), 0.0),
                (fade(color, fill.1), 1.0),
            );
            c.fill(xf, &Shape::svg_owned(&area), paint);
            c.stroke(xf, &Shape::svg_owned(&d), color, Line::scaled(2.0).round());
        }
        if let Some(last) = pieces.last().and_then(|points| points.last()) {
            c.fill(xf, &Shape::circle(last.0, last.1, 3.0), color);
        }
    }

    fn placeholder(&self, c: &mut Canvas<'_>, xf: &Xf, y: f32) {
        let muted = c.hmi.fg_muted;
        segment(
            c,
            xf,
            (self.left, y),
            (self.left + self.width, y),
            muted,
            Line::scaled(1.0).dashed(4.0, 4.0, 0.0),
        );
    }
}

fn nonzero(range: f64) -> f64 {
    if range == 0.0 { 1.0 } else { range }
}

/// The values of the samples that have one.
fn finite(samples: &[(f64, f64)]) -> Vec<f64> {
    samples
        .iter()
        .map(|(_, value)| *value)
        .filter(|value| value.is_finite())
        .collect()
}

/// The first and last time of all `series` (each oldest first).
fn time_span<'a>(series: impl IntoIterator<Item = &'a [(f64, f64)]>) -> (f64, f64) {
    series
        .into_iter()
        .filter_map(|samples| Some((samples.first()?.0, samples.last()?.0)))
        .reduce(|(from, to), (first, last)| (from.min(first), to.max(last)))
        .unwrap_or((0.0, 0.0))
}

fn trend(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    let widget = &item.widget;
    let color = token(hmi, widget.text("lineColor"), hmi.accent);
    let tag = item.primary.as_ref();
    let samples: &[(f64, f64)] = tag.map_or(&[], |tag| &tag.samples);
    let values = finite(samples);
    let plot = Plot {
        left: 40.0,
        top: 26.0,
        width: w - 48.0,
        height: h - 40.0,
    };
    let (low, high) = if values.len() < 2 {
        tag.map_or((0.0, 100.0), |tag| (tag.min, tag.max))
    } else {
        trend_range(&values, tag.map_or(0.0, |tag| (tag.max - tag.min).abs()))
    };
    let range = nonzero(high - low);
    let decimals = axis_decimals(range);
    plot.grid(c, xf, low, range, |v| format!("{v:.decimals$}"));
    if values.len() < 2 {
        plot.placeholder(c, xf, plot.top + plot.height / 2.0);
        return;
    }
    let points = plot.points(samples, time_span([samples]), low, range);
    plot.line(c, xf, &points, color, (0.19, 0.02));
    if let Some(last) = points.last().and_then(|piece| piece.last()) {
        c.stroke(
            xf,
            &Shape::circle(last.0, last.1, 5.0),
            fade(color, 0.25),
            Line::scaled(1.0),
        );
    }
    let Some(tag) = tag else {
        return;
    };
    let current = values.last().copied().unwrap_or(0.0);
    let mut text = format!("{current:.*}", tag.decimals);
    if !tag.unit.is_empty() {
        text = format!("{text} {}", tag.unit);
    }
    let value_style = Text::new(15.0, hmi.fg).bold().align(Align::End);
    c.text(xf, (plot.left + plot.width, 9.5), &text, value_style);
    if widget.flag("showName") != Some(false) && !tag.name.is_empty() {
        let room = plot.width - c.text_width(xf, &text, value_style) - 12.0;
        if room > 0.0 {
            c.text(
                xf,
                (plot.left, 9.5),
                tag.name.as_str(),
                Text::new(13.0, hmi.fg_muted)
                    .semibold()
                    .align(Align::Start)
                    .max_width(room),
            );
        }
    }
}

fn multi_trend(c: &mut Canvas<'_>, item: &Item, xf: &Xf) {
    let (w, h) = size(item);
    let hmi = c.hmi;
    if item.tags.is_empty() {
        c.text(
            xf,
            (w / 2.0, h / 2.0),
            "Drop tags here",
            Text::new(11.0, hmi.fg_muted),
        );
    }
    let all = palette(hmi);
    let colors = all;
    let plot = Plot {
        left: 40.0,
        top: 8.0,
        width: w - 48.0,
        height: h - 34.0,
    };
    let series: Vec<Vec<f64>> = item.tags.iter().map(|tag| finite(&tag.samples)).collect();
    // One time axis for all tags, so what happened together is drawn together.
    let times = time_span(item.tags.iter().map(|tag| tag.samples.as_ref()));
    let low = series
        .iter()
        .flatten()
        .copied()
        .fold(f64::INFINITY, f64::min);
    let high = series
        .iter()
        .flatten()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    if !low.is_finite() {
        plot.placeholder(c, xf, h / 2.0);
        return;
    }
    let pad = nonzero(high - low) * 0.05;
    let (low, high) = (low - pad, high + pad);
    let range = nonzero(high - low);
    plot.grid(c, xf, low, range, auto_fixed);
    for (index, values) in series.iter().enumerate() {
        if values.len() < 2 {
            continue;
        }
        let points = plot.points(&item.tags[index].samples, times, low, range);
        plot.line(c, xf, &points, colors[index % colors.len()], (0.125, 0.012));
    }
    let y = h - 9.0;
    let mut x = plot.left;
    let style = Text::new(12.0, hmi.fg_muted).align(Align::Start);
    for (index, tag) in item.tags.iter().enumerate() {
        let name = short(tag.name.as_str(), 16, 15);
        c.fill(
            xf,
            &Shape::circle(x + 4.0, y, 3.0),
            colors[index % colors.len()],
        );
        x += 10.0;
        c.text(xf, (x, y), &name, style);
        x += c.text_width(xf, &name, style) + 12.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_boxes_fit_like_meet() {
        let (scale, ox, oy) = meet((400.0, 165.0), (200.0, 165.0));
        assert!((scale - 1.0).abs() < 1e-6);
        assert!((ox - 100.0).abs() < 1e-6 && oy.abs() < 1e-6);
        let (scale, ox, oy) = meet((100.0, 300.0), (200.0, 100.0));
        assert!((scale - 0.5).abs() < 1e-6);
        assert!(ox.abs() < 1e-6 && (oy - 125.0).abs() < 1e-6);
        let (empty, _, _) = meet((10.0, 10.0), (0.0, 5.0));
        assert!(empty.abs() < 1e-9);
    }

    #[test]
    fn axis_labels_get_enough_decimals() {
        assert_eq!(axis_decimals(100.0), 0);
        assert_eq!(axis_decimals(4.0), 0);
        assert_eq!(axis_decimals(2.0), 1);
        assert_eq!(axis_decimals(0.02), 3);
        assert_eq!(axis_decimals(1e-9), 4);
        assert_eq!(auto_fixed(5.0), "5");
        assert_eq!(auto_fixed(5.26), "5.3");
        assert_eq!(js_num(100.0), "100");
        assert_eq!(js_num(0.5), "0.5");
    }

    #[test]
    fn a_flat_trend_keeps_a_minimum_span() {
        let (low, high) = trend_range(&[10.0, 10.0], 100.0);
        assert!((high - low - 5.5).abs() < 1e-9, "{low} {high}");
        assert!(((low + high) / 2.0 - 10.0).abs() < 1e-9);
        let (low, high) = trend_range(&[0.0, 20.0], 100.0);
        assert!((low + 1.0).abs() < 1e-9 && (high - 21.0).abs() < 1e-9);
        let (low, high) = trend_range(&[3.0, 3.0], 0.0);
        assert!(high > low);
    }

    #[test]
    fn the_spline_runs_through_every_point() {
        assert_eq!(spline(&[]), "");
        assert_eq!(spline(&[(0.0, 0.0), (10.0, 5.0)]), "M0 0 L10 5");
        let d = spline(&[(0.0, 0.0), (10.0, 10.0), (20.0, 0.0)]);
        assert!(d.starts_with("M0 0 C"), "{d}");
        assert_eq!(d.matches('C').count(), 2);
        assert!(d.ends_with(" 20 0"), "{d}");
    }

    #[test]
    fn samples_sit_at_their_own_times_and_a_break_splits_the_line() {
        let plot = Plot {
            left: 0.0,
            top: 0.0,
            width: 100.0,
            height: 10.0,
        };
        let slow = [(0.0, 0.0), (50.0, 5.0), (100.0, 10.0)];
        let fast = [(80.0, 1.0), (85.0, f64::NAN), (90.0, 2.0), (100.0, 3.0)];
        let times = time_span([&slow[..], &fast[..], &[]]);
        assert_eq!(times, (0.0, 100.0));
        let xs = |samples: &[(f64, f64)]| -> Vec<Vec<f32>> {
            plot.points(samples, times, 0.0, 10.0)
                .iter()
                .map(|piece| piece.iter().map(|point| point.0.round()).collect())
                .collect()
        };
        assert_eq!(xs(&slow), [vec![0.0, 50.0, 100.0]]);
        assert_eq!(xs(&fast), [vec![80.0], vec![90.0, 100.0]]);
        assert_eq!(finite(&fast), [1.0, 2.0, 3.0]);
    }

    #[test]
    fn settings_name_theme_variables() {
        assert_eq!(var_name("var(--ok)"), Some("ok"));
        assert_eq!(var_name(" var(--hmi-fault) "), Some("hmi-fault"));
        assert_eq!(var_name("#22d3ee"), None);
        assert_eq!(short("Temperature", 6, 5), "Tempe..");
        assert_eq!(short("Flow", 6, 5), "Flow");
    }

    #[test]
    fn annunciator_grids_fill_columns() {
        assert_eq!(grid_columns(280.0, 150.0, 4.0), (1, 280.0));
        assert_eq!(grid_columns(100.0, 150.0, 4.0), (1, 150.0));
        let (columns, width) = grid_columns(400.0, 150.0, 4.0);
        assert_eq!(columns, 2);
        assert!((width - 198.0).abs() < 1e-4);
    }

    #[test]
    fn a_stopped_pump_is_unlit_and_an_alarm_is_lit() {
        let mut s = Scale::of(None);
        assert!(!lit(&s, true, 0.5), "no value");
        s.value = Some(0.0);
        assert!(!lit(&s, true, 0.5) && lit(&s, false, 0.5));
        s.level = Level::Critical;
        assert!(lit(&s, true, 0.5));
        s.level = Level::Normal;
        s.value = Some(1.0);
        assert!(lit(&s, true, 0.5));
    }

    #[test]
    fn seven_segments_light_digits() {
        assert_eq!(segments('8'), [true; 7]);
        assert_eq!(
            segments('-'),
            [false, false, false, true, false, false, false]
        );
        assert_eq!(segments('.'), [false; 7]);
        // Told by where the lines are: 1 is the two right ones, 7 those and
        // the top, 4 has no top, bottom or lower left.
        let right = |ch| {
            let lit = segments(ch);
            led_lines(0.0)
                .iter()
                .zip(lit)
                .filter(|(_, on)| *on)
                .all(|((from, to), _)| from.0 > LED_W && to.0 > LED_W)
        };
        assert!(right('1') && !right('7'));
        assert_eq!(segments('7').iter().filter(|on| **on).count(), 3);
        assert!(segments('7')[0] && !segments('4')[0] && !segments('4')[4]);
        assert_eq!(led_layout("1.5"), (vec![0.0, 31.0, 40.0], 71.0));
    }
}
