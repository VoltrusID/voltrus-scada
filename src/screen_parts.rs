//! Screen parts: the shape, text and image widgets, the screen settings row,
//! click actions and the slider, as stored in a SCADA widget's `config`
//! (docs/screen-format.md). The web client draws and runs them; the server
//! checks their shape where a whole screen comes in at once (project import)
//! and finds what they name (tags, screens, scripts, images).
//!
//! Keep the lists here equal to `client/src/scada2/parts.ts`,
//! `screen.ts` and `actions.ts`; `tests::lists_match_the_client` reads them.

use serde_json::Value;

pub const SCREEN_ROW_TYPE: &str = "screen";
pub const SCREEN_ROW_ID: &str = "__screen";

pub const SCREEN_KINDS: &[&str] = &["replace", "overlay", "popup"];
/// `view: "3d"` makes a screen a 3D plant layout (client/src/scada2/scene3d.ts).
pub const SCREEN_VIEWS: &[&str] = &["2d", "3d"];
pub const SCENE_ROW_TYPES: &[&str] = &["model3d", "pipe3d", "area3d", "kpi3d"];
pub const MODEL_KINDS: &[&str] = &[
    "tank",
    "crystalliser",
    "vessel_h",
    "silo",
    "column",
    "filter_press",
    "leaf_filter",
    "heat_exchanger",
    "plate_exchanger",
    "pump",
    "compressor",
    "condenser",
    "cooling_tower",
    "boiler",
    "filler",
    "cabinet",
    "box",
];
pub const TANK_BOTTOMS: &[&str] = &["flat", "dish", "cone"];
pub const MAX_PIPE_POINTS: usize = 64;
pub const SCREEN_SCALES: &[&str] = &["fit", "stretch", "none"];
pub const MIN_STAGE: f64 = 40.0;
pub const MAX_STAGE: f64 = 7680.0;

pub const SHAPE_KINDS: &[&str] = &[
    "rect",
    "round_rect",
    "ellipse",
    "line",
    "polyline",
    "polygon",
];
pub const DASHES: &[&str] = &["solid", "dash", "dot", "dash_dot", "dash_dot_dot"];
pub const FILL_DIRECTIONS: &[&str] = &["up", "down", "left", "right"];
pub const TEXT_ALIGNS: &[&str] = &["left", "center", "right"];
pub const TEXT_VALIGNS: &[&str] = &["top", "middle", "bottom"];
pub const FONT_WEIGHTS: &[&str] = &[
    "normal", "bold", "100", "200", "300", "400", "500", "600", "700", "800", "900",
];
pub const IMAGE_FITS: &[&str] = &["stretch", "contain", "cover", "none"];
pub const BLINK_SPEEDS: &[&str] = &["slow", "medium", "fast"];

pub const ACTION_KINDS: &[&str] = &["open", "close", "toggle", "write", "input", "script"];
pub const OPEN_AS: &[&str] = &["auto", "replace", "overlay", "popup"];
pub const WRITE_MODES: &[&str] = &["set", "reset", "toggle", "momentary", "value"];
pub const MAX_ACTIONS: usize = 16;
pub const MAX_POINTS: usize = 10_000;
pub const MAX_TEXT_LENGTH: u64 = 1024;

/// Data URL prefixes an image part may embed (no SVG: it can carry script).
pub const DATA_URL_TYPES: &[&str] = &["png", "jpeg", "gif", "bmp", "webp"];

/// One problem in a widget config: where (`config.…`) and what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub path: String,
    pub message: String,
}

fn problem(path: impl Into<String>, message: impl Into<String>) -> Problem {
    Problem {
        path: path.into(),
        message: message.into(),
    }
}

fn one_of(out: &mut Vec<Problem>, c: &Value, key: &str, allowed: &[&str]) {
    match c.get(key) {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) if allowed.contains(&s.as_str()) => {}
        Some(v) => out.push(problem(
            format!("config.{key}"),
            format!("{v} is not one of {}", allowed.join(", ")),
        )),
    }
}

fn number(out: &mut Vec<Problem>, c: &Value, key: &str, min: Option<f64>) {
    match c.get(key) {
        None | Some(Value::Null) => {}
        Some(Value::Number(n)) => {
            if let (Some(lo), Some(v)) = (min, n.as_f64())
                && v < lo
            {
                out.push(problem(
                    format!("config.{key}"),
                    format!("must be at least {lo}"),
                ));
            }
        }
        Some(_) => out.push(problem(format!("config.{key}"), "must be a number")),
    }
}

fn boolean(out: &mut Vec<Problem>, c: &Value, key: &str) {
    if let Some(v) = c.get(key)
        && !v.is_null()
        && !v.is_boolean()
    {
        out.push(problem(format!("config.{key}"), "must be true or false"));
    }
}

/// An image reference: an image of the project library (hex id) or an
/// embedded data URL.
pub fn image_ref_ok(s: &str) -> bool {
    if let Some(rest) = s.strip_prefix("data:image/") {
        return DATA_URL_TYPES
            .iter()
            .any(|t| rest.starts_with(&format!("{t};base64,")));
    }
    (8..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The library image a widget shows, when it names one by id.
pub fn image_id(config: &Value) -> Option<String> {
    match config.get("image") {
        Some(Value::String(s)) if !s.starts_with("data:") && image_ref_ok(s) => {
            Some(s.to_ascii_lowercase())
        }
        _ => None,
    }
}

fn check_points(out: &mut Vec<Problem>, c: &Value, shape: &str) {
    let need = match shape {
        "line" | "polyline" => 2,
        "polygon" => 3,
        _ => 0,
    };
    match c.get("points") {
        None | Some(Value::Null) if need == 0 => {}
        Some(Value::Array(ps)) => {
            if ps.len() > MAX_POINTS {
                out.push(problem(
                    "config.points",
                    format!("more than {MAX_POINTS} points"),
                ));
                return;
            }
            for (i, p) in ps.iter().enumerate() {
                let ok = p.as_array().is_some_and(|xy| {
                    xy.len() == 2 && xy.iter().all(|v| v.as_f64().is_some_and(f64::is_finite))
                });
                if !ok {
                    out.push(problem(
                        format!("config.points[{i}]"),
                        "a point is [x, y] with two numbers",
                    ));
                    return;
                }
            }
            if ps.len() < need {
                out.push(problem(
                    "config.points",
                    format!("a {shape} needs at least {need} points"),
                ));
            }
        }
        _ => out.push(problem(
            "config.points",
            format!("a {shape} needs `points`: a list of [x, y]"),
        )),
    }
}

fn check_action(out: &mut Vec<Problem>, i: usize, a: &Value) {
    let at = format!("config.actions[{i}]");
    let Some(m) = a.as_object() else {
        out.push(problem(at, "an action is an object with `do`"));
        return;
    };
    let kind = m.get("do").and_then(Value::as_str).unwrap_or("");
    if !ACTION_KINDS.contains(&kind) {
        out.push(problem(
            format!("{at}.do"),
            format!("'{kind}' is not one of {}", ACTION_KINDS.join(", ")),
        ));
        return;
    }
    let s = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or("");
    let opt_num = |out: &mut Vec<Problem>, k: &str| {
        if let Some(v) = m.get(k)
            && !v.is_null()
            && !v.as_f64().is_some_and(f64::is_finite)
        {
            out.push(problem(format!("{at}.{k}"), "must be a number"));
        }
    };
    match kind {
        "open" | "toggle" => {
            if s("screen").is_empty() {
                out.push(problem(format!("{at}.screen"), "names no screen"));
            }
            if let Some(v) = m.get("as").filter(|v| !v.is_null())
                && !v.as_str().is_some_and(|x| OPEN_AS.contains(&x))
            {
                out.push(problem(
                    format!("{at}.as"),
                    format!("{v} is not one of {}", OPEN_AS.join(", ")),
                ));
            }
            opt_num(out, "x");
            opt_num(out, "y");
        }
        "close" => {}
        "write" => {
            if s("tag").is_empty() {
                out.push(problem(format!("{at}.tag"), "names no tag"));
            }
            let mode = s("mode");
            if !WRITE_MODES.contains(&mode) {
                out.push(problem(
                    format!("{at}.mode"),
                    format!("'{mode}' is not one of {}", WRITE_MODES.join(", ")),
                ));
            }
            opt_num(out, "value");
            if mode == "value"
                && !m
                    .get("value")
                    .and_then(Value::as_f64)
                    .is_some_and(f64::is_finite)
            {
                out.push(problem(
                    format!("{at}.value"),
                    "a value write needs `value`",
                ));
            }
        }
        "input" => {
            if s("tag").is_empty() {
                out.push(problem(format!("{at}.tag"), "names no tag"));
            }
            for k in ["min", "max", "decimals"] {
                opt_num(out, k);
            }
            if let (Some(lo), Some(hi)) = (
                m.get("min").and_then(Value::as_f64),
                m.get("max").and_then(Value::as_f64),
            ) && lo > hi
            {
                out.push(problem(at.clone(), "min is above max"));
            }
        }
        "script" => {
            if s("script").is_empty() {
                out.push(problem(format!("{at}.script"), "names no script"));
            }
            opt_num(out, "maxLength");
        }
        _ => {}
    }
}

fn check_slider(out: &mut Vec<Problem>, c: &Value) {
    let Some(s) = c.get("slider").filter(|v| !v.is_null()) else {
        return;
    };
    let Some(m) = s.as_object() else {
        out.push(problem("config.slider", "must be an object"));
        return;
    };
    if m.get("tag")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        out.push(problem("config.slider.tag", "names no tag"));
    }
    if let Some(a) = m.get("axis")
        && !matches!(a.as_str(), Some("x" | "y"))
    {
        out.push(problem("config.slider.axis", "is x or y"));
    }
    for k in ["min", "max", "travel"] {
        if let Some(v) = m.get(k)
            && !v.as_f64().is_some_and(f64::is_finite)
        {
            out.push(problem(format!("config.slider.{k}"), "must be a number"));
        }
    }
}

/// Problems in one widget row: the part's own properties, the common
/// animation properties, actions and the slider. A bound property is checked
/// only for its fixed value (the binding is checked as a binding).
pub fn check_widget(
    equipment_id: &str,
    equipment_type: &str,
    config: &Value,
    size: (f64, f64),
) -> Vec<Problem> {
    let mut out = Vec::new();
    let c = config;
    match equipment_type {
        SCREEN_ROW_TYPE => {
            if equipment_id != SCREEN_ROW_ID {
                out.push(problem(
                    "equipment_id",
                    format!("the screen settings row has the id {SCREEN_ROW_ID}"),
                ));
            }
            one_of(&mut out, c, "kind", SCREEN_KINDS);
            one_of(&mut out, c, "scale", SCREEN_SCALES);
            one_of(&mut out, c, "view", SCREEN_VIEWS);
            if let Some(v) = c.get("camera").filter(|v| !v.is_null())
                && !camera_ok(v)
            {
                out.push(problem(
                    "config.camera",
                    "is { pos: [x, y, z], target: [x, y, z] }",
                ));
            }
            if let Some(l) = c.get("scene3d").filter(|v| !v.is_null())
                && !l
                    .get("screen")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
            {
                out.push(problem("config.scene3d.screen", "names no 3D screen"));
            }
            for k in ["modal", "titleBar", "closeOnOutside"] {
                boolean(&mut out, c, k);
            }
            let (w, h) = size;
            if !(MIN_STAGE..=MAX_STAGE).contains(&w) || !(MIN_STAGE..=MAX_STAGE).contains(&h) {
                out.push(problem(
                    "width",
                    format!("a screen is {MIN_STAGE}-{MAX_STAGE} px wide and high"),
                ));
            }
            return out;
        }
        "shape" => {
            one_of(&mut out, c, "shape", SHAPE_KINDS);
            one_of(&mut out, c, "dash", DASHES);
            one_of(&mut out, c, "fillDirection", FILL_DIRECTIONS);
            number(&mut out, c, "strokeWidth", Some(0.0));
            number(&mut out, c, "radius", Some(0.0));
            number(&mut out, c, "fillPercent", None);
            let shape = c.get("shape").and_then(Value::as_str).unwrap_or("rect");
            check_points(&mut out, c, shape);
        }
        "text" => {
            one_of(&mut out, c, "align", TEXT_ALIGNS);
            one_of(&mut out, c, "valign", TEXT_VALIGNS);
            one_of(&mut out, c, "fontWeight", FONT_WEIGHTS);
            number(&mut out, c, "fontSize", Some(1.0));
            for k in ["italic", "underline", "wrap"] {
                boolean(&mut out, c, k);
            }
        }
        "model3d" => {
            one_of(&mut out, c, "model", MODEL_KINDS);
            one_of(&mut out, c, "bottom", TANK_BOTTOMS);
            for k in ["h", "elev", "rot", "count"] {
                number(&mut out, c, k, None);
            }
        }
        "pipe3d" => match c.get("points") {
            Some(Value::Array(ps)) if ps.len() >= 2 => {
                if ps.len() > MAX_PIPE_POINTS {
                    out.push(problem(
                        "config.points",
                        format!("more than {MAX_PIPE_POINTS} points"),
                    ));
                } else if !ps.iter().all(|p| vec3(p).is_some()) {
                    out.push(problem(
                        "config.points",
                        "a point is [x, y, z] with three numbers",
                    ));
                }
            }
            _ => out.push(problem(
                "config.points",
                "a pipe needs at least 2 points [x, y, z]",
            )),
        },
        "area3d" => {
            if let Some(v) = c.get("camera").filter(|v| !v.is_null())
                && !camera_ok(v)
            {
                out.push(problem(
                    "config.camera",
                    "is { pos: [x, y, z], target: [x, y, z] }",
                ));
            }
        }
        "image" => {
            one_of(&mut out, c, "fit", IMAGE_FITS);
            boolean(&mut out, c, "smooth");
            match c.get("image") {
                None | Some(Value::Null) => {}
                Some(Value::String(s)) if s.is_empty() || image_ref_ok(s) => {}
                Some(_) => out.push(problem(
                    "config.image",
                    "is an image id or a data:image/(png|jpeg|gif|bmp|webp);base64 URL",
                )),
            }
        }
        _ => {}
    }
    // Animation properties every widget has.
    one_of(&mut out, c, "blinkSpeed", BLINK_SPEEDS);
    for k in ["blink", "disabled"] {
        boolean(&mut out, c, k);
    }
    for k in [
        "offsetX", "offsetY", "scaleX", "scaleY", "rotateBy", "originX", "originY",
    ] {
        number(&mut out, c, k, None);
    }
    match c.get("actions") {
        None | Some(Value::Null) => {}
        Some(Value::Array(a)) => {
            if a.len() > MAX_ACTIONS {
                out.push(problem(
                    "config.actions",
                    format!("more than {MAX_ACTIONS} actions"),
                ));
            }
            for (i, x) in a.iter().enumerate() {
                check_action(&mut out, i, x);
            }
        }
        Some(_) => out.push(problem("config.actions", "must be a list")),
    }
    check_slider(&mut out, c);
    out
}

fn vec3(v: &Value) -> Option<[f64; 3]> {
    let a = v.as_array().filter(|a| a.len() == 3)?;
    let mut out = [0.0; 3];
    for (i, x) in a.iter().enumerate() {
        out[i] = x.as_f64().filter(|f| f.is_finite())?;
    }
    Some(out)
}

fn camera_ok(v: &Value) -> bool {
    v.get("pos").and_then(vec3).is_some() && v.get("target").and_then(vec3).is_some()
}

/// Screens a 3D row or a screen settings row links to (path, screen id): an
/// area's 2D screen, a 2D screen's 3D screen.
pub fn scene_screens(equipment_type: &str, config: &Value) -> Vec<(String, String)> {
    let slots: Vec<(&str, Option<&Value>)> = match equipment_type {
        "area3d" => vec![("config.screen", config.get("screen"))],
        // A 3D screen's 2D overview, a 2D screen's 3D screen.
        SCREEN_ROW_TYPE => vec![
            ("config.screen", config.get("screen")),
            (
                "config.scene3d.screen",
                config.get("scene3d").and_then(|l| l.get("screen")),
            ),
        ],
        _ => return Vec::new(),
    };
    slots
        .into_iter()
        .filter_map(|(path, v)| {
            v.and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|s| (path.to_string(), s.to_string()))
        })
        .collect()
}

/// Tag refs the actions and the slider of a config name (path, ref).
pub fn action_tag_refs(config: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(Value::Array(a)) = config.get("actions") {
        for (i, x) in a.iter().enumerate() {
            if matches!(x.get("do").and_then(Value::as_str), Some("write" | "input"))
                && let Some(t) = x
                    .get("tag")
                    .and_then(Value::as_str)
                    .filter(|t| !t.is_empty())
            {
                out.push((format!("config.actions[{i}].tag"), t.to_string()));
            }
        }
    }
    if let Some(t) = config
        .get("slider")
        .and_then(|s| s.get("tag"))
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
    {
        out.push(("config.slider.tag".into(), t.to_string()));
    }
    out
}

/// Screens the actions open, toggle or close (path, screen id).
pub fn action_screens(config: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(Value::Array(a)) = config.get("actions") {
        for (i, x) in a.iter().enumerate() {
            if matches!(
                x.get("do").and_then(Value::as_str),
                Some("open" | "toggle" | "close")
            ) && let Some(s) = x
                .get("screen")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                out.push((format!("config.actions[{i}].screen"), s.to_string()));
            }
        }
    }
    out
}

/// Scripts the actions run (path, script name).
pub fn action_scripts(config: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(Value::Array(a)) = config.get("actions") {
        for (i, x) in a.iter().enumerate() {
            if x.get("do").and_then(Value::as_str) == Some("script")
                && let Some(s) = x
                    .get("script")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            {
                out.push((format!("config.actions[{i}].script"), s.to_string()));
            }
        }
    }
    out
}

/// Rewrite the tag refs of actions and the slider. True when changed.
pub fn rewrite_action_refs(config: &mut Value, f: &dyn Fn(&str) -> Option<String>) -> bool {
    let mut changed = false;
    let mut fix = |slot: Option<&mut Value>| {
        if let Some(t) = slot
            && let Some(new) = t.as_str().and_then(|old| f(old).filter(|n| n != old))
        {
            *t = Value::String(new);
            changed = true;
        }
    };
    if let Some(Value::Array(a)) = config.get_mut("actions") {
        for x in a.iter_mut() {
            if matches!(x.get("do").and_then(Value::as_str), Some("write" | "input")) {
                fix(x.get_mut("tag"));
            }
        }
    }
    if let Some(s) = config.get_mut("slider") {
        fix(s.get_mut("tag"));
    }
    changed
}

/// The action a click runs: `actions[index]` of a config, when it is a script action.
pub fn script_action(config: &Value, index: usize) -> Option<(String, Option<u64>, bool)> {
    let a = config.get("actions")?.as_array()?.get(index)?;
    if a.get("do").and_then(Value::as_str) != Some("script") {
        return None;
    }
    let script = a.get("script")?.as_str()?.to_string();
    let prompt = a
        .get("prompt")
        .and_then(Value::as_str)
        .is_some_and(|p| !p.is_empty());
    let max = a.get("maxLength").and_then(Value::as_u64);
    Some((script, max, prompt))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msgs(t: &str, c: Value) -> Vec<String> {
        check_widget("w", t, &c, (100.0, 100.0))
            .into_iter()
            .map(|p| format!("{}: {}", p.path, p.message))
            .collect()
    }

    #[test]
    fn scene_rows_are_checked() {
        assert!(
            msgs(
                "model3d",
                json!({"model": "tank", "bottom": "cone", "h": 6})
            )
            .is_empty()
        );
        assert_eq!(
            msgs("model3d", json!({"model": "spaceship"})).len(),
            1,
            "unknown model"
        );
        assert!(!msgs("model3d", json!({"h": "tall"})).is_empty());
        assert!(msgs("pipe3d", json!({"points": [[0, 1, 0], [4, 1, 0]]})).is_empty());
        assert!(!msgs("pipe3d", json!({"points": [[0, 1]]})).is_empty());
        assert!(!msgs("pipe3d", json!({})).is_empty());
        assert!(
            msgs(
                "area3d",
                json!({"camera": {"pos": [1, 2, 3], "target": [0, 0, 0]}})
            )
            .is_empty()
        );
        assert!(!msgs("area3d", json!({"camera": {"pos": [1, 2]}})).is_empty());
        let screen = |c: Value| check_widget("__screen", "screen", &c, (1920.0, 1080.0));
        assert!(screen(json!({"kind": "replace", "view": "3d"})).is_empty());
        assert_eq!(screen(json!({"view": "4d"})).len(), 1);
        assert_eq!(screen(json!({"scene3d": {"area": "x"}})).len(), 1);
        assert_eq!(
            scene_screens("area3d", &json!({"screen": "crystallisers"})),
            vec![("config.screen".to_string(), "crystallisers".to_string())]
        );
        assert_eq!(
            scene_screens("screen", &json!({"scene3d": {"screen": "frac_3d"}}))[0].1,
            "frac_3d"
        );
    }

    #[test]
    fn well_formed_parts_pass() {
        assert!(msgs("shape", json!({"shape": "rect", "fill": "#ccc", "stroke": "none", "strokeWidth": 2, "dash": "dash"})).is_empty());
        assert!(
            msgs(
                "shape",
                json!({"shape": "polyline", "points": [[0, 0], [10, 5.5]]})
            )
            .is_empty()
        );
        assert!(msgs("text", json!({"text": "A", "fontWeight": "bold", "align": "right", "valign": "top", "fontSize": 12})).is_empty());
        assert!(
            msgs(
                "image",
                json!({"image": "ab".repeat(32), "fit": "contain", "smooth": false})
            )
            .is_empty()
        );
        assert!(msgs("image", json!({"image": "data:image/png;base64,iVBOR"})).is_empty());
        assert!(
            check_widget(
                SCREEN_ROW_ID,
                "screen",
                &json!({"kind": "popup", "modal": true}),
                (640.0, 480.0)
            )
            .is_empty()
        );
        assert!(
            msgs(
                "gauge",
                json!({"blink": true, "blinkSpeed": "fast", "offsetX": 3, "actions": [
            {"do": "open", "screen": "s", "as": "popup", "x": 10},
            {"do": "close"},
            {"do": "write", "tag": "d/t", "mode": "value", "value": 5},
            {"do": "input", "tag": "d/t", "min": 0, "max": 10},
            {"do": "script", "script": "reset", "prompt": "Why?", "maxLength": 80},
        ], "slider": {"tag": "d/t", "axis": "y", "min": 0, "max": 10, "travel": -100}})
            )
            .is_empty()
        );
    }

    #[test]
    fn mistakes_are_named() {
        assert_eq!(
            msgs("shape", json!({"shape": "star"})),
            vec![
                "config.shape: \"star\" is not one of rect, round_rect, ellipse, line, polyline, polygon"
            ]
        );
        assert_eq!(
            msgs(
                "shape",
                json!({"shape": "polygon", "points": [[0, 0], [1, 1]]})
            ),
            vec!["config.points: a polygon needs at least 3 points"]
        );
        assert_eq!(
            msgs("shape", json!({"shape": "line"})),
            vec!["config.points: a line needs `points`: a list of [x, y]"]
        );
        assert_eq!(
            msgs(
                "shape",
                json!({"shape": "line", "points": [[0, 0], [1, "x"]]})
            ),
            vec!["config.points[1]: a point is [x, y] with two numbers"]
        );
        assert_eq!(
            msgs("text", json!({"fontWeight": "heavy", "italic": "yes"})).len(),
            2
        );
        assert_eq!(
            msgs(
                "image",
                json!({"image": "data:image/svg+xml;base64,PHN2Zz4="})
            )
            .len(),
            1
        );
        assert_eq!(
            msgs("image", json!({"image": "http://example.com/a.png"})).len(),
            1
        );
        assert_eq!(
            msgs("label", json!({"actions": [{"do": "launch"}]})),
            vec![
                "config.actions[0].do: 'launch' is not one of open, close, toggle, write, input, script"
            ]
        );
        assert_eq!(
            msgs(
                "label",
                json!({"actions": [{"do": "write", "tag": "a/b", "mode": "value"}]})
            ),
            vec!["config.actions[0].value: a value write needs `value`"]
        );
        assert_eq!(
            msgs(
                "label",
                json!({"actions": [{"do": "input", "tag": "a/b", "min": 5, "max": 1}]})
            ),
            vec!["config.actions[0]: min is above max"]
        );
        assert_eq!(
            msgs("label", json!({"slider": {"tag": "", "axis": "z"}})).len(),
            2
        );
        assert_eq!(
            check_widget("x", "screen", &json!({"kind": "window"}), (10.0, 10.0)).len(),
            3
        );
    }

    #[test]
    fn refs_screens_scripts_and_rename() {
        let mut c = json!({"actions": [
            {"do": "write", "tag": "p/run", "mode": "set"}, {"do": "open", "screen": "pump"},
            {"do": "script", "script": "reset"}, {"do": "input", "tag": "p/sp"}, {"do": "close", "screen": "pump"},
        ], "slider": {"tag": "p/pos"}});
        assert_eq!(
            action_tag_refs(&c)
                .into_iter()
                .map(|x| x.1)
                .collect::<Vec<_>>(),
            ["p/run", "p/sp", "p/pos"]
        );
        assert_eq!(
            action_screens(&c)
                .into_iter()
                .map(|x| x.1)
                .collect::<Vec<_>>(),
            ["pump", "pump"]
        );
        assert_eq!(
            action_scripts(&c),
            vec![("config.actions[2].script".to_string(), "reset".to_string())]
        );
        assert!(rewrite_action_refs(&mut c, &|r| (r == "p/run"
            || r == "p/pos")
            .then(|| format!("q{}", &r[1..]))));
        assert_eq!(
            action_tag_refs(&c)
                .into_iter()
                .map(|x| x.1)
                .collect::<Vec<_>>(),
            ["q/run", "p/sp", "q/pos"]
        );
        assert!(!rewrite_action_refs(&mut c, &|_| None));
        assert_eq!(script_action(&c, 2), Some(("reset".into(), None, false)));
        assert_eq!(script_action(&c, 0), None);
        assert_eq!(script_action(&c, 9), None);
    }

    #[test]
    fn image_ids() {
        assert_eq!(
            image_id(&json!({"image": "AB".repeat(32)})),
            Some("ab".repeat(32))
        );
        assert_eq!(
            image_id(&json!({"image": "data:image/png;base64,xx"})),
            None
        );
        assert_eq!(image_id(&json!({})), None);
    }

    /// The enumerations above are the client's (parts.ts, screen.ts, actions.ts).
    #[test]
    fn lists_match_the_client() {
        let read = |p: &str| {
            std::fs::read_to_string(format!(
                "{}/client/src/scada2/{p}",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap()
        };
        let list = |src: &str, name: &str| -> Vec<String> {
            let start = src
                .find(&format!("export const {name}"))
                .unwrap_or_else(|| panic!("{name}"));
            let rest = &src[start..];
            let open = rest.find("= [").unwrap() + 2;
            let close = rest[open..].find(']').unwrap() + open;
            rest[open + 1..close]
                .split(',')
                .map(|s| s.trim().trim_matches('\'').to_string())
                .filter(|s| !s.is_empty())
                .collect()
        };
        let scene = read("scene3d.ts");
        assert_eq!(list(&scene, "SCREEN_VIEWS"), SCREEN_VIEWS);
        assert_eq!(list(&scene, "SCENE_ROW_TYPES"), SCENE_ROW_TYPES);
        assert_eq!(list(&scene, "MODEL_KINDS"), MODEL_KINDS);
        assert_eq!(list(&scene, "TANK_BOTTOMS"), TANK_BOTTOMS);
        let parts = read("parts.ts");
        assert_eq!(list(&parts, "SHAPE_KINDS"), SHAPE_KINDS);
        assert_eq!(list(&parts, "DASHES"), DASHES);
        assert_eq!(list(&parts, "FILL_DIRECTIONS"), FILL_DIRECTIONS);
        assert_eq!(list(&parts, "TEXT_ALIGNS"), TEXT_ALIGNS);
        assert_eq!(list(&parts, "TEXT_VALIGNS"), TEXT_VALIGNS);
        assert_eq!(list(&parts, "FONT_WEIGHTS"), FONT_WEIGHTS);
        assert_eq!(list(&parts, "IMAGE_FITS"), IMAGE_FITS);
        assert_eq!(list(&parts, "BLINK_SPEEDS"), BLINK_SPEEDS);
        let screen = read("screen.ts");
        assert_eq!(list(&screen, "SCREEN_KINDS"), SCREEN_KINDS);
        assert_eq!(list(&screen, "SCREEN_SCALES"), SCREEN_SCALES);
        let actions = read("actions.ts");
        assert_eq!(list(&actions, "ACTION_KINDS"), ACTION_KINDS);
        assert_eq!(list(&actions, "OPEN_AS"), OPEN_AS);
        assert_eq!(list(&actions, "WRITE_MODES"), WRITE_MODES);
    }
}
