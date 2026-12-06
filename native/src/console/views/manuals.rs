//! From manuals (Spec → SCADA, docs/studio.md#spec--scada): a power meter's
//! manual and the engineer's needs become a project for the open Studio
//! project. The manual is uploaded to the Voltrus knowledge library (or
//! picked from it), the needs form says which meters and what to monitor,
//! the knowledge service proposes `site.yaml` with a manual page cited for
//! every register, the engineer reviews and may edit it, and the project's
//! runtime runs its dry run (`POST /api/v1/project/import?dry_run=true`,
//! the check `voltrus project import --dry-run` makes) before the import.
//! The import is a merge into the runtime, then *Save to files*; the
//! service's `generation.json` is kept in the project's `ai/` folder.
//!
//! The AI side is the console's to allow (`kb::access`): Voltrus AI Plus,
//! or the account's free AI imports.

use std::path::PathBuf;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, PathPromptOptions, Subscription, Window, div, px};
use voltrus_scada_native::api::studio::{Mode, Plan};
use voltrus_scada_native::connect;
use voltrus_scada_native::kb::{self, Access, Confidence, Document, Generated, KbError, Library};
use voltrus_scada_native::runtime::{Call, CallKey, Reply};
use vt_ui::Icon;
use vt_ui::components::{Button, field, pill, section_label};
use vt_ui::text_input::{InputEvent, TextInput};
use vt_ui::theme::*;

use super::studio::{connect_sign_in, connect_sign_out, note, plan_view, restore_connect, row};
use super::{LIST_TAIL, card, card_title, page_header};
use crate::console::studio as actions;
use crate::console::text_area::TextArea;
use crate::console::{Console, Page};

/// Where Voltrus AI Plus is sold (per seat, monthly or yearly).
const AI_PLUS_URL: &str = "https://voltrus.id/voltrus-tools/#ai-plus";

const STATUS: CallKey = CallKey::new("manuals.status");
const LIBRARY: CallKey = CallKey::new("manuals.library");
const UPLOAD: CallKey = CallKey::new("manuals.upload");
const POLL: CallKey = CallKey::new("manuals.poll");
const GENERATE: CallKey = CallKey::new("manuals.generate");
const PLAN: CallKey = CallKey::new("manuals.plan");
const IMPORT: CallKey = CallKey::new("manuals.import");

/// A recorded generate answer shown as the review (screenshots, demos): a
/// `POST /v1/scada/generate` response body.
pub const FIXTURE_ENV: &str = "VOLTRUS_STUDIO_MANUALS_FIXTURE";
/// How often a manual being read is asked about.
const POLL_EVERY: Duration = Duration::from_secs(4);

/// One meter row of the needs form.
struct MeterRow {
    name: Entity<TextInput>,
    ip: Entity<TextInput>,
    port: Entity<TextInput>,
    unit: Entity<TextInput>,
}

/// A meter row's fields: name, IP, port, unit id.
type MeterFields = (
    Entity<TextInput>,
    Entity<TextInput>,
    Entity<TextInput>,
    Entity<TextInput>,
);

/// The needs form.
struct Form {
    site: Entity<TextInput>,
    meters: Vec<MeterRow>,
    groups: Vec<String>,
    alarms: bool,
    voltage_pct: Entity<TextInput>,
    nominal_ln: Entity<TextInput>,
    pf_min: Entity<TextInput>,
    current_max: Entity<TextInput>,
    trends: bool,
    include_unverified: bool,
    notes: Entity<TextInput>,
}

/// The proposed project under review.
struct Review {
    generated: Generated,
    /// The project text, editable; the dry run and the import send it.
    yaml: Entity<TextArea>,
    editing: bool,
    /// What the (edited) project holds, or why it cannot be read.
    proposal: Result<kb::Proposal, String>,
    /// Shown from [`FIXTURE_ENV`], not asked for.
    recorded: bool,
    /// The register row whose quote and reason show.
    expanded: Option<usize>,
    _subscription: Subscription,
}

#[derive(Default)]
pub struct State {
    form: Option<Form>,
    libraries: Vec<Library>,
    documents: Vec<Document>,
    library_loaded: bool,
    /// The manual the project is generated from.
    chosen: Option<String>,
    /// Uploads waiting for their answer.
    uploading: usize,
    polling: bool,
    busy: Option<&'static str>,
    error: Option<String>,
    review: Option<Review>,
    /// The runtime's dry run of the reviewed project.
    plan: Option<Plan>,
    /// What the import did.
    imported: Option<String>,
    /// The status was asked for on this showing of the page.
    checked: bool,
    /// The manual and needs cards are open (folded to one line while a
    /// proposal is under review).
    inputs_folded: bool,
}

// ── Calls ──────────────────────────────────────────────────────────────

/// A knowledge call with the Connect token, renewed once when expired; the
/// reply is `(T, Option<new access token>)`.
fn ai_call<T, F, Fut>(console: &mut Console, key: CallKey, call: F) -> bool
where
    T: Send + 'static,
    F: Fn(kb::Client, String) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<T, KbError>> + Send + 'static,
{
    let Some(token) = console.studio.pro.access.clone() else {
        return false;
    };
    console.call(
        key,
        Call::new(move |_| async move {
            let base = connect::base();
            let client = kb::Client::new(&base);
            kb::with_token(&base, &token, |token| call(client.clone(), token)).await
        }),
    );
    true
}

/// The value of an [`ai_call`] reply; a renewed token is kept.
fn took<T: 'static>(console: &mut Console, reply: Reply) -> Result<T, String> {
    let (value, token) = reply.take::<(T, Option<String>)>()?;
    if let Some(token) = token {
        console.studio.pro.access = Some(token);
    }
    Ok(value)
}

fn access(console: &Console) -> Access {
    kb::access(
        console.studio.pro.access.is_some(),
        console.studio.pro.status.as_ref(),
    )
}

pub fn on_show(console: &mut Console, _: &mut Window, cx: &mut Context<Console>) {
    form(console, cx);
    restore_connect(console, cx);
    load_fixture(console, cx);
    console.state::<State>().checked = false;
    refresh(console, cx);
}

/// The account's status and the library, once signed in.
fn refresh(console: &mut Console, cx: &mut Context<Console>) {
    if console.studio.pro.access.is_none() || console.state::<State>().checked {
        return;
    }
    console.state::<State>().checked = true;
    ai_call(console, STATUS, |client, token| async move {
        client.status(&token).await
    });
    ai_call(console, LIBRARY, |client, token| async move {
        client.library_documents(&token).await
    });
    cx.notify();
}

fn load_fixture(console: &mut Console, cx: &mut Context<Console>) {
    if console.state::<State>().review.is_some() {
        return;
    }
    let Some(path) = std::env::var_os(FIXTURE_ENV).filter(|path| !path.is_empty()) else {
        return;
    };
    let path = PathBuf::from(path);
    match std::fs::read_to_string(&path)
        .map_err(|error| format!("{}: {error}", path.display()))
        .and_then(|body| kb::parse_generated(&body))
    {
        Ok(generated) => show_review(console, generated, true, cx),
        Err(error) => console.state::<State>().error = Some(error),
    }
}

fn input(placeholder: &str, text: &str, cx: &mut Context<Console>) -> Entity<TextInput> {
    let placeholder = placeholder.to_owned();
    let text = text.to_owned();
    cx.new(|cx| TextInput::new(cx).placeholder(placeholder).text(text))
}

fn meter_row(cx: &mut Context<Console>) -> MeterRow {
    MeterRow {
        name: input("MDP-1", "", cx),
        ip: cx.new(|cx| TextInput::new(cx).placeholder("10.0.3.11").mono()),
        port: cx.new(|cx| TextInput::new(cx).placeholder("502").mono()),
        unit: cx.new(|cx| TextInput::new(cx).placeholder("1").mono()),
    }
}

fn form(console: &mut Console, cx: &mut Context<Console>) {
    if console.state::<State>().form.is_some() {
        return;
    }
    let defaults = kb::NeedsInput::default();
    let site_name = console
        .studio
        .open
        .as_ref()
        .map(|open| open.project.name())
        .unwrap_or_default();
    let form = Form {
        site: input("Plant A main switchboard", &site_name, cx),
        meters: vec![meter_row(cx)],
        groups: defaults.groups,
        alarms: defaults.alarms,
        voltage_pct: input("10", &defaults.voltage_pct, cx),
        nominal_ln: input("230", &defaults.nominal_ln, cx),
        pf_min: input("0.85", &defaults.pf_min, cx),
        current_max: input("none", "", cx),
        trends: defaults.trends,
        include_unverified: false,
        notes: input("Anything the plan should know (optional)", "", cx),
    };
    console.state::<State>().form = Some(form);
}

fn needs_input(form: &Form, cx: &Context<Console>) -> kb::NeedsInput {
    let text = |input: &Entity<TextInput>| input.read(cx).value().to_owned();
    kb::NeedsInput {
        site_name: text(&form.site),
        meters: form
            .meters
            .iter()
            .map(|row| kb::MeterInput {
                name: text(&row.name),
                ip: text(&row.ip),
                port: text(&row.port),
                unit_id: text(&row.unit),
            })
            .collect(),
        groups: form.groups.clone(),
        alarms: form.alarms,
        voltage_pct: text(&form.voltage_pct),
        nominal_ln: text(&form.nominal_ln),
        pf_min: text(&form.pf_min),
        current_max: text(&form.current_max),
        trends: form.trends,
        notes: text(&form.notes),
    }
}

/// *Upload manuals…*: each PDF picked goes to the knowledge library.
fn choose_files(_: &mut Console, cx: &mut Context<Console>) {
    let prompt = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: Some("Upload".into()),
    });
    cx.spawn(async move |this, cx| {
        if let Ok(Ok(Some(paths))) = prompt.await {
            let _ = this.update(cx, |console, cx| upload(console, paths, cx));
        }
    })
    .detach();
}

fn upload(console: &mut Console, paths: Vec<PathBuf>, cx: &mut Context<Console>) {
    let library = kb::upload_library(access(console), &console.state::<State>().libraries);
    let mut errors = Vec::new();
    for path in paths {
        let bytes = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
        if let Err(error) = kb::check_upload(&path, bytes) {
            errors.push(error);
            continue;
        }
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "manual.pdf".into());
        let library = library.clone();
        let sent = ai_call(console, UPLOAD, move |client, token| {
            let (path, name, library) = (path.clone(), name.clone(), library.clone());
            async move {
                let bytes = std::fs::read(&path).map_err(|error| {
                    KbError::Failed(format!("Cannot read {}: {error}", path.display()))
                })?;
                client.upload(&token, &library, &name, bytes).await
            }
        });
        if sent {
            console.state::<State>().uploading += 1;
        }
    }
    let state = console.state::<State>();
    state.error = (!errors.is_empty()).then(|| errors.join("\n"));
    cx.notify();
}

/// Ask again about the manuals still being read, in a few seconds.
fn schedule_poll(console: &mut Console, cx: &mut Context<Console>) {
    let state = console.state::<State>();
    if state.polling || state.documents.iter().all(Document::settled) {
        return;
    }
    state.polling = true;
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(POLL_EVERY).await;
        let _ = this.update(cx, |console, cx| {
            console.state::<State>().polling = false;
            poll(console, cx);
        });
    })
    .detach();
}

fn poll(console: &mut Console, cx: &mut Context<Console>) {
    let reading: Vec<String> = console
        .state::<State>()
        .documents
        .iter()
        .filter(|document| !document.settled())
        .map(|document| document.id.clone())
        .collect();
    for id in reading {
        ai_call(console, POLL, move |client, token| {
            let id = id.clone();
            async move { client.document(&token, &id).await }
        });
    }
    cx.notify();
}

fn generate(console: &mut Console, cx: &mut Context<Console>) {
    let state = console.state::<State>();
    let Some(form) = &state.form else { return };
    let Some(document) = state.chosen.clone() else {
        state.error = Some("Choose the manual to read the registers from.".into());
        cx.notify();
        return;
    };
    let include_unverified = form.include_unverified;
    let needs = match kb::needs_json(&needs_input(form, cx)) {
        Ok(needs) => needs,
        Err(error) => {
            console.state::<State>().error = Some(error);
            cx.notify();
            return;
        }
    };
    let sent = ai_call(console, GENERATE, move |client, token| {
        let (document, needs) = (document.clone(), needs.clone());
        async move {
            client
                .generate(&token, &document, &needs, include_unverified)
                .await
        }
    });
    if sent {
        let state = console.state::<State>();
        state.busy = Some("Generating the project from the manual (about a minute)…");
        state.error = None;
    }
    cx.notify();
}

fn show_review(
    console: &mut Console,
    generated: Generated,
    recorded: bool,
    cx: &mut Context<Console>,
) {
    let yaml_text = generated.site_yaml.clone();
    let yaml = cx.new(|cx| TextArea::new(22, cx).text(yaml_text));
    let subscription = cx.subscribe(&yaml, |console, area, event: &InputEvent, cx| {
        if *event != InputEvent::Changed {
            return;
        }
        let text = area.read(cx).value().to_owned();
        let state = console.state::<State>();
        state.plan = None;
        state.imported = None;
        if let Some(review) = &mut state.review {
            review.proposal = kb::proposal(&text);
        }
        cx.notify();
    });
    let proposal = kb::proposal(&generated.site_yaml);
    let state = console.state::<State>();
    state.plan = None;
    state.imported = None;
    state.inputs_folded = true;
    state.review = Some(Review {
        generated,
        yaml,
        editing: false,
        proposal,
        recorded,
        expanded: None,
        _subscription: subscription,
    });
}

fn project_text(console: &mut Console, cx: &Context<Console>) -> Option<String> {
    console
        .state::<State>()
        .review
        .as_ref()
        .map(|review| review.yaml.read(cx).value().to_owned())
}

/// The runtime's dry run of the reviewed project (merge).
fn dry_run(console: &mut Console, cx: &mut Context<Console>) {
    let Some(yaml) = project_text(console, cx) else {
        return;
    };
    let state = console.state::<State>();
    state.busy = Some("Checking the project against the runtime (dry run)…");
    state.error = None;
    state.plan = None;
    console.call(
        PLAN,
        Call::new(
            move |api| async move { api.import_project(yaml, Mode::Merge, true, false).await },
        ),
    );
    cx.notify();
}

/// Import the reviewed project into the runtime (merge), after its dry run.
fn import(console: &mut Console, cx: &mut Context<Console>) {
    let Some(yaml) = project_text(console, cx) else {
        return;
    };
    let state = console.state::<State>();
    state.busy = Some("Importing into the project…");
    state.error = None;
    console.call(
        IMPORT,
        Call::new(
            move |api| async move { api.import_project(yaml, Mode::Merge, false, false).await },
        ),
    );
    cx.notify();
}

pub fn on_reply(console: &mut Console, key: CallKey, reply: Reply, cx: &mut Context<Console>) {
    if key == STATUS {
        match took::<connect::AiStatus>(console, reply) {
            Ok(status) => console.studio.pro.status = Some(status),
            Err(error) => console.state::<State>().error = Some(error),
        }
    } else if key == LIBRARY {
        match took::<(Vec<Library>, Vec<Document>)>(console, reply) {
            Ok((libraries, documents)) => {
                let state = console.state::<State>();
                state.libraries = libraries;
                state.library_loaded = true;
                // Keep the ones uploaded meanwhile.
                for document in documents {
                    if !state.documents.iter().any(|d| d.id == document.id) {
                        state.documents.push(document);
                    }
                }
                if state.chosen.is_none() {
                    state.chosen = state
                        .documents
                        .iter()
                        .find(|document| document.ready())
                        .map(|document| document.id.clone());
                }
                schedule_poll(console, cx);
            }
            Err(error) => console.state::<State>().error = Some(error),
        }
    } else if key == UPLOAD || key == POLL {
        let uploaded = key == UPLOAD;
        let result = took::<Document>(console, reply);
        let state = console.state::<State>();
        if uploaded {
            state.uploading = state.uploading.saturating_sub(1);
        }
        match result {
            Ok(document) => {
                if uploaded || (document.ready() && state.chosen.is_none()) {
                    state.chosen = Some(document.id.clone());
                }
                match state.documents.iter_mut().find(|d| d.id == document.id) {
                    Some(known) => *known = document,
                    None => state.documents.insert(0, document),
                }
                if uploaded {
                    // The upload may have spent a free import.
                    state.checked = false;
                    refresh(console, cx);
                }
                schedule_poll(console, cx);
            }
            Err(error) => state.error = Some(error),
        }
    } else if key == GENERATE {
        console.state::<State>().busy = None;
        match took::<Generated>(console, reply) {
            Ok(generated) => {
                eprintln!(
                    "voltrus-native: manuals: generated from {} ({} registers, valid: {})",
                    generated.generation.source.document,
                    generated.generation.registers.len(),
                    generated.validation.valid
                );
                show_review(console, generated, false, cx);
                console.state::<State>().checked = false;
                refresh(console, cx);
            }
            Err(error) => console.state::<State>().error = Some(error),
        }
    } else if key == PLAN {
        let state = console.state::<State>();
        state.busy = None;
        match reply.take::<Plan>() {
            Ok(plan) => state.plan = Some(plan),
            Err(error) => state.error = Some(format!("The dry run refused the project:\n{error}")),
        }
    } else if key == IMPORT {
        console.state::<State>().busy = None;
        match reply.take::<Plan>() {
            Ok(plan) => imported(console, plan, cx),
            Err(error) => {
                console.state::<State>().error = Some(format!("The import failed: {error}"))
            }
        }
    }
    cx.notify();
}

/// After the import: `generation.json` kept in the project, the runtime
/// saved to the files, the inspections run again (by the save).
fn imported(console: &mut Console, plan: Plan, cx: &mut Context<Console>) {
    let root = console
        .studio
        .open
        .as_ref()
        .map(|open| open.project.root.clone());
    let kept = match (&root, &console.state::<State>().review) {
        (Some(root), Some(review)) => {
            Some(kb::save_generation(root, &review.generated.generation_json))
        }
        _ => None,
    };
    let mut text = format!("Imported: {}.", plan.summary());
    match kept {
        Some(Ok(path)) => text.push_str(&format!(
            " The citations (generation.json) are kept in {}.",
            path.display()
        )),
        Some(Err(error)) => text.push_str(&format!(" generation.json was not kept: {error}")),
        None => {}
    }
    text.push_str(" Saved to the project files; see the Project page for the inspections.");
    let state = console.state::<State>();
    state.imported = Some(text);
    state.plan = None;
    console.refresh_tags();
    actions::save(console, cx);
}

// ── Drawing ────────────────────────────────────────────────────────────

fn muted(text: impl Into<gpui::SharedString>, theme: &Theme) -> AnyElement {
    div()
        .text_size(FONT_SMALL)
        .text_color(theme.fg_muted)
        .child(text.into())
        .into_any_element()
}

/// A switch drawn as a check row.
fn check(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    on: bool,
    theme: &Theme,
    toggle: impl Fn(&mut Console) + 'static,
    cx: &Context<Console>,
) -> AnyElement {
    let hover = theme.hover;
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(SPACE_3)
        .px(SPACE_3)
        .py(SPACE_1)
        .rounded(RADIUS_MD)
        .cursor_pointer()
        .hover(move |this| this.bg(hover))
        .child(if on {
            vt_ui::icon(Icon::CircleCheck, ICON_SM, theme.accent)
        } else {
            vt_ui::icon(Icon::Circle, ICON_SM, theme.fg_dim)
        })
        .child(div().text_size(FONT_SMALL).child(label))
        .on_click(cx.listener(move |console, _, _, cx| {
            toggle(console);
            console.state::<State>().plan = None;
            cx.notify();
        }))
        .into_any_element()
}

fn form_mut(console: &mut Console) -> Option<&mut Form> {
    console.state::<State>().form.as_mut()
}

fn access_card(console: &mut Console, cx: &mut Context<Console>) -> AnyElement {
    let theme = theme(cx).clone();
    let access = access(console);
    let pro_busy = console.studio.pro.busy;
    let pro_error = console.studio.pro.error.clone();
    let badge = match access {
        Access::Plus {
            grandfathered: false,
        } => pill("AI Plus", theme.success).into_any_element(),
        Access::Plus {
            grandfathered: true,
        } => pill("Tools Pro · grandfathered", theme.success).into_any_element(),
        Access::Free { left, .. } => {
            pill(format!("{left} free imports left"), theme.accent).into_any_element()
        }
        Access::Locked { .. } => pill("Needs AI Plus", theme.warning).into_any_element(),
        Access::SignedOut | Access::Checking | Access::Unavailable => {
            pill("Voltrus AI", theme.fg_muted).into_any_element()
        }
    };
    let explain = match access {
        Access::SignedOut => "Sign in with your Voltrus account to use Spec → SCADA. Every account has 3 free AI imports; uploading a manual and generating a project use one each.".to_owned(),
        Access::Checking => "Checking what this account may use…".to_owned(),
        Access::Unavailable => "The AI is not available to this account right now. Spec → SCADA comes with Voltrus AI Plus or the account's free AI imports.".to_owned(),
        Access::Plus { grandfathered: false } => "Voltrus AI Plus: no import limit, manuals go to your team's knowledge library.".to_owned(),
        Access::Plus { grandfathered: true } => "Your Tools Pro subscription from before AI Plus includes the AI: no import limit.".to_owned(),
        Access::Free { left, limit } => format!(
            "{left} of your {limit} free AI imports left. Uploading a manual (to your personal library) and generating a project use one each; choosing a manual already read costs nothing. Voltrus AI Plus removes the limit and adds the team library."
        ),
        Access::Locked { limit } => format!(
            "Spec → SCADA is part of Voltrus AI Plus. The {limit} free AI imports of this account are used. AI Plus adds unlimited generation, the team knowledge library and the assistant, per seat. The dry run and the import of a project already generated stay free."
        ),
    };
    let signed_in = console.studio.pro.access.is_some();
    card(&theme)
        .debug_selector(|| "manuals-access".into())
        .child(card_title("Voltrus AI", None, Some(badge), &theme))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_4)
                .p(SPACE_7)
                .child(muted(explain, &theme))
                .when(
                    matches!(access, Access::Free { .. } | Access::Locked { .. }),
                    |this| {
                        this.child(
                            div().child(
                                Button::new("manuals-ai-plus", "Get AI Plus")
                                    .compact()
                                    .primary()
                                    .on_click(|_, _, cx| cx.open_url(AI_PLUS_URL)),
                            ),
                        )
                    },
                )
                .child(div().child(if signed_in {
                    Button::new("manuals-connect-out", "Sign out of Voltrus Connect")
                        .compact()
                        .ghost()
                        .on_click(cx.listener(|console, _, _, cx| {
                            connect_sign_out(console, cx);
                            let state = console.state::<State>();
                            state.checked = false;
                            state.libraries.clear();
                            state.documents.clear();
                            state.library_loaded = false;
                            state.chosen = None;
                        }))
                        .into_any_element()
                } else {
                    Button::new("manuals-connect", "Sign in to Voltrus Connect")
                        .primary()
                        .icon(Icon::LockOpen)
                        .disabled(pro_busy.is_some())
                        .on_click(cx.listener(|console, _, _, cx| {
                            console.state::<State>().checked = false;
                            connect_sign_in(console, cx);
                        }))
                        .into_any_element()
                }))
                .when_some(pro_busy, |this, busy| this.child(muted(busy, &theme)))
                .when_some(pro_error, |this, error| {
                    this.child(note(error, theme.danger, &theme))
                }),
        )
        .into_any_element()
}

fn how_card(theme: &Theme) -> AnyElement {
    let steps = [
        "Upload the meter's manual (PDF, up to 24 MB) or pick one your team already uploaded. It is read page by page; every register is checked against its page.",
        "Say which meters (name, IP, unit id) and what to monitor. IPs and unit ids only ever come from you.",
        "Generate: the AI picks a register for each value and says why; alarm limits are computed with their reason. One meter model per generation; run again for another model.",
        "Review the devices, tags and screens, each register with its manual page and confidence. Edit the project if needed.",
        "Dry run against this project's runtime, then import. The citations are kept in the project's ai/ folder.",
    ];
    card(theme)
        .child(card_title("How it works", None, None, theme))
        .child(div().flex().flex_col().gap(SPACE_3).p(SPACE_7).children(
            steps.iter().enumerate().map(|(index, step)| {
                div()
                    .flex()
                    .gap(SPACE_3)
                    .text_size(FONT_SMALL)
                    .child(
                        div()
                            .w(px(16.0))
                            .flex_none()
                            .font_family(MONO)
                            .text_color(theme.accent)
                            .child(format!("{}", index + 1)),
                    )
                    .child(div().flex_1().text_color(theme.fg_muted).child(*step))
            }),
        ))
        .into_any_element()
}

fn manual_card(console: &mut Console, cx: &mut Context<Console>) -> AnyElement {
    let theme = theme(cx).clone();
    let access = access(console);
    let state = console.state::<State>();
    let documents = state.documents.clone();
    let chosen = state.chosen.clone();
    let uploading = state.uploading;
    let loaded = state.library_loaded;
    let signed_in = access != Access::SignedOut;
    let upload_hint = match access {
        Access::Free { left: 1, .. } => {
            Some("One free import is left: keep it for the generation, from a manual already read.")
        }
        Access::Locked { .. } | Access::Unavailable => {
            Some("Uploading needs Voltrus AI Plus or a free AI import.")
        }
        _ => None,
    };
    let hover = theme.hover;
    card(&theme)
        .debug_selector(|| "manuals-manual".into())
        .child(card_title(
            "1 · Manual",
            (!documents.is_empty()).then_some(documents.len()),
            Some(
                Button::new("manuals-upload", "Upload manuals…")
                    .compact()
                    .icon(Icon::Upload)
                    .disabled(!access.can_upload())
                    .tooltip("PDF manuals or register maps, up to 24 MB each")
                    .on_click(cx.listener(|console, _, _, cx| choose_files(console, cx)))
                    .into_any_element(),
            ),
            &theme,
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_2)
                .p(SPACE_5)
                .when(!signed_in, |this| {
                    this.child(muted("Sign in to see your knowledge library and upload manuals.", &theme))
                })
                .when(signed_in && loaded && documents.is_empty() && uploading == 0, |this| {
                    this.child(muted(
                        "No manuals yet. Upload the meter's user manual or Modbus register map (the chapter with the register table).",
                        &theme,
                    ))
                })
                .when(signed_in && !loaded, |this| this.child(muted("Loading the library…", &theme)))
                .when(uploading > 0, |this| {
                    this.child(muted(format!("Uploading {uploading}…"), &theme))
                })
                .when_some(upload_hint, |this, hint| this.child(muted(hint, &theme)))
                .children(documents.into_iter().enumerate().map(|(index, document)| {
                    let selected = chosen.as_deref() == Some(document.id.as_str());
                    let ready = document.ready() && document.registers().is_none_or(|(n, _)| n > 0);
                    let id = document.id.clone();
                    let status_color = match document.status.as_str() {
                        "ready" if ready => theme.success,
                        "failed" => theme.danger,
                        "ready" => theme.warning,
                        _ => theme.fg_muted,
                    };
                    let device = document.device();
                    div()
                        .id(("manuals-doc", index))
                        .flex()
                        .items_start()
                        .gap(SPACE_4)
                        .px(SPACE_4)
                        .py(SPACE_3)
                        .rounded(RADIUS_MD)
                        .when(selected, |this| this.bg(theme.accent.alpha(0.12)))
                        .when(ready, |this| this.cursor_pointer().hover(move |this| this.bg(hover)))
                        .child(if selected {
                            vt_ui::icon(Icon::CircleCheck, ICON_SM, theme.accent)
                        } else {
                            vt_ui::icon(Icon::File, ICON_SM, theme.fg_dim)
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(SPACE_1)
                                .child(div().text_size(FONT_BODY).truncate().child(document.name.clone()))
                                .when_some(device, |this, device| {
                                    this.child(
                                        div()
                                            .text_size(FONT_SMALL)
                                            .text_color(theme.fg_muted)
                                            .truncate()
                                            .child(device),
                                    )
                                })
                                .child(
                                    div()
                                        .text_size(FONT_CAPTION)
                                        .text_color(status_color)
                                        .child(document.state_line()),
                                ),
                        )
                        .on_click(cx.listener(move |console, _, _, cx| {
                            if ready {
                                console.state::<State>().chosen = Some(id.clone());
                                cx.notify();
                            }
                        }))
                })),
        )
        .into_any_element()
}

fn needs_card(console: &mut Console, cx: &mut Context<Console>) -> AnyElement {
    let theme = theme(cx).clone();
    let access = access(console);
    let state = console.state::<State>();
    let ready_chosen = state
        .chosen
        .as_ref()
        .and_then(|id| state.documents.iter().find(|d| &d.id == id))
        .is_some_and(Document::ready);
    let busy = state.busy.is_some();
    let Some(form) = &state.form else {
        return div().into_any_element();
    };
    let (site, notes) = (form.site.clone(), form.notes.clone());
    let meters: Vec<MeterFields> = form
        .meters
        .iter()
        .map(|row| {
            (
                row.name.clone(),
                row.ip.clone(),
                row.port.clone(),
                row.unit.clone(),
            )
        })
        .collect();
    let groups = form.groups.clone();
    let (alarms, trends, include_unverified) = (form.alarms, form.trends, form.include_unverified);
    let (voltage_pct, nominal_ln, pf_min, current_max) = (
        form.voltage_pct.clone(),
        form.nominal_ln.clone(),
        form.pf_min.clone(),
        form.current_max.clone(),
    );
    let many = meters.len() > 1;
    let group_checks = |energy: bool, cx: &Context<Console>| -> Vec<AnyElement> {
        kb::GROUPS
            .iter()
            .enumerate()
            .filter(|(_, group)| group.energy == energy)
            .map(|(index, group)| {
                let on = groups.iter().any(|id| id == group.id);
                let id = group.id;
                check(
                    ("manuals-group", index),
                    group.label,
                    on,
                    &theme,
                    move |console| {
                        if let Some(form) = form_mut(console) {
                            if form.groups.iter().any(|g| g == id) {
                                form.groups.retain(|g| g != id);
                            } else {
                                form.groups.push(id.to_owned());
                            }
                        }
                    },
                    cx,
                )
            })
            .collect()
    };
    let energy = group_checks(true, cx);
    let quality = group_checks(false, cx);
    let generate_disabled = !access.can_generate() || !ready_chosen || busy;
    card(&theme)
        .debug_selector(|| "manuals-needs".into())
        .child(card_title("2 · What to monitor", None, None, &theme))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_6)
                .p(SPACE_7)
                .child(field("Site name", site, cx))
                .child(section_label("Meters", cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(SPACE_3)
                        .children(meters.into_iter().enumerate().map(|(index, (name, ip, port, unit))| {
                            div()
                                .flex()
                                .items_end()
                                .gap(SPACE_4)
                                .child(div().flex_1().min_w_0().child(field("Name", name, cx)))
                                .child(div().w(px(170.0)).child(field("IP address or host", ip, cx)))
                                .child(div().w(px(70.0)).child(field("Port", port, cx)))
                                .child(div().w(px(60.0)).child(field("Unit id", unit, cx)))
                                .when(many, |this| {
                                    this.child(
                                        Button::new(("manuals-meter-remove", index), "")
                                            .compact()
                                            .ghost()
                                            .icon(Icon::X)
                                            .tooltip("Remove this meter")
                                            .on_click(cx.listener(move |console, _, _, cx| {
                                                if let Some(form) = form_mut(console)
                                                    && index < form.meters.len()
                                                {
                                                    form.meters.remove(index);
                                                }
                                                cx.notify();
                                            })),
                                    )
                                })
                        }))
                        .child(div().child(
                            Button::new("manuals-meter-add", "Add a meter")
                                .compact()
                                .ghost()
                                .icon(Icon::Plus)
                                .on_click(cx.listener(|console, _, _, cx| {
                                    let row = meter_row(cx);
                                    if let Some(form) = form_mut(console) {
                                        form.meters.push(row);
                                    }
                                    cx.notify();
                                })),
                        )),
                )
                .child(
                    div()
                        .grid()
                        .grid_cols(2)
                        .gap(SPACE_6)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(SPACE_1)
                                .child(section_label("Energy", cx))
                                .children(energy),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(SPACE_1)
                                .child(section_label("Power quality", cx))
                                .children(quality),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(SPACE_3)
                        .child(section_label("Alarms and trends", cx))
                        .child(check(
                            "manuals-alarms",
                            "Alarms (ISA-18.2 limits with deadband and on-delay)",
                            alarms,
                            &theme,
                            |console| {
                                if let Some(form) = form_mut(console) {
                                    form.alarms = !form.alarms;
                                }
                            },
                            cx,
                        ))
                        .when(alarms, |this| {
                            this.child(
                                div()
                                    .grid()
                                    .grid_cols(4)
                                    .gap(SPACE_4)
                                    .child(field("Voltage band ±%", voltage_pct, cx))
                                    .child(field("Nominal V (L-N)", nominal_ln, cx))
                                    .child(field("Lowest PF", pf_min, cx))
                                    .child(field("Highest current (A)", current_max, cx)),
                            )
                        })
                        .child(check(
                            "manuals-trends",
                            "Trends on the screens",
                            trends,
                            &theme,
                            |console| {
                                if let Some(form) = form_mut(console) {
                                    form.trends = !form.trends;
                                }
                            },
                            cx,
                        ))
                        .child(check(
                            "manuals-unverified",
                            "Also use registers from scanned pages (not checked against a text layer)",
                            include_unverified,
                            &theme,
                            |console| {
                                if let Some(form) = form_mut(console) {
                                    form.include_unverified = !form.include_unverified;
                                }
                            },
                            cx,
                        )),
                )
                .child(field("Notes", notes, cx))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_5)
                        .child(
                            Button::new("manuals-generate", "Generate project")
                                .primary()
                                .icon(Icon::Play)
                                .disabled(generate_disabled)
                                .on_click(cx.listener(|console, _, _, cx| generate(console, cx))),
                        )
                        .child(muted(
                            match access {
                                Access::Free { .. } => "Uses one free AI import.",
                                Access::Plus { .. } => "About a minute; the manual is not sent again.",
                                Access::Locked { .. } | Access::Unavailable => "Needs Voltrus AI Plus.",
                                Access::SignedOut | Access::Checking => "Sign in first.",
                            },
                            &theme,
                        )),
                ),
        )
        .into_any_element()
}

/// The manual and the needs in one line while a proposal is reviewed.
fn folded_inputs(console: &mut Console, cx: &mut Context<Console>) -> AnyElement {
    let theme = theme(cx).clone();
    let state = console.state::<State>();
    let manual = state
        .chosen
        .as_ref()
        .and_then(|id| state.documents.iter().find(|d| &d.id == id))
        .map(|document| document.name.clone())
        .or_else(|| {
            state
                .review
                .as_ref()
                .map(|review| review.generated.generation.source.document.clone())
        })
        .unwrap_or_default();
    let meters = state.review.as_ref().map_or(0, |review| {
        review
            .generated
            .generation_json
            .pointer("/needs/meters")
            .and_then(serde_json::Value::as_array)
            .map_or(0, Vec::len)
    });
    card(&theme)
        .debug_selector(|| "manuals-inputs".into())
        .child(
            div()
                .flex()
                .items_center()
                .gap(SPACE_4)
                .px(SPACE_7)
                .py(SPACE_5)
                .child(vt_ui::icon(Icon::File, ICON_SM, theme.accent))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(FONT_SMALL)
                        .child(format!(
                            "1 · {manual}   2 · {meters} meter{}",
                            if meters == 1 { "" } else { "s" }
                        )),
                )
                .child(
                    Button::new("manuals-unfold", "Change the manual or the needs")
                        .compact()
                        .ghost()
                        .icon(Icon::Pencil)
                        .on_click(cx.listener(|console, _, _, cx| {
                            console.state::<State>().inputs_folded = false;
                            cx.notify();
                        })),
                ),
        )
        .into_any_element()
}

fn confidence_color(confidence: Confidence, theme: &Theme) -> gpui::Hsla {
    match confidence {
        Confidence::High => theme.success,
        Confidence::Medium => theme.warning,
        Confidence::Low => theme.danger,
    }
}

fn review_card(console: &mut Console, cx: &mut Context<Console>) -> Option<AnyElement> {
    let theme = theme(cx).clone();
    let state = console.state::<State>();
    let review = state.review.as_ref()?;
    let generation = review.generated.generation.clone();
    let validation = review.generated.validation.clone();
    let proposal = review.proposal.clone();
    let (editing, recorded, expanded) = (review.editing, review.recorded, review.expanded);
    let yaml = review.yaml.clone();
    let cost = review.generated.cost_usd;
    let source = &generation.source;
    let device = format!("{} {}", source.device.manufacturer, source.device.model);
    let numbering = match source.device.numbering.as_str() {
        "one_based" => "register numbers are one-based (address = number − 1)",
        "zero_based" => "register numbers are addresses (zero-based)",
        _ => "numbering not stated: read as one-based",
    };
    let word_order = match source.device.word_order.as_str() {
        "big" => "high word first",
        "swapped" => "low word first",
        _ => "word order not stated: high word first assumed",
    };
    let low = generation
        .registers
        .iter()
        .filter(|register| register.confidence() == Confidence::Low)
        .count();

    let registers = div()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .gap(SPACE_4)
                .px(SPACE_4)
                .py(SPACE_2)
                .text_size(FONT_CAPTION)
                .text_color(theme.fg_dim)
                .child(div().w(px(150.0)).child("Value (role)"))
                .child(div().w(px(190.0)).child("Register"))
                .child(div().w(px(70.0)).child("Manual"))
                .child(div().w(px(80.0)).child("Confidence"))
                .child(div().flex_1().child("Why")),
        )
        .children(
            generation
                .registers
                .iter()
                .enumerate()
                .map(|(index, register)| {
                    let confidence = register.confidence();
                    let open = expanded == Some(index);
                    let hover = theme.hover;
                    div()
                        .id(("manuals-register", index))
                        .flex()
                        .flex_col()
                        .gap(SPACE_2)
                        .px(SPACE_4)
                        .py(SPACE_2)
                        .rounded(RADIUS_MD)
                        .cursor_pointer()
                        .hover(move |this| this.bg(hover))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACE_4)
                                .text_size(FONT_SMALL)
                                .child(
                                    div()
                                        .w(px(150.0))
                                        .font_family(MONO)
                                        .truncate()
                                        .child(register.role.clone()),
                                )
                                .child(
                                    div()
                                        .w(px(190.0))
                                        .font_family(MONO)
                                        .truncate()
                                        .child(register.summary()),
                                )
                                .child(
                                    div()
                                        .w(px(70.0))
                                        .text_color(theme.accent)
                                        .child(format!("p. {}", register.page)),
                                )
                                .child(div().w(px(80.0)).child(pill(
                                    confidence.label(),
                                    confidence_color(confidence, &theme),
                                )))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(theme.fg_muted)
                                        .child(register.reason.clone()),
                                ),
                        )
                        .when(open, |this| {
                            this.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(SPACE_2)
                                    .pl(SPACE_4)
                                    .text_size(FONT_SMALL)
                                    .child(
                                        div()
                                            .px(SPACE_4)
                                            .py(SPACE_2)
                                            .rounded(RADIUS_MD)
                                            .bg(theme.elevated)
                                            .font_family(MONO)
                                            .text_size(FONT_CAPTION)
                                            .child(format!(
                                                "Manual p. {}: “{}”",
                                                register.page,
                                                register
                                                    .quote
                                                    .as_deref()
                                                    .unwrap_or("(no quote)")
                                                    .trim()
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_color(theme.fg_muted)
                                            .child(register.reason.clone()),
                                    )
                                    .child(div().text_color(theme.fg_dim).child(format!(
                                        "{} · {}",
                                        confidence.why(),
                                        register.reference
                                    ))),
                            )
                        })
                        .on_click(cx.listener(move |console, _, _, cx| {
                            if let Some(review) = &mut console.state::<State>().review {
                                review.expanded = if review.expanded == Some(index) {
                                    None
                                } else {
                                    Some(index)
                                };
                            }
                            cx.notify();
                        }))
                }),
        );

    let proposal_view = match &proposal {
        Ok(proposal) => {
            let alarms = proposal.tags.iter().filter(|tag| tag.alarm).count();
            div()
                .flex()
                .flex_col()
                .gap(SPACE_4)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(SPACE_3)
                        .child(pill(
                            format!("{} devices", proposal.devices.len()),
                            theme.accent,
                        ))
                        .child(pill(format!("{} tags", proposal.tags.len()), theme.accent))
                        .child(pill(format!("{alarms} with alarms"), theme.warning))
                        .child(pill(
                            format!("{} screens", proposal.screens.len()),
                            theme.accent,
                        ))
                        .child(pill(
                            format!("{} equipment", proposal.equipment),
                            theme.fg_muted,
                        ))
                        .child(pill(
                            format!("{} device template", proposal.templates),
                            theme.fg_muted,
                        )),
                )
                .child(section_label("Devices", cx))
                .children(proposal.devices.iter().map(|device| {
                    let tags = proposal
                        .tags
                        .iter()
                        .filter(|tag| tag.device == device.id)
                        .count();
                    row_text(
                        &device.name,
                        format!(
                            "{}  unit {}  ·  {} registers  ·  {} tags",
                            device.address, device.unit_id, device.registers, tags
                        ),
                        &theme,
                    )
                }))
                .child(section_label("Screens", cx))
                .children(proposal.screens.iter().map(|screen| {
                    row_text(
                        &screen.name,
                        format!("{}  ·  {} tags", screen.id, screen.tags),
                        &theme,
                    )
                }))
                .into_any_element()
        }
        Err(error) => note(error.clone(), theme.danger, &theme),
    };

    Some(
        card(&theme)
            .debug_selector(|| "manuals-review".into())
            .child(card_title(
                "3 · Proposed project",
                None,
                Some(if recorded {
                    pill("Recorded answer", theme.fg_muted).into_any_element()
                } else if validation.valid {
                    pill("Schema check passed", theme.success).into_any_element()
                } else {
                    pill("Schema check failed", theme.danger).into_any_element()
                }),
                &theme,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACE_6)
                    .p(SPACE_7)
                    .child(row("Manual", source.document.clone(), &theme))
                    .child(row("Device", device.trim().to_owned(), &theme))
                    .child(row("Addressing", format!("{numbering}; {word_order}"), &theme))
                    .when_some(cost, |this, cost| {
                        this.child(row("AI cost", format!("${cost:.3}"), &theme))
                    })
                    .children(validation.errors.iter().map(|error| {
                        note(format!("Schema: {error}"), theme.danger, &theme)
                    }))
                    .when(low > 0, |this| {
                        this.child(note(
                            format!("{low} registers come from scanned pages: read one value of each on the meter before relying on it."),
                            theme.warning,
                            &theme,
                        ))
                    })
                    .child(section_label(
                        "Registers: every value cites its manual page (click a row for the quote)",
                        cx,
                    ))
                    .child(registers)
                    .when(!generation.missing.is_empty(), |this| {
                        this.child(note(
                            format!(
                                "Not in this manual: {}",
                                generation
                                    .missing
                                    .iter()
                                    .map(|missing| format!("{} ({})", missing.role, missing.why))
                                    .collect::<Vec<_>>()
                                    .join("; ")
                            ),
                            theme.warning,
                            &theme,
                        ))
                    })
                    .when(!generation.alarms.is_empty(), |this| {
                        this.child(section_label("Alarm limits", cx)).child(
                            div().flex().flex_col().gap(SPACE_1).children(
                                generation.alarms.iter().map(|alarm| {
                                    div()
                                        .flex()
                                        .gap(SPACE_4)
                                        .text_size(FONT_SMALL)
                                        .child(div().w(px(150.0)).font_family(MONO).child(alarm.role.clone()))
                                        .child(div().w(px(330.0)).font_family(MONO).child(alarm.summary()))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(theme.fg_muted)
                                                .child(alarm.reason.clone()),
                                        )
                                }),
                            ),
                        )
                    })
                    .when(!generation.notes.is_empty(), |this| {
                        this.child(section_label("Notes from the plan", cx)).child(
                            div().flex().flex_col().gap(SPACE_1).children(
                                generation
                                    .notes
                                    .iter()
                                    .map(|text| muted(format!("• {text}"), &theme)),
                            ),
                        )
                    })
                    .child(proposal_view)
                    .child(
                        div()
                            .flex()
                            .gap(SPACE_4)
                            .child(
                                Button::new(
                                    "manuals-edit",
                                    if editing { "Hide the project YAML" } else { "Edit the project YAML" },
                                )
                                .compact()
                                .icon(Icon::Pencil)
                                .on_click(cx.listener(|console, _, window, cx| {
                                    if let Some(review) = &mut console.state::<State>().review {
                                        review.editing = !review.editing;
                                        if review.editing {
                                            review.yaml.update(cx, |area, _| area.focus(window));
                                        }
                                    }
                                    cx.notify();
                                })),
                            )
                            .when(editing, |this| {
                                this.child(
                                    Button::new("manuals-reset", "Back to the generated project")
                                        .compact()
                                        .ghost()
                                        .icon(Icon::RefreshCw)
                                        .on_click(cx.listener(|console, _, _, cx| {
                                            let Some(review) = console.state::<State>().review.take() else {
                                                return;
                                            };
                                            let recorded = review.recorded;
                                            show_review(console, review.generated, recorded, cx);
                                            if let Some(review) = &mut console.state::<State>().review {
                                                review.editing = true;
                                            }
                                            cx.notify();
                                        })),
                                )
                            }),
                    )
                    .when(editing, |this| {
                        this.child(
                            div()
                                .rounded(RADIUS_MD)
                                .border_1()
                                .border_color(theme.border)
                                .font_family(MONO)
                                .text_size(FONT_SMALL)
                                .child(yaml),
                        )
                    }),
            )
            .into_any_element(),
    )
}

fn row_text(name: &str, detail: String, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .gap(SPACE_4)
        .text_size(FONT_SMALL)
        .child(
            div()
                .w(px(180.0))
                .flex_none()
                .truncate()
                .child(name.to_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(MONO)
                .text_color(theme.fg_muted)
                .child(detail),
        )
        .into_any_element()
}

fn import_card(console: &mut Console, cx: &mut Context<Console>) -> Option<AnyElement> {
    let theme = theme(cx).clone();
    let project = console.studio.open.as_ref().map(|open| open.project.name());
    let state = console.state::<State>();
    let review = state.review.as_ref()?;
    let readable = review.proposal.is_ok();
    let plan = state.plan.clone();
    let imported = state.imported.clone();
    let busy = state.busy.is_some();
    let can_import = plan.as_ref().is_some_and(Plan::has_changes);
    Some(
        card(&theme)
            .debug_selector(|| "manuals-import".into())
            .child(card_title("4 · Dry run and import", None, None, &theme))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACE_6)
                    .p(SPACE_7)
                    .child(muted(
                        format!(
                            "The project above is checked by the runtime of {} with a dry run (the same check as voltrus project import --dry-run); nothing changes until you import. The import merges it into the project, then saves to the files.",
                            project.as_deref().unwrap_or("the open project")
                        ),
                        &theme,
                    ))
                    .child(
                        div()
                            .flex()
                            .gap(SPACE_4)
                            .child(
                                Button::new("manuals-dry-run", "Dry run")
                                    .icon(Icon::Search)
                                    .disabled(!readable || busy)
                                    .on_click(cx.listener(|console, _, _, cx| dry_run(console, cx))),
                            )
                            .child(
                                Button::new("manuals-import-apply", "Import into the project")
                                    .primary()
                                    .icon(Icon::Download)
                                    .disabled(!can_import || busy)
                                    .on_click(cx.listener(|console, _, _, cx| import(console, cx))),
                            ),
                    )
                    .when_some(plan, |this, plan| this.child(plan_view(&plan, &theme)))
                    .when_some(imported, |this, text| this.child(note(text, theme.success, &theme))),
            )
            .into_any_element(),
    )
}

pub fn render(console: &mut Console, _: &mut Window, cx: &mut Context<Console>) -> AnyElement {
    let theme = theme(cx).clone();
    form(console, cx);
    // Signed in from this page (or elsewhere) since it showed.
    refresh(console, cx);
    let Some(name) = console.studio.open.as_ref().map(|open| open.project.name()) else {
        return div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(theme.fg_muted)
            .child("Open or start a Studio project first.")
            .into_any_element();
    };
    let state = console.state::<State>();
    let busy = state.busy;
    let error = state.error.clone();
    let access = access_card(console, cx);
    let (manual, needs) = if console.state::<State>().inputs_folded {
        (folded_inputs(console, cx), None)
    } else {
        (manual_card(console, cx), Some(needs_card(console, cx)))
    };
    let review = review_card(console, cx);
    let import = import_card(console, cx);
    div()
        .id("manuals")
        .flex()
        .flex_col()
        .size_full()
        .overflow_y_scroll()
        .child(page_header(
            "From manuals",
            format!("{name} · Spec → SCADA"),
            vec![
                Button::new("manuals-project", "Project")
                    .compact()
                    .ghost()
                    .icon(Icon::Folder)
                    .on_click(cx.listener(|console, _, window, cx| {
                        console.show(Page::Project, window, cx);
                    }))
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
                        .when_some(busy, |this, busy| {
                            this.child(note(busy, theme.accent, &theme))
                        })
                        .when_some(error, |this, error| {
                            this.child(
                                div()
                                    .id("manuals-error")
                                    .cursor_pointer()
                                    .child(note(error, theme.danger, &theme))
                                    .on_click(cx.listener(|console, _, _, cx| {
                                        console.state::<State>().error = None;
                                        cx.notify();
                                    })),
                            )
                        })
                        .child(manual)
                        .children(needs)
                        .children(review)
                        .children(import),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w(px(320.0))
                        .flex_none()
                        .gap(SPACE_8)
                        .child(access)
                        .child(how_card(&theme)),
                ),
        )
        .into_any_element()
}
