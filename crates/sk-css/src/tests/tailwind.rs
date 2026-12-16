use super::*;
use std::collections::BTreeSet;

const FLAT: &str = include_str!("../../tests/tailwind/flat.css");
const CANDIDATES: &str = include_str!("../../tests/tailwind/candidates.txt");

#[test]
fn resolved_tailwind_declarations() {
    let env = Env::default();
    AUDIT.set(true);
    let engine = Engine::compile(FLAT);
    AUDIT.set(false);
    assert!(!engine.conditions.iter().any(media::Cond::has_unknown));
    assert!(!engine.diagnostics.iter().any(|d| d.starts_with("@media ")));
    let mut doc = doc();
    doc.nodes[1].1 = "group";
    doc.nodes[2].1 = "peer";
    let parent = cascade(&engine, &doc, &env)[0].vars.clone();
    let mut failed = BTreeSet::new();
    for class in CANDIDATES.lines() {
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
    let actual = failed.into_iter().collect::<Vec<_>>();
    eprintln!("{} unapplied declarations", actual.len());
    if std::env::var_os("SK_UPDATE_TAILWIND").is_some() {
        std::fs::write(&path, actual.join("\n") + "\n").unwrap();
    }
    let baseline = std::fs::read_to_string(path).unwrap();
    let expected: BTreeSet<_> = baseline.lines().collect();
    let added: Vec<_> = actual
        .iter()
        .filter(|d| !expected.contains(d.as_str()))
        .collect();
    assert!(added.is_empty(), "{added:?}");
}
