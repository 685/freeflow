use crate::{
    dialogs::{
        self, View, button, close_current, code, current_view, external, field, form, submit,
    },
    dom::{self, Error, Result, escape as h, items, project_get, project_post, string, toast},
    state::{self, Mode},
};
use serde_json::{Value, json};
use std::rc::Rc;
use web_sys::Element;

#[derive(Clone)]
enum Step {
    Overview,
    Projects(Value),
    MigrationReview(Value),
    SampleTable(Value),
    SampleReview { request: Value, draft: Value },
    Functions,
    FunctionReview(Value),
}

pub(crate) struct Panel {
    project: String,
    config: Value,
    step: Step,
}

pub async fn open() -> Result {
    let project = crate::project_id()?;
    let config = project_get(&project, "supabase").await?;
    if crate::current(&project) {
        show(project, config, Step::Overview);
    }
    Ok(())
}

fn action_form(action: &str, content: &str, label: &str) -> String {
    form(
        &format!(r#"<input type="hidden" name="action" value="{action}">{content}"#),
        &submit(label),
    )
}

fn overview(config: &Value) -> String {
    let installed = config["cli"] == true;
    let target = config["targetLabel"]
        .as_str()
        .unwrap_or("Choose a database target.");
    let port = config["target"]["port"]
        .as_u64()
        .unwrap_or(54322)
        .to_string();
    let target_form = action_form(
        "choose-local",
        &field(
            "port",
            "Local PostgreSQL port",
            &port,
            r#"type="number" min="1" max="65535" required"#,
            "Use the local Supabase database with the default postgres credentials.",
        ),
        "Use local database",
    );
    let cloud = if installed {
        action_form(
            "projects",
            r#"<p class="dialog-help">Load the projects available to your signed-in Supabase CLI.</p>"#,
            "Load cloud projects",
        )
    } else {
        format!(
            r#"<p class="dialog-help">Install {} version 3.4 or newer on PATH to run database commands.</p>"#,
            external(
                "https://supabase.com/docs/guides/local-development/cli/getting-started",
                "Supabase CLI"
            )
        )
    };
    let migrations = items(&config["migrations"]);
    let files: String = migrations.iter().filter_map(Value::as_str).map(|path| {
        let name = h(dom::basename(path));
        format!(r#"<div class="dialog-item"><code class="ellipsis">{name}</code><button type="button" class="button outline small" data-dialog-action="migration-edit" data-path="{}" aria-label="Edit {name}">Edit</button></div>"#,h(path))
    }).collect();
    let files = if files.is_empty() {
        r#"<p class="dialog-help">Add SQL migrations for your tables, indexes and policies.</p>"#
            .into()
    } else {
        format!(r#"<div class="dialog-list">{files}</div>"#)
    };
    let create = action_form(
        "new-migration",
        &field(
            "name",
            "Migration name",
            "",
            r#"required maxlength="60" placeholder="Create tasks""#,
            "",
        ),
        "New migration",
    );
    let database_ready = installed && config["target"].is_object();
    let preview = if database_ready && !migrations.is_empty() {
        action_form("preview-migrations", "", "Preview pending migrations")
    } else {
        String::new()
    };
    let samples = if database_ready {
        action_form("sample-tables", "", "Create sample data")
    } else {
        String::new()
    };
    format!(
        r#"<div class="form"><div><strong>Database target</strong><p class="dialog-help">{}</p></div>
        <details{}><summary>Choose database</summary>{target_form}{cloud}</details>
        <div><strong>SQL migrations</strong>{files}</div>{create}{preview}{samples}
        <div class="form-footer">{}{}</div></div>"#,
        h(target),
        if config["target"].is_null() {
            " open"
        } else {
            ""
        },
        button("edge-functions", "Edge Functions", "", "outline"),
        button("client-back", "App connection", "", "outline"),
    )
}

fn functions(config: &Value) -> String {
    let deploy = config["cli"] == true && config["target"]["mode"] == "cloud";
    let list: String = items(&config["functions"])
        .iter().filter_map(Value::as_str).map(|name| {
            let escaped = h(name);
            let review = if deploy {
                action_form("preview-function",
                    &format!(r#"<input type="hidden" name="name" value="{escaped}">"#),
                    "Review deployment")
            } else {
                String::new()
            };
            format!(r#"<div class="dialog-item"><strong>{escaped}</strong><button type="button" class="button outline small" data-dialog-action="function-edit" data-name="{escaped}" aria-label="Edit {escaped}">Edit</button>{review}</div>"#)
        }).collect();
    let create = action_form(
        "create-function",
        &field(
            "name",
            "Function name",
            "",
            r#"required maxlength="63" placeholder="hello-world""#,
            "",
        ),
        "New function",
    );
    let secrets = if deploy {
        action_form(
            "set-secret",
            &format!(
                r#"<div><strong>Edge Function secret</strong></div>{}{}"#,
                field(
                    "secretName",
                    "Secret name",
                    "",
                    r#"required autocomplete="off" placeholder="SERVICE_API_KEY""#,
                    ""
                ),
                field(
                    "secretValue",
                    "Secret value",
                    "",
                    r#"type="password" required autocomplete="new-password""#,
                    ""
                ),
            ),
            "Set secret",
        )
    } else {
        r#"<p class="dialog-help">Select a cloud project to deploy a function or set an environment secret.</p>"#.into()
    };
    format!(r#"<div class="form"><div class="dialog-list">{list}</div>{create}{secrets}</div>"#)
}

fn show(project: String, config: Value, step: Step) {
    let target = string(&config["targetLabel"]);
    let (title, subtitle, body) = match &step {
        Step::Overview => ("Supabase database tools", "", overview(&config)),
        Step::Projects(result) => {
            let options: String = items(&result["projects"])
                .iter()
                .map(|item| {
                    let reference = string(&item["reference"]);
                    let organization = string(&item["organization"]);
                    let name = item["name"].as_str().unwrap_or(reference);
                    format!(
                        r#"<option value="{}">{} · {} · {}</option>"#,
                        h(reference),
                        h(name),
                        h(organization),
                        h(reference)
                    )
                })
                .collect();
            let body = if options.is_empty() {
                r#"<p class="dialog-help">No projects are available to your Supabase CLI account.</p>"#.into()
            } else {
                action_form(
                    "choose-cloud",
                    &format!(
                        r#"<label class="form-field"><span>Supabase project</span><select name="reference" required>{options}</select></label>"#
                    ),
                    "Use cloud project",
                )
            };
            ("Choose Supabase project", "", body)
        }
        Step::MigrationReview(result) => (
            "Review migrations",
            target,
            action_form(
                "apply-migrations",
                &code(string(&result["plan"])),
                "Apply pending migrations",
            ),
        ),
        Step::SampleTable(result) => {
            let options: String = items(&result["tables"])
                .iter()
                .map(|item| {
                    let name = h(string(&item["name"]));
                    format!(r#"<option value="{name}">{name}</option>"#)
                })
                .collect();
            let body = if options.is_empty() {
                r#"<p class="dialog-help">Apply a migration that creates an app table in the public schema first.</p>"#.into()
            } else {
                let count = field(
                    "count",
                    "Sample rows",
                    "3",
                    r#"type="number" min="1" max="20" required"#,
                    "",
                );
                let email = field(
                    "email",
                    "Test account email",
                    "",
                    r#"type="email" maxlength="320" autocomplete="off""#,
                    "Optional. Use an existing Supabase Auth account to fill a foreign key to auth.users.",
                );
                action_form(
                    "preview-sample",
                    &format!(
                        r#"<label class="form-field"><span>Table</span><select name="table" required>{options}</select></label>{count}{email}"#
                    ),
                    "Preview sample SQL",
                )
            };
            ("Create sample data", target, body)
        }
        Step::SampleReview { draft, .. } => (
            "Review sample rows",
            target,
            action_form(
                "insert-sample",
                &code(string(&draft["sql"])),
                "Insert sample rows",
            ),
        ),
        Step::Functions => ("Edge Functions", target, functions(&config)),
        Step::FunctionReview(result) => {
            let included = items(&result["files"])
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n");
            let body = format!(
                r#"<p class="dialog-help">Deploy <strong>{}</strong> with the reviewed files.</p>{}"#,
                h(string(&result["name"])),
                code(&included)
            );
            (
                "Review Edge deployment",
                target,
                action_form("deploy-function", &body, "Deploy function"),
            )
        }
    };
    let back = if matches!(step, Step::Overview) {
        String::new()
    } else if matches!(step, Step::FunctionReview(_)) {
        format!(
            r#"<div class="form-footer">{}</div>"#,
            button("edge-functions", "Edge Functions", "", "outline")
        )
    } else {
        format!(
            r#"<div class="form-footer">{}</div>"#,
            button("database-back", "Database tools", "", "outline")
        )
    };
    dialogs::open(
        View::SupabaseAdmin {
            panel: Rc::new(Panel {
                project,
                config: config.clone(),
                step,
            }),
        },
        title,
        subtitle,
        body + &back,
    );
}

pub(crate) async fn act(panel: &Panel, version: u64, action: &str, element: &Element) -> Result {
    if !crate::current(&panel.project) || !current_view(version) {
        return Ok(());
    }
    match action {
        "database-back" => open().await?,
        "client-back" => dialogs::backends("supabase").await?,
        "edge-functions" => show(panel.project.clone(), panel.config.clone(), Step::Functions),
        "function-edit" => {
            if let Some(name) = element.get_attribute("data-name").filter(|name| {
                items(&panel.config["functions"])
                    .iter()
                    .any(|function| function == name)
            }) {
                close_current(version);
                crate::select(format!("supabase/functions/{name}/index.ts"), Mode::Code).await?;
            }
        }
        "migration-edit" => {
            if let Some(path) = element.get_attribute("data-path").filter(|path| {
                items(&panel.config["migrations"])
                    .iter()
                    .any(|file| file == path)
            }) {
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
    if matches!(action.as_str(), "preview-migrations" | "apply-migrations")
        && state::read(|state| {
            state
                .drafts
                .keys()
                .any(|(id, path)| id == project && path.starts_with("supabase/migrations/"))
        })
    {
        return Err(Error::new(
            "Save your SQL drafts before previewing or applying migrations.",
        ));
    }
    if let Step::MigrationReview(review) = &panel.step
        && action == "apply-migrations"
    {
        input["review"] = review["review"].clone();
    }
    if let Step::SampleReview { request, draft } = &panel.step
        && action == "insert-sample"
    {
        input = request.clone();
        input["action"] = json!(action);
        input["batch"] = draft["batch"].clone();
        input["review"] = draft["review"].clone();
    }
    if let Step::FunctionReview(review) = &panel.step
        && action == "deploy-function"
    {
        input["name"] = review["name"].clone();
        input["review"] = review["review"].clone();
    }
    if matches!(action.as_str(), "preview-function" | "deploy-function") {
        let folder = format!("supabase/functions/{}/", string(&input["name"]));
        if state::read(|state| {
            state.drafts.keys().any(|(id, path)| {
                id == project
                    && (path.starts_with(&folder)
                        || path.starts_with("supabase/functions/_shared/")
                        || matches!(
                            path.as_str(),
                            "supabase/functions/deno.json"
                                | "supabase/functions/deno.jsonc"
                                | "supabase/functions/deno.lock"
                                | "supabase/functions/import_map.json"
                        ))
            })
        }) {
            return Err(Error::new(
                "Save the function source drafts before reviewing deployment.",
            ));
        }
    }
    input["target"] = panel.config["target"].clone();
    let job = project_post(project, "supabase", input.clone()).await?;
    crate::track(&job, false);
    let result = crate::wait_job(job).await?;
    if !crate::current(project) || !current_view(version) {
        return Ok(());
    }
    let step = match action.as_str() {
        "choose-local" | "choose-cloud" => {
            show(project.clone(), result, Step::Overview);
            return Ok(());
        }
        "new-migration" | "create-function" => {
            crate::refresh_tree(project).await?;
            if current_view(version) && crate::current(project) {
                close_current(version);
                crate::select(string(&result["path"]).into(), Mode::Code).await?;
            }
            return Ok(());
        }
        "projects" => Step::Projects(result),
        "preview-migrations" => Step::MigrationReview(result),
        "sample-tables" => Step::SampleTable(result),
        "preview-sample" => Step::SampleReview {
            request: input,
            draft: result,
        },
        "preview-function" => Step::FunctionReview(result),
        "deploy-function" => {
            toast(&format!("Deployed {}", string(&result["name"])), false);
            Step::Functions
        }
        "set-secret" => {
            toast(&format!("Set {}", string(&result["name"])), false);
            Step::Functions
        }
        "apply-migrations" => {
            toast("Migrations applied", false);
            Step::Overview
        }
        "insert-sample" => {
            toast(
                &format!("Inserted {} sample rows", result["inserted"]),
                false,
            );
            Step::Overview
        }
        _ => return Ok(()),
    };
    show(project.clone(), panel.config.clone(), step);
    Ok(())
}
