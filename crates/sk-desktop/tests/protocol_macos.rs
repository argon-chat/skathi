#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::process::Command;

use sk_desktop::launch::{js_is_registered, js_register, js_unregister};

const CHILD: &str = "SK_TEST_PROTOCOL";
const LSREGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
// Fixed: macOS remembers a default app after the app is gone.
const SCHEME: &str = "sk-protocol-test";

/// This test binary as the executable of an app that declares [`SCHEME`].
struct App(PathBuf);

impl App {
    fn new(folder: &Path, name: &str) -> App {
        let app = folder.join(format!("{name}.app"));
        let _ = std::fs::remove_dir_all(&app);
        let contents = app.join("Contents");
        std::fs::create_dir_all(contents.join("MacOS")).unwrap();
        std::fs::copy(
            std::env::current_exe().unwrap(),
            contents.join("MacOS/test"),
        )
        .unwrap();
        let info = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>gl.example.sk-protocol-test.{name}</string>
<key>CFBundleExecutable</key><string>test</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleURLTypes</key><array><dict>
<key>CFBundleURLSchemes</key><array><string>{SCHEME}</string></array>
</dict></array>
</dict></plist>"#
        );
        std::fs::write(contents.join("Info.plist"), info).unwrap();
        let signed = Command::new("codesign")
            .args(["--force", "--sign", "-"])
            .arg(&app)
            .output()
            .unwrap();
        assert!(signed.status.success(), "{signed:?}");
        App(app)
    }

    fn call(&self, call: &str, scheme: &str) -> String {
        run(&self.0.join("Contents/MacOS/test"), call, scheme)
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = Command::new(LSREGISTER).arg("-u").arg(&self.0).output();
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(exe: &Path, call: &str, scheme: &str) -> String {
    let output = Command::new(exe)
        .args(["--exact", "child", "--nocapture"])
        .env(CHILD, format!("{call} {scheme}"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let answer = text.split("answer=").nth(1).and_then(|t| t.lines().next());
    answer
        .unwrap_or_else(|| panic!("{output:?}"))
        .trim()
        .to_string()
}

#[test]
fn child() {
    let Ok(request) = std::env::var(CHILD) else {
        return;
    };
    let (call, scheme) = request.split_once(' ').unwrap();
    let answer = match call {
        "register" => match js_register(scheme) {
            // The state right after the call, in the process that made it.
            Ok(()) => js_is_registered(scheme).to_string(),
            Err(fail) => fail.name.to_string(),
        },
        "unregister" => js_unregister(scheme).to_string(),
        _ => js_is_registered(scheme).to_string(),
    };
    println!("answer={answer}");
}

#[test]
fn a_scheme_needs_a_bundle_that_declares_it() {
    let exe = std::env::current_exe().unwrap();
    assert_eq!(run(&exe, "register", SCHEME), "TypeError");
    assert_eq!(run(&exe, "unregister", SCHEME), "false");
    let app = App::new(Path::new(env!("CARGO_TARGET_TMPDIR")), "undeclared");
    assert_eq!(app.call("register", "sk-protocol-other"), "TypeError");
}

#[test]
#[ignore = "changes the user's default app for a test scheme"]
fn the_default_app_moves_between_the_apps_that_declare_the_scheme() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let one = App::new(folder, "one");
    let two = App::new(folder, "two");
    assert_eq!(one.call("register", SCHEME), "true");
    assert_eq!(two.call("is", SCHEME), "false");
    assert_eq!(
        two.call("unregister", SCHEME),
        "false",
        "it is another app's"
    );

    assert_eq!(two.call("register", SCHEME), "true");
    assert_eq!(one.call("is", SCHEME), "false");

    assert_eq!(two.call("unregister", SCHEME), "true");
    assert_eq!(two.call("is", SCHEME), "false");
    assert_eq!(one.call("is", SCHEME), "true");

    drop(two);
    assert_eq!(one.call("unregister", SCHEME), "false", "no other app");
    assert_eq!(one.call("is", SCHEME), "true");
}

#[test]
#[ignore = "registers a test app with Launch Services"]
fn an_app_in_a_temporary_folder_is_refused() {
    let app = App::new(&std::env::temp_dir(), "temporary");
    assert_eq!(app.call("register", SCHEME), "TypeError");
}
