use crate::{
    dialogs::{
        self, View, button, close_current, code, current_view, external, field, form, submit,
    },
    dom::{Error, Result, escape as h, items, project_get, project_post, string, toast},
    state::{self, Mode},
};
use serde_json::{Value, json};
use std::rc::Rc;
use web_sys::Element;

enum Step {
    Overview,
    Projects(Value),
    Apps(Value),
    AppReview(Value),
    DeployReview(Value),
}

pub(crate) struct Panel {
    project: String,
    data: Value,
    step: Step,
}

pub async fn open() -> Result {
    let project = crate::project_id()?;
    let data = project_get(&project, "firebase").await?;
    if crate::current(&project) {
        show(project, data, Step::Overview);
    }
    Ok(())
}

fn action_form(action: &str, content: &str, caption: &str) -> String {
    form(
        &format!(r#"<input type="hidden" name="action" value="{action}">{content}"#),
        &submit(caption),
    )
}

fn options(data: &[Value], key: &str, label: &str) -> String {
    data.iter()
        .map(|entry| {
            let value = string(&entry[key]);
            let name = entry[label].as_str().unwrap_or(value);
            let caption = if name == value {
                h(value)
            } else {
                format!("{} · {}", h(name), h(value))
            };
            format!(r#"<option value="{}">{caption}</option>"#, h(value))
        })
        .collect()
}

fn select(name: &str, label: &str, options: &str) -> String {
    format!(
        r#"<label class="form-field"><span>{label}</span><select name="{name}" required>{options}</select></label>"#
    )
}

fn editor_link(path: &str) -> String {
    let path = h(path);
    format!(
        r#"<div class="dialog-item"><code class="ellipsis">{path}</code><button type="button" class="button outline small" data-dialog-action="firebase-edit" data-path="{path}" aria-label="Edit {path}">Edit</button></div>"#
    )
}

fn overview(data: &Value) -> String {
    let config = &data["config"];
    let cli = data["cli"] == true;
    let id = string(&config["projectId"]);
    let emulator = !string(&config["authEmulatorPort"]).is_empty();
    let connection = if id.is_empty() {
        "Choose a Firebase app or connect to local emulators.".to_owned()
    } else if emulator {
        format!("{} · Local emulators", h(id))
    } else {
        format!("{} · Cloud Firebase", h(id))
    };
    let projects = if cli {
        action_form(
            "projects",
            "<p class=\"dialog-help\">Load projects available through your Firebase CLI sign-in.</p>",
            "Load Firebase projects",
        )
    } else {
        format!(
            r#"<p class="dialog-help">Install {} on PATH to list projects and deploy rules.</p>"#,
            external("https://firebase.google.com/docs/cli", "Firebase CLI")
        )
    };
    let emulators = format!(
        r#"<details><summary>Local emulators</summary>{}</details>"#,
        action_form(
            "use-emulators",
            &format!(
                r#"<p class="dialog-help">Connect the Web preview to running {} on this computer.</p>{}<div class="form-grid">{}{}</div>"#,
                external(
                    "https://firebase.google.com/docs/emulator-suite/install_and_configure",
                    "Firebase Auth and Firestore emulators"
                ),
                field(
                    "projectId",
                    "Demo project ID",
                    if emulator { id } else { "demo-freeflow" },
                    r#"required placeholder="demo-freeflow""#,
                    ""
                ),
                field(
                    "authEmulatorPort",
                    "Auth port",
                    if emulator {
                        string(&config["authEmulatorPort"])
                    } else {
                        "9099"
                    },
                    r#"required type="number" min="1" max="65535""#,
                    ""
                ),
                field(
                    "firestoreEmulatorPort",
                    "Firestore port",
                    if emulator {
                        string(&config["firestoreEmulatorPort"])
                    } else {
                        "8080"
                    },
                    r#"required type="number" min="1" max="65535""#,
                    ""
                ),
            ),
            "Connect local emulators"
        ),
    );
    let databases = items(&data["databases"]);
    let firestore = if let Some(error) = data["filesError"].as_str() {
        format!(
            r#"<p class="form-error">{}</p>{}"#,
            h(error),
            editor_link("firebase.json")
        )
    } else {
        let sources: String = databases
            .iter()
            .map(|db| {
                let rules = db["rulesExists"] == true;
                let indexes = db["indexesExist"] == true;
                if !rules && !indexes {
                    return String::new();
                }
                let links = [("rules", rules), ("indexes", indexes)]
                    .into_iter()
                    .filter(|(_, exists)| *exists)
                    .map(|(key, _)| editor_link(string(&db[key])))
                    .collect::<String>();
                format!(
                    "<div><small>{}</small>{links}</div>",
                    h(string(&db["database"]))
                )
            })
            .collect();
        let ready: Vec<_> = databases
            .iter()
            .filter(|entry| entry["rulesExists"] == true && entry["indexesExist"] == true)
            .cloned()
            .collect();
        let prepare = action_form(
            "prepare-firestore",
            &format!(
                "{}{}",
                select(
                    "database",
                    "Firestore database",
                    &options(databases, "database", "database")
                ),
                field(
                    "collection",
                    "Collection name",
                    "",
                    r#"required maxlength="60" placeholder="notes""#,
                    "Create a schema, owner-based rules and an index for this collection."
                )
            ),
            "Prepare Firestore files",
        );
        let review = if !ready.is_empty() && cli && !emulator && !id.is_empty() {
            action_form(
                "review-firestore",
                &select(
                    "database",
                    "Deployment database",
                    &options(&ready, "database", "database"),
                ),
                "Review Firestore deployment",
            )
        } else {
            String::new()
        };
        format!("{sources}{prepare}{review}")
    };
    format!(
        r#"<div class="form"><p class="dialog-help">{connection}</p>{projects}{emulators}
        <strong>Firestore</strong>{firestore}<div class="form-footer">{}</div></div>"#,
        button("firebase-backend", "App connection", "", "outline")
    )
}

fn show(project: String, data: Value, step: Step) {
    let (title, body) = match &step {
        Step::Overview => ("Firebase tools", overview(&data)),
        Step::Projects(result) => {
            let projects = items(&result["projects"]);
            let content = if projects.is_empty() {
                "<p class=\"dialog-help\">No Firebase projects are available to this account.</p>"
                    .into()
            } else {
                action_form(
                    "web-apps",
                    &select(
                        "projectId",
                        "Firebase project",
                        &options(projects, "projectId", "displayName"),
                    ),
                    "Load Web apps",
                )
            };
            ("Choose a Firebase project", content)
        }
        Step::Apps(result) => {
            let apps = items(&result["apps"]);
            let content = if apps.is_empty() {
                format!(
                    r#"<p class="dialog-help">Register a Web app in {} to continue.</p>"#,
                    external(
                        "https://console.firebase.google.com/",
                        "the Firebase console"
                    )
                )
            } else {
                action_form(
                    "web-config",
                    &select(
                        "appId",
                        "Firebase Web app",
                        &options(apps, "appId", "displayName"),
                    ),
                    "Review app connection",
                )
            };
            (
                "Choose a Firebase Web app",
                format!("<p>{}</p>{content}", h(string(&result["projectId"]))),
            )
        }
        Step::AppReview(result) => (
            "Connect Firebase app",
            action_form(
                "use-web-app",
                &format!(
                    "<p>{} · {}</p>",
                    h(string(&result["config"]["projectId"])),
                    h(string(&result["config"]["appId"]))
                ),
                "Connect this app",
            ),
        ),
        Step::DeployReview(result) => {
            let files: String = items(&result["files"])
                .iter()
                .map(|file| {
                    format!(
                        "<details open><summary>{}</summary>{}</details>",
                        h(string(&file["path"])),
                        code(string(&file["content"]))
                    )
                })
                .collect();
            (
                "Review Firestore deployment",
                action_form(
                    "deploy-firestore",
                    &format!(
                        "<p>{} · {}</p>{files}",
                        h(string(&result["projectId"])),
                        h(string(&result["database"]))
                    ),
                    "Deploy rules and indexes",
                ),
            )
        }
    };
    let body = if matches!(step, Step::Overview) {
        body
    } else {
        body + &format!(
            r#"<div class="form-footer">{}</div>"#,
            button("firebase-overview", "Firebase tools", "", "outline")
        )
    };
    dialogs::open(
        View::FirebaseAdmin {
            panel: Rc::new(Panel {
                project,
                data,
                step,
            }),
        },
        title,
        "",
        body,
    );
}

pub(crate) async fn act(panel: &Panel, version: u64, action: &str, element: &Element) -> Result {
    if !crate::current(&panel.project) || !current_view(version) {
        return Ok(());
    }
    match action {
        "firebase-overview" => open().await?,
        "firebase-backend" => dialogs::backends("firebase").await?,
        "firebase-edit" => {
            if let Some(path) = element.get_attribute("data-path") {
                close_current(version);
                crate::select(path, Mode::Code).await?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(crate) async fn submit_action(panel: &Panel, version: u64, mut input: Value) -> Result {
    let project = &panel.project;
    if !crate::current(project) || !current_view(version) {
        return Ok(());
    }
    let action = string(&input["action"]).to_owned();
    if action == "use-emulators" {
        input["mode"] = json!("emulators");
        return dialogs::configure_backend(version, project.clone(), "firebase".into(), input)
            .await;
    }
    if let Step::AppReview(result) = &panel.step
        && action == "use-web-app"
    {
        return dialogs::configure_backend(
            version,
            project.clone(),
            "firebase".into(),
            result["config"].clone(),
        )
        .await;
    }
    if let Step::Apps(result) = &panel.step
        && action == "web-config"
    {
        input["projectId"] = result["projectId"].clone();
    }
    if let Step::DeployReview(result) = &panel.step
        && action == "deploy-firestore"
    {
        input["database"] = result["database"].clone();
        input["review"] = result["review"].clone();
    }
    if matches!(
        action.as_str(),
        "prepare-firestore" | "review-firestore" | "deploy-firestore"
    ) {
        let selected = items(&panel.data["databases"])
            .iter()
            .find(|db| db["database"] == input["database"]);
        if state::read(|state| {
            state.drafts.keys().any(|(id, path)| {
                id == project
                    && (path == "firebase.json"
                        || selected
                            .is_some_and(|db| db["rules"] == *path || db["indexes"] == *path))
            })
        }) {
            return Err(Error::new(
                "Save your Firestore files before preparing or reviewing deployment.",
            ));
        }
    }
    let job = project_post(project, "firebase", input).await?;
    crate::track(&job, action == "deploy-firestore");
    let result = crate::wait_job(job).await?;
    if !crate::current(project) || !current_view(version) {
        return Ok(());
    }
    let next = match action.as_str() {
        "projects" => Step::Projects(result),
        "web-apps" => Step::Apps(result),
        "web-config" => Step::AppReview(result),
        "review-firestore" => Step::DeployReview(result),
        "deploy-firestore" => {
            toast("Firestore rules and indexes deployed", false);
            return open().await;
        }
        "prepare-firestore" => {
            crate::refresh_tree(project).await?;
            crate::saved_edits::refresh(project).await?;
            if !current_view(version) || !crate::current(project) {
                return Ok(());
            }
            toast("Firestore files prepared", false);
            return open().await;
        }
        _ => return Ok(()),
    };
    show(project.clone(), panel.data.clone(), next);
    Ok(())
}
