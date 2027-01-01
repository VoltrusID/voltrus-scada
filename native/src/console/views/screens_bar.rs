//! The bar under the navbar on the Screens pages: the site's screens as
//! tabs, the switch between their two views (cards and drawing) and the
//! page's own controls. The dashboard and the mimic both draw it, so going
//! from one view to the other moves nothing.
//!
//! Tabs that do not fit go under "N more"; the open screen always keeps its
//! tab ([`fit`]). The room is measured where the tabs were last drawn.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, ElementId, FontWeight, SharedString, Window, canvas, div, px,
};
use voltrus_scada_native::screens::OVERVIEW;
use vt_ui::Icon;
use vt_ui::components::{Segment, kbd, segmented};
use vt_ui::theme::*;

use super::navbar::measure;
use super::{ListKeys, focus_ring, keyboard_list};
use crate::console::overlay::{Align, Anchor, Overlay};
use crate::console::pages::Page;
use crate::console::screens::Screens;
use crate::console::store::Status;
use crate::console::{Console, views};

pub(crate) const HEIGHT: f32 = 60.0;
/// The menu of the screens without a tab, and its keyboard list.
pub(crate) const MENU: &str = "screens-more";
/// Between two tabs.
const GAP: f32 = 28.0;
/// Room the "N more" button needs, with the gap before it.
const MORE: f32 = 84.0 + GAP;
/// Screens the plain digit keys reach.
const DIGITS: usize = 9;

/// Shows screen `id` on the page that drew the bar.
type Switch = fn(&mut Console, &str, &mut Window, &mut Context<Console>);

#[derive(Default)]
struct State {
    /// The width the tabs had at the last draw; 0 before the first.
    room: Rc<Cell<f32>>,
    more: Anchor,
    /// The screens under "N more", by position, and who shows them.
    hidden: Vec<usize>,
    switch: Option<Switch>,
}

/// Which tabs fit in `room`, by position. They keep their order, and the
/// open one always stays: when it would not fit, the last before it make
/// way.
fn fit(widths: &[f32], open: usize, room: f32) -> BTreeSet<usize> {
    let all = widths.iter().sum::<f32>() + GAP * widths.len().saturating_sub(1) as f32;
    if all <= room {
        return (0..widths.len()).collect();
    }
    let mut left = room - MORE - widths.get(open).map_or(0.0, |width| width + GAP);
    let mut shown: BTreeSet<usize> = (open < widths.len()).then_some(open).into_iter().collect();
    for (at, width) in widths.iter().enumerate().filter(|(at, _)| *at != open) {
        left -= width + GAP;
        if left < 0.0 {
            break;
        }
        shown.insert(at);
    }
    shown
}

/// The ids of the screens with a tab; the Designer lists the overlays and
/// popups too, so they can be drawn.
pub(crate) fn ids(console: &Console) -> Vec<String> {
    console.state_ref::<Screens>().map_or_else(
        || vec![OVERVIEW.to_owned()],
        |screens| {
            if console.page == Page::Mimic && views::mimic::editor::editing(console) {
                screens.ids()
            } else {
                screens.tabs()
            }
        },
    )
}

/// The screens' ids and names as the tabs show them.
fn screens(console: &Console) -> (Vec<String>, Vec<String>) {
    console.state_ref::<Screens>().map_or_else(
        || (vec![OVERVIEW.to_owned()], vec!["Overview".to_owned()]),
        |screens| {
            let ids = ids(console);
            let names = ids.iter().map(|id| screens.name(id)).collect();
            (ids, names)
        },
    )
}

fn active(console: &Console) -> String {
    console
        .state_ref::<Screens>()
        .map_or_else(|| OVERVIEW.to_owned(), |screens| screens.active.clone())
}

pub(crate) struct Bar {
    pub page: Page,
    pub switch: Switch,
    /// Beside the open screen's tab (rename and delete while editing).
    pub beside_open: Vec<AnyElement>,
    /// After the tabs (a new screen while editing).
    pub after: Option<AnyElement>,
    /// Hides the switch between the views (editing keeps to one).
    pub one_view: bool,
    /// At the right, after the view switch.
    pub controls: Vec<AnyElement>,
}

pub(crate) fn render(
    console: &mut Console,
    bar: Bar,
    window: &mut Window,
    cx: &mut Context<Console>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let (ids, names) = screens(console);
    let open = active(console);
    let open_at = ids.iter().position(|id| *id == open).unwrap_or(0);
    // As wide as the bold, open tab, so opening one moves nothing.
    let widths: Vec<f32> = names
        .iter()
        .map(|name| measure(window, name, FONT_BODY, SANS, FontWeight::SEMIBOLD))
        .collect();
    let state = console.state::<State>();
    let room = match state.room.get() {
        width if width > 0.0 => width,
        _ => f32::from(window.viewport_size().width) * 0.6,
    };
    let extras = if bar.beside_open.is_empty() {
        0.0
    } else {
        70.0
    } + if bar.after.is_some() { 60.0 } else { 0.0 };
    let shown = fit(&widths, open_at, room - extras);
    state.hidden = (0..ids.len()).filter(|at| !shown.contains(at)).collect();
    state.switch = Some(bar.switch);
    let hidden = state.hidden.len();
    let measured = state.room.clone();
    let anchor = state.more.clone();
    let view = window.current_view();

    let mut beside = Some(bar.beside_open);
    let mut tabs: Vec<AnyElement> = Vec::new();
    for at in shown {
        tabs.push(tab(
            at,
            &ids[at],
            &names[at],
            widths[at],
            at == open_at,
            bar.switch,
            &theme,
            cx,
        ));
        if at == open_at {
            tabs.extend(beside.take().unwrap_or_default());
        }
    }

    let segment = |label: &'static str, page: Page, cx: &mut Context<Console>| {
        Segment::new(
            label,
            bar.page == page,
            cx.listener(move |console, _, window, cx| console.show(page, window, cx)),
        )
    };
    let views = (!bar.one_view).then(|| {
        let cards = segment("Cards", Page::Dashboard, cx);
        let drawing = segment("Drawing", Page::Mimic, cx);
        segmented("screens-view", vec![cards, drawing], cx)
    });

    div()
        .debug_selector(|| "screens-bar".into())
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_6)
        .h(px(HEIGHT))
        .px(SPACE_9)
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .relative()
                .flex()
                .flex_1()
                .h_full()
                .min_w_0()
                .overflow_hidden()
                .items_center()
                .gap(px(GAP))
                .child(
                    canvas(
                        move |bounds, _, cx| {
                            let width = f32::from(bounds.size.width);
                            if (measured.replace(width) - width).abs() > 0.5 {
                                cx.defer(move |cx: &mut App| cx.notify(view));
                            }
                        },
                        |_, (), _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
                .children(tabs)
                .when(hidden > 0, |this| {
                    this.child(more_button(
                        hidden,
                        console.overlay_is(MENU),
                        anchor,
                        &theme,
                        cx,
                    ))
                })
                .children(bar.after),
        )
        .children(views)
        .children(bar.controls)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn tab(
    at: usize,
    id: &str,
    name: &str,
    width: f32,
    open: bool,
    switch: Switch,
    theme: &Theme,
    cx: &mut Context<Console>,
) -> AnyElement {
    let target = id.to_owned();
    let (fg, accent) = (theme.fg, theme.accent);
    div()
        .id(ElementId::NamedInteger(
            "screen-tab".into(),
            u64::try_from(at).unwrap_or(0),
        ))
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .h_full()
        .w(px(width))
        .cursor_pointer()
        .tab_index(0)
        .whitespace_nowrap()
        .text_size(FONT_BODY)
        .font_weight(if open {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if open { theme.fg } else { theme.fg_muted })
        .hover(move |style| style.text_color(fg))
        .focus(move |style| style.text_color(accent))
        .on_click(cx.listener(move |console, _, window, cx| switch(console, &target, window, cx)))
        .child(SharedString::from(name.to_owned()))
        .when(open, |this| {
            this.child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .w_full()
                    .h(px(3.0))
                    .rounded_full()
                    .bg(theme.accent),
            )
        })
        .into_any_element()
}

fn more_button(
    hidden: usize,
    open: bool,
    anchor: Anchor,
    theme: &Theme,
    cx: &mut Context<Console>,
) -> AnyElement {
    let (fg, accent) = (theme.fg, theme.accent);
    div()
        .relative()
        .flex_none()
        .child(
            div()
                .id("screens-more")
                .flex()
                .items_center()
                .gap(SPACE_2)
                .h(CONTROL_MD)
                .cursor_pointer()
                .tab_index(0)
                .whitespace_nowrap()
                .font_weight(FontWeight::MEDIUM)
                .text_color(if open { theme.fg } else { theme.fg_muted })
                .hover(move |style| style.text_color(fg))
                .focus(move |style| style.text_color(accent))
                .on_click(cx.listener(|console, _, window, cx| open_menu(console, window, cx)))
                .child(format!("{hidden} more"))
                .child(vt_ui::icon(Icon::ChevronDown, ICON_SM, theme.fg_dim)),
        )
        .child(
            canvas(
                move |bounds, _, _| anchor.set(Some(bounds)),
                |_, (), _, _| {},
            )
            .absolute()
            .size_full(),
        )
        .into_any_element()
}

fn open_menu(console: &mut Console, window: &mut Window, cx: &mut Context<Console>) {
    let anchor = console.state::<State>().more.clone();
    let overlay = Overlay::popover(MENU, px(260.0), anchor, Align::Left, menu, cx);
    console.open_overlay(overlay, window, cx);
    let nav = console.list(MENU, cx);
    nav.cursor = Some(0);
    nav.reveal(0);
    window.focus(&nav.focus);
}

fn pick(
    console: &mut Console,
    row: usize,
    _: bool,
    window: &mut Window,
    cx: &mut Context<Console>,
) {
    let state = console.state::<State>();
    let (Some(at), Some(switch)) = (state.hidden.get(row).copied(), state.switch) else {
        return;
    };
    let (ids, _) = screens(console);
    console.close_overlay(window, cx);
    if let Some(id) = ids.get(at) {
        switch(console, id, window, cx);
    }
}

fn menu(console: &mut Console, window: &mut Window, cx: &mut Context<Console>) -> AnyElement {
    let theme = theme(cx).clone();
    let hidden = console.state::<State>().hidden.clone();
    let (_, names) = screens(console);
    let digits = console.page == Page::Dashboard;
    let keys = ListKeys {
        id: MENU,
        on_move: None,
        on_activate: pick,
    };
    let list = keyboard_list(keys, hidden.len(), hidden.len(), console, cx);
    let nav = console.list(MENU, cx);
    let (cursor, rows_scroll) = (nav.cursor, nav.rows.clone());
    let focused = nav.focus.is_focused(window);
    let rows: Vec<AnyElement> = hidden
        .iter()
        .enumerate()
        .map(|(row, at)| {
            let hover = theme.hover;
            div()
                .id(("screens-more-row", row))
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .gap(SPACE_4)
                .h(ROW_HEIGHT)
                .mx(SPACE_3)
                .px(SPACE_5)
                .rounded(RADIUS_MD)
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(cx.listener(move |console, _, window, cx| {
                    pick(console, row, false, window, cx);
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(names.get(*at).cloned().unwrap_or_default()),
                )
                .when(digits && *at < DIGITS, |this| {
                    this.child(kbd((at + 1).to_string(), cx))
                })
                .when(focused && cursor == Some(row), |this| {
                    this.child(focus_ring(&theme))
                })
                .into_any_element()
        })
        .collect();
    list.min_h_0()
        .flex()
        .flex_col()
        .py(SPACE_3)
        .overflow_y_scroll()
        .track_scroll(&rows_scroll)
        .children(rows)
        .into_any_element()
}

/// The least window height that leaves room for the heading: below it the
/// screen's own content comes first.
const HEADING_FROM: f32 = 760.0;

/// The open screen's name as the page's heading, with how its tags stand;
/// none in a low window.
pub(crate) fn heading(console: &Console, window: &Window, theme: &Theme) -> Option<gpui::Div> {
    if f32::from(window.viewport_size().height) < HEADING_FROM {
        return None;
    }
    let screens = console.state_ref::<Screens>()?;
    let store = &console.store;
    let tags: Vec<_> = screens
        .tag_ids(store, &screens.active)
        .into_iter()
        .filter_map(|id| store.position(id))
        .map(|at| store.tags[at].status)
        .collect();
    let line = summary(&tags);
    Some(
        views::title(screens.name(&screens.active), line, theme)
            .flex_none()
            .px(SPACE_9)
            .pt(SPACE_8)
            .pb(SPACE_6),
    )
}

/// "46 tags. 2 outside their limits, 1 without a value."
fn summary(tags: &[Status]) -> String {
    let count = |wanted: &[Status]| tags.iter().filter(|status| wanted.contains(status)).count();
    let out = count(&[Status::Critical, Status::Warning]);
    let silent = count(&[Status::Offline, Status::Unknown]);
    let all = match tags.len() {
        0 => return "No tags on this screen yet.".to_owned(),
        1 => "1 tag".to_owned(),
        n => format!("{n} tags"),
    };
    match (out, silent) {
        (0, 0) => format!("{all}, all normal."),
        (1, 0) => format!("{all}. 1 is outside its limits."),
        (_, 0) => format!("{all}. {out} are outside their limits."),
        (0, _) => format!("{all}. {silent} without a value."),
        (1, _) => format!("{all}. 1 is outside its limits, {silent} without a value."),
        _ => format!("{all}. {out} are outside their limits, {silent} without a value."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_says_how_the_tags_stand() {
        use Status::{Critical, Normal, Offline, Warning};
        assert_eq!(summary(&[]), "No tags on this screen yet.");
        assert_eq!(summary(&[Normal]), "1 tag, all normal.");
        assert_eq!(
            summary(&[Normal, Warning, Critical]),
            "3 tags. 2 are outside their limits."
        );
        assert_eq!(
            summary(&[Warning, Offline]),
            "2 tags. 1 is outside its limits, 1 without a value."
        );
    }

    #[test]
    fn all_tabs_show_when_they_fit() {
        let widths = [60.0, 80.0, 40.0];
        assert_eq!(fit(&widths, 1, 60.0 + 80.0 + 40.0 + 2.0 * GAP).len(), 3);
        assert!(fit(&[], 0, 100.0).is_empty());
    }

    #[test]
    fn the_open_tab_stays_and_the_rest_keep_their_order() {
        let widths = [60.0; 10];
        let shown = fit(&widths, 9, 500.0);
        assert!(shown.contains(&9), "the open one keeps its tab: {shown:?}");
        let before: Vec<usize> = shown.iter().copied().filter(|at| *at != 9).collect();
        assert_eq!(before, (0..before.len()).collect::<Vec<_>>());
        let used = shown.len() as f32 * (60.0 + GAP) + MORE;
        assert!(used <= 500.0 + GAP, "{used}");
        // However narrow, never nothing.
        assert_eq!(fit(&widths, 3, 10.0), BTreeSet::from([3]));
    }
}
