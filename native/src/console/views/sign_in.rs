//! The sign-in card, and the new-password card the server may ask for first.

use gpui::prelude::*;
use gpui::{AnyElement, Context, Div, FontWeight, ScrollHandle, div, px};
use vt_ui::Icon;
use vt_ui::components::{Button, field};
use vt_ui::theme::*;

use super::{host, station};
use crate::console::{Console, Phase};

/// Why the server wants a new password, in the web client's words.
fn change_reason(expired: bool) -> &'static str {
    if expired {
        "Your password has expired. Set a new one to continue."
    } else {
        "You must set a new password before continuing."
    }
}

/// The problems with the console's trust settings, as a warning line.
fn trust_note(theme: &Theme) -> Option<AnyElement> {
    let problems = voltrus_scada_native::tls::problems();
    if problems.is_empty() {
        return None;
    }
    Some(
        div()
            .flex()
            .items_start()
            .gap(SPACE_4)
            .px(SPACE_6)
            .py(SPACE_5)
            .rounded(RADIUS_MD)
            .bg(theme.warning.alpha(0.1))
            .border_1()
            .border_color(theme.warning.alpha(0.3))
            .text_size(FONT_SMALL)
            .text_color(theme.warning)
            .child(vt_ui::icon(Icon::CircleAlert, ICON_MD, theme.warning))
            .child(div().flex_1().min_w_0().child(problems.join("\n")))
            .into_any_element(),
    )
}

pub fn render(console: &mut Console, cx: &mut Context<Console>) -> AnyElement {
    let theme = theme(cx).clone();
    let changing = console.phase == Phase::ChangePassword;
    let username = console
        .user
        .as_ref()
        .map_or_else(String::new, |(name, _)| name.clone());
    let methods = (!changing)
        .then(|| super::edition::sign_in_methods(console, cx))
        .flatten();
    let station_row = (!changing)
        .then(|| station::card_row(console, cx))
        .flatten();
    let edition = super::edition::sign_in_edition(console, cx);
    let studio_card = (!changing)
        .then(|| super::studio::start_card(console, cx))
        .flatten();

    let (title, subtitle) = if changing {
        (
            "Choose a new password",
            format!("{username}: {}", change_reason(console.password_expired)),
        )
    } else {
        (
            "Sign in",
            "Operator console for the Voltrus SCADA server".to_owned(),
        )
    };

    let fields = if changing {
        div()
            .flex()
            .flex_col()
            .gap(SPACE_6)
            .child(field(
                "New password",
                console.inputs.new_password.clone(),
                cx,
            ))
            .child(field(
                "Repeat it",
                console.inputs.confirm_password.clone(),
                cx,
            ))
    } else {
        div()
            .flex()
            .flex_col()
            .gap(SPACE_6)
            .child(field("Server", console.inputs.url.clone(), cx))
            .child(field("Username", console.inputs.username.clone(), cx))
            .child(field("Password", console.inputs.password.clone(), cx))
            .when(console.needs_code, |this| {
                this.child(
                    div()
                        .debug_selector(|| "sign-in-code".into())
                        .flex()
                        .flex_col()
                        .gap(SPACE_2)
                        .child(field("Code", console.inputs.code.clone(), cx))
                        .child(
                            div()
                                .text_size(FONT_BODY)
                                .text_color(theme.fg_muted)
                                .child("From your authenticator app, or a recovery code."),
                        ),
                )
            })
    };

    let busy = console.busy;
    let primary = if changing {
        Button::new(
            "change-password",
            if busy { "Saving…" } else { "Change password" },
        )
        .primary()
        .disabled(busy)
        .on_click(cx.listener(|console, _, _, cx| console.change_password(cx)))
    } else {
        Button::new("sign-in", if busy { "Signing in…" } else { "Sign in" })
            .primary()
            .disabled(busy)
            .on_click(cx.listener(|console, _, window, cx| console.sign_in(window, cx)))
    };

    let card = div()
        .w(px(380.0))
        .debug_selector(|| "sign-in-card".into())
        .flex()
        .flex_col()
        .gap(SPACE_8)
        .p(SPACE_10)
        .rounded(RADIUS_XL)
        .border_1()
        .border_color(theme.border)
        .bg(theme.elevated)
        .shadow(theme.shadow(Elevation::Modal))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_2)
                .child(
                    div()
                        .text_size(FONT_DISPLAY)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(FONT_BODY)
                        .text_color(theme.fg_muted)
                        .child(subtitle),
                ),
        )
        .child(fields)
        // A `ca_file` in config.toml that could not be used (in full).
        .children(trust_note(&theme))
        .when_some(console.error.clone(), |this, error| {
            this.child(
                div()
                    .flex()
                    .items_start()
                    .gap(SPACE_4)
                    .px(SPACE_6)
                    .py(SPACE_5)
                    .rounded(RADIUS_MD)
                    .bg(theme.danger.alpha(0.1))
                    .border_1()
                    .border_color(theme.danger.alpha(0.3))
                    .text_size(FONT_SMALL)
                    .text_color(theme.danger)
                    .child(vt_ui::icon(Icon::CircleAlert, ICON_MD, theme.danger))
                    .child(div().flex_1().min_w_0().child(error)),
            )
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_4)
                .child(primary)
                .when(changing, |this| {
                    this.child(Button::new("cancel-change", "Sign out").ghost().on_click(
                        cx.listener(|console, _, window, cx| {
                            console.sign_out(window, cx);
                        }),
                    ))
                }),
        )
        .children(station_row)
        .children(methods)
        .child(
            div()
                .debug_selector(|| "sign-in-lock".into())
                .flex()
                .items_start()
                .gap(SPACE_3)
                .text_size(FONT_CAPTION)
                .text_color(theme.fg_dim)
                .child(
                    div()
                        .pt(px(1.0))
                        .child(vt_ui::icon(Icon::Lock, ICON_SM, theme.fg_dim)),
                )
                .child(div().flex_1().min_w_0().child(if changing {
                    format!(
                        "At least 8 characters. Applies to {} at once.",
                        host(&console.server)
                    )
                } else {
                    "Remembers the server and username, never the password.".to_owned()
                })),
        );

    let brand = div()
        .flex()
        .flex_col()
        .items_center()
        .gap(SPACE_5)
        .debug_selector(|| "sign-in-brand".into())
        .child(super::brand::scada_mark(px(64.0)))
        .child(
            div()
                .text_size(FONT_TITLE)
                .font_weight(FontWeight::SEMIBOLD)
                .child(crate::console::shell::product_name(console)),
        )
        .children(
            crate::console::shell::product_subtitle(console).map(|subtitle| {
                div()
                    .text_size(FONT_CAPTION)
                    .text_color(theme.fg_muted)
                    .child(subtitle)
            }),
        )
        .children(edition);
    // Studio beside the sign-in card: engineer here, or sign in to a server.
    let cards = div()
        .flex()
        .gap(SPACE_8)
        .child(slot(card))
        .children(studio_card.map(slot));
    screen(
        "sign-in",
        &console.entry_scroll,
        &theme,
        vec![
            brand.into_any_element(),
            cards.into_any_element(),
            version(&theme),
        ],
    )
}

/// A card in a row of cards, as tall as its own content. A row aligning
/// its cards to the top (`items_start`) lays them out taller than that
/// in this GPUI (the sign-in card ran past the window's bottom), so the
/// row stretches a column per card and the card sits at its top.
fn slot(card: impl IntoElement) -> Div {
    div().flex().flex_col().child(card)
}

/// The console's version, under a screen's cards.
pub(super) fn version(theme: &Theme) -> AnyElement {
    div()
        .text_size(FONT_CAPTION)
        .text_color(theme.fg_dim)
        .child(voltrus_scada_native::PRODUCT_LABEL)
        .into_any_element()
}

/// The sign-in and station screens' frame: `parts` in a column, centred
/// in the window when they fit, else from the top and scrolling (never
/// centred past the window's top edge, under the title bar). The column
/// starts below the title bar, which takes the window's double click.
pub(super) fn screen(
    id: &'static str,
    scroll: &ScrollHandle,
    theme: &Theme,
    parts: Vec<AnyElement>,
) -> AnyElement {
    div()
        .id(id)
        .debug_selector(|| "entry-screen".into())
        .size_full()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .bg(theme.chrome)
        .child(
            div()
                .w_full()
                .min_h_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(SPACE_8)
                .pt(TITLE_BAR_HEIGHT)
                .pb(SPACE_10)
                .px(SPACE_8)
                .children(parts),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::change_reason;

    #[test]
    fn an_expired_password_is_not_called_generated() {
        let expired = change_reason(true);
        assert!(expired.contains("has expired"), "{expired}");
        let reset = change_reason(false);
        assert!(reset.contains("must set a new password"), "{reset}");
        assert!(!reset.contains("generated") && !expired.contains("generated"));
    }
}
