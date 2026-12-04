//! Detection thresholds (`security_thresholds`, IEC 62443 CR 6.2): repeated
//! 401s, failed sign-ins and rate-limit hits per address (failed sign-ins
//! also per account) are counted over the window each threshold defines.
//! Crossing a threshold writes a `*_threshold` event to the security log and
//! raises an `event` alarm on the `security` source, which every signed-in
//! client shows like any other alarm and which acknowledging resolves. One
//! crossing alerts once: the key must drop below the threshold again, and
//! [`ALERT_COOLDOWN`] pass, before it alerts again.
//!
//! Authorisation failures (403) of signed-in users are written to the
//! security log at most once per user and route per [`FORBIDDEN_LOG_INTERVAL`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::models::{CreateSecurityEvent, SecurityThresholds};

/// The alarm source threshold alarms are raised on.
pub const SECURITY_ALARM_SOURCE: &str = "security";
/// The same key (address or account) alerts again at the earliest after this.
pub const ALERT_COOLDOWN: Duration = Duration::from_secs(15 * 60);
/// At most one alarm per kind in this time, however many keys cross (a
/// distributed attack); every crossing is still in the security log.
pub const ALARM_INTERVAL: Duration = Duration::from_secs(60);
/// A 403 for the same user and route is logged at most once in this time.
pub const FORBIDDEN_LOG_INTERVAL: Duration = Duration::from_secs(60);
/// The thresholds are read from the database again after this.
const THRESHOLDS_TTL: Duration = Duration::from_secs(10);
/// Keys tracked at most; past it, stale keys are dropped and new ones are not
/// tracked until there is room.
const MAX_TRACKED: usize = 20_000;

/// What a threshold counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Detection {
    /// Requests refused 401 by the authentication middleware, per address.
    Unauthorized,
    /// Failed sign-ins, per address and per existing account.
    FailedLogin,
    /// Requests refused 429 by a rate limit, per address.
    RateLimited,
}

impl Detection {
    /// The security log's `event_type` for a crossing.
    pub fn event_type(self) -> &'static str {
        match self {
            Detection::Unauthorized => "auth_401_threshold",
            Detection::FailedLogin => "failed_login_threshold",
            Detection::RateLimited => "rate_limit_threshold",
        }
    }

    fn limits(self, t: &SecurityThresholds) -> (u32, u64) {
        match self {
            Detection::Unauthorized => (t.suspicious_401_threshold, t.suspicious_401_window_secs),
            Detection::FailedLogin => (t.failed_login_threshold, t.failed_login_window_secs),
            Detection::RateLimited => (t.rate_limit_threshold, t.rate_limit_window_secs),
        }
    }

    fn what(self) -> &'static str {
        match self {
            Detection::Unauthorized => "unauthorised requests",
            Detection::FailedLogin => "failed sign-ins",
            Detection::RateLimited => "rate-limited requests",
        }
    }
}

/// Who a count is kept for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Subject {
    Address(String),
    Account(String),
}

/// A key that just crossed its threshold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crossing {
    pub kind: Detection,
    pub subject: Subject,
    pub count: usize,
    pub threshold: u32,
    pub window_secs: u64,
}

#[derive(Default)]
struct Counter {
    hits: Vec<Instant>,
    above: bool,
    alerted_at: Option<Instant>,
}

#[derive(Default)]
struct Forbidden {
    logged_at: Option<Instant>,
    suppressed: u32,
}

#[derive(Clone)]
pub struct IntrusionDetector {
    counters: Arc<Mutex<HashMap<(Detection, Subject), Counter>>>,
    forbidden: Arc<Mutex<HashMap<String, Forbidden>>>,
    last_alarm: Arc<Mutex<HashMap<Detection, Instant>>>,
    thresholds: Arc<Mutex<(SecurityThresholds, Option<Instant>)>>,
}

impl IntrusionDetector {
    pub fn new() -> Self {
        Self {
            counters: Arc::new(Mutex::new(HashMap::new())),
            forbidden: Arc::new(Mutex::new(HashMap::new())),
            last_alarm: Arc::new(Mutex::new(HashMap::new())),
            thresholds: Arc::new(Mutex::new((SecurityThresholds::default(), None))),
        }
    }

    /// Count one event for `subject` at `now`; `Some` when this one crossed
    /// the threshold and the key may alert.
    pub fn hit_at(
        &self,
        kind: Detection,
        subject: Subject,
        thresholds: &SecurityThresholds,
        now: Instant,
    ) -> Option<Crossing> {
        let (threshold, window_secs) = kind.limits(thresholds);
        let window = Duration::from_secs(window_secs.max(1));
        let mut map = self.counters.lock().unwrap();
        let key = (kind, subject);
        if !map.contains_key(&key) && map.len() >= MAX_TRACKED {
            map.retain(|(k, _), c| {
                let window = Duration::from_secs(k.limits(thresholds).1.max(1));
                c.hits
                    .last()
                    .is_some_and(|t| now.duration_since(*t) < window)
                    || c.alerted_at
                        .is_some_and(|t| now.duration_since(t) < ALERT_COOLDOWN)
            });
            if map.len() >= MAX_TRACKED {
                return None;
            }
        }
        let counter = map.entry(key.clone()).or_default();
        counter.hits.retain(|t| now.duration_since(*t) < window);
        counter.hits.push(now);
        let count = counter.hits.len();
        if count < threshold.max(1) as usize {
            counter.above = false;
            return None;
        }
        if counter.above {
            return None;
        }
        counter.above = true;
        if counter
            .alerted_at
            .is_some_and(|t| now.duration_since(t) < ALERT_COOLDOWN)
        {
            return None;
        }
        counter.alerted_at = Some(now);
        Some(Crossing {
            kind,
            subject: key.1,
            count,
            threshold,
            window_secs,
        })
    }

    /// The configured thresholds, read from the database at most every few
    /// seconds (rate-limited requests can come by the thousand).
    pub async fn thresholds(&self, storage: &crate::storage::Storage) -> SecurityThresholds {
        {
            let cached = self.thresholds.lock().unwrap();
            if cached.1.is_some_and(|at| at.elapsed() < THRESHOLDS_TTL) {
                return cached.0.clone();
            }
        }
        let loaded = match storage.get_security_thresholds().await {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!("Failed to load security thresholds from DB: {}", e);
                self.thresholds.lock().unwrap().0.clone()
            }
        };
        *self.thresholds.lock().unwrap() = (loaded.clone(), Some(Instant::now()));
        loaded
    }

    /// Read the thresholds again on the next event (after they were changed).
    pub fn reload_thresholds(&self) {
        self.thresholds.lock().unwrap().1 = None;
    }

    /// A request the authentication middleware refused with 401: written to
    /// the security log, and counted against `suspicious_401_threshold`.
    pub async fn record_401(&self, state: &crate::api::AppState, ip: &str) {
        let _ = state
            .storage
            .insert_security_event(&CreateSecurityEvent {
                event_type: "auth_401".into(),
                severity: "warning".into(),
                source_ip: Some(ip.to_string()),
                user_agent: None,
                username: None,
                details: Some("Unauthorized request".into()),
            })
            .await;
        self.observe(
            state,
            Detection::Unauthorized,
            &[Subject::Address(ip.into())],
        )
        .await;
    }

    /// A failed sign-in (wrong password, unknown user, or an attempt on a
    /// locked account), counted against `failed_login_threshold` for the
    /// address and, when the account exists, for the account.
    pub async fn record_failed_login(
        &self,
        state: &crate::api::AppState,
        ip: &str,
        account: Option<&str>,
    ) {
        let mut subjects = vec![Subject::Address(ip.into())];
        if let Some(account) = account {
            subjects.push(Subject::Account(account.into()));
        }
        self.observe(state, Detection::FailedLogin, &subjects).await;
    }

    /// A request a rate limit refused (429), counted against
    /// `rate_limit_threshold`. Nothing is written unless the threshold is crossed.
    pub async fn record_rate_limited(&self, state: &crate::api::AppState, ip: &str) {
        self.observe(
            state,
            Detection::RateLimited,
            &[Subject::Address(ip.into())],
        )
        .await;
    }

    async fn observe(&self, state: &crate::api::AppState, kind: Detection, subjects: &[Subject]) {
        let thresholds = self.thresholds(&state.storage).await;
        let now = Instant::now();
        for subject in subjects {
            if let Some(crossing) = self.hit_at(kind, subject.clone(), &thresholds, now) {
                self.alert(state, &crossing).await;
            }
        }
    }

    /// Record a crossing in the security log and raise the operator alarm.
    async fn alert(&self, state: &crate::api::AppState, c: &Crossing) {
        let (source_ip, username, whom) = match &c.subject {
            Subject::Address(ip) => (Some(ip.clone()), None, format!("from {ip}")),
            // The alarm is seen by every user: it does not name the account.
            Subject::Account(user) => (None, Some(user.clone()), "for one account".to_string()),
        };
        let text = format!(
            "{} {} {whom} in {} s (threshold {})",
            c.count,
            c.kind.what(),
            c.window_secs,
            c.threshold
        );
        tracing::warn!("SECURITY ALERT: {text}");
        let alarm = {
            let mut last = self.last_alarm.lock().unwrap();
            let due = last
                .get(&c.kind)
                .is_none_or(|t| t.elapsed() >= ALARM_INTERVAL);
            if due {
                last.insert(c.kind, Instant::now());
            }
            due
        };
        let _ = state
            .storage
            .insert_security_event(&CreateSecurityEvent {
                event_type: c.kind.event_type().into(),
                severity: "critical".into(),
                source_ip,
                user_agent: None,
                username,
                details: Some(if alarm {
                    format!("{text}; alarm raised")
                } else {
                    text.clone()
                }),
            })
            .await;
        if alarm {
            raise_security_alarm(state, &format!("Security: {text}"), c.count, c.threshold).await;
        }
    }

    /// A signed-in user refused 403 on `route`: written to the security log,
    /// once per user and route per [`FORBIDDEN_LOG_INTERVAL`] (the entry
    /// counts the refusals left out since the last one).
    pub async fn record_403(
        &self,
        storage: &crate::storage::Storage,
        username: &str,
        role: &str,
        route: &str,
        ip: &str,
    ) {
        let Some(suppressed) = self.forbidden_due(&format!("{username}\n{route}"), Instant::now())
        else {
            return;
        };
        let mut details = format!("Access denied: {route} (role {role})");
        if suppressed > 0 {
            details.push_str(&format!("; {suppressed} more since the last entry"));
        }
        let _ = storage
            .insert_security_event(&CreateSecurityEvent {
                event_type: "access_denied".into(),
                severity: "warning".into(),
                source_ip: Some(ip.to_string()),
                user_agent: None,
                username: Some(username.to_string()),
                details: Some(details),
            })
            .await;
    }

    /// `Some(refusals left out since the last entry)` when `key` is due an
    /// entry at `now`.
    fn forbidden_due(&self, key: &str, now: Instant) -> Option<u32> {
        let mut map = self.forbidden.lock().unwrap();
        if !map.contains_key(key) && map.len() >= MAX_TRACKED {
            map.retain(|_, f| {
                f.logged_at
                    .is_some_and(|t| now.duration_since(t) < FORBIDDEN_LOG_INTERVAL)
            });
            if map.len() >= MAX_TRACKED {
                return None;
            }
        }
        let entry = map.entry(key.to_string()).or_default();
        match entry.logged_at {
            Some(t) if now.duration_since(t) < FORBIDDEN_LOG_INTERVAL => {
                entry.suppressed += 1;
                None
            }
            _ => {
                entry.logged_at = Some(now);
                Some(std::mem::take(&mut entry.suppressed))
            }
        }
    }
}

/// An `event` alarm on [`SECURITY_ALARM_SOURCE`]: pushed to every client and
/// phone, and sent through the notification rules set for that source.
async fn raise_security_alarm(
    state: &crate::api::AppState,
    message: &str,
    count: usize,
    threshold: u32,
) {
    let severity = "warning";
    let (value, threshold) = (count as f64, f64::from(threshold));
    let id = match state
        .storage
        .create_alarm_with_type(
            SECURITY_ALARM_SOURCE,
            severity,
            value,
            threshold,
            message,
            0.0,
            "event",
        )
        .await
    {
        Ok(id) => id,
        Err(e) => {
            tracing::error!("Failed to raise the security alarm: {e:#}");
            return;
        }
    };
    let now = crate::timeutil::now_secs();
    state
        .ws_manager
        .broadcast_alarm(crate::ws_types::ServerMessage::Alarm {
            alarm_id: id,
            tag_id: SECURITY_ALARM_SOURCE.to_string(),
            severity: severity.to_string(),
            message: message.to_string(),
            value,
            ts: now,
        });
    let alarm = crate::models::Alarm {
        id,
        source_key: SECURITY_ALARM_SOURCE.to_string(),
        source_name: "Security".to_string(),
        severity: severity.to_string(),
        priority: severity.to_string(),
        value,
        threshold,
        message: message.to_string(),
        triggered_at: now,
        resolved_at: None,
        acknowledged_at: None,
        acknowledged_by: None,
        cooldown_until: None,
        shelved_until: None,
        shelved_by: None,
        shelved_reason: None,
        deadband: 0.0,
        state: "active".to_string(),
        alarm_type: "event".to_string(),
    };
    let storage = state.storage.clone();
    let notifier = state
        .smtp_config
        .read()
        .await
        .as_ref()
        .and_then(|cfg| crate::notification::email::EmailNotifier::new(cfg).ok());
    tokio::spawn(async move {
        crate::notification::dispatch_alarm_notifications(storage, &alarm, notifier).await;
    });
}

impl Default for IntrusionDetector {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(n: u32, window: u64) -> SecurityThresholds {
        SecurityThresholds {
            failed_login_threshold: n,
            failed_login_window_secs: window,
            ..SecurityThresholds::default()
        }
    }

    fn addr() -> Subject {
        Subject::Address("10.0.0.9".into())
    }

    #[test]
    fn a_crossing_alerts_once_until_the_count_drops_and_the_cooldown_passes() {
        let d = IntrusionDetector::new();
        let t = limits(3, 60);
        let t0 = Instant::now();
        let hit = |s: u64| {
            d.hit_at(
                Detection::FailedLogin,
                addr(),
                &t,
                t0 + Duration::from_secs(s),
            )
        };
        assert!(hit(0).is_none());
        assert!(hit(1).is_none());
        let c = hit(2).expect("the third crosses");
        assert_eq!((c.count, c.threshold, c.window_secs), (3, 3, 60));
        assert!(hit(3).is_none(), "still above: no second alert");
        assert!(hit(4).is_none());
        // The window empties, then a new run crosses again, but inside the cooldown.
        for s in 200..203 {
            assert!(hit(s).is_none(), "cooldown");
        }
        // After the cooldown a new crossing alerts.
        let late = 2 + ALERT_COOLDOWN.as_secs() + 100;
        assert!(hit(late).is_none());
        assert!(hit(late + 1).is_none());
        assert!(hit(late + 2).is_some());
    }

    #[test]
    fn addresses_and_accounts_count_apart() {
        let d = IntrusionDetector::new();
        let t = limits(2, 60);
        let now = Instant::now();
        let user = Subject::Account("op".into());
        assert!(d.hit_at(Detection::FailedLogin, addr(), &t, now).is_none());
        assert!(
            d.hit_at(Detection::FailedLogin, user.clone(), &t, now)
                .is_none()
        );
        assert!(d.hit_at(Detection::RateLimited, addr(), &t, now).is_none());
        let c = d.hit_at(Detection::FailedLogin, user, &t, now).unwrap();
        assert_eq!(c.subject, Subject::Account("op".into()));
    }

    #[test]
    fn a_forbidden_route_is_logged_once_a_minute_with_the_rest_counted() {
        let d = IntrusionDetector::new();
        let t0 = Instant::now();
        assert_eq!(d.forbidden_due("u\nGET /x", t0), Some(0));
        assert_eq!(
            d.forbidden_due("u\nGET /x", t0 + Duration::from_secs(1)),
            None
        );
        assert_eq!(
            d.forbidden_due("u\nGET /x", t0 + Duration::from_secs(2)),
            None
        );
        assert_eq!(d.forbidden_due("u\nGET /y", t0), Some(0), "another route");
        assert_eq!(
            d.forbidden_due("u\nGET /x", t0 + FORBIDDEN_LOG_INTERVAL),
            Some(2)
        );
    }
}
