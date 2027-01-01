//! The drawing parts (`ShapeWidget.tsx`, `TextWidget.tsx`): rectangles,
//! ellipses, lines, polygons and styled text, in the part's own pixels; and
//! the motion and blinking any widget can have (`WidgetShell.tsx`). What they
//! mean is in [`voltrus_scada_native::mimic::parts`].
//!
//! Not as the web: a turned part's text stays upright (GPUI draws no turned
//! text), and a font family other than a fixed-width one is the app's own.

use std::hash::{DefaultHasher, Hash, Hasher};

use gpui::{FontWeight, Hsla};
use voltrus_scada_native::mimic::parts::{self, Blink, Color};
use voltrus_scada_native::mimic::{Widget, WidgetKind};

use super::paint::{Align, Canvas, Hmi, Line, Shape, Text, Xf, fade};

/// The colour a setting names, `None` when it draws nothing. One this
/// console cannot read is `default`.
fn color(hmi: &Hmi, setting: Option<&str>, default: Hsla) -> Option<Hsla> {
    let Some(setting) = setting else {
        return Some(default);
    };
    if parts::is_none(setting) {
        return None;
    }
    Some(css(hmi, setting).unwrap_or(default))
}

/// A CSS colour, its theme variables taken from the palette.
pub(super) fn css(hmi: &Hmi, setting: &str) -> Option<Hsla> {
    Some(match parts::parse_color(setting)? {
        Color::Rgba([r, g, b, a]) => gpui::Rgba { r, g, b, a }.into(),
        Color::Var(name) => match name.as_str() {
            "hmi-stroke" => hmi.stroke,
            "hmi-body-hi" => hmi.body_hi,
            "hmi-body-mid" => hmi.body_mid,
            "hmi-body-lo" => hmi.body_lo,
            "hmi-detail" => hmi.detail,
            "hmi-stage" => hmi.stage,
            "hmi-run" => hmi.run,
            "hmi-fault" => hmi.fault,
            "hmi-warn" => hmi.warn,
            "hmi-stale" => hmi.stale,
            "ok" | "success" => hmi.ok,
            "warn" | "warning" => hmi.warning,
            "crit" | "danger" => hmi.danger,
            "cyan" | "accent" => hmi.accent,
            "fg" | "text" => hmi.fg,
            "muted" | "text-muted" => hmi.fg_muted,
            "text-dim" => hmi.fg_dim,
            "border" => hmi.border,
            "bg" => hmi.bg,
            "card" | "surface" => hmi.surface,
            _ => return None,
        },
    })
}

/// Seconds between the changes of a blinking widget.
pub(super) fn blink_step(widget: &Widget) -> Option<f32> {
    (parts::blink(widget) != Blink::No).then(|| parts::blink_period(widget) / 2.0)
}

/// Whether a blinking widget is in the second half of its period.
fn blinked(widget: &Widget, t: f32) -> bool {
    let period = parts::blink_period(widget);
    t.rem_euclid(period) >= period / 2.0
}

/// Hidden now by its blinking.
pub(super) fn flashed_out(widget: &Widget, t: f32) -> bool {
    parts::blink(widget) == Blink::Flash && blinked(widget, t)
}

/// The transform of a widget's own pixels: its place on the stage, then its
/// motion about its origin.
#[allow(clippy::cast_possible_truncation)]
pub(super) fn place(stage: &Xf, widget: &Widget, live: bool) -> Xf {
    let xf = stage.then(&Xf::translate(widget.x as f32, widget.y as f32));
    let Some(m) = parts::motion(widget, live) else {
        return xf;
    };
    let (ox, oy) = (
        (widget.width * m.origin.0) as f32,
        (widget.height * m.origin.1) as f32,
    );
    xf.then(&Xf::translate(m.dx as f32 + ox, m.dy as f32 + oy))
        .then(&Xf::rotate_about(m.turn as f32, 0.0, 0.0))
        .then(&Xf::scale(m.sx as f32, m.sy as f32))
        .then(&Xf::translate(-ox, -oy))
}

pub(super) fn paint(c: &mut Canvas<'_>, widget: &Widget, xf: &Xf, t: f32) {
    let alternate = parts::blink(widget) == Blink::Colours && blinked(widget, t);
    match widget.kind {
        WidgetKind::Shape => shape(c, widget, xf, alternate),
        WidgetKind::Text => text(c, widget, xf, alternate),
        _ => {}
    }
}

// ── Shapes ────────────────────────────────────────────────────────────────

/// The outline of a shape, `inset` inside its box.
#[derive(Clone, Copy)]
enum Outline {
    /// A box with round corners: drawn as a quad unless it is turned.
    Box(f32),
    Ellipse,
    Points {
        closed: bool,
    },
}

#[allow(clippy::cast_possible_truncation)]
fn outline(widget: &Widget, kind: Outline, inset: f32) -> Shape {
    let (w, h) = (widget.width as f32, widget.height as f32);
    let (iw, ih) = ((w - 2.0 * inset).max(0.0), (h - 2.0 * inset).max(0.0));
    let points = match kind {
        Outline::Points { .. } => parts::points(widget),
        _ => Vec::new(),
    };
    let mut hasher = DefaultHasher::new();
    ("part", w.to_bits(), h.to_bits(), inset.to_bits()).hash(&mut hasher);
    match kind {
        Outline::Box(radius) => (0u8, radius.to_bits()).hash(&mut hasher),
        Outline::Ellipse => 1u8.hash(&mut hasher),
        Outline::Points { closed } => {
            (2u8, closed, points.len()).hash(&mut hasher);
            for (x, y) in &points {
                (x.to_bits(), y.to_bits()).hash(&mut hasher);
            }
        }
    }
    Shape::kept(hasher.finish(), || match kind {
        Outline::Box(radius) => Shape::round_rect(inset, inset, iw, ih, (radius - inset).max(0.0)),
        Outline::Ellipse => Shape::ellipse(w / 2.0, h / 2.0, iw / 2.0, ih / 2.0),
        Outline::Points { closed } => {
            let points: Vec<_> = points.iter().map(|(x, y)| (*x as f32, *y as f32)).collect();
            Shape::polyline(&points, closed)
        }
    })
}

#[allow(clippy::cast_possible_truncation)]
fn shape(c: &mut Canvas<'_>, widget: &Widget, xf: &Xf, alternate: bool) {
    let (w, h) = (widget.width as f32, widget.height as f32);
    let hmi = *c.hmi;
    let blink = |key: &str| {
        let setting = widget.text(key).filter(|_| alternate);
        setting.and_then(|setting| css(&hmi, setting))
    };
    let width = widget.number("strokeWidth").filter(|w| *w >= 0.0);
    let width = width.unwrap_or(1.0) as f32;
    // Without a line colour no line is drawn, as on the web.
    let stroke = widget
        .text("stroke")
        .filter(|_| width > 0.0)
        .and_then(|setting| color(&hmi, Some(setting), hmi.stroke))
        .map(|color| blink("blinkStroke").unwrap_or(color));
    let (kind, closed) = match widget.text("shape").unwrap_or("rect") {
        "ellipse" => (Outline::Ellipse, true),
        "line" | "polyline" => (Outline::Points { closed: false }, false),
        "polygon" => (Outline::Points { closed: true }, true),
        "round_rect" => {
            // To the line's outer edge; its middle has the radius set.
            let edge = if stroke.is_some() { width / 2.0 } else { 0.0 };
            let radius = widget.number("radius").unwrap_or(8.0).max(0.0);
            (Outline::Box(radius as f32 + edge), true)
        }
        _ => (Outline::Box(0.0), true),
    };
    if let Some(fill) = closed
        .then(|| color(&hmi, widget.text("fill"), hmi.body_mid))
        .flatten()
        .map(|color| blink("blinkFill").unwrap_or(color))
    {
        fill_part(c, widget, xf, kind, fill);
    } else if closed
        && let Some(color) = widget.text("fillBackground").and_then(|s| css(&hmi, s))
        && percent(widget) < 100.0
    {
        fill_outline(c, widget, xf, kind, color);
    }
    let Some(stroke) = stroke else {
        return;
    };
    let dash = parts::dash_array(widget.text("dash"), f64::from(width));
    let upright = xf.b == 0.0 && xf.c == 0.0 && (xf.a - xf.d).abs() < 1e-6;
    if let (Outline::Box(radius), true, true) = (kind, upright, dash.is_empty()) {
        // A quad's border lies inside its box, as the web draws it; its
        // width is in stage pixels, so undo the zoom it is given.
        let border = width * xf.unit() / c.zoom.max(1e-6);
        let clear = fade(stroke, 0.0);
        let radius = radius.min(w / 2.0).min(h / 2.0);
        c.rect(xf, (0.0, 0.0, w, h), radius, clear, Some((stroke, border)));
        return;
    }
    let inset = if matches!(kind, Outline::Points { .. }) {
        0.0
    } else {
        width / 2.0
    };
    let line = Line::scaled(width);
    let path = outline(widget, kind, inset);
    if dash.is_empty() {
        c.stroke(xf, &path, stroke, line.round());
        return;
    }
    // One pass per dash of the pattern, each shifted to where it starts.
    let period: f64 = dash.iter().sum();
    let mut start = 0.0;
    for pair in dash.chunks(2) {
        let on = pair[0];
        let dashed = line.dashed(on as f32, (period - on) as f32, -start as f32);
        c.stroke(xf, &path, stroke, dashed);
        start += pair.iter().sum::<f64>();
    }
}

fn percent(widget: &Widget) -> f64 {
    widget.number("fillPercent").unwrap_or(100.0)
}

/// Fill a closed shape: all of it, or from one side up to `fillPercent`
/// over its unfilled colour.
#[allow(clippy::cast_possible_truncation)]
fn fill_part(c: &mut Canvas<'_>, widget: &Widget, xf: &Xf, kind: Outline, fill: Hsla) {
    let percent = percent(widget);
    if percent >= 100.0 {
        fill_outline(c, widget, xf, kind, fill);
        return;
    }
    if let Some(rest) = widget
        .text("fillBackground")
        .and_then(|setting| color(c.hmi, Some(setting), c.hmi.track))
    {
        fill_outline(c, widget, xf, kind, rest);
    }
    let (x, y, w, h) = parts::fill_clip(
        percent,
        widget.text("fillDirection"),
        widget.width,
        widget.height,
    );
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let part = (x as f32, y as f32, w as f32, h as f32);
    c.clip(xf, part, |c| fill_outline(c, widget, xf, kind, fill));
}

#[allow(clippy::cast_possible_truncation)]
fn fill_outline(c: &mut Canvas<'_>, widget: &Widget, xf: &Xf, kind: Outline, fill: Hsla) {
    let (w, h) = (widget.width as f32, widget.height as f32);
    match kind {
        Outline::Box(radius) if xf.b == 0.0 && xf.c == 0.0 => {
            let radius = radius.min(w / 2.0).min(h / 2.0);
            c.rect(xf, (0.0, 0.0, w, h), radius, fill, None);
        }
        _ => c.fill(xf, &outline(widget, kind, 0.0), fill),
    }
}

// ── Text ──────────────────────────────────────────────────────────────────

const LINE_HEIGHT: f32 = 1.2;

/// Whether a font family is a fixed-width one.
fn fixed_width(family: &str) -> bool {
    let family = family.to_ascii_lowercase();
    ["mono", "courier", "consolas", "menlo"]
        .iter()
        .any(|name| family.contains(name))
}

#[allow(clippy::cast_possible_truncation)]
fn text(c: &mut Canvas<'_>, widget: &Widget, xf: &Xf, alternate: bool) {
    let (w, h) = (widget.width as f32, widget.height as f32);
    let hmi = *c.hmi;
    if let Some(background) = widget
        .text("background")
        .and_then(|setting| color(&hmi, Some(setting), hmi.surface))
    {
        c.rect(xf, (0.0, 0.0, w, h), 0.0, background, None);
    }
    let words = parts::display_text(widget);
    if words.is_empty() {
        return;
    }
    let ink = widget
        .text("color")
        .filter(|setting| !setting.is_empty())
        .and_then(|setting| color(&hmi, Some(setting), hmi.stroke));
    let ink = widget
        .text("blinkColor")
        .filter(|_| alternate)
        .and_then(|setting| css(&hmi, setting))
        .or(ink)
        .unwrap_or(hmi.stroke);
    let size = widget.number("fontSize").filter(|size| *size > 0.0);
    let size = size.unwrap_or(16.0) as f32;
    let (x, align) = match widget.text("align") {
        Some("center") => (w / 2.0, Align::Middle),
        Some("right") => (w, Align::End),
        _ => (0.0, Align::Start),
    };
    let style = Text {
        mono: widget.text("fontFamily").is_some_and(fixed_width),
        weight: match widget.text("fontWeight") {
            Some("bold") => FontWeight::BOLD,
            Some("normal") => FontWeight::NORMAL,
            _ => FontWeight(widget.number("fontWeight").unwrap_or(400.0) as f32),
        },
        italic: widget.flag("italic") == Some(true),
        underline: widget.flag("underline") == Some(true),
        ..Text::new(size, ink).align(align)
    };
    let mut lines: Vec<String> = words.split('\n').map(str::to_owned).collect();
    if widget.flag("wrap") == Some(true) {
        lines = lines
            .iter()
            .flat_map(|line| wrap(line, w, |text| c.text_width(xf, text, style)))
            .collect();
    }
    #[allow(clippy::cast_precision_loss)]
    let block = lines.len() as f32 * size * LINE_HEIGHT;
    let top = match widget.text("valign") {
        Some("top") => 0.0,
        Some("bottom") => h - block,
        _ => (h - block) / 2.0,
    };
    c.clip(xf, (0.0, 0.0, w, h), |c| {
        for (at, line) in lines.iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let middle = top + (at as f32 + 0.5) * size * LINE_HEIGHT;
            c.text(xf, (x, middle), line, style);
        }
    });
}

/// `text` broken at its spaces into lines no wider than `room`; a word
/// wider than that has a line of its own, broken where it must be.
fn wrap(text: &str, room: f32, mut width: impl FnMut(&str) -> f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        let longer = if line.is_empty() {
            word.to_owned()
        } else {
            format!("{line} {word}")
        };
        if width(&longer) <= room {
            line = longer;
            continue;
        }
        if !line.is_empty() {
            lines.push(std::mem::take(&mut line));
        }
        for letter in word.chars() {
            line.push(letter);
            if line.chars().count() > 1 && width(&line) > room {
                line.pop();
                lines.push(std::mem::replace(&mut line, letter.to_string()));
            }
        }
    }
    lines.push(line);
    lines
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn part(config: &serde_json::Value) -> Widget {
        Widget {
            id: "p".into(),
            kind: WidgetKind::Shape,
            name: String::new(),
            tags: Vec::new(),
            signals: Vec::new(),
            x: 100.0,
            y: 200.0,
            width: 40.0,
            height: 20.0,
            config: config.as_object().cloned().unwrap_or_default(),
        }
    }

    #[test]
    fn a_part_scales_and_turns_about_its_origin() {
        let at = |widget: &Widget, x: f32, y: f32| {
            let p = place(&Xf::IDENTITY, widget, true).apply(x, y);
            (f32::from(p.x).round(), f32::from(p.y).round())
        };
        // A bar that grows from its bottom edge.
        let bar = part(&json!({"scaleY": 0.5, "originY": 1}));
        assert_eq!(at(&bar, 0.0, 20.0), (100.0, 220.0));
        assert_eq!(at(&bar, 0.0, 0.0), (100.0, 210.0));
        let moved = part(&json!({"offsetX": 5, "offsetY": -5, "rotateBy": 90}));
        // The centre only moves; the left edge's middle goes to the top.
        assert_eq!(at(&moved, 20.0, 10.0), (125.0, 205.0));
        assert_eq!(at(&moved, 0.0, 10.0), (125.0, 185.0));
    }

    #[test]
    fn blinking_follows_its_speed() {
        let fast = part(&json!({"blink": true, "blinkSpeed": "fast"}));
        assert_eq!(blink_step(&fast), Some(0.25));
        assert!(!flashed_out(&fast, 0.1) && flashed_out(&fast, 0.3));
        let colours = part(&json!({"blink": true, "blinkFill": "#f00"}));
        assert!(!flashed_out(&colours, 0.7));
        assert_eq!(blink_step(&part(&json!({}))), None);
    }

    #[test]
    fn text_wraps_at_spaces_and_breaks_long_words() {
        #[allow(clippy::cast_precision_loss)]
        let wrap = |text: &str| wrap(text, 5.0, |t| t.chars().count() as f32);
        assert_eq!(wrap("ab cd ef"), ["ab cd", "ef"]);
        assert_eq!(wrap("abcdefgh ij"), ["abcde", "fgh", "ij"]);
        assert_eq!(wrap(""), [""]);
    }
}
