//! The faceplate (`hmi/Faceplate.tsx`, ISA-101): a side panel for the
//! selected equipment with its identity, state and alarm, the process value
//! against its limits, a trend, related tags, and its commands, armed first
//! and confirmed second. An armed command lapses after
//! [`voltrus_scada_native::mimic::ARM_TIMEOUT`].

use std::time::Instant;

use gpui::prelude::*;
use gpui::{AnyElement, Context, ElementId, FontWeight, Hsla, SharedString, div, px, relative};
use voltrus_scada_native::mimic::{
    self, Binding, EquipState, Level, Widget, related, related_text, state_text,
};
use voltrus_scada_native::scale::{Out, figure};
use vt_ui::Icon;
use vt_ui::components::{Button, IconButton, kbd};
use vt_ui::theme::*;

use super::paint::{Hmi, fade};
use super::scene::{Item, StoreValues, TagView, motion};
use super::{FACEPLATE_WIDTH, act, armed, level_color, setpoint, write_status};
use crate::console::Console;
use crate::console::views::now_ms;
use crate::console::views::spark::spark;

/// The trend's reach.
const TREND_MS: f64 = 30.0 * 60_000.0;
/// Columns of the trend's sparkline (about 2 pixels each across the
/// faceplate).
const TREND_COLUMNS: usize = 140;

/// A state or alarm pill: words on their tint.
fn pill(text: impl Into<SharedString>, color: Hsla, alpha: f32) -> gpui::Div {
    div()
        .flex_none()
        .px(SPACE_5)
        .py(px(3.0))
        .rounded_full()
        .bg(fade(color, 0.14 * alpha))
        .text_size(FONT_SMALL)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fade(color, alpha))
        .child(text.into())
}

/// `RUNNING` as a sentence starts: `Running`.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| {
            first
                .to_uppercase()
                .chain(chars.flat_map(char::to_lowercase))
                .collect()
        })
        .unwrap_or_default()
}

fn state_color(hmi: &Hmi, state: EquipState) -> Hsla {
    match state {
        EquipState::Running => hmi.run,
        EquipState::Fault => hmi.fault,
        EquipState::Stale => hmi.stale,
        EquipState::Idle | EquipState::Stopped => hmi.fg_muted,
    }
}

/// The value on its scale: a filled bar in the state's colour, a line under
/// it where the tag is out of limits, and the limits in words.
fn analog_bar(tag: &TagView, color: Hsla, hmi: &Hmi) -> gpui::Div {
    #[allow(clippy::cast_possible_truncation)]
    let share = |at: f64| relative(at as f32);
    let filled = tag
        .value
        .map(|value| mimic::fraction(value, tag.min, tag.max));
    let bands = tag.limits.bands(tag.min, tag.max).into_iter().map(|band| {
        div()
            .absolute()
            .left(share(band.from))
            .w(share(band.to - band.from))
            .h_full()
            .rounded_full()
            .bg(match band.out {
                Out::Warning => hmi.warning,
                Out::Critical => hmi.danger,
            })
    });
    let marks = [
        ("Low", tag.limits.low_warn.or(tag.limits.low_crit)),
        ("Warning", tag.limits.high_warn),
        ("Critical", tag.limits.high_crit),
    ]
    .into_iter()
    .filter_map(|(word, limit)| Some(format!("{word} {}", trim(limit?))));
    div()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .mt(SPACE_6)
        .child(
            div()
                .h(px(8.0))
                .rounded_full()
                .overflow_hidden()
                .bg(hmi.track)
                .when_some(filled, |this, filled| {
                    this.child(div().h_full().w(share(filled)).rounded_full().bg(color))
                }),
        )
        .child(div().relative().h(px(3.0)).children(bands))
        .child(
            div()
                .flex()
                .gap(SPACE_6)
                .mt(SPACE_2)
                .text_size(FONT_SMALL)
                .text_color(hmi.fg_dim)
                .child(format!(
                    "{} to {}",
                    figure(tag.min, None),
                    figure(tag.max, None)
                ))
                .child(div().flex_1())
                .children(marks),
        )
}

/// A number as JavaScript prints it: no trailing zeros.
fn trim(value: f64) -> String {
    let text = format!("{value:.4}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn section_title(text: &'static str, hmi: &Hmi) -> gpui::Div {
    div()
        .text_size(FONT_BODY)
        .font_weight(FontWeight::BOLD)
        .text_color(hmi.fg)
        .child(text)
}

/// The panel for `item`; `can_command` says whether the user's role may
/// send commands at all.
pub(crate) fn render(
    console: &mut Console,
    item: &Item,
    hmi: &Hmi,
    can_command: bool,
    t: f32,
    cx: &mut Context<Console>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let widget: &Widget = &item.widget;
    let resolved = item.symbol.map(|(resolved, _)| resolved);
    let live = item.symbol.map(|(_, live)| live);
    let def = resolved.map(|resolved| resolved.def);
    let tag = item.primary.as_ref();
    let blink = motion::blink(t);

    let title: String = widget
        .text("label")
        .filter(|label| !label.is_empty())
        .map(str::to_owned)
        .or_else(|| tag.map(|tag| tag.name.to_string()))
        .or_else(|| def.map(|def| def.name.to_owned()))
        .unwrap_or_else(|| "Tag".to_owned());
    let subtitle = [
        def.map(|def| def.name.to_owned()),
        tag.map(|tag| tag.key.to_string()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    let state_bound = def.is_some_and(|def| def.binding == Binding::State);
    let alarm = live.and_then(|live| live.alarm).or_else(|| {
        tag.filter(|tag| tag.value.is_some())
            .map(|tag| tag.level)
            .filter(|level| *level != Level::Normal)
    });

    // State and alarm pills.
    let mut pills: Vec<AnyElement> = Vec::new();
    if let (Some(live), Some(def)) = (live, def)
        && state_bound
    {
        let alpha = if live.state == EquipState::Fault {
            blink
        } else {
            1.0
        };
        pills.push(
            pill(
                sentence(state_text(def, live.state)),
                state_color(hmi, live.state),
                alpha,
            )
            .into_any_element(),
        );
    }
    let faulted = live.is_some_and(|live| live.state == EquipState::Fault);
    if faulted && !state_bound {
        pills.push(pill("Fault", hmi.fault, blink).into_any_element());
    }
    if let Some(level) = alarm {
        let (text, alpha) = match level {
            Level::Critical => ("Critical alarm", blink),
            _ => ("Warning", 1.0),
        };
        pills.push(pill(text, level_color(hmi, level), alpha).into_any_element());
    }
    let has_value = tag.is_some_and(|tag| tag.value.is_some());
    if widget.tag().is_some() && !has_value {
        pills.push(pill("No data", hmi.stale, 1.0).into_any_element());
    }
    if has_value && alarm.is_none() && !faulted {
        pills.push(pill("Good quality", hmi.fg_muted, 1.0).into_any_element());
    }

    // The process value, for anything but on/off equipment.
    let value_block = tag.filter(|_| !state_bound).map(|tag| {
        let color = match tag.level {
            Level::Normal => hmi.ok,
            level => level_color(hmi, level),
        };
        let analog = tag.max != tag.min;
        div()
            .flex()
            .flex_col()
            .px(SPACE_8)
            .pt(SPACE_5)
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(SPACE_3)
                    .child(
                        div()
                            .text_size(px(44.0))
                            .line_height(relative(1.15))
                            .font_weight(FontWeight::BOLD)
                            .text_color(if tag.value.is_some() {
                                hmi.fg
                            } else {
                                hmi.stale
                            })
                            .child(tag.text().unwrap_or_else(|| "—".to_owned())),
                    )
                    .child(
                        div()
                            .text_size(FONT_TITLE)
                            .text_color(hmi.fg_dim)
                            .child(tag.unit.clone()),
                    ),
            )
            .when(analog, |this| this.child(analog_bar(tag, color, hmi)))
    });

    // The trend, from the tag's history in the store.
    let trend = tag.and_then(|tag| console.store.get(tag.id)).map(|known| {
        let now = now_ms();
        let summary = known.summary(now - TREND_MS);
        // How far back the samples in the window reach, as the web shows.
        let minutes = known
            .samples_since(now - TREND_MS)
            .next()
            .map(|(at, _)| ((now - at) / 60_000.0).round().max(1.0));
        // As far back as there are samples, so the line fills the panel.
        let span = minutes.map_or(TREND_MS, |minutes| (minutes * 60_000.0).min(TREND_MS));
        let decimals = usize::try_from(known.info.decimals.clamp(0, 6)).unwrap_or(1);
        div()
            .flex()
            .flex_col()
            .gap(SPACE_2)
            .px(SPACE_8)
            .pt(SPACE_5)
            .pb(SPACE_5)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_size(FONT_CAPTION)
                    .text_color(hmi.fg_dim)
                    .child(div().font_weight(FontWeight::BOLD).child(match minutes {
                        Some(minutes) => format!("Last {minutes:.0} min"),
                        None => "Trend".to_owned(),
                    }))
                    .when_some(summary.filter(|_| !state_bound), |this, summary| {
                        this.child(div().font_family(MONO).child(format!(
                            "min {:.*} · max {:.*}",
                            decimals, summary.min, decimals, summary.max
                        )))
                    }),
            )
            .child(div().relative().h(px(70.0)).child(if known.len() < 2 {
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(FONT_SMALL)
                    .text_color(hmi.fg_dim)
                    .child("Collecting samples…")
                    .into_any_element()
            } else {
                // Quads, not a path: the faceplate redraws with
                // every value.
                spark(known, hmi.accent, now, span, TREND_COLUMNS).into_any_element()
            }))
    });

    // Related tags: run feedback, run tag, fault tag.
    let rows: Vec<AnyElement> = related(widget)
        .into_iter()
        .map(|row| {
            let known = console.store.get(row.tag);
            let value = known.and_then(|known| known.value.is_finite().then_some(known.value));
            let on = value.is_some_and(|value| value > 0.5);
            let color = match value {
                None => hmi.stale,
                Some(_) if on && row.label == "Fault" => hmi.fault,
                Some(_) if on => hmi.run,
                Some(_) => hmi.fg_muted,
            };
            let key = known.map_or_else(|| format!("#{}", row.tag), |known| known.info.key.clone());
            div()
                .flex()
                .justify_between()
                .py(SPACE_3)
                .border_t_1()
                .border_color(hmi.border)
                .child(
                    div()
                        .flex()
                        .gap(SPACE_3)
                        .text_color(hmi.fg_muted)
                        .child(row.label)
                        .child(div().font_family(MONO).text_color(hmi.fg_dim).child(key)),
                )
                .child(
                    div()
                        .text_size(FONT_CAPTION)
                        .font_weight(FontWeight::BOLD)
                        .text_color(color)
                        .child(if value.is_some() {
                            sentence(related_text(row.label, on))
                        } else {
                            "No data".to_owned()
                        }),
                )
                .into_any_element()
        })
        .collect();

    // Commands.
    let commands = mimic::commands(widget, &StoreValues(&console.store));
    let now = Instant::now();
    let armed_now = armed(console, &widget.id).filter(|armed| !armed.expired(now));
    let status = widget
        .tag()
        .and_then(|tag| write_status(console, &widget.id, tag));
    let setpoint_value = setpoint(console, &widget.id);
    let command_block = commands.map(|commands| {
        let mut block = div()
            .flex()
            .flex_col()
            .gap(SPACE_3)
            .px(SPACE_8)
            .py(SPACE_5)
            .border_t_1()
            .border_color(hmi.border)
            .child(section_title("Commands", hmi));
        if !can_command {
            return block.child(
                div()
                    .text_size(FONT_SMALL)
                    .text_color(hmi.fg_dim)
                    .child("Commands need an operator role."),
            );
        }
        if let Some(armed) = &armed_now {
            let left = armed.left(now).as_secs_f32().ceil();
            block = block
                .child(
                    div()
                        .flex()
                        .gap(SPACE_3)
                        .child(
                            div().flex_1().child(
                                Button::new("mimic-confirm", format!("Confirm {}", armed.label))
                                    .primary()
                                    .icon(Icon::Check)
                                    .tooltip("Send the command  ↵")
                                    .on_click(cx.listener(|console, _, _, cx| {
                                        act::confirm(console, cx);
                                    })),
                            ),
                        )
                        .child(
                            Button::new("mimic-disarm", "Cancel")
                                .tooltip("Esc")
                                .on_click(cx.listener(|console, _, _, cx| {
                                    act::disarm(console, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .text_size(FONT_CAPTION)
                        .text_color(hmi.warn)
                        .child(format!("Armed: confirm within {left:.0} s")),
                );
        } else if commands.setpoint.is_some() {
            let value = setpoint_value.unwrap_or(commands.on.value);
            let decimals = tag.map_or(1, |tag| tag.decimals);
            block = block.child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_3)
                    .child(
                        IconButton::new("mimic-step-down", Icon::ChevronDown)
                            .tooltip("Lower  ↓")
                            .on_click(
                                cx.listener(|console, _, _, cx| act::step(console, -1.0, cx)),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_center()
                            .font_family(MONO)
                            .text_size(FONT_TITLE)
                            .font_weight(FontWeight::BOLD)
                            .child(format!(
                                "{value:.decimals$} {}",
                                tag.map(|tag| tag.unit.to_string()).unwrap_or_default()
                            )),
                    )
                    .child(
                        IconButton::new("mimic-step-up", Icon::ChevronUp)
                            .tooltip("Raise  ↑")
                            .on_click(cx.listener(|console, _, _, cx| act::step(console, 1.0, cx))),
                    )
                    .child(
                        Button::new("mimic-set", "Set")
                            .tooltip("Arm the setpoint  1")
                            .on_click(cx.listener(|console, _, _, cx| act::arm(console, true, cx))),
                    ),
            );
        } else {
            let on = commands.on.clone();
            let off = commands.off.clone();
            let busy = status
                .as_ref()
                .is_some_and(|status| status.as_deref() == Ok("Sending…"));
            block = block.child(
                div()
                    .flex()
                    .gap(SPACE_3)
                    .child(
                        div().flex_1().child(
                            Button::new(ElementId::Name("mimic-on".into()), on.label)
                                .icon(Icon::Play)
                                .disabled(!on.enabled || busy)
                                .tooltip("Arm  1")
                                .on_click(
                                    cx.listener(|console, _, _, cx| act::arm(console, true, cx)),
                                ),
                        ),
                    )
                    .child(
                        div().flex_1().child(
                            Button::new(ElementId::Name("mimic-off".into()), off.label)
                                .icon(Icon::Square)
                                .disabled(!off.enabled || busy)
                                .tooltip("Arm  0")
                                .on_click(cx.listener(|console, _, _, cx| {
                                    act::arm(console, false, cx);
                                })),
                        ),
                    ),
            );
        }
        if faulted {
            block =
                block.child(div().text_size(FONT_CAPTION).text_color(hmi.fault).child(
                    "Equipment is tripped. Reset the fault in the field before restarting.",
                ));
        }
        if let Some(status) = &status {
            let (text, color) = match status {
                Ok(text) => (text.clone(), hmi.fg_muted),
                Err(error) => (format!("Refused: {error}"), hmi.fault),
            };
            block = block.child(
                div()
                    .font_family(MONO)
                    .text_size(FONT_CAPTION)
                    .text_color(color)
                    .truncate()
                    .child(text),
            );
        }
        block
    });

    let detail = widget.tag().map(|tag| {
        div()
            .id("mimic-open-tag")
            .flex()
            .items_center()
            .justify_between()
            .px(SPACE_8)
            .py(SPACE_4)
            .border_t_1()
            .border_color(hmi.border)
            .cursor_pointer()
            .text_color(hmi.accent)
            .font_weight(FontWeight::SEMIBOLD)
            .hover(|style| style.bg(theme.hover))
            .child("History and details")
            .on_click(cx.listener(move |console, _, window, cx| {
                act::open_tag(console, tag, window, cx);
            }))
    });

    // What to do about the alarm, in the tag's own words, and its
    // acknowledgement.
    let key = tag.map(|tag| tag.key.clone());
    let open = key.as_ref().and_then(|key| {
        console
            .alarms
            .iter()
            .find(|alarm| alarm.source_key == key.as_ref() && alarm.acknowledged_at.is_none())
            .map(|alarm| alarm.id)
    });
    let action = tag
        .filter(|_| alarm.is_some() || open.is_some())
        .and_then(|tag| console.store.get(tag.id))
        .and_then(|known| crate::console::views::alarms::alarm_action(&known.info.source_config));
    let advice = (action.is_some() || (open.is_some() && can_command)).then(|| {
        div()
            .flex()
            .flex_col()
            .gap(SPACE_3)
            .px(SPACE_8)
            .py(SPACE_5)
            .border_t_1()
            .border_color(hmi.border)
            .when_some(action, |this, action| {
                this.child(section_title("What to do", hmi))
                    .child(div().text_color(hmi.fg_muted).child(action))
            })
            .when_some(open.filter(|_| can_command), |this, id| {
                this.child(
                    div().flex().child(
                        Button::new("mimic-acknowledge", "Acknowledge")
                            .icon(Icon::Check)
                            .on_click(cx.listener(move |console, _, _, cx| {
                                console.acknowledge(id);
                                cx.notify();
                            })),
                    ),
                )
            })
    });

    let panel = div()
        .id("mimic-faceplate")
        .flex()
        .flex_col()
        .size_full()
        .overflow_y_scroll()
        .rounded(RADIUS_XL)
        .bg(theme.surface)
        .border_1()
        .border_color(theme.border)
        .text_size(FONT_SMALL)
        .text_color(theme.fg)
        .child(
            div()
                .flex()
                .items_start()
                .gap(SPACE_4)
                .px(SPACE_8)
                .pt(SPACE_8)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(20.0))
                                .font_weight(FontWeight::BOLD)
                                .truncate()
                                .child(title),
                        )
                        .child(
                            div()
                                .font_family(MONO)
                                .text_size(FONT_CAPTION)
                                .text_color(theme.fg_dim)
                                .truncate()
                                .child(subtitle),
                        ),
                )
                .child(
                    IconButton::new("mimic-close-faceplate", Icon::X)
                        .tooltip("Close  Esc")
                        .on_click(cx.listener(|console, _, _, cx| act::close(console, cx))),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(SPACE_3)
                .px(SPACE_8)
                .pt(SPACE_5)
                .children(pills),
        )
        .children(value_block)
        .children(trend)
        .when(!rows.is_empty(), |this| {
            this.child(
                div()
                    .flex()
                    .flex_col()
                    .px(SPACE_8)
                    .pb(SPACE_4)
                    .children(rows),
            )
        })
        .children(advice)
        .children(command_block)
        .children(detail)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(SPACE_2)
                .px(SPACE_8)
                .py(SPACE_5)
                .text_size(FONT_CAPTION)
                .text_color(theme.fg_dim)
                .child(kbd("Esc", cx))
                .child("close"),
        );
    // A raised panel beside the drawing, not a column of the window.
    div()
        .flex_none()
        .w(FACEPLATE_WIDTH)
        .h_full()
        .pt(SPACE_7)
        .pr(SPACE_9)
        .pb(SPACE_7)
        .child(panel)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::trim;

    #[test]
    fn limits_print_like_javascript() {
        assert_eq!(trim(85.0), "85");
        assert_eq!(trim(50.15), "50.15");
        assert_eq!(trim(0.0), "0");
    }
}
