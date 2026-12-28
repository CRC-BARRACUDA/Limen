//! The current workspace in `limen-cli`: `workspace` shows it,
//! `workspace use` changes the setting the window reads too, and
//! `--workspace` names another for one run without changing it.
//!
//! The keychain is a file that stands in for it (debug builds only), in a
//! temporary home; the platform and the website are servers on this machine.

use std::path::PathBuf;
use std::process::{Command, Output};

#[path = "../../limen-core/tests/support/platform.rs"]
mod platform;
#[path = "../../limen-registry/tests/support/mod.rs"]
mod support;
use platform::rotating_platform;

const MINE: &str = r#"{"workspaces":[
    {"id":"id-dev","name":"Development","slug":"dev","role":"admin"},
    {"id":"id-b1","name":"Branch 1","slug":"branch-1","role":"member"}]}"#;

fn temp(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("limen-cli-workspace-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Stand {
    home: PathBuf,
    keychain: PathBuf,
    api: String,
    site: String,
}

impl Stand {
    /// A home with somebody signed in, a platform, and a website under
    /// `/{tag}` that lists two workspaces of theirs.
    fn new(web: &support::Fake, tag: &str) -> Stand {
        let home = temp(tag);
        let (api, _state) = rotating_platform("rt-0");
        let keychain = home.join("keychain.json");
        std::fs::write(&keychain, serde_json::json!({ &api: "rt-0" }).to_string()).unwrap();
        web.put(&format!("/{tag}/api/v1/workspaces"), 200, MINE);
        Stand {
            home,
            keychain,
            api,
            site: format!("{}/{tag}/api/v1", web.base),
        }
    }

    fn limen(&self, args: &[&str]) -> (Output, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_limen-cli"))
            .args(args)
            .env("LIMEN_HOME", &self.home)
            .env("LIMEN_KEYCHAIN_FILE", &self.keychain)
            .env("LIMEN_PLATFORM_URL", &self.api)
            .env("LIMEN_PLATFORM_CLIENT_ID", "limen-test")
            .env("LIMEN_WEBSITE_URL", &self.site)
            .stdin(std::process::Stdio::null())
            .current_dir(&self.home)
            .output()
            .unwrap();
        let said = [out.stdout.as_slice(), out.stderr.as_slice()].concat();
        (out, String::from_utf8_lossy(&said).into_owned())
    }

    /// The setting, as the window would read it.
    fn setting(&self) -> serde_json::Value {
        let text = std::fs::read_to_string(self.home.join("settings.json")).unwrap_or("{}".into());
        serde_json::from_str::<serde_json::Value>(&text).unwrap()["workspace"].clone()
    }
}

fn marked(said: &str) -> Vec<&str> {
    said.lines().filter(|l| l.starts_with("* ")).collect()
}

fn asked(web: &support::Fake, under: &str) -> usize {
    web.requests(under).len()
}

#[test]
fn the_current_workspace_is_chosen_shown_and_left() {
    let web = support::server();
    let stand = Stand::new(web, "chosen");

    // A new Limen has none.
    let (out, said) = stand.limen(&["workspace"]);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("dev") && said.contains("branch-1"), "{said}");
    assert!(marked(&said).is_empty(), "{said}");
    assert!(
        said.contains("no workspace is current: the team's modules only"),
        "{said}"
    );
    assert_eq!(stand.setting(), serde_json::Value::Null);

    // One that is not theirs is not taken on trust; the setting stays.
    let (out, said) = stand.limen(&["workspace", "use", "acme"]);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("acme is not a workspace of yours that uses Limen. Yours: dev, branch-1"),
        "{said}"
    );
    assert_eq!(stand.setting(), serde_json::Value::Null);
    // Nor is "which" guessed.
    let (out, said) = stand.limen(&["workspace", "use"]);
    assert!(
        !out.status.success() && said.contains("say which"),
        "{said}"
    );

    // Chosen: kept by id, with its names, and marked in the list.
    let (out, said) = stand.limen(&["workspace", "use", "branch-1"]);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("the current workspace is now Branch 1 (branch-1), for Limen's window too"),
        "{said}"
    );
    assert_eq!(
        stand.setting(),
        serde_json::json!({"id": "id-b1", "slug": "branch-1", "name": "Branch 1"})
    );
    let (_, said) = stand.limen(&["workspace"]);
    assert_eq!(marked(&said).len(), 1, "{said}");
    assert!(marked(&said)[0].contains("branch-1"), "{said}");
    assert!(
        said.contains("the current workspace is Branch 1 (branch-1)"),
        "{said}"
    );

    // Another for one run: marked for it, and the setting is as it was.
    let (out, said) = stand.limen(&["workspace", "--workspace", "dev"]);
    assert!(out.status.success(), "{said}");
    assert!(
        marked(&said)[0].contains("dev") && said.contains("this run works in dev (--workspace)"),
        "{said}"
    );
    assert_eq!(stand.setting()["id"], "id-b1");
    let (out, said) = stand.limen(&["workspace", "--workspace", "acme"]);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("--workspace acme: not a workspace of yours"),
        "{said}"
    );
    // The flag and the setting are not changed together.
    let (out, said) = stand.limen(&["workspace", "use", "dev", "--workspace", "dev"]);
    assert!(
        !out.status.success() && said.contains("Give one of the two"),
        "{said}"
    );
    assert_eq!(stand.setting()["id"], "id-b1");

    // The user is no longer a member of it: said, and nothing is changed
    // by being told.
    web.put(
        "/chosen/api/v1/workspaces",
        200,
        r#"{"workspaces":[{"id":"id-dev","name":"Development","slug":"dev","role":"admin"}]}"#,
    );
    let (out, said) = stand.limen(&["workspace"]);
    assert!(out.status.success(), "{said}");
    assert!(marked(&said).is_empty(), "{said}");
    assert!(
        said.contains("the current workspace, Branch 1 (branch-1), is not among them"),
        "{said}"
    );
    assert_eq!(stand.setting()["id"], "id-b1");

    // No workspace: nobody is asked for it, and the other settings stay.
    let before = asked(web, "/chosen/api/v1/workspaces");
    let (out, said) = stand.limen(&["workspace", "use", "--none"]);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("no workspace is current now"), "{said}");
    assert_eq!(
        asked(web, "/chosen/api/v1/workspaces"),
        before,
        "nothing was asked"
    );
    assert_eq!(stand.setting(), serde_json::Value::Null);
}

/// Choosing a workspace changes that setting and no other.
#[test]
fn choosing_a_workspace_keeps_the_other_settings() {
    let web = support::server();
    let stand = Stand::new(web, "kept");
    std::fs::write(
        stand.home.join("settings.json"),
        r#"{"version":"1.0.0-rc.1","language":"uk","favorites":["sysinfo"],"providers":{"sysinfo":"org1/sysinfo"}}"#,
    )
    .unwrap();
    let (out, said) = stand.limen(&["workspace", "use", "dev"]);
    assert!(out.status.success(), "{said}");
    let text = std::fs::read_to_string(stand.home.join("settings.json")).unwrap();
    let now: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(now["workspace"]["id"], "id-dev");
    assert_eq!(now["language"], "uk");
    assert_eq!(now["favorites"], serde_json::json!(["sysinfo"]));
    assert_eq!(now["providers"]["sysinfo"], "org1/sysinfo");
}

/// A member installs a private module of the workspace and updates it, in
/// the current workspace or the one named for the run. With no workspace,
/// or signed out, it is not to be had — and an installed one stays.
#[test]
fn a_private_module_is_installed_and_updated_in_the_workspace() {
    use limen_registry::Lockfile;
    use limen_sign::testing::Signer;
    use support::{Org, copy, entry, module, signed_as, tmp};
    let web = support::server();
    let mut stand = Stand::new(web, "member");
    // The website the helpers publish on, and everything under a
    // workspace of it only for somebody signed in.
    stand.site = web.site_api();
    web.put("/site/api/v1/workspaces", 200, MINE);
    web.members_only("/site/api/v1/workspaces/", "*");
    let org1 = Org::new("org1", "Org One");
    let key = Signer::new("org1");
    web.keys_of(&org1, &[(&key, "active")]);
    let publish = |version: &str| {
        let dir = tmp(&format!("cli-ws-tree-{version}"));
        copy(&module("vault-probe", version), &dir);
        let signature = signed_as(&key, "org1", &dir);
        web.publish_in(
            "id-dev",
            &org1,
            "vault-probe",
            version,
            &dir,
            Some(&signature),
            "private",
        );
        web.listed_in(
            "id-dev",
            &[entry(&org1.owner(), "vault-probe", version, "private")],
        );
    };
    publish("0.3.0");
    let version = || {
        let lock = Lockfile::load(&stand.home.join("limen.lock")).unwrap_or_default();
        lock.by_id("org1/vault-probe")
            .map(|e| e.version_in(Some("id-dev")).to_string())
    };
    let add = ["add", "org1/vault-probe", "--trust-key", key.fingerprint];

    // No workspace: asked for as anybody asks, and a private module is
    // there for nobody.
    web.put(
        "/site/api/v1/modules/org1/vault-probe/versions/latest",
        404,
        r#"{"error":"module_not_found","error_description":"No such module."}"#,
    );
    let (out, said) = stand.limen(&add);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("no such module on the website: org1/vault-probe"),
        "{said}"
    );
    assert_eq!(version(), None);

    // In the one named for the run: installed. The setting is as it was.
    let named = [&["--workspace", "dev"], &add[..]].concat();
    let (out, said) = stand.limen(&named);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("org1/vault-probe v0.3.0"), "{said}");
    assert_eq!(version().as_deref(), Some("0.3.0"));
    assert_eq!(stand.setting(), serde_json::Value::Null);
    // A workspace of theirs that is not shown it: no such module there.
    web.put(
        "/site/api/v1/workspaces/id-b1/modules/org1/other/versions/latest",
        404,
        r#"{"error":"module_not_found","error_description":"no such module"}"#,
    );
    let (out, said) = stand.limen(&["--workspace", "branch-1", "add", "org1/other"]);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("no such module on the website for the current workspace: org1/other"),
        "{said}"
    );

    // A newer version. With no workspace it is not looked for.
    publish("0.4.0");
    let (out, said) = stand.limen(&["update", "org1/vault-probe"]);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("updated 0 module(s)")
            && said.contains("no version of it is installed for this workspace"),
        "{said}"
    );
    assert_eq!(version().as_deref(), Some("0.3.0"));

    // Signed out, in the workspace: said, and it stays as it is. Nothing
    // went wrong: the module runs, and is not updated until they sign in.
    let (out, _) = stand.limen(&["workspace", "use", "dev"]);
    assert!(out.status.success());
    let signed_in = std::fs::read(&stand.keychain).unwrap();
    std::fs::write(&stand.keychain, "{}").unwrap();
    let (out, said) = stand.limen(&["update"]);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("org1/vault-probe") && said.to_lowercase().contains("sign in"),
        "{said}"
    );
    assert_eq!(version().as_deref(), Some("0.3.0"));
    std::fs::write(&stand.keychain, signed_in).unwrap();

    // Signed in, in the current workspace: updated.
    let (out, said) = stand.limen(&["update"]);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("updated 1 module(s)") && said.contains("org1/vault-probe v0.4.0"),
        "{said}"
    );
    assert_eq!(version().as_deref(), Some("0.4.0"));
    // The sign-in went to the website's workspaces, and nowhere else on it.
    let signed: Vec<String> = web
        .requests("/site/")
        .into_iter()
        .filter(|head| head.contains("Authorization:"))
        .map(|head| head.lines().next().unwrap_or_default().to_string())
        .collect();
    assert!(
        signed.iter().any(|l| l.contains("/versions/0.4.0/source ")),
        "{signed:?}"
    );
    assert!(
        signed
            .iter()
            .all(|l| l.starts_with("GET /site/api/v1/workspaces")),
        "{signed:?}"
    );
    // The version is the workspace's: listed and loaded in Development,
    // where it was installed, and not in Branch 1 or with no workspace —
    // it does not go on with another workspace's version there.
    let line = |said: &str| -> String {
        said.lines()
            .find(|l| l.contains("org1/vault-probe"))
            .unwrap_or_default()
            .to_string()
    };
    let (out, said) = stand.limen(&["list"]);
    assert!(
        out.status.success() && line(&said).contains("0.4.0"),
        "{said}"
    );
    let (out, said) = stand.limen(&["modules"]);
    assert!(
        out.status.success() && said.contains("vault-probe"),
        "{said}"
    );
    let (out, said) = stand.limen(&["--workspace", "branch-1", "list"]);
    assert!(
        out.status.success() && !line(&said).contains("0.4.0"),
        "{said}"
    );
    // Said as it is: installed, for another workspace, and how it is
    // added here. Not "missing", and not "modified".
    assert!(
        line(&said).contains("[not in this workspace: installed for another workspace")
            && line(&said).contains("limen-cli add org1/vault-probe")
            && !line(&said).contains("missing"),
        "{said}"
    );
    // Its files are where they were: nothing says they are gone, and no
    // command is named that would do nothing.
    assert!(
        !said.contains("its files are gone") && !said.contains("Fetch them again"),
        "{said}"
    );
    let (out, said) = stand.limen(&["--workspace", "branch-1", "modules"]);
    assert!(
        out.status.success() && !said.contains("vault-probe"),
        "{said}"
    );
    let (out, _) = stand.limen(&["workspace", "use", "--none"]);
    assert!(out.status.success());
    let (out, said) = stand.limen(&["modules"]);
    assert!(
        out.status.success() && !said.contains("vault-probe"),
        "{said}"
    );
    // Named for one run, with the setting on none: Development's again.
    let (out, said) = stand.limen(&["--workspace", "dev", "modules"]);
    assert!(
        out.status.success() && said.contains("vault-probe"),
        "{said}"
    );
    assert_eq!(version().as_deref(), Some("0.4.0"));
}

/// A module that needs another organization's: each organization is asked
/// about — here, named by the fingerprint of its key — and with one of
/// the two unanswered nothing is installed.
#[test]
fn each_organization_of_one_install_is_agreed_to() {
    use limen_registry::Lockfile;
    use limen_sign::testing::Signer;
    use support::{Org, copy, module, signed_as, tmp};
    let web = support::server();
    let mut stand = Stand::new(web, "chain");
    stand.site = web.site_api();
    web.put("/site/api/v1/workspaces", 200, MINE);
    web.members_only("/site/api/v1/workspaces/", "*");
    let (org1, org2) = (Org::new("first", "Org One"), Org::new("second", "Org Two"));
    let (key1, key2) = (Signer::new("first"), Signer::new("second"));
    web.keys_of(&org1, &[(&key1, "active")]);
    web.keys_of(&org2, &[(&key2, "active")]);
    let publish = |org: &Org, key: &Signer, name: &str, more: &str| {
        let dir = tmp(&format!("cli-chain-{name}"));
        copy(&module(name, "1.0.0"), &dir);
        let manifest = std::fs::read_to_string(dir.join("limen.toml")).unwrap();
        std::fs::write(dir.join("limen.toml"), format!("{manifest}{more}")).unwrap();
        let signature = signed_as(key, &org.slug, &dir);
        web.publish_in(
            "id-dev",
            org,
            name,
            "1.0.0",
            &dir,
            Some(&signature),
            "private",
        );
        web.offers_in("id-dev", org, name, &["1.0.0"]);
    };
    publish(&org2, &key2, "chain-tool", "");
    publish(
        &org1,
        &key1,
        "chain-panel",
        "\n[dependencies]\n\"second/chain-tool\" = \">=1\"\n",
    );
    let installed = || {
        let lock = Lockfile::load(&stand.home.join("limen.lock")).unwrap_or_default();
        let mut all: Vec<String> = lock.modules.iter().map(|e| e.full_name()).collect();
        all.sort();
        all
    };

    // (Organizations of this test's own: the tests of this file share
    // one website.)
    // The first organization's key alone: the second is asked about, by
    // its own name and with its own key — and nothing is installed.
    let (out, said) = stand.limen(&[
        "--workspace",
        "dev",
        "add",
        "first/chain-panel",
        "--trust-key",
        key1.fingerprint,
    ]);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains(
            "second/chain-tool is published by Org Two (second), not by the Barracuda team."
        ),
        "{said}"
    );
    assert_eq!(installed(), Vec::<String>::new());
    assert!(!stand.home.join("organizations.json").exists());

    // Both: installed, the two of them.
    let (out, said) = stand.limen(&[
        "--workspace",
        "dev",
        "add",
        "first/chain-panel",
        "--trust-key",
        key1.fingerprint,
        "--trust-key",
        key2.fingerprint,
    ]);
    assert!(out.status.success(), "{said}");
    assert_eq!(installed(), ["first/chain-panel", "second/chain-tool"]);
}

/// `list` marks a revoked version with the reason, and `update` reports
/// it and takes the answer as a flag. Without the flag it is turned off
/// and stays so: nothing is chosen for the user.
#[test]
fn a_revoked_version_is_marked_in_the_list_and_answered_with_update() {
    use limen_registry::Lockfile;
    use limen_sign::testing::Signer;
    use support::{Org, copy, entry, module, revocation, signed_as, tmp};
    let web = support::server();
    let mut stand = Stand::new(web, "revoked");
    stand.site = web.site_api();
    web.put("/site/api/v1/workspaces", 200, MINE);
    web.members_only("/site/api/v1/workspaces/", "*");
    let fifth = Org::new("fifth", "Org Five");
    let key = Signer::new("fifth");
    web.keys_of(&fifth, &[(&key, "active")]);
    let publish = |version: &str| {
        let dir = tmp(&format!("cli-rv-tree-{version}"));
        copy(&module("cli-probe", version), &dir);
        let signature = signed_as(&key, "fifth", &dir);
        web.publish_in(
            "id-dev",
            &fifth,
            "cli-probe",
            version,
            &dir,
            Some(&signature),
            "private",
        );
        web.listed_in(
            "id-dev",
            &[entry(&fifth.owner(), "cli-probe", version, "private")],
        );
    };
    let version = || {
        let lock = Lockfile::load(&stand.home.join("limen.lock")).unwrap_or_default();
        lock.by_id("fifth/cli-probe")
            .map(|e| e.version_in(Some("id-dev")).to_string())
    };
    let line = |said: &str| -> String {
        said.lines()
            .find(|l| l.starts_with("fifth/cli-probe "))
            .unwrap_or_default()
            .to_string()
    };
    let ok = |args: &[&str]| -> String {
        let (out, said) = stand.limen(args);
        assert!(out.status.success(), "{args:?}: {said}");
        said
    };
    // Whether it is among the modules that are loaded: a line of its own,
    // not a word under "not loaded".
    let loaded = || {
        ok(&["modules"])
            .lines()
            .any(|l| l.starts_with("fifth/cli-probe "))
    };
    web.revoked(&[]);
    web.revoked_in("id-dev", &[]);
    ok(&["workspace", "use", "dev"]);
    publish("0.3.0");
    ok(&["add", "fifth/cli-probe", "--trust-key", key.fingerprint]);
    publish("0.4.0");
    ok(&["update"]);
    assert_eq!(version().as_deref(), Some("0.4.0"));
    assert!(loaded(), "{}", ok(&["modules"]));
    assert!(!line(&ok(&["list"])).contains("revoked"));

    // Revoked. `update` says so, with the reason, where it runs and what
    // there is to choose — and chooses nothing: it is turned off.
    let taken_back = |versions: &[&str]| {
        let entries: Vec<String> = versions
            .iter()
            .map(|v| revocation(&fifth.owner(), "cli-probe", v, "revoked", "it leaks"))
            .collect();
        web.revoked_in("id-dev", &entries);
    };
    taken_back(&["0.4.0"]);
    let said = ok(&["update"]);
    for part in [
        "fifth/cli-probe 0.4.0: it was revoked: it leaks",
        "it runs in: Development (dev)",
        "it is turned off. Say what to do with it: limen-cli update --revoked keep|remove|rollback|wait",
        "rollback would bring 0.3.0",
    ] {
        assert!(said.contains(part), "{part}\n{said}");
    }
    assert_eq!(version().as_deref(), Some("0.4.0"));
    assert!(!loaded());
    let said = ok(&["modules"]);
    assert!(
        said.contains("is installed and not loaded: it was revoked: it leaks"),
        "{said}"
    );
    let listed = line(&ok(&["list"]));
    assert!(
        listed.contains("0.4.0")
            && listed.contains("[revoked: it was revoked: it leaks; installed, not loaded]"),
        "{listed}"
    );
    // Not one of the choices: refused, and nothing is done.
    let (out, said) = stand.limen(&["update", "--revoked", "later"]);
    assert!(!out.status.success(), "{said}");
    assert_eq!(version().as_deref(), Some("0.4.0"));

    // Rolled back with the flag: the version kept on the disk runs.
    let said = ok(&["update", "--revoked", "rollback"]);
    assert!(
        said.contains("rolled back to 0.3.0 in: Development (dev)"),
        "{said}"
    );
    assert_eq!(version().as_deref(), Some("0.3.0"));
    assert!(loaded());
    assert!(!line(&ok(&["list"])).contains("revoked"));
    // Answered: the next update has nothing to ask about it, and does
    // not go back up to the revoked version.
    let said = ok(&["update", "--revoked", "remove"]);
    assert!(!said.contains("Say what to do"), "{said}");
    assert!(
        said.contains("fifth/cli-probe: 0.4.0 is not installed: it was revoked: it leaks"),
        "{said}"
    );
    assert_eq!(version().as_deref(), Some("0.3.0"));

    // That one is revoked too, and there is nothing earlier: said. Kept
    // with the flag, it runs, and the list still says what it is.
    taken_back(&["0.3.0", "0.4.0"]);
    let said = ok(&["update", "fifth/cli-probe"]);
    assert!(
        said.contains("fifth/cli-probe 0.3.0: it was revoked: it leaks")
            && said.contains("there is no earlier version to roll back to"),
        "{said}"
    );
    assert!(!loaded());
    let said = ok(&["update", "fifth/cli-probe", "--revoked", "keep"]);
    assert!(
        said.contains("kept: it runs, though it was revoked"),
        "{said}"
    );
    assert!(loaded());
    let listed = line(&ok(&["list"]));
    assert!(
        listed.contains("[revoked, and kept: it was revoked: it leaks]"),
        "{listed}"
    );
    let said = ok(&["update"]);
    assert!(
        said.contains("kept: it runs") && !said.contains("Say what to do"),
        "{said}"
    );
    // The answer can be changed: all four are open still, and it says so.
    assert!(
        said.contains("to change that: limen-cli update --revoked keep|remove|rollback|wait"),
        "{said}"
    );

    // A later answer replaces an earlier one, and what changed is said.
    let said = ok(&["update", "--revoked", "wait"]);
    assert!(
        said.contains("was: keep, now: wait")
            && said.contains("it stays installed, and is not loaded"),
        "{said}"
    );
    assert!(!loaded(), "it stopped");
    // The same answer again changes nothing, and is no failure.
    let said = ok(&["update", "fifth/cli-probe", "--revoked", "wait"]);
    assert!(
        said.contains("that is the answer it has: nothing changed"),
        "{said}"
    );
    // One that cannot be applied — there is nothing to roll back to —
    // is an error, said, and the answer there was stands.
    let (out, said) = stand.limen(&["update", "--revoked", "rollback"]);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("not done:")
            && said.contains("there is no earlier version to go back to")
            && said.contains("the answer about a revoked version was not applied to 1"),
        "{said}"
    );
    assert!(!loaded());
    assert!(
        line(&ok(&["list"])).contains("installed, not loaded"),
        "still waiting"
    );
    // An answer for a module of which nothing is revoked: an error too.
    let (out, said) = stand.limen(&["update", "ws-plain", "--revoked", "remove"]);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains(
            "--revoked remove was not applied: no installed version of ws-plain is revoked"
        ),
        "{said}"
    );
    let said = ok(&["update", "--revoked", "keep"]);
    assert!(said.contains("was: wait, now: keep"), "{said}");
    assert!(loaded());
    // The last module of this home goes with it: the update after it
    // has nothing to do, and says so in its own way.
    let (_, said) = stand.limen(&["update", "--revoked", "remove"]);
    assert!(
        said.contains("was: keep, now: remove") && said.contains("removed"),
        "{said}"
    );
    assert_eq!(version(), None);
}

/// Access that ended — signed out, removed from the workspace, the module
/// taken back: the module runs, `list` says which of the three it is, and
/// `update` says so and does not fail. An outage is none of them: it
/// marks nothing.
#[test]
fn a_module_whose_access_ended_runs_and_is_marked() {
    use limen_registry::Lockfile;
    use limen_sign::testing::Signer;
    use support::{Org, copy, entry, module, signed_as, tmp};
    let web = support::server();
    let stand = Stand::new(web, "access");
    // A corner of the website of this test's own: who is a member of
    // what changes here, and the other tests' workspaces are not touched.
    const THEIRS: &str = r#"{"workspaces":[
        {"id":"id-acc","name":"Access Team","slug":"acc","role":"member"},
        {"id":"id-b1","name":"Branch 1","slug":"branch-1","role":"member"}]}"#;
    let corner = "/access/api/v1";
    let sixth = Org::new("sixth", "Org Six");
    let key = Signer::new("sixth");
    let mirror = || {
        web.mirror("/site/api/v1", corner);
        web.put(&format!("{corner}/workspaces"), 200, THEIRS);
    };
    let publish = |version: &str| {
        let dir = tmp(&format!("cli-acc-tree-{version}"));
        copy(&module("acc-probe", version), &dir);
        let signature = signed_as(&key, "sixth", &dir);
        web.publish_in(
            "id-acc",
            &sixth,
            "acc-probe",
            version,
            &dir,
            Some(&signature),
            "private",
        );
        web.listed_in(
            "id-acc",
            &[entry(&sixth.owner(), "acc-probe", version, "private")],
        );
        mirror();
    };
    web.keys_of(&sixth, &[(&key, "active")]);
    web.revoked(&[]);
    web.revoked_in("id-acc", &[]);
    web.members_only(&format!("{corner}/workspaces/"), "*");
    publish("0.3.0");
    let ok = |args: &[&str]| -> String {
        let (out, said) = stand.limen(args);
        assert!(out.status.success(), "{args:?}: {said}");
        said
    };
    let line = |said: &str| -> String {
        said.lines()
            .find(|l| l.starts_with("sixth/acc-probe "))
            .unwrap_or_default()
            .to_string()
    };
    // It is loaded: a line of its own among the modules, the version it
    // was, and nothing is said of it under "not loaded".
    let runs = || {
        let said = ok(&["modules"]);
        assert!(!said.contains("installed and not loaded"), "{said}");
        let lock = Lockfile::load(&stand.home.join("limen.lock")).unwrap_or_default();
        let version = lock
            .by_id("sixth/acc-probe")
            .map(|e| e.version_in(Some("id-acc")).to_string());
        said.lines().any(|l| l.starts_with("sixth/acc-probe "))
            && version.as_deref() == Some("0.3.0")
    };
    ok(&["workspace", "use", "acc"]);
    ok(&["add", "sixth/acc-probe", "--trust-key", key.fingerprint]);
    assert!(runs());
    let said = ok(&["update"]);
    assert!(
        said.contains("sixth/acc-probe: nothing newer released"),
        "{said}"
    );
    let unmarked = |listed: &str| !listed.contains('[');
    assert!(unmarked(&line(&ok(&["list"]))), "{}", ok(&["list"]));

    // The website does not answer: nothing is marked, and it runs.
    let away = Stand {
        home: stand.home.clone(),
        keychain: stand.keychain.clone(),
        api: stand.api.clone(),
        site: "http://127.0.0.1:9/access/api/v1".into(),
    };
    let (out, said) = away.limen(&["update"]);
    assert!(!out.status.success(), "{said}");
    let (out, said) = away.limen(&["list"]);
    assert!(out.status.success() && unmarked(&line(&said)), "{said}");
    let (out, said) = away.limen(&["modules"]);
    assert!(
        out.status.success() && said.contains("sixth/acc-probe "),
        "{said}"
    );
    assert!(unmarked(&line(&ok(&["list"]))), "{}", ok(&["list"]));
    assert!(runs());
    let marks = std::fs::read_to_string(stand.home.join("access.json")).unwrap_or_default();
    assert!(
        !marks.contains("ended") && !marks.contains("not_shown"),
        "{marks}"
    );

    // Its owner takes the module back from the workspace.
    let at = format!("{corner}/workspaces/id-acc/modules/sixth/acc-probe");
    for path in [at.clone(), format!("{at}/versions/latest")] {
        web.put(
            &path,
            404,
            r#"{"error":"module_not_found","error_description":"gone"}"#,
        );
    }
    let said = ok(&["update"]);
    assert!(
        said.contains("sixth/acc-probe: the current workspace is not shown it"),
        "{said}"
    );
    let listed = line(&ok(&["list"]));
    assert!(
        listed.contains("0.3.0") && listed.contains("[no longer available to you; not updated]"),
        "{listed}"
    );
    assert!(runs());
    // Given again: the mark goes.
    mirror();
    ok(&["update"]);
    assert!(unmarked(&line(&ok(&["list"]))), "{}", ok(&["list"]));

    // Removed from the workspace: under it everything answers "no such
    // workspace for you", and a newer version there is not theirs.
    publish("0.4.0");
    web.members_only(&format!("{corner}/workspaces/id-acc/"), "nobody-has-this");
    let said = ok(&["update"]);
    assert!(
        said.contains(
            "sixth/acc-probe: you no longer have access to the workspace it came through; \
             not updated. It stays as it is, and runs"
        ),
        "{said}"
    );
    assert!(said.contains("updated 0 module(s)"), "{said}");
    let listed = line(&ok(&["list"]));
    assert!(
        listed.contains("0.3.0")
            && listed.contains(
                "[you no longer have access to the workspace it came through; not updated]"
            ),
        "{listed}"
    );
    assert!(!listed.contains("revoked"), "{listed}");
    assert!(runs());
    // Not to be had anew.
    let (out, said) = stand.limen(&["add", "sixth/acc-probe@0.4.0"]);
    assert!(
        !out.status.success() && said.contains("access ended"),
        "{said}"
    );
    assert!(runs());

    // The website's list of their workspaces no longer has it. It stays
    // among them, marked, for as long as a module is installed under it.
    web.put(
        &format!("{corner}/workspaces"),
        200,
        r#"{"workspaces":[{"id":"id-b1","name":"Branch 1","slug":"branch-1","role":"member"}]}"#,
    );
    let said = ok(&["workspace"]);
    let kept: Vec<&str> = said.lines().filter(|l| l.contains(" acc ")).collect();
    assert_eq!(kept.len(), 1, "{said}");
    assert!(
        kept[0].starts_with("* acc")
            && kept[0].contains("Access Team")
            && kept[0].contains("[no access: its installed modules run, and are not updated]"),
        "{said}"
    );
    assert!(
        said.contains(
            "the current workspace is Access Team (acc): you no longer have access to it"
        ),
        "{said}"
    );
    assert!(said.lines().any(|l| l.starts_with("  branch-1")), "{said}");
    // It is still a workspace to work in: left, named for one run, and
    // made the current one again — its module runs each time.
    let loaded = |said: &str| said.lines().any(|l| l.starts_with("sixth/acc-probe "));
    ok(&["workspace", "use", "--none"]);
    assert!(!loaded(&ok(&["modules"])));
    assert!(loaded(&ok(&["--workspace", "acc", "modules"])));
    let said = ok(&["--workspace", "acc", "workspace"]);
    assert!(
        said.contains("this run works in acc (--workspace)"),
        "{said}"
    );
    let listed = line(&ok(&["--workspace", "acc", "list"]));
    assert!(
        listed.contains("not updated]") && listed.contains("0.3.0"),
        "{listed}"
    );
    let said = ok(&["workspace", "use", "acc"]);
    assert!(
        said.contains("the current workspace is now Access Team (acc)"),
        "{said}"
    );
    assert!(runs());
    // One that was never theirs is not taken on its name.
    let (out, said) = stand.limen(&["workspace", "use", "acme"]);
    assert!(
        !out.status.success() && said.contains("acme is not a workspace of yours"),
        "{said}"
    );
    // The website away: nothing is concluded, and the workspace named
    // for a run is still that one — what runs there is on the disk.
    let (out, said) = away.limen(&["--workspace", "acc", "modules"]);
    assert!(out.status.success() && loaded(&said), "{said}");
    web.put(&format!("{corner}/workspaces"), 200, THEIRS);

    // Signed out — the keychain holds nothing — while a member again:
    // said as that, and nothing is asked about the module.
    web.members_only(&format!("{corner}/workspaces/id-acc/"), "*");
    let keychain = std::fs::read_to_string(&stand.keychain).unwrap();
    std::fs::write(&stand.keychain, "{}").unwrap();
    let asked = asked(web, &format!("{corner}/workspaces/id-acc/modules"));
    let said = ok(&["update"]);
    assert!(
        said.contains("sixth/acc-probe: sign in to check for updates. It stays as it is, and runs"),
        "{said}"
    );
    assert_eq!(
        asked,
        self::asked(web, &format!("{corner}/workspaces/id-acc/modules"))
    );
    let listed = line(&ok(&["list"]));
    assert!(
        listed.contains("[sign in to check for updates]"),
        "{listed}"
    );
    assert!(runs());
    // Signed out, the workspace is still one to name for a run; one
    // with nothing installed under it is not.
    ok(&["workspace", "use", "--none"]);
    assert!(loaded(&ok(&["--workspace", "acc", "modules"])));
    let (out, said) = stand.limen(&["--workspace", "branch-1", "modules"]);
    assert!(!out.status.success(), "{said}");
    ok(&["workspace", "use", "acc"]);
    // Signed in again, and a member: updated, and nothing is marked.
    std::fs::write(&stand.keychain, keychain).unwrap();
    let said = ok(&["update"]);
    assert!(said.contains("updated 1 module(s)"), "{said}");
    let listed = line(&ok(&["list"]));
    assert!(listed.contains("0.4.0") && unmarked(&listed), "{listed}");
}
