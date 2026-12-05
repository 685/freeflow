use crate::{
    dialogs::{self, View},
    dom::{self, Error, Result, escape as h, project_get, project_post, string},
    state,
};
use serde_json::{Value, json};

pub async fn open(project: String) -> Result {
    let data = project_get(&project, "app-ai").await?;
    if !crate::current(&project) {
        return Ok(());
    }
    let enabled = data["enabled"] == true;
    let ready = enabled && data["installed"] == true;
    let mut body = dialogs::backend_tabs("app-ai");
    body.push_str(r#"<p class="dialog-help">Try AI features inside your Flutter web preview using the provider configured in Agent settings. Freeflow keeps the provider key on this computer. Published apps need their own AI backend.</p>"#);
    if data["provider"]["configured"] == true {
        body.push_str(&format!(
            r#"<p class="dialog-help">Model <code>{}</code></p>"#,
            h(string(&data["provider"]["model"]))
        ));
        let content = if ready {
            dialogs::form(
                r#"<label class="form-field"><span>What should the AI feature do?</span><textarea name="requirements" rows="4" maxlength="6000" placeholder="Describe the AI feature to build" required></textarea></label>"#,
                &dialogs::submit("Prepare with Agent"),
            )
        } else {
            dialogs::form(
                r#"<p class="dialog-help">Adds the Dart client to this project and enables it in the local web preview.</p>"#,
                &dialogs::submit("Enable App AI"),
            )
        };
        body.push_str(&content);
    } else {
        body.push_str(&dialogs::button(
            "app-ai-provider",
            "Configure AI provider",
            "settings",
            "outline",
        ));
    }
    if enabled {
        body.push_str(&format!(
            r#"<div class="form-footer">{}</div>"#,
            dialogs::button("app-ai-disable", "Disable App AI", "", "soft")
        ));
    }
    dialogs::open(View::AppAi { project, ready }, "Backends", "", body);
    Ok(())
}

pub async fn configure(project: String, version: u64, enabled: bool) -> Result {
    let generation = state::read(|state| state.generation);
    if enabled
        && state::read(|state| {
            ["pubspec.yaml", "lib/freeflow_ai.dart"]
                .iter()
                .any(|path| state.drafts.contains_key(&state.draft_key(path)))
        })
    {
        return Err(Error::new(
            "Save your dependency or AI client draft before enabling App AI.",
        ));
    }
    let job = project_post(&project, "app-ai", json!({"enabled":enabled})).await?;
    crate::wait_job(job).await?;
    if state::read(|state| state.generation == generation) {
        crate::refresh_tree(&project).await?;
        crate::saved_edits::refresh(&project).await?;
        let active = state::read(|state| state.current_file().to_owned());
        if ["pubspec.yaml", "lib/freeflow_ai.dart"].contains(&active.as_str()) {
            crate::load_file(&active, true).await?;
        }
        dom::toast(
            if enabled {
                "App AI ready for web preview"
            } else {
                "App AI disabled"
            },
            false,
        );
        if dialogs::current_view(version) {
            open(project).await?;
        }
    }
    Ok(())
}

pub async fn prepare(version: u64, input: &Value) -> Result {
    let requirements = string(&input["requirements"]).trim();
    if requirements.is_empty() || requirements.chars().count() > 6000 {
        return Err(Error::new(
            "Describe the AI feature in up to 6,000 characters.",
        ));
    }
    if state::read(crate::agent_panel::busy) {
        return Err(Error::new("Wait for the current Agent request to finish."));
    }
    dialogs::close_current(version);
    crate::agent_panel::prepare(&format!(
        "Build this AI feature for the Flutter app. Read lib/freeflow_ai.dart and use FreeflowAi.reply for a single prompt or FreeflowAi.chat for multi-turn text. Check FreeflowAi.available, show loading and retry states, and use the existing design. Keep all model provider credentials out of app source code. The local Freeflow web preview supplies the temporary connection.\n\nApp requirements\n{requirements}"
    )).await
}
