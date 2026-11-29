use super::*;
use crate::{
    dialogs::{self, View},
    dom::Error,
};
use std::rc::Rc;

pub(crate) struct Results {
    document: Document,
    locations: Vec<Value>,
}

pub(super) fn show(document: Document, result: Value) {
    let mut locations = items(&result["locations"]).to_vec();
    locations.sort_by(|left, right| {
        string(&left["path"])
            .cmp(string(&right["path"]))
            .then_with(|| left["offset"].as_u64().cmp(&right["offset"].as_u64()))
    });
    locations
        .dedup_by(|left, right| left["path"] == right["path"] && left["offset"] == right["offset"]);
    let body = if locations.is_empty() {
        r#"<p class="dialog-help">No references found in the project.</p>"#.into()
    } else {
        let entries = locations.iter().enumerate().map(|(index, location)| {
            let path = h(string(&location["path"]));
            let line = location["line"].as_u64().unwrap_or(1);
            let column = location["column"].as_u64().unwrap_or(1);
            format!(
                r#"<button class="button outline" type="button" data-dialog-action="dart-reference-{index}"><span class="mono">{path}:{line}:{column}</span></button>"#
            )
        }).collect::<String>();
        format!(r#"<div class="form">{entries}</div>"#)
    };
    let count = locations.len();
    let subtitle = if result["truncated"] == true {
        format!("Showing {count} project references. More results may be available.")
    } else if count == 1 {
        "1 project reference".into()
    } else {
        format!("{count} project references")
    };
    dialogs::open(
        View::DartReferences {
            results: Rc::new(Results {
                document,
                locations,
            }),
        },
        "Dart references",
        &subtitle,
        body,
    );
}

pub(crate) async fn jump(results: &Results, version: u64, action: &str) -> Result {
    let Some(location) = action
        .strip_prefix("dart-reference-")
        .and_then(|index| index.parse::<usize>().ok())
        .and_then(|index| results.locations.get(index))
    else {
        return Ok(());
    };
    let document = &results.document;
    if !document.still_current(false) || !dialogs::current_view(version) {
        return Err(Error::new("The editor changed. Find references again."));
    }
    let path = string(&location["path"]);
    if path != document.path {
        if state::read(|state| state.drafts.contains_key(&state.draft_key(path))) {
            return Err(Error::new(
                "Save the destination file's draft before opening this reference.",
            ));
        }
        let saved =
            dom::project_get(&document.project, &format!("file{}", dom::path_query(path))).await?;
        if saved["revision"] != location["revision"]
            || !document.still_current(false)
            || !dialogs::current_view(version)
        {
            return Err(Error::new("The source changed. Find references again."));
        }
        dialogs::close_current(version);
        crate::select(path.into(), crate::code_mode()).await?;
    } else {
        dialogs::close_current(version);
    }
    if state::read(|state| {
        state.project_id() == document.project
            && state.file == path
            && (path == document.path || state.source["revision"] == location["revision"])
    }) {
        crate::editor::go_to(
            location["line"].as_u64().unwrap_or(1),
            location["offset"].as_u64().unwrap_or(0) as u32,
        );
    }
    Ok(())
}
