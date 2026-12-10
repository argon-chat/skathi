#![cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]

use sk_desktop::launch::{self, Outcome};

#[test]
fn instance_overrides_preserve_launch_policy_and_identity() {
    const CHILD: &str = "SK_TEST_INSTANCE_OVERRIDE";
    let Ok(mode) = std::env::var(CHILD) else {
        for mode in ["enabled", "0", "off"] {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "instance_overrides_preserve_launch_policy_and_identity",
                    "--nocapture",
                ])
                .env(CHILD, mode)
                .env_remove("SK_APP_NAME")
                .env_remove("SK_SINGLE_INSTANCE");
            if mode != "enabled" {
                command.env("SK_SINGLE_INSTANCE", mode);
            }
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "{mode}:\n{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        return;
    };

    let app_id = format!("gl.example.Notes.test-{}", std::process::id());
    let config = serde_json::json!({
        "id": app_id,
        "singleInstance": true,
        "protocols": ["notes"]
    })
    .to_string();
    let args = sk_desktop::args::parse(&["notes".to_owned()], None);
    let start = |id: Option<&str>, config: Option<&str>| {
        launch::start_with_instance_id(&args, config, Some("Notes".into()), None, false, None, id)
    };
    let first = format!("{app_id}.profile-A");
    let second = format!("{app_id}.profile-B");
    assert_eq!(start(Some(&first), Some(&config)), Outcome::Run);
    assert_eq!(start(Some(&second), Some(&config)), Outcome::Run);
    assert_eq!(
        start(Some(&first.to_lowercase()), Some(&config)),
        Outcome::Run,
        "IDs are case-sensitive"
    );
    let duplicate = if mode == "enabled" {
        Outcome::Exit(0)
    } else {
        Outcome::Run
    };
    assert_eq!(start(Some(&first), Some(&config)), duplicate);
    assert_eq!(start(Some(&second), Some(&config)), duplicate);
    let other_identity = serde_json::json!({
        "id": format!("{app_id}.other"),
        "singleInstance": true
    })
    .to_string();
    assert_eq!(start(Some(&first), Some(&other_identity)), duplicate);

    let root = std::env::temp_dir().join(format!("sk-instance-profiles-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let profile_a = root.join("Profile-α");
    let profile_b = root.join("Profile-β");
    let start_profile = |profile: &std::path::Path, id: Option<&str>, config: Option<&str>| {
        launch::start_with_instance_id(
            &args,
            config,
            Some("Notes".into()),
            None,
            false,
            Some(profile),
            id,
        )
    };
    for id in [None, Some(first.as_str())] {
        assert_eq!(start_profile(&profile_a, id, Some(&config)), Outcome::Run);
        assert_eq!(start_profile(&profile_b, id, Some(&config)), Outcome::Run);
        assert_eq!(start_profile(&profile_a, id, Some(&config)), duplicate);
        assert_eq!(start_profile(&profile_b, id, Some(&config)), duplicate);
    }
    std::fs::create_dir(&profile_a).unwrap();
    let alias = root.canonicalize().unwrap().join(".").join("Profile-α");
    assert_eq!(start_profile(&alias, None, Some(&config)), duplicate);
    assert_eq!(
        start_profile(&alias, Some(&first), Some(&config)),
        duplicate
    );
    #[cfg(windows)]
    assert_eq!(
        start_profile(&root.join("PROFILE-Α"), None, Some(&config)),
        duplicate
    );
    for config in [None, Some(r#"{"singleInstance":false}"#)] {
        assert_eq!(
            start_profile(&profile_a, Some(&first), config),
            Outcome::Run
        );
        assert_eq!(
            start_profile(&profile_a, Some(&first), config),
            Outcome::Run
        );
    }
    std::fs::remove_dir(&profile_a).unwrap();
    std::fs::remove_dir(&root).unwrap();

    assert_eq!(launch::identity().unwrap().id, app_id);
    assert_eq!(launch::identity().unwrap().name, "Notes");
    assert_eq!(
        launch::storage_name(&launch::identity().unwrap().name),
        "notes"
    );
    assert_eq!(
        launch::config().unwrap().id.as_deref(),
        Some(app_id.as_str())
    );
    assert_eq!(launch::config().unwrap().protocols, ["notes"]);
    let info: serde_json::Value = serde_json::from_str(&launch::info_json()).unwrap();
    assert_eq!(info["singleInstance"], mode == "enabled");

    assert_eq!(
        launch::start_with_instance_id(
            &args,
            Some(&config),
            Some("Other storage".into()),
            None,
            false,
            None,
            Some(&first),
        ),
        Outcome::Run,
        "the storage name still scopes the instance key"
    );

    assert_eq!(
        launch::start_with_profile(
            &args,
            Some(&config),
            Some("Notes".into()),
            None,
            false,
            None
        ),
        Outcome::Run
    );
    assert_eq!(start(None, Some(&config)), duplicate);
    assert_eq!(start(Some(&app_id), Some(&config)), duplicate);
    assert_eq!(
        launch::start_with_activation(&args, Some(&config), Some("Notes".into()), None, false),
        duplicate
    );
    assert_eq!(
        launch::start(&args, Some(&config), Some("Notes".into()), None),
        duplicate
    );

    for config in [None, Some(r#"{"singleInstance":false}"#)] {
        assert_eq!(start(Some(&first), config), Outcome::Run);
        assert_eq!(start(Some(&first), config), Outcome::Run);
    }
}
