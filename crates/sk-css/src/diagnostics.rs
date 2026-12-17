//! Source diagnostics for the CLI. The caller supplies the original syntax nodes and UTF-16
//! offsets; the matcher, property mapper and at-rule collector decide what the renderer accepts.

use crate::{catalog, mapper, Engine, InlineStyle, SvgPaint};
use lightningcss::rules::CssRule;
use lightningcss::selector::{PseudoElement, Selector};
use lightningcss::stylesheet::{ParserOptions, StyleSheet};
use parcel_selectors::parser::Component;
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Node {
    Declaration {
        name: String,
        value: String,
        #[serde(default)]
        important: bool,
        start: usize,
        end: usize,
    },
    Rule {
        selector: String,
        nodes: Vec<Node>,
        start: usize,
        end: usize,
    },
    At {
        name: String,
        params: String,
        body: Option<String>,
        nodes: Vec<Node>,
        start: usize,
        end: usize,
    },
}

#[derive(Deserialize)]
pub struct Block {
    pub nodes: Vec<Node>,
    pub tag: Option<String>,
    pub tailwind: bool,
}

#[derive(Clone, Copy, Default)]
struct Targets {
    svg: bool,
    snapshots: bool,
}

#[derive(Debug, Serialize)]
pub struct Diagnostic {
    pub code: &'static str,
    pub start: usize,
    pub end: usize,
    pub message: String,
    pub help: String,
}

const COMPAT: &str = "SK4006";
const ABOVE_WHITE: &str = "SK4009";
const SINCE: &str = "SK4007";
const VERSION_HELP: &str = "Use a Skathi 0.6 or later host for this rendering behavior.";
pub const DROP_SHADOW: &str =
    "A box needs an opaque solid background for `drop-shadow()`. Inline SVG can shadow its shapes.";
pub const INLINE_LEVEL: &str = "An auto-width inline-level box among block siblings fills its own line. Flex and grid parents and all-inline rows have their own layout.";
pub const PAINT_SERVER: &str = "An inline SVG shape paints this CSS fill or stroke in currentColor. Put the paint server URL on the shape as a presentation attribute.";

pub fn opaque_background(style: &gpui::StyleRefinement) -> bool {
    style
        .background
        .as_ref()
        .and_then(|v| v.color())
        .and_then(|v| v.as_solid())
        .is_some_and(|c| c.a >= 0.99)
}

/// Whether an inline-level box still depends on its parent providing a line box.
pub fn needs_line_box(inline: Option<bool>, style: Option<&gpui::StyleRefinement>) -> bool {
    inline == Some(true)
        && !style.is_some_and(|s| {
            s.position == Some(gpui::Position::Absolute)
                || !matches!(s.size.width, None | Some(gpui::Length::Auto))
        })
}

/// Audits a style block or static style attribute before framework scoping changes its locations.
pub fn inspect(block: &Block) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    visit(
        &block.nodes,
        block.tailwind,
        false,
        None,
        Targets {
            svg: block.tag.as_deref() == Some("svg"),
            ..Targets::default()
        },
        &mut out,
    );
    out
}

fn emit(
    out: &mut Vec<Diagnostic>,
    at: (usize, usize),
    code: &'static str,
    message: impl Into<String>,
    help: impl Into<String>,
) {
    out.push(Diagnostic {
        code,
        message: message.into(),
        help: help.into(),
        start: at.0,
        end: at.1,
    });
}

fn declarations(nodes: &[Node]) -> String {
    let mut body = String::new();
    for n in nodes {
        if let Node::Declaration {
            name,
            value,
            important,
            ..
        } = n
        {
            body.push_str(name);
            body.push(':');
            body.push_str(value);
            if *important {
                body.push_str("!important");
            }
            body.push(';');
        }
    }
    body
}

fn visit(
    nodes: &[Node],
    tailwind: bool,
    keyframes: bool,
    parent: Option<&[Selector]>,
    targets: Targets,
    out: &mut Vec<Diagnostic>,
) {
    let context = if nodes.iter().any(|n| matches!(n, Node::Declaration { name, .. } if matches!(name.as_str(), "filter" | "display" | "position"))) {
        crate::parse_inline_style(&declarations(nodes), &mut Vec::new())
    } else { InlineStyle::default() };

    for n in nodes {
        match n {
            Node::Declaration {
                name,
                value,
                start,
                end,
                ..
            } => declaration(name, value, &context, targets, (*start, *end), out),
            Node::Rule {
                selector,
                nodes,
                start,
                end,
            } => {
                if keyframes {
                    visit(nodes, tailwind, false, None, Targets::default(), out);
                } else {
                    selectors(selector, nodes, (*start, *end), parent, tailwind, out);
                }
            }
            Node::At {
                name,
                params,
                body,
                nodes,
                start,
                end,
            } => {
                let at = (*start, *end);
                match name.as_str() {
                    // These are consumed by the bundler or carry descriptors instead of CSS properties.
                    "import" | "charset" | "font-face" => {}
                    "layer" => visit(nodes, tailwind, false, parent, targets, out),
                    "tailwind" | "apply" | "variants" | "screen" | "theme" | "utility"
                    | "variant" | "custom-variant" | "reference" | "source" | "plugin"
                    | "config"
                        if tailwind => {}
                    "supports" => {
                        if crate::supports_condition_text(params) {
                            visit(nodes, tailwind, false, parent, targets, out);
                        }
                    }
                    "starting-style" if params.trim().is_empty() && body.is_some() => {
                        visit(nodes, tailwind, false, parent, targets, out);
                    }
                    "keyframes" | "-webkit-keyframes" | "-moz-keyframes" => {
                        visit(nodes, tailwind, true, None, Targets::default(), out)
                    }
                    _ => {
                        let mut src = format!("@{name} {params}");
                        if let Some(body) = body {
                            src.push('{');
                            src.push_str(body);
                            src.push('}');
                        } else {
                            src.push(';');
                        }
                        let engine = collect(&src);
                        if let Some(reason) = engine.diagnostics.first() {
                            let help = match name.as_str() {
                                "property" => "Check the syntax, inheritance flag and initial value of this custom property.",
                                "scope" => "Scope these rules with a class selector.",
                                "container" | "media" | "haptic-pattern" => reason.as_str(),
                                _ => "Move the styling into a supported rule.",
                            };
                            emit(
                                out,
                                at,
                                "SK4004",
                                if name == "media" {
                                    format!("Check this media query: {params}")
                                } else {
                                    format!("this `@{name}` rule is ignored")
                                },
                                help,
                            );
                        } else if matches!(name.as_str(), "media" | "container" | "scope" | "layer")
                        {
                            visit(nodes, tailwind, false, parent, targets, out);
                        }
                    }
                }
            }
        }
    }
}

fn collect(source: &str) -> Engine {
    let mut engine = Engine::empty();
    let source = crate::media::repair_lists(source, &mut engine.diagnostics);
    match StyleSheet::parse(&source, ParserOptions::default()) {
        Ok(sheet) => engine.collect(&sheet.rules.0, None, &mut 0),
        Err(e) => engine.diagnostics.push(e.to_string()),
    }
    engine
}

fn selectors(
    selector: &str,
    nodes: &[Node],
    at: (usize, usize),
    parent: Option<&[Selector]>,
    tailwind: bool,
    out: &mut Vec<Diagnostic>,
) {
    let mut src = format!("{selector}{{{}}}", declarations(nodes));
    if parent.is_some() {
        src = format!("*{{{src}}}");
    }
    let options = ParserOptions {
        error_recovery: true,
        ..Default::default()
    };
    let mut sheet = StyleSheet::parse(&src, options).ok();
    let style = sheet.as_mut().and_then(|sheet| {
        let [CssRule::Style(style)] = sheet.rules.0.as_mut_slice() else {
            return None;
        };
        if parent.is_some() {
            let [CssRule::Style(child)] = style.rules.0.as_mut_slice() else {
                return None;
            };
            Some(child)
        } else {
            Some(style)
        }
    });
    let Some(style) = style else {
        return visit(nodes, tailwind, false, None, Targets::default(), out);
    };
    if let Some(parent) = parent {
        use lightningcss::traits::IntoOwned;
        let parent: Vec<_> = parent.iter().cloned().map(IntoOwned::into_owned).collect();
        if let Err(message) = crate::state_groups::bind_parents(&mut style.selectors.0, &parent) {
            emit(
                out,
                at,
                "SK4003",
                message,
                "Split the rule into simpler selectors.",
            );
            return;
        }
    }
    let common = mapper::convert_block(&style.declarations).diagnostics;
    let mut targets = Targets {
        svg: true,
        snapshots: true,
    };
    let mut single = style.clone();
    for sel in &style.selectors.0 {
        targets.snapshots &= matches!(
            sel.pseudo_element(),
            Some(PseudoElement::ViewTransitionOld { .. } | PseudoElement::ViewTransitionNew { .. })
        );
        targets.svg &= sel
            .iter_raw_match_order()
            .take_while(|c| !matches!(c, Component::Combinator(_)))
            .any(|c| matches!(c, Component::LocalName(tag) if tag.lower_name.as_ref() == "svg"));
        single.selectors.0.clear();
        single.selectors.0.push(sel.clone());
        let mut engine = Engine::empty();
        engine.collect(&[CssRule::Style(single.clone())], None, &mut 0);
        for message in engine.diagnostics {
            emit(
                out,
                at,
                "SK4003",
                message,
                "Use a selector the native matcher supports.",
            );
        }
        for rule in engine.rules {
            for reason in rule.diagnostics.iter().flat_map(|list| list.iter()) {
                if !common
                    .as_deref()
                    .is_some_and(|messages| messages.contains(reason))
                {
                    emit(
                        out,
                        at,
                        COMPAT,
                        reason,
                        "Check the matched selector and declaration in the native inspector.",
                    );
                }
            }
            if matches!(
                rule.pseudo,
                Some(crate::PseudoElement::Before | crate::PseudoElement::After)
            ) && (rule.states != 0 || rule.ancestor.is_some())
            {
                emit(
                    out,
                    at,
                    SINCE,
                    "An interaction state selecting a generated box requires Skathi 0.6.",
                    VERSION_HELP,
                );
            }
        }
    }
    visit(
        nodes,
        tailwind,
        false,
        Some(&style.selectors.0),
        targets,
        out,
    );
}

/// A colour brighter than SDR white that the renderer clips: written in a form that clips, past the
/// cap, or painted into inline SVG, which is rasterised in 8 bits.
fn above_white(name: &str, value: &str, at: (usize, usize), out: &mut Vec<Diagnostic>) {
    use mapper::AboveWhite;
    let svg_paint = matches!(
        name,
        "fill" | "stroke" | "stop-color" | "flood-color" | "lighting-color"
    );
    let (message, help) = match mapper::above_white(value) {
        None => return,
        Some(AboveWhite::Clipped) => (
            format!("`{value}` is clipped at SDR white"),
            "Only a colour that computes to `color(srgb …)` or `color(srgb-linear …)` keeps light above SDR white: write it as `color(srgb-linear r g b)`, in multiples of SDR white, or mix it `in srgb-linear`.".to_string(),
        ),
        Some(AboveWhite::Capped) => (
            format!("`{value}` is brighter than the brightest colour the renderer keeps"),
            format!("Colours stop at `color(srgb-linear {0} {0} {0})`, {0} times SDR white.", mapper::HDR_LIGHT_MAX),
        ),
        Some(AboveWhite::Kept) if svg_paint => (
            format!("`{name}: {value}` is clipped at SDR white on inline SVG"),
            "Inline SVG is rasterised in 8 bits unless every shape in it is painted with `currentColor`. Paint the shapes with `currentColor` and set `color` on the SVG to the bright colour.".to_string(),
        ),
        Some(AboveWhite::Kept) => return,
    };
    emit(out, at, ABOVE_WHITE, message, help);
}

fn declaration(
    name: &str,
    raw: &str,
    context: &InlineStyle,
    targets: Targets,
    at: (usize, usize),
    out: &mut Vec<Diagnostic>,
) {
    use catalog::Status;
    use mapper::Verdict;
    let value = raw.trim();
    if crate::prefix::inert_twin(name) {
        return;
    }
    let lower = value.to_ascii_lowercase();
    let base = name
        .strip_prefix("-webkit-")
        .filter(|base| catalog::webkit_applied(base))
        .unwrap_or(name);
    let entry = catalog::entry(base);
    if lower == "inherit"
        && !mapper::inherits(base)
        && base != "zoom"
        && !mapper::inherits_paint(base)
        && !name.contains("radius")
        && !name.starts_with("corner-")
        && entry.is_some_and(|e| e.status != catalog::Status::Unsupported)
    {
        emit(
            out,
            at,
            "SK4002",
            format!("the renderer does not apply `{name}: inherit`"),
            mapper::INHERIT_DROPPED,
        );
        return;
    }
    if lower == "revert-layer" {
        emit(
            out,
            at,
            "SK4002",
            format!("Check the cascade for `{name}: revert-layer`"),
            "Use explicit longhands when resetting a shorthand across layers.",
        );
        return;
    }
    if name.starts_with("--")
        || matches!(
            lower.as_str(),
            "" | "inherit" | "initial" | "unset" | "revert" | "revert-layer"
        )
    {
        return;
    }
    if name == "-webkit-font-smoothing" {
        emit(
            out,
            at,
            "SK4008",
            "`-webkit-font-smoothing` is the prefixed spelling of `font-smoothing`",
            format!("Write `font-smoothing: {value}`."),
        );
    }
    if entry.is_some_and(|e| e.status == Status::Unsupported) {
        if (matches!(lower.as_str(), "none" | "auto" | "normal")
            && !(base == "text-justify" && lower == "none"))
            || matches!(
                (base, lower.as_str()),
                ("direction", "ltr")
                    | ("writing-mode", "horizontal-tb")
                    | ("backface-visibility", "visible")
                    | ("transform-style", "flat")
                    | ("border-collapse", "separate")
                    | ("text-orientation", "mixed")
            )
        {
            return;
        }
        emit(out, at, "SK4001", format!("`{name}` is not supported: this declaration has no effect"), format!("Remove this declaration or guard the browser version with `@supports ({name}: {value})`."));
        return;
    }
    let percentage_basis = crate::container::PercentBasis::enter(None);
    let verdict = mapper::verdict(name, value);
    let compares_percentages = percentage_basis.read();
    drop(percentage_basis);
    if matches!(verdict, Verdict::Dropped | Verdict::Invalid)
        || entry.is_some_and(|e| matches!(e.status, Status::Dropped | Status::Ignored))
    {
        return;
    }
    let rejected = match verdict {
        Verdict::Rejected(msg) => Some(msg),
        // Substitution defers mapping until the cascade. An unknown property still has no mapper,
        // independent of the value the element supplies.
        Verdict::Applied if entry.is_none() && lower.contains("var(") => {
            match mapper::verdict(name, "0") {
                Verdict::Rejected(reason) if reason.starts_with("property not mapped") => {
                    Some(reason)
                }
                _ => None,
            }
        }
        _ if entry.is_some_and(|e| e.refused.iter().any(|v| v.eq_ignore_ascii_case(value))) => {
            Some(entry.unwrap().note.into())
        }
        _ => None,
    };
    if let Some(reason) = rejected {
        let code = if entry.is_none() && reason.contains("property not mapped") {
            "SK4001"
        } else {
            "SK4002"
        };
        emit(
            out,
            at,
            code,
            format!("the renderer does not fully apply `{name}: {value}`"),
            reason,
        );
        return;
    }
    above_white(base, value, at, out);
    let style = context.refinement.as_deref();
    if matches!(base, "grid-template-columns" | "grid-template-rows")
        && !style.is_some_and(|s| s.display == Some(gpui::Display::GridLanes))
    {
        let inline = crate::parse_inline_style(&format!("{base}:{value}"), &mut Vec::new());
        inline
            .extras
            .resolve_lane_templates(&mut Default::default(), |msg| {
                emit(
                    out,
                    at,
                    "SK4002",
                    msg,
                    "Use fixed auto-repeat tracks for an ordinary grid.",
                )
            });
    }
    let feature = match base {
        "mix-blend-mode" if lower == "plus-lighter" && !targets.snapshots => {
            emit(
                out,
                at,
                COMPAT,
                "In an app stylesheet, `mix-blend-mode: plus-lighter` blends only the old and new view transition snapshots.",
                "Apply the blend mode to ::view-transition-old() or ::view-transition-new().",
            );
            return;
        }
        "filter"
            if !targets.svg
                && !style.is_some_and(opaque_background)
                && crate::parse_inline_style(&format!("{name}:{value}"), &mut Vec::new())
                    .extras
                    .drop_shadow
                    .is_some() =>
        {
            emit(
                out,
                at,
                COMPAT,
                DROP_SHADOW,
                "Check the computed background, or use box-shadow on the box.",
            );
            return;
        }
        "fill" | "stroke" => {
            let parsed = crate::parse_inline_style(&format!("{name}:{value}"), &mut Vec::new());
            if parsed.extras.fill == Some(SvgPaint::Server)
                || parsed.extras.stroke == Some(SvgPaint::Server)
            {
                emit(
                    out,
                    at,
                    COMPAT,
                    format!("`{name}: {value}` can render in currentColor on inline SVG shapes"),
                    PAINT_SERVER,
                );
            }
            return;
        }
        "display"
            if needs_line_box(
                crate::parse_inline_style(&format!("{name}:{value}"), &mut Vec::new())
                    .extras
                    .inline_level,
                style,
            ) =>
        {
            emit(
                out,
                at,
                COMPAT,
                INLINE_LEVEL,
                "Check the surrounding layout, or give the inline box a width.",
            );
            return;
        }
        "transition" if lower.contains("var(") => "a transition list with var()",
        "stop-color" | "stop-opacity" => "CSS gradient stop paint on inline SVG",
        "position" if lower == "relative" && context.extras.z_index.flatten().unwrap_or(0) == 0 => {
            "positioned paint order for relative boxes with z-index auto or zero"
        }
        _ if compares_percentages => "percentage comparisons in sizing properties",
        _ => return,
    };
    emit(
        out,
        at,
        SINCE,
        format!("Rendering {feature} requires Skathi 0.6."),
        VERSION_HELP,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decl(name: &str, value: &str, start: usize) -> Node {
        Node::Declaration {
            name: name.into(),
            value: value.into(),
            important: false,
            start,
            end: start + name.len(),
        }
    }

    #[test]
    fn reports_every_occurrence_including_unmapped_properties_with_variables() {
        let out = inspect(&Block {
            nodes: vec![
                decl("float", "var(--side)", 4),
                decl("float", "left", 41),
                decl("unimplemented-shape", "var(--side)", 49),
                decl(
                    "filter",
                    "drop-shadow(0 1px 2px black) drop-shadow(0 0 6px black)",
                    60,
                ),
            ],
            tag: None,
            tailwind: false,
        });
        assert_eq!(
            out.iter().map(|d| (d.code, d.start)).collect::<Vec<_>>(),
            [
                ("SK4001", 4),
                ("SK4001", 41),
                ("SK4001", 49),
                ("SK4002", 60)
            ]
        );
        assert!(out[3].help.contains("second drop-shadow"));
    }

    #[test]
    fn property_registration_uses_the_native_collector() {
        let register = |syntax: &str, initial: &str| Node::At {
            name: "property".into(),
            params: "--fade".into(),
            body: Some(format!(
                "syntax: \"<{syntax}>\"; inherits: false; initial-value: {initial}"
            )),
            nodes: Vec::new(),
            start: 5,
            end: 14,
        };
        let out = inspect(&Block {
            nodes: vec![register("percentage", "0%"), register("length", "0px")],
            tag: None,
            tailwind: false,
        });
        assert!(out.is_empty());
    }

    #[test]
    fn intrinsic_auto_repeat_requires_a_lane_container() {
        for display in ["grid", "grid-lanes", "block grid-lanes"] {
            let findings = inspect(&Block {
                nodes: vec![
                    decl("display", display, 0),
                    decl("grid-template-columns", "repeat(auto-fill,auto)", 12),
                ],
                tag: None,
                tailwind: false,
            });
            assert_eq!(
                findings.iter().any(|d| d.start == 12 && d.code == "SK4002"),
                display == "grid"
            );
        }
    }

    #[test]
    fn explicit_justification_modes_get_an_advisory() {
        for mode in ["inter-word", "inter-character", "none"] {
            let notes = inspect(&Block {
                nodes: vec![decl("text-justify", mode, 0)],
                tag: None,
                tailwind: false,
            });
            assert!(notes.iter().any(|n| n.code == "SK4001"), "{mode}");
        }
    }

    #[test]
    fn prefixed_masks_keep_the_cascade_advisory() {
        for keyword in ["inherit", "revert-layer"] {
            let notes = inspect(&Block {
                nodes: vec![decl("-webkit-mask-image", keyword, 0)],
                tag: None,
                tailwind: false,
            });
            assert!(notes.iter().any(|n| n.code == "SK4002"), "{keyword}");
        }
    }

    #[test]
    fn colours_above_white_that_clip_are_reported() {
        let codes = |name: &str, value: &str| {
            inspect(&Block {
                nodes: vec![decl(name, value, 0)],
                tag: None,
                tailwind: false,
            })
            .into_iter()
            .filter(|d| d.code == ABOVE_WHITE)
            .count()
        };
        assert_eq!(codes("color", "color(srgb-linear 2 2 2)"), 0);
        assert_eq!(codes("color", "color(srgb 1.2 1 1)"), 0);
        assert_eq!(
            codes("color", "color(display-p3 1 0 0)"),
            0,
            "only out of gamut"
        );
        assert_eq!(codes("color", "color(display-p3 2 2 2)"), 1);
        assert_eq!(codes("color", "color(xyz-d65 0.95 1.5 1.1)"), 1);
        assert_eq!(codes("color", "color(srgb-linear 20 20 20)"), 1);
        assert_eq!(codes("box-shadow", "0 0 4px color(rec2020 3 3 3)"), 1);
        assert_eq!(
            codes(
                "background",
                "linear-gradient(white, color(srgb-linear 4 4 4))"
            ),
            0
        );
        assert_eq!(codes("fill", "color(srgb-linear 2 2 2)"), 1);
        assert_eq!(codes("fill", "currentColor"), 0);
        assert_eq!(
            codes("color", "light-dark(white, color(srgb-linear 2 2 2))"),
            0
        );
        // Strings and `url()` are not colours.
        assert_eq!(
            codes("background-image", "url(\"color(display-p3 2 2 2).png\")"),
            0
        );
        assert_eq!(
            codes("background-image", "url(color(display-p3 2 2 2).png)"),
            0
        );
        assert_eq!(codes("content", "\"color(display-p3 2 2 2)\""), 0);
        // A mix or a relative colour is judged by what it computes to.
        assert_eq!(
            codes(
                "color",
                "color-mix(in srgb-linear, color(srgb-linear 4 4 4), black)"
            ),
            0
        );
        assert_eq!(
            codes("color", "color-mix(in srgb, color(srgb 2 2 2), black)"),
            1
        );
        assert_eq!(
            codes("color", "color-mix(in oklab, color(srgb 2 2 2), black)"),
            1
        );
        assert_eq!(
            codes("color", "rgb(from color(srgb-linear 4 4 4) r g b)"),
            1
        );
        assert_eq!(codes("color", "color-mix(in srgb, white, black)"), 0);
        assert_eq!(
            codes(
                "color",
                "color(from color(srgb-linear 4 4 4) srgb-linear r g b)"
            ),
            0
        );
    }

    #[test]
    fn state_advisories_come_from_the_compiled_rule() {
        let nodes = vec![Node::Rule {
            selector: ".card:hover".into(),
            nodes: vec![decl("transition", "opacity 20ms", 8)],
            start: 0,
            end: 11,
        }];
        let out = inspect(&Block {
            nodes,
            tag: None,
            tailwind: false,
        });
        assert!(out
            .iter()
            .any(|d| d.code == COMPAT && d.message.contains("transition")));
    }

    #[test]
    fn only_comparisons_that_read_the_containing_block_need_the_new_host() {
        let out = inspect(&Block {
            nodes: vec![
                decl("width", "min(100%,200px)", 1),
                decl("height", "25%", 15),
                decl("max-width", "calc(100% - 2px)", 33),
            ],
            tag: None,
            tailwind: false,
        });
        assert_eq!(
            out.iter().map(|d| (d.code, d.start)).collect::<Vec<_>>(),
            [(SINCE, 1)]
        );
    }
}
