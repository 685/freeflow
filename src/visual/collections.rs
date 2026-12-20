//! A generated list or a collection element is moved as one expression.
//! Pulling a single constructor out of its loop would lose its bindings.
use super::*;

struct Element {
    parent: usize,
    span: Span,
    slot: String,
    whole: bool,
    id: String,
    group: bool,
}
fn elements(source: &str, tokens: &[Token<'_>], nodes: &[Node<'_>]) -> Vec<Element> {
    let roots: HashMap<_, _> = nodes.iter().map(|n| ((n.start, n.close), &n.id)).collect();
    let mut entries = vec![];
    let (mut last, mut offset) = (0, 0);
    for (parent, node) in nodes.iter().enumerate() {
        for (slot, multiple) in node.slots() {
            if !multiple {
                continue;
            }
            let Some(arg) = named(&node.args, slot) else {
                continue;
            };
            let list = list_for(tokens, arg);
            let whole = list.is_none();
            let spans = list.map(|l| l.items).unwrap_or_else(|| {
                vec![Span {
                    first: arg.expression,
                    last: arg.span.last,
                    comma: None,
                }]
            });
            for span in spans {
                let root = (!whole)
                    .then(|| roots.get(&(span.first, span.last)))
                    .flatten();
                let id = root.map(|v| (*v).clone()).unwrap_or_else(|| {
                    let start = tokens[span.first].start;
                    if start < last {
                        last = 0;
                        offset = 0;
                    }
                    offset += source[last..start].encode_utf16().count();
                    last = start;
                    format!("group-{offset}")
                });
                entries.push(Element {
                    parent,
                    span,
                    slot: slot.clone(),
                    whole,
                    id,
                    group: root.is_none(),
                });
            }
        }
    }
    entries
}
pub(super) fn outline(
    source: &str,
    tokens: &[Token<'_>],
    nodes: &[Node<'_>],
    out: &mut Vec<Value>,
) {
    let original = out.len();
    let (mut last, mut line, mut line_start) = (0, 1, 0);
    for element in elements(source, tokens, nodes)
        .into_iter()
        .filter(|e| e.group)
    {
        let start = tokens[element.span.first].start;
        let end = tokens[element.span.last].end;
        let symbol = element.id["group-".len()..].parse::<usize>().unwrap();
        if last > start {
            last = 0;
            line = 1;
            line_start = 0
        }
        let gap = &source[last..start];
        line += gap.bytes().filter(|b| *b == b'\n').count();
        if let Some(index) = gap.rfind('\n') {
            line_start = last + index + 1
        }
        last = start;
        let limit = symbol + source[start..end].encode_utf16().count();
        let parent = &nodes[element.parent].id;
        let ordered = &mut out[..original];
        let first = ordered
            .partition_point(|node| node["symbol"].as_u64().unwrap_or_default() < symbol as u64);
        let after = ordered
            .partition_point(|node| node["symbol"].as_u64().unwrap_or_default() < limit as u64);
        let candidates = &mut ordered[first..after];
        let contained = |node: &Value| {
            node["parent"] == *parent
                && node["symbol"]
                    .as_u64()
                    .is_some_and(|s| (symbol..limit).contains(&(s as usize)))
        };
        // A direct reference is already an independent tree row.
        let name = element.span.first
            + if at(tokens, element.span.first + 1) == "." {
                2
            } else {
                0
            };
        let direct = name == element.span.last
            || at(tokens, name + 1) == "(" && tokens[name + 1].close == Some(element.span.last);
        if !element.whole
            && direct
            && let Some(reference) = candidates.iter_mut().find(|n| {
                contained(n) && n["referenceKind"].is_string() && n["type"] == at(tokens, name)
            })
        {
            reference["id"] = json!(element.id);
            reference["movable"] = json!(true);
            reference["removable"] = json!(true);
            reference["listSlot"] = json!(element.slot);
            continue;
        }
        // An unresolved constructor is not a new kind of widget.
        if !element.whole && direct && at(tokens, name).starts_with(char::is_uppercase) {
            continue;
        }
        let kind = if element.whole {
            "Computed children"
        } else {
            match at(tokens, element.span.first) {
                "if" => "If",
                "for" => "For",
                "." => "Spread",
                _ => "Child expression",
            }
        };
        for child in candidates.iter_mut().filter(|node| contained(node)) {
            child["parent"] = json!(element.id)
        }
        out.push(json!({"id":element.id,"type":kind,"label":source[start..end].chars().take(80).collect::<String>(),
            "symbol":symbol,"line":line,
            "column":source[line_start..start].encode_utf16().count()+1,"parent":parent,
            "collection":true,"properties":[],"arguments":[],"slots":[],"removable":true,"movable":true,
            "listSlot":element.slot,"wrappable":false,"libraryWrappable":false,"libraryChildren":false}));
    }
    out.sort_by_key(|n| (n["symbol"].as_u64(), n["collection"] != true));
}

pub(super) fn edit(
    source: &str,
    tokens: &[Token<'_>],
    nodes: &[Node<'_>],
    command: &Value,
) -> Result<String> {
    let entries = elements(source, tokens, nodes);
    let fail = || {
        Problem::new(
            422,
            "Move this expression within a compatible children list.",
        )
    };
    let id = command["id"].as_str().ok_or_else(fail)?;
    let target = command["target"].as_str().unwrap_or_default();
    let side = command["side"].as_str().unwrap_or_default();
    let op = command["operation"].as_str().unwrap_or_default();
    let from = entries.iter().find(|e| e.id == id);
    let (begin, end, removed, code, slot) = if let Some(e) = from {
        let start = tokens[e.span.first].start;
        let end = tokens[e.span.last].end;
        let text = &source[start..end];
        if e.whole {
            (
                start,
                end,
                "[]".to_owned(),
                format!("...({text})"),
                e.slot.as_str(),
            )
        } else {
            (
                start,
                tokens[e.span.comma.unwrap_or(e.span.last)].end,
                String::new(),
                text.to_owned(),
                e.slot.as_str(),
            )
        }
    } else {
        let node = nodes.iter().find(|n| n.id == id).ok_or_else(fail)?;
        let (a, b, replace) = remove_range(node, node.parent.map(|i| &nodes[i]), tokens)?;
        (
            a,
            b,
            replace,
            source[tokens[node.start].start..tokens[node.close].end].to_owned(),
            "children",
        )
    };
    if op == "remove" {
        return Ok(replace(source, begin, end, &removed));
    }
    if op != "move" || id == target {
        return Err(fail());
    }
    let (left, right, addition) = if let Some(dest) = entries.iter().find(|e| e.id == target)
        && matches!(side, "before" | "after")
    {
        if slot != dest.slot {
            return Err(fail());
        }
        let a = tokens[dest.span.first].start;
        let b = tokens[dest.span.last].end;
        if dest.whole {
            let spread = format!("...({})", &source[a..b]);
            (
                a,
                b,
                if side == "before" {
                    format!("[{code}, {spread}]")
                } else {
                    format!("[{spread}, {code}]")
                },
            )
        } else if side == "before" {
            (a, a, format!("{code}, "))
        } else {
            (b, b, format!(", {code}"))
        }
    } else if side == "inside" {
        let dest = nodes.iter().find(|n| n.id == target).ok_or_else(fail)?;
        if !dest.slots().iter().any(|(s, m)| *m && s == slot) {
            return Err(fail());
        }
        if let Some(arg) = named(&dest.args, slot) {
            if let Some(list) = list_for(tokens, arg) {
                let pos = tokens[list.open].end;
                (pos, pos, format!("{code}, "))
            } else {
                let a = tokens[arg.expression].start;
                let b = tokens[arg.span.last].end;
                (a, b, format!("[...({}), {code}]", &source[a..b]))
            }
        } else {
            let pos = tokens[dest.open].end;
            (pos, pos, format!("{slot}: [{code}], "))
        }
    } else {
        return Err(fail());
    };
    if left < end && right > begin {
        return Err(fail());
    }
    let mut output = source.to_owned();
    if left >= end {
        output.replace_range(left..right, &addition);
        output.replace_range(begin..end, &removed);
    } else {
        output.replace_range(begin..end, &removed);
        output.replace_range(left..right, &addition);
    }
    Ok(output)
}

#[test]
fn moves_loop_spread_and_computed_children_as_units() {
    let source = "Widget build()=>Column(children: [for (final x in xs) Text(x), ...other, if (on) Icon(star), Row(children: xs.map((x)=>Text(x)).toList())]);";
    let tree = super::outline(source).unwrap();
    let id = |name: &str| {
        tree["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["type"] == name)
            .unwrap()["id"]
            .clone()
    };
    let moved=super::edit(source,&json!({"id":id("For"),"target":id("Computed children"),"side":"before","operation":"move"})).unwrap();
    assert!(moved.contains(
        "Row(children: [for (final x in xs) Text(x), ...(xs.map((x)=>Text(x)).toList())])"
    ));
    assert_eq!(moved.matches("for (").count(), 1);
    let removed = super::edit(
        source,
        &json!({"id":id("Computed children"),"operation":"remove"}),
    )
    .unwrap();
    assert!(removed.contains("Row(children: [])"));
    let reordered = super::edit(
        source,
        &json!({"id":id("If"),"target":id("Spread"),"side":"before","operation":"move"}),
    )
    .unwrap();
    assert!(reordered.contains("if (on) Icon(star), ...other,"));
    assert!(super::edit(source,&json!({"id":id("Row"),"target":id("Computed children"),"side":"before","operation":"move"})).is_err());
}
