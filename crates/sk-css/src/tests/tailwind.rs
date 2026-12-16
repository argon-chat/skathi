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
                if !resolved
                    .is_some_and(|v| matches!(mapper::verdict(&name, &v), mapper::Verdict::Applied))
                {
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
