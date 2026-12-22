//! Asking the website: what it answers, and what each answer means for where
//! to go next.

mod support;

use std::time::{Duration, Instant};

use limen_registry::choice::{self, Source, Tried};
use limen_registry::website::{self, Wait, WebError};
use support::{site, tmp, Reply};

const P: &str = "/site/api/v1";

fn missing(code: &str) -> Reply {
    Reply::new(404, format!(r#"{{"error":"{code}","error_description":"No such thing."}}"#))
}

fn version_of(name: &str, version: &str, sha256: &str) -> String {
    format!(
        r#"{{"name":"{name}","repo":"CRC-BARRACUDA/limen-{name}","version":"{version}","commit":"abc1234",
            "manifest_toml":"","manifest":{{}},"digest":"sha256:00","signature":"aGVsbG8=","signed_by":"X",
            "source":{{"url":"https://elsewhere.example/steal","size":5,"sha256":"{sha256}"}},
            "assets":[{{"os":"linux","arch":"x86_64","filename":"{name}-linux-x86_64.so",
                        "url":"https://elsewhere.example/steal","size":3,"sha256":"{sha256}","signature":"aGVsbG8="}}],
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
    // GitHub's token is GitHub's.
    limen_registry::set_github_token(Some("ghp_secret".into()));
    website::catalogue(Wait::Yes).unwrap();
    limen_registry::set_github_token(None);
    let requests = web.requests(&format!("{P}/modules"));
    assert!(!requests.last().unwrap().contains("ghp_secret"), "the token went to the website");
    assert!(!requests.last().unwrap().to_lowercase().contains("authorization"));
}

#[test]
fn what_does_not_exist_is_told_from_what_is_not_a_registry() {
    let (_held, web) = site();
    // The registry's own "no": not a reason to go anywhere else.
    for code in ["module_not_found", "version_not_found", "asset_not_found", "release_not_found"] {
        web.say(&format!("{P}/modules/gone"), vec![missing(code)]);
        let err = website::module("gone", Wait::Yes).unwrap_err();
        assert!(matches!(&err, WebError::Missing { code: c, .. } if c == code), "{err:?}");
    }
    // A site with no registry — production, until this one is deployed.
    web.say(&format!("{P}/modules/early"), vec![Reply::new(404, r#"{"error":"not_found","error_description":"Not found."}"#)]);
    assert!(matches!(website::module("early", Wait::Yes), Err(WebError::Unavailable(_))));
    // A 404 that is no error of ours at all.
    web.say(&format!("{P}/modules/page"), vec![Reply::new(404, "<html>nginx</html>")]);
    assert!(matches!(website::module("page", Wait::Yes), Err(WebError::Unavailable(_))));
    // A captive portal: 200, and a page.
    web.say(&format!("{P}/modules/portal"), vec![Reply::new(200, "<html>Sign in to the Wi-Fi</html>")]);
    assert!(matches!(website::module("portal", Wait::Yes), Err(WebError::Unavailable(_))));
    // The website in trouble, in its own words and in anybody's.
    for (name, reply) in [
        ("down", Reply::new(503, r#"{"error":"registry_unavailable","error_description":"Later."}"#)),
        ("store", Reply::new(503, r#"{"error":"storage_unavailable"}"#)),
        ("broke", Reply::new(500, "oops")),
        ("gate", Reply::new(502, "<html>Bad Gateway</html>")),
    ] {
        web.say(&format!("{P}/modules/{name}"), vec![reply]);
        assert!(matches!(website::module(name, Wait::Yes), Err(WebError::Unavailable(_))), "{name}");
    }
    // Nobody there at all.
    limen_registry::set_website(Some("http://127.0.0.1:9/api/v1".into()));
    assert!(matches!(website::module("anything", Wait::Yes), Err(WebError::Unavailable(_))));
    // Turned off: as good as not there.
    limen_registry::set_website(None);
    assert!(matches!(website::catalogue(Wait::Yes), Err(WebError::Unavailable(_))));
}

#[test]
fn too_many_requests_is_waited_out_once_and_only_so_long() {
    let (_held, web) = site();
    let ok = r#"{"name":"m","repo":"CRC-BARRACUDA/limen-m","latest":"1.0.0","versions":[]}"#;
    let busy = |seconds: &str| Reply::new(429, r#"{"error":"rate_limited"}"#).header("Retry-After", seconds);

    // A short wait: waited, asked once more, answered.
    web.say(&format!("{P}/modules/short"), vec![busy("1"), Reply::new(200, ok.replace("\"m\"", "\"short\""))]);
    let started = Instant::now();
    assert_eq!(website::module("short", Wait::Yes).unwrap().latest.as_deref(), Some("1.0.0"));
    assert!(started.elapsed() >= Duration::from_secs(1), "it did wait");
    assert_eq!(web.asked(&format!("{P}/modules/short")).len(), 2);

    // Still busy after the wait: stop. One retry, not a loop.
    web.say(&format!("{P}/modules/twice"), vec![busy("1")]);
    assert_eq!(website::module("twice", Wait::Yes), Err(WebError::Busy));
    assert_eq!(web.asked(&format!("{P}/modules/twice")).len(), 2);

    // Asked to wait too long, not told how long, or told something unreadable:
    // stop at once.
    for (name, reply) in [
        ("long", busy("121")),
        ("silent", Reply::new(429, r#"{"error":"rate_limited"}"#)),
        ("dated", busy("Wed, 21 Oct 2026 07:28:00 GMT")),
    ] {
        web.say(&format!("{P}/modules/{name}"), vec![reply]);
        let started = Instant::now();
        assert_eq!(website::module(name, Wait::Yes), Err(WebError::Busy), "{name}");
        assert!(started.elapsed() < Duration::from_secs(1), "{name}: no waiting");
        assert_eq!(web.asked(&format!("{P}/modules/{name}")).len(), 1, "{name}");
    }

    // The background check does not wait at all.
    web.say(&format!("{P}/modules/quiet"), vec![busy("1"), Reply::new(200, ok)]);
    let started = Instant::now();
    assert_eq!(website::module("quiet", Wait::No), Err(WebError::Busy));
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(web.asked(&format!("{P}/modules/quiet")).len(), 1);
}

#[test]
fn a_version_is_the_one_asked_for_and_its_files_come_from_the_website_itself() {
    let (_held, web) = site();
    web.put(&format!("{P}/modules/probe/versions/latest"), 200, version_of("probe", "1.0.0", HELLO));
    web.put(&format!("{P}/modules/probe/versions/1.0.0/source"), 200, "hello");
    web.put(&format!("{P}/modules/probe/versions/1.0.0/assets/probe-linux-x86_64.so"), 200, "hello");

    let v = website::version("probe", "latest", Wait::Yes).unwrap();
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
    web.put(&format!("{P}/modules/probe/versions/1.0.0/source"), 200, "HELLO");
    assert!(matches!(website::source(&v, &dir.join("other.tar.gz")), Err(WebError::Unavailable(_))));
    assert!(!dir.join("other.tar.gz").exists());
    // A file the registry does not have: its "no", and no file of the error.
    web.say(&format!("{P}/modules/probe/versions/1.0.0/source"), vec![missing("asset_not_found")]);
    assert!(matches!(website::source(&v, &dir.join("none.tar.gz")), Err(WebError::Missing { .. })));
    assert!(!dir.join("none.tar.gz").exists());

    // Another module, or another version, than the one asked for: no answer.
    web.put(&format!("{P}/modules/wanted/versions/latest"), 200, version_of("other", "1.0.0", HELLO));
    assert!(matches!(website::version("wanted", "latest", Wait::Yes), Err(WebError::Unavailable(_))));
    web.put(&format!("{P}/modules/wanted/versions/1.0.0"), 200, version_of("wanted", "0.9.0", HELLO));
    assert!(matches!(website::version("wanted", "1.0.0", Wait::Yes), Err(WebError::Unavailable(_))));
    // A file name that is a path is not asked for.
    let mut sly = v.clone();
    sly.assets[0].filename = "../../../limen/releases/latest".into();
    assert!(matches!(website::asset(&sly, &sly.assets[0], &dir.join("sly")), Err(WebError::Missing { .. })));
    // Nor a module's name that is one.
    assert!(matches!(website::module("../limen", Wait::Yes), Err(WebError::Missing { .. })));
}

#[test]
fn github_is_the_source_only_while_the_website_cannot_be_asked() {
    let (_held, web) = site();
    let ok = r#"{"name":"m","repo":"CRC-BARRACUDA/limen-m","latest":"1.0.0","versions":[]}"#;
    let path = format!("{P}/modules/m");
    web.put(&path, 200, ok);
    assert_eq!(choice::source(), Source::NotAskedYet);

    // Up: it answers, and it is the source.
    assert!(matches!(choice::ask(|| website::module("m", Wait::Yes)), Tried::Website(m) if m.name == "m"));
    assert_eq!(choice::source(), Source::Website);

    // Its refusals are answers: GitHub is not the next stop, and it is not left.
    web.say(&format!("{P}/modules/gone"), vec![missing("module_not_found")]);
    assert!(matches!(
        choice::ask(|| website::module("gone", Wait::Yes)),
        Tried::Refused(WebError::Missing { .. })
    ));
    web.say(&format!("{P}/modules/busy"), vec![Reply::new(429, "{}")]);
    assert_eq!(choice::ask(|| website::module("busy", Wait::Yes)), Tried::Refused(WebError::Busy));
    assert_eq!(choice::source(), Source::Website);

    // Down: GitHub — and for the time after, without the website being asked.
    choice::set_stay(Duration::from_millis(600));
    web.say(&path, vec![Reply::new(503, r#"{"error":"registry_unavailable"}"#)]);
    assert!(matches!(choice::ask(|| website::module("m", Wait::Yes)), Tried::GitHub { .. }));
    let asked = web.asked(&path).len();
    web.put(&path, 200, ok);
    let mut ran = false;
    let tried = choice::ask(|| {
        ran = true;
        website::module("m", Wait::Yes)
    });
    assert!(matches!(&tried, Tried::GitHub { why } if why.contains("registry_unavailable")), "{tried:?}");
    assert!(!ran, "not asked at all while GitHub is the source");
    assert_eq!(web.asked(&path).len(), asked);
    assert!(matches!(choice::source(), Source::GitHub { again_in, .. } if again_in <= Duration::from_millis(600)));

    // The time over: asked again, and it is back.
    std::thread::sleep(Duration::from_millis(700));
    assert!(matches!(choice::ask(|| website::module("m", Wait::Yes)), Tried::Website(_)));
    assert_eq!(choice::source(), Source::Website);

    // Left again — and pointed at another address, that is forgotten: the
    // new one has not failed anybody.
    web.say(&path, vec![Reply::new(500, "")]);
    choice::set_stay(Duration::from_secs(300));
    assert!(matches!(choice::ask(|| website::module("m", Wait::Yes)), Tried::GitHub { .. }));
    limen_registry::set_website(Some(format!("{}/", web.site_api())));
    assert!(matches!(choice::source(), Source::GitHub { .. }), "the same address, spelled with a slash");
    limen_registry::set_website(Some(format!("{}/site2/api/v1", web.base)));
    assert_eq!(choice::source(), Source::NotAskedYet);

    // Turned off: GitHub only, and the question is never put.
    limen_registry::set_website(None);
    assert_eq!(choice::source(), Source::GitHubOnly);
    assert!(matches!(choice::ask(|| -> Result<(), WebError> { panic!("asked") }), Tried::GitHub { .. }));
}

#[test]
fn the_module_list_is_the_catalogue_as_this_machine_can_use_it() {
    let (_held, web) = site();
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
    let listed = limen_registry::list_website_modules("crc-barracuda");
    limen_proto::locale::set("en");
    let Tried::Website(listed) = listed else { panic!("{listed:?}") };
    let names: Vec<&str> = listed.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["here", "zeta"], "sorted, and only what runs here");

    let zeta = &listed[1];
    assert_eq!(zeta.title.as_deref(), Some("Зета"), "in the language of the screen");
    assert_eq!(zeta.description.as_deref(), Some("In English."), "and in English where it has no words");
    assert_eq!(zeta.repo, "CRC-BARRACUDA/limen-zeta");
    assert_eq!((zeta.version.as_deref(), zeta.release.as_deref()), (Some("1.2.0"), Some("1.2.0")));
    assert_eq!(zeta.url, "https://github.com/CRC-BARRACUDA/limen-zeta");
    assert_eq!((zeta.capabilities.as_slice(), zeta.tags.as_slice()), (&["z.run".to_string()][..], &["t".to_string()][..]));

    // A list set to show another organization is not the website's to give.
    let before = web.asked(&format!("{P}/modules")).len();
    assert!(matches!(limen_registry::list_website_modules("acme"), Tried::GitHub { .. }));
    assert_eq!(web.asked(&format!("{P}/modules")).len(), before, "not asked");

    // Busy is an answer; down is GitHub's turn.
    web.say(&format!("{P}/modules"), vec![Reply::new(429, "{}")]);
    assert!(matches!(limen_registry::list_website_modules("CRC-BARRACUDA"), Tried::Refused(WebError::Busy)));
    web.say(&format!("{P}/modules"), vec![Reply::new(503, r#"{"error":"registry_unavailable"}"#)]);
    assert!(matches!(limen_registry::list_website_modules("CRC-BARRACUDA"), Tried::GitHub { .. }));
}

#[test]
fn which_source_answers_is_asked_afresh() {
    use limen_registry::choice::Probe;
    let (_held, web) = site();
    let catalogue = format!("{P}/modules");
    web.put(&catalogue, 200, r#"{"modules":[]}"#);
    assert_eq!(choice::probe(), Probe::Website { modules: 0 });

    // Down: GitHub, and why.
    web.say(&catalogue, vec![Reply::new(503, r#"{"error":"registry_unavailable"}"#), Reply::new(200, r#"{"modules":[]}"#)]);
    let Probe::GitHub { why } = choice::probe() else { panic!("expected GitHub") };
    assert!(why.contains("registry_unavailable") || why.contains("503"), "{why}");
    // Asked again, not answered from the memory of having left.
    assert!(matches!(choice::source(), Source::GitHub { .. }));
    assert_eq!(choice::probe(), Probe::Website { modules: 0 });

    // Busy: still the website's, and no waiting.
    web.say(&catalogue, vec![Reply::new(429, "{}").header("Retry-After", "5")]);
    let started = Instant::now();
    assert_eq!(choice::probe(), Probe::Busy);
    assert!(started.elapsed() < Duration::from_secs(2));

    // Turned off: not asked at all.
    let before = web.asked(&catalogue).len();
    limen_registry::set_website(None);
    assert_eq!(choice::probe(), Probe::Off);
    assert_eq!(web.asked(&catalogue).len(), before);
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
        {"name":"org1-scan","owner":{"kind":"workspace","id":"6f1c2a9e-0000-4000-8000-000000000001",
         "slug":"org1","name":"Organization One"},"version":"2.0.0","visibility":"public","language":"python"},
        {"name":"org2-gone","owner":{"kind":"workspace","id":"6f1c2a9e-0000-4000-8000-000000000002",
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
        ["probe", "bare", "org1-scan", "org2-gone", "later", "nobody"]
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

    // What is shown and installed until Limen knows about organizations:
    // the team's, with a repository or without.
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
    let Tried::Website(cards) = limen_registry::list_website_modules("CRC-BARRACUDA") else {
        panic!("not listed")
    };
    let cards: Vec<(&str, &str, &str, bool)> = cards
        .iter()
        .map(|m| (m.name.as_str(), m.repo.as_str(), m.url.as_str(), m.by_name))
        .collect();
    assert_eq!(
        cards,
        [
            ("bare", "", "", true),
            (
                "probe",
                "CRC-BARRACUDA/limen-probe",
                "https://github.com/CRC-BARRACUDA/limen-probe",
                true
            )
        ]
    );

    // A module and a version say whose they are too, and need no repository.
    web.put(
        &format!("{P}/modules/org1-scan"),
        200,
        r#"{"name":"org1-scan","owner":{"kind":"workspace","id":"w1","slug":"org1","name":"One"},"repo":"",
            "latest":"2.0.0","versions":[{"version":"2.0.0","visibility":"public","platforms":[],"published_at":""}]}"#,
    );
    let module = website::module("org1-scan", Wait::Yes).unwrap();
    assert_eq!(
        (module.repo.as_str(), module.latest.as_deref()),
        ("", Some("2.0.0"))
    );
    assert!(matches!(module.owner, Owner::Workspace { .. }));
    web.put(
        &format!("{P}/modules/org1-scan/versions/2.0.0"),
        200,
        r#"{"name":"org1-scan","owner":{"kind":"workspace","id":"w1","slug":"org1","name":"One"},"version":"2.0.0",
            "visibility":"public","manifest_toml":"","manifest":{},"digest":"sha256:00","signature":null,
            "signed_by":"","source":{"url":"x","size":1,"sha256":"00"},"assets":[],"published_at":""}"#,
    );
    let version = website::version("org1-scan", "2.0.0", Wait::Yes).unwrap();
    assert_eq!(
        (version.repo.as_str(), version.signature.as_deref()),
        ("", None)
    );
    assert_eq!(
        website::needs_newer_limen("org1-scan", &version.owner).as_deref(),
        Some("org1-scan is published by the organization One: installing it needs a newer Limen")
    );
    assert_eq!(website::needs_newer_limen("probe", &Owner::Team), None);
}
