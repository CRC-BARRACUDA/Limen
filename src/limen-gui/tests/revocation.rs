//! The question about a revoked version: what it says, and when it is
//! asked.

use limen_gui::app::{
    RevocationNeeds, places_named, revocation_asking, revocation_needs, revocation_reopens,
};
use limen_gui::i18n;
use limen_registry::{Choice, KEY_COMPROMISED, REVOKED, Revoked, RevokedShown, RollBackTo};

fn shown(module: &str, version: &str, reason: &str, note: &str) -> RevokedShown {
    RevokedShown {
        revoked: Revoked {
            module: module.into(),
            version: version.into(),
            by: match reason {
                REVOKED => "platform".into(),
                _ => "publisher".into(),
            },
            reason: reason.into(),
            note: note.into(),
            at: "2026-12-28T10:00:00Z".into(),
            from: vec!["public".into()],
            choice: None,
            undone: false,
        },
        runs_in: vec![None],
        here: true,
        roll_back: None,
        needed_by: Vec::new(),
    }
}

/// The language is one for the process: the tests that set it take turns.
static LANGUAGE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn names(id: &str) -> String {
    match id {
        "id-dev" => "Development".to_string(),
        "id-b1" => "Branch 1".to_string(),
        other => other.to_string(),
    }
}

/// The question says who took the version back and why, that it is off
/// already and nothing was removed, every workspace that runs it, and the
/// modules that need it. Rolling back is a choice only when there is
/// something to roll back to.
#[test]
fn the_question_says_what_was_revoked_and_where_it_runs() {
    let _turn = LANGUAGE.lock().unwrap_or_else(|e| e.into_inner());
    i18n::set_locale(i18n::Lang::En);
    // The team's module, revoked by the platform, the same everywhere.
    let teams = shown(
        "sysinfo",
        "0.3.0",
        REVOKED,
        "it sends what it reads elsewhere",
    );
    let asking = revocation_asking(&teams, &names);
    assert_eq!(asking.title, "sysinfo 0.3.0 was revoked");
    assert_eq!(asking.lead, "The Barracuda team has revoked sysinfo 0.3.0.");
    assert_eq!(
        asking.reason.as_deref(),
        Some("Reason: it sends what it reads elsewhere")
    );
    assert_eq!(
        asking.stopped,
        "Limen has turned it off. Nothing was removed."
    );
    assert_eq!(
        asking.runs_in,
        "It runs in: every workspace, and with none."
    );
    assert_eq!(asking.needed_by, None);
    // Nothing to roll back to: not a choice, and no warning about it.
    assert_eq!(
        (asking.roll_back.clone(), asking.caveat.clone()),
        (None, None)
    );
    assert_eq!(
        (
            asking.wait.as_str(),
            asking.remove.as_str(),
            asking.keep.as_str()
        ),
        (
            "Leave it off until a newer version",
            "Remove it",
            "Keep using it"
        )
    );

    // An organization's, withdrawn for a compromised key: its own first
    // line, no reason of the platform's, and each workspace by name.
    let mut theirs = shown("org1/probe", "0.3.0", KEY_COMPROMISED, "");
    theirs.runs_in = vec![
        Some("id-dev".into()),
        Some("id-b1".into()),
        Some("id-x".into()),
    ];
    theirs.needed_by = vec!["org1/panel".into(), "report".into()];
    theirs.roll_back = Some(RollBackTo {
        version: "0.2.34".into(),
        on_disk: true,
    });
    let asking = revocation_asking(&theirs, &names);
    assert!(
        asking
            .lead
            .starts_with("The publisher's key was compromised. org1/probe 0.3.0"),
        "{}",
        asking.lead
    );
    assert_eq!(asking.reason, None);
    assert_eq!(asking.runs_in, "It runs in: Development, Branch 1, id-x.");
    assert_eq!(
        asking.needed_by.as_deref(),
        Some("These modules need it and will not work while it is off: org1/panel, report.")
    );
    assert_eq!(asking.roll_back.as_deref(), Some("Roll back to 0.2.34"));
    assert_eq!(
        asking.caveat.as_deref(),
        Some("An older version may not read what the newer one saved.")
    );
    // With no workspace, beside workspaces that have a version of their
    // own: said as what it is.
    assert_eq!(
        places_named(&[None, Some("id-dev".into())], &names),
        "no workspace, and every workspace with no version of its own, Development"
    );

    // The other language has all of it.
    i18n::set_locale(i18n::Lang::Uk);
    let uk = revocation_asking(&theirs, &names);
    for said in [
        &uk.title,
        &uk.lead,
        &uk.stopped,
        &uk.runs_in,
        &uk.keep,
        &uk.remove,
        &uk.wait,
    ] {
        assert!(
            !said.contains("revocation.") && !said.contains('{'),
            "{said}"
        );
    }
    assert_ne!(uk.title, asking.title);
    assert!(uk.roll_back.unwrap().contains("0.2.34"));
    for key in [
        "revocation.offer_title",
        "revocation.offer_text",
        "module.revoked",
        "module.revoked_show",
        "module.revoked_help",
    ] {
        assert_ne!(i18n::t(key), key);
    }
    i18n::set_locale(i18n::Lang::En);
}

/// It is asked about until it is answered, and once: an answer is not a
/// question again. Where rolling back was the answer and is still to be
/// done, it is offered — only there, and only with something to go back to.
#[test]
fn a_revoked_version_is_asked_about_once() {
    let mut one = shown("org1/probe", "0.3.0", REVOKED, "");
    assert_eq!(revocation_needs(&one), Some(RevocationNeeds::Answer));
    // Asked about wherever Limen works: it is one question for the
    // version, not one for each workspace.
    one.here = false;
    assert_eq!(revocation_needs(&one), Some(RevocationNeeds::Answer));
    for choice in [Choice::Keep, Choice::Wait] {
        one.here = true;
        one.revoked.choice = Some(choice);
        assert_eq!(revocation_needs(&one), None);
    }
    // No longer revoked, and turned off by the user: offered again where
    // it is off — not asked about as if it were revoked.
    let mut undone = shown("org1/probe", "0.3.0", REVOKED, "");
    undone.revoked.choice = Some(Choice::Wait);
    undone.revoked.undone = true;
    assert_eq!(revocation_needs(&undone), Some(RevocationNeeds::TurnOn));
    undone.here = false;
    assert_eq!(revocation_needs(&undone), None);
    for key in [
        "revocation.undone_title",
        "revocation.undone_text",
        "revocation.undone_yes",
    ] {
        assert_ne!(i18n::t(key), key);
    }
    // Kept beside the version that runs, and run nowhere: not asked about.
    let mut beside = shown("org1/probe", "0.2.0", REVOKED, "");
    beside.runs_in = Vec::new();
    beside.here = false;
    assert_eq!(revocation_needs(&beside), None);
    // Rolled back elsewhere, and here still to be: offered here, when
    // there is something to roll back to.
    one.revoked.choice = Some(Choice::RollBack);
    assert_eq!(revocation_needs(&one), None, "nothing to go back to");
    one.roll_back = Some(RollBackTo {
        version: "0.2.34".into(),
        on_disk: false,
    });
    assert_eq!(revocation_needs(&one), Some(RevocationNeeds::RollBackHere));
    one.here = false;
    assert_eq!(
        revocation_needs(&one),
        None,
        "not this workspace's to finish"
    );
}

/// A later answer replaces an earlier one: after "keep" or "leave it off"
/// the question can be asked again where the version runs, with all four
/// choices, and it says what the answer was. Not so of one that was not
/// answered (it is asked about anyway), rolled back, or no longer revoked.
#[test]
fn the_question_is_asked_again_after_keep_or_wait_and_says_the_answer_there_was() {
    let _turn = LANGUAGE.lock().unwrap_or_else(|e| e.into_inner());
    i18n::set_locale(i18n::Lang::En);
    let mut one = shown("org1/probe", "0.3.0", REVOKED, "");
    one.roll_back = Some(RollBackTo {
        version: "0.2.0".into(),
        on_disk: true,
    });
    assert!(!revocation_reopens(&one), "not answered yet");
    let asking = revocation_asking(&one, &names);
    assert_eq!(asking.was, None);
    assert_eq!(asking.stopped, i18n::t("revocation.stopped"));

    one.revoked.choice = Some(Choice::Keep);
    assert!(revocation_reopens(&one));
    let asking = revocation_asking(&one, &names);
    assert_eq!(
        asking.was.as_deref(),
        Some("Your answer so far: keep using it. Another one replaces it.")
    );
    // It runs: the question does not say that Limen turned it off.
    assert_eq!(
        asking.stopped,
        "It runs, because you chose to keep it. Nothing was removed."
    );
    // All four are there.
    assert!(asking.roll_back.is_some());
    assert!(!asking.keep.is_empty() && !asking.remove.is_empty() && !asking.wait.is_empty());

    one.revoked.choice = Some(Choice::Wait);
    assert!(revocation_reopens(&one));
    let asking = revocation_asking(&one, &names);
    assert_eq!(
        asking.was.as_deref(),
        Some("Your answer so far: leave it off until a newer version. Another one replaces it.")
    );
    assert_eq!(asking.stopped, i18n::t("revocation.stopped"));

    // Not where it does not run, not one that runs nowhere, not after a
    // roll back, and not one that is no longer revoked.
    let mut elsewhere = one.clone();
    elsewhere.here = false;
    assert!(!revocation_reopens(&elsewhere));
    let mut beside = one.clone();
    beside.runs_in = Vec::new();
    assert!(!revocation_reopens(&beside));
    let mut rolled = one.clone();
    rolled.revoked.choice = Some(Choice::RollBack);
    assert!(!revocation_reopens(&rolled));
    assert_eq!(revocation_asking(&rolled, &names).was, None);
    let mut undone = one.clone();
    undone.revoked.undone = true;
    assert!(!revocation_reopens(&undone));

    // In Ukrainian too, with nothing left untranslated.
    i18n::set_locale(i18n::Lang::Uk);
    one.revoked.choice = Some(Choice::Keep);
    let uk = revocation_asking(&one, &names);
    for said in [uk.was.as_deref().unwrap(), uk.stopped.as_str()] {
        assert!(
            !said.contains("revocation.") && !said.contains('{') && !said.contains("answer"),
            "{said}"
        );
    }
    for key in [
        "revocation.change",
        "revocation.kept",
        "revocation.was",
        "revocation.was_keep",
        "revocation.was_wait",
    ] {
        assert_ne!(i18n::t(key), key);
    }
    i18n::set_locale(i18n::Lang::En);
}
