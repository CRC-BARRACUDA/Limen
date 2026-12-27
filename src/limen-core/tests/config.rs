//! Settings: what survives a save, and what an older file still loads as.

use std::collections::BTreeMap;

use limen_core::Config;

/// Each test gets its own LIMEN_HOME, because `Config` reads a process-wide path
/// and these would otherwise overwrite each other's file.
fn in_temp_home<T>(tag: &str, body: impl FnOnce() -> T) -> T {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _held = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("limen-cfg-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("make the temp home");
    // SAFETY: the lock above means no other test in this binary is reading or
    // writing the environment while this runs.
    unsafe { std::env::set_var("LIMEN_HOME", &dir) };
    let out = body();
    let _ = std::fs::remove_dir_all(&dir);
    out
}

/// Stars and categories have to come back exactly as they went in: they are the
/// user's own arrangement, and there is nothing to recover them from.
#[test]
fn favorites_and_categories_survive_a_round_trip() {
    in_temp_home("roundtrip", || {
        // Built from `Default` so this test keeps compiling when a field is
        // added, rather than becoming a list nobody remembers to extend.
        let cfg = Config {
            favorites: vec!["loki".into(), "crowdstrike-devices".into()],
            categories: BTreeMap::from([
                ("CrowdStrike".to_string(), vec!["crowdstrike".to_string(),
                                                 "crowdstrike-devices".to_string()]),
                ("Triage".to_string(), vec!["loki".to_string()]),
            ]),
            ..Config::default()
        };
        cfg.save().expect("save");

        let back = Config::load().expect("load");
        assert_eq!(back.favorites, cfg.favorites);
        assert_eq!(back.categories, cfg.categories);
        // A category with nobody in it is still a category — it is what you get
        // the moment you create one, and losing it on reload would make the
        // "new category" button look broken.
        let mut cfg2 = back;
        cfg2.categories.insert("Empty".into(), vec![]);
        cfg2.save().expect("save again");
        assert_eq!(Config::load().expect("load").categories["Empty"], Vec::<String>::new());
    });
}

/// A settings file written before these fields existed must still load.
///
/// This is the upgrade path for every install already out there: without the
/// serde defaults, one unknown-to-them field turns into a parse error and the
/// app comes up with no settings at all.
#[test]
fn a_settings_file_from_an_older_version_still_loads() {
    in_temp_home("older", || {
        let path = limen_core::paths::settings_path();
        std::fs::write(
            &path,
            r#"{"module_dirs":[],"ui_scale_percent":125,"animations":false,"alerts":true}"#,
        )
        .expect("write an old settings file");

        let cfg = Config::load().expect("an older file still loads");
        assert_eq!(cfg.ui_scale_percent, 125, "existing settings are kept");
        assert!(!cfg.animations);
        assert!(cfg.favorites.is_empty(), "absent means none, not an error");
        assert!(cfg.categories.is_empty());
    });
}

/// The first load after an update fills in what the file lacks, once, and
/// keeps what is there — the user's values and keys this version does not know.
#[test]
fn an_update_fills_in_missing_fields_once() {
    in_temp_home("upgrade", || {
        let path = limen_core::paths::settings_path();
        let old = r#"{"version":"0.1.0","ui_scale_percent":125,"platform_url":"https://auth.example/api","from_the_future":7}"#;
        std::fs::write(&path, old).expect("write an old settings file");

        let cfg = Config::load().expect("load");
        assert_eq!(cfg.ui_scale_percent, 125);
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(file["version"], limen_core::config::VERSION, "stamped with this version");
        assert_eq!(file["ui_scale_percent"], 125, "the user's value is kept");
        assert_eq!(file["platform_url"], "https://auth.example/api");
        assert_eq!(file["from_the_future"], 7, "an unknown key is kept");
        assert_eq!(file["animations"], true, "a missing field gets its default");
        assert_eq!(file["favorites"], serde_json::json!([]));
        assert!(file.as_object().unwrap().contains_key("platform_client_id"));

        // Same version: the file is not written again.
        let mut without = file.clone();
        without.as_object_mut().unwrap().remove("alerts");
        std::fs::write(&path, without.to_string()).unwrap();
        Config::load().expect("load again");
        let again: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(again, without, "this version's file is left as it is");
    });
}

/// A file from before `version` existed counts as an older one.
#[test]
fn a_file_without_a_version_is_upgraded() {
    in_temp_home("noversion", || {
        let path = limen_core::paths::settings_path();
        std::fs::write(&path, r#"{"alerts":false}"#).unwrap();
        assert!(!Config::load().unwrap().alerts);
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(file["version"], limen_core::config::VERSION);
        assert_eq!(file["alerts"], false);
        assert_eq!(file["animations"], true);
    });
}

#[test]
fn the_website_is_this_builds_unless_told_otherwise() {
    let mut cfg = Config::default();
    let built_in = limen_core::environment::current().website_api;
    assert_eq!(cfg.website_api_with(None).as_deref(), Some(built_in));
    assert!(built_in.ends_with("/api/v1"));

    // The settings over the build, the variable over the settings; a blank
    // one is not one, and a trailing `/` is not part of the address.
    cfg.website_url = Some(" https://limen-dev.barracuda-team.tech/api/v1/ ".into());
    assert_eq!(cfg.website_api_with(None).as_deref(), Some("https://limen-dev.barracuda-team.tech/api/v1"));
    assert_eq!(cfg.website_api_with(Some("  ".into())).as_deref(), Some("https://limen-dev.barracuda-team.tech/api/v1"));
    assert_eq!(cfg.website_api_with(Some("http://127.0.0.1:8080/api/v1".into())).as_deref(), Some("http://127.0.0.1:8080/api/v1"));

    // There is nothing to turn off: a settings file that says it is off —
    // an older Limen's — is read, and the website is asked all the same.
    let old: Config =
        serde_json::from_str(r#"{"animations": false, "use_website": false}"#).unwrap();
    assert_eq!(old.website_api_with(None).as_deref(), Some(built_in));

    for env in [&limen_core::environment::LOCAL, &limen_core::environment::DEV, &limen_core::environment::PRODUCTION] {
        assert!(env.website_api.starts_with("https://") && env.website_api.ends_with("/api/v1"), "{}", env.name);
    }
}

/// The GitHub token an older Limen kept is a secret with nobody left to use
/// it: it does not stay in the file. Whatever version wrote the file — this
/// one too, were it ever put back by hand.
#[test]
fn a_stored_github_token_is_erased_from_the_settings() {
    in_temp_home("token", || {
        let path = limen_core::paths::settings_path();
        for version in ["0.36.0", limen_core::config::VERSION] {
            std::fs::write(
                &path,
                format!(
                    r#"{{"version":"{version}","alerts":false,"github_token":"ghp_secret","default_org":"acme","use_website":false,"kept":"x"}}"#
                ),
            )
            .unwrap();
            let cfg = Config::load().expect("load");
            assert!(!cfg.alerts);
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(
                !text.contains("ghp_secret") && !text.contains("github_token"),
                "{text}"
            );
            let file: serde_json::Value = serde_json::from_str(&text).unwrap();
            let file = file.as_object().unwrap();
            assert!(!file.contains_key("default_org") && !file.contains_key("use_website"));
            // What Limen does not know and did not put there is left alone.
            assert_eq!(
                (file["alerts"].clone(), file["kept"].clone()),
                (false.into(), "x".into())
            );
            // And a save does not bring any of it back.
            cfg.save().unwrap();
            assert!(!std::fs::read_to_string(&path).unwrap().contains("github"));
        }
    });
}

/// Which of two modules that provide one capability runs is the user's
/// choice: it comes back as it went in, and the loader reads it without
/// writing the file.
#[test]
fn the_choice_of_a_provider_is_kept_and_read_without_a_write() {
    in_temp_home("providers", || {
        let path = limen_core::paths::settings_path();
        // No file: nothing chosen, and none is made by asking.
        assert!(Config::chosen_providers().is_empty());
        assert!(!path.exists());

        let cfg = Config {
            providers: BTreeMap::from([("sysinfo".to_string(), "org1/sysinfo".to_string())]),
            ..Config::default()
        };
        cfg.save().expect("save");
        assert_eq!(Config::load().expect("load").providers, cfg.providers);
        let before = std::fs::read(&path).unwrap();
        assert_eq!(Config::chosen_providers(), cfg.providers);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "reading wrote nothing"
        );

        // A file that is not settings chooses nothing, and stays as it is.
        std::fs::write(&path, "{ not json").unwrap();
        assert!(Config::chosen_providers().is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
    });
}

/// The settings 0.36.0 and 1.0.0-rc.1 left have no choice in them: nothing
/// is chosen, so the team's module runs as it did, and what was there stays.
#[test]
fn settings_of_0_36_0_and_of_1_0_0_rc_1_choose_no_provider() {
    for (tag, version) in [("old-0360", "0.36.0"), ("old-rc1", "1.0.0-rc.1")] {
        in_temp_home(tag, || {
            let path = limen_core::paths::settings_path();
            std::fs::write(
                &path,
                format!(r#"{{"version": "{version}", "favorites": ["sysinfo"], "kept": 7}}"#),
            )
            .unwrap();
            // The loader, before anything upgraded the file.
            assert!(Config::chosen_providers().is_empty(), "{version}");
            let cfg = Config::load().expect("load");
            assert!(cfg.providers.is_empty(), "{version}");
            assert_eq!(cfg.favorites, ["sysinfo"]);
            // A file of another version has the field written in, empty;
            // one this version wrote is left as it is. The rest is kept.
            let raw: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            if version == limen_core::config::VERSION {
                assert!(raw.get("providers").is_none(), "{version}: not rewritten");
            } else {
                assert_eq!(raw["providers"], serde_json::json!({}), "{version}");
            }
            assert_eq!(raw["kept"], 7);
            assert_eq!(raw["favorites"], serde_json::json!(["sysinfo"]));
            assert!(Config::chosen_providers().is_empty());
        });
    }
}
