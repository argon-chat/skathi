//! The inspector's edits to the live tree: attributes, text, delete and its undo, duplicate,
//! Edit as HTML, and the states it forces on. None of it reaches the app's source.

use sk_css::Interaction;

use crate::tree::{self, Kind, Tree};

const STATES: [(&str, Interaction); 7] = [
    ("hover", Interaction::Hover),
    ("active", Interaction::Active),
    ("focus", Interaction::Focus),
    ("focus-visible", Interaction::FocusVisible),
    ("focus-within", Interaction::FocusWithin),
    ("checked", Interaction::Checked),
    ("disabled", Interaction::Disabled),
];

const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// Replaces the states forced on `id` by name; answers the names now held.
pub fn force_states(id: u32, names: &[String]) -> Result<Vec<String>, String> {
    let mut bits = 0u8;
    for name in names {
        let name = name.trim().trim_start_matches(':');
        let Some((_, state)) = STATES.iter().find(|(n, _)| *n == name) else {
            return Err(format!(
                "`:{name}` cannot be forced; use one of {}",
                STATES.map(|(n, _)| n).join(", ")
            ));
        };
        bits |= 1 << *state as u8;
    }
    tree::with_tree(|t| {
        if t.node(id).is_none_or(|n| n.kind != Kind::Element) {
            return Err(format!("node {id} is not an element"));
        }
        let moved = tree::set_forced(id, bits);
        if moved != 0 {
            t.forced_changed(id, moved);
        }
        Ok(())
    })?;
    Ok(forced_states(id))
}

pub fn forced_states(id: u32) -> Vec<String> {
    let bits = tree::forced_bits(id);
    STATES
        .iter()
        .filter(|(_, s)| bits & (1 << *s as u8) != 0)
        .map(|(n, _)| (*n).to_owned())
        .collect()
}

/// Every node with a forced state, so the inspector can mark them in the tree.
pub fn forced_nodes() -> Vec<u32> {
    tree::forced_nodes()
}

/// Releases every forced state: the inspector went away.
pub fn clear_forced() {
    for id in tree::forced_nodes() {
        let moved = tree::set_forced(id, 0);
        tree::with_tree(|t| {
            if t.node(id).is_some() {
                t.forced_changed(id, moved);
            }
        });
    }
}

fn element(t: &Tree, id: u32) -> Result<(), String> {
    match t.node(id) {
        Some(n) if n.kind == Kind::Element => Ok(()),
        Some(_) => Err(format!("node {id} is not an element")),
        None => Err(format!("node {id} is gone")),
    }
}

fn valid_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.starts_with(':')
        || name
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '>' | '<' | '/' | '='))
    {
        return Err(format!("`{name}` is not an attribute name"));
    }
    Ok(())
}

fn read_attr(t: &Tree, id: u32, name: &str) -> Option<String> {
    match name {
        "class" => t
            .node(id)
            .map(|n| n.class_attr.clone())
            .filter(|c| !c.is_empty()),
        "style" => t.style_attr(id),
        _ => t.prop(id, name).map(str::to_owned),
    }
}

fn write_attr(t: &mut Tree, id: u32, name: &str, value: Option<&str>) {
    match name {
        "class" => t.set_class(id, value.unwrap_or("")),
        "style" => match value {
            Some(text) => t.style_replace(id, text, true),
            None => {
                t.style_clear(id);
            }
        },
        _ => {
            let key = t.intern(name);
            t.set_prop(id, key, value.map(str::to_owned));
        }
    }
}

/// Sets (`Some`) or removes (`None`) one attribute; answers its previous value.
pub fn set_attribute(id: u32, name: &str, value: Option<&str>) -> Result<Option<String>, String> {
    valid_name(name)?;
    tree::with_tree(|t| {
        element(t, id)?;
        let old = read_attr(t, id, name);
        if old.as_deref() != value {
            write_attr(t, id, name, value);
        }
        Ok(old)
    })
}

/// Moves an attribute's value to a new name.
pub fn rename_attribute(id: u32, name: &str, to: &str) -> Result<(), String> {
    valid_name(to)?;
    tree::with_tree(|t| {
        element(t, id)?;
        if name == to {
            return Ok(());
        }
        if read_attr(t, id, to).is_some() {
            return Err(format!("the element already has `{to}`"));
        }
        let value = read_attr(t, id, name).ok_or_else(|| format!("the element has no `{name}`"))?;
        write_attr(t, id, name, None);
        write_attr(t, id, to, Some(&value));
        Ok(())
    })
}

/// Replaces a text node's data, or an element's own text; answers the previous text.
pub fn set_text(id: u32, text: &str) -> Result<String, String> {
    tree::with_tree(|t| {
        let n = t.node(id).ok_or_else(|| format!("node {id} is gone"))?;
        let old = n.text.clone();
        match n.kind {
            Kind::Text => t.set_text(id, text.to_owned()),
            Kind::Element if n.children.is_empty() => t.set_element_text(id, text.to_owned()),
            _ => return Err(format!("node {id} holds no text of its own")),
        }
        Ok(old)
    })
}

/// Takes `id` out of the document, keeping it for [`restore`]; answers `(parent, next sibling)`.
pub fn delete(id: u32) -> Result<(u32, u32), String> {
    tree::with_tree(|t| {
        t.node(id).ok_or_else(|| format!("node {id} is gone"))?;
        t.unlink(id)
            .ok_or_else(|| "the document root cannot be deleted".to_owned())
    })
}

/// Puts a deleted node back and frees the nodes the edit being undone created.
pub fn restore(id: u32, parent: u32, anchor: u32, drop: &[u32]) -> Result<(), String> {
    tree::with_tree(|t| {
        for &created in drop {
            if t.node(created).is_some() {
                t.remove(created);
            }
        }
        if id == 0 {
            return Ok(());
        }
        if t.node(id).is_none_or(|n| n.parent != 0) {
            return Err(format!("node {id} is no longer detached"));
        }
        if t.node(parent).is_none() {
            return Err(format!("its parent {parent} is gone"));
        }
        let anchor = if t.node(anchor).is_some_and(|a| a.parent == parent) {
            anchor
        } else {
            0
        };
        t.insert(id, parent, anchor);
        Ok(())
    })
}

/// Frees a node the inspector created.
pub fn discard(id: u32) -> Result<(), String> {
    tree::with_tree(|t| {
        t.node(id).ok_or_else(|| format!("node {id} is gone"))?;
        t.remove(id);
        Ok(())
    })
}

fn clone_into(t: &mut Tree, id: u32) -> Option<u32> {
    let n = t.node(id)?;
    let (kind, tag, text, class) = (n.kind, n.tag, n.text.clone(), n.class_attr.clone());
    let props: Vec<(u32, String)> = n.props.iter().map(|(k, v, _)| (*k, v.clone())).collect();
    let children = n.children.clone();
    let copy = match kind {
        Kind::Text => t.create_text(),
        Kind::Anchor => t.create_labeled_anchor(t.anchor_label(id).map(str::to_owned)),
        Kind::Element => t.create_element(tag),
    };
    if kind == Kind::Element {
        for (key, value) in props {
            t.set_prop(copy, key, Some(value));
        }
        if !class.is_empty() {
            t.set_class(copy, &class);
        }
        t.copy_scopes(id, copy);
        if let Some(style) = t.style_attr(id) {
            t.style_replace(copy, &style, true);
        }
        if !text.is_empty() {
            t.set_element_text(copy, text);
        }
    } else if !text.is_empty() {
        t.set_text(copy, text);
    }
    for child in children {
        if let Some(c) = clone_into(t, child) {
            t.insert(c, copy, 0);
        }
    }
    Some(copy)
}

/// Inserts a deep copy of `id` right after it, without its listeners; answers the copy.
pub fn duplicate(id: u32) -> Result<u32, String> {
    tree::with_tree(|t| {
        let n = t.node(id).ok_or_else(|| format!("node {id} is gone"))?;
        let parent = n.parent;
        if parent == 0 || id == t.root {
            return Err("the document root cannot be duplicated".to_owned());
        }
        let siblings = &t
            .node(parent)
            .map(|p| p.children.clone())
            .unwrap_or_default();
        let at = siblings.iter().position(|&c| c == id).unwrap_or(0);
        let anchor = siblings.get(at + 1).copied().unwrap_or(0);
        let copy = clone_into(t, id).ok_or_else(|| format!("node {id} is gone"))?;
        t.insert(copy, parent, anchor);
        Ok(copy)
    })
}

/// Replaces `id` with the nodes `html` describes; answers the new nodes and where `id` was.
pub fn replace_html(id: u32, html: &str) -> Result<(Vec<u32>, (u32, u32)), String> {
    let parsed = parse(html)?;
    tree::with_tree(|t| {
        element(t, id)?;
        if t.node(id).is_some_and(|n| n.parent == 0) || id == t.root {
            return Err("the document root cannot be replaced".to_owned());
        }
        let parent = t.node(id).map(|n| n.parent).unwrap_or(0);
        let mut created = Vec::new();
        for node in &parsed {
            let new = build(t, node);
            t.insert(new, parent, id);
            created.push(new);
        }
        let place = t
            .unlink(id)
            .ok_or_else(|| "the document root cannot be replaced".to_owned())?;
        Ok((created, place))
    })
}

pub fn outer_html(id: u32) -> Option<String> {
    tree::read_tree(|t| {
        t.node(id)?;
        let mut out = String::new();
        serialize(t, id, &mut out);
        Some(out)
    })
}

fn escape(text: &str, attr: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' if !attr => out.push_str("&lt;"),
            '>' if !attr => out.push_str("&gt;"),
            '"' if attr => out.push_str("&quot;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            c => out.push(c),
        }
    }
    out
}

fn serialize(t: &Tree, id: u32, out: &mut String) {
    let Some(n) = t.node(id) else { return };
    match n.kind {
        Kind::Text => out.push_str(&escape(&n.text, false)),
        Kind::Anchor => {
            for &c in &n.children {
                serialize(t, c, out);
            }
        }
        Kind::Element => {
            let tag = t.name(n.tag);
            out.push('<');
            out.push_str(tag);
            let mut attrs: Vec<(String, String)> = Vec::new();
            if !n.class_attr.is_empty() {
                attrs.push(("class".into(), n.class_attr.clone()));
            }
            for (k, v, _) in &n.props {
                let name = t.name(*k);
                if !name.starts_with(':') && name != "class" && name != "style" {
                    attrs.push((name.to_owned(), v.clone()));
                }
            }
            if let Some(style) = t.style_attr(id) {
                attrs.push(("style".into(), style));
            }
            for (name, value) in attrs {
                out.push(' ');
                out.push_str(&name);
                if !value.is_empty() {
                    out.push_str("=\"");
                    out.push_str(&escape(&value, true));
                    out.push('"');
                }
            }
            out.push('>');
            if VOID.contains(&tag) {
                return;
            }
            out.push_str(&escape(&n.text, false));
            for &c in &n.children {
                serialize(t, c, out);
            }
            out.push_str("</");
            out.push_str(tag);
            out.push('>');
        }
    }
}

/// A selector that picks `id` alone: `#id` where it is unique, else a child path with
/// `:nth-child` where the tag and classes do not tell siblings apart.
pub fn unique_selector(id: u32) -> Option<String> {
    tree::read_tree(|t| {
        element(t, id).ok()?;
        let mut parts = Vec::new();
        let mut cur = id;
        while cur != 0 && cur != t.root {
            let n = t.node(cur)?;
            if n.kind != Kind::Element {
                cur = n.parent;
                continue;
            }
            if let Some(dom_id) = t.prop(cur, "id").filter(|v| css_ident(v)) {
                let unique = count_ids(t, t.root, dom_id) == 1;
                if unique {
                    parts.push(format!("#{dom_id}"));
                    break;
                }
            }
            let tag = t.name(n.tag);
            let mut part = tag.to_owned();
            for class in n.classes.iter().filter(|c| css_ident(c)).take(2) {
                part.push('.');
                part.push_str(class);
            }
            let parent = n.parent;
            let siblings: Vec<u32> = t
                .node(parent)
                .map(|p| {
                    p.children
                        .iter()
                        .copied()
                        .filter(|&c| t.node(c).is_some_and(|c| c.kind == Kind::Element))
                        .collect()
                })
                .unwrap_or_default();
            let alike = siblings
                .iter()
                .filter(|&&s| {
                    t.node(s).is_some_and(|s| {
                        t.name(s.tag) == tag
                            && n.classes
                                .iter()
                                .filter(|c| css_ident(c))
                                .take(2)
                                .all(|c| s.classes.contains(c))
                    })
                })
                .count();
            if alike > 1 {
                let at = siblings.iter().position(|&s| s == cur)? + 1;
                part.push_str(&format!(":nth-child({at})"));
            }
            parts.push(part);
            cur = parent;
        }
        parts.reverse();
        Some(parts.join(" > "))
    })
}

fn css_ident(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '-')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn count_ids(t: &Tree, id: u32, want: &str) -> usize {
    let Some(n) = t.node(id) else { return 0 };
    let own = usize::from(n.kind == Kind::Element && t.prop(id, "id") == Some(want));
    own + n
        .children
        .iter()
        .map(|&c| count_ids(t, c, want))
        .sum::<usize>()
}

#[derive(Debug, PartialEq)]
enum Parsed {
    Element {
        tag: String,
        attrs: Vec<(String, String)>,
        children: Vec<Parsed>,
    },
    Text(String),
}

type Open = (String, Vec<(String, String)>, Vec<Parsed>);

fn build(t: &mut Tree, node: &Parsed) -> u32 {
    match node {
        Parsed::Text(text) => {
            let id = t.create_text();
            t.set_text(id, text.clone());
            id
        }
        Parsed::Element {
            tag,
            attrs,
            children,
        } => {
            let key = t.intern(tag);
            let id = t.create_element(key);
            for (name, value) in attrs {
                write_attr(t, id, name, Some(value));
            }
            for child in children {
                let c = build(t, child);
                t.insert(c, id, 0);
            }
            id
        }
    }
}

fn decode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.find(';').filter(|&e| e <= 10);
        let entity = end.map(|e| &rest[1..e]);
        let ch = entity.and_then(|e| match e {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            _ => e
                .strip_prefix("#x")
                .or_else(|| e.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| e.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        });
        match (ch, end) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Elements, attributes, text and entities: what an edited element's markup holds. Comments
/// are dropped; `<script>` and `<style>` content is kept as text.
fn parse(html: &str) -> Result<Vec<Parsed>, String> {
    let src = html.trim();
    let mut stack: Vec<Open> = Vec::new();
    let mut top: Vec<Parsed> = Vec::new();
    let mut i = 0;
    let bytes = src.as_bytes();
    fn push(stack: &mut [Open], top: &mut Vec<Parsed>, node: Parsed) {
        match stack.last_mut() {
            Some((_, _, children)) => children.push(node),
            None => top.push(node),
        }
    }
    while i < bytes.len() {
        if bytes[i] != b'<' {
            let end = src[i..].find('<').map_or(src.len(), |e| i + e);
            let text = decode(&src[i..end]);
            if !text.trim().is_empty() || stack.last().is_some() && !text.is_empty() {
                push(&mut stack, &mut top, Parsed::Text(text));
            }
            i = end;
            continue;
        }
        if src[i..].starts_with("<!--") {
            i = src[i..].find("-->").map_or(src.len(), |e| i + e + 3);
            continue;
        }
        if let Some(rest) = src[i..].strip_prefix("</") {
            let end = rest.find('>').ok_or("an end tag is not closed with `>`")?;
            let name = rest[..end].trim().to_ascii_lowercase();
            i += 2 + end + 1;
            let Some(open) = stack.iter().rposition(|(tag, _, _)| *tag == name) else {
                return Err(format!("`</{name}>` closes nothing"));
            };
            while stack.len() > open {
                let (tag, attrs, children) = stack.pop().unwrap_or_default();
                push(
                    &mut stack,
                    &mut top,
                    Parsed::Element {
                        tag,
                        attrs,
                        children,
                    },
                );
            }
            continue;
        }
        i += 1;
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && !matches!(bytes[i], b'>' | b'/')
        {
            i += 1;
        }
        let tag = src[start..i].to_ascii_lowercase();
        if tag.is_empty() || !tag.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(format!("`<{tag}` is not a tag name"));
        }
        let mut attrs = Vec::new();
        let mut self_closing = false;
        loop {
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            match bytes.get(i) {
                None => return Err(format!("`<{tag}` is not closed with `>`")),
                Some(b'>') => {
                    i += 1;
                    break;
                }
                Some(b'/') => {
                    self_closing = true;
                    i += 1;
                    continue;
                }
                _ => {}
            }
            let name_start = i;
            while i < bytes.len()
                && !bytes[i].is_ascii_whitespace()
                && !matches!(bytes[i], b'=' | b'>' | b'/')
            {
                i += 1;
            }
            let name = src[name_start..i].to_ascii_lowercase();
            valid_name(&name)?;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let mut value = String::new();
            if bytes.get(i) == Some(&b'=') {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                match bytes.get(i) {
                    Some(&q) if q == b'"' || q == b'\'' => {
                        let end = src[i + 1..]
                            .find(q as char)
                            .ok_or_else(|| format!("the value of `{name}` is not closed"))?;
                        value = decode(&src[i + 1..i + 1 + end]);
                        i += end + 2;
                    }
                    _ => {
                        let start = i;
                        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>'
                        {
                            i += 1;
                        }
                        value = decode(&src[start..i]);
                    }
                }
            }
            if !attrs.iter().any(|(n, _): &(String, String)| *n == name) {
                attrs.push((name, value));
            }
        }
        if self_closing || VOID.contains(&tag.as_str()) {
            push(
                &mut stack,
                &mut top,
                Parsed::Element {
                    tag,
                    attrs,
                    children: Vec::new(),
                },
            );
        } else if matches!(tag.as_str(), "script" | "style") {
            let close = format!("</{tag}");
            let end = src[i..].find(&close).map_or(src.len(), |e| i + e);
            let text = src[i..end].to_owned();
            i = src[end..].find('>').map_or(src.len(), |e| end + e + 1);
            let children = if text.is_empty() {
                Vec::new()
            } else {
                vec![Parsed::Text(text)]
            };
            push(
                &mut stack,
                &mut top,
                Parsed::Element {
                    tag,
                    attrs,
                    children,
                },
            );
        } else {
            stack.push((tag, attrs, Vec::new()));
        }
    }
    if let Some((tag, _, _)) = stack.last() {
        return Err(format!("`<{tag}>` is never closed"));
    }
    if top.is_empty() {
        return Err("the markup holds no element or text".to_owned());
    }
    Ok(top)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn el(tag: &str, attrs: &[(&str, &str)], children: Vec<Parsed>) -> Parsed {
        Parsed::Element {
            tag: tag.into(),
            attrs: attrs
                .iter()
                .map(|(n, v)| ((*n).into(), (*v).into()))
                .collect(),
            children,
        }
    }

    #[test]
    fn markup_parses_into_elements_attributes_and_decoded_text() {
        let parsed = parse(
            r#"<div class="a b" data-x='1 &amp; 2' hidden><img src=x.png><span>a &lt; b&#33;</span><!-- c --></div>"#,
        )
        .unwrap();
        assert_eq!(
            parsed,
            vec![el(
                "div",
                &[("class", "a b"), ("data-x", "1 & 2"), ("hidden", "")],
                vec![
                    el("img", &[("src", "x.png")], vec![]),
                    el("span", &[], vec![Parsed::Text("a < b!".into())]),
                ],
            )]
        );
    }

    #[test]
    fn unbalanced_markup_is_refused() {
        assert!(parse("<div><span></div>").is_ok());
        assert!(parse("<div>").is_err());
        assert!(parse("</p>").is_err());
        assert!(parse("<div class=\"x>").is_err());
    }
}
