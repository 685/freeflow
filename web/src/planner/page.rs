use super::{Document, LAYOUT, LINKS, Mode, SUMMARY, Screen, change, source, theme};
use crate::{
    dialogs::{self, View},
    dom::{self, Error, Result, all, closest, escape as h, html, icon, id, string},
    state,
};
use serde_json::Value;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement};

const KINDS: &[(&str, &str)] = &[
    ("header", "Header"),
    ("text", "Text"),
    ("image", "Image"),
    ("search", "Search"),
    ("list", "List"),
    ("card", "Card"),
    ("field", "Input"),
    ("button", "Button"),
    ("tabs", "Tabs"),
];
const LIMIT: usize = 16;

pub struct Context {
    generation: u64,
    snapshot: String,
    index: usize,
}

fn layout<'a>(plan: &'a Document, screen: &Screen<'_>) -> Vec<(&'static str, &'a str)> {
    plan.lines[screen.line + 1..screen.end]
        .iter()
        .filter_map(|line| {
            let (kind, label) = line.strip_prefix(LAYOUT)?.split_once('|')?;
            let kind = KINDS.iter().find(|(value, _)| *value == kind.trim())?.0;
            Some((kind, label.trim()))
        })
        .take(LIMIT)
        .collect()
}

fn defaults<'a>(name: &'a str, summary: &'a str) -> Vec<(&'static str, &'a str)> {
    let mut blocks = vec![("header", name)];
    if !summary.is_empty() {
        blocks.push(("text", summary));
    }
    blocks
}

fn wireframe(blocks: impl IntoIterator<Item = (impl AsRef<str>, impl AsRef<str>)>) -> String {
    blocks
        .into_iter()
        .map(|(kind, text)| {
            let kind = kind.as_ref();
            let symbol = match kind {
                "image" => icon("image", 18),
                "search" => icon("search", 13),
                "list" => icon("layers", 13),
                _ => String::new(),
            };
            format!(
                r#"<span class="plan-block plan-block-{}">{symbol}<span>{}</span></span>"#,
                h(kind),
                h(text.as_ref())
            )
        })
        .collect()
}

pub(super) fn cards(plan: &Document) -> String {
    let screens = plan.screens();
    let style = theme::wire_style(plan);
    screens.iter().enumerate().map(|(index, screen)| {
        let summary = plan.line_value(screen.summary, SUMMARY);
        let mut blocks = layout(plan, screen);
        if blocks.is_empty() {
            blocks = defaults(screen.name, summary);
        }
        let links = plan.line_value(screen.links, LINKS).split(',').map(str::trim)
            .filter(|name| !name.is_empty()).map(|name| {
                if let Some(target) = screens.iter().position(|row| row.name.eq_ignore_ascii_case(name)) {
                    format!(r#"<button type="button" class="button soft small" data-plan-jump="{target}">{}</button>"#, h(name))
                } else {
                    format!(r#"<span class="muted">{}</span>"#, h(name))
                }
            }).collect::<String>();
        let links = if links.is_empty() { links } else {
            format!(r#"<div class="plan-links" aria-label="Opens">{links}</div>"#)
        };
        format!(r#"<article class="plan-screen" data-screen="{index}">
            <div class="inline-actions"><h3>{}</h3><button type="button" class="icon-button" data-plan-remove aria-label="Remove planned screen" title="Remove screen">{}</button></div>
            <button type="button" class="plan-wire" data-plan-edit style="{style}" aria-label="Edit screen {}">{}</button>
            {links}
            <div class="inline-actions plan-screen-actions">
              <label class="check-row"><input type="checkbox" data-plan-field="ready"{}>Ready to build</label>
              <button type="button" class="button outline small" data-plan-edit>Edit screen</button>
            </div>
            </article>"#, h(screen.name), icon("trash", 15), h(screen.name), wireframe(blocks),
            if screen.ready { " checked" } else { "" })
    }).collect()
}

fn block_fields(kind: &str, value: &str) -> String {
    let kinds = KINDS
        .iter()
        .map(|(key, label)| {
            format!(
                r#"<option value="{key}"{}>{label}</option>"#,
                if *key == kind { " selected" } else { "" }
            )
        })
        .collect::<String>();
    format!(
        r#"<div class="plan-block-row" data-plan-block>
        <select aria-label="Element type">{kinds}</select>
        <input aria-label="Element label" maxlength="160" value="{}" placeholder="Element label">
        <div class="inline-actions">
          <button type="button" class="icon-button" data-block-action="up" aria-label="Move element up" title="Move up">↑</button>
          <button type="button" class="icon-button" data-block-action="down" aria-label="Move element down" title="Move down">↓</button>
          <button type="button" class="icon-button" data-block-action="remove" aria-label="Remove element" title="Remove element">{}</button>
        </div></div>"#,
        h(value),
        icon("trash", 14)
    )
}

pub(super) fn open(index: usize) {
    let Some((generation, snapshot)) = state::read(|state| {
        (state.mode == Mode::Plan && !state.source.is_null())
            .then(|| (state.generation, source(state).to_owned()))
    }) else {
        return;
    };
    let plan = Document::from(&snapshot);
    let screens = plan.screens();
    let Some(screen) = screens.get(index) else {
        return;
    };
    let summary = plan.line_value(screen.summary, SUMMARY);
    let links = plan.line_value(screen.links, LINKS);
    let mut blocks = layout(&plan, screen);
    if blocks.is_empty() {
        blocks = defaults(screen.name, summary);
    }
    let style = theme::wire_style(&plan);
    let preview = wireframe(blocks.iter().copied());
    let fields = blocks
        .into_iter()
        .map(|(kind, label)| block_fields(kind, label))
        .collect::<String>();
    let name = h(screen.name);
    let body = format!(
        r#"<form class="form" id="plan-page-form">
        <label class="form-field"><span>Screen name</span><input name="name" value="{name}" maxlength="100" required autofocus></label>
        <label class="form-field"><span>Summary</span><input name="summary" value="{}" maxlength="700" placeholder="Main purpose of the screen"></label>
        <label class="form-field"><span>Opens</span><input name="links" value="{}" maxlength="300" placeholder="Screen names separated by commas"></label>
        <div class="plan-page-layout">
          <div class="form">
            <div id="plan-page-blocks">{fields}</div>
            <button type="button" id="plan-block-add" class="button outline small" data-block-action="add">Add element</button>
          </div>
          <div id="plan-page-preview" class="plan-wire" style="{style}" aria-label="Screen preview">{preview}</div>
        </div>
        <div class="form-error" role="alert"></div>
        <div class="form-footer"><button type="submit" class="button primary">Apply screen</button></div>
        </form>"#,
        h(summary),
        h(links)
    );
    dialogs::open(
        View::PlanPage {
            context: Rc::new(Context {
                generation,
                snapshot,
                index,
            }),
        },
        "Edit planned screen",
        "",
        body,
    );
    refresh();
}

fn fields() -> Vec<(String, String)> {
    all("#plan-page-blocks [data-plan-block]")
        .iter()
        .filter_map(|row| {
            let kind = dom::value(&row.query_selector("select").ok().flatten()?);
            let value = dom::value(&row.query_selector("input").ok().flatten()?);
            KINDS
                .iter()
                .any(|(key, _)| *key == kind)
                .then_some((kind, value))
        })
        .take(LIMIT)
        .collect()
}

fn refresh() {
    let blocks = fields();
    dom::disabled("plan-block-add", blocks.len() >= LIMIT);
    html("plan-page-preview", wireframe(blocks));
}

pub fn apply(context: &Context, version: u64, input: &Value) -> Result {
    if !state::read(|state| {
        state.generation == context.generation
            && state.mode == Mode::Plan
            && source(state) == context.snapshot
    }) {
        return Err(Error::new(
            "The plan changed. Reopen this screen and try again.",
        ));
    }
    let index = context.index;
    let name = string(&input["name"]).trim();
    let plan = Document::from(&context.snapshot);
    if name.is_empty()
        || name.contains(',')
        || plan
            .screens()
            .iter()
            .enumerate()
            .any(|(other, screen)| other != index && screen.name.eq_ignore_ascii_case(name))
    {
        return Err(Error::new("Choose a unique screen name without commas."));
    }
    let blocks = fields();
    change(
        |doc| {
            let previous_name = doc.screens()[index].name.to_owned();
            doc.update(index, "name", name, false);
            doc.update(index, "summary", string(&input["summary"]).trim(), false);
            doc.update(index, "links", string(&input["links"]).trim(), false);
            if previous_name != name {
                let links = doc
                    .screens()
                    .iter()
                    .filter_map(|screen| screen.links)
                    .collect::<Vec<_>>();
                for line in links {
                    if let Some(destinations) = doc.lines[line].strip_prefix(LINKS)
                        && destinations
                            .split(',')
                            .any(|entry| entry.trim().eq_ignore_ascii_case(&previous_name))
                    {
                        let updated = destinations
                            .split(',')
                            .map(|entry| {
                                if entry.trim().eq_ignore_ascii_case(&previous_name) {
                                    name
                                } else {
                                    entry.trim()
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        doc.lines[line] = format!("{LINKS}{updated}");
                    }
                }
            }
            let screen = &doc.screens()[index];
            let layout_lines = (screen.line + 1..screen.end)
                .filter(|line| doc.lines[*line].starts_with(LAYOUT))
                .collect::<Vec<_>>();
            let mut end = screen.end;
            for line in layout_lines.into_iter().rev() {
                doc.lines.remove(line);
                end -= 1;
            }
            doc.lines.splice(
                end..end,
                blocks
                    .into_iter()
                    .map(|(kind, label)| format!("{LAYOUT}{kind} | {}", label.trim())),
            );
        },
        true,
    );
    dialogs::close_current(version);
    Ok(())
}

pub(super) fn initialize() {
    let modal = id("modal-body");
    dom::listen(&modal, "input", |event| {
        if closest(&event, "#plan-page-blocks").is_some() {
            refresh();
        }
    });
    dom::listen(&modal, "click", |event| {
        let Some(button) = closest(&event, "#plan-page-form [data-block-action]") else {
            return;
        };
        let list = id("plan-page-blocks");
        let action = button
            .get_attribute("data-block-action")
            .unwrap_or_default();
        if action == "add" && fields().len() < LIMIT {
            let _ = list.insert_adjacent_html("beforeend", &block_fields("text", ""));
            if let Some(input) = dom::find("#plan-page-blocks [data-plan-block]:last-child input") {
                let _ = input.unchecked_ref::<HtmlElement>().focus();
            }
        } else if let Some(row) = closest(&event, "[data-plan-block]") {
            let sibling = match action.as_str() {
                "up" => row.previous_element_sibling(),
                "down" => row
                    .next_element_sibling()
                    .and_then(|next| next.next_element_sibling()),
                "remove" => {
                    row.remove();
                    refresh();
                    return;
                }
                _ => return,
            };
            if action == "down" || sibling.is_some() {
                let _ = list.insert_before(&row, sibling.as_ref().map(Element::as_ref));
                let _ = button.unchecked_ref::<HtmlElement>().focus();
            }
        }
        refresh();
    });
}
