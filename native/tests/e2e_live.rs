//! Live end-to-end test against a running voltrus server.
//! Opt-in: only runs when VOLTRUS_E2E_URL / VOLTRUS_E2E_PASSWORD are set.
//!
//! It acknowledges one open alarm and then all of them, makes a generic
//! REST call through the runtime, walks the alarm management paths
//! (summary, history, analytics, a shelve with a reason and its journal
//! and audit entries, the unshelve), changes the user's password and changes
//! it back (the user ends with the password it started with), and checks
//! that signing out revokes the session's refresh token.
//!
//!   VOLTRUS_E2E_URL=http://localhost:3100 \
//!   VOLTRUS_E2E_USERNAME=admin \
//!   VOLTRUS_E2E_PASSWORD=... \
//!   cargo test -p voltrus-scada-native --test e2e_live -- --nocapture

use std::time::Duration;

use voltrus_scada_native::api::{Alarm, REFRESH_COOKIE, Version, VoltrusApi};
use voltrus_scada_native::api::{
    AlarmAnalyticsEntry, AlarmAuditEntry, AlarmJournalEntry, AlarmSummary,
};
use voltrus_scada_native::runtime::{self, Call, CallKey, Command, Event, Link};

/// `POST /api/v1/auth/refresh` with a refresh token: its status.
async fn refresh_status(base: &str, refresh: &str) -> reqwest::StatusCode {
    reqwest::Client::new()
        .post(format!("{base}/api/v1/auth/refresh"))
        .header("Cookie", format!("{REFRESH_COOKIE}={refresh}"))
        .send()
        .await
        .expect("the server answers refresh")
        .status()
}

/// Sign-out revokes the refresh token. A session's token refreshes (the
/// control) and one that signed out cannot. The control signed in first and
/// is checked last: the same user signing in and out afterwards leaves it
/// alone.
async fn logout_revokes_the_refresh_token(url: &str, user: &str, pass: &str) {
    let mut kept = VoltrusApi::new(url);
    kept.login(user, pass).await.expect("sign in");
    let kept_refresh = kept.refresh.clone().expect("a refresh cookie");
    let mut left = VoltrusApi::new(url);
    left.login(user, pass).await.expect("sign in");
    let left_refresh = left.refresh.clone().expect("a refresh cookie");
    left.logout().await.expect("sign out");
    assert_eq!(
        refresh_status(url, &left_refresh).await,
        reqwest::StatusCode::UNAUTHORIZED,
        "a signed-out session's refresh token is revoked"
    );
    assert!(
        refresh_status(url, &kept_refresh).await.is_success(),
        "another session's refresh token survives a sign-in and a sign-out"
    );
    println!("sign-out revoked the refresh token");
}

/// A renewal (`POST /auth/refresh`, as the runtime renews a session) hands
/// out a new token and refresh token and revokes the old refresh token; the
/// sign-out after it revokes the new one, so nothing the session held can
/// mint a session afterwards.
async fn a_renewal_rotates_the_refresh_token(url: &str, user: &str, pass: &str) {
    let mut api = VoltrusApi::new(url);
    api.login(user, pass).await.expect("sign in");
    let first_refresh = api.refresh.clone().expect("a refresh token");
    api.refresh_session().await.expect("renewed");
    let renewed = api.refresh.clone().expect("a new refresh token");
    assert_ne!(renewed, first_refresh, "a new refresh token");
    assert_eq!(
        refresh_status(url, &first_refresh).await,
        reqwest::StatusCode::UNAUTHORIZED,
        "the renewal revoked the refresh token it sent"
    );
    let _: Version = api
        .get_json("/api/v1/version")
        .await
        .expect("the renewed token works");
    api.logout().await.expect("sign out");
    assert_eq!(
        refresh_status(url, &renewed).await,
        reqwest::StatusCode::UNAUTHORIZED,
        "signing out after a renewal revokes the renewed refresh token"
    );
    println!("a renewal rotated the refresh token; sign-out revoked the new one");
}

async fn next(events: &async_channel::Receiver<Event>) -> Option<Event> {
    tokio::time::timeout(Duration::from_millis(500), events.recv())
        .await
        .ok()
        .and_then(Result::ok)
}

/// The first event `pick` takes within `secs` seconds.
async fn wait_for<T>(
    events: &async_channel::Receiver<Event>,
    secs: u64,
    mut pick: impl FnMut(Event) -> Option<T>,
) -> Option<T> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    while tokio::time::Instant::now() < deadline {
        if let Some(found) = next(events).await.and_then(&mut pick) {
            return Some(found);
        }
    }
    None
}

#[tokio::test]
async fn live_login_sensors_ws_stream() {
    let Ok(url) = std::env::var("VOLTRUS_E2E_URL") else {
        eprintln!("skipping: VOLTRUS_E2E_URL not set");
        return;
    };
    let user = std::env::var("VOLTRUS_E2E_USERNAME").unwrap_or_else(|_| "admin".into());
    let pass = std::env::var("VOLTRUS_E2E_PASSWORD").expect("VOLTRUS_E2E_PASSWORD");

    let (handle, events) = runtime::start().expect("runtime");

    // A wrong password must come back as a failed sign-in, not silence.
    handle.send(Command::SignIn {
        url: url.clone(),
        username: "no-such-user-probe".into(),
        password: "wrong".into(),
        code: None,
    });
    let mut refused = false;
    for _ in 0..30 {
        if let Some(Event::SignInFailed { .. }) = next(&events).await {
            refused = true;
            break;
        }
    }
    assert!(refused, "a bad sign-in produced no event");

    handle.send(Command::SignIn {
        url: url.clone(),
        username: user.clone(),
        password: pass.clone(),
        code: None,
    });
    let mut signed_in = false;
    let mut tags: Option<Vec<String>> = None;
    let mut live = false;
    let mut updates = 0usize;
    let mut history = false;
    let mut alarms: Option<Vec<Alarm>> = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while tokio::time::Instant::now() < deadline
        && !(signed_in && live && tags.is_some() && history && alarms.is_some() && updates > 0)
    {
        match next(&events).await {
            Some(Event::SignedIn { .. }) => signed_in = true,
            Some(Event::SignInFailed { message, .. }) => panic!("sign-in failed: {message}"),
            Some(Event::Tags(list)) => {
                let keys: Vec<String> = list.iter().map(|tag| tag.key.clone()).collect();
                handle.send(Command::Subscribe(keys.clone()));
                handle.send(Command::History {
                    range: "30m".into(),
                    keys: Vec::new(),
                });
                tags = Some(keys);
            }
            Some(Event::Link(Link::Live)) => live = true,
            Some(Event::Updates(batch)) => updates += batch.len(),
            Some(Event::History { .. }) => history = true,
            Some(Event::Alarms { alarms: list, .. }) => alarms = Some(list),
            _ => {}
        }
    }

    assert!(signed_in, "expected a successful sign-in");
    let tags = tags.expect("expected the tag list");
    assert!(!tags.is_empty(), "expected at least one tag");
    assert!(live, "expected the WebSocket to go live");
    assert!(history, "expected history for the tags");
    let alarms = alarms.expect("expected the open alarms");
    println!(
        "tags: {}, updates: {updates}, open alarms: {}",
        tags.len(),
        alarms.len()
    );
    if std::env::var_os("VOLTRUS_E2E_EXPECT_UPDATES").is_some() {
        assert!(updates > 0, "expected live tag updates from the simulators");
    } else if updates == 0 {
        eprintln!("note: no live tag updates; are protocol simulators running?");
    }

    // Acknowledge one open alarm; a later alarm list shows it acknowledged
    // (or resolved and gone).
    if let Some(id) = alarms
        .iter()
        .find(|alarm| alarm.acknowledged_at.is_none())
        .map(|alarm| alarm.id)
    {
        handle.send(Command::Acknowledge(id));
        let action = format!("Acknowledge alarm {id}");
        let mut done = false;
        let acknowledged = wait_for(&events, 30, |event| match event {
            Event::Done {
                action: finished,
                result,
            } if finished == action => {
                if let Err(error) = result {
                    panic!("acknowledging alarm {id} failed: {error}");
                }
                done = true;
                None
            }
            Event::Alarms { alarms: list, .. } if done => list
                .iter()
                .find(|alarm| alarm.id == id)
                .is_none_or(|alarm| alarm.acknowledged_at.is_some())
                .then_some(()),
            _ => None,
        })
        .await;
        assert!(
            acknowledged.is_some(),
            "alarm {id} never showed as acknowledged"
        );
        println!("acknowledged alarm {id}");
    } else {
        eprintln!("note: no unacknowledged alarm to acknowledge");
    }

    // Acknowledge all: `POST /api/v1/alarms` (the old native path got 405).
    handle.send(Command::AcknowledgeAll);
    let acknowledged_all = wait_for(&events, 20, |event| match event {
        Event::Done { action, result } if action == "Acknowledge all alarms" => Some(result),
        _ => None,
    })
    .await
    .expect("no answer to acknowledge all");
    if let Err(error) = acknowledged_all {
        panic!("acknowledging all alarms failed: {error}");
    }
    println!("acknowledged all alarms");

    // A generic REST call answers under its key, decoded off the UI thread.
    let key = CallKey::new("shell.version");
    handle.send(Command::Call {
        key,
        call: Call::get::<Version>("/api/v1/version"),
    });
    let version = wait_for(&events, 20, |event| match event {
        Event::Reply {
            key: answered,
            reply,
        } if answered == key => Some(reply.take::<Version>()),
        _ => None,
    })
    .await
    .expect("no reply to the version call");
    let version = version.unwrap_or_else(|error| panic!("the version call failed: {error}"));
    assert!(!version.version.is_empty(), "the server names its version");
    println!("server version {}", version.version);

    alarm_management(&handle, &events, &alarms).await;

    // Change the password and back. The session does not keep the password
    // it signed in with (renewals use the refresh token), so each change
    // names the current one; an empty one is refused.
    handle.send(Command::ChangePassword {
        current: String::new(),
        new: format!("{pass}-e2e-never"),
    });
    let refused = wait_for(&events, 20, |event| match event {
        Event::PasswordChanged(result) => Some(result),
        _ => None,
    })
    .await
    .expect("no answer to the password change");
    assert!(refused.is_err(), "no current password, no change");
    let temporary = format!("{pass}-e2e-temporary");
    for (current, new) in [(pass.clone(), temporary.clone()), (temporary, pass.clone())] {
        handle.send(Command::ChangePassword { current, new });
        let changed = wait_for(&events, 20, |event| match event {
            Event::PasswordChanged(result) => Some(result),
            _ => None,
        })
        .await
        .expect("no answer to the password change");
        if let Err(error) = changed {
            panic!("changing the password failed: {error}");
        }
    }

    // The original password still signs in.
    handle.send(Command::SignOut);
    handle.send(Command::SignIn {
        url: url.clone(),
        username: user.clone(),
        password: pass.clone(),
        code: None,
    });
    let signed_in = wait_for(&events, 20, |event| match event {
        Event::SignedIn { .. } => Some(Ok(())),
        Event::SignInFailed { message, .. } => Some(Err(message)),
        _ => None,
    })
    .await
    .expect("no answer to signing in again");
    if let Err(error) = signed_in {
        panic!("the original password no longer signs in: {error}");
    }
    println!("password changed and restored");
    handle.send(Command::Shutdown);

    logout_revokes_the_refresh_token(&url, &user, &pass).await;
    a_renewal_rotates_the_refresh_token(&url, &user, &pass).await;

    data_manager_sources_round_trip(&url, &user, &pass).await;
    shell_preferences_notifications_and_edition(&url, &user, &pass).await;
    operations_pages(&url, &user, &pass).await;
    admin_users_roles_keys_and_notification_rules(&url, &user, &pass).await;
}

/// [`call`], which must succeed.
async fn answer<T: Send + 'static>(
    handle: &runtime::Handle,
    events: &async_channel::Receiver<Event>,
    name: &'static str,
    request: Call,
) -> T {
    call(handle, events, CallKey::new(name), request)
        .await
        .unwrap_or_else(|error| panic!("{name} failed: {error}"))
}

/// `Command::RefreshTags`: the tag list as the server has it now.
async fn refreshed_tags(
    handle: &runtime::Handle,
    events: &async_channel::Receiver<Event>,
) -> Vec<voltrus_scada_native::api::DataSource> {
    handle.send(Command::RefreshTags);
    wait_for(events, 20, |event| match event {
        Event::Tags(list) => Some(list),
        _ => None,
    })
    .await
    .expect("a refreshed tag list")
}

/// Data Manager › Sources against the live plant, through the runtime as
/// the console does it: create a source (its settings sent as an object),
/// edit it, move it to the top, duplicate it, set and clear a per-tag
/// shortcut, list the Modbus devices and one device's registers, then
/// delete both sources and check the rest of the list kept its order.
async fn data_manager_sources_round_trip(url: &str, user: &str, pass: &str) {
    use serde::de::IgnoredAny;
    use serde_json::json;
    use voltrus_scada_native::api::{
        Created, Method, ModbusDevice, ModbusDeviceDetail, TagShortcuts,
    };

    let (handle, events) = runtime::start().expect("runtime");
    handle.send(Command::SignIn {
        url: url.to_owned(),
        username: user.to_owned(),
        password: pass.to_owned(),
        code: None,
    });
    let signed_in = wait_for(&events, 30, |event| match event {
        Event::SignInFailed { message, .. } => panic!("sign-in failed: {message}"),
        Event::Tags(list) => Some(list),
        _ => None,
    })
    .await
    .expect("the tag list after signing in");
    assert!(!signed_in.is_empty(), "the plant has data sources");

    // Create: POST /api/v1/data-sources.
    let key = format!("e2e_native_source_{}", std::process::id());
    let created: Created = answer(
        &handle,
        &events,
        "data.sources.save",
        Call::send::<Created>(
            Method::POST,
            "/api/v1/data-sources",
            json!({
                "key": key, "name": "E2E native source", "unit": "V", "color": "#22c55e",
                "min_val": 0.0, "max_val": 10.0, "warn_val": 7.0, "crit_val": 9.0,
                "base_val": 5.0, "decimals": 2, "source_type": "sine",
                "source_config": { "amplitude": 3, "low_warn": 1 }, "chart_type": "gauge",
            }),
        ),
    )
    .await;
    let list = refreshed_tags(&handle, &events).await;
    let row = list
        .iter()
        .find(|source| source.id == created.id)
        .expect("the new source is listed");
    assert_eq!(row.key, key);
    let config: serde_json::Value =
        serde_json::from_str(&row.source_config).expect("the settings are JSON");
    assert_eq!(
        config["amplitude"], 3,
        "settings sent as an object are stored as one"
    );
    println!("created data source {} ({key})", created.id);

    // Edit: PUT /api/v1/data-sources/{id}, with the alarm delays.
    answer::<IgnoredAny>(
        &handle,
        &events,
        "data.sources.save",
        Call::send::<IgnoredAny>(
            Method::PUT,
            format!("/api/v1/data-sources/{}", created.id),
            json!({ "name": "E2E native source edited", "on_delay_secs": 4, "off_delay_secs": 2 }),
        ),
    )
    .await;
    let list = refreshed_tags(&handle, &events).await;
    let row = list
        .iter()
        .find(|source| source.id == created.id)
        .expect("the edited source is listed");
    assert_eq!(row.name, "E2E native source edited");
    assert_eq!((row.on_delay_secs, row.off_delay_secs), (4, 2));

    // Reorder: PATCH /api/v1/data-sources/reorder with every id.
    let mut order: Vec<i64> = list.iter().map(|source| source.id).collect();
    order.retain(|id| *id != created.id);
    order.insert(0, created.id);
    // The plant's sources, in the order the reorder gives them.
    let plant: Vec<i64> = order[1..].to_vec();
    answer::<IgnoredAny>(
        &handle,
        &events,
        "data.sources.reorder",
        Call::send::<IgnoredAny>(
            Method::PATCH,
            "/api/v1/data-sources/reorder",
            json!({ "order": order }),
        ),
    )
    .await;
    let list = refreshed_tags(&handle, &events).await;
    assert_eq!(list[0].id, created.id, "the moved source comes first");

    // Duplicate: the copy under <key>_copy, its delays in a follow-up PUT.
    let copy: Created = answer(
        &handle,
        &events,
        "data.sources.duplicate",
        Call::send::<Created>(
            Method::POST,
            "/api/v1/data-sources",
            json!({
                "key": format!("{key}_copy"), "name": "E2E native source edited copy",
                "unit": "V", "color": "#22c55e", "min_val": 0.0, "max_val": 10.0,
                "warn_val": 7.0, "crit_val": 9.0, "base_val": 5.0, "decimals": 2,
                "source_type": "sine", "source_config": config, "chart_type": "gauge",
            }),
        ),
    )
    .await;
    answer::<IgnoredAny>(
        &handle,
        &events,
        "data.sources.duplicate",
        Call::send::<IgnoredAny>(
            Method::PUT,
            format!("/api/v1/data-sources/{}", copy.id),
            json!({ "on_delay_secs": 4, "off_delay_secs": 2 }),
        ),
    )
    .await;
    let list = refreshed_tags(&handle, &events).await;
    let row = list
        .iter()
        .find(|source| source.id == copy.id)
        .expect("the copy is listed");
    assert_eq!(row.key, format!("{key}_copy"));
    assert_eq!((row.on_delay_secs, row.off_delay_secs), (4, 2));

    // Per-tag shortcut: PUT /api/v1/shortcuts replaces the user's map.
    let before: TagShortcuts = answer(
        &handle,
        &events,
        "data.sources.shortcuts",
        Call::get::<TagShortcuts>("/api/v1/shortcuts"),
    )
    .await;
    let kept: serde_json::Map<String, serde_json::Value> = before
        .by_id()
        .into_iter()
        .map(|(id, combo)| (id.to_string(), json!(combo)))
        .collect();
    let mut with = kept.clone();
    with.insert(created.id.to_string(), json!("Mod+Shift+9"));
    for (map, expected) in [(with, Some("Mod+Shift+9")), (kept, None)] {
        answer::<IgnoredAny>(
            &handle,
            &events,
            "data.sources.save",
            Call::send::<IgnoredAny>(
                Method::PUT,
                "/api/v1/shortcuts",
                serde_json::Value::Object(map),
            ),
        )
        .await;
        let now: TagShortcuts = answer(
            &handle,
            &events,
            "data.sources.shortcuts",
            Call::get::<TagShortcuts>("/api/v1/shortcuts"),
        )
        .await;
        assert_eq!(
            now.by_id().get(&created.id).map(String::as_str),
            expected,
            "the shortcut is set, then cleared"
        );
    }

    // The Modbus devices a source can read, and one device's registers.
    let devices: Vec<ModbusDevice> = answer(
        &handle,
        &events,
        "data.sources.devices",
        Call::get::<Vec<ModbusDevice>>("/api/v1/modbus-devices"),
    )
    .await;
    let device = devices.first().expect("the solar farm has Modbus devices");
    let detail: ModbusDeviceDetail = answer(
        &handle,
        &events,
        "data.sources.registers",
        Call::get::<ModbusDeviceDetail>(format!("/api/v1/modbus-devices/{}", device.id)),
    )
    .await;
    assert_eq!(detail.device.id, device.id);
    assert!(!detail.registers.is_empty(), "the device has registers");
    println!(
        "modbus devices: {}, {} has {} registers",
        devices.len(),
        device.id,
        detail.registers.len()
    );

    // Delete: DELETE /api/v1/data-sources/{id}, both of them.
    for id in [created.id, copy.id] {
        answer::<IgnoredAny>(
            &handle,
            &events,
            "data.sources.delete",
            Call::send_empty::<IgnoredAny>(Method::DELETE, format!("/api/v1/data-sources/{id}")),
        )
        .await;
    }
    let list = refreshed_tags(&handle, &events).await;
    let ids: Vec<i64> = list.iter().map(|source| source.id).collect();
    assert_eq!(ids, plant, "the plant's sources keep their order");
    println!("data sources created, edited, moved, duplicated and deleted");
    handle.send(Command::Shutdown);
}

/// The `PUT /nav-shortcuts` body that makes the resolved map `wanted`
/// again, given the server's `defaults`: the targets set otherwise than by
/// default, and an empty override for a default `wanted` lacks.
fn nav_overrides(
    wanted: &voltrus_scada_native::api::shell::ShortcutMap,
    defaults: &voltrus_scada_native::api::shell::ShortcutMap,
) -> serde_json::Map<String, serde_json::Value> {
    let mut body: serde_json::Map<String, serde_json::Value> = wanted
        .iter()
        .filter(|(target, combo)| !combo.is_empty() && defaults.get(*target) != Some(*combo))
        .map(|(target, combo)| (target.clone(), serde_json::Value::from(combo.as_str())))
        .collect();
    for target in defaults
        .keys()
        .filter(|target| !wanted.contains_key(*target))
    {
        body.insert(target.clone(), serde_json::Value::from(""));
    }
    body
}

/// The shell's paths (settings sheet, shortcuts, bell, edition, sign-in
/// methods): each read, each write and back, the role gate on the alarm
/// cooldown, and user notifications end to end: an operator mentions the
/// admin and a viewer in a shift handover; the viewer reads, marks read and
/// dismisses theirs; the admin's stays unread (the bell's screenshot shows
/// it). Leaves the admin's preferences as it found them, and removes the
/// two users it makes where the server allows it.
async fn shell_preferences_notifications_and_edition(url: &str, user: &str, pass: &str) {
    use serde::de::IgnoredAny;
    use voltrus_scada_native::api::Method;
    use voltrus_scada_native::api::shell::{
        AlarmCooldown, AuthProviders, LicenseStatus, ShortcutMap, SignInMethod, Tier, UiLang,
        UiTheme, UserNotifications,
    };

    // Public, before signing in, through the runtime as the sign-in card
    // asks.
    let (handle, events) = runtime::start().expect("runtime");
    let key = CallKey::new("shell.providers").with(1);
    handle.send(Command::Public {
        base: url.to_owned(),
        key,
        call: Call::new(|api| async move {
            api.get_public::<AuthProviders>("/api/v1/auth/providers")
                .await
        }),
    });
    let providers = wait_for(&events, 20, |event| match event {
        Event::PublicReply { key: got, reply } if got == key => Some(reply.take::<AuthProviders>()),
        _ => None,
    })
    .await
    .expect("no answer about sign-in methods")
    .unwrap_or_else(|error| panic!("sign-in methods: {error}"));
    assert!(
        providers
            .providers
            .iter()
            .any(|provider| provider.method() == SignInMethod::Password),
        "the password is a sign-in method"
    );
    handle.send(Command::Shutdown);
    let license: LicenseStatus = VoltrusApi::new(url)
        .get_public("/api/license/status")
        .await
        .expect("licence status");
    assert!(!license.status.is_empty(), "the licence names its status");
    println!(
        "sign-in methods: {}, edition: {} ({})",
        providers.providers.len(),
        license.tier().label(),
        license.status
    );
    if license.status == "Community" {
        assert_eq!(license.tier(), Tier::Community);
    }

    let mut admin = VoltrusApi::new(url);
    admin.login(user, pass).await.expect("sign in");

    // Appearance and language: set, read back, restore.
    let theme: UiTheme = admin
        .get_json("/api/v1/settings/ui-theme")
        .await
        .expect("ui-theme");
    for value in ["light", theme.theme.as_str()] {
        let saved: UiTheme = admin
            .send_json(
                Method::PUT,
                "/api/v1/settings/ui-theme",
                &serde_json::json!({ "theme": value }),
            )
            .await
            .expect("save ui-theme");
        assert_eq!(saved.theme, value);
        let read: UiTheme = admin
            .get_json("/api/v1/settings/ui-theme")
            .await
            .expect("ui-theme");
        assert_eq!(read.theme, value);
    }
    let lang: UiLang = admin
        .get_json("/api/v1/settings/ui-lang")
        .await
        .expect("ui-lang");
    for value in ["id", lang.lang.as_str()] {
        let saved: UiLang = admin
            .send_json(
                Method::PUT,
                "/api/v1/settings/ui-lang",
                &serde_json::json!({ "lang": value }),
            )
            .await
            .expect("save ui-lang");
        assert_eq!(saved.lang, value);
    }
    let cooldown: AlarmCooldown = admin
        .get_json("/api/v1/settings/alarm-cooldown")
        .await
        .expect("alarm cooldown");
    for secs in [cooldown.secs + 30, cooldown.secs] {
        let saved: AlarmCooldown = admin
            .send_json(
                Method::PUT,
                "/api/v1/settings/alarm-cooldown",
                &serde_json::json!({ "secs": secs }),
            )
            .await
            .expect("save alarm cooldown");
        assert_eq!(saved.secs, secs);
    }
    println!(
        "preferences: theme {}, lang {}, cooldown {} s (each set and restored)",
        theme.theme, lang.lang, cooldown.secs
    );

    // Shortcuts: a tag's and a navigation target's, set, then the admin's
    // own put back (the server may be shared).
    let tags: Vec<voltrus_scada_native::api::DataSource> =
        admin.data_sources().await.expect("tags");
    let tag = tags.first().expect("a tag").id.to_string();
    let before: ShortcutMap = admin
        .get_json("/api/v1/shortcuts")
        .await
        .expect("shortcuts");
    let mut body = serde_json::Map::new();
    body.insert(tag.clone(), serde_json::Value::from("Alt+F9"));
    let _: IgnoredAny = admin
        .send_json(Method::PUT, "/api/v1/shortcuts", &body)
        .await
        .expect("save a tag shortcut");
    let saved: ShortcutMap = admin
        .get_json("/api/v1/shortcuts")
        .await
        .expect("shortcuts");
    assert_eq!(saved.get(&tag).map(String::as_str), Some("Alt+F9"));
    let restore: serde_json::Map<String, serde_json::Value> = before
        .into_iter()
        .filter(|(_, combo)| !combo.is_empty())
        .map(|(id, combo)| (id, serde_json::Value::String(combo)))
        .collect();
    let _: IgnoredAny = admin
        .send_json(Method::PUT, "/api/v1/shortcuts", &restore)
        .await
        .expect("restore tag shortcuts");
    let nav_before: ShortcutMap = admin
        .get_json("/api/v1/nav-shortcuts")
        .await
        .expect("nav shortcuts");
    let _: IgnoredAny = admin
        .send_json(Method::PUT, "/api/v1/nav-shortcuts", &serde_json::json!({}))
        .await
        .expect("clear nav shortcuts");
    let defaults: ShortcutMap = admin
        .get_json("/api/v1/nav-shortcuts")
        .await
        .expect("nav shortcuts");
    assert_eq!(
        defaults.get("screen:all").map(String::as_str),
        Some("Mod+1"),
        "the default"
    );
    let _: IgnoredAny = admin
        .send_json(
            Method::PUT,
            "/api/v1/nav-shortcuts",
            &serde_json::json!({ "action:alarms": "F9" }),
        )
        .await
        .expect("save a nav shortcut");
    let nav: ShortcutMap = admin
        .get_json("/api/v1/nav-shortcuts")
        .await
        .expect("nav shortcuts");
    assert_eq!(nav.get("action:alarms").map(String::as_str), Some("F9"));
    // Put the admin's own map back: the PUT replaces every override, so
    // send what differed from the defaults (a default the admin removed
    // goes back as an empty override).
    let _: IgnoredAny = admin
        .send_json(
            Method::PUT,
            "/api/v1/nav-shortcuts",
            &nav_overrides(&nav_before, &defaults),
        )
        .await
        .expect("restore nav shortcuts");
    let restored: ShortcutMap = admin
        .get_json("/api/v1/nav-shortcuts")
        .await
        .expect("nav shortcuts");
    assert_eq!(restored, nav_before, "the admin's nav shortcuts are back");
    println!("shortcuts: a tag's and a target's set, then restored");

    // Two users: an operator who writes the handover, a viewer who reads.
    let suffix = format!("{:x}", std::process::id());
    let operator = format!("e2e_ops_{suffix}");
    let viewer = format!("e2e_view_{suffix}");
    let secret = format!("E2e-{suffix}-notify-pass");
    let first = format!("E2e-{suffix}-first-pass");
    let mut made = Vec::new();
    for (name, role) in [(&operator, "demo"), (&viewer, "viewer")] {
        let answer: serde_json::Value = admin
            .send_json(
                Method::POST,
                "/api/v1/users",
                &serde_json::json!({ "username": name, "password": first, "role": role }),
            )
            .await
            .expect("create a user");
        made.push(answer["id"].as_i64().expect("the new user's id"));
        // A password an admin sets must be changed at the first sign-in.
        let mut fresh = VoltrusApi::new(url);
        fresh
            .login(name, &first)
            .await
            .expect("the new user signs in with the admin's password");
        let _: serde_json::Value = fresh
            .send_json(
                Method::POST,
                "/api/v1/auth/change-password",
                &serde_json::json!({ "old_password": first, "new_password": secret }),
            )
            .await
            .expect("the new user sets their own password");
    }
    let mut ops = VoltrusApi::new(url);
    ops.login(&operator, &secret)
        .await
        .expect("the operator signs in");
    let today = time::OffsetDateTime::now_utc().date();
    let handover: serde_json::Value = ops
        .send_json(
            Method::POST,
            "/api/v1/shift-handover",
            &serde_json::json!({
                "shift_date": format!("{:04}-{:02}-{:02}", today.year(), u8::from(today.month()), today.day()),
                "shift_period": "morning",
                "what_happened": format!("Inverter fan noisy, @{user} and @{viewer} please check"),
                "whats_pending": "Spare fan on order",
                "what_to_watch": "Inverter temperature",
            }),
        )
        .await
        .expect("the operator writes a handover");
    let handover = handover["id"].as_i64().expect("the handover's id");

    let mut view = VoltrusApi::new(url);
    view.login(&viewer, &secret)
        .await
        .expect("the viewer signs in");
    let unread: UserNotifications = view
        .get_json("/api/v1/user-notifications?unread_only=true")
        .await
        .expect("the viewer's notifications");
    let mention = unread
        .notifications
        .iter()
        .find(|notification| notification.reference_id == Some(handover))
        .expect("the viewer was told of the mention")
        .id;
    let _: IgnoredAny = view
        .send_empty(
            Method::PUT,
            &format!("/api/v1/user-notifications/{mention}/read"),
        )
        .await
        .expect("mark read");
    let unread: UserNotifications = view
        .get_json("/api/v1/user-notifications?unread_only=true")
        .await
        .expect("the viewer's notifications");
    assert!(
        unread.notifications.iter().all(|n| n.id != mention),
        "read is not unread"
    );
    let all: UserNotifications = view
        .get_json("/api/v1/user-notifications")
        .await
        .expect("the viewer's notifications");
    assert!(all.notifications.iter().any(|n| n.id == mention && n.read));
    let _: IgnoredAny = view
        .send_empty(
            Method::DELETE,
            &format!("/api/v1/user-notifications/{mention}"),
        )
        .await
        .expect("dismiss");
    let all: UserNotifications = view
        .get_json("/api/v1/user-notifications")
        .await
        .expect("the viewer's notifications");
    assert!(
        all.notifications.iter().all(|n| n.id != mention),
        "dismissed is gone"
    );
    // A viewer is not an operator: the server refuses the cooldown.
    let refused = view
        .send_json::<_, IgnoredAny>(
            Method::PUT,
            "/api/v1/settings/alarm-cooldown",
            &serde_json::json!({ "secs": 60 }),
        )
        .await;
    assert!(
        refused.is_err(),
        "a viewer may not change the alarm cooldown"
    );
    println!("notifications: read, marked read and dismissed; a viewer cannot set the cooldown");

    let admins: UserNotifications = admin
        .get_json("/api/v1/user-notifications")
        .await
        .expect("the admin's notifications");
    assert!(
        admins
            .notifications
            .iter()
            .any(|n| n.reference_id == Some(handover) && !n.read),
        "the admin was told of the mention too"
    );
    // The server cannot delete a user its handovers or notifications still
    // name (a foreign key, no cascade); such users stay, and the run says so.
    for id in made {
        if let Err(error) = admin
            .send_empty::<IgnoredAny>(Method::DELETE, &format!("/api/v1/users/{id}"))
            .await
        {
            let error = error.to_string();
            assert!(
                error.contains("FOREIGN KEY"),
                "removing test user {id} failed: {error}"
            );
            println!("note: test user {id} kept: the server refuses ({error})");
        }
    }
}

/// The operations pages' REST paths as the console builds them: commands
/// (history, the active lists, the audit trail, cancel), the shift handover
/// (create, the filtered log, the automatic report), the audit log (pages,
/// filters, sort, CSV export) and the telemetry export (JSON to a file,
/// aggregated CSV). Runs after the session tests: each sign-in revokes the
/// user's older refresh tokens.
async fn operations_pages(url: &str, user: &str, pass: &str) {
    use serde::de::IgnoredAny;
    use serde_json::json;
    use voltrus_scada_native::api::Method;
    use voltrus_scada_native::api::ops::{
        self, AuditPage, AuditQuery, AuditSort, CommandAudit, Created, ExportAnswer, ExportQuery,
        Format, HandoverList, NewHandover, QueuedCommand, ShiftReport, ShiftWindow,
    };

    let mut api = VoltrusApi::new(url);
    api.login(user, pass)
        .await
        .expect("sign in for the operations pages");

    // Commands. A write scheduled an hour ahead stays pending, so it can
    // be cancelled. Writes need a writable tag on a known device: try the
    // tags in turn, putting each back as it was found (not writable).
    let tags = api.data_sources().await.expect("the tag list");
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let mut command = None;
    for tag in tags.iter().rev() {
        let policy = format!("/api/v1/data-sources/{}/write-policy", tag.id);
        api.send_json::<_, IgnoredAny>(Method::PATCH, &policy, &json!({"writable": true}))
            .await
            .expect("an operator sets a write policy");
        let written = api
            .send_json::<_, serde_json::Value>(
                Method::POST,
                &format!("/api/v1/tags/{}/write", tag.id),
                &json!({
                    "value": 1.0,
                    "policy": "scheduled",
                    "scheduled_at": now + 3600,
                    "reason": "native console e2e"
                }),
            )
            .await;
        api.send_json::<_, IgnoredAny>(Method::PATCH, &policy, &json!({"writable": false}))
            .await
            .expect("the write policy goes back");
        if let Ok(written) = written
            && let Some(id) = written["command_id"].as_str()
        {
            command = Some(id.to_owned());
            break;
        }
    }
    let history: Vec<QueuedCommand> = api
        .get_json(&ops::commands_path(None, 20, 0))
        .await
        .expect("the command history");
    assert!(history.len() <= 20, "a page holds at most its limit");
    assert!(
        history
            .windows(2)
            .all(|pair| pair[0].created_at >= pair[1].created_at),
        "newest first"
    );
    let active = ops::active_commands(api.clone())
        .await
        .expect("the active commands");
    assert!(active.iter().all(QueuedCommand::is_active));
    match command {
        Some(id) => {
            assert!(
                history
                    .iter()
                    .any(|command| command.id == id && command.status == "pending"),
                "the scheduled write is in the history, pending"
            );
            assert!(
                active.iter().any(|command| command.id == id),
                "and among the active"
            );
            api.send_empty::<IgnoredAny>(Method::POST, &ops::cancel_path(&id))
                .await
                .expect("an operator cancels a pending command");
            let cancelled: Vec<QueuedCommand> = api
                .get_json(&ops::commands_path(Some("cancelled"), 20, 0))
                .await
                .expect("the cancelled commands");
            assert!(
                cancelled.iter().any(|command| command.id == id),
                "the status filter finds the cancelled command"
            );
            assert!(
                cancelled
                    .iter()
                    .all(|command| command.status == "cancelled")
            );
            let audit: Vec<CommandAudit> = api
                .get_json(&ops::command_audit_path(&id))
                .await
                .expect("the command's audit trail");
            assert!(
                audit
                    .iter()
                    .any(|entry| entry.new_status == "cancelled" && entry.changed_by == user),
                "the trail records the cancel: {audit:?}"
            );
            let again = api
                .send_empty::<IgnoredAny>(Method::POST, &ops::cancel_path(&id))
                .await;
            assert!(again.is_err(), "a cancelled command does not cancel twice");
            println!("command {id}: written, listed, cancelled, audited");
        }
        None => {
            // No tag took a write; the routes still answer as the console
            // expects: an empty trail and a refused cancel.
            eprintln!("note: no tag accepted a scheduled write; checking the routes only");
            let audit: Vec<CommandAudit> = api
                .get_json(&ops::command_audit_path("no-such-command"))
                .await
                .expect("the audit trail of an unknown command");
            assert!(audit.is_empty());
            let error = api
                .send_empty::<IgnoredAny>(Method::POST, &ops::cancel_path("no-such-command"))
                .await
                .expect_err("an unknown command does not cancel");
            assert!(
                error.to_string().to_lowercase().contains("not found"),
                "the cancel route answered: {error}"
            );
        }
    }

    // Shift handover: an entry for tonight's shift, found by date and
    // shift and not under another shift; the automatic report.
    let date = ops::format_date(time::OffsetDateTime::now_utc().date());
    let happened = format!("Native console e2e handover, @{user} to check DC string B");
    let created: Created = api
        .send_json(
            Method::POST,
            ops::HANDOVER_PATH,
            &NewHandover {
                shift_date: date.clone(),
                shift_period: "night".into(),
                what_happened: happened.clone(),
                whats_pending: "Inverter 2 fan noise".into(),
                what_to_watch: String::new(),
            },
        )
        .await
        .expect("an operator writes a handover entry");
    assert!(created.ok && created.id > 0);
    let night: HandoverList = api
        .get_json(&ops::handovers_path(Some(&date), Some("night")))
        .await
        .expect("the handover log for a date and shift");
    assert_eq!(night.count, night.handovers.len());
    let entry = night
        .handovers
        .iter()
        .find(|entry| entry.id == created.id)
        .expect("the new entry is in its shift's log");
    assert_eq!(entry.what_happened, happened);
    assert_eq!(ops::mention_spans(&entry.what_happened).len(), 1);
    let morning: HandoverList = api
        .get_json(&ops::handovers_path(Some(&date), Some("morning")))
        .await
        .expect("another shift's log");
    assert!(
        morning.handovers.iter().all(|entry| entry.id != created.id),
        "the shift filter holds"
    );
    let zone = voltrus_scada_native::zone::LocalZone::named("Asia/Jakarta").expect("a zone");
    let shift = ShiftWindow::at(now, &zone).expect("the shift in progress");
    let report: ShiftReport = api
        .get_json(&shift.report_path())
        .await
        .expect("the automatic shift report");
    assert!(ops::SHIFT_PERIODS.contains(&report.shift_period.as_str()));
    assert!(ops::parse_date(&report.shift_date).is_some());
    let (start, end) = report
        .period_start
        .zip(report.period_end)
        .expect("the report names its window");
    assert_eq!(
        (start, end),
        (shift.from, shift.to),
        "the operator's shift, not the server's"
    );
    assert_eq!(report.shift_date, shift.date);
    println!(
        "shift report {} {}: {} alarms, {} security events",
        report.shift_date,
        report.shift_period,
        report.alarms.len(),
        report.security_events.len()
    );

    // Audit log: the first page newest first, an action filter, a sort by
    // user, and the CSV export.
    let first: AuditPage = api
        .get_json(&AuditQuery::default().path())
        .await
        .expect("the audit log");
    assert_eq!((first.page, first.limit), (1, ops::AUDIT_PAGE));
    assert!(first.total >= i64::try_from(first.entries.len()).unwrap());
    assert!(
        first
            .entries
            .windows(2)
            .all(|pair| pair[0].created_at >= pair[1].created_at),
        "newest first"
    );
    if let Some(newest) = first.entries.first() {
        let filtered: AuditPage = api
            .get_json(
                &AuditQuery {
                    action: newest.action.clone(),
                    ..AuditQuery::default()
                }
                .path(),
            )
            .await
            .expect("the audit log by action");
        assert!(filtered.total >= 1);
        assert!(
            filtered
                .entries
                .iter()
                .all(|entry| entry.action == newest.action)
        );
    }
    let by_user: AuditPage = api
        .get_json(
            &AuditQuery {
                sort: AuditSort::User,
                descending: false,
                ..AuditQuery::default()
            }
            .path(),
        )
        .await
        .expect("the audit log by user");
    assert!(
        by_user
            .entries
            .windows(2)
            .all(|pair| pair[0].username <= pair[1].username),
        "sorted by user"
    );
    let csv = api
        .get_text(&AuditQuery::default().export_path())
        .await
        .expect("the audit CSV");
    assert!(csv.starts_with("id,action,username,resource,details,created_at"));
    println!(
        "audit log: {} entries, {} in the CSV",
        first.total,
        Format::Csv.count(&csv).0
    );

    // Telemetry export: JSON saved to a file, then aggregated CSV.
    let file = std::env::temp_dir().join(format!(
        "voltrus-native-e2e-export-{}.json",
        std::process::id()
    ));
    let saved = api
        .download(
            &ExportQuery {
                limit: 5,
                ..ExportQuery::default()
            }
            .path(),
            &file,
            Format::Json,
        )
        .await
        .expect("the JSON export, saved");
    let body: ExportAnswer =
        serde_json::from_str(&std::fs::read_to_string(&file).expect("the saved file"))
            .expect("the saved JSON reads back");
    assert_eq!(body.data.len(), saved.rows);
    assert!(saved.rows <= 5);
    assert_eq!((body.meta.limit, saved.total), (5, Some(body.meta.total)));
    let _ = std::fs::remove_file(&file);
    let csv = api
        .get_text(
            &ExportQuery {
                aggregation: Some("avg"),
                interval: "1h",
                format: Format::Csv,
                limit: 5,
                ..ExportQuery::default()
            }
            .path(),
        )
        .await
        .expect("the aggregated CSV export");
    assert!(csv.starts_with("timestamp,device,metric,value"));
    println!(
        "data export: {} of {} rows as JSON, {} hourly averages as CSV",
        saved.rows,
        body.meta.total,
        Format::Csv.count(&csv).0
    );
}

/// The Tags slice's REST paths against the live plant: the tag tree and a
/// path move, the naming convention, a write policy and the REST write it
/// governs (refused without the reason, then accepted with a command id),
/// annotations, and the detail chart's history with a custom span, full
/// detail and an aggregation. Everything changed is put back.
#[tokio::test]
async fn live_tag_tree_policy_writes_notes_and_detail_history() {
    use reqwest::Method;
    use serde::de::IgnoredAny;
    use voltrus_scada_native::api::DataSource;
    use voltrus_scada_native::tag_api::{
        self, Aggregation, Annotations, Created, Detail, HistoryAnswer, HistoryQuery,
        NamingConvention, NamingUpdate, NewAnnotation, Span, TagTree, TreeNode, WriteAccepted,
        WriteMode, WritePolicy,
    };

    let Ok(url) = std::env::var("VOLTRUS_E2E_URL") else {
        eprintln!("skipping: VOLTRUS_E2E_URL not set");
        return;
    };
    let user = std::env::var("VOLTRUS_E2E_USERNAME").unwrap_or_else(|_| "admin".into());
    let pass = std::env::var("VOLTRUS_E2E_PASSWORD").expect("VOLTRUS_E2E_PASSWORD");
    let mut api = VoltrusApi::new(&url);
    api.login(&user, &pass).await.expect("sign in");

    // GET /tags/tree: every tag filed somewhere.
    let tags: Vec<DataSource> = api.data_sources().await.expect("the tag list");
    let tree: TagTree = api
        .get_json("/api/v1/tags/tree")
        .await
        .expect("the tag tree");
    let filed: usize = tree.tree.iter().map(TreeNode::total).sum();
    assert_eq!(filed, tags.len(), "the tree files every tag once");
    let tag = tags
        .iter()
        .find(|tag| tag.source_type == "modbus" && !tag.device_id.is_empty())
        .expect("a polled tag")
        .clone();

    // PUT /tags/{id}/path, found again by a tree search, then put back.
    let path = format!("/api/v1/tags/{}/path", tag.id);
    api.send_json::<_, IgnoredAny>(
        Method::PUT,
        &path,
        &serde_json::json!({"path": "E2E/Native console"}),
    )
    .await
    .expect("move the tag");
    let found: TagTree = api
        .get_json(&format!(
            "/api/v1/tags/tree?search={}",
            tag_api::query_value("Native console")
        ))
        .await
        .expect("search the tree");
    let node = tag_api::find(&found.tree, "E2E/Native console").expect("the moved tag's node");
    assert_eq!(node.tag_ids, [tag.id]);
    assert!(
        tag_api::check_path("E2E//x").is_err(),
        "the console refuses an empty segment"
    );
    let refused = api
        .send_json::<_, IgnoredAny>(Method::PUT, &path, &serde_json::json!({"path": "E2E//x"}))
        .await;
    assert!(refused.is_err(), "so does the server");
    api.send_json::<_, IgnoredAny>(Method::PUT, &path, &serde_json::json!({"path": tag.path}))
        .await
        .expect("put the path back");
    println!("moved tag {} and back", tag.id);

    // GET and PUT /settings/naming-convention: the same convention back.
    let naming: NamingConvention = api
        .get_json("/api/v1/settings/naming-convention")
        .await
        .expect("the naming convention");
    assert!(
        naming
            .templates
            .iter()
            .any(|template| template.id == naming.template)
    );
    let update = NamingUpdate::new(
        &naming.template,
        naming.custom_regex.as_deref().unwrap_or(""),
    );
    api.send_json::<_, IgnoredAny>(Method::PUT, "/api/v1/settings/naming-convention", &update)
        .await
        .expect("save the naming convention");
    let again: NamingConvention = api
        .get_json("/api/v1/settings/naming-convention")
        .await
        .expect("the naming convention again");
    assert_eq!(
        (again.template, again.regex),
        (naming.template, naming.regex)
    );

    // PATCH the write policy; the REST write it governs.
    let policy = WritePolicy {
        writable: true,
        write_min: Some(-1.0e9),
        write_max: Some(1.0e9),
        write_requires_reason: true,
        ..WritePolicy::default()
    };
    let policy_path = format!("/api/v1/data-sources/{}/write-policy", tag.id);
    api.send_json::<_, IgnoredAny>(Method::PATCH, &policy_path, &policy)
        .await
        .expect("save the write policy");
    let write_path = format!("/api/v1/tags/{}/write", tag.id);
    let value = tag.base_val;
    assert!(
        tag_api::check_write(&value.to_string(), "", WriteMode::Queued, Some(&policy)).is_err(),
        "the console asks for the reason"
    );
    let without = tag_api::write_request(value, "", WriteMode::Queued).expect("a REST write");
    let refused = api
        .send_json::<_, WriteAccepted>(Method::POST, &write_path, &without)
        .await;
    assert!(refused.is_err(), "the server wants the reason too");
    let out_of_range =
        tag_api::write_request(2.0e9, "native e2e", WriteMode::Immediate).expect("a REST write");
    assert!(
        api.send_json::<_, WriteAccepted>(Method::POST, &write_path, &out_of_range)
            .await
            .is_err(),
        "the server checks the maximum"
    );
    let with =
        tag_api::write_request(value, "native e2e", WriteMode::Queued).expect("a REST write");
    let accepted = api
        .send_json::<_, WriteAccepted>(Method::POST, &write_path, &with)
        .await
        .expect("the REST write");
    assert!(
        !accepted.command_id.is_empty(),
        "the write names its command"
    );
    assert_eq!(accepted.data_source_id, tag.id);
    println!(
        "queued command {} ({})",
        accepted.command_id, accepted.status
    );
    api.send_json::<_, IgnoredAny>(Method::PATCH, &policy_path, &WritePolicy::default())
        .await
        .expect("lock the tag again");

    // Annotations: add one, find it on the tag, delete it.
    #[allow(clippy::cast_possible_truncation)]
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock after 1970")
        .as_secs() as i64;
    let created: Created = api
        .send_json(
            Method::POST,
            "/api/v1/annotations",
            &NewAnnotation {
                tag_id: tag.key.clone(),
                annotation_text: "native e2e note".into(),
                data_timestamp: now_secs - 60,
            },
        )
        .await
        .expect("add a note");
    let notes: Annotations = api
        .get_json(&tag_api::annotations_path(&tag.key))
        .await
        .expect("the tag's notes");
    let note = notes
        .annotations
        .iter()
        .find(|note| note.id == created.id)
        .expect("the new note");
    assert_eq!(
        (note.annotation_text.as_str(), note.data_timestamp),
        ("native e2e note", now_secs - 60)
    );
    api.send_empty::<IgnoredAny>(
        Method::DELETE,
        &format!("/api/v1/annotations/{}", created.id),
    )
    .await
    .expect("delete the note");
    let notes: Annotations = api
        .get_json(&tag_api::annotations_path(&tag.key))
        .await
        .expect("the tag's notes again");
    assert!(notes.annotations.iter().all(|note| note.id != created.id));

    // The detail chart's history: the last 10 minutes as a custom span,
    // every second, averaged.
    let end_ms = now_secs * 1000;
    let query = HistoryQuery {
        span: Span::Between {
            start_ms: end_ms - 600_000,
            end_ms,
        },
        detail: Detail::Full,
        agg: Aggregation::Average,
    };
    let history: HistoryAnswer = api.get_json(&query.path()).await.expect("history");
    let series = history
        .data
        .get(&tag.id.to_string())
        .expect("the tag's series");
    let samples = tag_api::chart_samples(series);
    assert!(!samples.is_empty(), "the plant recorded the tag");
    #[allow(clippy::cast_precision_loss)]
    let (start, end) = ((end_ms - 600_000) as f64, end_ms as f64);
    assert!(
        samples
            .iter()
            .all(|(at, _)| *at >= start - 60_000.0 && *at <= end + 60_000.0),
        "the samples lie in the span"
    );
    println!(
        "history: {} samples of {} in the custom span, bucket {} ms",
        samples.len(),
        tag.key,
        history.interval
    );
}

/// A generic REST call through the runtime, answered under its key.
async fn call<T: Send + 'static>(
    handle: &runtime::Handle,
    events: &async_channel::Receiver<Event>,
    key: CallKey,
    request: Call,
) -> Result<T, String> {
    handle.send(Command::Call { key, call: request });
    wait_for(events, 20, |event| match event {
        Event::Reply {
            key: answered,
            reply,
        } if answered == key => Some(reply.take::<T>()),
        _ => None,
    })
    .await
    .unwrap_or_else(|| panic!("no reply to {}", key.name))
}

/// Wait for the outcome of the runtime action named `action`; it must
/// have succeeded.
async fn done(events: &async_channel::Receiver<Event>, action: &str) {
    let result = wait_for(events, 30, |event| match event {
        Event::Done {
            action: finished,
            result,
        } if finished == action => Some(result),
        _ => None,
    })
    .await
    .unwrap_or_else(|| panic!("no answer to “{action}”"));
    if let Err(error) = result {
        panic!("“{action}” failed: {error}");
    }
}

/// The shelf as the server lists it (`status=shelved`), resolved alarms
/// too, unlike the console's open alarms.
async fn shelved(handle: &runtime::Handle, events: &async_channel::Receiver<Event>) -> Vec<Alarm> {
    call::<Vec<Alarm>>(
        handle,
        events,
        CallKey::new("alarms.shelf"),
        Call::get::<Vec<Alarm>>("/api/v1/alarms?status=shelved&limit=500"),
    )
    .await
    .unwrap_or_else(|error| panic!("the shelved alarms failed: {error}"))
}

/// The Alarms page's operator paths: the summary, the history, the
/// analytics, a shelve with a reason (seen on the shelf, in the journal and
/// in the audit trail) and the unshelve.
async fn alarm_management(
    handle: &runtime::Handle,
    events: &async_channel::Receiver<Event>,
    open: &[Alarm],
) {
    let summary = call::<AlarmSummary>(
        handle,
        events,
        CallKey::new("alarms.summary"),
        Call::get::<AlarmSummary>("/api/v1/alarms/summary"),
    )
    .await
    .unwrap_or_else(|error| panic!("the alarm summary failed: {error}"));
    println!(
        "alarm summary: {} critical, {} warning, {} info, {} shelved, {} in 24 h",
        summary.active_critical,
        summary.active_warning,
        summary.active_info,
        summary.shelved,
        summary.recent_24h
    );

    let history = call::<Vec<Alarm>>(
        handle,
        events,
        CallKey::new("alarms.history"),
        Call::get::<Vec<Alarm>>("/api/v1/alarms?status=all&limit=500"),
    )
    .await
    .unwrap_or_else(|error| panic!("the alarm history failed: {error}"));
    for alarm in open {
        assert!(
            history.len() == 500 || history.iter().any(|kept| kept.id == alarm.id),
            "the history holds open alarm {}",
            alarm.id
        );
    }

    let now = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("a clock after 1970")
            .as_secs(),
    )
    .expect("seconds fit an i64");
    let analytics = call::<Vec<AlarmAnalyticsEntry>>(
        handle,
        events,
        CallKey::new("alarms.analytics"),
        Call::get::<Vec<AlarmAnalyticsEntry>>(format!(
            "/api/v1/alarms/analytics?from={}&to={now}",
            now - 86_400
        )),
    )
    .await
    .unwrap_or_else(|error| panic!("the alarm analytics failed: {error}"));
    let raised_today = history
        .iter()
        .filter(|alarm| alarm.triggered_at >= now - 86_400)
        .count();
    if raised_today > 0 {
        assert!(
            !analytics.is_empty(),
            "the last day had alarms, so analytics rank their sources"
        );
    }
    assert!(
        analytics
            .windows(2)
            .all(|pair| pair[0].trigger_count >= pair[1].trigger_count),
        "most frequent first"
    );
    assert!(analytics.iter().all(|entry| entry.trigger_count > 0));
    println!(
        "alarm history: {} alarms, {raised_today} in 24 h over {} sources",
        history.len(),
        analytics.len()
    );

    let Some(id) = history
        .iter()
        .chain(open)
        .find(|alarm| alarm.resolved_at.is_none() && alarm.state == "active")
        .map(|alarm| alarm.id)
    else {
        eprintln!("note: no open alarm to shelve");
        return;
    };
    let reason = "e2e: native shelve with a reason".to_owned();
    handle.send(Command::Shelve {
        alarm: id,
        seconds: 900,
        reason: reason.clone(),
    });
    done(events, &format!("Shelve alarm {id}")).await;
    let shelf = shelved(handle, events).await;
    let on_shelf = shelf
        .iter()
        .find(|alarm| alarm.id == id)
        .unwrap_or_else(|| panic!("alarm {id} is not on the shelf"));
    assert_eq!(on_shelf.shelved_reason.as_deref(), Some(reason.as_str()));
    assert!(
        on_shelf
            .shelved_until
            .is_some_and(|until| until > now && until <= now + 960),
        "shelved for 15 minutes: {:?}",
        on_shelf.shelved_until
    );

    let journal = call::<Vec<AlarmJournalEntry>>(
        handle,
        events,
        CallKey::new("alarms.journal").with(id),
        Call::get::<Vec<AlarmJournalEntry>>(format!("/api/v1/alarms/{id}/journal")),
    )
    .await
    .unwrap_or_else(|error| panic!("the journal of alarm {id} failed: {error}"));
    assert!(
        journal
            .iter()
            .any(|entry| entry.alarm_id == id && entry.event == "shelved"),
        "the journal records the shelve: {journal:?}"
    );
    assert!(
        journal.windows(2).all(|pair| pair[0].at <= pair[1].at),
        "oldest first"
    );

    let audit = call::<Vec<AlarmAuditEntry>>(
        handle,
        events,
        CallKey::new("alarms.audit"),
        Call::get::<Vec<AlarmAuditEntry>>(format!("/api/v1/alarms/audit?alarm_id={id}&limit=20")),
    )
    .await
    .unwrap_or_else(|error| panic!("the alarm audit failed: {error}"));
    assert!(
        audit.iter().all(|entry| entry.alarm_id == id),
        "filtered to alarm {id}"
    );
    assert!(
        audit
            .iter()
            .any(|entry| entry.action == "shelved" && entry.details.contains(&reason)),
        "the audit trail carries the reason: {audit:?}"
    );

    handle.send(Command::Unshelve(id));
    done(events, &format!("Unshelve alarm {id}")).await;
    assert!(
        !shelved(handle, events)
            .await
            .iter()
            .any(|alarm| alarm.id == id),
        "alarm {id} stayed on the shelf"
    );
    println!("shelved alarm {id} with a reason, found it in the journal and audit, unshelved it");
}

/// Screens and card dashboards against the live plant: the screen list,
/// the overview's layouts, and a screen of its own (created, tags added,
/// laid out, renamed, a tag removed, deleted), so the plant ends as it
/// started.
#[tokio::test]
async fn live_screens_and_layouts() {
    use serde::de::IgnoredAny;
    use voltrus_scada_native::api::{DataSource, Method};
    use voltrus_scada_native::screens::{
        self, Card, CardKind, OVERVIEW, Screen, ScreenLayouts, layouts_path, tags_path,
    };

    let Ok(url) = std::env::var("VOLTRUS_E2E_URL") else {
        eprintln!("skipping: VOLTRUS_E2E_URL not set");
        return;
    };
    let user = std::env::var("VOLTRUS_E2E_USERNAME").unwrap_or_else(|_| "admin".into());
    let pass = std::env::var("VOLTRUS_E2E_PASSWORD").expect("VOLTRUS_E2E_PASSWORD");
    let mut api = VoltrusApi::new(&url);
    api.login(&user, &pass).await.expect("sign in");

    let listed: Vec<Screen> = api.get_json("/api/v1/screens").await.expect("GET /screens");
    println!(
        "screens: {}",
        listed
            .iter()
            .map(|screen| screen.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    if let Some(first) = listed.first() {
        let rows: Vec<DataSource> = api
            .get_json(&tags_path(&first.id))
            .await
            .expect("a screen's tags");
        println!("{} has {} tags", first.name, rows.len());
    }
    let overview: ScreenLayouts = api
        .get_json(&layouts_path(OVERVIEW))
        .await
        .expect("the overview's layouts");
    println!("overview layout: {} cards on lg", overview.lg.len());

    // A screen of its own, with two of the plant's tags.
    let tags: Vec<DataSource> = api.get_json(&tags_path(OVERVIEW)).await.expect("every tag");
    assert!(tags.len() >= 2, "the plant has tags to put on a screen");
    let name = format!("Native e2e {}", std::process::id());
    let created: Screen = api
        .send_json(
            Method::POST,
            "/api/v1/screens",
            &serde_json::json!({ "name": name }),
        )
        .await
        .expect("POST /screens");
    assert_eq!(created.name, name);
    assert!(!created.id.is_empty());
    let path = format!("/api/v1/screens/{}", created.id);
    for tag in &tags[..2] {
        api.send_json::<_, IgnoredAny>(
            Method::POST,
            &format!("{path}/data-sources"),
            &serde_json::json!({ "data_source_id": tag.id }),
        )
        .await
        .expect("POST /screens/{id}/data-sources");
    }
    let on_screen: Vec<DataSource> = api
        .get_json(&tags_path(&created.id))
        .await
        .expect("the new screen's tags");
    assert_eq!(
        on_screen.iter().map(|tag| tag.id).collect::<Vec<_>>(),
        [tags[0].id, tags[1].id],
        "tags in the order they were added"
    );

    // Arrange them and save every breakpoint; the server keeps lg, md, sm.
    let cards: Vec<Card> = on_screen
        .iter()
        .map(|tag| Card {
            id: tag.id,
            device: &tag.device_id,
            kind: CardKind::of(&tag.chart_type),
        })
        .collect();
    let layouts = screens::auto_arrange_all(&cards);
    api.send_json::<_, IgnoredAny>(Method::PUT, &layouts_path(&created.id), &layouts)
        .await
        .expect("PUT /screens/{id}/layouts");
    let saved: ScreenLayouts = api
        .get_json(&layouts_path(&created.id))
        .await
        .expect("the saved layouts");
    assert_eq!(saved.lg, layouts.lg);
    assert_eq!(saved.md, layouts.md);
    assert_eq!(saved.sm, layouts.sm);

    // Rename it, take a tag off, delete it.
    let renamed = format!("{name} renamed");
    api.send_json::<_, IgnoredAny>(Method::PUT, &path, &serde_json::json!({ "name": renamed }))
        .await
        .expect("PUT /screens/{id}");
    let listed: Vec<Screen> = api.get_json("/api/v1/screens").await.expect("GET /screens");
    assert!(
        listed
            .iter()
            .any(|screen| screen.id == created.id && screen.name == renamed),
        "the screen shows its new name"
    );
    api.send_empty::<IgnoredAny>(
        Method::DELETE,
        &format!("{path}/data-sources/{}", tags[0].id),
    )
    .await
    .expect("DELETE /screens/{id}/data-sources/{ds}");
    let left: Vec<DataSource> = api
        .get_json(&tags_path(&created.id))
        .await
        .expect("the screen's tags");
    assert_eq!(
        left.iter().map(|tag| tag.id).collect::<Vec<_>>(),
        [tags[1].id]
    );
    api.send_empty::<IgnoredAny>(Method::DELETE, &path)
        .await
        .expect("DELETE /screens/{id}");
    let listed: Vec<Screen> = api.get_json("/api/v1/screens").await.expect("GET /screens");
    assert!(
        !listed.iter().any(|screen| screen.id == created.id),
        "the screen is gone"
    );
    println!(
        "screen {} created, laid out, renamed and deleted",
        created.id
    );
}

/// The status a failed call ended with, if the server answered.
fn refusal(error: &anyhow::Error) -> Option<reqwest::StatusCode> {
    error
        .downcast_ref::<voltrus_scada_native::api::ServerError>()
        .map(|error| error.status)
}

/// `method path` signed in with an API key only (`X-API-Key`).
async fn with_key(
    url: &str,
    key: &str,
    method: reqwest::Method,
    path: &str,
) -> reqwest::StatusCode {
    let request = reqwest::Client::new()
        .request(method.clone(), format!("{url}{path}"))
        .header("X-API-Key", key);
    let request = if method == reqwest::Method::GET {
        request
    } else {
        request.json(&serde_json::json!({
            "source_key": "", "channel_type": "email", "config": "[\"key@example.com\"]"
        }))
    };
    request.send().await.expect("the server answers").status()
}

/// Data Manager › Admin against the live plant, through the runtime as the
/// console sends it: a throwaway user (create, sign in as them, change
/// their role and password, sign in again, delete), the server's own
/// refusals (a viewer and a demo user on admin routes, a throwaway admin
/// deleting themselves),
/// a role (create, edit its permissions, delete; an unknown permission
/// refused), a throwaway API key (create with its secret shown once, use
/// it, see it refused on an operator route, revoke it, see it refused) and
/// a notification rule (create, switch off, edit, test to a closed local
/// port, delete). Leaves the plant's users, roles, keys and rules as found.
async fn admin_users_roles_keys_and_notification_rules(url: &str, user: &str, pass: &str) {
    use reqwest::StatusCode;
    use serde::de::IgnoredAny;
    use serde_json::json;
    use voltrus_scada_native::api::Method;
    use voltrus_scada_native::api::admin::{
        self, ApiKeyList, NewApiKey, NotificationRule, RbacRole, TestOutcome, User,
    };

    let (handle, events) = runtime::start().expect("runtime");
    handle.send(Command::SignIn {
        url: url.to_owned(),
        username: user.to_owned(),
        password: pass.to_owned(),
        code: None,
    });
    wait_for(&events, 30, |event| match event {
        Event::SignInFailed { message, .. } => panic!("sign-in failed: {message}"),
        Event::Tags(list) => Some(list),
        _ => None,
    })
    .await
    .expect("the tag list after signing in");
    let suffix = format!("{:x}", std::process::id());

    // ── Users ──
    let list_users = || Call::get::<Vec<User>>("/api/v1/users");
    let before: Vec<User> = answer(&handle, &events, "data.users.list", list_users()).await;
    let me = before
        .iter()
        .find(|row| row.username == user)
        .expect("the signed-in admin is listed")
        .clone();
    assert!(me.is_admin());
    assert!(
        admin::delete_refused(user, &me, &before).is_some(),
        "the console refuses deleting yourself"
    );

    // The server's own refusal, asked by a throwaway admin signed in as
    // themselves: a server that wrongly allows deleting yourself then
    // deletes only the throwaway, never the admin running the suite.
    let self_name = format!("e2e_self_{suffix}");
    let self_pass = format!("E2e-{suffix}-self");
    let body = admin::new_user_body(&self_name, &self_pass, &self_pass, "admin", &before)
        .expect("a valid admin");
    answer::<IgnoredAny>(
        &handle,
        &events,
        "data.users.save",
        Call::send::<IgnoredAny>(Method::POST, "/api/v1/users", body),
    )
    .await;
    let listed: Vec<User> = answer(&handle, &events, "data.users.list", list_users()).await;
    let throwaway = listed
        .iter()
        .find(|row| row.username == self_name)
        .expect("the throwaway admin is listed")
        .clone();
    assert!(throwaway.is_admin());
    assert!(
        admin::delete_refused(&self_name, &throwaway, &listed).is_some(),
        "the console refuses the throwaway deleting themselves"
    );
    let (self_handle, self_events) = runtime::start().expect("runtime");
    self_handle.send(Command::SignIn {
        url: url.to_owned(),
        username: self_name.clone(),
        password: self_pass.clone(),
        code: None,
    });
    // A password an admin sets must be changed at the first sign-in; the
    // console asks before it loads anything.
    let must_change = wait_for(&self_events, 30, |event| match event {
        Event::SignInFailed { message, .. } => {
            panic!("the throwaway admin's sign-in failed: {message}")
        }
        Event::SignedIn {
            must_change_password,
            ..
        } => Some(must_change_password),
        _ => None,
    })
    .await
    .expect("the throwaway admin signs in");
    assert!(must_change, "an admin-set password must be changed first");
    self_handle.send(Command::ChangePassword {
        current: self_pass.clone(),
        new: format!("{self_pass}-own"),
    });
    let changed = wait_for(&self_events, 20, |event| match event {
        Event::PasswordChanged(result) => Some(result),
        _ => None,
    })
    .await
    .expect("no answer to the throwaway admin's password change");
    if let Err(error) = changed {
        panic!("the throwaway admin's password change failed: {error}");
    }
    wait_for(&self_events, 30, |event| match event {
        Event::Tags(list) => Some(list),
        _ => None,
    })
    .await
    .expect("the tag list after the throwaway admin signs in");
    let refused = call::<IgnoredAny>(
        &self_handle,
        &self_events,
        CallKey::new("data.users.delete").with(throwaway.id),
        Call::send_empty::<IgnoredAny>(Method::DELETE, format!("/api/v1/users/{}", throwaway.id)),
    )
    .await;
    self_handle.send(Command::Shutdown);
    let still: Vec<User> = answer(&handle, &events, "data.users.list", list_users()).await;
    let kept = still.iter().any(|row| row.id == throwaway.id);
    // Remove the throwaway admin before asserting, so a failure leaves no
    // admin account with a known password behind.
    if kept {
        answer::<IgnoredAny>(
            &handle,
            &events,
            "data.users.delete",
            Call::send_empty::<IgnoredAny>(
                Method::DELETE,
                format!("/api/v1/users/{}", throwaway.id),
            ),
        )
        .await;
    }
    assert!(
        refused.is_err_and(|error| error.contains("yourself")),
        "the server refuses it too"
    );
    assert!(kept, "the refused admin was not deleted");
    println!("user {self_name}: refused deleting themselves, then deleted");

    let name = format!("e2e_admin_{suffix}");
    let first = format!("E2e-{suffix}-first");
    let body =
        admin::new_user_body(&name, &first, &first, "viewer", &before).expect("a valid user");
    answer::<IgnoredAny>(
        &handle,
        &events,
        "data.users.save",
        Call::send::<IgnoredAny>(Method::POST, "/api/v1/users", body),
    )
    .await;
    let listed: Vec<User> = answer(&handle, &events, "data.users.list", list_users()).await;
    let made = listed
        .iter()
        .find(|row| row.username == name)
        .expect("the new user is listed")
        .clone();
    assert_eq!(made.role, "viewer");
    assert!(
        admin::new_user_body(&name, &first, &first, "viewer", &listed).is_err(),
        "a taken name is refused before asking"
    );

    // Use them: they sign in, and a viewer is refused the admin and
    // operator routes.
    let mut viewer = VoltrusApi::new(url);
    let login = viewer
        .login(&name, &first)
        .await
        .expect("the new user signs in");
    assert_eq!(login.role, "viewer");
    assert!(
        login.must_change_password,
        "an admin-set password must be changed first"
    );
    let _: serde_json::Value = viewer
        .send_json(
            Method::POST,
            "/api/v1/auth/change-password",
            &json!({ "old_password": first, "new_password": format!("{first}-own") }),
        )
        .await
        .expect("the new user sets their own password");
    let error = viewer
        .get_json::<Vec<User>>("/api/v1/users")
        .await
        .expect_err("a viewer may not list users");
    assert_eq!(refusal(&error), Some(StatusCode::FORBIDDEN));
    let error = viewer
        .send_json::<_, IgnoredAny>(
            Method::POST,
            "/api/v1/notifications/settings",
            &json!({ "source_key": "", "channel_type": "email", "config": "[\"v@example.com\"]" }),
        )
        .await
        .expect_err("a viewer may not add notification rules");
    assert_eq!(refusal(&error), Some(StatusCode::FORBIDDEN));

    // Edit: the role and a reset password in one PUT.
    let second = format!("E2e-{suffix}-second");
    assert!(admin::role_change_refused(user, &made, "demo", &listed).is_none());
    let body = admin::user_update_body(Some("demo"), Some(&second)).expect("a change");
    answer::<IgnoredAny>(
        &handle,
        &events,
        "data.users.save",
        Call::send::<IgnoredAny>(Method::PUT, format!("/api/v1/users/{}", made.id), body),
    )
    .await;
    let listed: Vec<User> = answer(&handle, &events, "data.users.list", list_users()).await;
    assert_eq!(
        listed
            .iter()
            .find(|row| row.id == made.id)
            .map(|row| row.role.as_str()),
        Some("demo")
    );
    assert!(
        VoltrusApi::new(url).login(&name, &first).await.is_err(),
        "the old password no longer signs in"
    );
    let mut demo = VoltrusApi::new(url);
    let login = demo
        .login(&name, &second)
        .await
        .expect("the new password signs in");
    assert_eq!(login.role, "demo", "the new role from the next sign-in");
    assert!(
        login.must_change_password,
        "an admin reset must be changed first"
    );
    let _: serde_json::Value = demo
        .send_json(
            Method::POST,
            "/api/v1/auth/change-password",
            &json!({ "old_password": second, "new_password": format!("{second}-own") }),
        )
        .await
        .expect("the user sets their own password after the reset");
    let error = demo
        .get_json::<Vec<User>>("/api/v1/users")
        .await
        .expect_err("demo is not admin");
    assert_eq!(refusal(&error), Some(StatusCode::FORBIDDEN));
    println!("user {name}: created, signed in, role and password changed, refused admin routes");

    // ── Roles ──
    let list_roles = || Call::get::<Vec<RbacRole>>("/api/v1/roles");
    let roles: Vec<RbacRole> = answer(&handle, &events, "data.roles.list", list_roles()).await;
    assert!(!roles.is_empty(), "the server seeds its default roles");
    let role_name = format!("E2E role {suffix}");
    let body = admin::role_body(&role_name, &["alarms:ack".into(), "alarms:read".into()])
        .expect("a valid role");
    let created: serde_json::Value = answer(
        &handle,
        &events,
        "data.roles.save",
        Call::send::<serde_json::Value>(Method::POST, "/api/v1/roles", body),
    )
    .await;
    let role_id = created["id"].as_i64().expect("the new role's id");
    let body = admin::role_body(&role_name, &["screens:read".into(), "alarms:read".into()])
        .expect("a valid role");
    answer::<IgnoredAny>(
        &handle,
        &events,
        "data.roles.save",
        Call::send::<IgnoredAny>(Method::PUT, format!("/api/v1/roles/{role_id}"), body),
    )
    .await;
    let roles_now: Vec<RbacRole> = answer(&handle, &events, "data.roles.list", list_roles()).await;
    let edited = roles_now
        .iter()
        .find(|role| role.id == role_id)
        .expect("the role is listed");
    assert_eq!(edited.name, role_name);
    assert_eq!(edited.permission_list(), ["screens:read", "alarms:read"]);
    let unknown = call::<IgnoredAny>(
        &handle,
        &events,
        CallKey::new("data.roles.save"),
        Call::send::<IgnoredAny>(
            Method::POST,
            "/api/v1/roles",
            json!({ "name": "nope", "permissions": "[\"flows:read\"]" }),
        ),
    )
    .await;
    assert!(
        unknown.is_err(),
        "the server refuses a permission it does not know"
    );
    answer::<IgnoredAny>(
        &handle,
        &events,
        "data.roles.delete",
        Call::send_empty::<IgnoredAny>(Method::DELETE, format!("/api/v1/roles/{role_id}")),
    )
    .await;
    let roles_after: Vec<RbacRole> =
        answer(&handle, &events, "data.roles.list", list_roles()).await;
    assert_eq!(
        roles_after.iter().map(|role| role.id).collect::<Vec<_>>(),
        roles.iter().map(|role| role.id).collect::<Vec<_>>(),
        "the roles are as found"
    );
    println!("role {role_name}: created, permissions edited, deleted");

    // ── API keys ──
    let list_keys = || Call::get::<ApiKeyList>("/api/v1/api-keys");
    let keys_before: ApiKeyList = answer(&handle, &events, "data.api-keys.list", list_keys()).await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock after 1970")
        .as_secs() as i64;
    let body = admin::api_key_body(&format!("e2e key {suffix}"), "api", Some(1), now, &[])
        .expect("a valid key");
    let key: NewApiKey = answer(
        &handle,
        &events,
        "data.api-keys.create",
        Call::send::<NewApiKey>(Method::POST, "/api/v1/api-keys", body),
    )
    .await;
    assert_eq!(key.key.len(), 64, "a 32-byte hex key");
    assert!(!key.warning.is_empty());
    let raw: serde_json::Value = answer(
        &handle,
        &events,
        "data.api-keys.list",
        Call::get::<serde_json::Value>("/api/v1/api-keys"),
    )
    .await;
    assert!(
        !raw.to_string().contains(&key.key),
        "the list never shows a key again"
    );
    // Use it: it reads; it is refused an operator route and the admin ones.
    assert_eq!(
        with_key(url, &key.key, reqwest::Method::GET, "/api/v1/data-sources").await,
        StatusCode::OK
    );
    assert_eq!(
        with_key(
            url,
            &key.key,
            reqwest::Method::POST,
            "/api/v1/notifications/settings"
        )
        .await,
        StatusCode::FORBIDDEN,
        "a read-only key may not write"
    );
    assert_eq!(
        with_key(url, &key.key, reqwest::Method::GET, "/api/v1/users").await,
        StatusCode::FORBIDDEN,
        "no key manages users"
    );
    let keys_now: ApiKeyList = answer(&handle, &events, "data.api-keys.list", list_keys()).await;
    let listed = keys_now
        .keys
        .iter()
        .find(|row| row.id == key.id)
        .expect("the key is listed");
    assert_eq!(listed.key_prefix, key.key[..8]);
    assert!(listed.last_used_at.is_some(), "its use is recorded");
    assert!(
        listed
            .expires_at
            .is_some_and(|at| at > now && at <= now + 86_400)
    );
    answer::<IgnoredAny>(
        &handle,
        &events,
        "data.api-keys.revoke",
        Call::send_empty::<IgnoredAny>(Method::DELETE, format!("/api/v1/api-keys/{}", key.id)),
    )
    .await;
    assert_eq!(
        with_key(url, &key.key, reqwest::Method::GET, "/api/v1/data-sources").await,
        StatusCode::UNAUTHORIZED,
        "a revoked key no longer signs in"
    );
    let keys_after: ApiKeyList = answer(&handle, &events, "data.api-keys.list", list_keys()).await;
    assert_eq!(
        keys_after.keys.iter().map(|row| row.id).collect::<Vec<_>>(),
        keys_before
            .keys
            .iter()
            .map(|row| row.id)
            .collect::<Vec<_>>(),
        "the keys are as found"
    );
    println!(
        "API key {}…: created, used, refused writes, revoked",
        &key.key[..8]
    );

    // ── Notification rules ──
    let list_rules = || Call::get::<Vec<NotificationRule>>("/api/v1/notifications/settings");
    let rules_before: Vec<NotificationRule> =
        answer(&handle, &events, "data.notifications.list", list_rules()).await;
    let body = admin::rule_body("ac_current_l1", "webhook", "http://127.0.0.1:9/e2e", true)
        .expect("a valid rule");
    let created: serde_json::Value = answer(
        &handle,
        &events,
        "data.notifications.save",
        Call::send::<serde_json::Value>(Method::POST, "/api/v1/notifications/settings", body),
    )
    .await;
    let rule_id = created["id"].as_i64().expect("the new rule's id");
    answer::<IgnoredAny>(
        &handle,
        &events,
        "data.notifications.switch",
        Call::send::<IgnoredAny>(
            Method::PUT,
            format!("/api/v1/notifications/settings/{rule_id}"),
            json!({ "enabled": false }),
        ),
    )
    .await;
    let body = admin::rule_body(
        "ac_current_l1",
        "webhook",
        "http://127.0.0.1:9/e2e-a\nhttp://127.0.0.1:9/e2e-b",
        false,
    )
    .expect("a valid rule");
    answer::<IgnoredAny>(
        &handle,
        &events,
        "data.notifications.save",
        Call::send::<IgnoredAny>(
            Method::PUT,
            format!("/api/v1/notifications/settings/{rule_id}"),
            body,
        ),
    )
    .await;
    let rules_now: Vec<NotificationRule> =
        answer(&handle, &events, "data.notifications.list", list_rules()).await;
    let rule = rules_now
        .iter()
        .find(|rule| rule.id == rule_id)
        .expect("the rule is listed")
        .clone();
    assert!(!rule.enabled, "switched off");
    assert_eq!(rule.targets().len(), 2, "edited");
    let outcome: TestOutcome = answer(
        &handle,
        &events,
        "data.notifications.test",
        Call::send::<TestOutcome>(
            Method::POST,
            "/api/v1/notifications/test",
            admin::test_body(&rule),
        ),
    )
    .await;
    assert_eq!(outcome.channel, "webhook");
    assert_eq!(outcome.results.len(), 2, "one outcome per target");
    assert_eq!(outcome.sent(), 0, "nothing listens on port 9");
    answer::<IgnoredAny>(
        &handle,
        &events,
        "data.notifications.delete",
        Call::send_empty::<IgnoredAny>(
            Method::DELETE,
            format!("/api/v1/notifications/settings/{rule_id}"),
        ),
    )
    .await;
    let rules_after: Vec<NotificationRule> =
        answer(&handle, &events, "data.notifications.list", list_rules()).await;
    assert_eq!(
        rules_after.iter().map(|rule| rule.id).collect::<Vec<_>>(),
        rules_before.iter().map(|rule| rule.id).collect::<Vec<_>>(),
        "the rules are as found"
    );
    println!("notification rule {rule_id}: created, switched off, edited, tested, deleted");

    // ── Delete the throwaway user ──
    answer::<IgnoredAny>(
        &handle,
        &events,
        "data.users.delete",
        Call::send_empty::<IgnoredAny>(Method::DELETE, format!("/api/v1/users/{}", made.id)),
    )
    .await;
    let after: Vec<User> = answer(&handle, &events, "data.users.list", list_users()).await;
    assert_eq!(
        after.iter().map(|row| row.id).collect::<Vec<_>>(),
        before.iter().map(|row| row.id).collect::<Vec<_>>(),
        "the users are as found"
    );
    assert!(
        VoltrusApi::new(url).login(&name, &second).await.is_err(),
        "a deleted user cannot sign in"
    );
    match demo.get_json::<IgnoredAny>("/api/v1/data-sources").await {
        Ok(_) => println!(
            "note: a deleted user's open session still reads until its token expires (the server does not revoke it)"
        ),
        Err(error) => println!("a deleted user's open session is refused: {error}"),
    }
    println!("user {name} deleted");
    handle.send(Command::Shutdown);
}

/// The HMI mimic against the live plant: the overview's mimic (seeded by
/// `ci-server.sh`) parses with every widget type and symbol known and every
/// binding a tag the plant has; its connections route; it saves back to a
/// screen of its own unchanged; and a faceplate command from an operator
/// takes the REST write, which a tag that is not writable refuses.
#[tokio::test]
async fn live_mimic_screen() {
    use serde::de::IgnoredAny;
    use voltrus_scada_native::api::{DataSource, Method};
    use voltrus_scada_native::mimic::{
        self, ConnectionRow, EquipmentRow, Items, WidgetKind, connections_path, equipment_path,
    };
    use voltrus_scada_native::screens::{OVERVIEW, Screen};
    use voltrus_scada_native::tag_api::{self, WriteAccepted, WriteMode};
    let Ok(url) = std::env::var("VOLTRUS_E2E_URL") else {
        eprintln!("skipping: VOLTRUS_E2E_URL not set");
        return;
    };
    let user = std::env::var("VOLTRUS_E2E_USERNAME").unwrap_or_else(|_| "admin".into());
    let pass = std::env::var("VOLTRUS_E2E_PASSWORD").expect("VOLTRUS_E2E_PASSWORD");
    let mut api = VoltrusApi::new(&url);
    api.login(&user, &pass).await.expect("sign in");

    let equipment: Items<EquipmentRow> = api
        .get_json(&equipment_path(OVERVIEW))
        .await
        .expect("GET scada-equipment");
    let connections: Items<ConnectionRow> = api
        .get_json(&connections_path(OVERVIEW))
        .await
        .expect("GET scada-connections");
    let layout = mimic::parse(&equipment.items, &connections.items);
    println!(
        "overview mimic: {} widgets, {} connections",
        layout.widgets.len(),
        layout.connections.len()
    );
    assert!(
        layout.widgets.len() >= 40,
        "the CI plant has its mimic (ci-server.sh seeds it)"
    );
    let tags: Vec<DataSource> = api.get_json("/api/v1/data-sources").await.expect("tags");
    for widget in &layout.widgets {
        assert!(
            !matches!(widget.kind, WidgetKind::Other(_)),
            "{}: a known widget type",
            widget.id
        );
        if let Some(resolved) = mimic::resolve(widget)
            && widget.kind == WidgetKind::Symbol
        {
            assert_eq!(
                Some(resolved.def.key),
                widget.text("symbol"),
                "{}: a library symbol",
                widget.id
            );
        }
        for tag in &widget.tags {
            assert!(
                tags.iter().any(|known| known.id == *tag),
                "{}: tag {tag} is the plant's",
                widget.id
            );
        }
    }
    for connection in &layout.connections {
        let (Some(a), Some(b)) = (
            layout.widget(&connection.from),
            layout.widget(&connection.to),
        ) else {
            panic!("{}: joins two widgets", connection.id);
        };
        assert!(mimic::route(a, b, &connection.waypoints).len() >= 2);
    }

    // Editable: the same layout saved to a screen of its own reads back
    // the same.
    let name = format!("Native mimic e2e {}", std::process::id());
    let created: Screen = api
        .send_json(
            Method::POST,
            "/api/v1/screens",
            &serde_json::json!({ "name": name }),
        )
        .await
        .expect("POST /screens");
    let (rows, lines) = mimic::to_rows(&layout);
    api.send_json::<_, IgnoredAny>(
        Method::PUT,
        &equipment_path(&created.id),
        &Items { items: rows },
    )
    .await
    .expect("PUT scada-equipment");
    api.send_json::<_, IgnoredAny>(
        Method::PUT,
        &connections_path(&created.id),
        &Items { items: lines },
    )
    .await
    .expect("PUT scada-connections");
    let saved: Items<EquipmentRow> = api
        .get_json(&equipment_path(&created.id))
        .await
        .expect("the saved equipment");
    let saved_lines: Items<ConnectionRow> = api
        .get_json(&connections_path(&created.id))
        .await
        .expect("the saved connections");
    assert_eq!(
        mimic::parse(&saved.items, &saved_lines.items),
        layout,
        "a saved mimic reads back unchanged"
    );
    api.send_empty::<IgnoredAny>(Method::DELETE, &format!("/api/v1/screens/{}", created.id))
        .await
        .expect("DELETE /screens/{id}");

    // A faceplate command: an admin's goes over the WebSocket, an
    // operator's through the REST write, refused while the tag is locked.
    assert_eq!(mimic::write_route(true, true), Some(WriteMode::Direct));
    let route = mimic::write_route(false, true).expect("operators command");
    let commanded = layout
        .widgets
        .iter()
        .find(|widget| {
            mimic::resolve(widget).is_some_and(|resolved| {
                resolved.def.binding == mimic::Binding::State
                    && widget.flag("writable").unwrap_or(resolved.default_writable)
            })
        })
        .expect("equipment that takes commands");
    let tag = commanded.tag().expect("its tag");
    let body = tag_api::write_request(0.0, "", route).expect("a REST write");
    let refused = api
        .send_json::<_, WriteAccepted>(Method::POST, &format!("/api/v1/tags/{tag}/write"), &body)
        .await;
    assert!(
        refused.is_err(),
        "a tag that is not writable refuses the command"
    );
    println!(
        "{} takes commands; locked, the server refused one",
        commanded.id
    );
}

/// A faceplate command against the live plant, end to end, the way the
/// faceplate sends it: the equipment that takes commands (INV-1 on the
/// inverter's run register, which `ci-server.sh` adds and the simulator
/// keeps as written) unlocked; its enabled choice armed and confirmed over
/// the admin's WebSocket write, then the other one (START or STOP) through
/// an operator's REST write; each value read back from the plant a few
/// polls later. The value ends where it was, and the tag locked again.
#[tokio::test]
async fn live_mimic_command() {
    use std::collections::HashMap;
    use std::time::Instant;

    use serde::de::IgnoredAny;
    use voltrus_scada_native::api::Method;
    use voltrus_scada_native::mimic::{
        self, Armed, ConnectionRow, EquipmentRow, Items, Reading, connections_path, equipment_path,
    };
    use voltrus_scada_native::screens::OVERVIEW;
    use voltrus_scada_native::tag_api::{self, WriteAccepted, WriteMode, WritePolicy};

    /// A row of `GET /api/v1/data`: a tag's value now.
    #[derive(serde::Deserialize)]
    struct Live {
        id: i64,
        value: f64,
    }

    /// `GET /api/v1/commands/{id}`: how a REST write went.
    #[derive(serde::Deserialize)]
    struct Sent {
        status: String,
        #[serde(default)]
        error_message: Option<String>,
    }

    async fn live(api: &VoltrusApi) -> HashMap<i64, f64> {
        let rows: Vec<Live> = api.get_json("/api/v1/data").await.expect("GET /data");
        rows.into_iter().map(|row| (row.id, row.value)).collect()
    }

    fn readings(values: &HashMap<i64, f64>) -> impl Fn(i64) -> Option<Reading> + '_ {
        move |tag| {
            values.get(&tag).map(|value| Reading {
                value: Some(*value),
                ..Reading::default()
            })
        }
    }

    /// The plant reads `want` on `tag`, and still does three seconds (three
    /// polls of the device) later: the device's value, not the write's echo.
    async fn lands(api: &VoltrusApi, tag: i64, want: f64) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let now = live(api).await.get(&tag).copied();
            if now.is_some_and(|value| (value - want).abs() < 1e-9) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "tag {tag} never read {want} (reads {now:?})"
            );
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
        let held = live(api).await.get(&tag).copied();
        assert!(
            held.is_some_and(|value| (value - want).abs() < 1e-9),
            "tag {tag} did not keep {want} (reads {held:?})"
        );
    }
    let Ok(url) = std::env::var("VOLTRUS_E2E_URL") else {
        eprintln!("skipping: VOLTRUS_E2E_URL not set");
        return;
    };
    let user = std::env::var("VOLTRUS_E2E_USERNAME").unwrap_or_else(|_| "admin".into());
    let pass = std::env::var("VOLTRUS_E2E_PASSWORD").expect("VOLTRUS_E2E_PASSWORD");
    let mut api = VoltrusApi::new(&url);
    api.login(&user, &pass).await.expect("sign in");

    let equipment: Items<EquipmentRow> = api
        .get_json(&equipment_path(OVERVIEW))
        .await
        .expect("GET scada-equipment");
    let connections: Items<ConnectionRow> = api
        .get_json(&connections_path(OVERVIEW))
        .await
        .expect("GET scada-connections");
    let layout = mimic::parse(&equipment.items, &connections.items);
    let before = live(&api).await;
    let widget = layout
        .widgets
        .iter()
        .find(|widget| mimic::commands(widget, &readings(&before)).is_some())
        .expect("equipment that takes commands, its tag read");
    let tag = widget.tag().expect("its tag");
    let original = before[&tag];
    println!("{} commands tag {tag}, which reads {original}", widget.id);

    let policy_path = format!("/api/v1/data-sources/{tag}/write-policy");
    let unlocked = WritePolicy {
        writable: true,
        ..WritePolicy::default()
    };
    api.send_json::<_, IgnoredAny>(Method::PATCH, &policy_path, &unlocked)
        .await
        .expect("unlock the tag");

    let (handle, events) = runtime::start().expect("runtime");
    handle.send(Command::SignIn {
        url: url.clone(),
        username: user.clone(),
        password: pass.clone(),
        code: None,
    });
    let live_link = wait_for(&events, 30, |event| match event {
        Event::Link(Link::Live) => Some(()),
        Event::SignInFailed { message, .. } => panic!("sign-in failed: {message}"),
        _ => None,
    })
    .await;
    assert!(live_link.is_some(), "the WebSocket went live");

    // An admin's command goes over the WebSocket, an operator's through the
    // REST write.
    let routes = [
        mimic::write_route(true, true),
        mimic::write_route(false, true),
    ];
    assert_eq!(
        routes,
        [Some(WriteMode::Direct), Some(WriteMode::Immediate)]
    );
    for route in routes.into_iter().flatten() {
        let values = live(&api).await;
        let commands = mimic::commands(widget, &readings(&values)).expect("its commands");
        let choice = if commands.on.enabled {
            commands.on
        } else {
            commands.off
        };
        assert!(choice.enabled, "one of START and STOP is offered");
        let armed = Armed {
            widget: widget.id.clone(),
            tag,
            label: choice.label,
            value: choice.value,
            at: Instant::now(),
        };
        assert!(!armed.expired(Instant::now()), "armed, not lapsed");
        match route {
            WriteMode::Direct => {
                handle.send(Command::Write {
                    id: armed.tag,
                    value: armed.value,
                });
                let written = wait_for(&events, 20, |event| match event {
                    Event::Written {
                        tag: written,
                        result,
                        ..
                    } if written == tag => Some(result),
                    _ => None,
                })
                .await
                .expect("an answer to the WebSocket write");
                if let Err(error) = written {
                    panic!("the WebSocket write of {} failed: {error}", armed.label);
                }
            }
            mode => {
                let body = tag_api::write_request(armed.value, "", mode).expect("a REST write");
                let accepted: WriteAccepted = api
                    .send_json(Method::POST, &format!("/api/v1/tags/{tag}/write"), &body)
                    .await
                    .expect("the REST write");
                let path = format!("/api/v1/commands/{}", accepted.command_id);
                let deadline = Instant::now() + Duration::from_secs(30);
                loop {
                    let sent: Sent = api.get_json(&path).await.expect("the command");
                    match sent.status.as_str() {
                        "acked" => break,
                        "failed" | "expired" | "cancelled" => panic!(
                            "the REST write of {} {}: {:?}",
                            armed.label, sent.status, sent.error_message
                        ),
                        _ => {}
                    }
                    assert!(
                        Instant::now() < deadline,
                        "the REST write of {} stayed {}",
                        armed.label,
                        sent.status
                    );
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
        }
        lands(&api, tag, armed.value).await;
        println!("{route:?}: {} landed ({})", armed.label, armed.value);
    }
    handle.send(Command::Shutdown);

    let after = live(&api).await.get(&tag).copied();
    assert!(
        after.is_some_and(|value| (value - original).abs() < 1e-9),
        "the two commands put tag {tag} back to {original} (reads {after:?})"
    );
    api.send_json::<_, IgnoredAny>(Method::PATCH, &policy_path, &WritePolicy::default())
        .await
        .expect("lock the tag again");
    println!("tag {tag} back at {original}, locked");
}

/// The mimic editor's operations against the live server: on a screen of
/// its own, place two library symbols bound to plant tags, move one,
/// connect them, undo and redo, save the rows with `PUT`, read them back
/// the same, then delete the screen.
#[tokio::test]
async fn live_mimic_editor_round_trip() {
    use serde::de::IgnoredAny;
    use voltrus_scada_native::api::{DataSource, Method};
    use voltrus_scada_native::mimic::edit::{self, Edit, History, Placing};
    use voltrus_scada_native::mimic::{
        self, ConnectionRow, EquipmentRow, Items, Layout, connections_path, equipment_path,
    };
    use voltrus_scada_native::screens::Screen;

    let Ok(url) = std::env::var("VOLTRUS_E2E_URL") else {
        eprintln!("skipping: VOLTRUS_E2E_URL not set");
        return;
    };
    let user = std::env::var("VOLTRUS_E2E_USERNAME").unwrap_or_else(|_| "admin".into());
    let pass = std::env::var("VOLTRUS_E2E_PASSWORD").expect("VOLTRUS_E2E_PASSWORD");
    let mut api = VoltrusApi::new(&url);
    api.login(&user, &pass).await.expect("sign in");
    let tags: Vec<DataSource> = api.get_json("/api/v1/data-sources").await.expect("tags");
    assert!(tags.len() >= 2, "the plant has tags to bind");

    let name = format!("Native mimic editor e2e {}", std::process::id());
    let created: Screen = api
        .send_json(
            Method::POST,
            "/api/v1/screens",
            &serde_json::json!({ "name": name }),
        )
        .await
        .expect("POST /screens");
    let empty: Items<EquipmentRow> = api
        .get_json(&equipment_path(&created.id))
        .await
        .expect("a new screen's equipment");
    assert!(empty.items.is_empty(), "a new screen has no mimic");

    // Add (click-to-add's cascade), bind, move with the grid, connect.
    let mut history = History::new(Layout::default());
    let (w, h) = Placing::Symbol("pump").size();
    let (x, y) = edit::place_at(0, w, h);
    let mut pump = Placing::Symbol("pump").widget(edit::fresh_id("w"), x, y);
    pump.tags = vec![tags[0].id];
    let tank = Placing::Symbol("tank").widget(edit::fresh_id("w"), 200.0, 300.0);
    let (pump_id, tank_id) = (pump.id.clone(), tank.id.clone());
    assert!(history.apply(
        &Edit::Add {
            widgets: vec![pump, tank],
            connections: Vec::new(),
        },
        None,
    ));
    assert!(history.apply(
        &Edit::Bind {
            id: tank_id.clone(),
            tags: vec![tags[1].id],
        },
        None,
    ));
    let start = edit::Rect::of(history.present().widget(&tank_id).expect("the tank"));
    let snapped = edit::snap_move(
        history.present(),
        std::slice::from_ref(&tank_id),
        start,
        123.0,
        47.0,
        edit::Snapping {
            grid: true,
            threshold: 0.0,
        },
    );
    assert!(history.apply(
        &Edit::Move(vec![(
            tank_id.clone(),
            start.x + snapped.dx,
            start.y + snapped.dy
        )]),
        Some("drag:1"),
    ));
    let line = edit::connection(edit::fresh_id("c"), &pump_id, &tank_id, "flow");
    assert!(history.apply(
        &Edit::Add {
            widgets: Vec::new(),
            connections: vec![line],
        },
        None,
    ));
    // Undo the connection and redo it.
    assert!(history.undo());
    assert!(history.present().connections.is_empty());
    assert!(history.redo());
    assert!(history.dirty());
    let layout = history.present().clone();
    let moved = layout.widget(&tank_id).expect("the tank");
    assert_eq!((moved.x, moved.y), (320.0, 350.0), "moved onto the grid");

    // Save as the console does, and read it back the same.
    let named = edit::named(&layout, |id| {
        tags.iter()
            .find(|tag| tag.id == id)
            .map(|tag| tag.name.clone())
    });
    let (rows, lines) = mimic::to_rows(&named);
    api.send_json::<_, IgnoredAny>(
        Method::PUT,
        &equipment_path(&created.id),
        &Items { items: rows },
    )
    .await
    .expect("PUT scada-equipment");
    api.send_json::<_, IgnoredAny>(
        Method::PUT,
        &connections_path(&created.id),
        &Items { items: lines },
    )
    .await
    .expect("PUT scada-connections");
    history.mark_saved(layout.clone());
    assert!(!history.dirty());
    let saved: Items<EquipmentRow> = api
        .get_json(&equipment_path(&created.id))
        .await
        .expect("the saved equipment");
    let saved_lines: Items<ConnectionRow> = api
        .get_json(&connections_path(&created.id))
        .await
        .expect("the saved connections");
    let read = mimic::parse(&saved.items, &saved_lines.items);
    assert_eq!(read, named, "the saved mimic reads back unchanged");
    assert_eq!(read.widgets[0].name, tags[0].name, "named after its tag");
    assert_eq!(read.connections.len(), 1);

    api.send_empty::<IgnoredAny>(Method::DELETE, &format!("/api/v1/screens/{}", created.id))
        .await
        .expect("DELETE /screens/{id}");
    println!(
        "mimic editor: {} widgets and {} connection saved to {} and read back",
        read.widgets.len(),
        read.connections.len(),
        created.id
    );
}

mod eng;

/// Data Manager › Engineering against the live plant: every REST path the
/// System, Config snapshots, MQTT broker, EDR, Import, Flows and Scripts
/// sections call, with create → read → update → delete round trips that
/// leave the plant as it was.
#[tokio::test]
async fn live_engineering_tools() {
    let Ok(url) = std::env::var("VOLTRUS_E2E_URL") else {
        eprintln!("skipping: VOLTRUS_E2E_URL not set");
        return;
    };
    let user = std::env::var("VOLTRUS_E2E_USERNAME").unwrap_or_else(|_| "admin".into());
    let pass = std::env::var("VOLTRUS_E2E_PASSWORD").expect("VOLTRUS_E2E_PASSWORD");
    let mut api = VoltrusApi::new(&url);
    api.login(&user, &pass).await.expect("sign in");

    eng::system::round_trip(&api).await;
    eng::snapshots::round_trip(&api).await;
    eng::mqtt::round_trip(&api).await;
    eng::edr::round_trip(&api).await;
    eng::imports::round_trip(&api).await;
    eng::flows::round_trip(&api).await;
    eng::scripts::round_trip(&api).await;
}

mod protocols;

/// Data Manager › Protocols: Modbus (import, registers, restart, scans,
/// simulation profiles and switch), OPC UA, S7, EtherNet/IP, DNP3 and
/// BACnet (import, objects, discovery), each device created, read,
/// changed and deleted again; see `tests/protocols/mod.rs`.
#[tokio::test]
async fn live_protocol_device_managers() {
    let Ok(url) = std::env::var("VOLTRUS_E2E_URL") else {
        eprintln!("skipping: VOLTRUS_E2E_URL not set");
        return;
    };
    let user = std::env::var("VOLTRUS_E2E_USERNAME").unwrap_or_else(|_| "admin".into());
    let pass = std::env::var("VOLTRUS_E2E_PASSWORD").expect("VOLTRUS_E2E_PASSWORD");
    protocols::run(&url, &user, &pass).await;
}

/// Data Manager › Insights against the live plant, every path the OEE,
/// Analytics and Recipes sections call: a shift added and deleted, a
/// downtime event opened and closed with a reason on a device of its own
/// (the server has no route to delete one), the OEE figures over it, the
/// bucketed aggregate and the period comparison of a plant metric, and a
/// recipe saved from the inverter's values, read, renamed, loaded (its
/// queued commands read one by one, and cancelled while still unsent) and
/// deleted.
#[tokio::test]
async fn live_data_manager_insights() {
    use serde::de::IgnoredAny;
    use voltrus_scada_native::api::insights::{
        self, Bucket, CloseDowntime, ComparisonResult, DowntimeEvent, NewDowntime, NewRecipe,
        NewShift, OeeMetrics, Recipe, RecipeLoad, RecipeUpdate, ShiftConfig, WEEKDAYS,
    };
    use voltrus_scada_native::api::ops::{QueuedCommand, cancel_path};
    use voltrus_scada_native::api::{DataSource, Method};

    let Ok(url) = std::env::var("VOLTRUS_E2E_URL") else {
        eprintln!("skipping: VOLTRUS_E2E_URL not set");
        return;
    };
    let user = std::env::var("VOLTRUS_E2E_USERNAME").unwrap_or_else(|_| "admin".into());
    let pass = std::env::var("VOLTRUS_E2E_PASSWORD").expect("VOLTRUS_E2E_PASSWORD");
    let mut api = VoltrusApi::new(&url);
    api.login(&user, &pass).await.expect("sign in");
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(0))
    };

    // ── OEE: the shift schedule ──
    let before: Vec<ShiftConfig> = api
        .get_json(insights::SHIFTS_PATH)
        .await
        .expect("GET /oee/shifts");
    let name = format!("e2e native {}", std::process::id());
    let body = NewShift::parse(&name, "22:30", "8", WEEKDAYS).expect("a valid shift");
    let shift: ShiftConfig = api
        .send_json(Method::POST, insights::SHIFTS_PATH, &body)
        .await
        .expect("POST /oee/shifts");
    assert_eq!(
        (shift.name.as_str(), shift.start_hour, shift.start_minute),
        (name.as_str(), 22, 30)
    );
    assert_eq!(shift.window_label(), "22:30–06:30 +1");
    let listed: Vec<ShiftConfig> = api.get_json(insights::SHIFTS_PATH).await.expect("shifts");
    assert!(
        listed
            .iter()
            .any(|row| row.id == shift.id && row.days_mask == WEEKDAYS)
    );
    api.send_empty::<IgnoredAny>(Method::DELETE, &insights::shift_path(shift.id))
        .await
        .expect("DELETE /oee/shifts/{id}");
    let after: Vec<ShiftConfig> = api.get_json(insights::SHIFTS_PATH).await.expect("shifts");
    assert_eq!(
        after.iter().map(|row| row.id).collect::<Vec<_>>(),
        before.iter().map(|row| row.id).collect::<Vec<_>>(),
        "the schedule is as it was"
    );
    println!("shift {} added and deleted", shift.id);

    // ── OEE: a downtime event on a device of its own ──
    let device = format!("e2e_native_oee_{}", std::process::id());
    let opened: DowntimeEvent = api
        .send_json(
            Method::POST,
            insights::DOWNTIME_PATH,
            &NewDowntime::new(&device, "faulted").expect("a valid event"),
        )
        .await
        .expect("POST /oee/downtime");
    assert!(opened.is_open() && opened.device_id == device && opened.state == "faulted");
    let from = now() - 3600;
    let open: Vec<DowntimeEvent> = api
        .get_json(&insights::downtime_path(Some(&device), from, now() + 5))
        .await
        .expect("GET /oee/downtime");
    assert!(
        open.iter()
            .any(|event| event.id == opened.id && event.is_open())
    );
    tokio::time::sleep(Duration::from_millis(1100)).await;
    api.send_json::<_, IgnoredAny>(
        Method::PUT,
        &insights::close_downtime_path(opened.id),
        &CloseDowntime::new("e2e: bearing replaced"),
    )
    .await
    .expect("PUT /oee/downtime/{id}/close");
    let closed: Vec<DowntimeEvent> = api
        .get_json(&insights::downtime_path(Some(&device), from, now() + 5))
        .await
        .expect("GET /oee/downtime");
    let event = closed
        .iter()
        .find(|event| event.id == opened.id)
        .expect("the event is listed");
    assert!(!event.is_open());
    assert_eq!(event.reason.as_deref(), Some("e2e: bearing replaced"));
    let metrics: OeeMetrics = api
        .get_json(&insights::oee_metrics_path(&device, from, now() + 5))
        .await
        .expect("GET /oee/metrics");
    assert_eq!(metrics.downtime_count, 1);
    assert!(metrics.availability < 1.0 && metrics.availability > 0.9);
    assert!(
        (metrics.oee - metrics.availability * metrics.performance * metrics.quality).abs() < 1e-9
    );
    println!(
        "downtime {} opened and closed; availability {:.4}",
        opened.id, metrics.availability
    );

    // ── Analytics: a plant metric ──
    let tags: Vec<DataSource> = api.get_json("/api/v1/data-sources").await.expect("tags");
    let tag = tags
        .iter()
        .find(|tag| tag.device_id == "sma_inv_1")
        .or_else(|| tags.iter().find(|tag| !tag.device_id.is_empty()))
        .expect("a device tag");
    let (to, from) = (now(), now() - 3600);
    let buckets: Vec<Bucket> = api
        .get_json(&insights::aggregate_path(
            &tag.device_id,
            &tag.key,
            from,
            to,
            60,
        ))
        .await
        .expect("GET /analytics/aggregate");
    assert!(
        !buckets.is_empty(),
        "{}/{} has stored values",
        tag.device_id,
        tag.key
    );
    assert!(
        buckets.windows(2).all(|pair| pair[0].0 < pair[1].0),
        "oldest first"
    );
    let overall = insights::overall(&buckets).expect("figures");
    assert!(overall.min <= overall.avg && overall.avg <= overall.max);
    // As the section does: the server answers an empty half with no values,
    // so the plain halves of the range are asked for.
    let (current, previous) = insights::halves(from, to);
    let compared: ComparisonResult = api
        .get_json(&insights::compare_path(
            &tag.device_id,
            &tag.key,
            current,
            previous,
        ))
        .await
        .expect("GET /analytics/compare");
    assert_eq!(compared.metric, tag.key);
    assert!(compared.current.count > 0, "the recent half has values");
    println!(
        "{}: {} buckets, {} samples; recent half {:+.1}%",
        tag.key, overall.buckets, overall.samples, compared.change_percent
    );

    // ── Recipes: save, read, rename, load, delete ──
    let recipe_name = format!("e2e native recipe {}", std::process::id());
    let created: Recipe = api
        .send_json(
            Method::POST,
            insights::RECIPES_PATH,
            &NewRecipe::new(&recipe_name, &tag.device_id, "e2e", "").expect("a valid recipe"),
        )
        .await
        .expect("POST /recipes");
    assert_eq!(
        (created.name.as_str(), created.version),
        (recipe_name.as_str(), 1)
    );
    assert!(
        !created.values().is_empty(),
        "the device's current values are kept"
    );
    let listed: Vec<Recipe> = api
        .get_json(&insights::recipes_path(Some(&tag.device_id)))
        .await
        .expect("GET /recipes?device_id=");
    assert!(listed.iter().any(|recipe| recipe.id == created.id));
    let read: Recipe = api
        .get_json(&insights::recipe_path(created.id))
        .await
        .expect("GET /recipes/{id}");
    assert_eq!(read.values, created.values);
    let renamed: Recipe = api
        .send_json(
            Method::PUT,
            &insights::recipe_path(created.id),
            &RecipeUpdate::new(&format!("{recipe_name} v2"), "", "renamed by e2e").expect("valid"),
        )
        .await
        .expect("PUT /recipes/{id}");
    assert_eq!(renamed.version, 2);
    assert_eq!(renamed.category(), None, "the category is cleared");
    assert_eq!(renamed.description(), Some("renamed by e2e"));
    let load: RecipeLoad = api
        .send_empty(Method::POST, &insights::load_path(created.id))
        .await
        .expect("POST /recipes/{id}/load");
    // Every value is either queued or refused by its tag's write policy (the
    // plant's tags are read-only unless made writable), never dropped.
    assert_eq!(
        load.command_ids.len() + load.refused.len(),
        created.values().len(),
        "{load:?}"
    );
    assert_eq!(load.ok, load.refused.is_empty(), "{load:?}");
    assert!(load.refused.iter().all(|r| !r.error.is_empty()), "{load:?}");
    for id in &load.command_ids {
        let command: QueuedCommand = api
            .get_json(&insights::command_path(id))
            .await
            .expect("GET /commands/{id}");
        assert_eq!(&command.id, id);
        assert!(
            command.created_by.starts_with("recipe:"),
            "{}",
            command.created_by
        );
        if command.is_cancellable() {
            // Restore the queue: an unsent command of the test goes.
            let _ = api
                .send_empty::<IgnoredAny>(Method::POST, &cancel_path(id))
                .await;
        }
    }
    println!("recipe {} loaded: {}", created.id, load.message);
    api.send_empty::<IgnoredAny>(Method::DELETE, &insights::recipe_path(created.id))
        .await
        .expect("DELETE /recipes/{id}");
    let left: Vec<Recipe> = api
        .get_json(&insights::recipes_path(None))
        .await
        .expect("GET /recipes");
    assert!(
        !left.iter().any(|recipe| recipe.id == created.id),
        "the recipe is gone"
    );
}

/// The Designer's save through the live server, as the web Designer saves:
/// the WTP fixture rows with Designer edits (a move, a label, a primary tag
/// rebind that drops the stored name, a label expression, a group, a lock
/// and an align) put with one `PUT scada-layout` based on the revision
/// loaded, read back the same; a save based on a stale revision is refused
/// (409) and writes nothing; the screen deleted.
#[tokio::test]
async fn live_designer_save() {
    use serde::de::IgnoredAny;
    use voltrus_scada_native::api::Method;
    use voltrus_scada_native::designer::arrange::{self, Align};
    use voltrus_scada_native::designer::{self, Binding, Saved};
    use voltrus_scada_native::mimic::edit::{Edit, History};
    use voltrus_scada_native::mimic::{self, ConnectionRow, EquipmentRow};
    use voltrus_scada_native::screens::Screen;
    let Ok(url) = std::env::var("VOLTRUS_E2E_URL") else {
        eprintln!("skipping: VOLTRUS_E2E_URL not set");
        return;
    };
    let user = std::env::var("VOLTRUS_E2E_USERNAME").unwrap_or_else(|_| "admin".into());
    let pass = std::env::var("VOLTRUS_E2E_PASSWORD").expect("VOLTRUS_E2E_PASSWORD");
    let mut api = VoltrusApi::new(&url);
    api.login(&user, &pass).await.expect("sign in");

    #[derive(serde::Deserialize)]
    struct Fixture {
        equipment: Vec<EquipmentRow>,
        connections: Vec<ConnectionRow>,
    }
    let fixture: Fixture =
        serde_json::from_str(include_str!("fixtures/designer/wtp-rows.json")).expect("fixture");
    let mut history = History::new(mimic::parse(&fixture.equipment, &fixture.connections));
    let widget = |h: &History, id: &str| h.present().widget(id).expect(id).clone();
    let ids = |list: &[&str]| list.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
    let edits = [
        Edit::Move(vec![("e012".into(), 200.0, 180.0)]),
        designer::set_label(&widget(&history, "e011"), "XV-101 Intake"),
        designer::bind_primary(&widget(&history, "e003"), Some(7)),
    ];
    for edit in &edits {
        assert!(history.apply(edit, None));
    }
    let expr = Binding::Expr {
        expr: "text({wtp/raw_tank_level}, 1) + \" %\"".into(),
    };
    let bound = designer::set_binding(&widget(&history, "e016"), "label", Some(&expr));
    assert!(history.apply(&bound, None));
    for edit in [
        arrange::group(history.present(), &ids(&["e012", "e013"]), "g_e2e"),
        arrange::lock(history.present(), &ids(&["e016"]), true),
        arrange::align(
            history.present(),
            &ids(&["e011", "e012", "e013"]),
            Align::Left,
        ),
    ] {
        assert!(history.apply(&edit.expect("an arrange edit"), None));
    }
    let name = |_: i64| Some("Tag seven".to_owned());
    let (rows, lines) = designer::rows(history.present(), &name);

    let created: Screen = api
        .send_json(
            Method::POST,
            "/api/v1/screens",
            &serde_json::json!({ "name": format!("Native designer e2e {}", std::process::id()) }),
        )
        .await
        .expect("POST /screens");
    // Deletes the screen however the test ends, a failed assertion too.
    struct DeleteScreen {
        base: String,
        token: Option<String>,
        id: String,
    }
    impl Drop for DeleteScreen {
        fn drop(&mut self) {
            let mut api = VoltrusApi::new(&self.base);
            api.token = self.token.clone();
            let path = format!("/api/v1/screens/{}", self.id);
            // Its own thread and runtime: the test's may be unwinding.
            let deleted = std::thread::spawn(move || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .ok()?
                    .block_on(api.send_empty::<IgnoredAny>(Method::DELETE, &path))
                    .ok()
            })
            .join();
            if !matches!(deleted, Ok(Some(_))) {
                eprintln!("could not delete screen {}", self.id);
            }
        }
    }
    let cleanup = DeleteScreen {
        base: api.base.clone(),
        token: api.token.clone(),
        id: created.id.clone(),
    };
    let (empty, base) = designer::load(&api, &created.id)
        .await
        .expect("GET scada-layout");
    assert!(empty.widgets.is_empty());
    let base = base.expect("the server gives the layout's revision");
    let saved = designer::save(
        &api,
        &created.id,
        rows.clone(),
        lines.clone(),
        Some(base.clone()),
    )
    .await
    .expect("PUT scada-layout");
    let Saved::Done {
        revision: Some(revision),
    } = saved
    else {
        panic!("saved with a new revision: {saved:?}");
    };
    assert_ne!(revision, base);
    // A second editor still on the first revision is refused.
    let stale = designer::save(&api, &created.id, Vec::new(), Vec::new(), Some(base))
        .await
        .expect("an answer");
    let Saved::Conflict {
        revision: current, ..
    } = stale
    else {
        panic!("a stale save is refused: {stale:?}");
    };
    assert_eq!(current, revision, "the conflict names the current revision");
    let (back, read_revision) = designer::load(&api, &created.id)
        .await
        .expect("the saved layout");
    drop(cleanup);
    assert_eq!(read_revision.as_deref(), Some(revision.as_str()));
    assert_eq!(
        back,
        designer::named(history.present(), &name),
        "the Designer's save reads back unchanged; the refused one wrote nothing"
    );
    let kpi = back.widget("e003").expect("e003");
    assert_eq!(kpi.name, "Tag seven", "the name follows the new tag");
    assert!(
        designer::bindings::binding_of(&back.widget("e016").expect("e016").config, "label")
            .is_some()
    );
    assert!(arrange::is_locked(back.widget("e016").expect("e016")));
    assert_eq!(
        arrange::group_of(back.widget("e013").expect("e013")),
        Some("g_e2e")
    );
    println!(
        "designer save: {} rows read back unchanged",
        back.widgets.len()
    );
}
