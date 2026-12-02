use crate::{
    agent_panel,
    dom::{self, Error, Result, id, string},
    preview_inspector,
    state::{self, State},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use gloo_timers::callback::Timeout;
use serde_json::{Value, json};

#[derive(Default)]
pub struct Capture {
    sequence: u32,
    pending: Option<(u32, Value)>,
    located: Option<LocatedWidget>,
    pub attachment: Option<(Value, Value)>,
}

struct LocatedWidget {
    path: String,
    widget: String,
    revision: Value,
    rendered: String,
}

pub fn locate(state: &mut State, rendered: &str) {
    state.capture.located = (!rendered.is_empty()).then(|| LocatedWidget {
        path: state.file.clone(),
        widget: state.widget.clone(),
        revision: state.visual["revision"].clone(),
        rendered: rendered.to_owned(),
    });
}

pub fn reset(state: &mut State) {
    state.capture.pending = None;
    state.capture.located = None;
}

pub fn clear_attachment(state: &mut State) {
    state.capture.attachment = None;
    state.capture.pending = None;
    controls(state);
}

fn available(state: &State) -> bool {
    state.inspect_ready
        && state.mode.shows_preview()
        && state.capture.pending.is_none()
        && !agent_panel::busy(state)
}

pub fn controls(state: &State) {
    dom::disabled("capture-preview", !available(state));
}

pub fn can_capture_widget(state: &State) -> bool {
    available(state) && state.file.starts_with("lib/") && state.widget().is_some()
}

pub fn start(widget: bool) -> Result {
    let (generation, request) = state::change(|state| {
        if !available(state) {
            return Err(Error::new("Run a Flutter debug preview to capture it."));
        }
        let (target, hint) = if widget {
            let node = state
                .widget()
                .filter(|_| state.file.starts_with("lib/"))
                .ok_or_else(|| Error::new("Select a visible Flutter widget."))?;
            let located = state.capture.located.as_ref().filter(|located| {
                located.path == state.file
                    && located.widget == state.widget
                    && located.revision == state.visual["revision"]
            });
            let hint = json!({
                "path":state.file, "widget":node["id"], "type":node["type"],
                "line":node["line"], "captureRevision":state.visual["revision"]
            });
            let target = json!({
                "path":state.file, "line":node["line"], "column":node["column"],
                "type":string(&node["type"]).split('.').next(),
                "rendered":located.map(|located| &located.rendered)
            });
            (target, hint)
        } else {
            (Value::Null, json!({"path":state.file}))
        };
        preview_inspector::stop(state);
        state.capture.sequence += 1;
        let request = state.capture.sequence;
        state.capture.pending = Some((request, hint));
        preview_inspector::controls(state);
        let body = json!({"request":request.to_string(),"target":target});
        preview_inspector::send(state, &format!("freeflow:capture:{body}"));
        Ok((state.generation, request))
    })?;
    Timeout::new(7000, move || {
        state::change(|state| {
            if state.generation == generation
                && state
                    .capture
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.0 == request)
            {
                state.capture.pending = None;
                controls(state);
                dom::toast("The Flutter preview did not return a screenshot.", true);
            }
        });
    })
    .forget();
    Ok(())
}

pub fn received(message: &Value) {
    let hint = state::change(|state| {
        let request = message["request"].as_str()?.parse::<u32>().ok()?;
        if state.capture.pending.as_ref()?.0 != request {
            return None;
        }
        let (_, hint) = state.capture.pending.take()?;
        controls(state);
        (!agent_panel::busy(state)).then_some(hint)
    });
    let Some(hint) = hint else { return };
    if let Some(error) = message["error"].as_str().filter(|text| text.len() <= 200) {
        dom::toast(error, true);
        return;
    }
    let Some(data) = message["png"].as_str().filter(|value| {
        value.len() <= 910_000
            && STANDARD
                .decode(value)
                .is_ok_and(|bytes| bytes.starts_with(b"\x89PNG\r\n\x1a\n"))
    }) else {
        dom::toast("The Flutter preview returned an invalid screenshot.", true);
        return;
    };
    let name = if hint["widget"].is_string() {
        format!("{} screenshot.png", string(&hint["type"]))
    } else {
        "Flutter preview.png".into()
    };
    agent_panel::attach_capture(json!({"name":name,"mime":"image/png","data":data}), hint);
}

pub fn initialize() {
    dom::click("capture-preview", || {
        if let Err(error) = start(false) {
            dom::toast(&error.message, true);
        }
    });
    dom::listen(&id("widget-menu"), "click", |event| {
        if dom::closest(&event, "[data-widget-capture]").is_some()
            && let Err(error) = start(true)
        {
            dom::toast(&error.message, true);
        }
    });
}
