//! The modules of a workspace: what a member is shown, what somebody who is
//! not a member is not, and where the sign-in goes.

mod support;

use limen_registry::website::Member;
use limen_registry::*;
use support::{Bearer, Org, TEAM, entry, site, tmp};

const DEV: &str = "id-dev";

/// A member's list has the team's modules, the organizations' public ones
/// and the workspace's private ones — each with whose it is, and the
/// private ones marked. Nobody else is shown the private ones, and what
/// the member was shown is not left on the disk.
#[test]
fn a_member_is_shown_the_workspaces_private_modules_and_nobody_else_is() {
    let (_held, web) = site();
    let home = tmp("ws-list");
    set_registry_cache_dir(home.clone());
    let org1 = Org::new("org1", "Org One");
    let nameless = Org::new("org2", "");
    web.catalogue(&[("sysinfo", "", "1.0.0")]);
    web.members_only("/site/api/v1/workspaces/", "member-token");
    web.listed_in(
        DEV,
        &[
            entry(TEAM, "sysinfo", "1.0.0", "public"),
            entry(&org1.owner(), "sysinfo", "0.9.0", "public"),
            entry(&org1.owner(), "secret-probe", "0.3.0", "private"),
            entry(&nameless.owner(), "tool", "2.0.0", "private"),
            entry(
                r#"{"kind":"guild","slug":"g","name":"G"}"#,
                "odd",
                "1.0.0",
                "public",
            ),
        ],
    );

    let member = Bearer("member-token");
    let asking = Member {
        workspace: DEV,
        who: &member,
    };
    let shown = list_modules_in(&asking).expect("listed");
    let names: Vec<&str> = shown.iter().map(|m| m.name.as_str()).collect();
    // By what each is installed by: an organization's by its full name.
    // An owner of a kind this Limen does not know is left out.
    assert_eq!(
        names,
        ["org1/secret-probe", "org1/sysinfo", "org2/tool", "sysinfo"]
    );
    let by = |name: &str| shown.iter().find(|m| m.name == name).unwrap();
    assert!(by("sysinfo").owner.is_none() && !by("sysinfo").private);
    let theirs = by("org1/sysinfo");
    assert_eq!(theirs.owner.as_ref().unwrap().name, "Org One");
    assert_eq!(theirs.owner.as_ref().unwrap().slug, "org1");
    assert!(!theirs.private, "a public version of an organization's");
    assert_eq!(theirs.version.as_deref(), Some("0.9.0"));
    assert!(by("org1/secret-probe").private);
    // One with no name is called by its short name.
    assert_eq!(by("org2/tool").owner.as_ref().unwrap().name, "org2");

    // It was asked with the sign-in, under the workspace and nowhere else.
    let with_token: Vec<String> = web
        .requests("")
        .into_iter()
        .filter(|head| head.contains("Authorization:"))
        .map(|head| head.lines().next().unwrap_or_default().to_string())
        .collect();
    assert!(!with_token.is_empty());
    assert!(
        with_token
            .iter()
            .all(|line| line.starts_with(&format!("GET /site/api/v1/workspaces/{DEV}/modules "))),
        "{with_token:?}"
    );

    // Nobody signed in, and somebody who is not a member: neither is
    // shown it, and each is told which they are.
    struct Nobody;
    impl SignedIn for Nobody {
        fn token(&self) -> Result<String, MemberError> {
            Err(MemberError::NotSignedIn("nobody is signed in".into()))
        }
        fn renewed(&self) -> Result<String, MemberError> {
            self.token()
        }
    }
    let no = list_modules_in(&Member {
        workspace: DEV,
        who: &Nobody,
    })
    .unwrap_err();
    assert!(matches!(no, MemberError::NotSignedIn(_)), "{no:?}");
    let stranger = Bearer("another-token");
    let no = list_modules_in(&Member {
        workspace: DEV,
        who: &stranger,
    })
    .unwrap_err();
    assert_eq!(no, MemberError::AccessEnded);
    // What anybody is shown has none of it: the team's only.
    let public: Vec<String> = list_modules(Wait::Yes)
        .unwrap()
        .into_iter()
        .map(|m| m.name)
        .collect();
    assert_eq!(public, ["sysinfo"]);
    assert!(remembered_modules().iter().all(|m| m.owner.is_none()));

    // Nothing of the member's list is kept: not a private module's name.
    let kept = std::fs::read_to_string(home.join("registry-cache.json")).unwrap_or_default();
    assert!(kept.contains("sysinfo"), "the public list is kept: {kept}");
    assert!(
        !kept.contains("secret-probe") && !kept.contains("workspaces/"),
        "{kept}"
    );

    // The website away is that, and not "no access".
    web.put(
        &format!("/site/api/v1/workspaces/{DEV}/modules"),
        503,
        r#"{"error":"workspace_unavailable","error_description":"x"}"#,
    );
    let no = list_modules_in(&asking).unwrap_err();
    assert!(
        matches!(no, MemberError::Web(WebError::Unavailable(_))),
        "{no:?}"
    );
}
