mod edge;
mod sample_data;

use crate::{
    files::{self, Problem, Result, Source},
    jobs::{Job, Jobs, Mode},
    mcp::required,
    processes::{self, ProcessCommand},
    projects::{Project, Projects},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Output,
    sync::Arc,
};

const MIGRATIONS: &str = "supabase/migrations";

#[derive(Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase")]
enum Target {
    Local { port: u16 },
    Cloud { reference: String, name: String },
}

impl Target {
    fn argument(&self) -> String {
        match self {
            Self::Local { port } => format!(
                "--remote=postgresql://postgres:postgres@127.0.0.1:{port}/postgres?sslmode=disable"
            ),
            Self::Cloud { reference, .. } => format!("--remote={reference}"),
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Local { port } => format!("Local PostgreSQL · 127.0.0.1:{port}"),
            Self::Cloud { reference, name } => format!("{name} · {reference}"),
        }
    }
}

fn target_path(projects: &Projects, project: &Project) -> PathBuf {
    projects
        .home
        .join("supabase")
        .join(format!("{}.json", project.id))
}

fn cli() -> Option<PathBuf> {
    processes::executable(if cfg!(windows) {
        "supabase.exe"
    } else {
        "supabase"
    })
}

fn migration_filename(name: &str) -> bool {
    name.strip_suffix(".sql")
        .and_then(|stem| stem.split_once('_'))
        .is_some_and(|(version, name)| {
            !version.is_empty()
                && version.bytes().all(|byte| byte.is_ascii_digit())
                && !name.is_empty()
        })
}

fn migrations(project: &Project) -> Result<Vec<String>> {
    let probe = files::project_file(&project.root, &format!("{MIGRATIONS}/migration.sql"), true)?;
    let mut paths = Vec::new();
    let entries = match fs::read_dir(probe.parent().unwrap()) {
        Ok(entries) => entries,
        Err(error) if files::missing(&error) => return Ok(paths),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if migration_filename(&name) && files::visible_name(&name) {
            let metadata = fs::symlink_metadata(entry.path())?;
            if metadata.is_file() && !files::is_link(&metadata) {
                paths.push(format!("{MIGRATIONS}/{name}"));
            }
        }
    }
    paths.sort_unstable();
    Ok(paths)
}

pub fn state(projects: &Projects, project: &Project) -> Result<Value> {
    let target: Option<Target> = files::read_json(&target_path(projects, project))?;
    Ok(json!({
        "cli":cli().is_some(), "target":target, "targetLabel":target.as_ref().map(Target::label),
        "migrations":migrations(project)?, "functions":edge::functions(project)?
    }))
}

fn new_migration(projects: &Projects, project: &Project, input: &Value) -> Result<Value> {
    let title = required(input, "name")?.trim();
    let name = title.to_ascii_lowercase().replace([' ', '-'], "_");
    if name.len() > 60
        || !name.starts_with(|character: char| character.is_ascii_lowercase())
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return Err(Problem::new(
            400,
            "Use a migration name starting with a letter and containing up to 60 letters, numbers or underscores.",
        ));
    }
    let current = migrations(project)?;
    let mut time = chrono::Utc::now();
    let path = loop {
        let version = time.format("%Y%m%d%H%M%S");
        let prefix = format!("{MIGRATIONS}/{version}_");
        if !current.iter().any(|path| path.starts_with(&prefix)) {
            break format!("{prefix}{name}.sql");
        }
        time += chrono::TimeDelta::seconds(1);
    };
    let source = projects.save(project, &path, format!("-- {title}\n\n"), None)?;
    Ok(json!({"path":source.path}))
}

struct Workspace {
    cli: PathBuf,
    directory: tempfile::TempDir,
}

impl Workspace {
    fn new() -> Result<Self> {
        let cli = cli().ok_or_else(|| {
            Problem::new(
                422,
                "Install Supabase CLI 3.4 or newer on PATH and restart Freeflow.",
            )
        })?;
        let directory = tempfile::tempdir()?;
        files::atomic_write(
            &directory.path().join("supabase/config.toml"),
            "project_id = \"freeflow\"\n",
            0o600,
        )?;
        Ok(Self { cli, directory })
    }

    fn path(&self) -> &Path {
        self.directory.path()
    }

    fn command(&self, args: impl IntoIterator<Item = impl Into<OsString>>) -> ProcessCommand {
        let mut command = ProcessCommand::new(&self.cli, args);
        command.args.push("--agent=no".into());
        command.args.push("--workdir".into());
        command.args.push(self.path().as_os_str().into());
        command
    }

    async fn capture(&self, job: &Job, command: &ProcessCommand) -> Result<Output> {
        let output = tokio::select! {
            _ = job.cancel.cancelled() => return Err(Problem::new(409, "Supabase command stopped.")),
            output = command.capture(self.path(), 1024 * 1024) => output?,
        };
        if !output.status.success() {
            let detail: String = String::from_utf8_lossy(&output.stderr)
                .chars()
                .take(1800)
                .collect();
            return Err(Problem::new(
                422,
                format!(
                    "Supabase CLI could not complete the command. {}",
                    detail.trim()
                ),
            ));
        }
        Ok(output)
    }

    async fn project_list(&self, job: &Job) -> Result<Vec<Value>> {
        let command = self.command(["projects", "list", "--output", "json"]);
        let output = self.capture(job, &command).await?;
        let result: Value = serde_json::from_slice(&output.stdout)?;
        let rows = result
            .as_array()
            .ok_or_else(|| Problem::new(502, "Supabase CLI returned an invalid project list."))?;
        Ok(rows.iter().filter_map(|entry| {
            let reference = entry["ref"].as_str().or_else(|| entry["reference_id"].as_str()).or_else(|| entry["id"].as_str())?;
            if reference.len() != 20 || !reference.bytes().all(|byte| byte.is_ascii_lowercase()) {
                return None;
            }
            Some(json!({"reference":reference,"name":entry["name"],"organization":entry["organization_slug"].as_str().or_else(||entry["organization_id"].as_str())}))
        }).collect())
    }

    fn stage_migrations(&self, projects: &Projects, project: &Project) -> Result<Vec<Source>> {
        let sources = migrations(project)?
            .iter()
            .map(|path| projects.file(project, path))
            .collect::<Result<Vec<_>>>()?;
        if sources.is_empty() {
            return Err(Problem::new(422, "Create or add a SQL migration first."));
        }
        for source in &sources {
            files::atomic_write(&self.path().join(&source.path), &source.content, 0o600)?;
        }
        Ok(sources)
    }

    async fn query(
        &self,
        job: &Job,
        target: &Target,
        sql: &str,
        read_only: bool,
    ) -> Result<Vec<Value>> {
        let file = self.path().join("query.sql");
        files::atomic_write(&file, sql, 0o600)?;
        let mut command = self.command(["db", "query", "--output", "json", "--file"]);
        command.args.push(file.into_os_string());
        command.args.push(target.argument().into());
        command
            .args
            .push(if read_only { "--read-only" } else { "--yes" }.into());
        let result = self.capture(job, &command).await?;
        serde_json::from_slice(&result.stdout)
            .map_err(|_| Problem::new(502, "Supabase CLI returned unexpected database results."))
    }
}

fn require_target(projects: &Projects, project: &Project, input: &Value) -> Result<Target> {
    let target: Target = files::read_json(&target_path(projects, project))?
        .ok_or_else(|| Problem::new(422, "Choose a Supabase database first."))?;
    if input["target"] != json!(target) {
        return Err(Problem::new(
            409,
            "The database target changed. Reopen Database tools.",
        ));
    }
    Ok(target)
}

async fn migration_operation(
    work: &Workspace,
    job: &Job,
    projects: &Projects,
    project: &Project,
    target: &Target,
    input: &Value,
) -> Result<Value> {
    let sources = work.stage_migrations(projects, project)?;
    let target_argument = target.argument();
    let args = ["db", "push", "--skip-vault", target_argument.as_str()];
    let preview = work.command(args.into_iter().chain(["--dry-run"]));
    let output = work.capture(job, &preview).await?;
    let plan = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let revisions: Vec<_> = sources
        .iter()
        .map(|source| (&source.path, &source.revision))
        .collect();
    let review = files::revision(serde_json::to_vec(&json!([target, revisions, plan]))?);
    if input["action"] == "preview-migrations" {
        return Ok(json!({"plan":plan,"review":review}));
    }
    if input["review"] != review {
        return Err(Problem::new(
            409,
            "The migrations or the database plan changed. Preview them again.",
        ));
    }
    job.log(format!(
        "Applying reviewed migrations to {}.",
        target.label()
    ));
    job.exec(
        &work.command(args.into_iter().chain(["--yes"])),
        work.path(),
    )
    .await?;
    Ok(json!({"applied":true}))
}

pub fn operation(jobs: &Arc<Jobs>, project: Project, input: Value) -> Result<Value> {
    let action = required(&input, "action")?;
    if !matches!(
        action,
        "projects"
            | "choose-local"
            | "choose-cloud"
            | "new-migration"
            | "preview-migrations"
            | "apply-migrations"
            | "sample-tables"
            | "preview-sample"
            | "insert-sample"
            | "create-function"
            | "preview-function"
            | "deploy-function"
            | "set-secret"
    ) {
        return Err(Problem::new(400, "Choose a Supabase database action."));
    }
    let target_project = project.clone();
    jobs.enqueue(
        format!("supabase-{action}"),
        Some(project),
        Mode::Exclusive,
        move |jobs, job| async move {
            let project = &target_project;
            let projects = &jobs.projects;
            let path = target_path(projects, project);
            match input["action"].as_str().unwrap_or_default() {
                "new-migration" => new_migration(projects, project, &input),
                "create-function" => edge::create(projects, project, &input),
                "choose-local" => {
                    let port = required(&input, "port")?
                        .parse::<u16>()
                        .ok()
                        .filter(|port| *port > 0)
                        .ok_or_else(|| {
                            Problem::new(400, "Enter a local database port between 1 and 65535.")
                        })?;
                    files::write_json(&path, &Target::Local { port })?;
                    state(projects, project)
                }
                "projects" => Ok(json!({"projects":Workspace::new()?.project_list(&job).await?})),
                "choose-cloud" => {
                    let reference = required(&input, "reference")?;
                    let row = Workspace::new()?
                        .project_list(&job)
                        .await?
                        .into_iter()
                        .find(|row| row["reference"] == reference)
                        .ok_or_else(|| {
                            Problem::new(
                                422,
                                "Choose a project available to your Supabase account.",
                            )
                        })?;
                    let name = row["name"].as_str().unwrap_or(reference);
                    files::write_json(
                        &path,
                        &Target::Cloud {
                            reference: reference.into(),
                            name: name.into(),
                        },
                    )?;
                    state(projects, project)
                }
                action => {
                    let target = require_target(projects, project, &input)?;
                    let work = Workspace::new()?;
                    if matches!(action, "preview-migrations" | "apply-migrations") {
                        migration_operation(&work, &job, projects, project, &target, &input).await
                    } else if matches!(
                        action,
                        "preview-function" | "deploy-function" | "set-secret"
                    ) {
                        edge::operation(&work, &job, projects, project, &target, &input).await
                    } else {
                        sample_data::operation(&work, &job, projects, project, &target, &input)
                            .await
                    }
                }
            }
        },
    )
}
