//! The window and an organization's module: asked about before the first
//! one and for each new key, "no" unless the user picks the other, and
//! never installed when it is not signed by the organization itself.
//!
//! One test drives the worker, in a file of its own: it points
//! `LIMEN_HOME` somewhere else for the whole process.

use std::time::Duration;

use eframe::egui;
use limen_gui::app::{Asking, agreement, asking, grouped, organization_dialog};
use limen_gui::i18n;
use limen_gui::worker::{Command, Event, Worker};
use limen_registry::{AskedKey, Lockfile, OrganizationQuestion, Organizations};
use limen_sign::testing::Signer;

/// The registry's stand-in for the website.
#[path = "../../limen-registry/tests/support/mod.rs"]
mod support;
use support::{Org, copy, module, signed_as, signed_as_the_team, site, team, tmp};

/// The next event that `want` accepts; everything before it is let go.
fn wait<T>(worker: &Worker, mut want: impl FnMut(Event) -> Option<T>) -> T {
    loop {
        let evt = worker
            .rx
            .recv_timeout(Duration::from_secs(60))
            .expect("the worker answers");
        if let Event::Fatal(e) = &evt {
            panic!("the engine stopped: {e}");
        }
        if let Some(found) = want(evt) {
            return found;
        }
    }
}

/// How an install ended: the question, the refusal, and what was said.
#[derive(Default)]
struct Ended {
    question: Option<(String, OrganizationQuestion)>,
    refused: Option<limen_registry::NotTheOwners>,
    status: String,
}

fn install(worker: &Worker, cmd: Command) -> Ended {
    worker.send(cmd);
    let mut ended = Ended::default();
    ended.status = wait(worker, |e| match e {
        Event::OrganizationQuestion { asked, question } => {
            ended.question = Some((asked, question));
            None
        }
        Event::NotTheOwners(refused) => {
            ended.refused = Some(refused);
            None
        }
        Event::Status(status) if status.contains("install") => Some(status),
        _ => None,
    });
    ended
}

fn tree(name: &str, version: &str, whose: &str) -> std::path::PathBuf {
    let dir = tmp(&format!("gui-tree-{whose}-{name}-{version}"));
    copy(&module(name, version), &dir);
    std::fs::write(
        dir.join("main.py"),
        format!("# {whose}'s {name} {version}\n"),
    )
    .unwrap();
    dir
}

#[test]
fn the_window_asks_before_an_organizations_module_and_no_is_the_answer() {
    let home = std::env::temp_dir().join(format!("limen-gui-orgs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join("modules")).unwrap();
    // The only test in this binary that reads it.
    unsafe { std::env::set_var("LIMEN_HOME", &home) };
    limen_registry::set_registry_cache_dir(home.clone());

    let (_held, web) = site();
    let (org1, org2) = (Org::new("org1", "Org One"), Org::new("org2", "Org Two"));
    let (key, key2, new) = (
        Signer::new("org1"),
        Signer::new("org2"),
        Signer::new("org1 new"),
    );
    web.keys_of(&org1, &[(&key, "active")]);
    web.keys_of(&org2, &[(&key2, "active")]);
    let theirs = tree("probe", "1.0.0", "org1");
    web.publish_of(
        &org1,
        "probe",
        "1.0.0",
        &theirs,
        Some(&signed_as(&key, "org1", &theirs)),
    );

    let worker = Worker::spawn_bare(vec![home.join("modules")]);
    wait(&worker, |e| matches!(e, Event::Ready(_)).then_some(()));
    let add = || Command::AddModule {
        name: "org1/probe".into(),
    };
    let nothing_installed = || {
        assert!(!home.join("modules/org1").exists());
        let lock = Lockfile::load(&home.join("limen.lock")).unwrap_or_default();
        assert!(lock.modules.is_empty(), "{:?}", lock.modules);
    };

    // Asked for: the window is given a question, and nothing is installed.
    let ended = install(&worker, add());
    let (asked, question) = ended.question.expect("a question");
    assert_eq!(asked, "org1/probe");
    assert!(question.first);
    assert_eq!(question.name, "Org One");
    assert_eq!(question.keys.len(), 1);
    assert_eq!(question.keys[0].fingerprint, key.fingerprint);
    assert!(
        ended.status.starts_with("not installed"),
        "{}",
        ended.status
    );
    nothing_installed();
    // The user says no — the window sends nothing — and it is as if never
    // asked: nothing on record, and the same question the next time.
    assert!(!home.join("organizations.json").exists());
    let again = install(&worker, add()).question.expect("asked again").1;
    assert_eq!(again, question);

    // Not signed by org1: told as that, with nothing to agree to — signed
    // by another organization, by the key that stands for the team's here,
    // by its own key over the team's form of the statement, by nobody.
    // The user's yes changes none of it.
    let yes = || Command::AddAgreed {
        name: "org1/probe".into(),
        agreed: limen_registry::Agreement {
            workspace_id: org1.id.clone(),
            fingerprints: [&key, &key2, &new, team()]
                .iter()
                .map(|k| k.fingerprint.to_string())
                .collect(),
        },
    };
    for (signature, why) in [
        (Some(signed_as(&key2, "org1", &theirs)), "not on the list"),
        (Some(signed_as(team(), "org1", &theirs)), "not on the list"),
        (Some(signed_as_the_team(team(), &theirs)), "not on the list"),
        (Some(signed_as_the_team(&key, &theirs)), "does not match"),
        (None, "no signature"),
    ] {
        web.publish_of(&org1, "probe", "1.0.0", &theirs, signature.as_deref());
        for cmd in [add(), yes()] {
            let ended = install(&worker, cmd);
            assert!(ended.question.is_none(), "nothing to agree to");
            let refused = ended.refused.expect("refused as not org1's");
            assert_eq!(refused.module, "org1/probe");
            assert!(refused.why.contains(why), "{}", refused.why);
            nothing_installed();
        }
    }
    assert!(!home.join("organizations.json").exists());

    // Signed by org1, and the user agrees to what the window showed:
    // installed, as org1's, and on record.
    web.publish_of(
        &org1,
        "probe",
        "1.0.0",
        &theirs,
        Some(&signed_as(&key, "org1", &theirs)),
    );
    let ended = install(
        &worker,
        Command::AddAgreed {
            name: asked.clone(),
            agreed: agreement(&question),
        },
    );
    assert!(ended.question.is_none() && ended.refused.is_none());
    assert!(ended.status.starts_with("installed 1"), "{}", ended.status);
    assert_eq!(
        std::fs::read_to_string(home.join("modules/org1/probe/1.0.0/main.py")).unwrap(),
        "# org1's probe 1.0.0\n"
    );
    assert!(
        Organizations::load(&home)
            .unwrap()
            .confirmed(&org1.id, key.fingerprint)
    );

    // A new key on its list, and a version signed with it: asked about
    // that key, and the version that is installed stays.
    web.keys_of(&org1, &[(&key, "active"), (&new, "active")]);
    let second = tree("probe", "2.0.0", "org1");
    web.publish_of(
        &org1,
        "probe",
        "2.0.0",
        &second,
        Some(&signed_as(&new, "org1", &second)),
    );
    let (_, about_new) = install(&worker, add())
        .question
        .expect("asked about the new key");
    assert!(!about_new.first);
    let shown: Vec<&str> = about_new
        .keys
        .iter()
        .map(|k| k.fingerprint.as_str())
        .collect();
    assert_eq!(shown, [new.fingerprint]);
    assert!(!home.join("modules/org1/probe/2.0.0").exists());
    assert!(
        !Organizations::load(&home)
            .unwrap()
            .confirmed(&org1.id, new.fingerprint)
    );
    let ended = install(
        &worker,
        Command::AddAgreed {
            name: "org1/probe".into(),
            agreed: agreement(&about_new),
        },
    );
    assert!(ended.status.starts_with("installed 1"), "{}", ended.status);
    assert!(home.join("modules/org1/probe/2.0.0").exists());

    // Nobody is signed in in any of this. Agreed to once, a newer
    // version by a key agreed to is offered by the check and comes with
    // no question.
    let third = tree("probe", "2.1.0", "org1");
    web.publish_of(
        &org1,
        "probe",
        "2.1.0",
        &third,
        Some(&signed_as(&new, "org1", &third)),
    );
    web.put(
        "/site/api/v1/modules",
        200,
        format!(
            r#"{{"modules":[{{"name":"probe","owner":{},"version":"2.1.0","visibility":"public","language":"python"}}]}}"#,
            org1.owner()
        ),
    );
    worker.send(Command::CheckModules);
    let offered = wait(&worker, |e| match e {
        Event::ModuleUpdates(map) if !map.is_empty() => Some(map),
        _ => None,
    });
    assert_eq!(
        offered.get("org1/probe").map(String::as_str),
        Some("2.1.0"),
        "{offered:?}"
    );
    worker.send(Command::UpdateModule {
        name: "org1/probe".into(),
    });
    let status = wait(&worker, |e| match e {
        Event::OrganizationQuestion { .. } => panic!("asked again about org1"),
        Event::Status(status) if status.contains("updat") => Some(status),
        _ => None,
    });
    assert_eq!(status, "updated 1 module(s)");
    assert!(home.join("modules/org1/probe/2.1.0").exists());
    assert!(
        web.requests("")
            .iter()
            .all(|head| !head.contains("Authorization")),
        "no sign-in was sent"
    );

    // Somebody edits a file of it: installed, not loaded, and the window
    // is told that it is one to fetch again, with why.
    let edited = home.join("modules/org1/probe/2.1.0/main.py");
    let as_installed = std::fs::read(&edited).unwrap();
    std::fs::write(&edited, "# not what org1 signed\n").unwrap();
    worker.send(Command::Reload);
    let snap = wait(&worker, |e| match e {
        Event::Modules(snap) if !snap.altered.is_empty() => Some(snap),
        _ => None,
    });
    assert!(snap.altered.contains("org1/probe"), "{:?}", snap.altered);
    assert!(
        snap.specs.iter().any(|m| m.name == "org1/probe"),
        "it still has its card"
    );
    let why = snap.failed.get("org1/probe").cloned().unwrap_or_default();
    assert!(
        why.contains("installed, not loaded")
            && why.contains("its files are not the ones that were installed"),
        "{why}"
    );
    // The card's button: the same version again, with no question.
    worker.send(Command::UpdateModule {
        name: "org1/probe".into(),
    });
    let status = wait(&worker, |e| match e {
        Event::OrganizationQuestion { .. } => panic!("asked again about org1"),
        Event::Status(status) if status.contains("probe") => Some(status),
        _ => None,
    });
    assert!(
        status.starts_with("org1/probe: 2.1.0 was fetched again and put in place"),
        "{status}"
    );
    let snap = wait(&worker, |e| match e {
        Event::Modules(snap) if snap.altered.is_empty() => Some(snap),
        _ => None,
    });
    assert!(!snap.failed.contains_key("org1/probe"), "{:?}", snap.failed);
    assert_eq!(std::fs::read(&edited).unwrap(), as_installed);

    // Nothing but the website was asked.
    let elsewhere: Vec<String> = web
        .asked("")
        .into_iter()
        .filter(|path| !path.starts_with("/site/api/v1"))
        .collect();
    assert_eq!(elsewhere, Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&home);
}

/// The chosen language is one global: the tests that set it take turns.
static ONE_LANGUAGE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn a_question(first: bool) -> OrganizationQuestion {
    OrganizationQuestion {
        workspace_id: "id-1".into(),
        slug: "org1".into(),
        name: "Org One".into(),
        first,
        keys: vec![
            AskedKey {
                fingerprint: "0123456789ABCDEF0123456789ABCDEF01234567".into(),
                user_id: "Org One release".into(),
                state: "active".into(),
                added_at: "2026-12-01T10:00:00Z".into(),
            },
            AskedKey {
                fingerprint: "FEDCBA9876543210FEDCBA9876543210FEDCBA98".into(),
                user_id: String::new(),
                state: "retired".into(),
                added_at: String::new(),
            },
        ],
        signed_by: "0123456789ABCDEF0123456789ABCDEF01234567".into(),
        module: "org1/probe".into(),
        version: "1.2.0".into(),
    }
}

/// What the window says: whose the module is and that it is not the
/// team's, every key with its fingerprint, and the question — in both
/// languages, with nothing left as a key of the catalog.
#[test]
fn the_question_names_the_organization_and_shows_every_fingerprint() {
    let _held = ONE_LANGUAGE.lock().unwrap_or_else(|e| e.into_inner());
    for lang in [i18n::Lang::En, i18n::Lang::Uk] {
        i18n::set_locale(lang);
        for first in [true, false] {
            let said = asking(&a_question(first));
            let all = format!(
                "{} {} {} {} {} {} {}",
                said.title, said.lead, said.keys_title, said.compare, said.ask, said.yes, said.no
            );
            assert!(!all.contains("organization."), "untranslated: {all}");
            assert!(!all.contains('{'), "unfilled: {all}");
            assert!(
                said.lead.contains("Org One") && said.lead.contains("org1/probe"),
                "{}",
                said.lead
            );
            assert!(
                said.ask.contains("Org One") && said.ask.ends_with('?'),
                "{}",
                said.ask
            );
            assert_eq!(said.keys.len(), 2);
            assert_eq!(
                said.keys[0].fingerprint,
                "0123 4567 89AB CDEF 0123 4567 89AB CDEF 0123 4567"
            );
            assert_eq!(
                said.keys[1].fingerprint,
                "FEDC BA98 7654 3210 FEDC BA98 7654 3210 FEDC BA98"
            );
            assert!(
                said.keys[0].about.contains("Org One release"),
                "{}",
                said.keys[0].about
            );
            assert!(
                said.keys[0].about.contains("2026-12-01"),
                "{}",
                said.keys[0].about
            );
            assert_ne!(said.yes, said.no);
        }
    }
    i18n::set_locale(i18n::Lang::En);
    let first = asking(&a_question(true));
    assert_eq!(
        first.lead,
        "org1/probe is published by Org One, not by the Barracuda team."
    );
    assert_eq!(
        first.ask,
        "Do you agree to receive Org One's modules and their updates?"
    );
    assert_eq!(
        first.keys[0].about,
        "Org One release · added 2026-12-01 · this module is signed with it"
    );
    assert_eq!(first.keys[1].about, "retired");
    let new = asking(&a_question(false));
    assert!(
        new.lead
            .contains("a key of Org One that you have not confirmed"),
        "{}",
        new.lead
    );
    assert_eq!(grouped("abcd1234ef"), "abcd 1234 ef");

    // A yes is to the keys that were shown, each by its fingerprint.
    let yes = agreement(&a_question(true));
    assert_eq!(yes.workspace_id, "id-1");
    assert_eq!(
        yes.fingerprints,
        [
            "0123456789ABCDEF0123456789ABCDEF01234567",
            "FEDCBA9876543210FEDCBA9876543210FEDCBA98"
        ]
    );
}

/// The window itself: it draws through its entrance, and every way out
/// that is not the "agree" button is a no — Enter and Esc among them.
#[test]
fn enter_and_esc_both_answer_no() {
    let _held = ONE_LANGUAGE.lock().unwrap_or_else(|e| e.into_inner());
    i18n::set_locale(i18n::Lang::En);
    let said: Asking = asking(&a_question(true));
    let input = |key: Option<egui::Key>| {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        if let Some(key) = key {
            input.events.push(egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
        input
    };
    for key in [egui::Key::Enter, egui::Key::Escape] {
        let ctx = egui::Context::default();
        limen_gui::ui::install_fonts(&ctx);
        let mut answer = None;
        for _ in 0..3 {
            let _ = ctx.run(input(None), |ctx| {
                let _ = organization_dialog(ctx, false, None, None);
            });
        }
        // Open, and unanswered for as long as nothing is pressed.
        for _ in 0..20 {
            let _ = ctx.run(input(None), |ctx| {
                answer = organization_dialog(ctx, true, Some(&said), None);
            });
            assert_eq!(answer, None);
        }
        let _ = ctx.run(input(Some(key)), |ctx| {
            answer = organization_dialog(ctx, true, Some(&said), None);
        });
        assert_eq!(answer, Some(false), "{key:?}");
    }
}

/// The Settings page's part: it draws, with nobody agreed to and with
/// somebody, in both languages; nothing is taken back by being shown; and
/// every word of it is in the catalog.
#[test]
fn the_settings_show_who_was_agreed_to() {
    let _held = ONE_LANGUAGE.lock().unwrap_or_else(|e| e.into_inner());
    use limen_gui::app::organizations_section;
    use limen_registry::{AgreedOrganization, ConfirmedKey, Organization, OrganizationsShown};
    let mut org = Organization {
        slug: "org1".into(),
        name: "Org One".into(),
        agreed: "2026-12-27".into(),
        ..Default::default()
    };
    org.keys.insert(
        "0123456789ABCDEF0123456789ABCDEF01234567".into(),
        ConfirmedKey {
            user_id: "Org One release".into(),
            confirmed: "2026-12-27".into(),
        },
    );
    let somebody = OrganizationsShown {
        agreed: vec![AgreedOrganization {
            id: "id-1".into(),
            organization: org,
            modules: vec!["org1/probe".into()],
        }],
        taken_back: vec!["org2/probe".into()],
    };
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 800.0),
        )),
        ..Default::default()
    };
    for lang in [i18n::Lang::En, i18n::Lang::Uk] {
        i18n::set_locale(lang);
        for key in [
            "organizations",
            "organizations_hint",
            "organizations_none",
            "organizations_agreed",
            "organizations_confirmed",
            "organizations_modules",
            "organizations_take_back",
            "organizations_ask",
            "organizations_ask_text",
            "organizations_left",
        ] {
            let key = format!("settings.{key}");
            assert_ne!(i18n::t(&key), key, "{lang:?}");
        }
        for shown in [&OrganizationsShown::default(), &somebody] {
            let ctx = egui::Context::default();
            limen_gui::ui::install_fonts(&ctx);
            for _ in 0..3 {
                let mut pressed = Some(String::new());
                let _ = ctx.run(input.clone(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        pressed = organizations_section(ui, shown);
                    });
                });
                assert_eq!(pressed, None);
            }
        }
    }
    i18n::set_locale(i18n::Lang::En);
}
