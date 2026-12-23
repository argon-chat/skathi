use super::*;
use std::collections::BTreeSet;

fn generate(args: &[&str]) -> String {
    let result = std::process::Command::new("bun")
        .arg("scripts/tailwind-fixture.ts")
        .args(args)
        .current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .output()
        .expect("Install Bun to run the Tailwind CSS fixture");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

fn fixture() -> &'static std::path::Path {
    static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| generate(&[]).trim().into())
}

#[test]
fn trail_page() {
    fixture();
    let engine = Engine::compile(&generate(&["--page"]));
    let mut d = doc();
    d.nodes[1].1 =
        "flex flex-col gap-4 bg-white p-4 text-slate-900 sm:p-6 dark:bg-slate-900 dark:text-white";
    d.nodes[2].1 = "grid grid-cols-1 gap-4 sm:grid-cols-2";
    d.nodes[3].1 = "bg-brand p-4 text-white";
    d.nodes[4].1 = "text-3xl";
    let narrow = cascade(&engine, &d, &env_at(639., false, false));
    let wide = cascade(&engine, &d, &env_at(640., true, false));
    assert_eq!(narrow[0].base.display, Some(gpui::Display::Flex));
    assert_eq!(narrow[0].base.padding.left, Some(gpui::px(16.).into()));
    assert_eq!(wide[0].base.padding.left, Some(gpui::px(24.).into()));
    assert!(narrow[0].base.background.is_some() && wide[0].base.background.is_some());
    assert_ne!(narrow[0].base.background, wide[0].base.background);
    assert_ne!(narrow[0].base.text.color, wide[0].base.text.color);
    assert_eq!(wide[1].base.display, Some(gpui::Display::Grid));
    assert_eq!(narrow[1].base.grid_cols.map(|t| t.repeat), Some(1));
    assert_eq!(wide[1].base.grid_cols.map(|t| t.repeat), Some(2));
    assert!(wide[2].base.background.is_some());
    assert_eq!(wide[3].font_size, 30.);
    for (class, state, opacity) in [
        ("valid:opacity-90", ":valid", 0.9),
        ("invalid:opacity-80", ":invalid", 0.8),
        ("user-valid:opacity-70", ":user-valid", 0.7),
        ("user-invalid:opacity-60", ":user-invalid", 0.6),
        ("in-range:opacity-50", ":in-range", 0.5),
        ("out-of-range:opacity-40", ":out-of-range", 0.4),
        ("placeholder-shown:opacity-30", ":placeholder-shown", 0.3),
    ] {
        d.nodes[4] = ("input", class, 1, vec![(state, "")]);
        let result = cascade(&engine, &d, &Env::default());
        assert_eq!(result[3].base.opacity, Some(opacity), "{class}");
    }
}

#[test]
#[ignore]
fn tailwind_timing() {
    let sheet = std::fs::read_to_string(fixture().join("flat.css")).unwrap();
    let start = sheet.find("@layer properties {").unwrap();
    let end = sheet.find("@layer theme {").unwrap();
    let mut reduced = sheet.clone();
    reduced.replace_range(start..end, "");
    for (name, css) in [("with reset", &sheet), ("without reset", &reduced)] {
        let engine = Engine::compile(css);
        let mut d = doc();
        d.nodes[4].1 = "text-3xl p-4 rounded-lg";
        let env = Env::default();
        let parent = cascade(&engine, &d, &env)[0].vars.clone();
        for _ in 0..5 {
            let now = Instant::now();
            for _ in 0..1000 {
                std::hint::black_box(engine.compute_node(
                    DocRef { doc: &d, i: 4 },
                    None,
                    &parent,
                    None,
                    &env,
                    &mut Vec::new(),
                ));
            }
            eprintln!("{name} {:?}", now.elapsed());
        }
    }
}

#[test]
fn imported_utilities_participate_in_the_cascade() {
    let output = std::process::Command::new("bun")
        .current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .args([
            "-e",
            r#"
            import {inlineCssImports} from './packages/cli/vitecompat';
            const css = '@layer base, utilities; @import "./utilities.css" layer(utilities);'
                + '@layer base { .box.box { opacity: .1 } }';
            const file = process.cwd() + '/crates/sk-css/tests/tailwind/main.css';
            console.log(inlineCssImports(css, file, process.cwd(), console.error));
        "#,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let engine = Engine::compile(&String::from_utf8(output.stdout).unwrap());
    let state = engine.compute(box_node(), None, &Env::default());
    assert_eq!(state.base.opacity, Some(0.7));
}

#[test]
fn resolved_tailwind_declarations() {
    let dir = fixture();
    let sheet = std::fs::read_to_string(dir.join("flat.css")).unwrap();
    let candidates = std::fs::read_to_string(dir.join("candidates.txt")).unwrap();
    let env = Env::default();
    AUDIT.set(true);
    let engine = Engine::compile(&sheet);
    AUDIT.set(false);
    assert!(!engine.rules.iter().any(|r| r
        .normal_custom
        .as_ref()
        .is_some_and(|ds| ds.iter().any(|(n, _)| n.starts_with("--tw-")))
        && sel_text(&r.selector) == "*"));
    assert!(!engine.conditions.iter().any(media::Cond::has_unknown));
    assert!(!engine.diagnostics.iter().any(|d| d.starts_with("@media ")));
    let mut doc = doc();
    doc.nodes[1].1 = "group";
    doc.nodes[2].1 = "peer";
    let parent = cascade(&engine, &doc, &env)[0].vars.clone();
    let mut failed = BTreeSet::new();
    for class in candidates.lines() {
        doc.nodes[4].1 = class;
        let node = DocRef { doc: &doc, i: 4 };
        let state = engine.compute_node(node, None, &parent, None, &env, &mut Vec::new());
        if matches!(class, "from-current" | "via-current" | "to-current") {
            let stop = class.strip_suffix("-current").unwrap();
            let name = format!("--tw-gradient-{stop}");
            assert!(
                state
                    .vars
                    .get(&name)
                    .is_some_and(|v| v.eq_ignore_ascii_case("currentcolor")),
                "{class}"
            );
        }
        if matches!(class, "scrollbar-thumb-current" | "scrollbar-track-current") {
            assert!(state.extras.scrollbar_color.is_some(), "{class}");
        }
        if class == "bg-linear-30" {
            let position = state.vars.get("--tw-gradient-position").unwrap();
            assert_eq!(
                position.contains("oklab"),
                supports_condition_text("(background-image:linear-gradient(in lab, red, red))")
            );
        }
        if class == "text-3xl" {
            assert_eq!(state.font_size, 30.);
        }
        for rule in engine.matched_rules(node, &env) {
            if rule.layer_rank == 0 {
                continue;
            }
            for (name, raw, _) in rule.declarations {
                if name.starts_with("--") {
                    continue;
                }
                let resolved = state.vars.resolve_value(&raw, &env);
                if !resolved.is_some_and(|v| match mapper::verdict(&name, &v) {
                    mapper::Verdict::Applied => true,
                    mapper::Verdict::Inert => crate::prefix::inert_twin(&name),
                    _ => false,
                }) {
                    failed.insert(format!("{name}: {}", raw.replace(['\n', '\r'], " ")));
                }
            }
        }
    }
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tailwind/unapplied.txt");
    let mut groups = std::collections::BTreeMap::new();
    for declaration in &failed {
        let (property, _) = declaration.split_once(':').unwrap();
        let (count, hash) = groups
            .entry(property)
            .or_insert((0usize, 0xcbf29ce484222325u64));
        *count += 1;
        // FNV-1a over the sorted, newline-delimited declarations is stable across targets.
        for byte in declaration.bytes().chain([b'\n']) {
            *hash = (*hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
        }
    }
    eprintln!("{} unapplied property groups", groups.len());
    let actual = groups
        .iter()
        .map(|(name, (count, hash))| format!("{name} {count} {hash:016x}\n"))
        .collect::<String>();
    if std::env::var_os("SK_UPDATE_TAILWIND").is_some() {
        std::fs::write(&path, &actual).unwrap();
    }
    assert_eq!(
        actual,
        std::fs::read_to_string(path).unwrap().replace("\r\n", "\n"),
        "Inspect changed groups and use SK_UPDATE_TAILWIND=1 to accept a new baseline"
    );
}

#[test]
fn trail_variants_use_the_native_cascade() {
    fixture();
    for args in [&["--page"][..], &["--page", "--nested"]] {
        check_variants(&Engine::compile(&generate(args)));
    }
}

fn check_variants(engine: &Engine) {
    let mut d = doc();
    d.nodes[1].1 = "group";
    d.nodes[2].1 = "peer";
    d.nodes[3].1 = "peer-hover:opacity-70 peer-focus:opacity-60";
    d.nodes[4] = (
        "input",
        "required:opacity-90 not-focus:p-2",
        1,
        vec![("required", "")],
    );
    let env = Env::default();
    let vars = cascade(&engine, &d, &env)[0].vars.clone();
    let probe = |i, hovered: &[usize], focused| {
        engine.compute_node(
            CascadeRef(LiveRef {
                r: DocRef { doc: &d, i },
                hovered,
                focused,
                keyboard: true,
            }),
            None,
            &vars,
            None,
            &env,
            &mut Vec::new(),
        )
    };
    assert_eq!(probe(3, &[2], 0).base.opacity, Some(0.7));
    assert_eq!(probe(3, &[], 2).base.opacity, Some(0.6));
    assert_eq!(probe(4, &[], 0).base.opacity, Some(0.9));
    assert_ne!(
        probe(4, &[], 0).base.padding.left,
        probe(4, &[], 4).base.padding.left
    );
    d.nodes[4] = ("details", "open:opacity-80", 1, vec![]);
    assert_ne!(cascade(engine, &d, &env)[3].base.opacity, Some(0.8));
    d.nodes[4].3.push(("open", ""));
    assert_eq!(cascade(engine, &d, &env)[3].base.opacity, Some(0.8));
    d.nodes[3].1 = "group-hover:opacity-80 group-focus:opacity-90";
    let states = cascade(&engine, &d, &env);
    assert_eq!(states[2].group_hover.as_ref().unwrap().1.opacity, Some(0.8));
    assert_eq!(
        states[2]
            .group_focus
            .as_ref()
            .unwrap()
            .focus
            .as_ref()
            .unwrap()
            .1
            .opacity,
        Some(0.9)
    );
}

#[test]
fn wrappers_keep_specificity_and_index_keys() {
    for selector in [
        ":is(:where(.group):hover .tab)",
        ".tab:is(:where(.group):hover *)",
        ".tab:where(.group:hover *)",
        ":where(.group > :not(:last-child))",
        ":is(.group > *)",
        ":is(.group *)",
    ] {
        let engine = Engine::compile(&format!("{selector} {{opacity:.4}}"));
        let mut d = doc();
        d.nodes[1].1 = "group";
        let state = &cascade(&engine, &d, &Env::default())[1];
        assert_eq!(
            state
                .group_hover
                .as_ref()
                .and_then(|(_, s)| s.opacity)
                .or(state.base.opacity),
            Some(0.4),
            "{selector}"
        );
        assert!(
            !matches!(
                bucket_of(&engine.rules.last().unwrap().selector),
                Bucket::Any
            ),
            "{selector}"
        );
    }
    let engine = Engine::compile(
        ".tab{opacity:.7} :where(#id,.tab){opacity:.3} :is(.tab,#bad:unknown){opacity:.6} .tab{opacity:.5}"
    );
    assert_eq!(
        cascade(&engine, &doc(), &Env::default())[1].base.opacity,
        Some(0.5)
    );
    let engine = Engine::compile(":is(.tab,#id){opacity:.3} .tab{opacity:.7}");
    assert_eq!(
        cascade(&engine, &doc(), &Env::default())[1].base.opacity,
        Some(0.3)
    );
}

#[test]
fn named_and_negated_states() {
    let mut d = doc();
    d.nodes[1].1 = "group";
    d.nodes[2].1 = "peer/name";
    for (selector, hovered, focused) in [
        (r":where(.peer\/name):hover ~ .tab", &[2][..], 0),
        (".tab:not(*:hover)", &[], 0),
        (".tab:not(:focus)", &[], 0),
        (".tab:is(:where(.group):not(:hover) *)", &[], 0),
        (r".tab:is(:where(.peer\/name):not(:checked) ~ *)", &[], 0),
        (".tab:where(:focus *)", &[], 1),
    ] {
        let engine = Engine::compile(&format!("{selector}{{opacity:.3}}"));
        let state = engine.compute_node(
            CascadeRef(LiveRef {
                r: DocRef { doc: &d, i: 3 },
                hovered,
                focused,
                keyboard: true,
            }),
            None,
            &Rc::default(),
            None,
            &Env::default(),
            &mut Vec::new(),
        );
        assert_eq!(
            state
                .group_focus
                .as_ref()
                .and_then(|g| g.focus.as_ref())
                .and_then(|(_, s)| s.opacity)
                .or(state.base.opacity),
            Some(0.3),
            "{selector}"
        );
    }
}

#[test]
fn attribute_states_and_parts_follow_control_types() {
    let mut d = doc();
    d.nodes[1].0 = "form";
    d.nodes[2] = ("button", "", 1, vec![]);
    d.nodes[3] = ("textarea", "", 1, vec![("readonly", "")]);
    d.nodes[4] = (
        "input",
        "",
        1,
        vec![("required", ""), ("type", "checkbox"), ("checked", "")],
    );
    let q = |s| query_all(s, &refs(&d)).unwrap().matched;
    assert_eq!(q(":required"), [3]);
    assert_eq!(q(":optional"), [2]);
    assert_eq!(q(":default"), [1, 3]);
    assert_eq!(q(":read-only"), [0, 1, 2, 3]);
    assert!(q(":read-write, :visited, :target, :autofill, :popover-open, :dir(rtl)").is_empty());
    assert_eq!(q(":is(:unknown,textarea):dir(ltr)"), [2]);
    d.nodes[2] = ("li", "", 1, vec![]);
    d.nodes[3] = ("details", "", 1, vec![("open", "")]);
    d.nodes[4] = ("input", "", 1, vec![]);
    assert_eq!(query_all(":read-write", &refs(&d)).unwrap().matched, [3]);
    let engine = Engine::compile("li::marker{color:red} details:open::details-content{opacity:.3}");
    let states = cascade(&engine, &d, &Env::default());
    assert!(states[1].marker.as_ref().unwrap().text.color.is_some());
    assert_eq!(
        states[2].details_content.as_ref().unwrap().opacity,
        Some(0.3)
    );
    d.nodes[3].3.clear();
    assert!(cascade(&engine, &d, &Env::default())[2]
        .details_content
        .is_none());
    assert!(query_all(":open", &refs(&d)).unwrap().matched.is_empty());
}

#[test]
fn complex_arguments_match_their_own_ancestry() {
    let mut d = doc();
    d.nodes[1].1 = "a card";
    d.nodes[2].1 = "x dark";
    d.nodes[3] = ("h2", "b title", 2, vec![]);
    for sheet in [
        ".x :is(.a .b) {opacity:.4}",
        ".x > :is(.a .b) {opacity:.4}",
        ".x > :where(.a .b) {opacity:.4}",
        ".card .title { .dark & {opacity:.4} }",
    ] {
        let engine = Engine::compile(sheet);
        assert_eq!(
            cascade(&engine, &d, &Env::default())[2].base.opacity,
            Some(0.4),
            "{sheet}"
        );
    }
}

#[test]
fn unsupported_alternatives_still_contribute_specificity() {
    let engine =
        Engine::compile(":is(.tab, #b:nth-child(2 of .x)){opacity:.3} .tab.tab{opacity:.7}");
    assert!(!engine.diagnostics.is_empty());
    assert_eq!(
        cascade(&engine, &doc(), &Env::default())[1].base.opacity,
        Some(0.3)
    );
}

#[test]
fn editable_ancestors_do_not_make_checkbox_inputs_writable() {
    let mut d = doc();
    d.nodes[1].3.push(("contenteditable", "true"));
    d.nodes[4] = ("input", "", 1, vec![("type", "checkbox")]);
    assert_eq!(query_all(":read-only", &refs(&d)).unwrap().matched, [3]);
}

#[test]
fn bare_pseudo_parts_do_not_share_ineligible_styles() {
    let mut d = doc();
    d.nodes[2].0 = "div";
    d.nodes[3].0 = "li";
    d.nodes[4].0 = "details";
    let engine = Engine::compile("::marker{color:red} ::details-content{opacity:.5}");
    let states = cascade(&engine, &d, &Env::default());
    assert!(states[1].marker.is_none() && states[1].details_content.is_none());
    assert!(states[2].marker.is_some() && states[2].details_content.is_none());
    assert!(states[3].marker.is_none() && states[3].details_content.is_some());
}

#[test]
fn transform_box_changes_percentage_translation_and_origin_at_device_scale() {
    use gpui::{point, px, size, Bounds};
    let bounds = Bounds::new(point(px(10.), px(10.)), size(px(100.), px(60.)));
    for (name, width, left) in [
        ("content-box", 66., 22.),
        ("fill-box", 66., 22.),
        ("border-box", 100., 10.),
        ("view-box", 100., 10.),
        ("stroke-box", 100., 10.),
    ] {
        let cs=animated(&format!(".box {{ border:2px solid; padding: 0 20px 0 10px; transform-box:{name}; transform-origin:0 0; translate:50% 0; scale:2 }}"));
        let mut style = gpui::Style::default();
        style.refine(&cs.base);
        let matrix = style.transform_matrix(bounds, 2.);
        let at = matrix.apply(point(px(left * 2.), px(24.)));
        assert_eq!(at.x, px(left * 2. + width), "{name}");
    }
}

#[test]
fn trail_layout_extras() {
    for args in [&["--page"][..], &["--page", "--nested"]] {
        let engine = Engine::compile(&generate(args));
        let mut d = doc();
        d.nodes[1].1 = "bg-brand border-red-500 outline-blue-500";
        d.nodes[3].1 = "border-inherit bg-inherit outline-inherit box-decoration-clone [zoom:125%]";
        let mut colors = cascade(&engine, &d, &Env::default());
        assert_eq!(colors[2].extras.clone_decoration, Some(true));
        assert_eq!(colors[2].extras.zoom, Some(1.25));
        let parent = colors[0].base.clone();
        resolve_inherited_paint(&mut colors[2], Some(&parent), None);
        let child = &colors[2].base;
        assert!(parent.background.is_some());
        assert_eq!(child.background, parent.background);
        assert_eq!(child.vn_border_colors, parent.vn_border_colors);
        assert_eq!(
            child.vn_outline.unwrap().color,
            parent.vn_outline.unwrap().color
        );
        d.nodes[2].1 =
            "overflow-auto scrollbar-gutter-both transform-content bg-clip-content outline-2 -outline-offset-2";
        let states = cascade(&engine, &d, &Env::default());
        let state = &states[1];
        assert_eq!(
            state.extras.scrollbar_gutter,
            Some(crate::ScrollbarGutter::Both)
        );
        assert_eq!(state.base.vn_outline.unwrap().offset, gpui::px(-2.));
        assert_eq!(
            state.extras.resolve_background_clips(&Default::default()),
            vec![gpui::VnClipBox::Content]
        );
        assert_eq!(
            state.base.vn_transform_box,
            Some(gpui::VnTransformBox::Content)
        );
    }
}

#[test]
fn arbitrary_properties_attach_an_animation_to_the_scroll() {
    use crate::timeline::{AnimationTimeline, Scroller, TimelineAxis};
    for args in [&["--page"][..], &["--page", "--nested"]] {
        let engine = Engine::compile(&generate(args));
        let mut d = doc();
        d.nodes[2].1 = "animate-[trail-progress_linear_both] [animation-timeline:scroll(root)] [animation-range:0_50%]";
        let states = cascade(&engine, &d, &Env::default());
        let [spec] = &states[1].animations[..] else {
            panic!("{:?}", states[1].animations)
        };
        assert_eq!(
            spec.timeline,
            AnimationTimeline::Scroll {
                scroller: Scroller::Root,
                axis: TimelineAxis::Block
            }
        );
        assert_eq!(crate::timeline::range_css(&spec.range), "0px 50%");
        assert!(engine
            .keyframes("trail-progress", &Env::default())
            .is_some());
    }
}

#[test]
fn nested_trail_length_transitions_in_both_page_builds() {
    for args in [&["--page"][..], &["--page", "--nested"]] {
        let engine = Engine::compile(&generate(args));
        let mut d = doc();
        d.nodes[2].1 =
            "trail w-(--trail-length) transition-[--trail-length] duration-300 ease-linear";
        let before = cascade(&engine, &d, &Env::default());
        d.nodes[2].1 = "trail complete w-(--trail-length) transition-[--trail-length] duration-300 ease-linear";
        let after = cascade(&engine, &d, &Env::default());
        let start = Instant::now();
        let mut animator = Animator::new();
        animator.on_computed(2, Some(&before[1]), &after[1], start);
        let at = start + Duration::from_millis(150);
        assert_eq!(
            animator
                .animated_variable(2, "--trail-length", at)
                .as_deref(),
            Some("80px")
        );
        let style = animator.overlay(2, &after[1].base, at).unwrap();
        assert_eq!(style.size.width, Some(gpui::px(80.).into()));
    }
}

#[test]
fn trail_lines() {
    use gpui::{BorderStyle as B, DecorationStyle as D};
    for args in [&["--page"][..], &["--page", "--nested"]] {
        let engine = Engine::compile(&generate(args));
        let mut d = doc();
        d.nodes[2].1 = "border-2 border-dotted overline decoration-dashed";
        d.nodes[3].1 = "border-4 border-double underline decoration-double";
        d.nodes[4].1 = "underline decoration-dotted text-justify";
        let states = cascade(&engine, &d, &Env::default());
        let a = &states[1].base;
        let b = &states[2].base;
        let c = &states[3].base;
        assert_eq!(a.vn_border_styles.top, Some(Some(B::Dotted.into())));
        assert_eq!(b.vn_border_styles.bottom, Some(Some(B::Double.into())));
        assert_eq!(a.text.underline.unwrap().lines, gpui::DecorationLines::Over);
        assert_eq!(a.text.underline.unwrap().style, D::Dashed);
        assert_eq!(b.text.underline.unwrap().style, D::Double);
        assert_eq!(c.text.underline.unwrap().style, D::Dotted);
        assert_eq!(c.text.text_align, Some(gpui::TextAlign::Justify));
        d.nodes[2].1 = "";
        for (classes, style) in [
            ("divide-x divide-dotted", B::Dotted),
            ("divide-x divide-double", B::Double),
        ] {
            d.nodes[1].1 = classes;
            let states = cascade(&engine, &d, &Env::default());
            assert_eq!(
                states[1].base.vn_border_styles.right,
                Some(Some(style.into()))
            );
        }
    }
}

#[test]
fn gradient_directions_and_mask_angles_apply_with_companion_stops() {
    let dir = fixture();
    let engine = Engine::compile(&std::fs::read_to_string(dir.join("flat.css")).unwrap());
    let candidates = std::fs::read_to_string(dir.join("candidates.txt")).unwrap();
    let mut checked = [0; 2];
    for utility in candidates.lines() {
        let name = utility.trim_start_matches('-');
        let stops = if name.starts_with("bg-linear-")
            || name.starts_with("bg-conic-")
            || matches!(name, "bg-radial" | "bg-conic")
        {
            "from-red-500 to-blue-500"
        } else if name
            .strip_prefix("mask-linear-")
            .is_some_and(|v| v.parse::<u16>().is_ok())
        {
            "mask-linear-from-0% mask-linear-to-100%"
        } else if name
            .strip_prefix("mask-conic-")
            .is_some_and(|v| v.parse::<u16>().is_ok())
        {
            "mask-conic-from-0% mask-conic-to-100%"
        } else {
            continue;
        };
        let classes = format!("{utility} {stops}");
        let mut d = doc();
        d.nodes[4].1 = &classes;
        let states = cascade(&engine, &d, &Env::default());
        let x = &states[3].extras;
        if name.starts_with("bg-") {
            assert!(
                x.background_images
                    .as_ref()
                    .is_some_and(|images| images
                        .iter()
                        .any(|g| g.background.live_stops().len() >= 2)),
                "{classes}"
            );
            checked[0] += 1;
        } else {
            assert!(
                x.resolve_mask_stack(&Default::default())
                    .is_some_and(|mask| mask.layers.iter().any(|g| match g {
                        PaintLayer::Gradient(bg) => bg
                            .live_stops()
                            .windows(2)
                            .any(|s| s[0].color.a != s[1].color.a),
                        _ => false,
                    })),
                "{classes}"
            );
            checked[1] += 1;
        }
    }
    assert_eq!(checked, [58, 36]);
}

#[test]
fn tailwind_sizing_and_text_resets() {
    let engine = Engine::compile(&std::fs::read_to_string(fixture().join("flat.css")).unwrap());
    for classes in [
        "h-lh min-h-lh max-h-lh leading-6 line-clamp-none normal-nums",
        "block-lh min-block-lh max-block-lh leading-6 line-clamp-none normal-nums",
    ] {
        let mut d = doc();
        d.nodes[4].1 = classes;
        let states = cascade(&engine, &d, &Env::default());
        let item = &states[3].base;
        assert_eq!(item.size.height, Some(gpui::px(24.).into()));
        assert_eq!(item.min_size.height, item.size.height);
        assert_eq!(item.max_size.height, item.size.height);
        assert_eq!(item.text.line_clamp, Some(0));
    }
}

#[test]
fn negative_tailwind_positions_use_integer_calculations() {
    use gpui::GridPlacement::Line;
    let engine = Engine::compile(&std::fs::read_to_string(fixture().join("flat.css")).unwrap());
    let mut d = doc();
    d.nodes[4].1 = "-col-start-3 -col-end-1 -row-start-4 -row-end-2 -order-12 -z-10";
    let states = cascade(&engine, &d, &Env::default());
    let item = &states[3];
    assert_eq!(item.base.vn_order, Some(-12));
    assert_eq!(item.extras.z(), Some(-10));
    let lines = item.base.grid_location.as_ref().unwrap();
    assert_eq!(lines.column, Line(-3)..Line(-1));
    assert_eq!(lines.row, Line(-4)..Line(-2));
}

#[test]
fn trail_layout_and_text_utilities() {
    fixture();
    let engine = Engine::compile(&generate(&["--page"]));
    let mut d = doc();
    d.nodes[1].1 = "flex w-fit border-x-2 rounded-s-lg place-content-center";
    d.nodes[2].1 = "size-10 place-self-center rounded-full scale-90";
    d.nodes[3].1 = "box-content rounded-ss-lg scale-x-75 indent-2 text-balance";
    d.nodes[4].1 = "caret-red-500 text-clip -underline-offset-2";
    let states = cascade(&engine, &d, &Env::default());
    let root = &states[0].base;
    assert_eq!(root.border_widths.left, Some(gpui::px(2.).into()));
    assert_eq!(root.border_widths.right, root.border_widths.left);
    assert_eq!(root.corner_radii.top_left, Some(gpui::px(8.).into()));
    assert_eq!(root.align_content, Some(gpui::AlignContent::Center));
    assert!(
        matches!(root.size.width, Some(gpui::Length::VnCalcSize(c)) if c.basis == gpui::VnSizeBasis::FitContent)
    );
    let badge = &states[1].base;
    assert_eq!(badge.vn_scale, Some(Some((0.9, 0.9))));
    assert_eq!(badge.vn_justify_self, Some(gpui::AlignSelf::Center));
    let mut style = gpui::Style::default();
    style.refine(badge);
    assert_eq!(
        style
            .corner_radii_for(gpui::size(gpui::px(40.), gpui::px(40.)), gpui::px(16.))
            .top_left,
        gpui::px(20.)
    );
    let label = &states[2].base;
    assert_eq!(label.vn_scale, Some(Some((0.75, 1.))));
    assert_eq!(label.vn_content_box, Some(true));
    assert_eq!(label.text.vn_text_indent, Some(gpui::px(8.).into()));
    assert_eq!(label.text.vn_balance, Some(true));
    assert_eq!(label.corner_radii.top_left, root.corner_radii.top_left);
    let input = &states[3];
    assert!(input.base.text.vn_caret_color.flatten().is_some());
    assert_eq!(
        input.base.text.text_overflow,
        Some(gpui::TextOverflow::Clip)
    );
    assert_eq!(input.extras.underline_offset, Some(-2.));
    for reverse in [false, true] {
        d.nodes[1].1 = if reverse {
            "divide-x divide-y divide-x-reverse divide-y-reverse"
        } else {
            "divide-x divide-y"
        };
        let row = cascade(&engine, &d, &Env::default());
        let child = &row[1].base.border_widths;
        let (start, end) = if reverse { (1., 0.) } else { (0., 1.) };
        assert_eq!(child.left, Some(gpui::px(start).into()));
        assert_eq!(child.right, Some(gpui::px(end).into()));
        assert_eq!(child.top, Some(gpui::px(start).into()));
        assert_eq!(child.bottom, Some(gpui::px(end).into()));
    }
}

#[test]
fn individual_scale_composes_and_animates() {
    use gpui::{point, px, size, Bounds};
    let cs = animated(".box { --x:200%; transform-origin:0 0; translate: 10px 20px 2px; rotate:90deg; scale:var(--x) 3 4; transform:translateX(1px) }");
    let mut style = gpui::Style::default();
    style.refine(&cs.base);
    let m = style.transform_matrix(
        Bounds::new(point(px(0.), px(0.)), size(px(80.), px(40.))),
        1.,
    );
    let p = m.apply(point(px(1.), px(1.)));
    assert!(
        (f32::from(p.x) - 7.).abs() < 0.001 && (f32::from(p.y) - 24.).abs() < 0.001,
        "{p:?}"
    );
    let old = animated(".box { scale:none }");
    let new = animated(".box { scale: 2; transition:scale 1s linear }");
    let mut a = Animator::new();
    let now = Instant::now();
    a.on_computed(1, Some(&old), &new, now);
    let engine = Engine::compile(
        "@keyframes grow { from {scale:1} to {scale:200% 3} } .box { animation:grow 1s linear }",
    );
    let cs = engine.compute(box_node(), None, &Env::default());
    a.on_computed_animations(2, &cs, now, &|name| engine.keyframes(name, &Env::default()));
    for (id, base, y) in [(1, &new.base, 1.5), (2, &cs.base, 2.)] {
        let half = a
            .overlay(id, base, now + Duration::from_millis(500))
            .unwrap()
            .vn_scale
            .flatten()
            .unwrap();
        assert!(
            (half.0 - 1.5).abs() < 0.001 && (half.1 - y).abs() < 0.001,
            "{half:?}"
        );
    }
}

#[test]
fn text_wrap_accepts_css_wide_keywords() {
    for name in ["text-wrap", "text-wrap-mode", "text-wrap-style"] {
        for value in ["inherit", "initial", "unset"] {
            let rule = format!(".box {{{name}:{value}}}");
            assert!(Engine::compile(&rule).diagnostics.is_empty(), "{rule}");
        }
    }
}

#[test]
fn logical_edges_and_text_resets_follow_the_cascade() {
    let left = |declarations: &str| {
        animated(&format!(".box {{{declarations}}}"))
            .base
            .border_widths
            .left
    };
    assert_eq!(
        left("border-left:1px solid; border-inline-start:3px solid"),
        left("border-left:3px solid")
    );
    assert_eq!(
        left("border-inline-start:3px solid; border-left:1px solid"),
        left("border-left:1px solid")
    );
    let a = animated(
        ".box {border-inline: 3px dashed red;
          border-block-width: 1px 2px;
          border-block-style:solid;
          border-inline-end-color:blue;
          border-start-end-radius: 9px;
          border-end-start-radius:5px;
          place-self:center end;
          place-content:space-between center}",
    );
    let b = animated(
        ".box {border-left:3px dashed red;
          border-right:3px dashed blue;
          border-top:1px solid;
          border-bottom:2px solid;
          border-top-right-radius:9px;
          border-bottom-left-radius:5px;
          align-self:center;
          justify-self:end;
          align-content:space-between;
          justify-content:center}",
    );
    assert_eq!(a.base.border_widths, b.base.border_widths);
    assert_eq!(a.base.vn_border_colors.left, b.base.vn_border_colors.left);
    assert_eq!(a.base.vn_border_colors.right, b.base.vn_border_colors.right);
    assert_eq!(a.base.corner_radii, b.base.corner_radii);
    assert_eq!(a.base.align_self, b.base.align_self);
    assert_eq!(a.base.vn_justify_self, b.base.vn_justify_self);
    assert_eq!(a.base.align_content, b.base.align_content);
    assert_eq!(a.base.justify_content, b.base.justify_content);
    let cs = animated(
        ".box { text-overflow:ellipsis;
          text-decoration: underline red;
          grid-template-columns: 1fr 2fr;
          align-self:center;
          } .box { text-overflow:clip;
          text-indent:-4px;
          text-decoration-color:currentColor;
          grid-template-columns:none;
          align-self:auto;
          text-wrap:nowrap }",
    );
    assert_eq!(cs.base.text.text_overflow, Some(gpui::TextOverflow::Clip));
    assert_eq!(cs.base.text.underline.as_ref().unwrap().color, None);
    assert_eq!(
        cs.base.text.white_space,
        animated(".box{white-space:nowrap}").base.text.white_space
    );
    assert_eq!(cs.base.text.vn_text_indent, Some(gpui::px(-4.).into()));
    assert_eq!(cs.base.vn_align_self_auto, Some(true));
    assert!(cs.base.vn_grid_cols.as_ref().unwrap().is_empty());
}

#[test]
fn huge_radii_are_reduced_before_paint() {
    use gpui::{px, size};
    let radius = |r: &StyleRefinement, w: f32, h: f32| {
        let mut style = gpui::Style::default();
        style.refine(r);
        style.corner_radii_for(size(px(w), px(h)), px(16.))
    };
    for value in ["calc(infinity * 1px)", "3.40282e38px", "9999px"] {
        let cs = animated(&format!(".box {{ border-radius:{value} }}"));
        for (w, h) in [(40., 40.), (140., 40.), (40., 1.)] {
            let r = radius(&cs.base, w, h);
            assert_eq!(r.top_left, px(h / 2.), "{value}");
            assert_eq!(r.bottom_right, r.top_left);
        }
    }
    for value in ["3.40282e38%", "3.40282e38rem"] {
        let cs = animated(&format!(".box {{ border-radius:{value} }}"));
        assert_eq!(radius(&cs.base, 400., 400.).top_left, px(200.), "{value}");
    }
    let lone = animated(".box {border-top-left-radius:calc(infinity * 1px)}");
    assert_eq!(radius(&lone.base, 80., 40.).top_left, px(20.));
    let mixed =
        animated(".box {border-start-start-radius:3.40282e38px; border-top-right-radius:2px}");
    let r = radius(&mixed.base, 80., 40.);
    assert_eq!(r.top_left, px(20.));
    assert!(r.top_right < px(0.001));
    let ellipse = animated(".box {border-radius:3.40282e38px / 1.70141e38px}");
    assert_eq!(radius(&ellipse.base, 80., 40.).top_left, px(20.));
    let old = animated(".box {border-radius:0}");
    let new =
        animated(".box {border-radius:calc(infinity * 1px);transition:border-radius 1s linear}");
    let mut a = Animator::new();
    let now = Instant::now();
    a.on_computed(1, Some(&old), &new, now);
    let half = a
        .overlay(1, &new.base, now + Duration::from_millis(500))
        .unwrap();
    assert_eq!(radius(&half, 80., 40.).top_left, px(20.));
}

#[test]
fn caret_color_tracks_the_control_and_color_scheme() {
    let engine = Engine::compile(
        "input, textarea { color: green; caret-color: red }
         @media (prefers-color-scheme: dark) { input, textarea { caret-color: blue } }
         .auto { caret-color: auto }",
    );
    let mut d = doc();
    for tag in ["input", "textarea"] {
        d.nodes[4].0 = tag;
        d.nodes[4].1 = "field";
        for (dark, color) in [(false, "red"), (true, "blue")] {
            let states = cascade(&engine, &d, &env_at(640., dark, false));
            assert_eq!(
                states[3].base.text.vn_caret_color,
                Some(animated(&format!(".box{{color:{color}}}")).base.text.color)
            );
        }
        d.nodes[4].1 = "auto";
        let states = cascade(&engine, &d, &env_at(640., false, false));
        let text = &states[3].base.text;
        assert_eq!(
            text.vn_caret_color.flatten().or(text.color),
            animated(".box{color:green}").base.text.color
        );
    }
}

#[test]
fn trail_paint() {
    for args in [&["--page"][..], &["--page", "--nested"]] {
        let engine = Engine::compile(&generate(args));
        let mut d = doc();
        d.nodes[1].1 = "text-indigo-500";
        d.nodes[2].1 = "ring-2 inset-ring-2";
        d.nodes[3].1 = "bg-linear-to-r from-indigo-500 to-pink-500 mask-t-from-50% mask-x-from-75%";
        d.nodes[4].1 = "mask-radial-from-50% mask-conic-from-75%";
        let states = cascade(&engine, &d, &Env::default());
        let ring = states[1].base.box_shadow.as_ref().expect("rings");
        assert!(
            ring.iter().any(|s| s.current_weight == 1. && s.inset),
            "{ring:?}"
        );
        assert!(ring.iter().any(|s| s.current_weight == 1. && !s.inset));
        let bg = states[2].extras.background_images.as_ref().expect("linear");
        assert_eq!(bg[0].background.live_stops().len(), 2);
        for state in &states[2..] {
            let mask = state
                .extras
                .resolve_mask_stack(&Default::default())
                .expect("mask");
            assert!(mask.layers.len() >= 2, "{mask:?}");
            assert!(
                mask.groups
                    .iter()
                    .skip(1)
                    .all(|l| l.composite == MaskCompositing::Intersect),
                "{mask:?}"
            );
        }
    }
}

#[test]
#[ignore]
fn paint_timing() {
    use gpui::{px, Bounds, Corners, Edges};
    let cases = [
        ("solid", "background: red; border: 2px solid blue"),
        ("gradient", "background:linear-gradient(to right,red,blue)"),
        (
            "oklch",
            "background:linear-gradient(to right in oklch,red,blue)",
        ),
        (
            "mask",
            concat!(
                "mask-image:linear-gradient(red, transparent),",
                "radial-gradient(black,transparent);mask-composite:intersect"
            ),
        ),
    ];
    for (name, css) in cases {
        let style = mapper::parse_inline_style(css, &mut Vec::new());
        let r = style.refinement.as_deref().cloned().unwrap_or_default();
        let extras = &style.extras;
        let gradient = extras
            .background_images
            .as_deref()
            .and_then(|v| v.first())
            .map(|g| g.background);
        if name == "oklch" && gradient.is_none() {
            continue;
        }
        let bg = gradient.unwrap_or_else(|| gpui::rgb(0xff0000).into());
        for _ in 0..5 {
            let now = std::time::Instant::now();
            for _ in 0..100_000 {
                if name == "mask" {
                    std::hint::black_box(
                        std::hint::black_box(extras).resolve_mask_stack(&Default::default()),
                    );
                } else {
                    std::hint::black_box(gpui::quad(
                        Bounds::new(gpui::point(px(10.), px(10.)), gpui::size(px(50.), px(40.))),
                        Corners::default(),
                        std::hint::black_box(bg).opacity(0.9),
                        Edges::all(px(2.)),
                        r.border_color.unwrap_or_else(gpui::black),
                        r.border_style.unwrap_or_default(),
                    ));
                }
            }
            eprintln!("{name} {:?}", now.elapsed());
        }
    }
}
