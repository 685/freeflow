use crate::{
    dialogs::{self, View},
    dom::{self, Error, Result, escape as h, id, project_get, project_post, string},
    state,
};
use gloo_timers::future::TimeoutFuture;
use serde_json::{Value, json};
use wasm_bindgen::JsCast;
use web_sys::HtmlTextAreaElement;

pub fn initialize() {
    dom::listen(&id("pair"), "click", |_| {
        dom::spawn(async {
            let project = crate::project_id()?;
            let data = project_get(&project, "pair").await?;
            show(&project, data)
        })
    });
}
fn check(path: &str) -> Result {
    if state::read(|s| s.drafts.contains_key(&s.draft_key(path))) {
        return Err(Error::new("Save or discard this file’s local draft first."));
    }
    Ok(())
}
fn show(project: &str, mut data: Value) -> Result {
    if !state::read(|s| s.project_id() == project) {
        return Ok(());
    }
    let body = if let Some(url) = data["url"].as_str() {
        let url = h(url);
        format!(
            r#"<div class="form"><p>Everyone with this link can edit this draft for up to two hours. Closing this dialog keeps sharing active.</p>
        <a href="{url}" class="phone-link" target="_blank" rel="noopener noreferrer">Open collaborative editor ↗</a>
        <div>{}</div>
        <label class="form-field"><span>Review version {} before saving. Only run code you trust.</span><textarea rows="14" readonly spellcheck="false" id="pair-review">{}</textarea></label>
        <div class="form-error" role="alert"></div><div class="form-footer">{}{}{}</div></div>"#,
            dialogs::button("pair-copy", "Copy invitation", "", "outline"),
            data["version"],
            h(string(&data["text"])),
            dialogs::button("pair-refresh", "Refresh review", "", "outline"),
            dialogs::button("stop", "Discard & stop", "", "soft"),
            dialogs::button("apply", "Save & stop", "", "primary")
        )
    } else {
        let (path, revision) =
            state::read(|s| (s.current_file().to_owned(), s.source["revision"].clone()));
        if !path.starts_with("lib/") || !path.ends_with(".dart") {
            return Err(Error::new("Open a Dart file in lib to start a session."));
        }
        if revision.is_null() {
            return Err(Error::new("Wait for the Dart file to finish loading."));
        }
        check(&path)?;
        data["path"] = json!(path);
        data["revision"] = revision;
        format!(
            r#"<div class="form"><p>Share a copy of this saved file for live editing. Anyone with the link can read and change the draft. Only you can save it to the project.</p><p>Use a trusted private network. Traffic is unencrypted. Check the file for secrets first. The session expires after two hours.</p><label class="form-field"><span>Computer’s local IPv4 address</span><input id="pair-address" value="{}"></label><div class="form-error" role="alert"></div><div class="form-footer">{}</div></div>"#,
            h(string(&data["address"])),
            dialogs::button("start", "Share this file", "", "primary")
        )
    };
    let path = string(&data["path"]).to_owned();
    dialogs::open(
        View::Pair {
            project: project.into(),
            data,
        },
        "Pair",
        &path,
        body,
    );
    Ok(())
}
pub async fn act(project: &str, data: &Value, version: u64, action: &str) -> Result {
    let path = string(&data["path"]);
    let next = match action {
        "pair-copy" => return dialogs::copy(string(&data["url"]), "Invitation").await,
        "pair-refresh" => project_get(project, "pair").await?,
        "start" => {
            check(path)?;
            project_post(project,"pair",json!({"action":"start","path":path,"revision":data["revision"],"address":dom::value(&id("pair-address"))})).await?
        }
        "apply" | "stop" => {
            if action == "apply" {
                check(path)?
            }
            project_post(
                project,
                "pair",
                json!({"action":action,"url":data["url"],"version":data["version"]}),
            )
            .await?;
            dialogs::close_current(version);
            if action == "apply"
                && state::read(|s| s.project_id() == project && s.current_file() == path)
            {
                crate::load_file(path, true).await?
            }
            dom::toast(
                if action == "apply" {
                    "Session saved and closed"
                } else {
                    "Session discarded"
                },
                false,
            );
            return Ok(());
        }
        _ => return Ok(()),
    };
    if dialogs::current_view(version) {
        show(project, next)?
    }
    Ok(())
}

// The invitation opens a separate origin with no workbench API.
pub fn join() {
    let key = dom::win().location().hash().unwrap_or_default();
    let Some(key) = key.strip_prefix('#').filter(|key| key.len() == 64) else {
        dom::text("pair-status", "Open the full invitation link.");
        return;
    };
    dom::attr(
        &dom::find("meta[name=freeflow-token]").unwrap(),
        "content",
        key,
    );
    for button in ["pair-local", "pair-remote"] {
        dom::listen(&id(button), "click", move |_| {
            if button == "pair-remote" {
                area("pair-draft").set_value(&area("pair-other").value())
            }
            dom::hidden("pair-other", true);
            dom::hidden("pair-conflict", true);
        })
    }
    dom::listen(&id("pair-draft"), "input", |_| {
        dom::text("pair-status", "Unsynced changes")
    });
    wasm_bindgen_futures::spawn_local(sync());
}
fn area(name: &str) -> HtmlTextAreaElement {
    id(name).unchecked_into()
}
fn update(editor: &HtmlTextAreaElement, text: &str) {
    let current = editor.value();
    if current == text {
        return;
    }
    let (a, b, replacement) = change(&current, text);
    let pos = |n: usize| current[..n].encode_utf16().count() as u32;
    let _ =
        editor.set_range_text_with_start_and_end_and_mode(replacement, pos(a), pos(b), "preserve");
}
async fn sync() {
    let client = format!("{}-{}", js_sys::Date::now(), js_sys::Math::random());
    let editor = area("pair-draft");
    let mut base = String::new();
    let mut version = 0;
    loop {
        let sent = editor.value();
        let mut input = json!({"version":version,"client":client});
        if version > 0 && sent != base {
            input["text"] = json!(sent)
        }
        let response = match dom::post("/sync", input).await {
            Ok(data) => data,
            Err(error) => {
                dom::text(
                    "pair-status",
                    if error.status > 0 {
                        &error.message
                    } else {
                        "Disconnected. Copy unsynced text before leaving."
                    },
                );
                TimeoutFuture::new(2000).await;
                continue;
            }
        };
        let local = editor.value();
        if response["accepted"] == true {
            base = sent;
        } else {
            let remote = string(&response["text"]);
            if let Some(text) = merge(&base, &local, remote) {
                update(&editor, &text);
            } else {
                area("pair-other").set_value(remote);
                dom::hidden("pair-other", false);
                dom::hidden("pair-conflict", false);
                dom::text("pair-status", "Resolve conflict");
                while !id("pair-conflict").hidden() {
                    TimeoutFuture::new(120).await
                }
            }
            base = remote.to_owned();
        }
        editor.set_disabled(false);
        version = response["version"].as_u64().unwrap_or_default();
        dom::text("pair-path", string(&response["path"]));
        let status = if editor.value() == base {
            "Synced"
        } else {
            "Syncing…"
        };
        dom::text(
            "pair-status",
            &format!("{} online · v{version} · {status}", response["editors"]),
        );
        TimeoutFuture::new(350).await;
    }
}

#[path = "../../src/pair_merge.rs"]
mod merge_text;
use merge_text::{change, merge};
