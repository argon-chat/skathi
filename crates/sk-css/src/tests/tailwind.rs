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
    let mut actual = std::collections::BTreeMap::<_, usize>::new();
    for declaration in &failed {
        let (property, _) = declaration.split_once(':').unwrap();
        *actual.entry(property).or_default() += 1;
    }
    eprintln!("{} unapplied declarations", failed.len());
    if std::env::var_os("SK_UPDATE_TAILWIND").is_some() {
        let text = actual
            .iter()
            .map(|(name, count)| format!("{name} {count}\n"))
            .collect::<String>();
        std::fs::write(&path, text).unwrap();
    }
    let baseline = std::fs::read_to_string(path).unwrap();
    let expected = baseline
        .lines()
        .map(|line| {
            let (name, n) = line.split_once(' ').unwrap();
            (name, n.parse::<usize>().unwrap())
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    for (name, count) in &actual {
        let before = expected.get(name).copied().unwrap_or_default();
        assert!(
            *count <= before,
            "{name} has {count} unapplied declarations, up from {before}"
        );
    }
    if actual != expected {
        eprintln!("Fewer failures. Run with SK_UPDATE_TAILWIND=1 to refresh the baseline.");
    }
}
