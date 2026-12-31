//! Tests of the console as a whole: the session's end, the kiosk lock,
//! the keymap and the routing of REST answers.

use std::path::Path;
use std::time::{Duration, Instant};

use gpui::{Action, AppContext as _, Bounds, Pixels, TestAppContext, px, size};
use voltrus_scada_native::api::Alarm;
use voltrus_scada_native::runtime::{CallKey, Command, Event, Link, Reply};

use super::audio::Annunciator;
use super::keys::{
    ShellOpenSettings, ShellToggleNotifications, ShowMore, ShowNavMenu, StartStress, StopStress,
    ToggleHelp, TogglePalette,
};
use super::navfit::Fit;
use super::shell::Shell;
use super::station::Status;
use super::testing::Harness;
use super::text_area::TextArea;
use super::{Phase, pages, views};

/// Page state a session leaves behind.
#[derive(Default)]
struct Leftover(u32);

fn critical_alarm() -> Alarm {
    Alarm {
        id: 1,
        source_key: "plts_1.p".into(),
        severity: "critical".into(),
        state: "active".into(),
        ..Alarm::default()
    }
}

fn sounding(h: &mut Harness) -> bool {
    h.update(|console, _, _| {
        console
            .state_ref::<Annunciator>()
            .and_then(Annunciator::wanted)
            .is_some()
    })
}

#[gpui::test]
fn signing_out_drops_the_sessions_page_state(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.sign_in("admin");
    let epoch = h.update(|console, _, _| {
        console.state::<Leftover>().0 = 7;
        console.state::<Shell>().prefs.os_notifications = true;
        console.session_epoch()
    });
    h.update(|console, window, cx| console.sign_out(window, cx));
    h.update(|console, _, _| {
        assert!(
            console.state_ref::<Leftover>().is_none(),
            "a page's state does not reach the next user"
        );
        assert!(
            console
                .state_ref::<Shell>()
                .is_some_and(|shell| shell.prefs.os_notifications),
            "the operator's own preferences stay"
        );
        assert!(console.session_epoch() > epoch);
    });
}

#[gpui::test]
fn a_later_sign_in_starts_without_the_earlier_sessions_state(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.sign_in("admin");
    // What a page made after the link failed, before signing in again.
    h.event(Event::Link(Link::Failed("Not authorised: revoked".into())));
    h.update(|console, _, _| console.state::<Leftover>().0 = 3);
    h.sign_in("demo");
    assert!(h.update(|console, _, _| console.state_ref::<Leftover>().is_none()));
}

#[gpui::test]
fn a_failed_link_silences_the_alarm_sound(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.sign_in("admin");
    h.event(Event::Alarms {
        alarms: vec![critical_alarm()],
        capped: false,
    });
    assert!(sounding(&mut h), "an unacknowledged critical alarm sounds");
    h.event(Event::Link(Link::Failed("Not authorised: revoked".into())));
    assert!(!sounding(&mut h), "the session ended: silence");
    h.update(|console, _, _| {
        assert!(console.alarms.is_empty());
        assert_eq!(console.phase, Phase::Console, "the reason stays on show");
    });
}

fn stress_started(h: &mut Harness) -> bool {
    h.cx.dispatch_action(StartStress);
    h.commands()
        .iter()
        .any(|command| matches!(command, Command::Stress(_)))
}

#[gpui::test]
fn only_an_admin_without_the_kiosk_lock_starts_a_stress_run(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.sign_in("demo");
    assert!(!stress_started(&mut h), "an operator keeps the session");

    let mut h = Harness::new(cx);
    h.sign_in("admin");
    h.update(|console, _, _| console.state::<Shell>().prefs.kiosk = true);
    assert!(!stress_started(&mut h), "the kiosk lock keeps the session");
    h.update(|console, _, _| console.state::<Shell>().prefs.kiosk = false);
    assert!(stress_started(&mut h));

    // Locked during the run: stopping it would sign out.
    h.update(|console, _, _| console.state::<Shell>().prefs.kiosk = true);
    h.cx.dispatch_action(StopStress);
    assert!(
        !h.commands()
            .iter()
            .any(|command| matches!(command, Command::SignOut))
    );
    assert_eq!(h.update(|console, _, _| console.phase), Phase::Console);
}

#[gpui::test]
fn the_kiosk_lock_holds_in_the_console_only(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.update(|console, _, _| console.state::<Shell>().prefs.kiosk = true);
    assert!(
        !h.update(|console, _, _| console.kiosk_locked()),
        "the sign-in card can be quit"
    );
    h.sign_in("admin");
    assert!(h.update(|console, _, _| console.kiosk_locked()));
}

#[gpui::test]
fn a_text_area_adds_no_key_bindings(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let count = |h: &mut Harness| {
        h.cx.update(|_, cx| cx.key_bindings().borrow().bindings().len())
    };
    let before = count(&mut h);
    let _area = h.cx.update(|_, cx| cx.new(|cx| TextArea::new(3, cx)));
    assert_eq!(count(&mut h), before, "the keymap already has its keys");
}

#[gpui::test]
fn a_code_editor_adds_no_key_bindings(cx: &mut TestAppContext) {
    use super::views::data_manager::scripts::code_editor::CodeEditor;
    let mut h = Harness::new(cx);
    let count = |h: &mut Harness| {
        h.cx.update(|_, cx| cx.key_bindings().borrow().bindings().len())
    };
    let before = count(&mut h);
    let _editor = h.cx.update(|_, cx| cx.new(CodeEditor::new));
    assert_eq!(count(&mut h), before, "the keymap already has its keys");
}

/// Every call key name written out in the console's source.
fn call_key_names(dir: &Path, names: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).expect("the console's source") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            call_key_names(&path, names);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let text = std::fs::read_to_string(&path).expect("a source file");
            for (at, found) in text.match_indices("CallKey::new(\"") {
                let rest = &text[at + found.len()..];
                if let Some(end) = rest.find('"') {
                    names.push((rest[..end].to_owned(), path.display().to_string()));
                }
            }
        }
    }
}

#[test]
fn every_call_key_scope_has_an_owner() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/console");
    let mut names = Vec::new();
    call_key_names(&dir, &mut names);
    assert!(names.len() > 20, "found the calls: {names:?}");
    for (name, file) in names {
        let mut parts = name.split('.');
        let scope = parts.next().unwrap_or_default();
        let owned = match scope {
            "shell" => true,
            // The local station's health checks (`console::station`).
            "station" => true,
            "data" => parts.next().is_some_and(|section| {
                views::data_manager::SECTIONS
                    .iter()
                    .any(|spec| spec.id == section && spec.on_reply.is_some())
            }),
            _ => pages::by_id(scope).is_some_and(|spec| spec.on_reply.is_some()),
        };
        assert!(
            owned,
            "{name} ({file}): no page or section answers it, so its reply is lost"
        );
    }
}

/// The width of the window's controls where the console draws them (not on
/// macOS).
fn drawn_controls() -> f32 {
    if views::window_controls::SHOWN {
        f32::from(views::window_controls::WIDTH)
    } else {
        0.0
    }
}

/// The navbar's parts left to right as drawn at `fit`.
fn navbar_parts(h: &mut Harness, fit: Fit) -> Vec<(&'static str, Bounds<Pixels>)> {
    let mut names = vec!["nav-brand", "nav-tabs", "nav-search"];
    if fit.folds_controls() {
        names.push("nav-menu");
    } else {
        names.extend([
            "nav-control-0",
            "nav-control-1",
            "nav-control-2",
            "nav-control-3",
        ]);
    }
    names.extend(["nav-avatar", "nav-sign-out"]);
    names
        .into_iter()
        .map(|name| {
            let bounds =
                h.cx.debug_bounds(name)
                    .unwrap_or_else(|| panic!("{name} is drawn at {fit:?}"));
            (name, bounds)
        })
        .collect()
}

#[gpui::test]
fn the_navbar_steps_down_to_fit_every_window_width(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.sign_in("admin");
    let mut fits = Vec::new();
    for width in [
        2400.0_f32, 1728.0, 1440.0, 1280.0, 1180.0, 1100.0, 1024.0, 960.0, 900.0, 860.0, 800.0,
        760.0, 720.0, 640.0, 600.0,
    ] {
        // Where the console draws the window's controls they take the room of
        // the last two, and the window is never under 1024 anyway.
        if width < 700.0 && views::window_controls::SHOWN {
            continue;
        }
        h.cx.simulate_resize(size(px(width), px(760.0)));
        h.draw();
        let fit = h.update(|console, _, _| console.nav_fit);
        if let Some(wider) = fits.last() {
            assert!(fit >= *wider, "{width}: {fit:?} after {wider:?}");
        }
        fits.push(fit);
        let parts = navbar_parts(&mut h, fit);
        for pair in parts.windows(2) {
            let ((a, a_at), (b, b_at)) = (pair[0], pair[1]);
            assert!(
                a_at.right() <= b_at.left() + px(0.5),
                "{width} ({fit:?}): {a} {a_at:?} runs into {b} {b_at:?}"
            );
        }
        // The avatar and sign-out whole, clear of the window's edge (and
        // of its controls, where the console draws them).
        let controls = drawn_controls();
        for (name, at) in &parts[parts.len() - 2..] {
            assert!(
                at.right() <= px(width - 12.0 - controls + 0.5),
                "{width} ({fit:?}): {name} {at:?} is clipped"
            );
            assert!(at.size.width >= px(22.0), "{width}: {name} {at:?} squeezed");
        }
        // The tabs are not clipped either: the More button ends inside.
        let tabs = h.cx.debug_bounds("nav-tabs").expect("the tabs");
        let more = h.cx.debug_bounds("nav-more").expect("the More button");
        assert!(
            more.right() <= tabs.right() + px(0.5),
            "{width} ({fit:?}): the tabs {tabs:?} clip More {more:?}"
        );
    }
    assert_eq!(fits[0], Fit::Full, "a wide window shows everything");
    assert!(
        fits.last().is_some_and(|fit| fit.folds_controls()),
        "a narrow window folds the controls: {fits:?}"
    );
}

#[gpui::test]
fn menus_and_popovers_open_inside_a_small_window(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.sign_in("admin");
    let window = size(px(600.0 + drawn_controls()), px(480.0));
    h.cx.simulate_resize(window);
    h.draw();
    assert!(h.update(|console, _, _| console.nav_fit.folds_controls()));
    let opens: [(&str, Box<dyn Action>); 6] = [
        (views::navbar::MENU, Box::new(ShowNavMenu)),
        ("more", Box::new(ShowMore)),
        ("palette", Box::new(TogglePalette)),
        ("help", Box::new(ToggleHelp)),
        ("settings", Box::new(ShellOpenSettings)),
        ("notifications", Box::new(ShellToggleNotifications)),
    ];
    for (id, action) in opens {
        h.cx.update(|window, cx| window.dispatch_action(action, cx));
        h.draw();
        assert!(
            h.update(|console, _, _| console.overlay_is(id)),
            "{id} opens"
        );
        let card =
            h.cx.debug_bounds("overlay-card")
                .expect("the overlay's card");
        assert!(
            card.left() >= px(0.0)
                && card.top() >= px(0.0)
                && card.right() <= window.width
                && card.bottom() <= window.height,
            "{id}: {card:?} is outside the window"
        );
        h.update(|console, window, cx| console.close_overlay(window, cx));
    }
    // The notifications popover opens under the menu button standing in for
    // the bell, lined up with its right edge.
    let button = h.cx.debug_bounds("nav-menu").expect("the menu button");
    h.cx.update(|window, cx| window.dispatch_action(Box::new(ShellToggleNotifications), cx));
    h.draw();
    let card = h.cx.debug_bounds("overlay-card").expect("the popover");
    assert!(
        (card.right() - button.right()).abs() < px(1.0),
        "{card:?} {button:?}"
    );
    h.update(|console, window, cx| console.close_overlay(window, cx));
    // The menu's rows run the controls: the second is Settings.
    h.cx.update(|window, cx| window.dispatch_action(Box::new(ShowNavMenu), cx));
    h.draw();
    h.keys("down enter");
    assert!(h.update(|console, _, _| console.overlay_is("settings")));
}

/// A station directory of its own, with a `station.toml` if `credential`.
fn station_dir(name: &str, credential: bool) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "voltrus-native-console-station-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    if credential {
        std::fs::write(
            dir.join("station.toml"),
            "url = \"http://127.0.0.1:3999\"\nusername = \"station\"\npassword = \"s3cret\"\n",
        )
        .unwrap();
    }
    dir
}

/// A console launched in local station mode on `dir`.
fn at_station(cx: &mut TestAppContext, dir: &Path) -> Harness {
    let dir = dir.to_owned();
    let mut h = Harness::with(cx, move |launch| {
        launch.station_dir = Some(dir);
        launch.local_station = true;
    });
    h.draw();
    h
}

/// The health checks sent since the last look, by their sequence.
fn health_checks(h: &mut Harness) -> Vec<i64> {
    h.commands()
        .into_iter()
        .filter_map(|command| match command {
            Command::Public { key, .. } if key.name == "station.health" => Some(key.arg),
            _ => None,
        })
        .collect()
}

fn station_status(h: &mut Harness) -> Option<Status> {
    h.update(|console, _, _| {
        console
            .station
            .local
            .as_ref()
            .map(|local| local.status.clone())
    })
}

/// The station's session signed in two minutes ago.
fn lasted(h: &mut Harness) {
    h.update(|console, _, _| {
        if let Some(local) = console.station.local.as_mut() {
            local.live_since = Some(Instant::now() - Duration::from_secs(120));
        }
    });
}

/// The station's first health check answered: up, so it signs in.
fn station_up(h: &mut Harness, seq: i64) {
    h.event(Event::PublicReply {
        key: CallKey::new("station.health").with(seq),
        reply: Reply::ok(()),
    });
    assert!(
        h.commands()
            .iter()
            .any(|command| matches!(command, Command::SignIn { .. })),
        "signs in once the server is up"
    );
}

#[gpui::test]
fn a_session_that_ends_at_once_signs_in_again_after_the_back_off(cx: &mut TestAppContext) {
    let dir = station_dir("short-session", true);
    let mut h = at_station(cx, &dir);
    station_up(&mut h, 1);
    h.sign_in("operator");
    h.event(Event::Link(Link::Failed("Not authorised".into())));
    assert!(health_checks(&mut h).is_empty(), "not at once");
    h.cx.executor().advance_clock(Duration::from_secs(1));
    h.cx.run_until_parked();
    assert_eq!(health_checks(&mut h), [2], "after the back-off");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[gpui::test]
fn a_locked_station_account_is_tried_again_once_the_lock_runs_out(cx: &mut TestAppContext) {
    let dir = station_dir("locked", true);
    let mut h = at_station(cx, &dir);
    station_up(&mut h, 1);
    h.event(Event::SignInFailed {
        message: "Account locked. Please try again later.".into(),
        refused: true,
        two_step: false,
    });
    assert!(matches!(station_status(&mut h), Some(Status::Refused(_))));
    h.cx.executor().advance_clock(Duration::from_secs(10 * 60));
    h.cx.run_until_parked();
    assert!(health_checks(&mut h).is_empty(), "not while locked");
    h.cx.executor().advance_clock(Duration::from_secs(10 * 60));
    h.cx.run_until_parked();
    assert_eq!(health_checks(&mut h), [2], "once the lock has run out");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[gpui::test]
fn a_refusal_that_may_be_a_lock_is_tried_again_once_a_lock_would_run_out(cx: &mut TestAppContext) {
    let dir = station_dir("maybe-locked", true);
    let mut h = at_station(cx, &dir);
    station_up(&mut h, 1);
    h.event(Event::SignInFailed {
        message: "Invalid credentials, or too many attempts: try again later".into(),
        refused: true,
        two_step: false,
    });
    assert!(matches!(station_status(&mut h), Some(Status::Refused(_))));
    h.cx.executor().advance_clock(Duration::from_secs(10 * 60));
    h.cx.run_until_parked();
    assert!(health_checks(&mut h).is_empty());
    h.cx.executor().advance_clock(Duration::from_secs(10 * 60));
    h.cx.run_until_parked();
    assert_eq!(health_checks(&mut h), [2]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[gpui::test]
fn a_station_account_asked_for_a_new_password_signs_out_and_says_how(cx: &mut TestAppContext) {
    let dir = station_dir("expired", true);
    let mut h = at_station(cx, &dir);
    station_up(&mut h, 1);
    h.event(Event::SignedIn {
        username: "station".into(),
        role: "operator".into(),
        server: "http://127.0.0.1:3999".into(),
        must_change_password: true,
        password_expired: true,
    });
    assert!(
        h.commands()
            .iter()
            .any(|command| matches!(command, Command::SignOut))
    );
    assert!(matches!(
        station_status(&mut h),
        Some(Status::Refused(reason)) if reason.contains("--new-password")
    ));
    h.update(|console, _, _| {
        assert_ne!(console.phase, Phase::ChangePassword);
        assert!(console.user.is_none());
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

#[gpui::test]
fn a_local_station_shows_its_state_and_signs_in_by_itself(cx: &mut TestAppContext) {
    let dir = station_dir("connect", true);
    let mut h = at_station(cx, &dir);
    assert_eq!(station_status(&mut h), Some(Status::Connecting));
    assert!(h.cx.debug_bounds("station-dir").is_some());
    assert!(
        h.cx.debug_bounds("sign-in-card").is_none(),
        "the station's state stands in for the sign-in card"
    );
    // The server is up: the console signs in with the station's account.
    h.event(Event::PublicReply {
        key: CallKey::new("station.health").with(1),
        reply: Reply::ok(()),
    });
    let sign_in = h.commands().into_iter().find_map(|command| match command {
        Command::SignIn {
            url,
            username,
            password,
            ..
        } => Some((url, username, password)),
        _ => None,
    });
    assert_eq!(
        sign_in,
        Some((
            "http://127.0.0.1:3999".to_owned(),
            "station".to_owned(),
            "s3cret".to_owned()
        ))
    );
    assert_eq!(station_status(&mut h), Some(Status::SigningIn));
    h.sign_in("admin");
    assert_eq!(station_status(&mut h), Some(Status::Live));
    // A session that lasted ends: it signs in again at once, without the card.
    lasted(&mut h);
    h.event(Event::Link(Link::Failed("Not authorised".into())));
    assert_eq!(health_checks(&mut h), [2]);
    assert_eq!(station_status(&mut h), Some(Status::Connecting));
    // Once: refused again, it waits for the operator.
    h.event(Event::PublicReply {
        key: CallKey::new("station.health").with(2),
        reply: Reply::ok(()),
    });
    h.commands();
    h.event(Event::SignInFailed {
        message: "Invalid credentials".into(),
        refused: true,
        two_step: false,
    });
    assert!(matches!(station_status(&mut h), Some(Status::Refused(_))));
    h.cx.executor().advance_clock(Duration::from_secs(60));
    h.cx.run_until_parked();
    assert!(health_checks(&mut h).is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[gpui::test]
fn an_unreachable_station_waits_and_asks_again(cx: &mut TestAppContext) {
    let dir = station_dir("unreachable", true);
    let mut h = at_station(cx, &dir);
    h.event(Event::PublicReply {
        key: CallKey::new("station.health").with(1),
        reply: Reply::failed("connection refused"),
    });
    h.draw();
    assert!(matches!(
        station_status(&mut h),
        Some(Status::Unreachable(reason)) if reason.contains("connection refused")
    ));
    assert!(h.cx.debug_bounds("station-reason").is_some());
    assert!(h.cx.debug_bounds("sign-in-card").is_none());
    assert!(health_checks(&mut h).is_empty(), "not before the back-off");
    h.cx.executor().advance_clock(Duration::from_secs(1));
    h.cx.run_until_parked();
    assert_eq!(health_checks(&mut h), [2], "after a second");
    // A sign-in that did not reach the server is tried again too, never
    // shown on the card.
    h.event(Event::PublicReply {
        key: CallKey::new("station.health").with(2),
        reply: Reply::ok(()),
    });
    h.commands();
    h.event(Event::SignInFailed {
        message: "error sending request".into(),
        refused: false,
        two_step: false,
    });
    h.draw();
    h.update(|console, _, _| {
        assert_eq!(console.phase, Phase::SignIn);
        assert_eq!(console.error, None);
        assert!(!console.busy);
        assert!(console.station.local.as_ref().is_some_and(|l| l.idle()));
    });
    assert!(h.cx.debug_bounds("sign-in-card").is_none());
    h.cx.executor().advance_clock(Duration::from_secs(2));
    h.cx.run_until_parked();
    assert_eq!(health_checks(&mut h), [3], "after the back-off");
    // A refused one is not: it counts towards locking the account. The
    // station screen says why and waits for Retry.
    h.event(Event::PublicReply {
        key: CallKey::new("station.health").with(3),
        reply: Reply::ok(()),
    });
    h.commands();
    h.event(Event::SignInFailed {
        message: "Invalid credentials".into(),
        refused: true,
        two_step: false,
    });
    h.draw();
    assert!(matches!(
        station_status(&mut h),
        Some(Status::Refused(reason)) if reason.contains("Invalid credentials")
    ));
    assert!(h.update(|console, _, _| !console.busy && console.error.is_none()));
    h.cx.executor().advance_clock(Duration::from_secs(60));
    h.cx.run_until_parked();
    assert!(health_checks(&mut h).is_empty(), "no retry by itself");
    // Retry asks once, at once.
    h.update(|console, _, cx| super::station::retry(console, cx));
    assert_eq!(health_checks(&mut h), [4]);
    assert_eq!(station_status(&mut h), Some(Status::Connecting));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[gpui::test]
fn signing_out_of_the_station_offers_it_again(cx: &mut TestAppContext) {
    let dir = station_dir("sign-out", true);
    let mut h = at_station(cx, &dir);
    h.sign_in("admin");
    h.update(|console, window, cx| console.sign_out(window, cx));
    h.draw();
    assert!(h.update(|console, _, _| console.station.local.is_none()));
    assert!(h.cx.debug_bounds("sign-in-card").is_some());
    assert!(h.cx.debug_bounds("station-return").is_some());
    assert!(h.cx.debug_bounds("station-setup").is_none());
    h.update(|console, _, cx| super::station::open(console, cx));
    assert_eq!(health_checks(&mut h), [1]);
    // (Drawn bounds outlive their element, so the card's cannot tell.)
    assert_eq!(station_status(&mut h), Some(Status::Connecting));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[gpui::test]
fn the_card_offers_a_station_only_where_there_is_one_or_a_server(cx: &mut TestAppContext) {
    // No station dir: nothing.
    let mut h = Harness::new(cx);
    h.draw();
    assert!(h.cx.debug_bounds("station-return").is_none());
    assert!(h.cx.debug_bounds("station-setup").is_none());
    // A station with a credential, launched with `--sign-in` or a saved
    // server: the card, with the way back to the station.
    let dir = station_dir("card", true);
    let mut h = Harness::with(cx, |launch| launch.station_dir = Some(dir.clone()));
    h.draw();
    assert!(h.cx.debug_bounds("sign-in-card").is_some());
    assert!(h.cx.debug_bounds("station-return").is_some());
    std::fs::remove_dir_all(&dir).unwrap();
    // No station yet, but the server beside the console: set one up.
    let dir = station_dir("setup", false);
    let mut h = Harness::with(cx, |launch| {
        launch.station_dir = Some(dir.clone());
        launch.bundled_server = Some(dir.join("voltrus"));
    });
    h.draw();
    assert!(h.cx.debug_bounds("station-setup").is_some());
    assert!(h.cx.debug_bounds("station-return").is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A stand-in for the bundled server in `dir`: `station init` writes
/// `station.toml`, `service status` exits with the code in `dir/code`,
/// `service install` fails as Windows does unelevated when `dir/deny`
/// exists, and every service step it runs is noted in `dir/ran`.
#[cfg(unix)]
fn fake_server(dir: &Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let server = dir.join("voltrus");
    std::fs::write(
        &server,
        r#"#!/bin/sh
case "$1 $2" in
"station init")
  printf 'url = "http://127.0.0.1:3999"\nusername = "station"\npassword = "s3cret"\n' > "$4/station.toml"
  exit 0;;
"service status")
  exit $(cat "$4/code");;
"service install")
  if [ -e "$4/deny" ]; then echo "OpenSCManager: Access is denied. (os error 5)" >&2; exit 1; fi;;
esac
echo "$2" >> "$4/ran"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
    server
}

#[cfg(unix)]
#[gpui::test]
fn a_failed_setup_keeps_its_error_and_its_button(cx: &mut TestAppContext) {
    let dir = station_dir("setup-denied", false);
    let server = fake_server(&dir);
    std::fs::write(dir.join("deny"), "").unwrap();
    let mut h = Harness::with(cx, |launch| {
        launch.station_dir = Some(dir.clone());
        launch.bundled_server = Some(server.clone());
    });
    h.update(|console, _, cx| super::station::set_up(console, cx));
    h.draw();
    h.update(|console, _, _| {
        // `station init` made the credential, but the service is missing:
        // the card keeps the error and the button, not "Use this station".
        assert!(console.station.available);
        assert!(console.station.local.is_none());
        assert!(matches!(
            &console.station.setup,
            Some(super::station::Setup::Failed(error))
                if error.starts_with("voltrus service install failed")
                    && error.contains("Access is denied")
        ));
        assert!(console.station.offers_setup() && !console.station.offers_return());
    });
    assert!(h.cx.debug_bounds("station-setup-error").is_some());
    assert!(h.cx.debug_bounds("station-return").is_none());
    // Run again, elevated this time: it finishes and opens the station.
    std::fs::remove_file(dir.join("deny")).unwrap();
    h.update(|console, _, cx| super::station::set_up(console, cx));
    assert_eq!(
        std::fs::read_to_string(dir.join("ran")).unwrap(),
        "install\nstart\n"
    );
    h.update(|console, _, _| {
        assert_eq!(console.station.setup, None);
        assert!(console.station.local.is_some());
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[gpui::test]
fn a_station_that_does_not_answer_offers_to_finish_or_start_its_service(cx: &mut TestAppContext) {
    use voltrus_scada_native::station::{Service, Step};
    let dir = station_dir("service", true);
    let server = fake_server(&dir);
    let mut h = Harness::with(cx, |launch| {
        launch.station_dir = Some(dir.clone());
        launch.bundled_server = Some(server.clone());
        launch.local_station = true;
    });
    let service = |h: &mut Harness| {
        h.update(|console, _, _| {
            console
                .station
                .local
                .as_ref()
                .and_then(|local| local.service.clone())
        })
    };
    let unreachable = |h: &mut Harness, seq: i64| {
        h.event(Event::PublicReply {
            key: CallKey::new("station.health").with(seq),
            reply: Reply::failed("Connection refused"),
        });
        h.draw();
    };
    // Not installed (a setup that stopped after `station init`): finish it.
    std::fs::write(dir.join("code"), "4").unwrap();
    unreachable(&mut h, 1);
    assert_eq!(service(&mut h), Some(Ok(Service::NotInstalled)));
    assert!(
        h.cx.debug_bounds("station-fix: Finish setting up this station")
            .is_some()
    );
    h.update(|console, _, cx| super::station::repair(console, Step::FINISH, cx));
    assert_eq!(
        std::fs::read_to_string(dir.join("ran")).unwrap(),
        "install\nstart\n"
    );
    assert_eq!(service(&mut h), None);
    assert_eq!(health_checks(&mut h), [2], "asks again at once");
    // Stopped: start it.
    std::fs::write(dir.join("code"), "3").unwrap();
    unreachable(&mut h, 2);
    assert_eq!(service(&mut h), Some(Ok(Service::Stopped)));
    assert!(
        h.cx.debug_bounds("station-fix: Start the station server")
            .is_some()
    );
    // Running: nothing to fix, it keeps asking.
    h.update(|console, _, cx| super::station::retry(console, cx));
    assert_eq!(health_checks(&mut h), [3]);
    std::fs::write(dir.join("code"), "0").unwrap();
    unreachable(&mut h, 3);
    assert_eq!(service(&mut h), Some(Ok(Service::Running)));
    assert!(h.update(|console, _, _| console.station.local.as_ref().is_some_and(|l| l.idle())));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Shortly after the computer started the service may still be on its way
/// up: the station screen says so instead of showing an error, and shows
/// the error once the service has stopped or takes too long.
#[cfg(unix)]
#[gpui::test]
fn a_station_whose_service_is_starting_says_so_without_an_error(cx: &mut TestAppContext) {
    use super::station::Silence;
    let dir = station_dir("starting", true);
    let server = fake_server(&dir);
    let mut h = Harness::with(cx, |launch| {
        launch.station_dir = Some(dir.clone());
        launch.bundled_server = Some(server.clone());
        launch.local_station = true;
    });
    // What the station makes of health check `seq` failing with the service
    // at exit code `code`.
    let silence = |h: &mut Harness, seq: i64, code: &str| {
        std::fs::write(dir.join("code"), code).unwrap();
        h.event(Event::PublicReply {
            key: CallKey::new("station.health").with(seq),
            reply: Reply::failed("connection refused (os error 10061)"),
        });
        h.draw();
        h.update(|console, _, _| console.station.local.as_ref().map(|local| local.silence()))
    };
    assert_eq!(silence(&mut h, 1, "5"), Some(Silence::Starting));
    assert!(h.cx.debug_bounds("station-starting").is_some());
    assert!(h.cx.debug_bounds("station-reason").is_none(), "no error");
    assert!(
        h.cx.debug_bounds("station-fix: Start the station server")
            .is_none()
    );
    // It keeps asking by itself.
    health_checks(&mut h);
    h.cx.executor().advance_clock(Duration::from_secs(1));
    h.cx.run_until_parked();
    assert_eq!(health_checks(&mut h), [2]);
    // Starting for longer than any start takes: a failure after all.
    h.update(|console, _, _| {
        let local = console.station.local.as_mut().expect("in the mode");
        local.starting_since = Instant::now().checked_sub(Duration::from_secs(301));
        assert!(local.starting_since.is_some());
    });
    assert_eq!(silence(&mut h, 2, "5"), Some(Silence::Failure), "stuck");
    assert!(h.cx.debug_bounds("station-reason").is_some());
    // It failed to start.
    h.update(|console, _, cx| super::station::retry(console, cx));
    assert_eq!(silence(&mut h, 3, "3"), Some(Silence::Failure), "stopped");
    // Started again, it answers and the console signs in.
    h.update(|console, _, cx| super::station::retry(console, cx));
    assert_eq!(silence(&mut h, 4, "5"), Some(Silence::Starting), "again");
    h.update(|console, _, cx| super::station::retry(console, cx));
    station_up(&mut h, 5);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The server's roles in the console's levels: viewers read, operators
/// operate, demo and integration also configure, admins do everything.
#[gpui::test]
fn roles_map_to_operate_configure_and_admin(cx: &mut TestAppContext) {
    use pages::Role;
    for (role, level, operate, configure, admin) in [
        ("viewer", Role::Any, false, false, false),
        ("user", Role::Any, false, false, false),
        ("operator", Role::Operate, true, false, false),
        ("Operator", Role::Operate, true, false, false),
        ("demo", Role::Configure, true, true, false),
        ("integration", Role::Configure, true, true, false),
        ("admin", Role::Admin, true, true, true),
    ] {
        let mut h = Harness::new(cx);
        h.sign_in(role);
        let got = h.update(|console, _, _| {
            (
                console.role(),
                console.may_operate(),
                console.may_configure(),
                console.is_admin(),
            )
        });
        assert_eq!(got, (Some(level), operate, configure, admin), "{role}");
    }
}

#[gpui::test]
fn trended_and_mimic_trend_tags_get_their_history_fetched(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.sign_in("operator");
    h.event(Event::Tags(
        (1..=6)
            .map(|id| Harness::tag(id, &format!("t{id}")))
            .collect(),
    ));
    let sent = h.commands();
    let history: Vec<(String, Vec<String>)> = sent
        .into_iter()
        .filter_map(|command| match command {
            Command::History { range, keys } => Some((range, keys)),
            _ => None,
        })
        .collect();
    assert_eq!(
        history.first(),
        Some(&("30m".to_owned(), Vec::new())),
        "every tag's short past first"
    );
    // The first four tags start on the Trends chart: only theirs follow.
    assert_eq!(
        history.get(1).map(|(_, keys)| keys.clone()),
        Some(vec!["t1".into(), "t2".into(), "t3".into(), "t4".into()])
    );

    // A mimic trend widget's tag not on the chart: an hour of it.
    h.update(|console, _, _| console.set_mimic_trend([6, 2].into_iter().collect()));
    let sent = h.commands();
    assert!(
        matches!(
            sent.as_slice(),
            [Command::History { range, keys }] if range == "1h" && keys == &["t6".to_owned()]
        ),
        "{sent:?}"
    );
    // The same set again asks nothing.
    h.update(|console, _, _| console.set_mimic_trend([6, 2].into_iter().collect()));
    assert!(h.commands().is_empty());
}

/// A new Studio project in a scratch folder, removed when dropped.
struct ScratchProject(std::path::PathBuf);

impl ScratchProject {
    fn new(name: &str) -> (Self, voltrus_scada_native::studio::Project) {
        let root = std::env::temp_dir().join(format!(
            "voltrus-native-console-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let project = voltrus_scada_native::studio::Project::create(&root).expect("a project");
        (Self(root), project)
    }
}

impl Drop for ScratchProject {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Where the sign-in screen's parts are, in a window `height` tall.
fn assert_sign_in_fits(h: &mut Harness, height: f32) {
    let brand = h.cx.debug_bounds("sign-in-brand").expect("the brand");
    let card = h.cx.debug_bounds("sign-in-card").expect("the sign-in card");
    let fields =
        h.cx.debug_bounds("sign-in-lock")
            .expect("the card's last line");
    // Below the title bar (the traffic lights, the double-click strip).
    assert!(
        brand.top() >= vt_ui::theme::TITLE_BAR_HEIGHT - px(0.5),
        "{height}: the brand {brand:?} is under the title bar"
    );
    // As tall as its content, not stretched past it.
    assert!(
        card.bottom() <= fields.bottom() + px(80.0),
        "{height}: the card {card:?} runs on past its content {fields:?}"
    );
}

#[gpui::test]
fn an_account_with_two_step_sign_in_is_asked_for_its_code(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let fill = |h: &mut Harness| {
        h.update(|console, window, cx| {
            let inputs = &console.inputs;
            for (field, text) in [
                (&inputs.url, crate::console::testing::SERVER),
                (&inputs.username, "ana"),
                (&inputs.password, "secret"),
            ] {
                field.update(cx, |field, cx| field.set_text(text, cx));
            }
            console.sign_in(window, cx);
        });
        h.commands().into_iter().find_map(|command| match command {
            Command::SignIn { code, .. } => Some(code),
            _ => None,
        })
    };
    let refuse = |h: &mut Harness| {
        h.event(Event::SignInFailed {
            message: "The code is not right".into(),
            refused: true,
            two_step: true,
        });
        h.draw();
    };
    h.draw();
    assert!(h.cx.debug_bounds("sign-in-code").is_none());
    assert_eq!(fill(&mut h), Some(None));
    // The first ask shows the field and no error.
    refuse(&mut h);
    assert!(h.cx.debug_bounds("sign-in-code").is_some());
    assert!(h.update(|console, _, _| console.error.is_none() && !console.busy));
    // Without a code nothing is sent; with one it goes along.
    h.update(|console, window, cx| console.sign_in(window, cx));
    assert!(h.commands().is_empty());
    h.update(|console, window, cx| {
        console
            .inputs
            .code
            .update(cx, |field, cx| field.set_text(" 123456 ", cx));
        console.sign_in(window, cx);
    });
    assert!(h.commands().iter().any(
        |command| matches!(command, Command::SignIn { code: Some(code), .. } if code == "123456")
    ));
    // A wrong one says so and empties the field.
    refuse(&mut h);
    h.update(|console, _, cx| {
        assert_eq!(console.error.as_deref(), Some("The code is not right"));
        assert_eq!(console.inputs.code.read(cx).value(), "");
    });
    // Signed in: the next sign-in starts without it.
    h.sign_in("admin");
    assert!(!h.update(|console, _, _| console.needs_code));
}

#[gpui::test]
fn the_sign_in_screen_opens_at_its_top_after_a_disconnect(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    // Room for it all: centred, under the title bar.
    h.cx.simulate_resize(size(px(1000.0), px(900.0)));
    h.draw();
    assert_sign_in_fits(&mut h, 900.0);
    // Less room: from the top, scrolling, never past the window's top.
    h.cx.simulate_resize(size(px(1000.0), px(480.0)));
    h.draw();
    assert_sign_in_fits(&mut h, 480.0);
    let max = h.update(|console, _, _| console.entry_scroll.max_offset());
    assert!(max.height > px(0.0), "the screen scrolls in a short window");
    h.update(|console, _, _| {
        console
            .entry_scroll
            .set_offset(gpui::point(px(0.0), -max.height));
    });
    h.draw();
    assert!(h.update(|console, _, _| console.entry_scroll.offset().y) < px(0.0));

    // The top strip takes the title bar's double click (zoom, or on macOS
    // what System Settings says).
    let strip =
        h.cx.debug_bounds("title-bar-drag")
            .expect("the title bar strip");
    assert!(
        strip.top() <= px(0.5) && strip.size.height >= vt_ui::theme::TITLE_BAR_HEIGHT - px(0.5)
    );

    // Signed in, then disconnected: the screen is back at its top.
    h.sign_in("admin");
    h.draw();
    h.draw();
    let gap =
        h.cx.debug_bounds("title-bar-drag")
            .expect("the navbar's empty middle");
    assert!(
        gap.size.width > px(0.0) && gap.bottom() <= vt_ui::theme::TITLE_BAR_HEIGHT + px(0.5),
        "{gap:?}"
    );
    h.update(|console, window, cx| console.sign_out(window, cx));
    h.draw();
    assert_eq!(
        h.update(|console, _, _| console.entry_scroll.offset().y),
        px(0.0),
        "the sign-in screen opens scrolled to the top"
    );
    assert_sign_in_fits(&mut h, 480.0);

    // A link that fails ends the session too (the station screen's way).
    h.update(|console, _, _| {
        console
            .entry_scroll
            .set_offset(gpui::point(px(0.0), px(-40.0)));
    });
    h.sign_in("admin");
    h.draw();
    h.event(Event::Link(Link::Failed("Not authorised: revoked".into())));
    h.update(|console, window, cx| console.sign_out(window, cx));
    h.draw();
    assert_eq!(
        h.update(|console, _, _| console.entry_scroll.offset().y),
        px(0.0)
    );
}

/// The page on show fills the page area (between the navbar and the status
/// bar) and draws its header, where it has one.
fn assert_page_shows(h: &mut Harness, page: pages::Page, window: gpui::Size<Pixels>) {
    let id = pages::spec(page).id;
    let area = h.cx.debug_bounds("page").expect("the page");
    let top = vt_ui::theme::TITLE_BAR_HEIGHT;
    let bottom = window.height - vt_ui::theme::STATUS_BAR_HEIGHT;
    assert!(
        (area.top() - top).abs() < px(8.0)
            && (area.bottom() - bottom).abs() < px(8.0)
            && area.size.width >= window.width - px(1.0),
        "{id}: the page {area:?} does not fill the page area {top:?}..{bottom:?}"
    );
    // Pages made of their own sections draw no common header.
    if !matches!(
        page,
        pages::Page::DataManager | pages::Page::Mimic | pages::Page::Dashboard
    ) {
        let header = h.cx.debug_bounds("page-header");
        assert!(
            header.is_some_and(|header| header.top() >= top - px(1.0)
                && header.bottom() <= bottom
                && header.size.height > px(0.0)),
            "{id}: no header on show: {header:?}"
        );
    }
}

#[gpui::test]
fn every_page_shows_its_content_with_a_studio_project_open(cx: &mut TestAppContext) {
    let (_scratch, project) = ScratchProject::new("pages");
    let window = size(px(1000.0), px(630.0));
    let mut h = Harness::new(cx);
    h.cx.simulate_resize(window);
    h.update(|console, _, _| super::studio::open_without_runtime(console, project));
    h.sign_in("admin");
    h.draw();
    assert_eq!(h.update(|console, _, _| console.page), pages::Page::Project);
    assert!(
        h.cx.debug_bounds("studio-deploy").is_some(),
        "the Project page draws its cards"
    );
    assert_page_shows(&mut h, pages::Page::Project, window);
    let open: Vec<pages::Page> = h.update(|console, _, _| {
        pages::PAGES
            .iter()
            .filter(|spec| pages::opens(spec, console.role()))
            .map(|spec| spec.page)
            .collect()
    });
    assert!(open.contains(&pages::Page::Project));
    for page in open {
        h.update(|console, window, cx| console.show(page, window, cx));
        h.draw();
        assert_page_shows(&mut h, page, window);
    }

    // Signed out and in again (as *Simulate devices* restarts the
    // runtime): the Project page shows again.
    h.update(|console, window, cx| console.sign_out(window, cx));
    h.draw();
    h.update(|console, _, _| console.pending_page = Some(pages::Page::Project));
    h.sign_in("admin");
    h.draw();
    assert_page_shows(&mut h, pages::Page::Project, window);
    assert!(h.cx.debug_bounds("studio-deploy").is_some());
}

#[test]
fn the_warm_up_never_draws_the_page_on_show() {
    use pages::Page;
    // The page on show waits in the queue (switched to while it waited).
    let mut queue = vec![Page::Alarms, Page::Tags];
    assert_eq!(
        super::warm::next(&mut queue, Page::Tags),
        Some(Page::Alarms)
    );
    assert_eq!(super::warm::next(&mut queue, Page::Tags), None);
    let mut queue = vec![Page::Alarms, Page::Tags];
    assert_eq!(
        super::warm::next(&mut queue, Page::Overview),
        Some(Page::Tags)
    );
    assert_eq!(
        super::warm::next(&mut queue, Page::Overview),
        Some(Page::Alarms)
    );
    assert_eq!(super::warm::next(&mut queue, Page::Overview), None);
}

// A shell script stands in for a hanging server.
#[cfg(unix)]
#[gpui::test]
fn closing_a_studio_project_that_hangs_can_be_forced_and_says_so(cx: &mut TestAppContext) {
    let (scratch, project) = ScratchProject::new("close");
    // A server whose `project export` never ends.
    let server = scratch.0.join("hangs.sh");
    std::fs::write(&server, "#!/bin/sh\nsleep 600\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut h = Harness::new(cx);
    h.update(|console, _, _| {
        console.studio.server = Some(server.clone());
        super::studio::open_without_runtime(console, project);
    });
    h.sign_in("admin");
    h.update(|console, window, cx| {
        super::studio::close(console, None, window, cx);
        let closing = console.studio.closing.as_ref().expect("closing");
        assert_eq!(closing.step, super::studio::CloseStep::Saving);
        assert!(
            console
                .studio
                .work
                .as_deref()
                .is_some_and(|work| work.starts_with("Saving ")),
            "{:?}",
            console.studio.work
        );
        assert_eq!(console.phase, Phase::SignIn);
        // *Force close*, before the save could finish by itself.
        super::studio::force_close(console, cx);
    });
    let since = Instant::now();
    h.cx.run_until_parked();
    assert!(
        since.elapsed() < Duration::from_secs(20),
        "{:?}",
        since.elapsed()
    );
    h.draw();
    h.update(|console, _, _| {
        assert!(console.studio.closing.is_none(), "the close is over");
        assert!(console.studio.work.is_none(), "{:?}", console.studio.work);
        assert!(console.studio.open.is_none());
        let error = console.studio.error.clone().unwrap_or_default();
        assert!(
            error.contains("files were not saved") && error.contains("was stopped"),
            "{error}"
        );
        assert!(console.studio.reopen.is_some(), "it can be opened again");
    });
    assert!(h.cx.debug_bounds("studio-reopen").is_some());
}
