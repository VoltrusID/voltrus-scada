//! Studio's side of the REST API (docs/studio.md): the project as one YAML
//! document from the local runtime, and the target server's import plan,
//! import and export. The routes are the server's project routes
//! (`/api/v1/project/export`, `/api/v1/project/import`), admin only.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow};
use serde::Deserialize;

use super::{Method, ServerError, VoltrusApi};

/// How long a deploy waits for the target: a real import of a large project
/// runs in one transaction and restarts pollers.
const DEPLOY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(180);

/// `mode` of an import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Create and update what the project lists; leave the rest.
    #[default]
    Merge,
    /// Also delete what the project does not list.
    Replace,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Replace => "replace",
        }
    }
}

/// The path of an import: `dry_run` asks for the plan only; `publish`
/// publishes the screens it touches (the server's publish rules apply).
pub fn import_path(mode: Mode, dry_run: bool, publish: bool) -> String {
    let mut path = format!(
        "/api/v1/project/import?mode={}&dry_run={dry_run}",
        mode.as_str()
    );
    if publish {
        path.push_str("&publish=true");
    }
    path
}

/// Totals of a plan (mirror of the server's `Counts`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Counts {
    #[serde(default)]
    pub create: usize,
    #[serde(default)]
    pub update: usize,
    #[serde(default)]
    pub delete: usize,
    #[serde(default)]
    pub unchanged: usize,
}

/// What a change does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Create,
    Update,
    Delete,
}

impl Action {
    pub fn symbol(self) -> char {
        match self {
            Self::Create => '+',
            Self::Update => '~',
            Self::Delete => '-',
        }
    }
}

/// One entity a plan creates, updates (the top-level fields that differ;
/// values are never listed) or deletes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Change {
    pub section: String,
    pub key: String,
    pub action: Action,
    #[serde(default)]
    pub fields: Vec<String>,
}

/// What an import does (dry run) or did (mirror of the server's
/// `ImportPlan`; the equipment expansion is left out, its entities are among
/// `changes`).
#[derive(Debug, Clone, Deserialize)]
pub struct Plan {
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub totals: Counts,
    #[serde(default)]
    pub sections: BTreeMap<String, Counts>,
    #[serde(default)]
    pub changes: Vec<Change>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub published: Vec<String>,
    #[serde(default)]
    pub publish_requested: Vec<String>,
}

impl Plan {
    pub fn has_changes(&self) -> bool {
        !self.changes.is_empty()
    }

    /// The changes grouped by section, sections in the server's order of
    /// first appearance.
    pub fn by_section(&self) -> Vec<(&str, Vec<&Change>)> {
        let mut groups: Vec<(&str, Vec<&Change>)> = Vec::new();
        for change in &self.changes {
            match groups.iter_mut().find(|(s, _)| *s == change.section) {
                Some((_, list)) => list.push(change),
                None => groups.push((change.section.as_str(), vec![change])),
            }
        }
        groups
    }

    /// One line: `3 to create, 1 to update, 0 to delete, 12 unchanged`.
    pub fn summary(&self) -> String {
        let t = &self.totals;
        let verb = if self.dry_run { "to " } else { "" };
        let (create, update, delete) = if self.dry_run {
            ("create", "update", "delete")
        } else {
            ("created", "updated", "deleted")
        };
        format!(
            "{} {verb}{create}, {} {verb}{update}, {} {verb}{delete}, {} unchanged",
            t.create, t.update, t.delete, t.unchanged
        )
    }
}

/// An invalid project's answer: `{"error", "issues": [{severity, at, message}]}`.
#[derive(Deserialize)]
struct Invalid {
    #[serde(default)]
    issues: Vec<Issue>,
}

#[derive(Deserialize)]
struct Issue {
    #[serde(default)]
    severity: String,
    #[serde(default)]
    at: String,
    #[serde(default)]
    message: String,
}

/// The error of a refused import: the server's message, then each error
/// issue of an invalid project on its own line.
pub fn refusal(status: reqwest::StatusCode, body: &str) -> anyhow::Error {
    let error = ServerError::new(status, body);
    let issues: Vec<String> = serde_json::from_str::<Invalid>(body)
        .map(|invalid| invalid.issues)
        .unwrap_or_default()
        .into_iter()
        .filter(|issue| issue.severity != "warning")
        .map(|issue| format!("{}: {}", issue.at, issue.message))
        .collect();
    if issues.is_empty() {
        error.into()
    } else {
        anyhow!("{}\n{}", error.message, issues.join("\n"))
    }
}

impl VoltrusApi {
    /// A client for a deploy target: the longer [`DEPLOY_TIMEOUT`].
    pub fn for_deploy(base: &str) -> Self {
        let mut api = Self::new(base);
        api.http = crate::tls::http_client(DEPLOY_TIMEOUT);
        api
    }

    /// The server's whole project as one YAML document
    /// (`GET /api/v1/project/export`).
    pub async fn project_yaml(&self) -> Result<String> {
        self.get_text("/api/v1/project/export").await
    }

    /// Post `yaml` to the server's import: the plan of a dry run or the
    /// result of the import.
    pub async fn import_project(
        &self,
        yaml: String,
        mode: Mode,
        dry_run: bool,
        publish: bool,
    ) -> Result<Plan> {
        let resp = self
            .req(Method::POST, &import_path(mode, dry_run, publish))?
            .header("Content-Type", "application/yaml")
            .body(yaml)
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(refusal(status, &body));
        }
        serde_json::from_str(&body)
            .map_err(|error| anyhow!("the server's plan is unreadable: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_paths_carry_mode_dry_run_and_publish() {
        assert_eq!(
            import_path(Mode::Merge, true, false),
            "/api/v1/project/import?mode=merge&dry_run=true"
        );
        assert_eq!(
            import_path(Mode::Replace, false, true),
            "/api/v1/project/import?mode=replace&dry_run=false&publish=true"
        );
    }

    #[test]
    fn a_plan_reads_the_servers_answer_and_groups_by_section() {
        let plan: Plan = serde_json::from_str(
            r#"{"mode":"merge","dry_run":true,
                "totals":{"create":2,"update":1,"delete":0,"unchanged":5},
                "sections":{"tags":{"create":1,"update":1,"delete":0,"unchanged":3}},
                "changes":[
                  {"section":"modbus_devices","key":"plc","action":"create"},
                  {"section":"tags","key":"plc/level","action":"create"},
                  {"section":"tags","key":"plc/flow","action":"update","fields":["max_val","unit"]}],
                "warnings":["w"],
                "expanded":[{"anything":1}]}"#,
        )
        .unwrap();
        assert!(plan.has_changes());
        assert_eq!(
            plan.summary(),
            "2 to create, 1 to update, 0 to delete, 5 unchanged"
        );
        let groups = plan.by_section();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[1].0, "tags");
        assert_eq!(groups[1].1[1].fields, vec!["max_val", "unit"]);
        assert_eq!(groups[1].1[1].action.symbol(), '~');
    }

    #[test]
    fn an_invalid_project_lists_its_errors() {
        let body = r#"{"error":"project is invalid","issues":[
            {"severity":"error","at":"tags[plc/x]","message":"unknown device"},
            {"severity":"warning","at":"tags[plc/y]","message":"just a note"}]}"#;
        let error = refusal(reqwest::StatusCode::BAD_REQUEST, body).to_string();
        assert!(error.starts_with("project is invalid\n"), "{error}");
        assert!(error.contains("tags[plc/x]: unknown device"));
        assert!(!error.contains("just a note"));
        let plain = refusal(reqwest::StatusCode::FORBIDDEN, r#"{"error":"Admin only"}"#);
        assert_eq!(plain.to_string(), "Admin only");
    }
}
