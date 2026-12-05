use crate::{
    agent::provider::{self, Provider},
    files::{self, Problem, Result},
    jobs::Jobs,
    projects::{FileEdit, Project, Projects},
};
use axum::{
    Json,
    body::to_bytes,
    extract::Request,
    http::{HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use yaml_edit::{Mapping, YamlFile};

const CLIENT: &str = "lib/freeflow_ai.dart";
const SOURCE: &str = include_str!("../templates/freeflow_ai.dart");
const MAX_BODY: usize = 32 * 1024;
pub const ROUTE: &str = "/preview-ai/";

fn config(home: &Path, project: &Project) -> PathBuf {
    home.join("app-ai").join(format!("{}.json", project.id))
}

fn enabled(home: &Path, project: &Project) -> Result<bool> {
    Ok(files::read_json(&config(home, project))?.unwrap_or(false))
}

fn client_source(content: &str) -> bool {
    content.lines().next() == SOURCE.lines().next()
}

pub fn state(projects: &Projects, project: &Project) -> Result<Value> {
    Ok(json!({
        "enabled":enabled(&projects.home, project)?,
        "installed":projects.file(project, CLIENT).is_ok_and(|source| client_source(&source.content)),
        "provider":Provider::load(&projects.home)?.public(),
    }))
}

fn dependency(source: &str) -> Result<Option<String>> {
    let invalid = || {
        Problem::new(
            422,
            "Fix the dependencies mapping in pubspec.yaml before setting up App AI.",
        )
    };
    let yaml: YamlFile = source.parse().map_err(|_| invalid())?;
    let mut documents = yaml.documents();
    let document = documents.next().ok_or_else(invalid)?;
    let root = document.as_mapping().ok_or_else(invalid)?;
    if documents.next().is_some()
        || root
            .keys()
            .filter(|key| {
                key.as_scalar().map(|scalar| scalar.as_string()).as_deref() == Some("dependencies")
            })
            .count()
            > 1
    {
        return Err(invalid());
    }
    if root
        .get("dependencies")
        .is_none_or(|value| value.as_scalar().is_some_and(|scalar| scalar.is_null()))
    {
        root.set("dependencies", Mapping::new());
    }
    let dependencies = root.get_mapping("dependencies").ok_or_else(invalid)?;
    if dependencies.get("http").is_some() {
        return Ok(None);
    }
    dependencies.set("http", "^1.0.0");
    let mut updated = yaml.to_string();
    if source.contains("\r\n") {
        updated = updated.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    Ok(Some(updated))
}

pub fn configure(projects: &Projects, project: &Project, enable: bool) -> Result<Value> {
    if enable {
        Provider::load(&projects.home)?.ready()?;
        let manifest = projects.file(project, "pubspec.yaml")?;
        let helper = projects.agent_source(project, CLIENT)?;
        if helper
            .as_ref()
            .is_some_and(|existing| !client_source(&existing.content))
        {
            return Err(Problem::new(
                409,
                "lib/freeflow_ai.dart is already used by this project.",
            ));
        }
        let mut edits = vec![];
        if let Some(content) = dependency(&manifest.content)? {
            edits.push(FileEdit {
                path: manifest.path,
                revision: manifest.revision,
                content: Some(content),
            });
        }
        if helper.is_none() {
            edits.push(FileEdit {
                path: CLIENT.into(),
                revision: None,
                content: Some(SOURCE.into()),
            });
        }
        projects.apply_edits(project, &edits)?;
    }
    files::write_json(&config(&projects.home, project), &enable)?;
    state(projects, project)
}

pub struct Grant {
    origin: String,
    token: String,
    pub cancel: CancellationToken,
    provider: Provider,
    slots: Semaphore,
    window: Mutex<(Instant, usize)>,
}

impl Grant {
    pub fn new(
        jobs: &Jobs,
        project: &Project,
        origin: String,
        cancel: CancellationToken,
    ) -> Result<Option<Self>> {
        if !enabled(&jobs.projects.home, project)?
            || !jobs
                .projects
                .file(project, CLIENT)
                .is_ok_and(|source| client_source(&source.content))
        {
            return Ok(None);
        }
        let provider = Provider::load(&jobs.projects.home)?;
        provider.ready()?;
        Ok(Some(Self {
            origin,
            token: files::random_token(32)?,
            cancel,
            provider,
            slots: Semaphore::new(2),
            window: Mutex::new((Instant::now(), 0)),
        }))
    }

    pub fn arguments(&self, url: &str) -> [String; 2] {
        [
            format!("--dart-define=FREEFLOW_PREVIEW_AI_URL={url}"),
            format!("--dart-define=FREEFLOW_PREVIEW_AI_TOKEN={}", self.token),
        ]
    }

    fn admit(&self) -> Result<tokio::sync::SemaphorePermit<'_>> {
        let wait = || {
            Problem::new(
                429,
                "App AI is busy. Wait before sending another preview request.",
            )
        };
        let permit = self.slots.try_acquire().map_err(|_| wait())?;
        let mut window = self.window.lock().unwrap();
        if window.0.elapsed() >= Duration::from_secs(60) {
            *window = (Instant::now(), 0);
        }
        if window.1 >= 30 {
            return Err(wait());
        }
        window.1 += 1;
        Ok(permit)
    }

    async fn chat(&self, jobs: &Jobs, request: Request) -> Result<Value> {
        if request
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .is_none_or(|token| token.as_bytes().ct_eq(self.token.as_bytes()).unwrap_u8() != 1)
        {
            return Err(Problem::new(
                401,
                "Open the current Freeflow preview before calling App AI.",
            ));
        }
        if request
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            != Some("application/json")
        {
            return Err(Problem::new(415, "Use application/json."));
        }
        let bytes = to_bytes(request.into_body(), MAX_BODY)
            .await
            .map_err(|_| Problem::new(413, "Preview input exceeds 32 KiB."))?;
        let input: Value = serde_json::from_slice(&bytes)
            .map_err(|_| Problem::new(400, "Send a JSON chat request."))?;
        let messages = messages(&input)?;
        let _slot = self.admit()?;
        if Provider::load(&jobs.projects.home)? != self.provider {
            return Err(Problem::new(
                409,
                "Restart the preview after changing the AI provider.",
            ));
        }
        let client = provider::client();
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => Err(Problem::new(410, "The Freeflow preview ended.")),
            result = self.provider.preview_chat(&client, messages) => result,
        }
    }
}

fn messages(input: &Value) -> Result<Vec<Value>> {
    if input.as_object().is_none_or(|object| object.len() != 1) {
        return Err(Problem::new(
            400,
            "Send text messages. Freeflow selects the model and generation settings.",
        ));
    }
    let rows = input["messages"]
        .as_array()
        .filter(|rows| (1..=16).contains(&rows.len()))
        .ok_or_else(|| Problem::new(400, "Send between one and 16 chat messages."))?;
    if rows.last().is_none_or(|row| row["role"] != "user") {
        return Err(Problem::new(400, "End the messages with a user prompt."));
    }
    rows.iter()
        .map(|row| {
            let role = row["role"]
                .as_str()
                .filter(|role| matches!(*role, "system" | "user" | "assistant"))
                .ok_or_else(|| Problem::new(400, "Use system, user or assistant messages."))?;
            let content = row["content"]
                .as_str()
                .filter(|content| !content.trim().is_empty() && content.len() <= 8000)
                .ok_or_else(|| {
                    Problem::new(400, "Each message needs up to 8,000 bytes of text.")
                })?;
            Ok(json!({"role":role,"content":content}))
        })
        .collect()
}

pub async fn request(jobs: &Jobs, id: &str, request: Request) -> Result<Response> {
    let grant = jobs
        .preview_ai(id)
        .ok_or_else(|| Problem::new(404, "The App AI preview is unavailable."))?;
    let origin = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok());
    if origin != Some(grant.origin.as_str()) || grant.cancel.is_cancelled() {
        return Err(Problem::new(
            403,
            "Use the Flutter preview that opened this App AI session.",
        ));
    }
    let mut response = match *request.method() {
        Method::OPTIONS => StatusCode::NO_CONTENT.into_response(),
        Method::POST => match grant.chat(jobs, request).await {
            Ok(value) => Json(value).into_response(),
            Err(error) => error.into_response(),
        },
        _ => return Err(Problem::new(405, "Use POST to send a chat request.")),
    };
    let headers = response.headers_mut();
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_str(&grant.origin).map_err(Problem::internal)?,
    );
    headers.insert(header::VARY, HeaderValue::from_static("Origin"));
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("POST, OPTIONS"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("authorization, content-type"),
    );
    Ok(response)
}
