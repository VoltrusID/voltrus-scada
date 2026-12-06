//! Studio's views (docs/studio.md): the sign-in screen's Studio card (new,
//! open and recent projects) and the Project page: the open project, its
//! runtime, *Save to files*, *Reload from files*, *Simulate devices*, and
//! Deploy to a server: the target's dry-run plan reviewed here, then
//! applied after the target's current project is kept as a snapshot. Pro
//! features are shown with a lock (visible but locked, as in Tools).

use std::path::PathBuf;

use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, FontWeight, SharedString, Subscription, Window, div, px};
use voltrus_scada_native::api::VoltrusApi;
use voltrus_scada_native::api::studio::{Action, Mode, Plan};
use voltrus_scada_native::runtime::{Call, CallKey, Reply};
use voltrus_scada_native::studio;
use vt_ui::Icon;
use vt_ui::components::{Button, Segment, field, pill, section_label, segmented};
use vt_ui::text_input::{InputEvent, TextInput};
use vt_ui::theme::*;

use super::{LIST_TAIL, card, card_title, page_header};
use crate::console::Console;
use crate::console::studio as actions;

const PLAN: CallKey = CallKey::new("project.plan");
const APPLY: CallKey = CallKey::new("project.apply");
const FIX: CallKey = CallKey::new("project.fix");

/// What Pro adds, shown locked until the Tools Pro / Team entitlement is
/// checked here (phase 1b).
const PRO: [(&str, &str); 7] = [
    (
        "AI-suggested fixes for inspections",
        "Alarm limits, priorities and names proposed for every finding without a safe fix, each a reviewed change.",
    ),
    (
        "Deploy history and one-click rollback",
        "Every pre-deploy snapshot kept and browsable; roll back with a diff.",
    ),
    (
        "Tags from a datasheet or register map",
        "A PDF, photo or CSV of a register table becomes devices, registers and tags.",
    ),
    (
        "Screens from a P&ID or description",
        "A process graph laid out as an ISA-101 mimic bound to the project's tags.",
    ),
    (
        "Alarm rationalisation",
        "ISA-18.2 limits, priorities, delays and deadbands for the whole tag list.",
    ),
    (
        "Connect sync and team review",
        "Push to servers behind NAT through Voltrus Connect; review before deploy.",
    ),
    (
        "Advanced simulation",
        "Fault injection, scenario scripts and replay of a recorded plant.",
    ),
];

/// The deploy form and its last plan or result.
pub struct Deploy {
    url: Entity<TextInput>,
    username: Entity<TextInput>,
    password: Entity<TextInput>,
    mode: Mode,
    publish: bool,
    /// Asking the target, while it runs.
    busy: Option<&'static str>,
    error: Option<String>,
    /// The last dry run, and what it was asked for.
    plan: Option<(Plan, Request)>,
    /// The last applied import and where the target's project was kept.
    applied: Option<(Plan, PathBuf)>,
    /// Enter in a field reviews the changes.
    _subscriptions: Vec<Subscription>,
}

/// What a plan was asked for: applying it sends the same.
#[derive(Clone, PartialEq, Eq)]
struct Request {
    url: String,
    mode: Mode,
    publish: bool,
}

#[derive(Default)]
pub struct State {
    deploy: Option<Deploy>,
    /// The finding being suppressed (rule, at) and its reason field.
    suppressing: Option<(String, String, Entity<TextInput>)>,
    /// Why the last fix or suppression failed.
    inspect_error: Option<String>,
    /// The Pro row last chosen: its explanation shows.
    pro: Option<usize>,
}

fn deploy_form(console: &mut Console, cx: &mut Context<Console>) {
    if console.state::<State>().deploy.is_some() {
        return;
    }
    let url = cx.new(|cx| {
        TextInput::new(cx)
            .placeholder("https://scada.plant.example")
            .mono()
    });
    let username = cx.new(|cx| TextInput::new(cx).placeholder("admin").text("admin"));
    let password = cx.new(|cx| TextInput::new(cx).placeholder("Password").secure());
    let subscriptions = [&url, &username, &password]
        .into_iter()
        .map(|field| {
            cx.subscribe(field, |console, _, event: &InputEvent, cx| {
                if *event == InputEvent::Submitted {
                    review(console, cx);
                }
            })
        })
        .collect();
    console.state::<State>().deploy = Some(Deploy {
        url,
        username,
        password,
        mode: Mode::Merge,
        publish: false,
        busy: None,
        error: None,
        plan: None,
        applied: None,
        _subscriptions: subscriptions,
    });
}

pub fn on_show(console: &mut Console, _: &mut Window, cx: &mut Context<Console>) {
    deploy_form(console, cx);
}

/// The palette's *Deploy project to a server…*: the Project page, its
/// server field focused.
pub fn focus_deploy(console: &mut Console, window: &mut Window, cx: &mut Context<Console>) {
    console.show(crate::console::Page::Project, window, cx);
    deploy_form(console, cx);
    if let Some(deploy) = &console.state::<State>().deploy {
        deploy.url.update(cx, |field, _| field.focus(window));
    }
}

/// The form's target: its address (no trailing slash), user and password.
fn target(deploy: &Deploy, cx: &Context<Console>) -> Result<(String, String, String), String> {
    let url = deploy
        .url
        .read(cx)
        .value()
        .trim()
        .trim_end_matches('/')
        .to_owned();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("The server's address starts with http:// or https://".into());
    }
    let username = deploy.username.read(cx).value().trim().to_owned();
    let password = deploy.password.read(cx).value().to_owned();
    if username.is_empty() || password.is_empty() {
        return Err("An admin's username and password on that server are needed".into());
    }
    Ok((url, username, password))
}

/// *Review changes*: the project as the runtime holds it, posted to the
/// target as a dry run; its plan shows on the page.
fn review(console: &mut Console, cx: &mut Context<Console>) {
    let Some(deploy) = console.state::<State>().deploy.as_ref() else {
        return;
    };
    let (url, username, password) = match target(deploy, cx) {
        Ok(target) => target,
        Err(error) => {
            if let Some(deploy) = &mut console.state::<State>().deploy {
                deploy.error = Some(error);
            }
            cx.notify();
            return;
        }
    };
    let request = Request {
        url: url.clone(),
        mode: deploy.mode,
        publish: deploy.publish,
    };
    if let Some(deploy) = &mut console.state::<State>().deploy {
        deploy.busy = Some("Asking the server for its plan…");
        deploy.error = None;
        deploy.plan = None;
        deploy.applied = None;
    }
    let sent = request.clone();
    console.call(
        PLAN,
        Call::new(move |local: VoltrusApi| async move {
            let yaml = local.project_yaml().await?;
            let mut remote = VoltrusApi::for_deploy(&sent.url);
            remote
                .login(&username, &password)
                .await
                .map_err(|error| anyhow::anyhow!("signing in to {}: {error}", sent.url))?;
            let plan = remote
                .import_project(yaml, sent.mode, true, sent.publish)
                .await?;
            let _ = remote.logout().await;
            Ok((plan, sent))
        }),
    );
    cx.notify();
}

/// *Apply*: the target's current project is kept in
/// `.voltrus/deploys/<host>/`, then the same document is imported for real.
fn apply(console: &mut Console, cx: &mut Context<Console>) {
    let Some(open) = &console.studio.open else {
        return;
    };
    let project = open.project.clone();
    let Some(deploy) = console.state::<State>().deploy.as_ref() else {
        return;
    };
    let Some((_, request)) = deploy.plan.clone() else {
        return;
    };
    let (_, username, password) = match target(deploy, cx) {
        Ok(target) => target,
        Err(error) => {
            if let Some(deploy) = &mut console.state::<State>().deploy {
                deploy.error = Some(error);
            }
            cx.notify();
            return;
        }
    };
    if let Some(deploy) = &mut console.state::<State>().deploy {
        deploy.busy = Some("Deploying…");
        deploy.error = None;
    }
    console.call(
        APPLY,
        Call::new(move |local: VoltrusApi| async move {
            let yaml = local.project_yaml().await?;
            let mut remote = VoltrusApi::for_deploy(&request.url);
            remote
                .login(&username, &password)
                .await
                .map_err(|error| anyhow::anyhow!("signing in to {}: {error}", request.url))?;
            let before = remote.project_yaml().await?;
            let snapshot = studio::snapshot_path(&project, &request.url);
            if let Some(dir) = snapshot.parent() {
                std::fs::create_dir_all(dir)
                    .map_err(|error| anyhow::anyhow!("cannot create {}: {error}", dir.display()))?;
            }
            std::fs::write(&snapshot, before).map_err(|error| {
                anyhow::anyhow!(
                    "cannot keep the snapshot in {}: {error}",
                    snapshot.display()
                )
            })?;
            let plan = remote
                .import_project(yaml, request.mode, false, request.publish)
                .await?;
            let _ = remote.logout().await;
            Ok((plan, snapshot))
        }),
    );
    cx.notify();
}

/// A finding's quick fix: its entity imported into the runtime (merge),
/// then the files saved and inspected again.
fn apply_fix(console: &mut Console, fix: studio::Fix, cx: &mut Context<Console>) {
    console.state::<State>().inspect_error = None;
    let document = fix.document();
    console.call(
        FIX,
        Call::new(move |local: VoltrusApi| async move {
            local
                .import_project(document, Mode::Merge, false, false)
                .await
        }),
    );
    cx.notify();
}

fn start_suppress(console: &mut Console, rule: String, at: String, cx: &mut Context<Console>) {
    let reason = cx.new(|cx| {
        TextInput::new(cx)
            .placeholder("Why: e.g. word order confirmed on site with the device's manual")
    });
    let subscription_target = reason.clone();
    console.state::<State>().suppressing = Some((rule, at, reason));
    // Enter confirms.
    cx.subscribe(
        &subscription_target,
        |console, _, event: &InputEvent, cx| {
            if *event == InputEvent::Submitted {
                confirm_suppress(console, cx);
            }
        },
    )
    .detach();
    cx.notify();
}

fn confirm_suppress(console: &mut Console, cx: &mut Context<Console>) {
    let Some((rule, at, reason)) = console.state::<State>().suppressing.clone() else {
        return;
    };
    let text = reason.read(cx).value().to_owned();
    match actions::suppress(console, &rule, &at, &text, cx) {
        Ok(()) => console.state::<State>().suppressing = None,
        Err(error) => console.state::<State>().inspect_error = Some(error),
    }
    cx.notify();
}

pub fn on_reply(console: &mut Console, key: CallKey, reply: Reply, cx: &mut Context<Console>) {
    if key == FIX {
        match reply.take::<Plan>() {
            Ok(_) => actions::save(console, cx),
            Err(error) => console.state::<State>().inspect_error = Some(error),
        }
        cx.notify();
        return;
    }
    let Some(deploy) = &mut console.state::<State>().deploy else {
        return;
    };
    deploy.busy = None;
    if key == PLAN {
        match reply.take::<(Plan, Request)>() {
            Ok(plan) => deploy.plan = Some(plan),
            Err(error) => deploy.error = Some(error),
        }
    } else if key == APPLY {
        match reply.take::<(Plan, PathBuf)>() {
            Ok((plan, snapshot)) => {
                eprintln!(
                    "voltrus-native: studio: deployed: {} (snapshot {})",
                    plan.summary(),
                    snapshot.display()
                );
                deploy.plan = None;
                deploy.applied = Some((plan, snapshot));
            }
            Err(error) => deploy.error = Some(error),
        }
    }
    cx.notify();
}

fn note(text: impl Into<SharedString>, color: gpui::Hsla, theme: &Theme) -> AnyElement {
    let _ = theme;
    div()
        .flex()
        .items_start()
        .gap(SPACE_4)
        .px(SPACE_6)
        .py(SPACE_5)
        .rounded(RADIUS_MD)
        .bg(color.alpha(0.1))
        .border_1()
        .border_color(color.alpha(0.3))
        .text_size(FONT_SMALL)
        .text_color(color)
        .child(div().flex_1().min_w_0().child(text.into()))
        .into_any_element()
}

/// The sign-in screen's Studio card: start or open a project on this
/// computer, the recent ones, and what is running or failed.
pub fn start_card(console: &mut Console, cx: &mut Context<Console>) -> Option<AnyElement> {
    let theme = theme(cx).clone();
    let studio = &console.studio;
    if !studio.available() || studio.open.is_some() {
        return None;
    }
    let work = studio.work.clone();
    let busy = work.is_some();
    let error = studio.error.clone();
    let recent: Vec<PathBuf> = studio.recent.clone();
    Some(
        div()
            .w(px(380.0))
            .debug_selector(|| "studio-card".into())
            .flex()
            .flex_col()
            .gap(SPACE_6)
            .p(SPACE_10)
            .rounded(RADIUS_XL)
            .border_1()
            .border_color(theme.border)
            .bg(theme.elevated)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACE_2)
                    .child(
                        div()
                            .text_size(FONT_EMPHASIS)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Studio"),
                    )
                    .child(
                        div()
                            .text_size(FONT_SMALL)
                            .text_color(theme.fg_muted)
                            .child("Build a project on this computer, test it against simulated devices, deploy it with a reviewed diff. No server to install."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(SPACE_4)
                    .child(
                        Button::new("studio-new", "New project…")
                            .icon(Icon::Plus)
                            .disabled(busy)
                            .on_click(cx.listener(|console, _, _, cx| {
                                actions::new_project(console, cx);
                            })),
                    )
                    .child(
                        Button::new("studio-open", "Open project…")
                            .icon(Icon::Folder)
                            .disabled(busy)
                            .on_click(cx.listener(|console, _, _, cx| {
                                actions::open_project(console, cx);
                            })),
                    ),
            )
            .when(!recent.is_empty(), |this| {
                this.child(section_label("Recent", cx)).child(
                    div().flex().flex_col().gap(SPACE_1).children(
                        recent.into_iter().enumerate().map(|(index, root)| {
                            let name = root
                                .file_name()
                                .map(|name| name.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            let shown = root.display().to_string();
                            let hover = theme.hover;
                            div()
                                .id(("studio-recent", index))
                                .flex()
                                .flex_col()
                                .px(SPACE_4)
                                .py(SPACE_2)
                                .rounded(RADIUS_MD)
                                .cursor_pointer()
                                .hover(move |this| this.bg(hover))
                                .child(div().text_size(FONT_BODY).child(name))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(FONT_CAPTION)
                                        .text_color(theme.fg_dim)
                                        .child(shown),
                                )
                                .on_click(cx.listener(move |console, _, _, cx| {
                                    if console.studio.work.is_none() {
                                        actions::open_path(console, root.clone(), cx);
                                    }
                                }))
                        }),
                    ),
                )
            })
            .when_some(work, |this, work| {
                this.child(
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .debug_selector(|| "studio-work".into())
                        .child(work),
                )
            })
            .when_some(error, |this, error| {
                this.child(note(error, theme.danger, &theme))
            })
            .into_any_element(),
    )
}

fn row(label: &'static str, value: impl Into<SharedString>, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .gap(SPACE_5)
        .text_size(FONT_SMALL)
        .child(
            div()
                .w(px(130.0))
                .flex_none()
                .text_color(theme.fg_muted)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_family(MONO)
                .truncate()
                .child(value.into()),
        )
        .into_any_element()
}

fn inspections_card(console: &mut Console, cx: &mut Context<Console>) -> AnyElement {
    let theme = theme(cx).clone();
    let inspecting = console.studio.inspecting;
    let inspection = console.studio.inspection.clone();
    let suppressing = console.state::<State>().suppressing.clone();
    let error = console.state::<State>().inspect_error.clone();
    let busy = console.studio.work.is_some();
    let summary = match &inspection {
        Some(Ok(i)) => Some(
            pill(
                {
                    let plural =
                        |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
                    format!(
                        "{} · {} · {} suppressed",
                        plural(i.count("error"), "error"),
                        plural(i.count("warning"), "warning"),
                        i.suppressed
                    )
                },
                if i.count("error") > 0 {
                    theme.danger
                } else if i.count("warning") > 0 {
                    theme.warning
                } else {
                    theme.success
                },
            )
            .into_any_element(),
        ),
        _ => None,
    };
    let rows: Vec<AnyElement> = match &inspection {
        Some(Ok(i)) if i.findings.is_empty() => vec![
            div()
                .text_size(FONT_SMALL)
                .text_color(theme.fg_muted)
                .child("No findings: the project follows its playbook.")
                .into_any_element(),
        ],
        Some(Ok(i)) => i
            .findings
            .iter()
            .enumerate()
            .map(|(index, finding)| {
                let color = match finding.severity.as_str() {
                    "error" => theme.danger,
                    "warning" => theme.warning,
                    _ => theme.fg_muted,
                };
                let open = suppressing
                    .as_ref()
                    .is_some_and(|(rule, at, _)| *rule == finding.rule && *at == finding.at);
                let fix = finding.fix.clone();
                let (rule, at) = (finding.rule.clone(), finding.at.clone());
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACE_2)
                    .py(SPACE_4)
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACE_4)
                            .child(pill(finding.severity.clone(), color))
                            .child(
                                div()
                                    .font_family(MONO)
                                    .text_size(FONT_SMALL)
                                    .text_color(theme.fg_dim)
                                    .truncate()
                                    .child(format!("{}  {}", finding.rule, finding.at)),
                            ),
                    )
                    .child(div().text_size(FONT_SMALL).child(finding.message.clone()))
                    .child(
                        div()
                            .flex()
                            .gap(SPACE_4)
                            .when_some(fix, |this, fix| {
                                this.child(
                                    Button::new(("studio-fix", index), fix.label.clone())
                                        .compact()
                                        .icon(Icon::Check)
                                        .disabled(busy)
                                        .tooltip("Applied to the runtime as a reviewed change, then saved to the files")
                                        .on_click(cx.listener(move |console, _, _, cx| {
                                            apply_fix(console, fix.clone(), cx);
                                        })),
                                )
                            })
                            .when(!open, |this| {
                                this.child(
                                    Button::new(("studio-suppress", index), "Suppress…")
                                        .compact()
                                        .ghost()
                                        .on_click(cx.listener(move |console, _, window, cx| {
                                            start_suppress(console, rule.clone(), at.clone(), cx);
                                            if let Some((_, _, field)) =
                                                &console.state::<State>().suppressing
                                            {
                                                field.update(cx, |field, _| field.focus(window));
                                            }
                                        })),
                                )
                            }),
                    )
                    .when_some(
                        suppressing.clone().filter(|_| open),
                        |this, (_, _, reason)| {
                            this.child(
                                div()
                                    .flex()
                                    .items_end()
                                    .gap(SPACE_4)
                                    .child(div().flex_1().child(field("Reason (kept in playbook/inspections.yaml)", reason, cx)))
                                    .child(
                                        Button::new(("studio-suppress-ok", index), "Suppress")
                                            .compact()
                                            .on_click(cx.listener(|console, _, _, cx| {
                                                confirm_suppress(console, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new(("studio-suppress-cancel", index), "Cancel")
                                            .compact()
                                            .ghost()
                                            .on_click(cx.listener(|console, _, _, cx| {
                                                console.state::<State>().suppressing = None;
                                                cx.notify();
                                            })),
                                    ),
                            )
                        },
                    )
                    .into_any_element()
            })
            .collect(),
        Some(Err(error)) => vec![note(error.clone(), theme.danger, &theme)],
        None => vec![],
    };
    card(&theme)
        .debug_selector(|| "studio-inspections".into())
        .child(card_title("Inspections", None, summary, &theme))
        .child(
            div()
                .flex()
                .flex_col()
                .p(SPACE_7)
                .pt(SPACE_5)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_5)
                        .pb(SPACE_4)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(FONT_SMALL)
                                .text_color(theme.fg_muted)
                                .child("The project checked against its playbook (playbook/alarm-philosophy.yaml, tag-naming.yaml) and its runtime: alarms, Modbus addressing, naming, exposure. A finding goes away when fixed, or when suppressed with a reason."),
                        )
                        .child(
                            Button::new("studio-inspect", if inspecting { "Inspecting…" } else { "Inspect" })
                                .compact()
                                .icon(Icon::RefreshCw)
                                .disabled(inspecting)
                                .on_click(cx.listener(|console, _, _, cx| actions::inspect(console, cx))),
                        ),
                )
                .when_some(error, |this, error| this.child(note(error, theme.danger, &theme)))
                .children(rows),
        )
        .into_any_element()
}

fn plan_view(plan: &Plan, theme: &Theme) -> AnyElement {
    let groups = plan.by_section();
    div()
        .flex()
        .flex_col()
        .gap(SPACE_4)
        .debug_selector(|| "studio-plan".into())
        .child(
            div()
                .text_size(FONT_BODY)
                .font_weight(FontWeight::MEDIUM)
                .child(plan.summary()),
        )
        .children(
            plan.warnings
                .iter()
                .map(|warning| note(format!("Warning: {warning}"), theme.warning, theme)),
        )
        .when(!plan.has_changes(), |this| {
            this.child(
                div()
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_muted)
                    .child("Nothing to change: the server already runs this project."),
            )
        })
        .children(groups.into_iter().map(|(section, changes)| {
            div()
                .flex()
                .flex_col()
                .gap(SPACE_1)
                .child(
                    div()
                        .text_size(FONT_SMALL)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg_muted)
                        .child(section.to_owned()),
                )
                .children(changes.into_iter().map(|change| {
                    let color = match change.action {
                        Action::Create => theme.success,
                        Action::Update => theme.warning,
                        Action::Delete => theme.danger,
                    };
                    let fields = if change.fields.is_empty() {
                        String::new()
                    } else {
                        format!("  ({})", change.fields.join(", "))
                    };
                    div()
                        .flex()
                        .gap(SPACE_3)
                        .font_family(MONO)
                        .text_size(FONT_SMALL)
                        .child(
                            div()
                                .w(px(12.0))
                                .text_color(color)
                                .child(change.action.symbol().to_string()),
                        )
                        .child(div().child(change.key.clone()))
                        .child(div().text_color(theme.fg_dim).truncate().child(fields))
                }))
        }))
        .into_any_element()
}

pub fn render(console: &mut Console, _: &mut Window, cx: &mut Context<Console>) -> AnyElement {
    let theme = theme(cx).clone();
    deploy_form(console, cx);
    actions::check_runtime(console, cx);
    let Some(open) = &console.studio.open else {
        return div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(theme.fg_muted)
            .child("No project is open.")
            .into_any_element();
    };
    let name = open.project.name();
    let root = open.project.root.display().to_string();
    let simulate = open.simulate;
    let runtime_dir = open.project.runtime_dir().display().to_string();
    let loaded = open.prepared.as_ref().map(|prepared| prepared.loaded);
    let server = console.server.clone();
    let work = console.studio.work.clone();
    let busy = work.is_some();
    let error = console.studio.error.clone();
    let notice = console.studio.notice.clone();
    let pro_open = console.state::<State>().pro;
    let snapshot_target = console
        .state::<State>()
        .deploy
        .as_ref()
        .map(|deploy| deploy.url.read(cx).value().trim().to_owned())
        .unwrap_or_default();
    let last_snapshot = console.studio.open.as_ref().and_then(|open| {
        (!snapshot_target.is_empty())
            .then(|| studio::last_snapshot(&open.project, &snapshot_target))
            .flatten()
    });
    let Some(deploy) = console.state::<State>().deploy.as_ref() else {
        return div().into_any_element();
    };
    let (mode, publish) = (deploy.mode, deploy.publish);
    let deploy_busy = deploy.busy;
    let deploy_error = deploy.error.clone();
    let plan = deploy.plan.clone();
    let applied = deploy.applied.clone();
    let (url, username, password) = (
        deploy.url.clone(),
        deploy.username.clone(),
        deploy.password.clone(),
    );

    let inspections = inspections_card(console, cx);
    let project_card = card(&theme)
        .child(card_title("Project", None, None, &theme))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_4)
                .p(SPACE_7)
                .child(row("Folder", root, &theme))
                .child(row("Runtime", format!("{server}  ({runtime_dir})"), &theme))
                .child(row(
                    "Files",
                    match loaded {
                        Some(true) => "loaded into the runtime when it started",
                        Some(false) => "unchanged since the runtime last had them",
                        None => "",
                    },
                    &theme,
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(SPACE_4)
                        .pt(SPACE_3)
                        .child(
                            Button::new("studio-save", "Save to files")
                                .primary()
                                .icon(Icon::Download)
                                .disabled(busy)
                                .tooltip("Write the runtime's project to the folder (one YAML file per entity)")
                                .on_click(cx.listener(|console, _, _, cx| actions::save(console, cx))),
                        )
                        .child(
                            Button::new("studio-reload", "Reload from files")
                                .icon(Icon::RefreshCw)
                                .disabled(busy)
                                .tooltip("Restart the runtime; files changed outside Studio (git pull, an editor) are loaded, after a backup")
                                .on_click(cx.listener(move |console, _, window, cx| {
                                    actions::restart(console, simulate, window, cx);
                                })),
                        )
                        .child(
                            Button::new("studio-close", "Close project")
                                .ghost()
                                .icon(Icon::X)
                                .disabled(busy)
                                .on_click(cx.listener(|console, _, window, cx| {
                                    actions::close(console, None, window, cx);
                                })),
                        ),
                )
                .when_some(work, |this, work| {
                    this.child(div().text_size(FONT_SMALL).text_color(theme.fg_muted).child(work))
                })
                .when_some(notice, |this, notice| this.child(note(notice, theme.accent, &theme)))
                .when_some(error, |this, error| this.child(note(error, theme.danger, &theme))),
        );

    let simulation_card = card(&theme)
        .child(card_title(
            "Simulation",
            None,
            Some(
                pill(
                    if simulate { "Simulating devices" } else { "Live devices" },
                    if simulate { theme.warning } else { theme.fg_muted },
                )
                .into_any_element(),
            ),
            &theme,
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_4)
                .p(SPACE_7)
                .child(
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .child("With Simulate devices on, every Modbus device is fed by the runtime's simulator instead of the network: one waveform per register across its tag's range, coils toggling. Screens, alarms and trends can be tested with no plant. The switch is a runtime setting, never written to the project files or deployed."),
                )
                .child(
                    div().child(
                        Button::new(
                            "studio-simulate",
                            if simulate { "Stop simulating" } else { "Simulate devices" },
                        )
                        .icon(if simulate { Icon::Square } else { Icon::Play })
                        .disabled(busy)
                        .on_click(cx.listener(|console, _, window, cx| {
                            actions::toggle_simulation(console, window, cx);
                        })),
                    ),
                ),
        );

    let mode_choice = segmented(
        "studio-mode",
        vec![
            Segment::new(
                "Merge",
                mode == Mode::Merge,
                cx.listener(|console, _, _, cx| {
                    if let Some(deploy) = &mut console.state::<State>().deploy {
                        deploy.mode = Mode::Merge;
                        deploy.plan = None;
                    }
                    cx.notify();
                }),
            ),
            Segment::new(
                "Replace",
                mode == Mode::Replace,
                cx.listener(|console, _, _, cx| {
                    if let Some(deploy) = &mut console.state::<State>().deploy {
                        deploy.mode = Mode::Replace;
                        deploy.plan = None;
                    }
                    cx.notify();
                }),
            ),
        ],
        cx,
    );
    let publish_choice = segmented(
        "studio-publish",
        vec![
            Segment::new(
                "Screens as drafts",
                !publish,
                cx.listener(|console, _, _, cx| {
                    if let Some(deploy) = &mut console.state::<State>().deploy {
                        deploy.publish = false;
                        deploy.plan = None;
                    }
                    cx.notify();
                }),
            ),
            Segment::new(
                "Publish screens",
                publish,
                cx.listener(|console, _, _, cx| {
                    if let Some(deploy) = &mut console.state::<State>().deploy {
                        deploy.publish = true;
                        deploy.plan = None;
                    }
                    cx.notify();
                }),
            ),
        ],
        cx,
    );
    let deletes = plan
        .as_ref()
        .is_some_and(|(plan, _)| plan.totals.delete > 0);
    let apply_label: SharedString = match &plan {
        Some((_, request)) => format!(
            "Apply to {}",
            request
                .url
                .trim_start_matches("https://")
                .trim_start_matches("http://")
        )
        .into(),
        None => "Apply".into(),
    };
    let can_apply = plan.as_ref().is_some_and(|(plan, _)| plan.has_changes());

    let deploy_card = card(&theme)
        .debug_selector(|| "studio-deploy".into())
        .child(card_title("Deploy to a server", None, None, &theme))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_6)
                .p(SPACE_7)
                .child(
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .child("The project as the runtime holds it is sent to the server's project import as a dry run; its plan shows here before anything changes. Applying keeps the server's current project in .voltrus/deploys first. Needs an admin account on that server; the password is not stored."),
                )
                .child(field("Server", url, cx))
                .child(
                    div()
                        .grid()
                        .grid_cols(2)
                        .gap(SPACE_6)
                        .child(field("Username", username, cx))
                        .child(field("Password", password, cx)),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(SPACE_6)
                        .child(mode_choice)
                        .child(publish_choice),
                )
                .when(mode == Mode::Replace, |this| {
                    this.child(note(
                        "Replace also deletes what the project does not list on that server; the plan shows each deletion.",
                        theme.warning,
                        &theme,
                    ))
                })
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(SPACE_4)
                        .child(
                            Button::new("studio-review", "Review changes")
                                .icon(Icon::Search)
                                .disabled(deploy_busy.is_some() || busy)
                                .on_click(cx.listener(|console, _, _, cx| review(console, cx))),
                        )
                        .child({
                            let button = Button::new("studio-apply", apply_label)
                                .icon(Icon::Upload)
                                .disabled(!can_apply || deploy_busy.is_some() || busy)
                                .on_click(cx.listener(|console, _, _, cx| apply(console, cx)));
                            if deletes { button.danger() } else { button.primary() }
                        })
                        .child(
                            Button::new("studio-rollback", "Roll back last deploy · Pro")
                                .ghost()
                                .icon(Icon::Lock)
                                .tooltip("Pro (Voltrus Tools Pro / Team): deploy history and one-click rollback")
                                .on_click(cx.listener(|console, _, _, cx| {
                                    console.state::<State>().pro = Some(1);
                                    cx.notify();
                                })),
                        ),
                )
                .when_some(deploy_busy, |this, busy| {
                    this.child(div().text_size(FONT_SMALL).text_color(theme.fg_muted).child(busy))
                })
                .when_some(deploy_error, |this, error| this.child(note(error, theme.danger, &theme)))
                .when_some(plan, |this, (plan, _)| this.child(plan_view(&plan, &theme)))
                .when_some(applied, |this, (plan, snapshot)| {
                    this.child(note(
                        format!(
                            "Deployed: {}.{}{} The server's project before this deploy is kept in {}.",
                            plan.summary(),
                            if plan.published.is_empty() {
                                String::new()
                            } else {
                                format!(" Published: {}.", plan.published.join(", "))
                            },
                            if plan.publish_requested.is_empty() {
                                String::new()
                            } else {
                                format!(" Publish requested: {}.", plan.publish_requested.join(", "))
                            },
                            snapshot.display()
                        ),
                        theme.success,
                        &theme,
                    ))
                })
                .when_some(last_snapshot.filter(|_| pro_open == Some(1)), |this, snapshot| {
                    this.child(note(
                        format!(
                            "Without Pro, the last snapshot can be applied by hand: voltrus project import \"{}\" --mode replace (on the server, or post it with Review changes after opening it as a project).",
                            snapshot.display()
                        ),
                        theme.fg_muted,
                        &theme,
                    ))
                }),
        );

    let pro_card = card(&theme)
        .debug_selector(|| "studio-pro".into())
        .child(card_title(
            "Pro",
            None,
            Some(pill("Voltrus Tools Pro / Team", theme.accent).into_any_element()),
            &theme,
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_2)
                .p(SPACE_5)
                .children(PRO.iter().enumerate().map(|(index, (title, body))| {
                    let hover = theme.hover;
                    let chosen = pro_open == Some(index);
                    div()
                        .id(("studio-pro", index))
                        .flex()
                        .flex_col()
                        .gap(SPACE_1)
                        .px(SPACE_4)
                        .py(SPACE_3)
                        .rounded(RADIUS_MD)
                        .cursor_pointer()
                        .hover(move |this| this.bg(hover))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACE_3)
                                .child(vt_ui::icon(Icon::Lock, ICON_SM, theme.fg_dim))
                                .child(div().text_size(FONT_BODY).child(*title)),
                        )
                        .when(chosen, |this| {
                            this.child(
                                div()
                                    .pl(SPACE_8)
                                    .text_size(FONT_SMALL)
                                    .text_color(theme.fg_muted)
                                    .child(format!(
                                        "{body} Included with Voltrus Tools Pro or a Team seat; sign-in to Voltrus Connect from Studio comes next."
                                    )),
                            )
                        })
                        .on_click(cx.listener(move |console, _, _, cx| {
                            let state = console.state::<State>();
                            state.pro = if state.pro == Some(index) { None } else { Some(index) };
                            cx.notify();
                        }))
                })),
        );

    div()
        .id("project")
        .flex()
        .flex_col()
        .size_full()
        .overflow_y_scroll()
        .child(page_header(
            "Project",
            format!("{name} · Studio"),
            vec![
                pill(
                    if simulate { "Simulating" } else { "Live" },
                    if simulate {
                        theme.warning
                    } else {
                        theme.success
                    },
                )
                .into_any_element(),
            ],
            cx,
        ))
        .child(
            div()
                .flex()
                .gap(SPACE_8)
                .p(SPACE_9)
                .pb(LIST_TAIL)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(SPACE_8)
                        .child(project_card)
                        .child(inspections)
                        .child(deploy_card),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w(px(340.0))
                        .flex_none()
                        .gap(SPACE_8)
                        .child(simulation_card)
                        .child(pro_card),
                ),
        )
        .into_any_element()
}
