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
