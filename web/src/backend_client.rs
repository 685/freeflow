use crate::{
    dialogs::{self, View, form, submit},
    dom::{Error, Result, string},
    state,
};
use serde_json::Value;

pub(crate) fn open(project: String, provider: String) {
    let name = if provider == "firebase" {
        "Firebase"
    } else {
        "Supabase"
    };
    dialogs::open(
        View::BackendClient { project, provider },
        &format!("Generate {name} integration"),
        "",
        form(
            r#"<label class="form-field"><span>App data and sign-in requirements</span><textarea name="requirements" rows="5" maxlength="6000" placeholder="Describe the data and sign-in flow your app needs"></textarea></label><p class="dialog-help">Review the instructions in Agent before sending.</p>"#,
            &submit("Prepare with Agent"),
        ),
    );
}

pub(crate) async fn prepare(project: &str, provider: &str, version: u64, input: &Value) -> Result {
    if !crate::current(project) || !dialogs::current_view(version) {
        return Ok(());
    }
    if state::read(|state| state.agent_posting || !state.agent_job.is_null()) {
        return Err(Error::new(
            "Wait for the Agent to finish before preparing the integration.",
        ));
    }
    let instructions = if provider == "firebase" {
        "Integrate the configured Firebase backend into this Flutter app. Add user-appropriate Firebase Auth sign-in, registration, sign-out and an authentication gate, along with typed Firestore models and services. Connect the existing screens to live data. Use saved firebase.json, Firestore rules, indexes and lib/freeflow_firestore_schema.dart if present. Add any missing schema files, rules and indexes according to the collections needed. Keep rules limited to each authenticated user's documents or the explicitly requested sharing model."
    } else {
        "Integrate the configured Supabase backend into this Flutter app. Add user-appropriate Supabase Auth sign-in, registration, sign-out and an authentication gate, along with typed models and services. Connect the existing screens to live data. Use the existing database model and migrations when available. Create versioned SQL in supabase/migrations for missing tables and owner-scoped row-level security policies."
    };
    let requirements = string(&input["requirements"]).trim();
    let mut prompt = format!(
        "{instructions}\n\nPreserve the existing design and navigation where possible. Keep initialization in FreeflowBackends.initialize and preserve its current project configuration. Leave infrastructure changes in editable files for review. Work with the saved project sources and summarize the workflow to test."
    );
    if !requirements.is_empty() {
        prompt.push_str("\n\nApp requirements\n");
        prompt.push_str(requirements);
    }
    dialogs::close_current(version);
    crate::agent_panel::prepare(&prompt).await
}
