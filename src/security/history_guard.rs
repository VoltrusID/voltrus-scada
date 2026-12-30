//! Limits on history queries (`history:` in the config file): how many points
//! one answer may hold, how many queries run at once, and the stricter limits
//! of a role (docs/historian.md, "Query limits").
//!
//! A history query reads every sample of its window and holds its answer in
//! memory until it is sent, so many tags over a long window at full detail,
//! or several such queries at once, can take hundreds of megabytes. The point
//! budget bounds one answer; the slots bound how many are built at once.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::models::{HistoryLimitsConfig, MIN_POINTS_PER_TAG};

/// How long a query waits for a server-wide slot before it is refused.
const SLOT_WAIT: Duration = Duration::from_secs(30);
/// How long a query waits for a slot of its role before it is refused.
const ROLE_SLOT_WAIT: Duration = Duration::from_secs(5);

/// The limits that apply to one query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryLimits {
    /// Most points in the answer, all tags together.
    pub max_points: usize,
    pub max_tags: Option<usize>,
    pub max_window_secs: Option<i64>,
}

impl HistoryLimits {
    /// Most points each of `tags` series may have: an equal share of the
    /// budget, at least [`MIN_POINTS_PER_TAG`].
    pub fn points_per_tag(&self, tags: usize) -> usize {
        (self.max_points / tags.max(1)).max(MIN_POINTS_PER_TAG)
    }

    /// The same limits with a budget no larger than `max_points`.
    pub fn with_budget(self, max_points: usize) -> Self {
        Self {
            max_points: self.max_points.min(max_points),
            ..self
        }
    }

    /// Refuse a query of `tags` tags over `window_secs` seconds that is over
    /// a limit, with a message for the user.
    pub fn check(&self, role: &str, tags: usize, window_secs: i64) -> Result<(), String> {
        if let Some(max) = self.max_tags
            && tags > max
        {
            return Err(format!(
                "History is limited to {max} tags at a time for the {role} role, and this view has \
                 {tags}. Pick a screen or fewer tags."
            ));
        }
        if let Some(max) = self.max_window_secs
            && window_secs > max
        {
            let hours = max / 3600;
            return Err(format!(
                "History is limited to {hours} h at a time for the {role} role. Pick a range of \
                 {hours} h or less."
            ));
        }
        Ok(())
    }
}

/// Held while a history query runs: its server-wide slot and its role's.
pub struct HistoryPermit {
    _all: OwnedSemaphorePermit,
    _role: Option<OwnedSemaphorePermit>,
}

/// Why a query was not given a slot: a message for the user and its status.
#[derive(Debug, PartialEq, Eq)]
pub enum Busy {
    /// The role's slots stayed taken (429).
    Role(String),
    /// The server's slots stayed taken (503).
    Server(String),
}

pub struct HistoryGuard {
    config: HistoryLimitsConfig,
    all: Arc<Semaphore>,
    roles: HashMap<String, Arc<Semaphore>>,
}

impl Default for HistoryGuard {
    fn default() -> Self {
        Self::new(HistoryLimitsConfig::default())
    }
}

impl HistoryGuard {
    pub fn new(config: HistoryLimitsConfig) -> Self {
        let all = Arc::new(Semaphore::new(config.max_concurrent.max(1)));
        let roles = config
            .roles
            .iter()
            .filter_map(|(role, limits)| {
                let n = limits.max_concurrent?;
                Some((role.clone(), Arc::new(Semaphore::new(n.max(1)))))
            })
            .collect();
        Self { config, all, roles }
    }

    /// The limits for a user with `role`.
    pub fn limits(&self, role: &str) -> HistoryLimits {
        let base = HistoryLimits {
            max_points: self.config.max_points.max(MIN_POINTS_PER_TAG),
            max_tags: None,
            max_window_secs: None,
        };
        let Some(r) = self.config.roles.get(role) else {
            return base;
        };
        HistoryLimits {
            max_points: r.max_points.map_or(base.max_points, |p| {
                p.clamp(MIN_POINTS_PER_TAG, base.max_points)
            }),
            max_tags: r.max_tags,
            max_window_secs: r.max_window_hours.map(|h| i64::from(h) * 3600),
        }
    }

    /// A slot to run one query of a user with `role`: first one of the role
    /// (when it has `max_concurrent`), then a server-wide one.
    pub async fn admit(&self, role: &str) -> Result<HistoryPermit, Busy> {
        let role_permit = match self.roles.get(role) {
            Some(sem) => Some(
                tokio::time::timeout(ROLE_SLOT_WAIT, sem.clone().acquire_owned())
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .ok_or_else(|| {
                        Busy::Role(format!(
                            "Too many history requests from {role} users are running right now. \
                             Try again in a few seconds."
                        ))
                    })?,
            ),
            None => None,
        };
        let all = tokio::time::timeout(SLOT_WAIT, self.all.clone().acquire_owned())
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| {
                Busy::Server(
                    "The server is busy with other history requests. Try again shortly."
                        .to_string(),
                )
            })?;
        Ok(HistoryPermit {
            _all: all,
            _role: role_permit,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::RoleHistoryLimits;

    fn guard() -> HistoryGuard {
        let mut config = HistoryLimitsConfig {
            max_points: 100_000,
            max_concurrent: 2,
            roles: Default::default(),
        };
        config.roles.insert(
            "viewer".into(),
            RoleHistoryLimits {
                max_tags: Some(50),
                max_window_hours: Some(24),
                max_points: Some(20_000),
                max_concurrent: Some(1),
            },
        );
        HistoryGuard::new(config)
    }

    #[test]
    fn limits_by_role() {
        let g = guard();
        let admin = g.limits("admin");
        assert_eq!(admin.max_points, 100_000);
        assert_eq!((admin.max_tags, admin.max_window_secs), (None, None));
        let viewer = g.limits("viewer");
        assert_eq!(viewer.max_points, 20_000);
        assert_eq!(viewer.points_per_tag(40), 500);
        // Many tags still get a few points each.
        assert_eq!(viewer.points_per_tag(100_000), MIN_POINTS_PER_TAG);
        assert!(viewer.check("viewer", 50, 86_400).is_ok());
        let tags = viewer.check("viewer", 51, 3_600).unwrap_err();
        assert!(
            tags.contains("50 tags") && tags.contains("has 51"),
            "{tags}"
        );
        let window = viewer.check("viewer", 1, 86_401).unwrap_err();
        assert!(window.contains("24 h"), "{window}");
        assert!(admin.check("admin", 10_000, 365 * 86_400).is_ok());
        assert_eq!(admin.with_budget(20_000).max_points, 20_000);
    }

    #[test]
    fn a_role_budget_never_raises_the_server_budget() {
        let mut config = HistoryLimitsConfig::default();
        config.roles.insert(
            "viewer".into(),
            RoleHistoryLimits {
                max_points: Some(10_000_000),
                ..Default::default()
            },
        );
        let g = HistoryGuard::new(config);
        assert_eq!(g.limits("viewer").max_points, 200_000);
    }

    #[tokio::test(start_paused = true)]
    async fn role_slots_are_refused_after_a_wait() {
        let g = guard();
        let first = g.admit("viewer").await.unwrap();
        let Err(Busy::Role(msg)) = g.admit("viewer").await else {
            panic!("second viewer query should be refused");
        };
        assert!(msg.contains("viewer"), "{msg}");
        // Other roles only share the server-wide slots.
        let admin = g.admit("admin").await.unwrap();
        assert!(matches!(g.admit("operator").await, Err(Busy::Server(_))));
        drop((first, admin));
        assert!(g.admit("viewer").await.is_ok());
    }
}
