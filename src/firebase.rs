mod firestore;

use crate::{
    backends,
    files::{self, Problem, Result},
    jobs::{Job, Jobs, Mode},
    mcp::required,
    processes::{self, ProcessCommand},
    projects::{Project, Projects},
};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

fn cli() -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["firebase.exe", "firebase.cmd"]
    } else {
        &["firebase"]
    };
    names.iter().find_map(|name| processes::executable(name))
}

pub fn state(projects: &Projects, project: &Project) -> Result<Value> {
    let config = backends::state(projects, project)?;
    let lay = firestore::layouts(projects, project);
    let tools = json!({
        "cli":cli().is_some(), "config":config["firebase"], "wired":config["wired"],
        "databases":lay.as_ref().ok(), "filesError":lay.err().map(|error|error.message),
    });
    Ok(tools)
}

struct Cli {
    file: PathBuf,
    workdir: tempfile::TempDir,
}

impl Cli {
    fn new() -> Result<Self> {
        let file = cli().ok_or_else(|| {
            Problem::new(422, "Install Firebase CLI on PATH and restart Freeflow.")
        })?;
        let workdir = tempfile::tempdir()?;
        files::write_json(&workdir.path().join("firebase.json"), &json!({}))?;
        Ok(Self { file, workdir })
    }

    fn path(&self) -> &Path {
        self.workdir.path()
    }

    fn command(&self, args: impl IntoIterator<Item = impl Into<OsString>>) -> ProcessCommand {
        let mut command = ProcessCommand::new(&self.file, args);
        command.args.push("--non-interactive".into());
        command.args.push("--config".into());
        command
            .args
            .push(self.path().join("firebase.json").into_os_string());
        command
    }

    async fn get(&self, job: &Job, args: &[&str]) -> Result<Value> {
        self.request(job, args, Duration::from_secs(15)).await
    }

    async fn request(&self, job: &Job, args: &[&str], deadline: Duration) -> Result<Value> {
        let command = self.command(args.iter().copied().chain(["--json"]));
        let output = command
            .capture_until(self.path(), 1024 * 1024, deadline, &job.cancel)
            .await?;
        let shutdown_abort = cfg!(windows) && output.status.code() == Some(0xc0000409_u32 as i32);
        let result = serde_json::from_slice::<Value>(&output.stdout).ok();
        if (output.status.success() || shutdown_abort)
            && let Some(result) = &result
            && result["status"] == "success"
            && let Some(payload) = result.get("result")
        {
            if shutdown_abort {
                job.log("Firebase confirmed completion before the Windows CLI process closed.");
            }
            return Ok(payload.clone());
        }
        let details = result
            .as_ref()
            .and_then(|data| {
                data["error"]
                    .as_str()
                    .or_else(|| data["error"]["message"].as_str())
            })
            .filter(|detail| !detail.is_empty())
            .map_or_else(
                || {
                    if args.first() == Some(&"deploy") {
                        "Firebase CLI did not confirm the deployment. Check the target project before retrying.".to_string()
                    } else {
                        "Check your Firebase CLI sign-in and project access.".to_string()
                    }
                },
                |detail| detail.chars().take(700).collect(),
            );
        Err(Problem::new(422, details))
    }
}

fn project_id(input: &Value) -> Result<&str> {
    let id = required(input, "projectId")?;
    if !backends::firebase_project_id(id) {
        return Err(Problem::new(400, "Choose a valid Firebase project ID."));
    }
    Ok(id)
}

async fn projects(cli: &Cli, job: &Job) -> Result<Value> {
    let result = cli.get(job, &["projects:list"]).await?;
    let projects: Vec<_> = result
        .as_array()
        .ok_or_else(|| Problem::new(502, "Firebase CLI returned an invalid project list."))?
        .iter()
        .filter_map(|entry| {
            let id = entry["projectId"]
                .as_str()
                .filter(|id| backends::firebase_project_id(id))?;
            Some(json!({"projectId":id,"displayName":entry["displayName"].as_str().unwrap_or(id)}))
        })
        .collect();
    Ok(json!({"projects":projects}))
}

pub fn operation(jobs: &Arc<Jobs>, project: Project, input: Value) -> Result<Value> {
    let action = required(&input, "action")?;
    if !matches!(
        action,
        "projects"
            | "web-apps"
            | "web-config"
            | "prepare-firestore"
            | "review-firestore"
            | "deploy-firestore"
    ) {
        return Err(Problem::new(400, "Choose a Firebase action."));
    }
    let target = project.clone();
    jobs.enqueue(format!("firebase-{action}"), Some(project), Mode::Exclusive, move |jobs, job| async move {
        let storage = &jobs.projects;
        let project = &target;
        let action = required(&input, "action")?;
        match action {
            "prepare-firestore" => firestore::prepare(storage, project, &input),
            "review-firestore" | "deploy-firestore" => {
                let deployment = firestore::Deployment::load(storage, project, required(&input, "database")?)?;
                if action == "review-firestore" {
                    return Ok(deployment.preview());
                }
                if input["review"] != deployment.review {
                    return Err(Problem::new(409, "The files or Firebase target changed. Review the deployment again."));
                }
                let cli = Cli::new()?;
                deployment.stage(cli.path())?;
                cli.get(&job, &["firestore:databases:get", &deployment.database, "--project", &deployment.project_id]).await?;
                job.log(format!("Deploying Firestore rules and indexes to {} · {}.", deployment.project_id,deployment.database));
                cli.request(&job, &["deploy", "--only", "firestore", "--project", &deployment.project_id], Duration::from_secs(300)).await?;
                Ok(json!({"projectId":deployment.project_id,"database":deployment.database}))
            }
            _ => {
                let cli = Cli::new()?;
                if action == "projects" {
                    return projects(&cli, &job).await;
                }
                let id = project_id(&input)?;
                if action == "web-apps" {
                    let result = cli.get(&job, &["apps:list", "WEB", "--project", id]).await?;
                    let apps: Vec<_> = result.as_array().ok_or_else(|| Problem::new(502, "Firebase CLI returned an invalid Web app list."))?
                        .iter().filter_map(|entry| {
                            let app_id = entry["appId"].as_str()?;
                            Some(json!({"appId":app_id,"displayName":entry["displayName"].as_str().unwrap_or(app_id)}))
                        }).collect();
                    return Ok(json!({"projectId":id,"apps":apps}));
                }
                let app = required(&input, "appId")?;
                let parts: Vec<_> = app.split(':').collect();
                if !matches!(parts.as_slice(), ["1", sender, "web", name] if !sender.is_empty() && sender.bytes().all(|b|b.is_ascii_digit()) && !name.is_empty() && name.bytes().all(|b|b.is_ascii_alphanumeric())) {
                    return Err(Problem::new(400, "Choose a Firebase Web app."));
                }
                let result = cli.get(&job, &["apps:sdkconfig", "WEB", app, "--project", id]).await?;
                let config = &result["sdkConfig"];
                if config["projectId"] != id || config["appId"] != app {
                    return Err(Problem::new(409, "Firebase returned configuration for a different app."));
                }
                let public = backends::validate("firebase", config)?
                    .ok_or_else(|| Problem::new(502, "Firebase returned unavailable app settings."))?;
                Ok(json!({"config":public}))
            }
        }
    })
}
