//! Tabs, and the screen each keeps while another is shown.

use std::collections::HashMap;

use limen_gui::ui;
use limen_gui::app::*;

fn page(marker: &str) -> ModulePage {
    let view: ui::View =
        serde_json::from_str(&format!(r#"{{"title":"{marker}","widgets":[]}}"#)).unwrap();
    let popup: ui::View = serde_json::from_str(
        r#"{"title":"Scan settings","modal":"loki.settings","widgets":[]}"#,
    )
    .unwrap();
    ModulePage {
        view: Some(view),
        modal_stack: vec![popup],
        inputs: [("target".to_string(), format!("/srv/{marker}"))]
            .into_iter()
            .collect(),
        busy: true,
        ..Default::default()
    }
}

fn title(p: &ModulePage) -> String {
    p.view.as_ref().map(|v| v.title.clone()).unwrap_or_default()
}

/// The point of the whole thing: what a tab was showing — including an open
/// pop-up and a half-filled form — is still there when you come back.
#[test]
fn a_tab_keeps_its_screen_while_another_is_shown() {
    let mut stored = HashMap::new();

    // On "loki", with a settings pop-up open. Switch to "banlist".
    let onscreen = swap_page(page("loki"), &mut stored, Some("loki"), Some("banlist"));
    assert!(onscreen.view.is_none(), "banlist has never been shown");
    assert!(onscreen.modal_stack.is_empty());

    // Come back. Everything is as it was left.
    let back = swap_page(onscreen, &mut stored, Some("banlist"), Some("loki"));
    assert_eq!(title(&back), "loki");
    assert_eq!(back.modal_stack.len(), 1, "the pop-up survived the trip");
    assert_eq!(back.modal_stack[0].modal.as_deref(), Some("loki.settings"));
    assert_eq!(back.inputs.get("target").unwrap(), "/srv/loki");
    assert!(back.busy, "and so did what it was waiting on");
}

/// A non-module tab starts empty. Without this the last module's view — and
/// its pop-up — would show behind an About page.
#[test]
fn a_tab_that_is_not_a_module_shows_nothing() {
    let mut stored = HashMap::new();
    let onscreen = swap_page(page("loki"), &mut stored, Some("loki"), None);
    assert!(onscreen.view.is_none());
    assert!(onscreen.modal_stack.is_empty());
    assert!(!onscreen.busy);
    // ...and loki's screen was not lost, only set aside.
    assert_eq!(title(stored.get("loki").unwrap()), "loki");
}

/// Leaving a page that belongs to no tab drops it rather than filing it
/// under someone else's name.
#[test]
fn a_page_with_no_tab_is_not_kept() {
    let mut stored = HashMap::new();
    let _ = swap_page(page("about"), &mut stored, None, Some("loki"));
    assert!(stored.is_empty(), "nothing was filed: {:?}", stored.keys());
}

/// Two tabs do not share a form. Their inputs are the most obvious thing to
/// leak, since the fields they name are usually identical.
#[test]
fn two_module_tabs_do_not_share_their_inputs() {
    let mut stored = HashMap::new();
    let mut onscreen = swap_page(page("loki"), &mut stored, Some("loki"), Some("banlist"));
    onscreen
        .inputs
        .insert("target".to_string(), "/srv/banlist".to_string());

    let loki = swap_page(onscreen, &mut stored, Some("banlist"), Some("loki"));
    assert_eq!(loki.inputs.get("target").unwrap(), "/srv/loki");
    let banlist = swap_page(loki, &mut stored, Some("loki"), Some("banlist"));
    assert_eq!(banlist.inputs.get("target").unwrap(), "/srv/banlist");
}

/// Closing a tab forgets it: reopening the module starts fresh rather than
/// resurrecting a pop-up from a tab the user closed.
#[test]
fn a_closed_tab_leaves_nothing_behind() {
    let mut stored = HashMap::new();
    let onscreen = swap_page(page("loki"), &mut stored, Some("loki"), None);
    assert!(stored.contains_key("loki"));

    stored.remove("loki"); // what close_tab does
    let reopened = swap_page(onscreen, &mut stored, None, Some("loki"));
    assert!(reopened.view.is_none());
    assert!(reopened.modal_stack.is_empty());
}

/// A reload restarts every module, so a stored screen describes a connection
/// that no longer exists — and a stored pop-up would sit over a module that
/// has forgotten it was ever open.
#[test]
fn a_reload_clears_what_every_tab_was_showing() {
    let mut stored = HashMap::new();
    let onscreen = swap_page(page("loki"), &mut stored, Some("loki"), Some("banlist"));
    let _ = swap_page(page("banlist"), &mut stored, Some("banlist"), None);
    assert_eq!(stored.len(), 2);

    stored.clear(); // what the reload does
    let after = swap_page(onscreen, &mut stored, None, Some("loki"));
    assert!(after.view.is_none(), "nothing survives a reload");
}

/// A view opened in a tab is interactive like any other, and the module answers
/// a click with the next screen. That screen belongs in the tab the click was
/// made in — sent to the module's own tab instead, it arrives behind the user
/// while the tab they are looking at goes on showing what they clicked out of.
#[test]
fn a_click_inside_a_tab_is_answered_in_that_tab() {
    let detail = Tab::Detail { id: 7 };
    assert_eq!(answer_goes_to(Some(&detail), false), Answer::SameTab(7));

    // Asking for a tab still opens a new one, wherever it was asked from.
    assert_eq!(answer_goes_to(Some(&detail), true), Answer::NewTab);
    assert_eq!(
        answer_goes_to(Some(&Tab::Module("loki".into())), true),
        Answer::NewTab
    );

    // And a click on the module's own screen is answered there.
    assert_eq!(
        answer_goes_to(Some(&Tab::Module("loki".into())), false),
        Answer::Screen
    );
    assert_eq!(answer_goes_to(None, false), Answer::Screen);
}

/// A long job's chain polls in the tab that started it, and what it ends with is
/// a result rather than another step — so a module can ask for that last answer
/// to open in its own tab, leaving the screen that ran the job ready for the
/// next one.
#[test]
fn an_auto_action_can_hand_its_result_to_a_new_tab() {
    let poll: ui::View = serde_json::from_str(
        r#"{"title":"Scanning","widgets":[],
            "auto":{"capability":"scan.ioc","method":"s_poll","args":{}}}"#,
    )
    .unwrap();
    let auto = poll.auto.expect("the chain continues");
    assert!(
        !auto.clone().into_invoke().open_in_tab,
        "a step of the chain stays where the chain is"
    );

    let done: ui::View = serde_json::from_str(
        r#"{"title":"Loki","widgets":[],
            "auto":{"capability":"scan.ioc","method":"report_tab","args":{},
                    "open_in_tab":true}}"#,
    )
    .unwrap();
    let auto = done.auto.expect("one last step");
    let invoke = auto.into_invoke();
    assert!(invoke.open_in_tab, "the report opens beside the scan");
    assert_eq!(invoke.action.method, "report_tab");
}

/// Coming back to a tab restarts the loop it was in the middle of — that is
/// what resuming is for. It must not restart a handover: the step that opened
/// the scan report already ran, and running it again on every visit would open
/// another copy of the same report each time.
#[test]
fn returning_to_a_tab_resumes_a_loop_but_not_a_handover() {
    let auto = |json: &str| {
        serde_json::from_str::<ui::View>(json)
            .unwrap()
            .auto
            .expect("an auto action")
    };
    let polling = auto(
        r#"{"title":"Scanning","widgets":[],
            "auto":{"capability":"scan.ioc","method":"s_poll","args":{}}}"#,
    );
    assert!(resumes(&polling), "a scan left running has to be picked up");

    let handover = auto(
        r#"{"title":"Loki","widgets":[],
            "auto":{"capability":"scan.ioc","method":"report_tab","args":{},
                    "open_in_tab":true}}"#,
    );
    assert!(!resumes(&handover), "the report was already handed over");
}

/// A module that is out of service stays that way while you look at another
/// tab. The tab keeps every other scrap of its state across a swap, and this is
/// the one piece that decides whether the module is called at all.
#[test]
fn an_inactive_module_is_still_inactive_when_you_come_back() {
    let mut stored = HashMap::new();
    let mut dead = page("loki");
    dead.inactive = Some(Inactive::Panicked(
        "module panicked in invoke: index out of bounds".to_string(),
    ));

    let onscreen = swap_page(dead, &mut stored, Some("loki"), Some("banlist"));
    assert!(onscreen.inactive.is_none(), "banlist is fine");

    let back = swap_page(onscreen, &mut stored, Some("banlist"), Some("loki"));
    assert!(back.inactive.unwrap().detail().contains("index out of bounds"));
}

/// The screen reads the same either way — one line and one button. What
/// differs is behind the button: a bug in the module, or something missing on
/// this machine, which are not the same thing to go and fix.
#[test]
fn each_reason_explains_itself_behind_the_button() {
    let panic = Inactive::Panicked("boom".to_string());
    let start = Inactive::FailedStart("library not found".to_string());
    assert_ne!(panic.help_key(), start.help_key());
    assert_eq!(panic.detail(), "boom");
    assert_eq!(start.detail(), "library not found");
}

/// What the host reports and what the tab shows are the same fact. A module the
/// host could not start opens onto its reason rather than onto a call it cannot
/// make — and one that started is left alone.
#[test]
fn a_module_the_host_could_not_start_opens_onto_why() {
    let failed: HashMap<String, String> = [(
        "devices".to_string(),
        "could not find native library for \"devices_nope\"".to_string(),
    )]
    .into_iter()
    .collect();

    match inactive_for(&failed, "devices") {
        Some(Inactive::FailedStart(why)) => assert!(why.contains("could not find native library")),
        other => panic!("expected a start failure, got {other:?}"),
    }
    assert!(inactive_for(&failed, "loki").is_none(), "loki started fine");
    assert!(inactive_for(&HashMap::new(), "devices").is_none());
}

/// The manager needs one answer per module, from two places: the host's own
/// list of what would not start, and the tabs, where a module that panicked
/// while running is the only record there is.
#[test]
fn a_module_that_panicked_in_its_tab_is_inactive_in_the_manager_too() {
    let failed: HashMap<String, String> =
        [("devices".to_string(), "no library".to_string())].into_iter().collect();
    let mut pages: HashMap<String, ModulePage> = HashMap::new();
    let mut loki = page("loki");
    loki.inactive = Some(Inactive::Panicked("boom".to_string()));
    pages.insert("loki".to_string(), loki);

    // What `inactive_modules` composes, in the order it composes it.
    let mut all: HashMap<String, Inactive> = failed
        .iter()
        .map(|(n, e)| (n.clone(), Inactive::FailedStart(e.clone())))
        .collect();
    for (name, p) in &pages {
        if let Some(r) = &p.inactive {
            all.insert(name.clone(), r.clone());
        }
    }

    assert!(matches!(all.get("devices"), Some(Inactive::FailedStart(_))));
    assert!(matches!(all.get("loki"), Some(Inactive::Panicked(_))));
    assert!(!all.contains_key("banlist"));
}


/// The nav's four pages are places in the app; the rest are sessions.
///
/// A tab is something with state that closing throws away — a module you are
/// using, a detail view you opened, an update stepping through. About, Modules,
/// Categories and Docs have none of that: they filled the strip with rows that
/// could not meaningfully be closed, and pushed the real sessions off the end of
/// it.
#[test]
fn the_nav_pages_are_not_sessions() {
    for tab in [
        Tab::About,
        Tab::Modules,
        Tab::Categories,
        Tab::Settings,
        Tab::Developer,
    ] {
        assert!(tab.is_chrome(), "{tab:?} belongs to the nav, not the tab strip");
    }
    // Update stays a session: it is a run of work with a place it has got to.
    for tab in [Tab::Module("loki".into()), Tab::Detail { id: 1 }, Tab::Update] {
        assert!(!tab.is_chrome(), "{tab:?} is a session and keeps its tab");
    }
}

/// Every tab still knows its own name — including the ones that no longer open
/// as tabs, which are still titled for the nav and for the window.
#[test]
fn every_tab_is_named() {
    for tab in [
        Tab::About,
        Tab::Modules,
        Tab::Categories,
        Tab::Settings,
        Tab::Developer,
        Tab::Update,
        Tab::Detail { id: 7 },
    ] {
        let title = tab.title();
        assert!(!title.is_empty(), "{tab:?} has no title");
        assert!(!title.starts_with("tab."), "{tab:?} shows its key: {title}");
    }
}

/// What a click sends: the screen it was made on, and every pop-up over it.
///
/// A pop-up is drawn on its own layer rather than inside a tab, and its inputs
/// used to be collected only when a *module* tab was active. A dialog raised
/// over a detail tab — the report preview over a module's "Make Report" tab —
/// sent none of what the user had just chosen in it, so the module saw a call
/// with every field missing: Save did nothing, and the dropdown appeared to
/// reset because the answer was the same screen again.
#[test]
fn a_pop_up_sends_what_was_chosen_in_it() {
    use limen_gui::ui;

    let behind: ui::View = serde_json::from_str(
        r#"{"title":"Make Report","widgets":[
             {"kind":"select","id":"scope","options":["All","Enabled"],"default":"All"}]}"#,
    )
    .unwrap();
    let popup: ui::View = serde_json::from_str(
        r#"{"title":"Report","modal":"report.preview","widgets":[
             {"kind":"select","id":"format","options":["PDF","HTML"],"default":"PDF"},
             {"kind":"select","id":"theme","options":["White","Black"],"default":"White"}]}"#,
    )
    .unwrap();

    // What the app holds after both were drawn: a widget's `default` seeds its
    // entry on the first draw, and the user then picked Black in the pop-up.
    let mut inputs = HashMap::new();
    inputs.insert("scope".to_string(), "All".to_string());
    inputs.insert("format".to_string(), "PDF".to_string());
    inputs.insert("theme".to_string(), "Black".to_string());

    let mut params = serde_json::Map::new();
    if let serde_json::Value::Object(o) = ui::collect_params(&behind, &inputs) {
        params.extend(o);
    }
    if let serde_json::Value::Object(o) = ui::collect_params(&popup, &inputs) {
        params.extend(o);
    }

    // The pop-up's fields are there, the chosen one with what was chosen…
    assert_eq!(params.get("theme").and_then(|v| v.as_str()), Some("Black"));
    // …one left as it was offered carries that…
    assert_eq!(params.get("format").and_then(|v| v.as_str()), Some("PDF"));
    // …and the screen underneath still contributes its own.
    assert_eq!(params.get("scope").and_then(|v| v.as_str()), Some("All"));
}

/// The rule that was wrong, kept as the thing not to go back to: reading only
/// the tab's own view leaves out everything the pop-up over it was for.
#[test]
fn reading_only_the_tab_misses_the_pop_up() {
    use limen_gui::ui;
    let behind: ui::View = serde_json::from_str(
        r#"{"title":"Make Report","widgets":[
             {"kind":"select","id":"scope","options":["All"],"default":"All"}]}"#,
    )
    .unwrap();
    let mut inputs = HashMap::new();
    inputs.insert("scope".to_string(), "All".to_string());
    inputs.insert("theme".to_string(), "Black".to_string());

    let only_the_tab = ui::collect_params(&behind, &inputs);
    assert!(only_the_tab.get("theme").is_none(), "{only_the_tab}");
    assert_eq!(only_the_tab.get("scope").and_then(|v| v.as_str()), Some("All"));
}

/// A tab that has not answered yet contributes nothing rather than panicking.
#[test]
fn a_tab_with_no_screen_yet_has_no_inputs() {
    use limen_gui::ui;
    let inputs = HashMap::new();
    let empty = ui::collect_params_opt(None, &inputs);
    assert_eq!(empty, serde_json::json!({}));
}

/// An answer belongs to the tab that asked for it, not to the tab in front of
/// the user when it arrives.
///
/// The case this was written for: a search polling in one tab while the user
/// works in another. Its answer used to be shown wherever they were — and
/// because that answer carries the next step of the poll, the loop went on
/// painting one module's screen over another's for as long as the search ran.
#[test]
fn an_answer_goes_to_the_tab_that_asked_for_it() {
    let mapper = Tab::Module("net-mapper".into());
    let search = Tab::Module("search".into());

    // Asked from the search tab, arriving while the mapper is on screen.
    assert_eq!(
        answer_lands(Some("search"), Some(&mapper)),
        Landing::Stored("search".into())
    );
    // Asked from the search tab, still on the search tab.
    assert_eq!(answer_lands(Some("search"), Some(&search)), Landing::OnScreen);
    // Asked from one of Limen's own pages, which has no tab to be put away in.
    assert_eq!(answer_lands(None, Some(&mapper)), Landing::OnScreen);
    assert_eq!(answer_lands(None, None), Landing::OnScreen);
    // A module tab's answer arriving while a page that is not a module tab is
    // shown is still that module's answer.
    assert_eq!(
        answer_lands(Some("search"), Some(&Tab::Settings)),
        Landing::Stored("search".into())
    );
    assert_eq!(
        answer_lands(Some("search"), None),
        Landing::Stored("search".into())
    );
}

/// A module's own question offers a word that says only "go ahead".
///
/// It used to offer *Remove* — the word the module manager's own dialog uses,
/// borrowed as a default. A module asking "knock on every address?" then
/// offered a button marked Remove, which answers a question nobody asked.
#[test]
fn a_modules_question_does_not_offer_to_remove_something() {
    let remove = limen_gui::i18n::t("confirm.remove_yes");
    let cancel = limen_gui::i18n::t("confirm.cancel");

    // A module that named neither button.
    let (yes, no) = confirm_words("", "");
    assert!(!yes.is_empty(), "the host has no word for 'go ahead'");
    assert_ne!(yes, remove, "it still offers to remove something");
    assert_eq!(no, cancel, "backing out is the word every dialog uses");

    // And one that named both keeps its own words, which is how a question
    // that really is about deleting something says so.
    let (yes, no) = confirm_words("Forget", "Keep it");
    assert_eq!(yes, "Forget");
    assert_eq!(no, "Keep it");
}

/// A polling chain waits as long as it asked to between its steps.
///
/// The bug this is written for: a chain with no pause asks again the instant
/// it is answered — sixteen hundred times a second for a cheap answer — and
/// the application then spends every frame building and parsing a screen
/// instead of drawing one. The Stop button beside the spinner was never
/// noticed, so a search looked like it could not be stopped.
#[test]
fn a_polling_chain_waits_as_long_as_it_asked_to() {
    let auto = |json: &str| {
        serde_json::from_str::<ui::View>(json)
            .unwrap()
            .auto
            .expect("an auto action")
    };

    // A chain that said nothing asks again at once, as it always did.
    let eager = auto(
        r#"{"title":"S","widgets":[],
            "auto":{"capability":"c","method":"poll","args":{}}}"#,
    );
    assert_eq!(eager.every_ms, 0);

    // One that knows its job is long says how often it wants to be asked.
    let paced = auto(
        r#"{"title":"S","widgets":[],
            "auto":{"capability":"c","method":"poll","args":{},"every_ms":150}}"#,
    );
    assert_eq!(paced.every_ms, 150);
    // And the pause is on the chain, not on what it calls: the step itself is
    // the same invoke either way.
    assert_eq!(paced.into_invoke().action.method, "poll");
}

/// A page's entrance runs from when the page arrived, so it must not restart
/// while you sit on it — and must restart when you come back to it.
#[test]
fn a_page_entrance_starts_on_arrival_and_not_again() {
    let mut shown = None;

    let arrived = page_arrived(&mut shown, Some(Tab::Modules), 10.0);
    assert_eq!(arrived, 10.0, "first sight of a page is its arrival");
    assert_eq!(
        page_arrived(&mut shown, Some(Tab::Modules), 10.5),
        10.0,
        "half a second later it is still the same arrival, not a new one"
    );

    assert_eq!(
        page_arrived(&mut shown, Some(Tab::About), 11.0),
        11.0,
        "another page arrives when it is switched to"
    );
    assert_eq!(
        page_arrived(&mut shown, Some(Tab::Modules), 12.0),
        12.0,
        "and coming back to the first one plays its entrance again"
    );

    // One module tab is not another: the page is the name, not the kind.
    let a = page_arrived(&mut shown, Some(Tab::Module("search".into())), 13.0);
    let b = page_arrived(&mut shown, Some(Tab::Module("net-mapper".into())), 13.4);
    assert_eq!((a, b), (13.0, 13.4));

    // Nothing on screen: there is no page to play in, so the entrance is over
    // rather than starting on an empty content area.
    assert_eq!(page_arrived(&mut shown, None, 14.0), 14.0);
    assert_eq!(page_arrived(&mut shown, None, 15.0), 15.0);
}

fn step(method: &str) -> ui::Invoke {
    ui::Invoke {
        action: ui::Action {
            capability: "crowdstrike.panel".into(),
            method: method.into(),
        },
        args: serde_json::Map::new(),
        open_in_tab: false,
        dismiss: false,
        confirm: None,
        needs: Vec::new(),
    }
}

/// A polling step belongs to the tab that asked for it. Taken while another
/// tab is on screen, it would be routed by that tab — and a host panel's
/// "ask again" would answer into a module's own page and replace it.
#[test]
fn a_waiting_step_is_only_taken_for_the_tab_that_asked() {
    let panel = Tab::Detail { id: 7 };
    let now = std::time::Instant::now();
    let later = now + std::time::Duration::from_millis(700);
    let pending = |when| {
        Some(PendingStep {
            popup: None,
            tab: Some(panel.clone()),
            invoke: step("section"),
            when,
        })
    };

    // Its own tab on screen, not yet due: wait for it.
    let mut p = pending(later);
    assert!(matches!(take_due(&mut p, now, Some(&panel)), Due::Wait(_)));
    assert!(p.is_some(), "and it is still waiting");

    // Its own tab on screen, due: take it.
    let mut p = pending(now);
    match take_due(&mut p, now, Some(&panel)) {
        Due::Run(invoke) => assert_eq!(invoke.action.method, "section"),
        other => panic!("expected to run it, got {other:?}"),
    }
    assert!(p.is_none(), "taken once");

    // Another tab on screen when it falls due: let go, not sent there.
    let mut p = pending(now);
    let elsewhere = Tab::Module("search".into());
    assert!(matches!(take_due(&mut p, now, Some(&elsewhere)), Due::Dropped));
    assert!(p.is_none(), "and not left to fire on the next frame either");

    let mut nothing = None;
    assert!(matches!(take_due(&mut nothing, now, Some(&panel)), Due::Idle));
}

/// On a language change, a tab of its own is asked for its screen again only
/// if the screen said how. Repeating whatever call produced it could repeat an
/// action; a screen that says nothing keeps what it shows.
#[test]
fn only_a_screen_that_says_how_is_asked_for_again() {
    let view = |json: &str| Some(serde_json::from_str::<ui::View>(json).unwrap());
    let mut tabs = HashMap::new();
    tabs.insert(1, DetailTab {
        view: view(r#"{"title":"WS-017","widgets":[],
            "redraw":{"capability":"crowdstrike.panel","method":"section",
                      "args":{"id":"aaa","key":"system"}}}"#),
        ..Default::default()
    });
    // Polling, but silent about how to redraw: an `auto` is not a redraw.
    tabs.insert(2, DetailTab {
        view: view(r#"{"title":"Scan","widgets":[],
            "auto":{"capability":"c","method":"poll","args":{}}}"#),
        ..Default::default()
    });
    // Still loading: nothing to redraw.
    tabs.insert(3, DetailTab::default());

    let asked = redraws(&tabs);
    assert_eq!(asked.len(), 1, "only the screen that said how");
    let (id, r) = &asked[0];
    assert_eq!(*id, 1);
    assert_eq!(r.method, "section");
    assert_eq!(r.args.get("key"), Some(&serde_json::json!("system")), "as it stands");
}

/// The window offers to run a module in place of another only where it was
/// put aside for one that provides the same capability: not to the one that
/// runs, and not to a module that failed for another reason.
#[test]
fn a_module_put_aside_for_another_can_be_chosen() {
    let contested = vec![
        (
            "sysinfo".to_string(),
            vec![
                "sysinfo".to_string(),
                "org1/sysinfo".to_string(),
                "org2/sysinfo".to_string(),
            ],
        ),
        (
            "sysinfo.extra".to_string(),
            vec!["org1/sysinfo".to_string(), "org2/sysinfo".to_string()],
        ),
    ];
    assert_eq!(put_aside_for(&contested, "org1/sysinfo"), ["sysinfo"]);
    assert_eq!(
        put_aside_for(&contested, "org2/sysinfo"),
        ["sysinfo", "sysinfo.extra"]
    );
    assert!(put_aside_for(&contested, "sysinfo").is_empty(), "it runs");
    assert!(put_aside_for(&contested, "devices").is_empty());
    assert!(put_aside_for(&[], "org1/sysinfo").is_empty());
}
