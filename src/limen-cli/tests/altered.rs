//! A module from the website whose files are not the ones installed is
//! started by nothing: not with no sensitive permission, not after `trust`,
//! not with `--allow-untrusted`. `trust` refuses it, `verify` names the
//! command that puts it right, and `update <name>` does.

#[path = "../../limen-registry/tests/support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use limen_sign::testing::Signer;
use support::{Fake, Org, signed_as, site, tmp};

fn limen_at(website: &str, home: &Path, args: &[&str]) -> (Output, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_limen-cli"))
        .args(args)
        .env("LIMEN_HOME", home)
        .env("LIMEN_WEBSITE_URL", website)
        .env_remove("LIMEN_KEYCHAIN_FILE")
        .env_remove("LIMEN_PLATFORM_URL")
        .env_remove("LIMEN_PLATFORM_CLIENT_ID")
        .env_remove("LIMEN_TOKEN")
        .current_dir(home)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let said = [out.stdout.as_slice(), out.stderr.as_slice()].concat();
    (out, String::from_utf8_lossy(&said).into_owned())
}

fn limen(web: &Fake, home: &Path, args: &[&str]) -> (Output, String) {
    limen_at(&web.site_api(), home, args)
}

/// What a module leaves the moment it is started: `what`-`name` in `home`.
fn marker(home: &Path, what: &str, name: &str) -> PathBuf {
    home.join(format!("{what}-{name}"))
}

fn leaves(marker: &Path) -> String {
    format!(
        "open({:?}, \"w\").write(\"ran\")\n",
        marker.to_str().unwrap()
    )
}

#[test]
fn a_module_that_is_not_as_installed_is_started_by_nothing_until_it_is_fetched_again() {
    let (_held, web) = site();
    let home = tmp("cli-altered");
    let org1 = Org::new("org1", "Org One");
    let key = Signer::new("org1");
    web.keys_of(&org1, &[(&key, "active")]);
    web.revoked(&[]);
    // `calm` asks for nothing; `bold` may spawn processes.
    for (name, permissions) in [
        ("calm", ""),
        ("bold", "\n[permissions]\nsubprocess = true\n"),
    ] {
        let tree = tmp(&format!("cli-altered-tree-{name}"));
        std::fs::write(
            tree.join("limen.toml"),
            format!(
                "[module]\nname = \"{name}\"\nversion = \"1.0.0\"\nlanguage = \"python\"\n\
                 entry = \"main.py\"\n\n[provides]\ncapabilities = [\"{name}\"]\n{permissions}"
            ),
        )
        .unwrap();
        std::fs::write(tree.join("main.py"), leaves(&marker(&home, "ran", name))).unwrap();
        web.publish_of(
            &org1,
            name,
            "1.0.0",
            &tree,
            Some(&signed_as(&key, "org1", &tree)),
        );
        let (out, said) = limen(
            web,
            &home,
            &[
                "add",
                &format!("org1/{name}"),
                "--trust-key",
                key.fingerprint,
            ],
        );
        assert!(out.status.success(), "{said}");
    }
    let (out, said) = limen(web, &home, &["trust", "org1/bold"]);
    assert!(out.status.success(), "{said}");
    let started = |what: &str| -> Vec<&str> {
        ["calm", "bold"]
            .into_iter()
            .filter(|name| marker(&home, what, name).exists())
            .collect()
    };
    let forget = || {
        for what in ["ran", "edited"] {
            for name in ["calm", "bold"] {
                let _ = std::fs::remove_file(marker(&home, what, name));
            }
        }
    };

    // As installed: `describe` starts them both.
    let (_, said) = limen(web, &home, &["describe", "calm"]);
    assert_eq!(started("ran"), ["calm", "bold"], "{said}");
    forget();

    // What each keeps outside its folder.
    let kept = home.join("state/organizations/org1/calm/kept.txt");
    std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
    std::fs::write(&kept, "the module's own").unwrap();

    // Somebody edits both.
    let dir = |name: &str| home.join(format!("modules/org1/{name}/1.0.0"));
    for name in ["calm", "bold"] {
        std::fs::write(
            dir(name).join("main.py"),
            leaves(&marker(&home, "edited", name)),
        )
        .unwrap();
    }
    // Neither is started: with no permission to ask about, after `trust`,
    // or with the check waived.
    for args in [
        ["describe", "calm"].as_slice(),
        &["describe", "bold"],
        &["--allow-untrusted", "describe", "bold"],
        &["--allow-untrusted", "run", "org1/bold", "anything"],
        &["run", "org1/calm", "anything"],
    ] {
        let (out, said) = limen(web, &home, args);
        assert!(!out.status.success(), "{args:?}: {said}");
        assert!(started("edited").is_empty(), "{args:?}: started: {said}");
        assert!(started("ran").is_empty(), "{args:?}: started: {said}");
        assert!(!said.contains("Refusing to run"), "{args:?}: {said}");
        for name in ["calm", "bold"] {
            assert!(
                said.contains(&format!(
                    "org1/{name} 1.0.0 is installed and not loaded: its files are not the \
                     ones that were installed: one was changed, added or deleted. Fetch it \
                     again: limen-cli update org1/{name}"
                )),
                "{args:?}: {said}"
            );
        }
    }
    // `trust` refuses, with or without a permission to approve, and says
    // how to put it right. No approval is recorded.
    let approvals = std::fs::read(home.join("trust.json")).unwrap();
    for name in ["calm", "bold"] {
        let (out, said) = limen(web, &home, &["trust", &format!("org1/{name}")]);
        assert!(!out.status.success(), "{said}");
        assert!(
            said.contains(&format!("org1/{name} was not approved"))
                && said.contains(&format!(
                    "Fetch it again, and then approve it: limen-cli update org1/{name}"
                )),
            "{said}"
        );
    }
    assert_eq!(std::fs::read(home.join("trust.json")).unwrap(), approvals);
    // `verify` names the command.
    let (out, said) = limen(web, &home, &["verify"]);
    assert!(!out.status.success(), "{said}");
    for name in ["calm", "bold"] {
        assert!(
            said.contains(&format!(
                "MODIFIED org1/{name}  (its files are not the ones that were installed; it \
                 is not loaded. Fetch them again: limen-cli update org1/{name})"
            )),
            "{said}"
        );
    }

    // The website away: said, and nothing changes.
    let (out, said) = limen_at("http://127.0.0.1:9", &home, &["update", "org1/calm"]);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("org1/calm 1.0.0 was not fetched again: the website cannot be asked now"),
        "{said}"
    );
    let (out, said) = limen(web, &home, &["describe", "calm"]);
    assert!(
        !out.status.success() && started("edited").is_empty(),
        "{said}"
    );

    // Fetched again: that one is started, the other still is not.
    let (out, said) = limen(web, &home, &["update", "org1/calm"]);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("org1/calm: 1.0.0 was fetched again and put in place"),
        "{said}"
    );
    let (_, said) = limen(web, &home, &["describe", "calm"]);
    assert_eq!(started("ran"), ["calm"], "{said}");
    assert!(started("edited").is_empty(), "{said}");
    assert!(said.contains("limen-cli update org1/bold"), "{said}");
    forget();

    // And the other: the approval it had is of these very files.
    let (out, said) = limen(web, &home, &["update", "org1/bold"]);
    assert!(out.status.success(), "{said}");
    let (_, said) = limen(web, &home, &["describe", "calm"]);
    assert_eq!(started("ran"), ["calm", "bold"], "{said}");
    assert!(started("edited").is_empty(), "{said}");
    assert!(
        !said.contains("Refusing to run") && !said.contains("installed and not loaded"),
        "{said}"
    );
    let (out, said) = limen(web, &home, &["verify"]);
    assert!(out.status.success(), "{said}");
    assert_eq!(std::fs::read(home.join("trust.json")).unwrap(), approvals);
    // What it keeps outside its folder was not touched.
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "the module's own");
}
