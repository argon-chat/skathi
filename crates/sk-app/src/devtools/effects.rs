//! `effects`: the `--shading` schemas the host loaded and the elements painting one, and a live
//! inline override per element that the inspector can take back.
//!
//! The manifests go out as the `effects.json` text the host read, so the inspector follows the
//! schema's own fields rather than this crate's view of them.

use std::cell::RefCell;
use std::collections::HashMap;

use sk_devtools_proto::effects::{self as wire, Effects};

const SHADING: &str = "--shading";

thread_local! {
    /// Node → its inline `--shading` before the inspector's first override.
    static ORIGINALS: RefCell<HashMap<u32, Option<(String, bool)>>> = RefCell::new(HashMap::new());
}

pub(super) fn command(
    host: &mut super::Host<'_>,
    op: Option<&str>,
    node: Option<f64>,
    value: Option<&str>,
) -> Result<Effects, String> {
    match op.unwrap_or("list") {
        "list" => Ok(Effects::List(list())),
        "painted" => host
            .target(|window, _| {
                let schemas = sk_effects::effects();
                Effects::Painted(
                    window
                        .vn_painted_effects()
                        .filter_map(|quad| {
                            let schema = schemas.iter().find(|s| s.id == quad.effect_id)?;
                            Some(wire::Painted {
                                effect: schema.name.into(),
                                time: quad.time,
                                quality: schema
                                    .quality_param
                                    .map(|slot| quad.params[usize::from(slot)]),
                            })
                        })
                        .collect(),
                )
            })
            .ok_or_else(|| "the addressed window is unavailable".into()),
        "node" => node_arg(node).map(|id| Effects::Node(Box::new(detail(id)))),
        "set" => {
            let id = node_arg(node)?;
            let value = value.map(str::trim).filter(|v| !v.is_empty()).ok_or(
                "effects set needs a `value` — the `--shading` text, e.g. `frost(0.6, 14px)` or `none`",
            )?;
            Ok(set(host, id, value))
        }
        "reset" => node_arg(node).map(|id| reset(host, id)),
        other => Err(format!(
            "unknown effects op `{other}` — use list, painted, node, set or reset"
        )),
    }
}

fn node_arg(node: Option<f64>) -> Result<u32, String> {
    let id = node.ok_or("this effects op needs a `node` id")? as u32;
    match sk_tree::devtools::node_info(id) {
        Some(_) => Ok(id),
        None => Err(format!("no node {id} in the tree")),
    }
}

fn list() -> wire::List {
    ORIGINALS.with(|o| {
        o.borrow_mut()
            .retain(|id, _| sk_tree::devtools::node_info(*id).is_some())
    });
    let manifest =
        |s: &str| serde_json::from_str(s).unwrap_or_else(|_| serde_json::Value::String(s.into()));
    let mut manifests = vec![wire::Manifest {
        origin: "builtin".into(),
        builtin: true,
        manifest: manifest(sk_effects::builtin_manifest()),
    }];
    if let Some(app) = gpui::app_effects() {
        manifests.push(wire::Manifest {
            origin: app.origin.clone(),
            builtin: false,
            manifest: manifest(&app.manifest),
        });
    }
    let loaded = sk_effects::effects()
        .iter()
        .map(|e| wire::Loaded {
            name: e.name.into(),
            id: e.id.into(),
            builtin: e.builtin,
        })
        .collect();
    let mut nodes: Vec<u32> = sk_tree::devtools::shading_nodes();
    ORIGINALS.with(|o| {
        for id in o.borrow().keys() {
            if !nodes.contains(id) {
                nodes.push(*id);
            }
        }
    });
    wire::List {
        manifests,
        loaded,
        nodes: nodes.into_iter().map(detail).collect(),
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Decl {
    layer: u16,
    selector: String,
    state: &'static str,
    value: String,
    important: bool,
    media: Option<String>,
    base: bool,
}

fn declarations(id: u32) -> Vec<Decl> {
    sk_tree::devtools::matched_rules(id)
        .unwrap_or_default()
        .into_iter()
        .flat_map(|r| {
            let base = r.state == "base" && !r.ancestor_state && r.pseudo.is_none();
            r.declarations
                .into_iter()
                .filter(|(p, _, _)| p == SHADING)
                .map(move |(_, value, important)| Decl {
                    layer: r.layer_rank,
                    selector: r.selector.clone(),
                    state: r.state,
                    value,
                    important,
                    media: r.media.clone(),
                    base,
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The stylesheet declaration the base state uses: the last in cascade order, an `!important`
/// one beating any later normal one.
fn winner(decls: &[Decl]) -> Option<&Decl> {
    let mut best: Option<&Decl> = None;
    for d in decls.iter().filter(|d| d.base) {
        if best.is_none_or(|b| !b.important || (d.important && d.layer <= b.layer)) {
            best = Some(d);
        }
    }
    best
}

fn spec_data(spec: &gpui::EffectSpec) -> (Option<String>, Vec<f32>, Option<Vec<wire::Palette>>) {
    let name = sk_effects::effects()
        .iter()
        .find(|e| e.id == spec.id)
        .map(|e| e.name.to_owned());
    let params = spec.params.to_vec();
    let palettes = spec.palette.as_ref().map(|palette| {
        palette
            .lists
            .iter()
            .map(|(slot, range)| {
                let count = spec.params[usize::from(*slot)] as usize;
                let stops = palette.stops[range.clone()]
                    .iter()
                    .take(count)
                    .copied()
                    .collect();
                wire::Palette { slot: *slot, stops }
            })
            .collect()
    });
    (name, params, palettes)
}

fn detail(id: u32) -> wire::Node {
    let info = sk_tree::devtools::node_info(id);
    let decls = declarations(id);
    let rule = winner(&decls).cloned();
    let inline = sk_tree::devtools::inline_style(id, SHADING);
    let original = ORIGINALS.with(|o| o.borrow().get(&id).cloned());
    let states = sk_tree::devtools::shading(id);
    let base = states
        .iter()
        .find(|(s, _)| *s == "base")
        .map(|(_, spec)| spec);

    let pick = |inline: Option<&(String, bool)>| match (inline, &rule) {
        (Some((_, important)), Some(r)) if r.important && !important => (r.value.clone(), "rule"),
        (Some((v, _)), _) => (v.clone(), "inline"),
        (None, Some(r)) => (r.value.clone(), "rule"),
        (None, None) => (String::new(), "none"),
    };
    let (value, source) = match &original {
        Some(_) => (
            inline.as_ref().map(|(v, _)| v.clone()).unwrap_or_default(),
            "override",
        ),
        None => pick(inline.as_ref()),
    };
    let (authored, authored_source) = match &original {
        Some(previous) => pick(previous.as_ref()),
        None => (value.clone(), source),
    };
    let (effect, params, palettes) = base
        .map(spec_data)
        .map(|(e, p, c)| (e, Some(p), c))
        .unwrap_or_default();
    wire::Node {
        id,
        tag: info.as_ref().map(|n| n.tag.clone()),
        classes: info.as_ref().map(|n| n.classes.clone()).unwrap_or_default(),
        value: (!value.is_empty()).then_some(value),
        source: source.into(),
        effect,
        params,
        palettes,
        animated: base.is_some_and(|s| s.animated),
        overridden: original.is_some(),
        authored: (!authored.is_empty()).then_some(authored),
        authored_source: authored_source.into(),
        inline: inline.map(|(v, _)| v),
        states: states
            .iter()
            .filter(|(s, _)| *s != "base")
            .map(|(state, spec)| {
                let (effect, params, palettes) = spec_data(spec);
                wire::State {
                    state: (*state).into(),
                    effect,
                    params,
                    palettes,
                }
            })
            .collect(),
        declarations: decls
            .into_iter()
            .map(|d| wire::Declaration {
                selector: d.selector,
                state: d.state.into(),
                value: d.value,
                important: d.important,
                media: d.media,
            })
            .collect(),
        bounds: info.and_then(|n| n.bounds).map(super::bounds),
    }
}

fn set(host: &mut super::Host<'_>, id: u32, value: &str) -> Effects {
    let mut diagnostics = Vec::new();
    let parsed = sk_css::parse_inline(&format!("{SHADING}: {value}"), &mut diagnostics);
    // An inline normal declaration loses to an `!important` rule; the override must still show.
    let important = winner(&declarations(id)).is_some_and(|d| d.important);
    ORIGINALS.with(|o| {
        o.borrow_mut()
            .entry(id)
            .or_insert_with(|| sk_tree::devtools::inline_style(id, SHADING));
    });
    sk_tree::devtools::set_inline_style(id, SHADING, Some((value, important)));
    host.node(id, |w, _| w.refresh());
    Effects::Set {
        id,
        value: value.into(),
        applies: parsed.vn_effect.is_some(),
        diagnostics,
    }
}

fn reset(host: &mut super::Host<'_>, id: u32) -> Effects {
    let original = ORIGINALS.with(|o| o.borrow_mut().remove(&id));
    let restored = match &original {
        None => false,
        Some(previous) => {
            sk_tree::devtools::set_inline_style(
                id,
                SHADING,
                previous.as_ref().map(|(v, i)| (v.as_str(), *i)),
            );
            host.node(id, |w, _| w.refresh());
            true
        }
    };
    Effects::Reset {
        id,
        restored,
        inline: original.flatten().map(|(v, _)| v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decl(selector: &str, value: &str, important: bool, base: bool) -> Decl {
        Decl {
            layer: u16::MAX,
            selector: selector.into(),
            state: if base { "base" } else { "hover" },
            value: value.into(),
            important,
            media: None,
            base,
        }
    }

    #[test]
    fn important_effects_prefer_the_earliest_layer() {
        let mut rules = [
            decl(".a", "frost(0.1)", true, true),
            decl(".b", "frost(0.2)", true, true),
            decl(".c", "frost(0.3)", true, true),
        ];
        rules[0].layer = 1;
        rules[1].layer = 2;
        assert_eq!(winner(&rules).unwrap().value, rules[0].value);
        rules[1].layer = 1;
        assert_eq!(winner(&rules).unwrap().value, rules[1].value);
    }
    #[test]
    fn the_last_base_declaration_wins_unless_an_earlier_one_is_important() {
        let plain = [
            decl(".a", "frost(0.2)", false, true),
            decl(".b", "glow(4px, 0.5)", false, true),
            decl(".a:hover", "frost(0.9)", false, false),
        ];
        assert_eq!(winner(&plain).unwrap().selector, ".b");

        let important = [
            decl(".a", "frost(0.2)", true, true),
            decl(".b", "glow(4px, 0.5)", false, true),
        ];
        assert_eq!(winner(&important).unwrap().selector, ".a");
    }
}
