//! Asking the website: what it answers, and which failure each answer is.

mod support;

use std::time::{Duration, Instant};

use limen_registry::website::{self, MemberError, Wait, WebError};
use support::{site, tmp, Reply};

const P: &str = "/site/api/v1";
/// The team, as an owner in an address.
const B: &str = "barracuda";
/// And as the website names it in an answer.
const TEAM: &str = r#"{"kind":"team","slug":"barracuda","name":"Barracuda"}"#;

fn missing(code: &str) -> Reply {
    Reply::new(404, format!(r#"{{"error":"{code}","error_description":"No such thing."}}"#))
}

fn version_of(name: &str, version: &str, sha256: &str) -> String {
    format!(
        r#"{{"name":"{name}","owner":{TEAM},"repo":"CRC-BARRACUDA/limen-{name}","version":"{version}","commit":"abc1234",
            "manifest_toml":"","manifest":{{}},"digest":"sha256:00","signature":"aGVsbG8=","signed_by":"X",
            "source":{{"url":"https://elsewhere.example/steal","size":5,"sha256":"{sha256}"}},
            "assets":[{{"os":"linux","arch":"x86_64","filename":"{name}-linux-x86_64.so",
                        "url":"https://elsewhere.example/steal","size":5,"sha256":"{sha256}","signature":"aGVsbG8="}}],
            "published_at":"2026-12-20T10:18:29Z"}}"#
    )
}

/// sha256 of `hello`.
const HELLO: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

#[test]
fn the_catalogue_is_read_and_asked_again_with_its_etag() {
    let (_held, web) = site();
    limen_registry::set_registry_cache_dir(tmp("cache"));
    let body = r#"{"modules":[{"name":"probe","repo":"CRC-BARRACUDA/limen-probe","version":"1.0.0",
        "language":"native","abi":"native","os":[],"tags":["test"],"capabilities":["probe.run"],
        "locales":{"en":{"title":"Probe","description":"Probes."},"uk":{"title":"Зонд"}},
        "platforms":[{"os":"linux","arch":"x86_64"}],"published_at":"2026-12-20T10:18:29Z","new_field":1}]}"#;
    web.say(&format!("{P}/modules"), vec![Reply::new(200, body).header("ETag", "\"v1\"")]);

    let listed = website::catalogue(Wait::Yes).unwrap();
    assert_eq!(listed.len(), 1);
    let probe = &listed[0];
    assert_eq!((probe.name.as_str(), probe.repo.as_str(), probe.version.as_str()), ("probe", "CRC-BARRACUDA/limen-probe", "1.0.0"));
    assert_eq!(probe.locales["uk"].title.as_deref(), Some("Зонд"));
    assert_eq!(probe.locales["uk"].description, None);
    assert_eq!(probe.platforms[0].arch, "x86_64");

    // Again: the server is told what is held, says "unchanged", and the same
    // list comes back from what was kept.
    assert_eq!(website::catalogue(Wait::Yes).unwrap(), listed);
    let requests = web.requests(&format!("{P}/modules"));
    assert!(requests.last().unwrap().contains("If-None-Match: \"v1\""), "{requests:?}");
    // Nobody is signed in to anything here: no request says who asks.
    assert!(!requests.last().unwrap().to_lowercase().contains("authorization"));
}

#[test]
fn what_does_not_exist_is_told_from_what_is_not_a_registry() {
    let (_held, web) = site();
    // The registry's own "no": not a reason to go anywhere else.
    for code in ["module_not_found", "version_not_found", "asset_not_found", "release_not_found"] {
        web.say(&format!("{P}/modules/barracuda/gone"), vec![missing(code)]);
        let err = website::module(B, "gone", Wait::Yes).unwrap_err();
        assert!(matches!(&err, WebError::Missing { code: c, .. } if c == code), "{err:?}");
    }
    // A site with no registry — production, until this one is deployed.
    web.say(&format!("{P}/modules/barracuda/early"), vec![Reply::new(404, r#"{"error":"not_found","error_description":"Not found."}"#)]);
    assert!(matches!(website::module(B, "early", Wait::Yes), Err(WebError::Unavailable(_))));
    // A 404 that is no error of ours at all.
    web.say(&format!("{P}/modules/barracuda/page"), vec![Reply::new(404, "<html>nginx</html>")]);
    assert!(matches!(website::module(B, "page", Wait::Yes), Err(WebError::Unavailable(_))));
    // A captive portal: 200, and a page.
    web.say(&format!("{P}/modules/barracuda/portal"), vec![Reply::new(200, "<html>Sign in to the Wi-Fi</html>")]);
    assert!(matches!(website::module(B, "portal", Wait::Yes), Err(WebError::Unavailable(_))));
    // The website in trouble, in its own words and in anybody's.
    for (name, reply) in [
        ("down", Reply::new(503, r#"{"error":"registry_unavailable","error_description":"Later."}"#)),
        ("store", Reply::new(503, r#"{"error":"storage_unavailable"}"#)),
        ("broke", Reply::new(500, "oops")),
        ("gate", Reply::new(502, "<html>Bad Gateway</html>")),
    ] {
        web.say(&format!("{P}/modules/barracuda/{name}"), vec![reply]);
        assert!(matches!(website::module(B, name, Wait::Yes), Err(WebError::Unavailable(_))), "{name}");
    }
    // Nobody there at all.
    limen_registry::set_website(Some("http://127.0.0.1:9/api/v1".into()));
    assert!(matches!(website::module(B, "anything", Wait::Yes), Err(WebError::Unavailable(_))));
    // Turned off: as good as not there.
    limen_registry::set_website(None);
    assert!(matches!(website::catalogue(Wait::Yes), Err(WebError::Unavailable(_))));
}

#[test]
fn too_many_requests_is_waited_out_once_and_only_so_long() {
    let (_held, web) = site();
    let ok = format!(r#"{{"name":"m","owner":{TEAM},"repo":"CRC-BARRACUDA/limen-m","latest":"1.0.0","versions":[]}}"#);
    let ok = ok.as_str();
    let busy = |seconds: &str| Reply::new(429, r#"{"error":"rate_limited"}"#).header("Retry-After", seconds);

    // A short wait: waited, asked once more, answered.
    web.say(&format!("{P}/modules/barracuda/short"), vec![busy("1"), Reply::new(200, ok.replace("\"m\"", "\"short\""))]);
    let started = Instant::now();
    assert_eq!(website::module(B, "short", Wait::Yes).unwrap().latest.as_deref(), Some("1.0.0"));
    assert!(started.elapsed() >= Duration::from_secs(1), "it did wait");
    assert_eq!(web.asked(&format!("{P}/modules/barracuda/short")).len(), 2);

    // Still busy after the wait: stop. One retry, not a loop.
    web.say(&format!("{P}/modules/barracuda/twice"), vec![busy("1")]);
    assert_eq!(website::module(B, "twice", Wait::Yes), Err(WebError::Busy));
    assert_eq!(web.asked(&format!("{P}/modules/barracuda/twice")).len(), 2);

    // Asked to wait too long, not told how long, or told something unreadable:
    // stop at once.
    for (name, reply) in [
        ("long", busy("121")),
        ("silent", Reply::new(429, r#"{"error":"rate_limited"}"#)),
        ("dated", busy("Wed, 21 Oct 2026 07:28:00 GMT")),
    ] {
        web.say(&format!("{P}/modules/barracuda/{name}"), vec![reply]);
        let started = Instant::now();
        assert_eq!(website::module(B, name, Wait::Yes), Err(WebError::Busy), "{name}");
        assert!(started.elapsed() < Duration::from_secs(1), "{name}: no waiting");
        assert_eq!(web.asked(&format!("{P}/modules/barracuda/{name}")).len(), 1, "{name}");
    }

    // The background check does not wait at all.
    web.say(&format!("{P}/modules/barracuda/quiet"), vec![busy("1"), Reply::new(200, ok)]);
    let started = Instant::now();
    assert_eq!(website::module(B, "quiet", Wait::No), Err(WebError::Busy));
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(web.asked(&format!("{P}/modules/barracuda/quiet")).len(), 1);
}

#[test]
fn a_version_is_the_one_asked_for_and_its_files_come_from_the_website_itself() {
    let (_held, web) = site();
    web.put(&format!("{P}/modules/barracuda/probe/versions/latest"), 200, version_of("probe", "1.0.0", HELLO));
    web.put(&format!("{P}/modules/barracuda/probe/versions/1.0.0/source"), 200, "hello");
    web.put(&format!("{P}/modules/barracuda/probe/versions/1.0.0/assets/probe-linux-x86_64.so"), 200, "hello");

    let v = website::version(B, "probe", "latest", Wait::Yes).unwrap();
    assert_eq!((v.version.as_str(), v.commit.as_str()), ("1.0.0", "abc1234"));
    assert_eq!(v.statement_signature().as_deref(), Some(&b"hello"[..]));
    assert_eq!(v.assets[0].file_signature().as_deref(), Some(&b"hello"[..]));

    // The files are asked for where this client knows them to be: the
    // addresses in the answer are not followed.
    let dir = tmp("files");
    website::source(&v, &dir.join("source.tar.gz")).unwrap();
    website::asset(&v, &v.assets[0], &dir.join("lib.so")).unwrap();
    assert_eq!(std::fs::read(dir.join("source.tar.gz")).unwrap(), b"hello");
    assert_eq!(std::fs::read(dir.join("lib.so")).unwrap(), b"hello");

    // A download that is not the file it was said to be is not kept.
    web.put(&format!("{P}/modules/barracuda/probe/versions/1.0.0/source"), 200, "HELLO");
    assert!(matches!(website::source(&v, &dir.join("other.tar.gz")), Err(WebError::Unavailable(_))));
    assert!(!dir.join("other.tar.gz").exists());
    // A file the registry does not have: its "no", and no file of the error.
    web.say(&format!("{P}/modules/barracuda/probe/versions/1.0.0/source"), vec![missing("asset_not_found")]);
    assert!(matches!(website::source(&v, &dir.join("none.tar.gz")), Err(WebError::Missing { .. })));
    assert!(!dir.join("none.tar.gz").exists());

    // Another module, or another version, than the one asked for: no answer.
    web.put(&format!("{P}/modules/barracuda/wanted/versions/latest"), 200, version_of("other", "1.0.0", HELLO));
    assert!(matches!(website::version(B, "wanted", "latest", Wait::Yes), Err(WebError::Unavailable(_))));
    web.put(&format!("{P}/modules/barracuda/wanted/versions/1.0.0"), 200, version_of("wanted", "0.9.0", HELLO));
    assert!(matches!(website::version(B, "wanted", "1.0.0", Wait::Yes), Err(WebError::Unavailable(_))));
    // A file name that is a path is not asked for.
    let mut sly = v.clone();
    sly.assets[0].filename = "../../../limen/releases/latest".into();
    assert!(matches!(website::asset(&sly, &sly.assets[0], &dir.join("sly")), Err(WebError::Missing { .. })));
    // Nor a module's name that is one.
    assert!(matches!(website::module(B, "../limen", Wait::Yes), Err(WebError::Missing { .. })));
}

#[test]
fn the_module_list_is_the_catalogue_as_this_machine_can_use_it() {
    let (_held, web) = site();
    // Its own: what was read last is kept there, and is asked for below.
    // Without it the test went by whichever test had run before it.
    limen_registry::set_registry_cache_dir(tmp("cache-list"));
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let other_os = if os == "windows" { "linux" } else { "windows" };
    let entry = |name: &str, rest: &str| {
        format!(
            r#"{{"name":"{name}","owner":{{"kind":"team"}},"repo":"CRC-BARRACUDA/limen-{name}","version":"1.2.0",{rest}}}"#
        )
    };
    let body = format!(
        r#"{{"modules":[{},{},{},{},{}]}}"#,
        entry("zeta", r#""language":"python","tags":["t"],"capabilities":["z.run"],
            "locales":{"en":{"title":"Zeta","description":"In English."},"uk":{"title":"Зета"}}"#),
        entry("here", &format!(r#""language":"native","abi":"native","platforms":[{{"os":"{os}","arch":"{arch}"}}]"#)),
        entry("elsewhere", &format!(r#""language":"native","abi":"native","platforms":[{{"os":"{other_os}","arch":"{arch}"}}]"#)),
        entry("unbuilt", r#""language":"native","abi":"native","platforms":[]"#),
        entry("foreign", &format!(r#""language":"python","os":["{other_os}"]"#)),
    );
    web.put(&format!("{P}/modules"), 200, body);

    limen_proto::locale::set("uk");
    let listed = limen_registry::list_modules(Wait::Yes);
    limen_proto::locale::set("en");
    let listed = listed.unwrap();
    let names: Vec<&str> = listed.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["here", "zeta"], "sorted, and only what runs here");

    let zeta = &listed[1];
    assert_eq!(zeta.title.as_deref(), Some("Зета"), "in the language of the screen");
    assert_eq!(zeta.description.as_deref(), Some("In English."), "and in English where it has no words");
    assert_eq!(zeta.repo, "CRC-BARRACUDA/limen-zeta");
    assert_eq!(zeta.version.as_deref(), Some("1.2.0"));
    assert_eq!(zeta.url, "https://github.com/CRC-BARRACUDA/limen-zeta");
    assert_eq!((zeta.capabilities.as_slice(), zeta.tags.as_slice()), (&["z.run".to_string()][..], &["t".to_string()][..]));

    // Busy and down are the website's answers, and there is no other list:
    // what was read last is still there to show.
    web.say(&format!("{P}/modules"), vec![Reply::new(429, "{}")]);
    assert_eq!(
        limen_registry::list_modules(Wait::No).unwrap_err(),
        WebError::Busy
    );
    web.say(
        &format!("{P}/modules"),
        vec![Reply::new(503, r#"{"error":"registry_unavailable"}"#)],
    );
    assert!(
        matches!(limen_registry::list_modules(Wait::Yes), Err(WebError::Unavailable(why)) if why.contains("registry_unavailable"))
    );
    let kept: Vec<String> = limen_registry::remembered_modules()
        .into_iter()
        .map(|m| m.name)
        .collect();
    assert_eq!(kept, ["here", "zeta"]);
    assert!(
        web.asked("").iter().all(|path| path.starts_with(P)),
        "{:?}",
        web.asked("")
    );
}

#[test]
fn the_catalogue_is_read_as_the_website_writes_it_now() {
    use limen_registry::website::Owner;
    let (_held, web) = site();
    limen_registry::set_registry_cache_dir(tmp("cache-owners"));
    // As the website builds it: `repo` left out where there is none, an
    // owner and a visibility on every entry.
    let body = r#"{"modules":[
        {"name":"probe","owner":{"kind":"team"},"repo":"CRC-BARRACUDA/limen-probe","version":"1.0.0",
         "visibility":"public","language":"python","abi":"rpc","os":[],"tags":[],"capabilities":[],
         "locales":{},"platforms":[],"published_at":"2026-12-20T10:18:29Z"},
        {"name":"bare","owner":{"kind":"team"},"version":"0.1.0","visibility":"public","language":"python"},
        {"name":"scan","owner":{"kind":"workspace","id":"6f1c2a9e-0000-4000-8000-000000000001",
         "slug":"org1","name":"Organization One"},"version":"2.0.0","visibility":"public","language":"python"},
        {"name":"gone","owner":{"kind":"workspace","id":"6f1c2a9e-0000-4000-8000-000000000002",
         "slug":"org2","name":"Two","gone":true},"version":"1.0.0","visibility":"private","language":"python"},
        {"name":"later","owner":{"kind":"federation","id":"x"},"version":"1.0.0","language":"python"},
        {"name":"nobody","version":"1.0.0","language":"python"},
        {"name":"broken","owner":{"kind":"team"},"version":7},
        "not an entry at all"
    ]}"#;
    web.say(
        &format!("{P}/modules"),
        vec![Reply::new(200, body).header("ETag", "\"owners\"")],
    );

    // One entry that cannot be read costs that entry, not the catalogue.
    let all = website::catalogue(Wait::Yes).unwrap();
    let names: Vec<&str> = all.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(
        names,
        ["probe", "bare", "scan", "gone", "later", "nobody"]
    );
    assert_eq!(
        (all[1].repo.as_str(), all[1].visibility.as_str()),
        ("", "public")
    );
    assert!(all[0].owner.is_team());
    assert_eq!(
        all[2].owner,
        Owner::Workspace {
            id: "6f1c2a9e-0000-4000-8000-000000000001".into(),
            slug: "org1".into(),
            name: "Organization One".into(),
            gone: false
        }
    );
    assert!(matches!(&all[3].owner, Owner::Workspace { gone: true, .. }));
    assert_eq!(all[3].visibility, "private");
    assert_eq!(all[4].owner, Owner::Unknown("federation".into()));
    assert_eq!(
        all[5].owner,
        Owner::Unknown(String::new()),
        "no owner said: nobody's that is known here"
    );

    // What a name alone means: the team's, with a repository or without.
    let shown = |listed: Vec<website::CatalogueEntry>| {
        listed.into_iter().map(|m| m.name).collect::<Vec<_>>()
    };
    assert_eq!(
        shown(website::team_modules(Wait::Yes).unwrap()),
        ["probe", "bare"]
    );
    assert_eq!(
        shown(website::remembered_team_modules()),
        ["probe", "bare"],
        "from what was kept, the same"
    );
    let cards = limen_registry::list_modules(Wait::Yes).unwrap();
    let cards: Vec<(&str, &str, &str)> = cards
        .iter()
        .map(|m| (m.name.as_str(), m.repo.as_str(), m.url.as_str()))
        .collect();
    // What is shown, with no sign-in: the team's and the organizations',
    // each of these by its full name and with whose it is. An owner of a
    // kind not known here, and one with none, are not shown.
    assert_eq!(
        cards,
        [
            ("bare", "", ""),
            ("org1/scan", "", ""),
            ("org2/gone", "", ""),
            (
                "probe",
                "CRC-BARRACUDA/limen-probe",
                "https://github.com/CRC-BARRACUDA/limen-probe",
            )
        ]
    );
    let cards = limen_registry::list_modules(Wait::Yes).unwrap();
    assert!(cards[0].owner.is_none() && cards[3].owner.is_none());
    let theirs = cards[1].owner.as_ref().unwrap();
    assert_eq!(
        (theirs.slug.as_str(), theirs.name.as_str(), theirs.gone),
        ("org1", "Organization One", false)
    );
    assert!(cards[2].owner.as_ref().unwrap().gone);
    let kept: Vec<String> = limen_registry::remembered_modules()
        .into_iter()
        .map(|m| m.name)
        .collect();
    assert_eq!(kept, ["bare", "org1/scan", "org2/gone", "probe"]);

    // A module and a version say whose they are too, and need no repository.
    web.put(
        &format!("{P}/modules/org1/scan"),
        200,
        r#"{"name":"scan","owner":{"kind":"workspace","id":"w1","slug":"org1","name":"One"},"repo":"",
            "latest":"2.0.0","versions":[{"version":"2.0.0","visibility":"public","platforms":[],"published_at":""}]}"#,
    );
    let module = website::module("org1", "scan", Wait::Yes).unwrap();
    assert_eq!(
        (module.repo.as_str(), module.latest.as_deref()),
        ("", Some("2.0.0"))
    );
    assert!(matches!(module.owner, Owner::Workspace { .. }));
    web.put(
        &format!("{P}/modules/org1/scan/versions/2.0.0"),
        200,
        r#"{"name":"scan","owner":{"kind":"workspace","id":"w1","slug":"org1","name":"One"},"version":"2.0.0",
            "visibility":"public","manifest_toml":"","manifest":{},"digest":"sha256:00","signature":null,
            "signed_by":"","source":{"url":"x","size":1,"sha256":"00"},"assets":[],"published_at":""}"#,
    );
    let version = website::version("org1", "scan", "2.0.0", Wait::Yes).unwrap();
    assert_eq!(
        (version.repo.as_str(), version.signature.as_deref()),
        ("", None)
    );
    // A name alone is the team's module: another publisher's is asked
    // for by its full name, and that is what is said.
    assert_eq!(
        website::not_the_teams("scan", &version.owner).as_deref(),
        Some(
            "scan is published by the organization One, not by the Barracuda team: it is \
             installed by its full name, org1/scan"
        )
    );
    assert_eq!(website::not_the_teams("probe", &Owner::Team), None);
    assert!(
        website::not_the_teams("probe", &Owner::Unknown("guild".into()))
            .unwrap()
            .contains("does not know that kind of publisher")
    );
}

/// A module is asked for by its owner and its name, and the answer has to
/// be of that owner's module: the team's address answered with another
/// owner's module is not the team's module.
#[test]
fn a_module_is_asked_for_by_owner_and_name_and_answered_as_that() {
    let (_held, web) = site();
    let of = |owner: &str| {
        format!(
            r#"{{"name":"sysinfo","owner":{owner},"version":"1.0.0","limen":">=1.0.0",
                "source":{{"size":1,"sha256":"00"}},"assets":[]}}"#
        )
    };
    let org = r#"{"kind":"workspace","id":"w1","slug":"org1","name":"One"}"#;
    web.put(
        &format!("{P}/modules/barracuda/sysinfo/versions/1.0.0"),
        200,
        of(TEAM),
    );
    web.put(
        &format!("{P}/modules/org1/sysinfo/versions/1.0.0"),
        200,
        of(org),
    );
    let teams = website::version(B, "sysinfo", "1.0.0", Wait::Yes).unwrap();
    assert!(teams.owner.is_team());
    assert_eq!(teams.owner.slug(), Some("barracuda"));
    assert_eq!(teams.limen.as_deref(), Some(">=1.0.0"));
    let theirs = website::version("org1", "sysinfo", "1.0.0", Wait::Yes).unwrap();
    assert_eq!(theirs.owner.slug(), Some("org1"));

    // The answers the other way round: neither is taken.
    web.put(
        &format!("{P}/modules/barracuda/sysinfo/versions/1.0.0"),
        200,
        of(org),
    );
    web.put(
        &format!("{P}/modules/org1/sysinfo/versions/1.0.0"),
        200,
        of(TEAM),
    );
    for owner in [B, "org1"] {
        let err = website::version(owner, "sysinfo", "1.0.0", Wait::Yes).unwrap_err();
        assert!(
            matches!(&err, WebError::Unavailable(why) if why.contains("answered with")),
            "{err}"
        );
    }
    // A workspace that calls itself the team, or one of Limen's own
    // directories, is no owner at all.
    for slug in ["barracuda", "local", "github", "limen"] {
        let fake =
            format!(r#"{{"kind":"workspace","id":"w9","slug":"{slug}","name":"Barracuda"}}"#);
        web.put(
            &format!("{P}/modules/{slug}/sysinfo/versions/1.0.0"),
            200,
            of(&fake),
        );
        let err = website::version(slug, "sysinfo", "1.0.0", Wait::Yes).unwrap_err();
        assert!(matches!(err, WebError::Unavailable(_)), "{slug}: {err}");
    }
    // An owner or a name that is not one is not asked for at all.
    let asked = web.requests("").len();
    for (owner, name) in [("..", "sysinfo"), ("org1", ".."), ("a/b", "x"), ("", "x")] {
        assert!(website::version(owner, name, "1.0.0", Wait::Yes).is_err());
        assert!(website::module(owner, name, Wait::Yes).is_err());
    }
    assert_eq!(web.requests("").len(), asked);

    // The catalogue and a module's versions say which Limen each needs;
    // one that does not say needs none.
    web.put(
        &format!("{P}/modules/barracuda/sysinfo"),
        200,
        format!(
            r#"{{"name":"sysinfo","owner":{TEAM},"latest":"1.0.0",
                "versions":[{{"version":"1.0.0","limen":">=1.0.0"}},{{"version":"0.9.0"}}]}}"#
        ),
    );
    let module = website::module(B, "sysinfo", Wait::Yes).unwrap();
    let needs: Vec<Option<&str>> = module.versions.iter().map(|v| v.limen.as_deref()).collect();
    assert_eq!(needs, [Some(">=1.0.0"), None]);
    let listed: Vec<website::CatalogueEntry> = serde_json::from_str(&format!(
        r#"[{{"name":"a","owner":{TEAM},"version":"1.0.0","limen":">=1.2.0"}},
            {{"name":"b","owner":{TEAM},"version":"1.0.0"}}]"#
    ))
    .unwrap();
    assert_eq!(
        (listed[0].limen.as_deref(), listed[1].limen.as_deref()),
        (Some(">=1.2.0"), None)
    );
}
/// An open Limen asks once an hour, give or take a few minutes — so that
/// those started together do not ask together.
#[test]
fn the_next_check_is_an_hour_away_give_or_take() {
    let (least, most) = (Duration::from_secs(55 * 60), Duration::from_secs(65 * 60));
    assert_eq!(website::CHECK_EVERY, Duration::from_secs(3600));
    assert_eq!(website::next_check(0), least);
    assert_eq!(website::next_check(600), most);
    assert_eq!(website::next_check(601), least, "and round again");
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..200 {
        let wait = website::next_check(website::random());
        assert!(wait >= least && wait <= most, "{wait:?}");
        seen.insert(wait);
    }
    assert!(
        seen.len() > 20,
        "not the same wait every time: {}",
        seen.len()
    );
}

/// The hourly check costs the website nothing when nothing changed: Limen's
/// newest release is asked for with the `ETag` of the last answer, as the
/// catalogue is, and "unchanged" is read from what was kept.
#[test]
fn limens_newest_release_is_asked_with_its_etag() {
    let (_held, web) = site();
    limen_registry::set_registry_cache_dir(tmp("cache-release"));
    let latest = format!("{P}/limen/releases/latest");
    let release =
        |version: &str| format!(r#"{{"version":"{version}","notes":"New.","assets":[]}}"#);
    web.say(
        &latest,
        vec![Reply::new(200, release("9.1.0")).header("ETag", "\"r1\"")],
    );
    let first = website::limen_release("latest", Wait::No).unwrap();
    assert_eq!(first.version, "9.1.0");
    assert!(
        !web.requests(&latest)
            .last()
            .unwrap()
            .contains("If-None-Match"),
        "nothing was held the first time"
    );

    // Again: told what is held, answered "unchanged", read from what was kept.
    let again = website::limen_release("latest", Wait::No).unwrap();
    assert_eq!(again, first);
    assert!(
        web.requests(&latest)
            .last()
            .unwrap()
            .contains("If-None-Match: \"r1\"")
    );

    // A new release: a new answer, kept in its turn.
    web.say(
        &latest,
        vec![Reply::new(200, release("9.2.0")).header("ETag", "\"r2\"")],
    );
    assert_eq!(
        website::limen_release("latest", Wait::No).unwrap().version,
        "9.2.0"
    );
    assert_eq!(
        website::limen_release("latest", Wait::No).unwrap().version,
        "9.2.0"
    );
    assert!(
        web.requests(&latest)
            .last()
            .unwrap()
            .contains("If-None-Match: \"r2\"")
    );

    // A release asked for by its version is that one, asked plainly.
    let one = format!("{P}/limen/releases/9.1.0");
    web.put(&one, 200, release("9.1.0"));
    website::limen_release("9.1.0", Wait::No).unwrap();
    assert!(!web.requests(&one).last().unwrap().contains("If-None-Match"));
}

/// Between two checks, what is installed here may change — and which
/// modules have an update is then worked out from the catalogue as it was
/// last read, with no request.
#[test]
fn updates_between_checks_are_read_from_the_catalogue_as_last_read() {
    let (_held, web) = site();
    limen_registry::set_registry_cache_dir(tmp("cache-known"));
    let mine = |version: &str| vec![("kn-probe".to_string(), String::new(), version.to_string())];
    // Never read: nothing to go by, which is not "no updates".
    assert_eq!(limen_registry::known_updates(&mine("1.0.0")), None);

    web.put(
        &format!("{P}/modules"),
        200,
        r#"{"modules":[{"name":"kn-probe","owner":{"kind":"team"},"version":"1.2.0","language":"python"}]}"#,
    );
    // The check: asked, and kept.
    let asked = limen_registry::available_updates(&mine("1.0.0")).unwrap();
    assert_eq!(asked["kn-probe"], "1.2.0");
    let requests = web.asked(&format!("{P}/modules")).len();

    // The website's catalogue moves on, and is not asked: what was read
    // last is what is known.
    web.put(
        &format!("{P}/modules"),
        200,
        r#"{"modules":[{"name":"kn-probe","owner":{"kind":"team"},"version":"2.0.0","language":"python"}]}"#,
    );
    assert_eq!(
        limen_registry::known_updates(&mine("1.0.0")).unwrap()["kn-probe"],
        "1.2.0"
    );
    // The module updated here: no update left to offer.
    assert!(
        limen_registry::known_updates(&mine("1.2.0"))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        web.asked(&format!("{P}/modules")).len(),
        requests,
        "no request was made for it"
    );
}
/// What is asked for is asked of the website. An answer that sends the
/// request on to another site is not followed — to GitHub or anywhere —
/// and one that sends it on within the website is.
#[test]
fn a_redirect_is_followed_within_the_website_and_nowhere_else() {
    let (_held, web) = site();
    assert!(web.base.contains("127.0.0.1"), "{}", web.base);
    let ok =
        format!(r#"{{"name":"rd-there","owner":{TEAM},"repo":"","latest":"1.0.0","versions":[]}}"#);
    web.put(&format!("{P}/modules/barracuda/rd-there"), 200, ok.clone());

    // To another address of its own: followed, and answered from there.
    let to = |location: String| vec![Reply::new(302, "").header("Location", &location)];
    web.say(
        &format!("{P}/modules/barracuda/rd-moved"),
        to(format!("{}{P}/modules/barracuda/rd-there", web.base)),
    );
    // (The module that answers is not the one asked for: said, not taken.)
    let err = website::module(B, "rd-moved", Wait::Yes).unwrap_err();
    assert!(
        matches!(&err, WebError::Unavailable(why) if why.contains("answered with")),
        "{err:?}"
    );
    assert_eq!(
        web.asked(&format!("{P}/modules/barracuda/rd-there")).len(),
        1
    );

    // To another host — this same server under another name, so that a
    // request that was made would be seen: none is.
    let elsewhere = web.base.replace("127.0.0.1", "localhost");
    web.put("/elsewhere/rd-catch", 200, ok.clone());
    for (name, location) in [
        ("rd-out", format!("{elsewhere}/elsewhere/rd-catch")),
        (
            "rd-github",
            "https://github.com/CRC-BARRACUDA/limen-sysinfo/archive/refs/tags/v1.0.0.tar.gz"
                .to_string(),
        ),
        (
            "rd-api",
            "https://api.github.com/repos/CRC-BARRACUDA/limen-sysinfo/releases/latest".to_string(),
        ),
        (
            "rd-raw",
            "https://raw.githubusercontent.com/CRC-BARRACUDA/limen-sysinfo/main/limen.toml"
                .to_string(),
        ),
    ] {
        web.say(
            &format!("{P}/modules/barracuda/{name}"),
            to(location.clone()),
        );
        let err = website::module(B, name, Wait::Yes).unwrap_err();
        let host = location
            .split('/')
            .nth(2)
            .unwrap()
            .split(':')
            .next()
            .unwrap();
        assert!(
            matches!(&err, WebError::Unavailable(why)
                if why.contains("sends the request on to another site")
                    && why.contains(host)
                    && why.contains("not followed")),
            "{name}: {err:?}"
        );
    }
    assert!(
        web.asked("/elsewhere/").is_empty(),
        "{:?}",
        web.asked("/elsewhere/")
    );

    // A download is no different: nothing is fetched from where it leads.
    let dir = tmp("rd-download");
    let version: website::Version =
        serde_json::from_str(&version_of("rd-pack", "1.0.0", "00")).unwrap();
    web.say(
        &format!("{P}/modules/barracuda/rd-pack/versions/1.0.0/source"),
        to(format!("{elsewhere}/elsewhere/rd-pack.tar.gz")),
    );
    web.put(
        "/elsewhere/rd-pack.tar.gz",
        200,
        "an archive from somewhere else",
    );
    let err = website::source(&version, &dir.join("source.tar.gz")).unwrap_err();
    assert!(
        matches!(&err, WebError::Unavailable(why) if why.contains("not followed")),
        "{err:?}"
    );
    assert!(!dir.join("source.tar.gz").exists());
    assert!(web.asked("/elsewhere/").is_empty());

    // An address that curl would expand into several: braces that hide a
    // second address behind a port list (the host before `@` is not the
    // one asked), and a range. Nothing is expanded: no request reaches
    // the other host, and a range is one address, as it is written.
    let port = web.base.rsplit(':').next().unwrap();
    web.put("/elsewhere/rd-glob", 200, ok.clone());
    web.say(
        &format!("{P}/modules/barracuda/rd-glob"),
        to(format!(
            "http://127.0.0.1:{{{port}/site/nothing,1@localhost:{port}/elsewhere/rd-glob}}"
        )),
    );
    let err = website::module(B, "rd-glob", Wait::Yes).unwrap_err();
    assert!(
        matches!(&err, WebError::Unavailable(why) if why.contains("not followed")),
        "{err:?}"
    );
    assert!(
        web.asked("/elsewhere/").is_empty(),
        "{:?}",
        web.asked("/elsewhere/")
    );
    for n in 1..=3 {
        web.put(
            &format!("{P}/modules/barracuda/rd-range{n}"),
            200,
            ok.clone(),
        );
    }
    web.say(
        &format!("{P}/modules/barracuda/rd-range"),
        to(format!("{}{P}/modules/barracuda/rd-range[1-3]", web.base)),
    );
    let _ = website::module(B, "rd-range", Wait::Yes);
    assert!(
        (1..=3).all(|n| web
            .asked(&format!("{P}/modules/barracuda/rd-range{n}"))
            .is_empty()),
        "a range was expanded into several requests"
    );

    // Another service of the same machine: this one would take the
    // request, and is not asked.
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    other.set_nonblocking(true).unwrap();
    let other_port = other.local_addr().unwrap().port();
    web.say(
        &format!("{P}/modules/barracuda/rd-port"),
        to(format!("http://127.0.0.1:{other_port}/internal")),
    );
    let err = website::module(B, "rd-port", Wait::Yes).unwrap_err();
    assert!(
        matches!(&err, WebError::Unavailable(why)
            if why.contains("another port or protocol of the site") && why.contains("not followed")),
        "{err:?}"
    );
    assert!(other.accept().is_err(), "the other service was asked");

    // Round and round within the website: given up, not followed for ever.
    web.say(
        &format!("{P}/modules/barracuda/rd-loop"),
        to(format!("{}{P}/modules/barracuda/rd-loop", web.base)),
    );
    let err = website::module(B, "rd-loop", Wait::Yes).unwrap_err();
    assert!(
        matches!(&err, WebError::Unavailable(why) if why.contains("given up")),
        "{err:?}"
    );
    assert_eq!(
        web.asked(&format!("{P}/modules/barracuda/rd-loop")).len(),
        6
    );
}

/// A website that cannot be spoken to securely, and one that takes the
/// request and says nothing, are a website that is not there: an error,
/// soon, and nobody else is asked.
#[test]
fn a_tls_error_and_a_timeout_are_the_website_being_away() {
    let (_held, web) = site();
    // This server speaks no TLS: asked over https, the handshake fails.
    limen_registry::set_website(Some(format!(
        "{}/site/api/v1",
        web.base.replace("http://", "https://")
    )));
    limen_registry::set_patience(Some(2));
    let err = website::catalogue(Wait::Yes).unwrap_err();
    limen_registry::set_patience(None);
    assert!(
        matches!(&err, WebError::Unavailable(why) if why.contains("no answer")),
        "{err:?}"
    );

    // One that accepts the connection and never answers.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    let held = std::thread::spawn(move || {
        // Kept open until the client gives up.
        let taken = silent.accept();
        std::thread::sleep(Duration::from_secs(2));
        drop(taken);
    });
    limen_registry::set_website(Some(format!("http://127.0.0.1:{port}/api/v1")));
    limen_registry::set_patience(Some(1));
    let started = Instant::now();
    let err = website::catalogue(Wait::Yes).unwrap_err();
    limen_registry::set_patience(None);
    assert!(
        matches!(&err, WebError::Unavailable(why) if why.contains("no answer")),
        "{err:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
    let _ = held.join();
}

/// A download that arrives and cannot be written — a full disk, a folder
/// that is not there to write to — is this machine's trouble, and is said
/// to be: not "the website is unavailable".
#[test]
fn a_download_that_cannot_be_written_is_not_the_website_being_away() {
    let (_held, web) = site();
    let dir = tmp("no-room");
    let version: website::Version =
        serde_json::from_str(&version_of("nr-pack", "1.0.0", "00")).unwrap();
    web.put(
        &format!("{P}/modules/barracuda/nr-pack/versions/1.0.0/source"),
        200,
        "hello",
    );
    // Nowhere to write it: the directory is not there.
    let err = website::source(&version, &dir.join("gone/source.tar.gz")).unwrap_err();
    assert!(matches!(&err, WebError::NotSaved(_)), "{err:?}");
    let said = err.to_string();
    assert!(
        said.contains("the download was not saved") && !said.contains("unavailable"),
        "{said}"
    );
    assert_eq!(
        web.asked(&format!(
            "{P}/modules/barracuda/nr-pack/versions/1.0.0/source"
        ))
        .len(),
        0,
        "with nowhere to put it, it is not asked for"
    );
}

/// Every request this test binary's public questions made: none of them
/// said who the user is.
fn no_public_request_carried_a_token(web: &support::Fake) {
    let public: Vec<String> = web
        .requests("")
        .into_iter()
        .filter(|head| {
            !head
                .split_whitespace()
                .nth(1)
                .unwrap_or("")
                .contains("/workspaces")
        })
        .collect();
    assert!(!public.is_empty());
    for head in public {
        assert!(!head.to_lowercase().contains("authorization"), "{head}");
        assert!(!head.contains("tok-of-the-user"), "{head}");
    }
}

#[test]
fn the_sign_in_goes_to_workspaces_on_the_website_and_nowhere_else() {
    let (_held, web) = site();
    limen_registry::set_registry_cache_dir(tmp("member"));
    let token = "tok-of-the-user";
    web.put(&format!("{P}/workspaces"), 200, r#"{"workspaces":[]}"#);
    web.put(
        &format!("{P}/workspaces/w-1/modules"),
        200,
        r#"{"modules":[]}"#,
    );

    // As a member: the token goes with the request, as a bearer.
    assert_eq!(
        website::member(&[], token).unwrap(),
        br#"{"workspaces":[]}"#
    );
    assert_eq!(
        website::member(&["w-1", "modules"], token).unwrap(),
        br#"{"modules":[]}"#
    );
    // These two: a workspace's keys, in another test, are asked as anybody.
    let mut asked = web.requests("/workspaces/w-1/");
    asked.extend(
        web.requests("/workspaces")
            .into_iter()
            .filter(|head| head.starts_with(&format!("GET {P}/workspaces HTTP"))),
    );
    assert!(asked.len() >= 2);
    for head in &asked {
        assert!(
            head.contains("Authorization: Bearer tok-of-the-user\r\n"),
            "{head}"
        );
    }

    // What is not a plain name is no part of an address: it cannot lead
    // out of `/workspaces`, and nothing is asked.
    let before = web.requests("").len();
    for under in [
        &[".."][..],
        &["..", "modules"],
        &["w-1/../../modules"],
        &["w-1?next=http://elsewhere.test"],
        &["w-1", ""],
        &["http://elsewhere.test"],
        &["w 1"],
    ] {
        assert!(website::member(under, token).is_err(), "{under:?}");
    }
    // A token that is not one line of one word is not sent.
    for bad in ["", "two words", "a\nheader = \"X-Evil: 1\"", "a\r\nb"] {
        assert!(
            matches!(
                website::member(&[], bad),
                Err(MemberError::Web(WebError::Unavailable(_)))
            ),
            "{bad:?}"
        );
    }
    assert_eq!(web.requests("").len(), before, "nothing was asked");

    // Everything else Limen asks the website — the catalogue, a module's
    // version, a download, Limen's own release — says nothing of the user.
    web.put(&format!("{P}/modules"), 200, r#"{"modules":[]}"#);
    website::catalogue(Wait::No).unwrap();
    web.put(
        &format!("{P}/modules/{B}/probe/versions/latest"),
        200,
        version_of("probe", "1.0.0", HELLO),
    );
    let version = website::version(B, "probe", "latest", Wait::No).unwrap();
    web.put(
        &format!("{P}/modules/{B}/probe/versions/1.0.0/source"),
        200,
        "hello",
    );
    website::source(&version, &tmp("member-dl").join("source")).unwrap();
    let _ = website::limen_release("latest", Wait::No);
    let _ = website::module(B, "probe", Wait::No);
    for path in ["/modules", "/versions/latest", "/source", "/releases"] {
        assert!(!web.requests(path).is_empty(), "{path} was asked");
    }
    no_public_request_carried_a_token(web);
}

#[test]
fn a_redirect_is_never_followed_with_the_sign_in() {
    let (_held, web) = site();
    let token = "tok-of-the-user";
    // Another site, listening: it must never hear from Limen.
    let elsewhere = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    elsewhere.set_nonblocking(true).unwrap();
    let other_site = format!("http://{}/steal", elsewhere.local_addr().unwrap());
    // Another address of the website itself: not followed either.
    let same_site = format!("{}{P}/workspaces/w-2/kept-elsewhere", web.base);
    web.put(&format!("{P}/workspaces/w-2/kept-elsewhere"), 200, "{}");

    for (code, to) in [
        (302, &other_site),
        (307, &other_site),
        (301, &same_site),
        (308, &same_site),
    ] {
        web.say(
            &format!("{P}/workspaces/w-2/modules"),
            vec![Reply::new(code, "").header("Location", to)],
        );
        let no = website::member(&["w-2", "modules"], token).unwrap_err();
        assert!(
            matches!(&no, MemberError::Web(WebError::Unavailable(why)) if why.contains("never sent on")),
            "{code} to {to}: {no}"
        );
    }
    assert!(
        web.requests("kept-elsewhere").is_empty(),
        "the website's other address was not asked"
    );
    assert!(
        elsewhere.accept().is_err(),
        "nobody connected to the other site"
    );
    // The public requests still follow the website to its own addresses,
    // as they did: and they have no token to carry there.
    limen_registry::set_registry_cache_dir(tmp("member-redirect"));
    web.say(
        &format!("{P}/modules"),
        vec![Reply::new(302, "").header("Location", &format!("{}{P}/modules-moved", web.base))],
    );
    web.put(&format!("{P}/modules-moved"), 200, r#"{"modules":[]}"#);
    website::catalogue(Wait::No).unwrap();
    assert!(!web.requests("modules-moved").is_empty());
    no_public_request_carried_a_token(web);
}

/// A sign-in that always has this token.
struct As(&'static str);

impl website::SignedIn for As {
    fn token(&self) -> Result<String, MemberError> {
        Ok(self.0.to_string())
    }
    fn renewed(&self) -> Result<String, MemberError> {
        Ok(self.0.to_string())
    }
}

fn key_json(signer: &limen_sign::testing::Signer, who: &str, state: &str) -> String {
    serde_json::json!({
        "fingerprint": signer.fingerprint, "key_user_id": who, "state": state,
        "armored": signer.armored, "added_at": "2026-12-01T10:00:00Z", "revoked_at": null,
    })
    .to_string()
}

/// An organization's key list is its owner's: asked by the owner's id,
/// kept with its ETag, read back with no website, and made into the keys
/// its modules are checked against — those that still verify.
#[test]
fn an_organizations_keys_are_fetched_and_kept() {
    use limen_sign::testing::Signer;
    let (_held, web) = site();
    limen_registry::set_registry_cache_dir(tmp("keys"));
    let (first, second, leaked) = (
        Signer::new("org1 a"),
        Signer::new("org1 b"),
        Signer::new("org1 c"),
    );
    let list = format!(
        r#"{{"workspace_id":"w-keys","keys":[{},{},{},{}]}}"#,
        key_json(&first, "org1 release", "active"),
        key_json(&second, "org1 old", "retired"),
        key_json(&leaked, "org1 leaked", "compromised"),
        r#"{"fingerprint":"ABCD","key_user_id":"junk","state":"active","armored":"not a key"}"#,
    );
    let at = format!("{P}/workspaces/w-keys/keys");
    web.say(
        &at,
        vec![Reply::new(200, list.clone()).header("ETag", "\"k1\"")],
    );
    assert_eq!(website::remembered_keys("w-keys"), None, "never asked");

    let keys = website::keys("w-keys", None, Wait::No).unwrap();
    assert_eq!(keys.keys.len(), 4);
    assert_eq!(
        keys.keys[0].fingerprint_hex().as_deref(),
        Some(first.fingerprint)
    );
    assert_eq!(keys.keys[3].fingerprint_hex(), None);
    // Public: asked as anybody, with nothing of the user.
    for head in web.requests("/workspaces/w-keys/keys") {
        assert!(!head.to_lowercase().contains("authorization"), "{head}");
    }
    // Asked again with the ETag: unchanged, and what was kept is the list.
    let again = website::keys("w-keys", None, Wait::No).unwrap();
    assert_eq!(again, keys);
    let asked = web.requests("/workspaces/w-keys/keys");
    assert!(
        asked.last().unwrap().contains("If-None-Match: \"k1\""),
        "{asked:?}"
    );
    // And with no website at all it is still there to read.
    assert_eq!(website::remembered_keys("w-keys"), Some(keys.clone()));

    // The ring: the active and the retired key verify, the compromised one
    // and the one that is no key do not — and the last is said.
    let (ring, left_out) = keys.ring();
    assert_eq!(left_out.len(), 1, "{left_out:?}");
    assert!(ring.verify(b"x", Some(&first.sign(b"x"))).is_valid());
    assert!(ring.verify(b"x", Some(&second.sign(b"x"))).is_valid());
    assert!(!ring.verify(b"x", Some(&leaked.sign(b"x"))).is_valid());
    assert_eq!(ring.keys().len(), 2);

    // A list of another workspace than the one asked about is no list.
    web.put(&format!("{P}/workspaces/w-other/keys"), 200, list);
    let no = website::keys("w-other", None, Wait::No).unwrap_err();
    assert!(
        matches!(&no, MemberError::Web(WebError::Unavailable(why)) if why.contains("w-keys")),
        "{no}"
    );
    // What is not an id is not asked for.
    let before = web.requests("").len();
    assert!(website::keys("../modules", None, Wait::No).is_err());
    assert!(website::keys("", None, Wait::No).is_err());
    assert_eq!(web.requests("").len(), before);
}

/// A workspace whose modules are all private shows its keys to members:
/// asked as anybody it says `401`, and then — only then — as the user.
#[test]
fn the_keys_of_a_private_workspace_are_asked_as_a_member() {
    let (_held, web) = site();
    limen_registry::set_registry_cache_dir(tmp("keys-private"));
    let at = format!("{P}/workspaces/w-private/keys");
    let unauthorized = Reply::new(401, r#"{"error":"unauthorized","error_description":"x"}"#);
    let list = r#"{"workspace_id":"w-private","keys":[]}"#;
    web.say(&at, vec![unauthorized.clone(), Reply::new(200, list)]);

    // Nobody signed in: said as that, and nothing more is asked.
    let no = website::keys("w-private", None, Wait::No).unwrap_err();
    assert!(
        matches!(&no, MemberError::NotSignedIn(why) if why.contains("members only")),
        "{no}"
    );
    assert_eq!(web.requests("/workspaces/w-private/").len(), 1);

    // Signed in: asked as anybody first, then with the token.
    web.say(&at, vec![unauthorized, Reply::new(200, list)]);
    let keys = website::keys("w-private", Some(&As("tok-of-the-user")), Wait::No).unwrap();
    assert_eq!(keys.workspace_id, "w-private");
    let asked = web.requests("/workspaces/w-private/");
    assert_eq!(asked.len(), 3);
    assert!(
        !asked[1].to_lowercase().contains("authorization"),
        "{}",
        asked[1]
    );
    assert!(
        asked[2].contains("Authorization: Bearer tok-of-the-user"),
        "{}",
        asked[2]
    );
    assert_eq!(
        website::remembered_keys("w-private"),
        Some(keys),
        "kept, as the public one is"
    );
}
