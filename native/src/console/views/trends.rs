//! Chosen tags on one time axis, over a range the server keeps history for.
//! While the link is live the chart scrolls continuously at the display's
//! rate: the page asks for the next frame only while it is on screen and
//! live, so an idle or hidden Trends page draws nothing.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, Bounds, Context, ElementId, Entity, FontWeight, MouseMoveEvent, Pixels, Window,
    div, px, uniform_list,
};
use voltrus_scada_native::onoff::{Words, is_on_off};
use voltrus_scada_native::runtime::Link;
use voltrus_scada_native::scale::Limits;
use vt_ui::Icon;
use vt_ui::chart::{ChartOptions, Series, trend_chart_with};
use vt_ui::components::{Segment, empty_state, segmented};
use vt_ui::text_input::TextInput;
use vt_ui::theme::*;

use super::{
    ListKeys, focus_ring, keyboard_list, now_ms, page_header, rows_on_screen, status_color,
    tail_row, tail_rows,
};
use crate::console::store::Status;
use crate::console::{Console, RANGES, anim, range_ms};

pub(crate) const PICKER: f32 = 372.0;
/// The picker's keyboard list.
pub(crate) const LIST: &str = "trends";
const PICK_ROW: f32 = 38.0;

/// Where the pointer is over the chart, for the values under it.
#[derive(Default)]
struct State {
    pointer: Option<Pixels>,
    plot: Rc<Cell<Option<Bounds<Pixels>>>>,
}

pub fn on_show(console: &mut Console, window: &mut Window, cx: &mut Context<Console>) {
    console.focus_list(LIST, window, cx);
}

pub fn search(console: &Console) -> Option<Entity<TextInput>> {
    Some(console.inputs.trend_filter.clone())
}

pub fn side_panel(_: &Console) -> Pixels {
    px(PICKER)
}

/// The picker's tags, as store positions, matching its filter; kept by the
/// store, so the chart's frames do not filter every tag again.
fn picks(console: &Console, cx: &gpui::App) -> Rc<[usize]> {
    console
        .store
        .filter(console.inputs.trend_filter.read(cx).value())
}

/// Enter or Space puts the row's tag on the chart or takes it off.
fn toggle_row(
    console: &mut Console,
    row: usize,
    _: bool,
    _: &mut Window,
    cx: &mut Context<Console>,
) {
    if let Some(id) = picks(console, cx)
        .get(row)
        .map(|index| console.store.tags[*index].info.id)
    {
        console.toggle_trend(id, cx);
    }
}

pub fn render(console: &mut Console, window: &mut Window, cx: &mut Context<Console>) -> AnyElement {
    let theme = theme(cx).clone();
    let span = range_ms(console.range);
    let chosen: Vec<usize> = console
        .trend
        .iter()
        .filter_map(|id| console.store.position(*id))
        .collect();
    let live = console.link == Link::Live && !chosen.is_empty();
    // Live: the chart moves on every frame. Otherwise it holds still at the
    // newest sample.
    let now = if live {
        anim::request_frame(window, &console.meter);
        now_ms()
    } else {
        chosen
            .iter()
            .filter_map(|index| console.store.tags[*index].latest())
            .map(|(at, _)| at)
            .reduce(f64::max)
            .unwrap_or_else(now_ms)
    };

    let series: Vec<Series> = chosen
        .iter()
        .enumerate()
        .map(|(position, index)| {
            let tag = &console.store.tags[*index];
            let on_off = is_on_off(&tag.info);
            let (reading, unit) = if on_off && tag.value.is_finite() {
                let words = Words::of(&tag.info.name);
                (words.text(tag.value > 0.5).to_owned(), String::new())
            } else {
                (tag.display(), tag.info.unit.clone())
            };
            let limits = Limits::of(
                tag.info.warn_val,
                tag.info.crit_val,
                &tag.info.source_config,
            );
            Series::new(tag.label.clone(), theme.series(position), tag.chart())
                .on_off(on_off)
                .reading(reading, unit)
                .limits(
                    [
                        (limits.high_warn, theme.warning),
                        (limits.low_warn, theme.warning),
                        (limits.high_crit, theme.danger),
                        (limits.low_crit, theme.danger),
                    ]
                    .into_iter()
                    .filter(|_| !on_off)
                    .filter_map(|(limit, color)| Some((limit?, color)))
                    .collect(),
                )
        })
        .collect();

    let ranges = RANGES
        .into_iter()
        .map(|(range, label)| {
            Segment::new(
                label,
                console.range == range,
                cx.listener(move |console, _, _, cx| console.set_range(range, cx)),
            )
        })
        .collect();

    let chart = if series.is_empty() {
        empty_state(
            Icon::ChartLine,
            "Choose tags to trend",
            "Pick tags on the right (Space toggles the row), or use Add to Trends on a tag's detail.",
            Vec::new(),
            cx,
        )
        .into_any_element()
    } else {
        let state = console.state::<State>();
        let plot = state.plot.clone();
        let cursor = state.pointer.and_then(|x| {
            let at = state.plot.get()?;
            let share = f64::from((x - at.left()) / at.size.width);
            (0.0..=1.0)
                .contains(&share)
                .then_some(now - span + span * share)
        });
        let options = ChartOptions {
            stacked: true,
            cursor,
            plot: Some(plot),
            ..ChartOptions::default()
        };
        div()
            .id("trend-chart")
            .size_full()
            .on_mouse_move(cx.listener(|console, event: &MouseMoveEvent, _, cx| {
                console.state::<State>().pointer = Some(event.position.x);
                cx.notify();
            }))
            .on_hover(cx.listener(|console, over: &bool, _, cx| {
                if !over {
                    console.state::<State>().pointer = None;
                    cx.notify();
                }
            }))
            .child(trend_chart_with(series, now, span, options, cx))
            .into_any_element()
    };

    // The picker: every tag matching its filter, virtualised.
    let rows = picks(console, cx);
    let shown = rows.len();
    let list = keyboard_list(
        ListKeys {
            id: LIST,
            on_move: None,
            on_activate: toggle_row,
        },
        shown,
        rows_on_screen(window, PICK_ROW),
        console,
        cx,
    );
    let nav = console.list(LIST, cx);
    let cursor = nav.cursor;
    let focused = nav.focus.is_focused(window);
    let scroll = nav.scroll.clone();
    let picker =
        uniform_list(
            "trend-picker",
            shown + tail_rows(shown, PICK_ROW),
            cx.processor(
                move |console: &mut Console, range: Range<usize>, _, cx: &mut Context<Console>| {
                    let theme = vt_ui::theme::theme(cx).clone();
                    let chosen: Vec<i64> = console.trend.iter().copied().collect();
                    range
                        .map(|row| {
                            let Some(index) = rows.get(row).copied() else {
                                return tail_row(PICK_ROW);
                            };
                            let tag = &console.store.tags[index];
                            let id = tag.info.id;
                            let position = chosen.iter().position(|chosen| *chosen == id);
                            let hover = theme.hover;
                            let ring = focused && cursor == Some(row);
                            div()
                                .id(ElementId::NamedInteger("pick".into(), id.unsigned_abs()))
                                .relative()
                                .flex()
                                .items_center()
                                .gap(SPACE_4)
                                .h(px(PICK_ROW))
                                .px(SPACE_4)
                                .rounded(RADIUS_MD)
                                .cursor_pointer()
                                .hover(move |style| style.bg(hover))
                                .on_click(cx.listener(move |console, _, _, cx| {
                                    console.list(LIST, cx).select(row);
                                    console.toggle_trend(id, cx);
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .justify_center()
                                        .size(px(18.0))
                                        .rounded(px(5.0))
                                        .border_1()
                                        .map(|this| match position {
                                            Some(position) => {
                                                let color = theme.series(position);
                                                this.bg(color).border_color(color).child(
                                                    vt_ui::icon(Icon::Check, px(12.0), theme.bg),
                                                )
                                            }
                                            None => this.border_color(theme.border_strong),
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(if position.is_some() {
                                            theme.fg
                                        } else {
                                            theme.fg_muted
                                        })
                                        .child(tag.label.clone()),
                                )
                                // Only what is not normal is marked.
                                .when(tag.status != Status::Normal, |this| {
                                    this.child(
                                        div()
                                            .flex_none()
                                            .size(px(7.0))
                                            .rounded_full()
                                            .bg(status_color(tag.status, &theme)),
                                    )
                                })
                                .when(ring, |this| this.child(focus_ring(&theme)))
                                .into_any_element()
                        })
                        .collect::<Vec<_>>()
                },
            ),
        )
        .track_scroll(scroll)
        .px(SPACE_3)
        .size_full();

    let chosen_count = chosen.len();
    let total = console.store.tags.len();
    let title = match span {
        _ if span <= 5.0 * 60_000.0 => "Last 5 minutes",
        _ if span <= 30.0 * 60_000.0 => "Last 30 minutes",
        _ if span <= 60.0 * 60_000.0 => "Last hour",
        _ if span <= 6.0 * 3_600_000.0 => "Last 6 hours",
        _ => "Last 24 hours",
    };
    let count = div()
        .text_color(theme.fg_dim)
        .child(chosen_count.to_string());
    let panel = div()
        .flex()
        .flex_col()
        .size_full()
        .rounded(RADIUS_XL)
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .px(SPACE_8)
                .pt(SPACE_8)
                .pb(SPACE_5)
                .child(
                    div()
                        .text_size(FONT_TITLE)
                        .font_weight(FontWeight::BOLD)
                        .child("Tags on the chart"),
                )
                .child(count),
        )
        .child(
            div()
                .px(SPACE_7)
                .pb(SPACE_4)
                .child(console.inputs.trend_filter.clone()),
        )
        .child(list.flex_1().min_h_0().pb(SPACE_4).child(picker));
    div()
        .flex()
        .size_full()
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(page_header(
                    title,
                    format!(
                        "{chosen_count} of {total} tags. Live values are added as they arrive."
                    ),
                    vec![segmented("trend-range", ranges, cx)],
                    cx,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .pl(SPACE_9)
                        .pr(SPACE_8)
                        .pb(SPACE_6)
                        .child(chart),
                ),
        )
        .child(
            div()
                .flex_none()
                .w(px(PICKER))
                .h_full()
                .pt(SPACE_8)
                .pr(SPACE_9)
                .pb(SPACE_7)
                .child(panel),
        )
        .into_any_element()
}
