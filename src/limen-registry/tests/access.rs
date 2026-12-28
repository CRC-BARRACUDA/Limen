//! Access that ended: signed out, removed from the workspace, the module
//! or its version taken back. What is installed keeps working, is marked
//! and is not updated — and each is told from an outage, which says
//! nothing, and from a revocation, which stops the module.

mod support;

use limen_registry::website::Workspace;
use limen_registry::*;
use limen_sign::testing::Signer;
use std::sync::Arc;
use support::{
    Bearer, Fake, Org, copy, entry, module, revocation, signed_as, site, team_keys, tmp,
};

const DEV: &str = "id-dev";
const BRANCH: &str = "id-b1";

/// Nobody is signed in: there is no token to ask with.
struct Nobody;

impl SignedIn for Nobody {
    fn token(&self) -> Result<String, MemberError> {
        Err(MemberError::NotSignedIn("nobody is signed in".into()))
    }
    fn renewed(&self) -> Result<String, MemberError> {
        self.token()
    }
    fn signed_in(&self) -> bool {
        false
    }
}

/// A sign-in the platform no longer renews: it looks like one until it
/// is used.
struct Expired;

impl SignedIn for Expired {
    fn token(&self) -> Result<String, MemberError> {
        Err(MemberError::SignedOut)
    }
    fn renewed(&self) -> Result<String, MemberError> {
        Err(MemberError::SignedOut)
    }
}

fn workspace(id: &str, slug: &str, name: &str) -> Workspace {
    Workspace {
        id: id.into(),
        slug: slug.into(),
        name: name.into(),
        role: "member".into(),
    }
}

/// What is loaded of Limen's own folder in `workspace`, as
/// `owner/name/version`.
fn loaded(home: &std::path::Path, workspace: Option<&str>) -> Vec<String> {
    let modules = home.join("modules");
    let mut dirs: Vec<String> = loadable(home, workspace)
        .dirs
        .iter()
        .map(|dir| {
            dir.strip_prefix(&modules)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    dirs.sort();
    dirs
}

struct Stand {
    web: &'static Fake,
    home: std::path::PathBuf,
    org1: Org,
    key: Signer,
}

impl Stand {
    /// A home where a member of Development has the team's `ac-plain` and
    /// org1's private `ac-own` 0.3.0 and `ac-two` 1.0.0.
    fn new(web: &'static Fake, tag: &str) -> Stand {
        let home = tmp(tag);
        set_registry_cache_dir(home.clone());
        set_website(Some(web.site_api()));
        web.open_to_anybody();
        web.members_only("/site/api/v1/workspaces/", "member-token");
        web.revoked(&[]);
        web.revoked_in(DEV, &[]);
        let stand = Stand {
            web,
            home,
            org1: Org::new("org1", "Org One"),
            key: Signer::new("org1"),
        };
        web.keys_of(&stand.org1, &[(&stand.key, "active")]);
        let plain = tmp("ac-tree-plain");
        copy(&module("ac-plain", "1.0.0"), &plain);
        web.release("ac-plain", "", "1.0.0", &plain);
        web.offers("ac-plain", &[("1.0.0", None)]);
        web.catalogue(&[("ac-plain", "", "1.0.0")]);
        stand.publish("ac-own", "0.3.0");
        stand.publish("ac-two", "1.0.0");
        stand.lists(&[("ac-own", "0.3.0"), ("ac-two", "1.0.0")]);
        let dev = stand.member();
        dev.add("ac-plain").unwrap();
        dev.add("org1/ac-own").unwrap();
        dev.add("org1/ac-two").unwrap();
        stand
    }

    /// org1 gives Development this version of its module: the newest
    /// there from now on.
    fn publish(&self, name: &str, version: &str) {
        let dir = tmp(&format!("ac-tree-{name}-{version}"));
        copy(&module(name, version), &dir);
        let signature = signed_as(&self.key, "org1", &dir);
        self.web.publish_in(
            DEV,
            &self.org1,
            name,
            version,
            &dir,
            Some(&signature),
            "private",
        );
    }

    /// What Development's members are listed of org1's.
    fn lists(&self, modules: &[(&str, &str)]) {
        let entries: Vec<String> = modules
            .iter()
            .map(|(name, version)| entry(&self.org1.owner(), name, version, "private"))
            .collect();
        self.web.listed_in(DEV, &entries);
    }

    fn as_who(&self, who: Arc<dyn SignedIn + Send + Sync>) -> Registry {
        Registry::new(&self.home)
            .with_keys(team_keys())
            .in_workspace(DEV, who)
            .agreeing(Agreement {
                workspace_id: self.org1.id.clone(),
                fingerprints: vec![self.key.fingerprint.to_string()],
            })
    }

    /// The member of Development.
    fn member(&self) -> Registry {
        self.as_who(Arc::new(Bearer("member-token")))
    }

    fn entry(&self, id: &str) -> LockEntry {
        let lock = Lockfile::load(&self.home.join("limen.lock")).unwrap();
        lock.by_id(id).cloned().unwrap()
    }

    /// Why each of the three modules is not updated, as `reg` has it.
    fn marks(&self, reg: &Registry) -> [Option<NotUpdated>; 3] {
        ["ac-plain", "org1/ac-own", "org1/ac-two"].map(|id| reg.not_updated(&self.entry(id)))
    }

    fn record(&self) -> Option<String> {
        std::fs::read_to_string(self.home.join("access.json")).ok()
    }
}

const ALL: [&str; 3] = [
    "barracuda/ac-plain/1.0.0",
    "org1/ac-own/0.3.0",
    "org1/ac-two/1.0.0",
];

fn note_of<'a>(report: &'a InstallReport, module: &str) -> &'a str {
    report
        .notes
        .iter()
        .find(|note| note.starts_with(&format!("{module}:")))
        .map(String::as_str)
        .unwrap_or_default()
}

/// Signed out, a workspace's module keeps working — the workspace's own
/// version of it, from the record — is marked "sign in to check for
/// updates", and an update says so and asks the website nothing about it.
/// A website that does not answer is none of this: it marks nothing.
#[test]
fn signed_out_a_workspaces_module_runs_and_is_not_updated() {
    let (_held, web) = site();
    let stand = Stand::new(web, "ac-out");
    let dev = stand.member();
    assert_eq!(loaded(&stand.home, Some(DEV)), ALL);
    assert_eq!(stand.marks(&dev), [None, None, None]);
    let report = dev.update(None).unwrap();
    assert!(report.refused.is_empty() && report.installed.is_empty());
    assert_eq!(stand.marks(&dev), [None, None, None]);

    // An outage: the update of what could not be asked about fails, as
    // it did; nothing is marked, and nothing is on record.
    set_website(Some("http://127.0.0.1:9/site/api/v1".into()));
    let report = dev.update(None).unwrap();
    assert!(!report.refused.is_empty());
    assert_eq!(dev.workspace_updates(), None);
    assert_eq!(dev.check_revocations(Wait::No).unwrap().new.len(), 0);
    set_website(Some(web.site_api()));
    assert_eq!(stand.marks(&dev), [None, None, None]);
    assert_eq!(stand.record(), None);
    assert_eq!(loaded(&stand.home, Some(DEV)), ALL);

    // Signed out: no sign-in at all, one with nobody in it, one the
    // platform no longer renews.
    stand.publish("ac-own", "0.4.0");
    let nobody = [
        Registry::new(&stand.home)
            .with_keys(team_keys())
            .of_workspace(DEV),
        stand.as_who(Arc::new(Nobody)),
    ];
    for reg in &nobody {
        let asked = web.requests("/site/api/v1/workspaces").len();
        assert_eq!(loaded(&stand.home, Some(DEV)), ALL);
        assert_eq!(
            stand.marks(reg),
            [
                None,
                Some(NotUpdated::SignedOut),
                Some(NotUpdated::SignedOut)
            ]
        );
        let report = reg.update(None).unwrap();
        assert!(report.refused.is_empty(), "{:?}", report.refused);
        assert!(report.installed.is_empty());
        assert_eq!(
            note_of(&report, "org1/ac-own"),
            "org1/ac-own: sign in to check for updates. It stays as it is, and runs"
        );
        assert!(note_of(&report, "org1/ac-two").contains("sign in to check for updates"));
        // The team's module is updated as ever: it needs no sign-in.
        assert_eq!(
            note_of(&report, "ac-plain"),
            "ac-plain: nothing newer released"
        );
        // Nothing was asked as a member.
        assert_eq!(web.requests("/site/api/v1/workspaces").len(), asked);
        assert_eq!(stand.entry("org1/ac-own").version_in(Some(DEV)), "0.3.0");
    }
    // The sign-in looks like one, and is refused when it is used: the
    // same words, and not a failure.
    let expired = stand.as_who(Arc::new(Expired));
    let report = expired.update(Some("org1/ac-own")).unwrap();
    assert!(report.refused.is_empty(), "{:?}", report.refused);
    assert!(note_of(&report, "org1/ac-own").contains("sign in to check for updates"));
    // It cannot be installed anew: signed out it is asked for as anybody
    // asks, and a private version is there for nobody.
    web.put(
        "/site/api/v1/modules/org1/ac-own/versions/0.4.0",
        404,
        r#"{"error":"module_not_found","error_description":"No such module."}"#,
    );
    let no = nobody[1].add("org1/ac-own@0.4.0").unwrap_err();
    assert!(
        format!("{no:#}").contains("no such module on the website: org1/ac-own"),
        "{no:#}"
    );
    // Signing out is not on record: signed in again, nothing is marked,
    // and the update comes.
    assert_eq!(stand.record(), None);
    assert_eq!(stand.marks(&dev), [None, None, None]);
    assert_eq!(dev.update(Some("org1/ac-own")).unwrap().installed.len(), 1);
    assert_eq!(stand.entry("org1/ac-own").version_in(Some(DEV)), "0.4.0");
    // With no workspace it is another matter: the module does not run
    // there at all, and that is what is said of it.
    let nowhere = Registry::new(&stand.home).with_keys(team_keys());
    assert_eq!(stand.marks(&nowhere), [None, None, None]);
}

/// The owner takes the installed version back, or the whole module: the
/// workspace is no longer shown it. It keeps working, is marked "no
/// longer available to you", and is not updated — not put back to the
/// older version either. Given again, the mark goes.
#[test]
fn a_version_taken_back_runs_and_is_marked() {
    let (_held, web) = site();
    let stand = Stand::new(web, "ac-back");
    let dev = stand.member();
    stand.publish("ac-own", "0.4.0");
    stand.lists(&[("ac-own", "0.4.0"), ("ac-two", "1.0.0")]);
    assert_eq!(dev.update(Some("org1/ac-own")).unwrap().installed.len(), 1);
    let now = [
        "barracuda/ac-plain/1.0.0",
        "org1/ac-own/0.4.0",
        "org1/ac-two/1.0.0",
    ];
    assert_eq!(loaded(&stand.home, Some(DEV)), now);
    assert_eq!(stand.marks(&dev), [None, None, None]);
    let gone = r#"{"error":"version_not_found","error_description":"gone"}"#;
    let own = format!("/site/api/v1/workspaces/{DEV}/modules/org1/ac-own");

    // 0.4.0 is taken back: the newest the workspace is shown is 0.3.0.
    // Heard at the check, which lists the workspace's modules…
    web.put(&format!("{own}/versions/0.4.0"), 404, gone);
    stand.publish("ac-own", "0.3.0");
    stand.lists(&[("ac-own", "0.3.0"), ("ac-two", "1.0.0")]);
    assert_eq!(dev.workspace_updates(), Some(Default::default()));
    assert_eq!(stand.marks(&dev), [None, Some(NotUpdated::Withdrawn), None]);
    std::fs::remove_file(stand.home.join("access.json")).unwrap();
    // …and at an update, which asks for the newest version.
    let report = dev.update(None).unwrap();
    assert!(report.refused.is_empty() && report.installed.is_empty());
    assert_eq!(
        note_of(&report, "org1/ac-own"),
        "org1/ac-own: no longer available to you; not updated. It stays as it is, and runs"
    );
    assert_eq!(
        note_of(&report, "org1/ac-two"),
        "org1/ac-two: nothing newer released"
    );
    assert_eq!(stand.marks(&dev), [None, Some(NotUpdated::Withdrawn), None]);
    // It runs, the version it was: not stopped, and not put back.
    assert_eq!(loaded(&stand.home, Some(DEV)), now);
    assert!(loadable(&stand.home, Some(DEV)).stopped.is_empty());
    assert!(dev.revoked(&stand.entry("org1/ac-own")).is_none());

    // The whole module is taken back from the workspace.
    for at in [own.clone(), format!("{own}/versions/latest")] {
        web.put(
            &at,
            404,
            gone.replace("version_not_found", "module_not_found"),
        );
    }
    stand.lists(&[("ac-two", "1.0.0")]);
    std::fs::remove_file(stand.home.join("access.json")).unwrap();
    let report = dev.update(Some("org1/ac-own")).unwrap();
    assert!(report.refused.is_empty() && report.installed.is_empty());
    assert!(!note_of(&report, "org1/ac-own").is_empty());
    assert_eq!(stand.marks(&dev), [None, Some(NotUpdated::Withdrawn), None]);
    std::fs::remove_file(stand.home.join("access.json")).unwrap();
    assert_eq!(dev.workspace_updates(), Some(Default::default()));
    assert_eq!(stand.marks(&dev), [None, Some(NotUpdated::Withdrawn), None]);
    assert_eq!(loaded(&stand.home, Some(DEV)), now);
    // Not to be had anew.
    assert!(dev.add("org1/ac-own@0.4.0").is_err());

    // An outage after that: the mark is as it was — nothing is taken
    // from a website that did not answer, either way.
    set_website(Some("http://127.0.0.1:9/site/api/v1".into()));
    assert_eq!(dev.workspace_updates(), None);
    let _ = dev.update(Some("org1/ac-own"));
    set_website(Some(web.site_api()));
    assert_eq!(stand.marks(&dev), [None, Some(NotUpdated::Withdrawn), None]);

    // Given again, with a newer version: the mark goes, and the update
    // is offered and comes.
    stand.publish("ac-own", "0.5.0");
    stand.lists(&[("ac-own", "0.5.0"), ("ac-two", "1.0.0")]);
    let newer = dev.workspace_updates().unwrap();
    assert_eq!(newer.get("org1/ac-own").map(String::as_str), Some("0.5.0"));
    assert_eq!(stand.marks(&dev), [None, None, None]);
    assert_eq!(dev.update(Some("org1/ac-own")).unwrap().installed.len(), 1);
    assert_eq!(stand.entry("org1/ac-own").version_in(Some(DEV)), "0.5.0");
}

/// Removed from the workspace: its modules keep working, are marked "no
/// access" and are not updated; the workspace is remembered, by the name
/// it had, for as long as modules are installed under it. A revocation is
/// another thing: it stops the module, and is said in its own words.
#[test]
fn removed_from_the_workspace_its_modules_run_and_are_marked() {
    let (_held, web) = site();
    let stand = Stand::new(web, "ac-removed");
    let dev = stand.member();
    let mine = [
        workspace(DEV, "dev", "Development"),
        workspace(BRANCH, "branch-1", "Branch 1"),
    ];
    // The website lists the user's workspaces: the one with modules
    // installed under it is remembered, and the other is not kept.
    dev.heard_workspaces(&mine);
    let remembered = dev.remembered_workspaces();
    assert_eq!(remembered.len(), 1);
    assert_eq!(
        (
            remembered[0].id.as_str(),
            remembered[0].name.as_str(),
            remembered[0].ended
        ),
        (DEV, "Development", false)
    );
    assert!(!stand.record().unwrap().contains("Branch 1"));
    assert_eq!(stand.marks(&dev), [None, None, None]);

    // Removed: every answer under the workspace is "no such workspace
    // for you". Heard at an update…
    stand.publish("ac-own", "0.4.0");
    web.members_only(&format!("/site/api/v1/workspaces/{DEV}/"), "somebody-else");
    let ended = [None, Some(NotUpdated::NoAccess), Some(NotUpdated::NoAccess)];
    let report = dev.update(None).unwrap();
    assert!(report.refused.is_empty(), "{:?}", report.refused);
    assert!(report.installed.is_empty());
    assert_eq!(
        note_of(&report, "org1/ac-own"),
        "org1/ac-own: you no longer have access to the workspace it came through; not \
         updated. It stays as it is, and runs"
    );
    assert_eq!(
        note_of(&report, "ac-plain"),
        "ac-plain: nothing newer released"
    );
    assert_eq!(stand.marks(&dev), ended);
    // …at the check…
    std::fs::remove_file(stand.home.join("access.json")).unwrap();
    assert_eq!(dev.workspace_updates(), None);
    assert_eq!(stand.marks(&dev), ended);
    // …and from the list of the user's workspaces, which no longer has
    // it — whichever workspace Limen works in then.
    std::fs::remove_file(stand.home.join("access.json")).unwrap();
    dev.heard_workspaces(&mine);
    assert_eq!(stand.marks(&dev), [None, None, None]);
    let elsewhere = Registry::new(&stand.home)
        .with_keys(team_keys())
        .in_workspace(BRANCH, Arc::new(Bearer("member-token")));
    elsewhere.heard_workspaces(&mine[1..]);
    assert_eq!(stand.marks(&dev), ended);
    let remembered = dev.remembered_workspaces();
    assert_eq!(
        (
            remembered[0].id.as_str(),
            remembered[0].name.as_str(),
            remembered[0].ended
        ),
        (DEV, "Development", true)
    );
    // The modules run, the versions they were.
    assert_eq!(loaded(&stand.home, Some(DEV)), ALL);
    assert!(loadable(&stand.home, Some(DEV)).stopped.is_empty());
    // Nothing new is installed there.
    let no = dev.add("org1/ac-own@0.4.0").unwrap_err();
    assert!(format!("{no:#}").contains("access ended"), "{no:#}");
    // The list of revoked versions of that workspace is closed too: not
    // read, and nothing is concluded from that.
    let checked = dev.check_revocations(Wait::No).unwrap();
    assert!(checked.new.is_empty());
    assert!(
        checked
            .not_read
            .iter()
            .any(|(from, _)| from == "workspace:id-dev")
    );
    assert_eq!(loaded(&stand.home, Some(DEV)), ALL);

    // An outage changes nothing of it.
    set_website(Some("http://127.0.0.1:9/site/api/v1".into()));
    assert_eq!(dev.workspace_updates(), None);
    set_website(Some(web.site_api()));
    assert_eq!(stand.marks(&dev), ended);

    // A member again: the marks go, and the update comes.
    web.members_only(&format!("/site/api/v1/workspaces/{DEV}/"), "member-token");
    stand.lists(&[("ac-own", "0.4.0"), ("ac-two", "1.0.0")]);
    assert!(dev.workspace_updates().unwrap().contains_key("org1/ac-own"));
    assert_eq!(stand.marks(&dev), [None, None, None]);
    assert!(!dev.remembered_workspaces()[0].ended);

    // A revocation is told from all of this: the version is stopped,
    // and it is that, not "not updated", that is said of it.
    web.revoked_in(
        DEV,
        &[revocation(
            &stand.org1.owner(),
            "ac-two",
            "1.0.0",
            "revoked",
            "it leaks",
        )],
    );
    assert_eq!(dev.check_revocations(Wait::No).unwrap().new.len(), 1);
    assert_eq!(
        loaded(&stand.home, Some(DEV)),
        ["barracuda/ac-plain/1.0.0", "org1/ac-own/0.3.0"]
    );
    // Its owner took it off the workspace's list as well: still the
    // revocation that is said.
    stand.lists(&[("ac-own", "0.4.0")]);
    let _ = dev.workspace_updates();
    assert!(dev.revoked(&stand.entry("org1/ac-two")).is_some());
    assert_eq!(stand.marks(&dev), [None, None, None]);

    // Removed, the last module of the workspace: it is not remembered
    // any longer than modules are installed under it.
    web.members_only(&format!("/site/api/v1/workspaces/{DEV}/"), "somebody-else");
    assert_eq!(dev.workspace_updates(), None);
    assert!(dev.remembered_workspaces()[0].ended);
    assert!(dev.remove("org1/ac-own").unwrap());
    assert!(dev.remove("org1/ac-two").unwrap());
    assert!(dev.remembered_workspaces().is_empty());
    dev.heard_workspaces(&mine[1..]);
    assert!(!stand.record().unwrap().contains("Development"));
}

/// A workspace that refuses the user stops nothing that is for everybody:
/// an organization's public module is updated and installed there as it
/// is for somebody signed out, and the update fails nothing. The
/// workspace's own versions stay as they are, each said once.
#[test]
fn refused_by_the_workspace_what_is_public_is_still_updated_and_installed() {
    let (_held, web) = site();
    let stand = Stand::new(web, "ac-public");
    let dev = stand.member();
    // org1 has a module for everybody too, and one that needs it.
    let public = |name: &str, version: &str, needs: Option<&str>| {
        let dir = tmp(&format!("ac-tree-{name}-{version}"));
        copy(&module(name, version), &dir);
        if let Some(needs) = needs {
            let manifest = std::fs::read_to_string(dir.join("limen.toml")).unwrap();
            std::fs::write(
                dir.join("limen.toml"),
                format!("{manifest}\n[dependencies]\n\"{needs}\" = \"*\"\n"),
            )
            .unwrap();
        }
        let signature = signed_as(&stand.key, "org1", &dir);
        // Anybody is shown it, and Development's members among them.
        web.publish_of(&stand.org1, name, version, &dir, Some(&signature));
        web.publish_in(
            DEV,
            &stand.org1,
            name,
            version,
            &dir,
            Some(&signature),
            "public",
        );
    };
    public("ac-open", "1.0.0", None);
    dev.add("org1/ac-open").unwrap();
    assert_eq!(stand.entry("org1/ac-open").version_in(Some(DEV)), "1.0.0");
    public("ac-open", "1.1.0", None);
    stand.publish("ac-own", "0.4.0");
    // An organization with a public module shows its keys to anybody;
    // what is Development's is for its members.
    web.open_to_anybody();
    web.members_only(&format!("/site/api/v1/workspaces/{DEV}/"), "member-token");

    let cases: [(Arc<dyn SignedIn + Send + Sync>, &str); 2] = [
        // No longer a member: "no such workspace for you".
        (
            Arc::new(Bearer("somebody-else")),
            "you no longer have access to the workspace it came through; not updated",
        ),
        // The sign-in is no longer taken, nor renewed.
        (Arc::new(Expired), "sign in to check for updates"),
    ];
    for (who, why) in cases {
        let who = stand.as_who(who);
        let before = stand
            .entry("org1/ac-open")
            .version_in(Some(DEV))
            .to_string();
        let report = who.update(None).unwrap();
        assert!(report.refused.is_empty(), "{:?}", report.refused);
        match before.as_str() {
            "1.0.0" => assert_eq!(
                report.installed.iter().map(|e| e.id()).collect::<Vec<_>>(),
                ["org1/ac-open"]
            ),
            _ => assert_eq!(
                note_of(&report, "org1/ac-open"),
                "org1/ac-open: nothing newer released"
            ),
        }
        assert_eq!(stand.entry("org1/ac-open").version_in(Some(DEV)), "1.1.0");
        for own in ["org1/ac-own", "org1/ac-two"] {
            assert_eq!(
                note_of(&report, own),
                format!("{own}: {why}. It stays as it is, and runs")
            );
        }
        assert_eq!(stand.entry("org1/ac-own").version_in(Some(DEV)), "0.3.0");
        // The one by its name, too.
        let report = who.update(Some("org1/ac-open")).unwrap();
        assert!(report.refused.is_empty(), "{:?}", report.refused);
    }

    // Installed there, with what it needs; the workspace's own is not.
    public("ac-needs", "1.0.0", Some("org1/ac-dep"));
    public("ac-dep", "2.0.0", None);
    web.put(
        "/site/api/v1/modules/org1/ac-dep",
        200,
        format!(
            r#"{{"name":"ac-dep","owner":{},"repo":"","latest":"2.0.0","versions":[{{"version":"2.0.0","platforms":[]}}]}}"#,
            stand.org1.owner()
        ),
    );
    let dev = stand.as_who(Arc::new(Bearer("somebody-else")));
    let report = dev.add("org1/ac-needs").unwrap();
    let mut installed: Vec<String> = report.installed.iter().map(|e| e.id()).collect();
    installed.sort();
    assert_eq!(installed, ["org1/ac-dep", "org1/ac-needs"]);
    let no = dev.add("org1/ac-own@0.4.0").unwrap_err();
    assert!(format!("{no:#}").contains("access ended"), "{no:#}");
    // Nothing of the public route carried the sign-in.
    assert!(
        web.requests("/api/v1/modules/org1/ac-")
            .iter()
            .all(|r| !r.to_lowercase().contains("authorization")),
        "the sign-in went with a request anybody makes"
    );
    assert_eq!(
        loaded(&stand.home, Some(DEV)),
        [
            "barracuda/ac-plain/1.0.0",
            "org1/ac-dep/2.0.0",
            "org1/ac-needs/1.0.0",
            "org1/ac-open/1.1.0",
            "org1/ac-own/0.3.0",
            "org1/ac-two/1.0.0",
        ]
    );
}

/// A version the website no longer offers, while the lists of revoked
/// versions cannot be read: it may have been revoked, and nobody could
/// say so. Nothing is concluded — it is not called "no longer available
/// to you" — and it runs. Once the list is read, it is what the list says.
#[test]
fn a_version_no_longer_offered_is_not_called_taken_back_while_the_lists_are_unread() {
    let (_held, web) = site();
    let stand = Stand::new(web, "ac-unread");
    let dev = stand.member();
    stand.publish("ac-own", "0.4.0");
    stand.lists(&[("ac-own", "0.4.0"), ("ac-two", "1.0.0")]);
    assert_eq!(dev.update(Some("org1/ac-own")).unwrap().installed.len(), 1);
    let now = [
        "barracuda/ac-plain/1.0.0",
        "org1/ac-own/0.4.0",
        "org1/ac-two/1.0.0",
    ];
    // 0.4.0 is revoked: the workspace is shown 0.3.0 as the newest — and
    // the list that would say why does not answer.
    let gone = r#"{"error":"version_not_found","error_description":"gone"}"#;
    let own = format!("/site/api/v1/workspaces/{DEV}/modules/org1/ac-own");
    web.put(&format!("{own}/versions/0.4.0"), 404, gone);
    stand.publish("ac-own", "0.3.0");
    stand.lists(&[("ac-own", "0.3.0"), ("ac-two", "1.0.0")]);
    let list = format!("/site/api/v1/workspaces/{DEV}/revocations");
    web.put(&list, 500, "{}");
    let checked = dev.check_revocations(Wait::No).unwrap();
    assert!(
        checked
            .not_read
            .iter()
            .any(|(from, _)| from == "workspace:id-dev"),
        "{:?}",
        checked.not_read
    );
    // At the check, and at an update: nothing is concluded.
    assert_eq!(dev.workspace_updates(), Some(Default::default()));
    assert_eq!(stand.marks(&dev), [None, None, None]);
    let report = dev.update(None).unwrap();
    assert!(report.refused.is_empty() && report.installed.is_empty());
    assert_eq!(
        note_of(&report, "org1/ac-own"),
        "org1/ac-own: the website no longer offers 0.4.0, and what was revoked could not be \
         read: nothing is concluded from that. It stays as it is, and runs"
    );
    assert_eq!(stand.marks(&dev), [None, None, None]);
    assert_eq!(loaded(&stand.home, Some(DEV)), now);

    // The list answers, and names it: revoked, in those words, and off.
    web.revoked_in(
        DEV,
        &[revocation(
            &stand.org1.owner(),
            "ac-own",
            "0.4.0",
            "revoked",
            "it leaks",
        )],
    );
    let checked = dev.check_revocations(Wait::No).unwrap();
    assert!(checked.not_read.is_empty(), "{:?}", checked.not_read);
    assert_eq!(checked.new.len(), 1);
    assert_eq!(stand.marks(&dev), [None, None, None]);
    assert_eq!(
        loadable(&stand.home, Some(DEV)).stopped,
        [("org1/ac-own".to_string(), "0.4.0".to_string())]
    );

    // The list answers, and does not name it: taken back, as it is said.
    web.revoked_in(DEV, &[]);
    dev.check_revocations(Wait::No).unwrap();
    let report = dev.update(None).unwrap();
    assert_eq!(
        note_of(&report, "org1/ac-own"),
        "org1/ac-own: no longer available to you; not updated. It stays as it is, and runs"
    );
    assert_eq!(stand.marks(&dev), [None, Some(NotUpdated::Withdrawn), None]);
}

/// A private version is made public: the installed copy is not fetched
/// again. Its entry stops being tied to the workspace, and it is the
/// version in every workspace and with none. Not on a member's word
/// alone: the website has it for anybody, asked as anybody.
#[test]
fn a_private_version_made_public_is_the_version_everywhere_and_not_fetched_again() {
    let (_held, web) = site();
    let stand = Stand::new(web, "ac-public");
    let dev = stand.member();
    let tied = stand.entry("org1/ac-own");
    assert_eq!(tied.installed[0].only_in, [DEV]);
    assert_eq!(tied.active, None);
    assert!(!loaded(&stand.home, None).contains(&"org1/ac-own/0.3.0".to_string()));
    let digest = tied.installed[0].digest.clone();
    let dir = tmp("ac-tree-ac-own-public");
    copy(&module("ac-own", "0.3.0"), &dir);
    let signature = signed_as(&stand.key, "org1", &dir);
    let public_at = |it: &str| it.contains("/api/v1/modules/org1/ac-own");
    let fetched = || {
        web.asked("ac-own")
            .iter()
            .filter(|it| it.contains("/source"))
            .count()
    };

    // The workspace's members are told it is public, and the website has
    // it for nobody else: it stays the workspace's.
    web.publish_in(
        DEV,
        &stand.org1,
        "ac-own",
        "0.3.0",
        &dir,
        Some(&signature),
        "public",
    );
    let had = fetched();
    let report = dev.update(Some("org1/ac-own")).unwrap();
    assert!(report.refused.is_empty() && report.installed.is_empty());
    assert!(web.asked("ac-own").iter().any(|it| public_at(it)));
    assert_eq!(stand.entry("org1/ac-own"), tied);

    // It is public: for anybody, too.
    web.publish_of(&stand.org1, "ac-own", "0.3.0", &dir, Some(&signature));
    let report = dev.update(Some("org1/ac-own")).unwrap();
    assert!(report.refused.is_empty() && report.installed.is_empty());
    assert_eq!(
        note_of(&report, "org1/ac-own"),
        "org1/ac-own: 0.3.0 is public now: it is the version everywhere, and was not fetched \
         again"
    );
    assert_eq!(fetched(), had, "not downloaded again");
    let free = stand.entry("org1/ac-own");
    assert!(free.installed[0].only_in.is_empty());
    assert_eq!(free.installed[0].digest, digest);
    assert_eq!(free.active.as_deref(), Some("0.3.0"));
    assert!(free.active_in.is_empty());
    // It runs here as before, with no workspace, and in another one.
    for place in [Some(DEV), None, Some("id-b1")] {
        assert!(
            loaded(&stand.home, place).contains(&"org1/ac-own/0.3.0".to_string()),
            "{place:?}"
        );
    }
    // The other private module is as it was.
    assert_eq!(stand.entry("org1/ac-two").installed[0].only_in, [DEV]);
    assert!(!loaded(&stand.home, None).contains(&"org1/ac-two/1.0.0".to_string()));
    // Said once: the next update has nothing to say of it but that.
    let report = dev.update(Some("org1/ac-own")).unwrap();
    assert_eq!(
        note_of(&report, "org1/ac-own"),
        "org1/ac-own: nothing newer released"
    );
}

/// An API key in place of a sign-in: nothing renews it.
struct Key(&'static str);

impl SignedIn for Key {
    fn token(&self) -> Result<String, MemberError> {
        Ok(self.0.to_string())
    }
    fn renewed(&self) -> Result<String, MemberError> {
        panic!("a key is not renewed")
    }
    fn renews(&self) -> bool {
        false
    }
}

/// Asked with an API key, and the website answers `401`: the key was
/// refused. It is said as that — not "sign in" — and asked once: a key is
/// not renewed. The module stays and runs.
#[test]
fn a_refused_key_is_not_renewed_and_the_module_stays() {
    let (_held, web) = site();
    let stand = Stand::new(web, "ac-key");
    let dev = stand.as_who(Arc::new(Key("member-token")));
    let latest = format!("/site/api/v1/workspaces/{DEV}/modules/org1/ac-own/versions/latest");
    web.put(
        &latest,
        401,
        r#"{"error":"unauthorized","error_description":"sign in"}"#,
    );
    let before = web.asked(&latest).len();
    let report = dev.update(Some("org1/ac-own")).unwrap();
    assert!(report.refused.is_empty() && report.installed.is_empty());
    assert_eq!(
        note_of(&report, "org1/ac-own"),
        "org1/ac-own: the website refused the API key in LIMEN_TOKEN; not updated. It stays as \
         it is, and runs"
    );
    assert_eq!(web.asked(&latest).len(), before + 1, "asked once");
    assert_eq!(loaded(&stand.home, Some(DEV)), ALL);
    // The workspaces' list, the same way.
    web.put("/site/api/v1/workspaces", 401, "{}");
    assert_eq!(
        limen_registry::website::workspaces(&Key("member-token")),
        Err(MemberError::KeyRefused)
    );
    assert_eq!(
        MemberError::KeyRefused.to_string(),
        "the website refused the API key in LIMEN_TOKEN: it was revoked, has expired, or is \
         not a key of this platform. Nothing was changed"
    );
}
