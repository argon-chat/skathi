//! Elements edits the inspector makes to the live tree; each answers the request that undoes it.

use serde_json::json;
use sk_devtools_proto::reply::{DomEdit, Forced};
use sk_tree::devtools::edit;

fn done(node: u32, undo: Option<serde_json::Value>) -> DomEdit {
    DomEdit {
        node,
        undo,
        text: None,
    }
}

fn restore_args(node: u32, (parent, anchor): (u32, u32), drop: &[u32]) -> serde_json::Value {
    let drop: Vec<String> = drop.iter().map(u32::to_string).collect();
    json!({
        "cmd": "dom-edit", "op": "restore", "node": node,
        "parent": parent, "anchor": anchor, "drop": drop.join(","),
    })
}

pub(super) fn command(args: super::request::DomEdit) -> Result<DomEdit, String> {
    let node = args.node.ok_or("dom-edit needs a `node`")? as u32;
    let op = args.op.clone().ok_or("dom-edit needs an `op`")?;
    let name = || {
        args.name
            .clone()
            .ok_or("this edit needs an attribute `name`")
    };
    let attr_undo = |name: &str, old: Option<String>| match old {
        Some(value) => {
            json!({"cmd": "dom-edit", "op": "attr", "node": node, "name": name, "value": value})
        }
        None => json!({"cmd": "dom-edit", "op": "remove-attr", "node": node, "name": name}),
    };
    let edited = match op.as_str() {
        "scroll-into-view" => {
            sk_runtime::JsRuntime::with(|rt| {
                let js = super::native::Scope::new(rt.ctx());
                // SAFETY: this is the UI thread's live runtime.
                let element = js.keep(crate::js::Value(unsafe {
                    sk_tree::devtools::mirror(rt.raw(), node)
                }));
                if element.is_null() || element.is_undefined() {
                    return Err(format!("node {node} is gone"));
                }
                let options = js.keep(js.c.object());
                js.set(options, "block", js.str("center"))
                    .and_then(|_| js.set(options, "inline", js.str("nearest")))
                    .and_then(|_| js.call(element, "scrollIntoView", &[options]))
                    .map_err(|e| js.error(e))?;
                Ok(())
            })?;
            done(node, None)
        }
        "attr" | "class" => {
            let name = if op == "class" {
                "class".to_owned()
            } else {
                name()?
            };
            let value = args.value.clone().unwrap_or_default();
            let old = edit::set_attribute(node, &name, Some(&value))?;
            done(node, Some(attr_undo(&name, old)))
        }
        "remove-attr" => {
            let name = name()?;
            let old = edit::set_attribute(node, &name, None)?;
            done(node, Some(attr_undo(&name, old)))
        }
        "rename-attr" => {
            let name = name()?;
            let to = args.to.clone().ok_or("rename-attr needs `to`")?;
            edit::rename_attribute(node, &name, &to)?;
            done(
                node,
                Some(
                    json!({"cmd": "dom-edit", "op": "rename-attr", "node": node, "name": to, "to": name}),
                ),
            )
        }
        "text" => {
            let old = edit::set_text(node, args.value.as_deref().unwrap_or_default())?;
            done(
                node,
                Some(json!({"cmd": "dom-edit", "op": "text", "node": node, "value": old})),
            )
        }
        "delete" => {
            let place = edit::delete(node)?;
            done(node, Some(restore_args(node, place, &[])))
        }
        "duplicate" => {
            let copy = edit::duplicate(node)?;
            done(copy, Some(restore_args(0, (0, 0), &[copy])))
        }
        "html" => {
            let html = args
                .value
                .as_deref()
                .ok_or("html needs the `value` to put in place")?;
            let (created, place) = edit::replace_html(node, html)?;
            done(
                created.first().copied().unwrap_or(node),
                Some(restore_args(node, place, &created)),
            )
        }
        "restore" => {
            let drop: Vec<u32> = args
                .drop
                .as_deref()
                .unwrap_or_default()
                .split(',')
                .filter_map(|s| s.trim().parse().ok())
                .collect();
            edit::restore(
                node,
                args.parent.unwrap_or_default() as u32,
                args.anchor.unwrap_or_default() as u32,
                &drop,
            )?;
            done(node, None)
        }
        "outer-html" => DomEdit {
            node,
            undo: None,
            text: Some(edit::outer_html(node).ok_or(format!("node {node} is gone"))?),
        },
        "selector" => DomEdit {
            node,
            undo: None,
            text: Some(
                edit::unique_selector(node).ok_or(format!("node {node} is not an element"))?,
            ),
        },
        other => return Err(format!("unknown dom-edit op `{other}`")),
    };
    Ok(edited)
}

pub(super) fn force(args: super::request::ForceState) -> Result<Forced, String> {
    let node = args.node.ok_or("force-state needs a `node`")? as u32;
    let names: Vec<String> = args
        .states
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let states = edit::force_states(node, &names)?;
    Ok(Forced { node, states })
}
