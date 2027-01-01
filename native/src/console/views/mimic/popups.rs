//! Clicks on a screen's parts and the overlay and popup screens they open
//! (`ScreenHost.tsx`), drawn over the drawing on its stage, in its units, so
//! they scale with it; the newest is on top. A new main screen closes them.
//!
//! Opening and closing screens is all a click does here: a part that writes
//! a tag or runs a script says so and does nothing (those need the web
//! client; equipment faceplates command from here as before).

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Context, Window};
use voltrus_scada_native::designer::{self, BoundCache};
use voltrus_scada_native::mimic::parts::{self, Action, OpenAs, ScreenKind, Settings};
use voltrus_scada_native::mimic::{Layout, Widget, WidgetKind};

use super::paint::{Align, Canvas, Hmi, Line, Shape, Text, Xf, fade};
use super::scene::Item;
use super::{Loaded, State, Wire, active, paint_item, paint_wire, switch_screen};
use crate::console::Console;
use crate::console::screens::Screens;

/// The title bar's height, in stage pixels.
const TITLE: f64 = 28.0;
/// The size of the note about a screen that did not load.
const NOTE: (f64, f64) = (360.0, 80.0);

/// An overlay or popup that is open.
pub(super) struct Popup {
    pub screen: String,
    how: OpenAs,
    /// Where the action opens it, else where the screen says.
    at: (Option<f64>, Option<f64>),
    /// Its own: part ids are unique only within a screen.
    pub bound: RefCell<BoundCache>,
}

/// A part, in an open popup (its screen) or on the main screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Spot {
    pub popup: Option<String>,
    pub id: String,
}

/// What a click does at a point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Target {
    /// Opens the widget's faceplate.
    Faceplate(String),
    /// Runs the part's actions.
    Act(Spot),
    /// Closes that popup (its close button, or a click beside it).
    Close {
        popup: String,
        button: bool,
    },
    /// Stays in a popup, or is stopped by one.
    Blocked,
    Nothing,
}

impl Target {
    /// What the pointer shows it can click.
    pub fn spot(&self) -> Option<Spot> {
        match self {
            Self::Faceplate(id) => Some(Spot {
                popup: None,
                id: id.clone(),
            }),
            Self::Act(spot) => Some(spot.clone()),
            Self::Close {
                popup,
                button: true,
            } => Some(Spot {
                popup: Some(popup.clone()),
                id: String::new(),
            }),
            _ => None,
        }
    }
}

/// Where an open popup is on the main stage and what its settings are.
struct Place {
    x: f64,
    y: f64,
    settings: Settings,
}

impl Place {
    fn title(&self) -> f64 {
        if self.settings.title_bar { TITLE } else { 0.0 }
    }

    fn contains(&self, x: f64, y: f64) -> bool {
        let (w, h) = self.settings.size;
        x >= self.x && x <= self.x + w && y >= self.y - self.title() && y <= self.y + h
    }

    fn on_close(&self, x: f64, y: f64) -> bool {
        self.settings.title_bar && y < self.y && x >= self.x + self.settings.size.0 - TITLE
    }
}

/// The place of an open popup; `None` while its screen loads (an `auto`
/// one's kind is known only then).
fn place(popup: &Popup, loaded: Option<&Loaded>, stage: (f64, f64)) -> Option<Place> {
    let settings = match loaded? {
        Loaded::Loading => return None,
        Loaded::Ready(layout) => layout.settings().unwrap_or_default(),
        Loaded::Failed(_) => {
            let title = popup.screen.clone();
            return Some(Place {
                x: (stage.0 - NOTE.0) / 2.0,
                y: (stage.1 - NOTE.1) / 2.0,
                settings: Settings {
                    kind: ScreenKind::Popup,
                    size: NOTE,
                    title,
                    ..Settings::default()
                },
            });
        }
    };
    if popup.how == OpenAs::Auto && settings.kind == ScreenKind::Replace {
        return None;
    }
    // Only a popup stops clicks beside it.
    let popup_kind = match popup.how {
        OpenAs::Overlay => false,
        OpenAs::Popup => true,
        _ => settings.kind == ScreenKind::Popup,
    };
    Some(Place {
        x: popup.at.0.unwrap_or(settings.at.0),
        y: popup.at.1.unwrap_or(settings.at.1),
        settings: Settings {
            modal: settings.modal && popup_kind,
            close_on_outside: settings.close_on_outside && popup_kind && !settings.modal,
            ..settings
        },
    })
}

/// The size of a screen's stage: its design size.
pub(super) fn stage_size(layout: &Layout) -> (f64, f64) {
    layout.settings().unwrap_or_default().size
}

/// The topmost widget at `(x, y)` that takes the click. Drawing parts
/// without actions let it through to what is under them.
fn hit_widget(
    layout: &Layout,
    (x, y): (f64, f64),
    bound: &dyn Fn(&Widget) -> Option<Widget>,
) -> Option<(String, bool)> {
    for widget in layout.widgets.iter().rev() {
        if !widget.contains(x, y) || widget.kind == WidgetKind::Area || widget.is_screen_settings()
        {
            continue;
        }
        let acts = parts::has_actions(widget);
        if widget.kind.is_part() && !acts {
            continue;
        }
        let live = bound(widget);
        let live = live.as_ref().unwrap_or(widget);
        if !designer::visible(live) {
            continue;
        }
        if acts {
            return (!parts::disabled(live)).then(|| (widget.id.clone(), true));
        }
        let faceplate = widget.kind.has_faceplate() && widget.tag().is_some();
        return faceplate.then(|| (widget.id.clone(), false));
    }
    None
}

/// What a click at the stage point `(x, y)` does.
pub(super) fn hit(console: &Console, x: f64, y: f64) -> Target {
    let Some(state) = console.state_ref::<State>() else {
        return Target::Nothing;
    };
    let Some(Loaded::Ready(main)) = state.layouts.get(&active(console)) else {
        return Target::Nothing;
    };
    let read = |reference: &str| console.store.read_ref(reference);
    let bound = |widget: &Widget| designer::bound(widget, &read, &mut state.exprs.borrow_mut());
    let stage = stage_size(main);
    for popup in state.popups.iter().rev() {
        let loaded = state.layouts.get(&popup.screen);
        let Some(place) = place(popup, loaded, stage) else {
            continue;
        };
        let close = |button: bool| Target::Close {
            popup: popup.screen.clone(),
            button,
        };
        if place.contains(x, y) {
            if place.on_close(x, y) {
                return close(true);
            }
            let Some(Loaded::Ready(layout)) = loaded else {
                return Target::Blocked;
            };
            let local = (x - place.x, y - place.y);
            return match hit_widget(layout, local, &bound) {
                // Faceplates open from the main screen only.
                Some((id, true)) => Target::Act(Spot {
                    popup: Some(popup.screen.clone()),
                    id,
                }),
                _ => Target::Blocked,
            };
        }
        if place.settings.modal {
            return Target::Blocked;
        }
        if place.settings.close_on_outside {
            return close(false);
        }
    }
    match hit_widget(main, (x, y), &bound) {
        Some((id, true)) => Target::Act(Spot { popup: None, id }),
        Some((id, false)) => Target::Faceplate(id),
        None => Target::Nothing,
    }
}

/// What Enter does on the main screen's part `id`.
pub(super) fn at_cursor(console: &Console, id: &str) -> Target {
    let Some(state) = console.state_ref::<State>() else {
        return Target::Blocked;
    };
    let Some(Loaded::Ready(layout)) = state.layouts.get(&active(console)) else {
        return Target::Blocked;
    };
    let Some(widget) = layout.widget(id) else {
        return Target::Blocked;
    };
    let read = |reference: &str| console.store.read_ref(reference);
    let live = designer::bound(widget, &read, &mut state.exprs.borrow_mut());
    let live = live.as_ref().unwrap_or(widget);
    if designer::visible(live) && !parts::disabled(live) {
        Target::Act(Spot {
            popup: None,
            id: id.to_owned(),
        })
    } else {
        Target::Blocked
    }
}

/// Close popup `screen`.
pub(super) fn close(state: &mut State, screen: &str) {
    state.popups.retain(|popup| popup.screen != screen);
}

/// Run a part's actions.
pub(super) fn act(
    console: &mut Console,
    spot: &Spot,
    window: &mut Window,
    cx: &mut Context<Console>,
) {
    let screen = spot.popup.clone().unwrap_or_else(|| active(console));
    let Some(Loaded::Ready(layout)) = console.state::<State>().layouts.get(&screen) else {
        return;
    };
    let Some(widget) = layout.widget(&spot.id) else {
        return;
    };
    let actions = parts::actions(widget);
    if actions.contains(&Action::Operate) {
        // All or nothing: no popup closes as if the command had been sent.
        console.show_toast(
            "This button operates the plant. Use it in the web client.",
            true,
            cx,
        );
        return;
    }
    for action in actions {
        match action {
            Action::Open {
                screen,
                how,
                at,
                toggle,
            } => {
                let state = console.state::<State>();
                if toggle && state.popups.iter().any(|popup| popup.screen == screen) {
                    close(state, &screen);
                    continue;
                }
                open(console, screen, how, at, window, cx);
            }
            Action::Close { screen } => {
                if let Some(screen) = screen.or_else(|| spot.popup.clone()) {
                    close(console.state::<State>(), &screen);
                }
            }
            Action::Operate => {}
        }
    }
    cx.notify();
}

fn open(
    console: &mut Console,
    screen: String,
    how: OpenAs,
    at: (Option<f64>, Option<f64>),
    window: &mut Window,
    cx: &mut Context<Console>,
) {
    let known = console
        .state_ref::<Screens>()
        .is_none_or(|screens| !screens.listed || screens.ids().contains(&screen));
    if !known {
        console.show_toast(format!("There is no screen “{screen}”"), true, cx);
        return;
    }
    if how == OpenAs::Replace {
        switch_screen(console, &screen, window, cx);
        return;
    }
    let state = console.state::<State>();
    if matches!(state.layouts.get(&screen), Some(Loaded::Failed(_))) {
        super::forget(console, &screen);
    }
    let state = console.state::<State>();
    close(state, &screen);
    state.popups.push(Popup {
        screen: screen.clone(),
        how,
        at,
        bound: RefCell::new(BoundCache::default()),
    });
    super::fetch(console, &screen, true);
}

/// An `auto` action's screen that turned out to be a main screen: the one to
/// go to.
pub(super) fn to_navigate(state: &State) -> Option<String> {
    let popup = state.popups.iter().find(|popup| {
        popup.how == OpenAs::Auto
            && matches!(state.layouts.get(&popup.screen), Some(Loaded::Ready(layout))
                if layout.settings().unwrap_or_default().kind == ScreenKind::Replace)
    })?;
    Some(popup.screen.clone())
}

/// The layouts of the popups on show.
pub(super) fn layouts(state: &State) -> impl Iterator<Item = &Rc<Layout>> {
    state
        .popups
        .iter()
        .filter_map(|popup| match state.layouts.get(&popup.screen) {
            Some(Loaded::Ready(layout)) => Some(layout),
            _ => None,
        })
}

// ── Drawing ───────────────────────────────────────────────────────────────

/// A popup to draw this frame.
pub(super) struct Sheet {
    place: Place,
    /// The palette on its colour.
    hmi: Hmi,
    title: String,
    pub items: Vec<Item>,
    pub wires: Vec<Wire>,
    error: Option<String>,
    /// The pointer is on its close button.
    closing: bool,
}

/// The open popups, prepared for drawing over a stage of size `stage`.
pub(super) fn sheets(console: &Console, hmi: &Hmi, stage: (f64, f64)) -> Vec<Sheet> {
    let Some(state) = console.state_ref::<State>() else {
        return Vec::new();
    };
    state
        .popups
        .iter()
        .filter_map(|popup| {
            let loaded = state.layouts.get(&popup.screen);
            let place = place(popup, loaded, stage)?;
            popup.bound.borrow_mut().frame();
            let here = |id: &str| {
                state
                    .hover
                    .as_ref()
                    .is_some_and(|spot| spot.popup.as_ref() == Some(&popup.screen) && spot.id == id)
            };
            let (items, wires, error) = match loaded {
                Some(Loaded::Ready(layout)) => {
                    let items = layout
                        .widgets
                        .iter()
                        .map(|widget| Item {
                            selected: false,
                            cursor: false,
                            hovered: here(&widget.id),
                            ..super::prepare(console, widget, state, &popup.bound)
                        })
                        .filter(|item| designer::visible(&item.widget))
                        .collect();
                    let wires = super::wires(console, layout, |_| true);
                    (items, wires, None)
                }
                Some(Loaded::Failed(error)) => (Vec::new(), Vec::new(), Some(error.clone())),
                _ => return None,
            };
            let title = if place.settings.title.is_empty() {
                console
                    .state_ref::<Screens>()
                    .map_or_else(|| popup.screen.clone(), |s| s.name(&popup.screen))
            } else {
                place.settings.title.clone()
            };
            Some(Sheet {
                hmi: super::stage_hmi(console, hmi, place.settings.background.as_deref()),
                title,
                items,
                wires,
                error,
                closing: here(""),
                place,
            })
        })
        .collect()
}

#[allow(clippy::cast_possible_truncation)]
pub(super) fn paint(canvas: &mut Canvas<'_>, stage: &Xf, sheet: &Sheet, t: f32) {
    let hmi = *canvas.hmi;
    let place = &sheet.place;
    let (w, h) = (place.settings.size.0 as f32, place.settings.size.1 as f32);
    let title = place.title() as f32;
    if place.settings.modal {
        // Far past the stage, as it may be panned; the page clips it.
        let all = (-20_000.0, -20_000.0, 60_000.0, 60_000.0);
        canvas.rect(stage, all, 0.0, fade(hmi.black, 0.28), None);
    }
    let xf = stage.then(&Xf::translate(place.x as f32, place.y as f32));
    for (grow, alpha) in [(10.0, 0.06), (5.0, 0.08), (2.0, 0.12)] {
        canvas.rect(
            &xf,
            (
                -grow,
                -title - grow + 4.0,
                w + 2.0 * grow,
                h + title + 2.0 * grow,
            ),
            grow,
            fade(hmi.black, alpha),
            None,
        );
    }
    let back = sheet.hmi.stage;
    canvas.rect(&xf, (0.0, -title, w, h + title), 0.0, back, None);
    if title > 0.0 {
        canvas.rect(&xf, (0.0, -title, w, title), 0.0, hmi.surface, None);
        canvas.rect(&xf, (0.0, -1.0, w, 1.0), 0.0, hmi.border, None);
        canvas.text(
            &xf,
            (10.0, -title / 2.0),
            &sheet.title,
            Text::new(13.0, hmi.fg)
                .semibold()
                .align(Align::Start)
                .max_width((w - title - 16.0).max(0.0)),
        );
        let (x, y, arm) = (w - title / 2.0, -title / 2.0, 4.5);
        if sheet.closing {
            let button = (w - title + 2.0, -title + 2.0, title - 4.0, title - 5.0);
            canvas.rect(&xf, button, 4.0, hmi.track, None);
        }
        for (from, to) in [
            ((x - arm, y - arm), (x + arm, y + arm)),
            ((x - arm, y + arm), (x + arm, y - arm)),
        ] {
            let line = Shape::polyline(&[from, to], false);
            canvas.stroke(&xf, &line, hmi.fg, Line::scaled(1.5).round());
        }
    }
    canvas.clip(&xf, (0.0, 0.0, w, h), |canvas| {
        let canvas = &mut Canvas {
            window: &mut *canvas.window,
            cx: &mut *canvas.cx,
            hmi: &sheet.hmi,
            zoom: canvas.zoom,
            alpha: canvas.alpha,
            cache: canvas.cache,
        };
        for wire in &sheet.wires {
            paint_wire(canvas, &xf, wire, t);
        }
        for item in &sheet.items {
            paint_item(canvas, &xf, item, t, false, false);
        }
        if let Some(error) = &sheet.error {
            let style = Text::new(13.0, hmi.danger).max_width(w - 24.0);
            canvas.text(&xf, (w / 2.0, h / 2.0), error, style);
        }
    });
    // Its edge, over what reaches it.
    canvas.rect(
        &xf,
        (0.0, -title, w, h + title),
        0.0,
        fade(hmi.stroke, 0.0),
        Some((hmi.stroke, 1.0)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::testing::Harness;
    use gpui::TestAppContext;
    use serde_json::json;
    use voltrus_scada_native::mimic::{self, EquipmentRow};

    fn row(id: &str, kind: &str, at: [f64; 4], config: &serde_json::Value) -> EquipmentRow {
        EquipmentRow {
            equipment_id: id.into(),
            equipment_type: kind.into(),
            x: at[0],
            y: at[1],
            width: at[2],
            height: at[3],
            config: config.to_string(),
            sensor_bindings: "[]".into(),
            ..EquipmentRow::default()
        }
    }

    fn ready(rows: &[EquipmentRow]) -> Loaded {
        Loaded::Ready(Rc::new(mimic::parse(rows, &[])))
    }

    /// A main screen with a button (under its caption) that opens `cip` and
    /// one that writes; `cip` has a button back to `nh3` and closes.
    fn plant(cx: &mut TestAppContext) -> Harness {
        let mut h = Harness::new(cx);
        h.sign_in("admin");
        h.update(|console, window, cx| {
            console.show(crate::console::Page::Mimic, window, cx);
            let main = active(console);
            let state = console.state::<State>();
            let open = json!({"actions": [{"do": "open", "screen": "cip"}]});
            let write = json!({"actions": [{"do": "write", "tag": "p/run", "mode": "set"}, {"do": "close"}]});
            state.layouts.insert(
                main,
                ready(&[
                    row("open", "shape", [100.0, 100.0, 200.0, 50.0], &open),
                    row("caption", "text", [100.0, 100.0, 200.0, 50.0], &json!({"text": "CIP"})),
                    row("write", "shape", [100.0, 200.0, 200.0, 50.0], &write),
                    row("under", "shape", [1000.0, 500.0, 200.0, 50.0], &open),
                ]),
            );
            let settings = json!({"kind": "popup", "title": "CIP", "closeOnOutside": true});
            state.layouts.insert(
                "cip".into(),
                ready(&[
                    row("__screen", "screen", [900.0, 400.0, 400.0, 300.0], &settings),
                    row("go", "shape", [10.0, 10.0, 80.0, 30.0], &json!({"actions": [{"do": "open", "screen": "nh3"}]})),
                    row("off", "shape", [10.0, 60.0, 80.0, 30.0], &write),
                    row("close", "shape", [10.0, 110.0, 80.0, 30.0], &json!({"actions": [{"do": "close"}]})),
                ]),
            );
            state.layouts.insert("nh3".into(), ready(&[row("a", "shape", [0.0, 0.0, 9.0, 9.0], &json!({}))]));
        });
        h
    }

    fn click(h: &mut Harness, x: f64, y: f64) -> Target {
        let target = h.update(move |console, window, cx| {
            let target = hit(console, x, y);
            super::super::click(console, target.clone(), window, cx);
            target
        });
        h.draw();
        target
    }

    fn open_popups(h: &mut Harness) -> Vec<String> {
        h.update(|console, _, _| {
            let state = console.state::<State>();
            state.popups.iter().map(|p| p.screen.clone()).collect()
        })
    }

    #[gpui::test]
    fn a_button_opens_its_popup_through_its_caption(cx: &mut TestAppContext) {
        let mut h = plant(cx);
        assert!(matches!(click(&mut h, 150.0, 120.0), Target::Act(_)));
        assert_eq!(open_popups(&mut h), ["cip"]);
        // Inside, nothing under it is clicked.
        assert_eq!(click(&mut h, 1050.0, 520.0), Target::Blocked);
        assert_eq!(open_popups(&mut h), ["cip"]);
        // Its own close button, its title bar's, and a click beside it.
        click(&mut h, 920.0, 520.0);
        assert!(open_popups(&mut h).is_empty());
        for at in [(1290.0, 385.0), (500.0, 900.0)] {
            click(&mut h, 150.0, 120.0);
            assert_eq!(open_popups(&mut h), ["cip"]);
            assert!(matches!(click(&mut h, at.0, at.1), Target::Close { .. }));
            assert!(open_popups(&mut h).is_empty());
        }
    }

    #[gpui::test]
    fn a_main_screen_opened_from_a_popup_closes_it(cx: &mut TestAppContext) {
        let mut h = plant(cx);
        click(&mut h, 150.0, 120.0);
        click(&mut h, 920.0, 420.0);
        h.draw();
        h.update(|console, _, _| assert_eq!(active(console), "nh3"));
        assert!(open_popups(&mut h).is_empty());
    }

    #[gpui::test]
    fn a_light_screen_in_a_dark_console_has_dark_ink(cx: &mut TestAppContext) {
        let mut h = Harness::new(cx);
        h.sign_in("admin");
        h.update(|console, _, cx| {
            let hmi = Hmi::new(vt_ui::theme::theme(cx));
            assert!(hmi.dark && hmi.fg.l > 0.5);
            let light = super::super::stage_hmi(console, &hmi, Some("#dcdfe3"));
            assert!(light.fg.l < 0.5 && light.stage.l > 0.8);
            for same in [None, Some("#101214"), Some("nonsense")] {
                let same = super::super::stage_hmi(console, &hmi, same);
                assert!((same.fg.l - hmi.fg.l).abs() < 1e-6);
            }
        });
    }

    #[gpui::test]
    fn a_button_that_writes_does_nothing_here(cx: &mut TestAppContext) {
        let mut h = plant(cx);
        click(&mut h, 150.0, 120.0);
        // Not even its `close`: that would look as if it had been sent.
        click(&mut h, 920.0, 470.0);
        assert_eq!(open_popups(&mut h), ["cip"]);
        h.update(|console, _, _| assert!(!console.toasts.is_empty()));
    }
}
