//! A module's manifest: what it provides, needs and is allowed to do.

use limen_proto::manifest::*;

#[test]
fn parses_a_full_manifest() {
    let m = Manifest::from_toml_str(
        r#"
        [module]
        name = "usb"
        version = "0.1.0"
        language = "python"
        entry = "main.py"

        [provides]
        capabilities = ["usb.enumerate"]

        [requires.capabilities]
        "crowdstrike.rtr" = ">=1.0"
        "#,
    )
    .unwrap();

    assert_eq!(m.module.name, "usb");
    assert_eq!(m.module.language, Language::Python);
    assert_eq!(m.module.abi, Abi::Rpc); // defaulted
    assert_eq!(m.provides.capabilities, vec!["usb.enumerate"]);
    assert_eq!(m.requires.capabilities["crowdstrike.rtr"], ">=1.0");
    // No [permissions] table => nothing sensitive.
    assert!(!m.permissions.sensitive());
    // Absent `tags` is an empty list, never an error — every manifest
    // predating the field must still parse.
    assert!(m.module.tags.is_empty());
}

/// Tags are optional metadata the module manager groups and filters by.
#[test]
fn parses_tags() {
    let m = Manifest::from_toml_str(
        r#"
        [module]
        name = "usb"
        version = "0.1.0"
        language = "python"
        entry = "main.py"
        tags = ["security", "inventory"]
        "#,
    )
    .unwrap();

    assert_eq!(m.module.tags, vec!["security", "inventory"]);
}

#[test]
fn parses_permissions_and_flags_sensitive() {
    let m = Manifest::from_toml_str(
        r#"
        [module]
        name = "crowdstrike"
        version = "0.1.0"
        language = "native"
        entry = "crowdstrike"
        abi = "native"

        [permissions]
        run_hosts = true
        network = ["api.crowdstrike.com"]
        "#,
    )
    .unwrap();

    assert!(m.permissions.run_hosts);
    assert!(m.permissions.sensitive());
    assert!(m.permissions.summary().iter().any(|s| s.contains("fleet hosts")));
}

#[test]
fn admin_is_sensitive_and_listed_first() {
    let m = Manifest::from_toml_str(
        "[module]\nname=\"a\"\nversion=\"0.1.0\"\nlanguage=\"python\"\nentry=\"m.py\"\n\
         [permissions]\nadmin = true\n",
    )
    .unwrap();
    assert!(m.permissions.admin);
    assert!(m.permissions.sensitive());
    assert_eq!(m.permissions.summary().first().map(String::as_str), Some("administrator privileges"));
}

/// Elevation is opt-in and must be visible. A module that never mentions it
/// cannot ask for root, and one that does has to show up on the consent
/// screen saying so — otherwise the permission is a formality.
#[test]
fn elevation_is_declared_or_refused() {
    let silent: Permissions = toml::from_str("subprocess = true").unwrap();
    assert!(!silent.elevate, "not asking is the default");
    assert!(!silent.summary().iter().any(|p| p.contains("administrator")));

    let asking: Permissions = toml::from_str("subprocess = true\nelevate = true").unwrap();
    assert!(asking.elevate);
    assert!(asking.sensitive(), "it must require consent");
    assert!(
        asking
            .summary()
            .iter()
            .any(|p| p == "run commands as administrator"),
        "and say so in words the consent screen shows: {:?}",
        asking.summary()
    );
}

/// A module's card is translated from the module's own catalog, and modules keep
/// that catalog in one of two places: `resources/locales/` once sources and data
/// are separated, `locales/` before that. Both must be read.
///
/// The failure this guards against is quiet. A module's own screens embed their
/// catalog at compile time, so moving the files leaves every screen it draws
/// still translated while its card alone reverts to English — which looks like a
/// missing translation rather than a lookup that stopped finding one.
#[test]
fn a_card_is_translated_from_either_place_a_module_keeps_its_catalog() {
    let base = std::env::temp_dir().join("limen-manifest-locales-test");
    let _ = std::fs::remove_dir_all(&base);

    let catalog = "[module]\ntitle = \"Пила\"\ndescription = \"Опис українською\"\n";
    for (case, sub) in [("new", "resources/locales"), ("old", "locales")] {
        let dir = base.join(case);
        let locales = dir.join(sub);
        std::fs::create_dir_all(&locales).expect("make the catalog directory");
        std::fs::write(locales.join("uk.toml"), catalog).expect("write the catalog");

        assert_eq!(
            localized_description(&dir, "uk").as_deref(),
            Some("Опис українською"),
            "{case} layout: the description was not found"
        );
        assert_eq!(
            localized_title(&dir, "uk").as_deref(),
            Some("Пила"),
            "{case} layout: the title was not found"
        );
        // English is the manifest's own language, so there is nothing to look up.
        assert_eq!(localized_description(&dir, "en"), None);
        // A language the module does not speak leaves the manifest's default.
        assert_eq!(localized_description(&dir, "fr"), None);
    }

    let _ = std::fs::remove_dir_all(&base);
}

/// What a module can use and does not need: the capability, and where a
/// module that provides it comes from.
#[test]
fn optional_dependencies_say_where_an_optional_capability_comes_from() {
    let m = Manifest::from_toml_str(
        r#"
        [module]
        name = "sysinfo"
        version = "0.1.0"
        language = "python"
        entry = "main.py"

        [optional.capabilities]
        "report.build" = ">=0.1"
        "vt.lookup" = ">=1.0"

        [optional.dependencies]
        report = ">=0.1"
        virustotal = { version = ">=1.2.0", provides = ["vt.lookup"] }
        "#,
    )
    .unwrap();

    assert_eq!(m.optional.capabilities["report.build"], ">=0.1");
    assert_eq!(m.optional.dependencies.len(), 2);
    // Nothing optional is part of what installing the module installs.
    assert!(m.dependencies.is_empty());

    // The entry that names a capability is the one for it, and only it.
    let vt = optional_deps_for(&m.optional.dependencies, "vt.lookup");
    assert_eq!(vt.len(), 1);
    assert_eq!(vt[0].0, "virustotal");
    assert_eq!(vt[0].1.source(), ">=1.2.0");
    match vt[0].1.dep() {
        DepSpec::Detailed(d) => assert_eq!(d.version.as_deref(), Some(">=1.2.0")),
        other => panic!("expected the table form, got {other:?}"),
    }
    assert_eq!(
        vt[0].1.read("virustotal"),
        Ok(Dependency::Module {
            owner: None,
            name: "virustotal".into(),
            requirement: ">=1.2.0".into()
        })
    );

    // A capability nobody names goes to the entries that name nothing.
    let report = optional_deps_for(&m.optional.dependencies, "report.build");
    assert_eq!(report.len(), 1);
    assert_eq!(report[0].0, "report");
    assert!(matches!(report[0].1.dep(), DepSpec::Short(s) if s == ">=0.1"));
}

/// Every manifest written before the table existed has none, and must parse.
#[test]
fn a_manifest_without_optional_dependencies_has_none() {
    let m = Manifest::from_toml_str(
        r#"
        [module]
        name = "sysinfo"
        version = "0.1.0"
        language = "python"
        entry = "main.py"

        [optional.capabilities]
        "report.build" = ">=0.1"
        "#,
    )
    .unwrap();
    assert!(m.optional.dependencies.is_empty());
    assert!(optional_deps_for(&m.optional.dependencies, "report.build").is_empty());
}

/// `limen` in `[module]`: which Limen the module needs. A pre-release of
/// Limen counts as its release.
#[test]
fn a_module_says_which_limen_it_needs() {
    let manifest = |limen: &str| {
        Manifest::from_toml_str(&format!(
            "[module]\nname = \"m\"\nversion = \"2.0.0\"\nlanguage = \"python\"\nentry = \"m.py\"\n{limen}"
        ))
        .unwrap()
    };
    assert_eq!(manifest("").module.limen, None);
    assert_eq!(
        manifest("limen = \">=1.0.0\"\n").module.limen.as_deref(),
        Some(">=1.0.0")
    );

    for (requirement, limen, met) in [
        (">=1.0.0", "1.0.0", true),
        (">=1.0.0", "1.4.2", true),
        (">=1.0.0", "2.0.0", true),
        (">=1.0.0", "0.36.0", false),
        // A pre-release of 1.0.0 is 1.0.0 here; one of 0.99 is not.
        (">=1.0.0", "1.0.0-rc.1", true),
        (">=1.0.0", "1.0.0-alpha", true),
        (">=1.0.0", "0.99.0-rc.1", false),
        (">=1.2", "1.1.9", false),
        (">=1.2", "1.2.0-rc.3", true),
        (">=1.2.0, <2.0.0", "1.9.0", true),
        (">=1.2.0, <2.0.0", "2.0.0", false),
        ("^1", "1.7.0", true),
        ("^1", "2.0.0", false),
        (" >=1.0.0 ", "1.0.0", true),
    ] {
        assert_eq!(
            limen_proto::limen_satisfies(requirement, limen),
            Ok(met),
            "{requirement} on {limen}"
        );
    }
    for unreadable in ["", "newest", "1.0.0 or later", ">=one"] {
        assert!(
            limen_proto::limen_satisfies(unreadable, "1.0.0").is_err(),
            "{unreadable:?}"
        );
    }
    assert!(limen_proto::limen_satisfies(">=1.0.0", "the latest").is_err());

    // What is said of a module that this Limen is not for — and of one
    // whose requirement cannot be read, which is not run on a guess.
    limen_proto::set_limen_version(Some("1.0.0"));
    assert_eq!(limen_proto::limen_version(), "1.0.0");
    assert_eq!(manifest("").module.needs_another_limen(), None);
    assert_eq!(
        manifest("limen = \">=1.0.0\"\n")
            .module
            .needs_another_limen(),
        None
    );
    assert_eq!(
        manifest("limen = \">=1.2.0\"\n")
            .module
            .needs_another_limen()
            .as_deref(),
        Some("m 2.0.0 needs Limen >=1.2.0; this is Limen 1.0.0")
    );
    let unreadable = manifest("limen = \"newest\"\n")
        .module
        .needs_another_limen()
        .unwrap();
    assert!(unreadable.contains("cannot read"), "{unreadable}");
    limen_proto::set_limen_version(None);
    assert_eq!(limen_proto::limen_version(), env!("CARGO_PKG_VERSION"));
}
/// A dependency is a module's name — the team's, or `owner/name` — and the
/// versions of it that will do; or a path, for a module being written.
#[test]
fn a_dependency_is_a_name_and_a_version_requirement() {
    let m = Manifest::from_toml_str(
        r#"
        [module]
        name = "panel"
        version = "1.0.0"
        language = "python"
        entry = "main.py"

        [dependencies]
        crowdstrike = ">=0.2"
        "barracuda/sysinfo" = "^1"
        "org1/scan" = { version = ">=1.0, <2" }
        mine = { path = "../mine" }
        beside = "./beside"

        [optional.dependencies]
        report = ">=0.1"
        "#,
    )
    .unwrap();
    let module = |owner: Option<&str>, name: &str, requirement: &str| Dependency::Module {
        owner: owner.map(str::to_string),
        name: name.into(),
        requirement: requirement.into(),
    };
    let read = m.dependencies_read().unwrap();
    let of = |key: &str| {
        let (_, dep, optional) = read.iter().find(|(k, ..)| k == key).unwrap();
        (dep.clone(), *optional)
    };
    assert_eq!(
        of("crowdstrike"),
        (module(None, "crowdstrike", ">=0.2"), false)
    );
    // The team's short name written out is the team's module all the same.
    assert_eq!(
        of("barracuda/sysinfo"),
        (module(None, "sysinfo", "^1"), false)
    );
    assert_eq!(
        of("org1/scan"),
        (module(Some("org1"), "scan", ">=1.0, <2"), false)
    );
    assert_eq!(
        of("mine"),
        (
            Dependency::Path {
                path: "../mine".into()
            },
            false
        )
    );
    assert_eq!(
        of("beside"),
        (
            Dependency::Path {
                path: "./beside".into()
            },
            false
        )
    );
    assert_eq!(of("report"), (module(None, "report", ">=0.1"), true));

    // What a version is read as, to be compared.
    for (requirement, version, will_do) in [
        (">=0.2", "0.2.0", true),
        (">=0.2", "0.1.9", false),
        (">=0.2", "v0.3.1", true),
        (">=0.2", "1", true),
        ("^1", "1.4", true),
        ("^1", "2.0.0", false),
        ("*", "0.0.1", true),
        (">=0.2, <0.4", "0.4.0", false),
    ] {
        assert_eq!(
            limen_proto::version_satisfies(requirement, version),
            Ok(will_do),
            "{requirement} and {version}"
        );
    }
    assert!(limen_proto::version_satisfies(">=0.2", "the newest").is_err());
    assert!(limen_proto::version_satisfies("CRC-BARRACUDA/limen-x", "1.0.0").is_err());
}

/// A manifest written before modules came from the website names
/// repositories. It still parses — a module installed by an older Limen has
/// one, and loads — and each such line is refused when it is read as a
/// dependency, with what to write instead.
#[test]
fn a_repository_is_read_and_refused_with_the_line_to_change() {
    let m = Manifest::from_toml_str(
        r#"
        [module]
        name = "panel"
        version = "1.0.0"
        language = "python"
        entry = "main.py"

        [dependencies]
        crowdstrike = "CRC-BARRACUDA/limen-crowdstrike@v0.3.0"

        [optional.dependencies]
        report = { repo = "CRC-BARRACUDA/limen-report", provides = ["report.build"] }
        "#,
    )
    .unwrap();
    assert_eq!(
        dependency(
            "dependencies",
            "crowdstrike",
            &m.dependencies["crowdstrike"]
        )
        .unwrap_err(),
        "[dependencies] crowdstrike = \"CRC-BARRACUDA/limen-crowdstrike@v0.3.0\" names a repository \
         (CRC-BARRACUDA/limen-crowdstrike). A dependency is a module's name and the versions of it \
         that will do. Change the line to: crowdstrike = \">=0.3.0\""
    );
    assert_eq!(
        m.optional.dependencies["report"]
            .read("report")
            .unwrap_err(),
        "[optional.dependencies] report = { repo = \"CRC-BARRACUDA/limen-report\", provides = \
         [\"report.build\"] } names a repository (CRC-BARRACUDA/limen-report). A dependency is a \
         module's name and the versions of it that will do. Change the line to: report = { version \
         = \"*\", provides = [\"report.build\"] }"
    );
    // The first line to change is what reading them all says.
    assert!(
        m.dependencies_read()
            .unwrap_err()
            .contains("crowdstrike = ")
    );
}
