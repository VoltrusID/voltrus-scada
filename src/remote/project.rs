//! `voltrus project pull | diff | apply`: the project files in git, the
//! server kept in line with them (infrastructure as code).
//!
//! `diff` asks the server for the plan of an import (a dry run) and exits 3
//! when it would change anything, so a CI job can tell "in sync" from
//! "drifted". `apply` shows the same plan, asks (unless `--yes`), then
//! imports in one transaction. Both need an admin session: the project routes
//! are admin-only, and API keys never reach them.

use std::path::Path;

use clap::{Args, Subcommand};
use reqwest::Method;
use serde_json::Value;

use super::client::{Body, CliError, CliResult, Client};
use super::output::{self, Format};
use super::{Global, Legacy, exit, prompt};

#[derive(Subcommand, Debug)]
pub enum ProjectCmd {
    /// Download the running server's project into a directory or one .yaml file
    Pull {
        /// Directory, or a file ending in .yaml
        path: String,
        /// Each screen's published version instead of its draft
        #[arg(long)]
        published: bool,
    },
    /// What `apply` would change on the server; exits 3 when anything differs
    Diff(ApplyArgs),
    /// Make the server match the project files (one transaction; asks first)
    Apply {
        #[command(flatten)]
        args: ApplyArgs,
        /// Show the plan and change nothing
        #[arg(long)]
        dry_run: bool,
        /// Do not ask for confirmation
        #[arg(short, long)]
        yes: bool,
        /// Publish the screens the import touched
        #[arg(long)]
        publish: bool,
    },

    // Local commands (src/cli.rs), listed for help and completions.
    /// Export the local database's configuration as YAML (local)
    Export(Legacy),
    /// Import a YAML project into the local database (local)
    Import(Legacy),
    /// Check a YAML project without a database (local)
    Validate(Legacy),
    /// Check a project for mistakes and risky settings (local)
    Inspect(Legacy),
    /// Print the JSON Schema of the project format (local)
    Schema(Legacy),
    /// List the built-in industry templates (local)
    Templates(Legacy),
    /// Print a template's project file (local)
    Template(Legacy),
}

#[derive(Args, Debug)]
pub struct ApplyArgs {
    /// Project directory or .yaml file
    pub path: String,
    /// merge: create and update only; replace: also delete what the files do not have
    #[arg(long, default_value = "merge", value_parser = ["merge", "replace"])]
    pub mode: String,
}

pub async fn run(g: &Global, cmd: ProjectCmd) -> CliResult<i32> {
    match cmd {
        ProjectCmd::Pull { path, published } => pull(g, &path, published).await,
        ProjectCmd::Diff(a) => {
            let mut c = Client::connect(&g.target())?;
            let yaml = read_files(&a.path)?;
            let plan = plan(&mut c, &yaml, &a.mode).await?;
            print_plan(g, &plan)?;
            Ok(if has_changes(&plan) {
                exit::CHANGES
            } else {
                exit::OK
            })
        }
        ProjectCmd::Apply {
            args,
            dry_run,
            yes,
            publish,
        } => {
            let mut c = Client::connect(&g.target())?;
            let yaml = read_files(&args.path)?;
            let p = plan(&mut c, &yaml, &args.mode).await?;
            if dry_run {
                print_plan(g, &p)?;
                return Ok(exit::OK);
            }
            if !has_changes(&p) && !publish {
                if g.output == Format::Json {
                    output::println_json(&p);
                } else {
                    g.note(format!(
                        "{} already matches {}: nothing to change.",
                        c.base, args.path
                    ));
                }
                return Ok(exit::OK);
            }
            if g.output == Format::Table && !g.quiet {
                print_plan(g, &p)?;
            }
            let deletes = p
                .get("totals")
                .and_then(|t| t.get("delete"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let question = format!(
                "Apply this to {}{}?",
                c.base,
                if deletes > 0 {
                    format!(" (deletes {deletes})")
                } else {
                    String::new()
                }
            );
            if !prompt::confirm(&question, yes)? {
                g.note("Nothing changed.");
                return Ok(exit::USAGE);
            }
            let mut q = vec![("mode", args.mode.clone())];
            if publish {
                q.push(("publish", "true".into()));
            }
            let done = c
                .json(
                    Method::POST,
                    "/api/v1/project/import",
                    &q,
                    Body::Text(yaml, "application/yaml"),
                )
                .await?;
            match g.output {
                Format::Json => output::println_json(&done),
                _ => {
                    let t = done.get("totals").cloned().unwrap_or(Value::Null);
                    g.note(format!(
                        "Applied: {} created, {} updated, {} deleted{}",
                        output::cell(t.get("create"), false),
                        output::cell(t.get("update"), false),
                        output::cell(t.get("delete"), false),
                        done.get("published")
                            .and_then(Value::as_array)
                            .filter(|a| !a.is_empty())
                            .map(|a| format!("; published {} screen(s)", a.len()))
                            .unwrap_or_default()
                    ));
                    for w in done
                        .get("warnings")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        eprintln!("warning: {}", w.as_str().unwrap_or(""));
                    }
                }
            }
            Ok(exit::OK)
        }
        _ => Err(CliError::usage(
            "a local project command; run it without client options",
        )),
    }
}

/// The project files as one YAML document, checked locally first.
fn read_files(path: &str) -> CliResult<String> {
    let doc = crate::project_yaml::read_project(Path::new(path)).map_err(|e| {
        let detail = match e
            .chain()
            .find_map(|c| c.downcast_ref::<crate::project_yaml::InvalidProject>())
        {
            Some(inv) => inv
                .0
                .iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join("\n"),
            None => format!("{e:#}"),
        };
        CliError::usage(format!("{path} is not a valid project:\n{detail}"))
    })?;
    Ok(crate::project_yaml::to_yaml(&doc))
}

async fn plan(c: &mut Client, yaml: &str, mode: &str) -> CliResult<Value> {
    c.json(
        Method::POST,
        "/api/v1/project/import",
        &[("mode", mode.to_string()), ("dry_run", "true".into())],
        Body::Text(yaml.to_string(), "application/yaml"),
    )
    .await
}

fn has_changes(plan: &Value) -> bool {
    plan.get("changes")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
}

fn print_plan(g: &Global, plan: &Value) -> CliResult<()> {
    let changes = plan
        .get("changes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    match g.output {
        Format::Json => output::println_json(plan),
        Format::Csv => {
            let rows: Vec<Value> = changes
                .iter()
                .map(|c| {
                    let mut c = c.clone();
                    let f = c
                        .get("fields")
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .unwrap_or_default();
                    c["fields"] = Value::String(f);
                    c
                })
                .collect();
            output::records(
                Format::Csv,
                &rows,
                &[
                    ("action", "action"),
                    ("section", "section"),
                    ("key", "key"),
                    ("fields", "fields"),
                ],
            )?;
        }
        Format::Table => {
            for c in &changes {
                let sign = match c.get("action").and_then(Value::as_str) {
                    Some("create") => "+",
                    Some("delete") => "-",
                    _ => "~",
                };
                let fields = c
                    .get("fields")
                    .and_then(Value::as_array)
                    .filter(|a| !a.is_empty())
                    .map(|a| {
                        format!(
                            " ({})",
                            a.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    })
                    .unwrap_or_default();
                println!(
                    "{sign} {} {}{fields}",
                    c.get("section").and_then(Value::as_str).unwrap_or(""),
                    c.get("key").and_then(Value::as_str).unwrap_or("")
                );
            }
            let t = plan.get("totals").cloned().unwrap_or(Value::Null);
            println!(
                "{}{} to create, {} to update, {} to delete, {} unchanged",
                if changes.is_empty() {
                    "No changes. "
                } else {
                    ""
                },
                output::cell(t.get("create"), false),
                output::cell(t.get("update"), false),
                output::cell(t.get("delete"), false),
                output::cell(t.get("unchanged"), false),
            );
            for w in plan
                .get("warnings")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                eprintln!("warning: {}", w.as_str().unwrap_or(""));
            }
        }
    }
    Ok(())
}

async fn pull(g: &Global, path: &str, published: bool) -> CliResult<i32> {
    let mut c = Client::connect(&g.target())?;
    let mut q = vec![];
    if published {
        q.push(("published", "true".to_string()));
    }
    let yaml = c
        .text(Method::GET, "/api/v1/project/export", &q, Body::None)
        .await?;
    let doc = crate::project_yaml::parse_project_yaml(&yaml).map_err(|e| {
        CliError::new(
            exit::ERROR,
            format!("the server's project is unreadable: {e:#}"),
        )
    })?;
    crate::project_yaml::write_project(&doc, Path::new(path))
        .map_err(|e| CliError::new(exit::ERROR, format!("cannot write {path}: {e:#}")))?;
    let count: usize = doc.sections.values().map(Vec::len).sum();
    g.note(format!("Wrote {count} objects from {} to {path}", c.base));
    Ok(exit::OK)
}

/// A project document holding one screen only, as YAML.
pub fn screen_only(doc: &crate::project_yaml::ProjectDoc, id: &str) -> CliResult<String> {
    use serde_yaml_neo::Value as Y;
    let screen = doc
        .entities("screens")
        .iter()
        .find(|e| e.get(Y::String("id".into())).and_then(Y::as_str) == Some(id))
        .cloned()
        .ok_or_else(|| {
            CliError::not_found(format!("screen {id:?} is not in the server's project"))
        })?;
    let mut out = crate::project_yaml::ProjectDoc {
        format: doc.format.clone(),
        server_version: doc.server_version.clone(),
        generated_at: doc.generated_at.clone(),
        ..Default::default()
    };
    out.sections.insert("screens".into(), vec![screen]);
    Ok(crate::project_yaml::to_yaml(&out))
}
