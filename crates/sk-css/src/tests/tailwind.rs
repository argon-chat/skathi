use super::*;
use std::collections::BTreeSet;

fn fixture() -> std::path::PathBuf {
    let result = std::process::Command::new("bun")
        .arg("scripts/tailwind-fixture.ts")
        .current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .output()
        .expect("Install Bun to run the Tailwind CSS fixture");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap().trim().into()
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
