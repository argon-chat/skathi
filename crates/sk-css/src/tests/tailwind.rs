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
