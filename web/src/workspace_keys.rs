use crate::{
    dialogs::{self, View},
    dom::{self, all, closest, escape as h, id},
    state::{self, Mode},
};
use wasm_bindgen::JsCast;
use web_sys::{HtmlElement, KeyboardEvent, PointerEvent};

const COMMANDS: &[(&str, &str, &str)] = &[
    ("reset", "Reset panel widths", "Alt+0"),
    ("explorer", "Toggle explorer", "Alt+2"),
    ("properties", "Toggle properties", "Alt+3"),
    ("agent", "Toggle Agent", "Alt+4"),
    ("next", "Next workspace view", "Alt+Page Down"),
    ("previous", "Previous workspace view", "Alt+Page Up"),
    ("split", "Toggle split view", "Alt+S"),
    ("inspect", "Toggle widget inspection", "Alt+Shift+I"),
    ("prompt", "Quick prompt", "Ctrl/⌘+K"),
    ("brightness", "Toggle workbench brightness", "Alt+Shift+B"),
    ("help", "Keyboard shortcuts", "Alt+/"),
    ("feedback", "Project feedback", "Alt+Shift+F"),
];

fn workbench() -> HtmlElement {
    dom::find(".workbench").expect("workbench").unchecked_into()
}

fn panel(right: bool) -> HtmlElement {
    let selector = if right { ".right-pane" } else { ".left-pane" };
    dom::find(selector)
        .expect("workspace panel")
        .unchecked_into()
}

fn overlay(right: bool) -> bool {
    dom::doc()
        .document_element()
        .is_some_and(|root| root.client_width() <= if right { 850 } else { 610 })
}

fn set_panel(right: bool, visible: bool) {
    let workbench = workbench();
    let names = if right {
        ("show-inspector", "hide-inspector", "mobile-inspector")
    } else {
        ("show-explorer", "hide-explorer", "mobile-explorer")
    };
    if overlay(right) {
        dom::toggle(&workbench, names.0, visible);
    } else {
        dom::toggle(&workbench, names.1, !visible);
    }
    dom::attr(
        &id(names.2),
        "aria-pressed",
        if visible { "true" } else { "false" },
    );
    update_dividers();
}

pub fn show_agent() {
    set_panel(true, true);
    dom::toggle(&workbench(), "show-inspector", true);
}

fn toggle_panel(right: bool) {
    let visible = panel(right).offset_width() > 0;
    if right && state::read(|state| state.agent_open) {
        crate::agent_panel::close();
        set_panel(true, true);
    } else {
        set_panel(right, !visible);
    }
}

fn set_brightness(light: bool) {
    if let Some(root) = dom::doc().document_element() {
        dom::attr(
            &root,
            "data-workbench-theme",
            if light { "light" } else { "dark" },
        );
    }
    if let Ok(Some(storage)) = dom::win().local_storage() {
        let _ = storage.set_item(
            "freeflow-workbench-theme",
            if light { "light" } else { "dark" },
        );
    }
}

pub fn help() {
    let mut rows = COMMANDS
        .iter()
        .map(|(_, label, keys)| (*label, *keys))
        .collect::<Vec<_>>();
    rows.extend([
        ("Find files and commands", "Ctrl/⌘+P"),
        ("Save current file", "Ctrl/⌘+S"),
        ("Undo / redo", "Ctrl/⌘+Z / Ctrl/⌘+Shift+Z"),
        ("Copy / cut / paste widget", "Ctrl/⌘+C / X / V"),
        ("Duplicate widget", "Ctrl/⌘+D"),
        (
            "Expand or select child / collapse or select parent",
            "→ / ←",
        ),
        ("Next / previous visible node", "↓ / ↑"),
        ("Next / previous sibling", "Ctrl/⌘+↓ / Ctrl/⌘+↑"),
        ("Resize a focused panel divider", "← / →"),
    ]);
    let body = rows
        .into_iter()
        .map(|(label, keys)| {
            format!(
                "<div><dt>{}</dt><dd><kbd>{}</kbd></dd></div>",
                h(label),
                h(keys)
            )
        })
        .collect::<String>();
    dialogs::open(
        View::Shortcuts,
        "Keyboard shortcuts",
        "",
        format!("<dl class=\"shortcut-list\">{body}</dl>"),
    );
}

pub fn command_results(term: &str, commands_only: bool) -> String {
    if term.is_empty() && !commands_only {
        return String::new();
    }
    COMMANDS.iter()
        .filter(|(_, label, _)| label.to_lowercase().contains(term))
        .map(|(action, label, keys)| format!(
            r#"<button type="button" class="button soft quick-command" data-dialog-action="workspace-{action}">{}<kbd>{}</kbd></button>"#,
            h(label), h(keys),
        ))
        .collect()
}

fn change_view(action: &str) {
    let (mode, inspecting, ready, generation) = state::read(|state| {
        (
            state.mode,
            state.inspecting,
            state.inspect_ready,
            state.generation,
        )
    });
    let (next, inspect) = match (action, mode, inspecting) {
        ("split", Mode::Split, _) => (Mode::Design, false),
        ("split", _, _) => (Mode::Split, inspecting),
        ("inspect", mode, inspecting) if mode.shows_preview() && ready => (mode, !inspecting),
        ("inspect", _, _) => return,
        ("next", Mode::Design, false) if ready => (Mode::Design, true),
        ("next", Mode::Design, _) | ("previous", Mode::Design, false) => (Mode::Code, false),
        ("previous", Mode::Code, _) if ready => (Mode::Design, true),
        _ => (Mode::Design, false),
    };
    if mode == next {
        if inspect != inspecting {
            id("inspect-preview").click();
        }
        return;
    }
    if inspecting && !inspect {
        id("inspect-preview").click();
    }
    if let Some(button) = dom::find(&format!("[data-mode={}]", next.name())) {
        let _ = button.unchecked_ref::<HtmlElement>().focus();
    }
    let file = state::read(|state| {
        if next == Mode::Design {
            state.last_dart.clone()
        } else {
            state.file.clone()
        }
    });
    dom::spawn(async move {
        crate::select(file, next).await?;
        if inspect
            && state::read(|state| {
                state.generation == generation && state.mode == next && !state.inspecting
            })
        {
            id("inspect-preview").click();
        }
        Ok(())
    });
}

pub fn execute(action: &str) {
    let open = state::read(|state| !state.project.is_null());
    match action {
        "reset" => {
            for name in ["--left-width", "--right-width"] {
                let _ = workbench().style().remove_property(name);
            }
            update_dividers();
        }
        "explorer" => toggle_panel(false),
        "properties" => toggle_panel(true),
        "agent" if open => id("agent").click(),
        "next" | "previous" | "split" | "inspect" if open => change_view(action),
        "prompt" if open => {
            if state::read(|state| state.widgets && state.widget().is_some() && state.mode.shows_preview()) {
                dom::spawn(crate::agent_panel::prompt_edit());
            } else {
                dom::spawn(crate::agent_panel::focus_prompt());
            }
        }
        "brightness" => {
            let light = dom::doc().document_element().is_some_and(|root| {
                root.get_attribute("data-workbench-theme").as_deref() == Some("light")
            });
            set_brightness(!light);
        }
        "help" => help(),
        "feedback" => dialogs::open(
            View::Shortcuts,
            "Project feedback",
            "",
            r#"<a href="https://github.com/685/freeflow/issues" target="_blank" rel="noopener noreferrer">Open Freeflow issues on GitHub</a>"#.into(),
        ),
        _ => {}
    }
}

fn alt_action(code: &str, shift: bool) -> Option<&'static str> {
    match (code, shift) {
        ("Digit0", false) => Some("reset"),
        ("Digit2", false) => Some("explorer"),
        ("Digit3", false) => Some("properties"),
        ("Digit4", false) => Some("agent"),
        ("PageDown", false) => Some("next"),
        ("PageUp", false) => Some("previous"),
        ("KeyS", false) => Some("split"),
        ("KeyI", true) => Some("inspect"),
        ("KeyB", true) => Some("brightness"),
        ("KeyF", true) => Some("feedback"),
        ("Slash", false) => Some("help"),
        _ => None,
    }
}

pub fn from_preview(code: &str, shift: bool) {
    if !id("modal").has_attribute("open")
        && let Some(action) = alt_action(code, shift)
    {
        execute(action);
    }
}

fn tree_key(key: &KeyboardEvent) {
    let Some(row) = closest(key, "[data-widget-depth]") else {
        return;
    };
    let command = key.ctrl_key() || key.meta_key();
    let direction = key.key();
    if key.alt_key()
        || key.shift_key()
        || !matches!(
            direction.as_str(),
            "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown"
        )
        || command && !matches!(direction.as_str(), "ArrowUp" | "ArrowDown")
    {
        return;
    }
    let rows = all("#explorer-tree [data-widget-depth]");
    let Some(index) = rows.iter().position(|node| *node == row) else {
        return;
    };
    let depth = |node: &web_sys::Element| {
        node.get_attribute("data-widget-depth")
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or_default()
    };
    let level = depth(&row);
    let expanded = row.get_attribute("aria-expanded");
    key.prevent_default();
    if matches!(
        (direction.as_str(), expanded.as_deref()),
        ("ArrowLeft", Some("true")) | ("ArrowRight", Some("false"))
    ) {
        if let Some(chevron) = row.query_selector("[data-collapse]").ok().flatten() {
            chevron.unchecked_ref::<HtmlElement>().click();
            focus_same_row(&row);
        }
        return;
    }
    let next = match direction.as_str() {
        "ArrowRight" => rows.get(index + 1).filter(|node| depth(node) > level),
        "ArrowLeft" => rows[..index].iter().rev().find(|node| depth(node) < level),
        "ArrowUp" if command => rows[..index]
            .iter()
            .rev()
            .find(|node| depth(node) <= level)
            .filter(|node| depth(node) == level),
        "ArrowDown" if command => rows[index + 1..]
            .iter()
            .find(|node| depth(node) <= level)
            .filter(|node| depth(node) == level),
        "ArrowUp" => index.checked_sub(1).and_then(|previous| rows.get(previous)),
        _ => rows.get(index + 1),
    };
    if let Some(next) = next {
        next.unchecked_ref::<HtmlElement>().click();
    }
}

fn focus_same_row(row: &web_sys::Element) {
    for attribute in ["data-widget", "data-rendered-widget"] {
        if let Some(value) = row.get_attribute(attribute)
            && let Some(node) = dom::find(&format!(r#"#explorer-tree [{attribute}="{value}"]"#))
        {
            let _ = node.unchecked_ref::<HtmlElement>().focus();
            break;
        }
    }
}

fn divider(right: bool) -> HtmlElement {
    id(if right {
        "resize-inspector"
    } else {
        "resize-explorer"
    })
}

fn update_dividers() {
    for right in [false, true] {
        dom::attr(
            &divider(right),
            "aria-valuenow",
            &panel(right).offset_width().to_string(),
        );
    }
}

fn width(right: bool, size: i32) {
    let property = if right {
        "--right-width"
    } else {
        "--left-width"
    };
    let opposite = if overlay(!right) {
        0
    } else {
        panel(!right).offset_width()
    };
    let max = (workbench().client_width() - opposite - 310).clamp(190, 480);
    let _ = workbench()
        .style()
        .set_property(property, &format!("{}px", size.clamp(190, max)));
    update_dividers();
}

fn resize(right: bool) {
    let divider = divider(right);
    dom::listen(&divider, "pointerdown", move |event| {
        let Ok(event) = event.dyn_into::<PointerEvent>() else {
            return;
        };
        if event.button() == 0 {
            let handle = self::divider(right);
            let _ = handle.set_pointer_capture(event.pointer_id());
            event.prevent_default();
        }
    });
    dom::listen(&divider, "pointermove", move |event| {
        let Ok(event) = event.dyn_into::<PointerEvent>() else {
            return;
        };
        if self::divider(right).has_pointer_capture(event.pointer_id()) {
            let rect = workbench().get_bounding_client_rect();
            let x = f64::from(event.client_x());
            width(
                right,
                if right {
                    rect.right() - x
                } else {
                    x - rect.left()
                } as i32,
            );
        }
    });
    dom::listen(&divider, "keydown", move |event| {
        let Ok(key) = event.dyn_into::<KeyboardEvent>() else {
            return;
        };
        if key.ctrl_key() || key.meta_key() || key.alt_key() {
            return;
        }
        let delta = match (key.key().as_str(), right) {
            ("ArrowLeft", true) | ("ArrowRight", false) => 16,
            ("ArrowRight", true) | ("ArrowLeft", false) => -16,
            _ => return,
        };
        key.prevent_default();
        width(right, panel(right).offset_width() + delta);
    });
}

pub fn initialize() {
    if let Ok(Some(storage)) = dom::win().local_storage()
        && storage
            .get_item("freeflow-workbench-theme")
            .ok()
            .flatten()
            .as_deref()
            == Some("light")
    {
        set_brightness(true);
    }
    for (button, right) in [("mobile-explorer", false), ("mobile-inspector", true)] {
        dom::click(button, move || toggle_panel(right));
        resize(right);
    }
    update_dividers();
    dom::listen(&dom::win(), "resize", |_| update_dividers());
    dom::listen(&id("explorer-tree"), "keydown", |event| {
        if let Ok(key) = event.dyn_into::<KeyboardEvent>() {
            tree_key(&key);
        }
    });
    dom::listen(&dom::doc(), "keydown", |event| {
        let Ok(key) = event.dyn_into::<KeyboardEvent>() else {
            return;
        };
        if key.default_prevented()
            || key.is_composing()
            || key.repeat()
            || id("modal").has_attribute("open")
        {
            return;
        }
        let command = key.ctrl_key() || key.meta_key();
        if key.alt_key() && !command {
            if let Some(action) = alt_action(&key.code(), key.shift_key()) {
                key.prevent_default();
                execute(action);
            }
        } else if command && !key.alt_key() && !key.shift_key() {
            match key.key().to_lowercase().as_str() {
                "s" if state::read(|state| {
                    !state.project.is_null() && state.mode != Mode::Design
                }) =>
                {
                    key.prevent_default();
                    dom::spawn(crate::save_draft());
                }
                "p" if crate::project_id().is_ok() => {
                    key.prevent_default();
                    dialogs::quick_open();
                }
                "k" if crate::project_id().is_ok() && closest(&key, "#agent-prompt").is_none() => {
                    key.prevent_default();
                    execute("prompt");
                }
                _ => {}
            }
        }
    });
}
