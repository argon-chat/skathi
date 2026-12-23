use sk_runtime::{host_fn, JsRuntime};

host_fn! {
    fn save(_g, _args) {
        panic!("the disk is full")
    }
}

/// The report of a panic under a call from JavaScript has the script's stack too.
#[test]
fn a_panic_in_a_host_function_reports_the_javascript_that_called_it() {
    let dir = std::env::temp_dir().join(format!("sk-runtime-crash-{}", std::process::id()));
    let folder = dir.clone();
    sk_crash::hook_panics();
    sk_crash::configure(move || {
        Some(sk_crash::Details {
            dir: folder,
            lines: vec!["App: test".into()],
        })
    });
    sk_runtime::testing::on_js_thread(|| {
        JsRuntime::with(|rt| {
            rt.register("save", 0, save as *const _);
            let error = rt.ctx().eval(
                "function onClick() { save(); }\nfunction dispatch() { onClick(); }\ndispatch();",
            );
            assert!(error.is_err());
        });
    });
    let report = std::fs::read_to_string(dir.join("crash-1.txt")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let (native, javascript) = report.split_once("\nJavaScript stack:\n").unwrap();
    assert!(native.contains("Panic: the disk is full\n"), "{report}");
    let calls: Vec<_> = javascript
        .lines()
        .filter_map(|line| line.trim().split_once('@'))
        .map(|(name, _)| name)
        .collect();
    assert_eq!(calls[..3], ["save", "onClick", "dispatch"], "{report}");
}
