// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! Uploads to Modrinth, CurseForge and Hangar against made-up stores, and the README table.
mod common;

use common::*;
use serde_json::{json, Value};
use versionloom::config::Config;
use versionloom::github::Repo;
use versionloom::model::{embed, extract, ReleaseInfo};
use versionloom::upload::{self, Action, Http, Unit};
use versionloom::{table, Result};

const STORES: &str = r#"
[upload.modrinth]
project = "example"
[[upload.modrinth.dependency]]
project = "fabric-api"
targets = ["fabric"]

[upload.curseforge]
project = 123456

[upload.hangar]
project = "Example"

[table]
"#;

fn cfg() -> Config {
    config_with(STORES).unwrap()
}

fn add(gh: &mut FakeGitHub, info: &ReleaseInfo) {
    let files: Vec<(String, Vec<u8>)> = info.files().into_iter().map(|f| (f.name.clone(), jar(&[("x", f.name.as_bytes())]))).collect();
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
    gh.add_release(&info.tag, &info.tag, &embed(&format!("Notes for {}.", info.tag), info), &refs, false);
}

/// Answers like the stores do, and keeps every request.
#[derive(Default)]
struct FakeStores {
    sent: Vec<(String, String, String)>,
    next: u64,
    refuse: bool,
}

impl Http for FakeStores {
    fn send(&mut self, method: &str, url: &str, headers: &[(String, String)], body: Option<(String, Vec<u8>)>) -> Result<Vec<u8>> {
        let text = body.map(|(_, b)| String::from_utf8_lossy(&b).to_string()).unwrap_or_default();
        let auth = headers.iter().find(|(k, _)| k == "Authorization" || k == "X-Api-Token").map(|(_, v)| v.clone()).unwrap_or_default();
        self.sent.push((format!("{method} {url} [{auth}]"), text, String::new()));
        if self.refuse && method == "POST" {
            return Err(versionloom::Error::Http { url: url.into(), status: Some(401), message: "bad token".into() });
        }
        self.next += 1;
        let answer = if url.ends_with("/project/example") {
            json!({"id": "PROJ"})
        } else if url.ends_with("/project/fabric-api") {
            json!({"id": "P7dR8mSH"})
        } else if url.ends_with("/v2/version") {
            json!({"id": format!("mr{}", self.next)})
        } else if url.contains("/version/") {
            return Ok(vec![]);
        } else if url.ends_with("/api/game/version-types") {
            json!([{"id": 1, "slug": "minecraft-1-21"}, {"id": 2, "slug": "java"}, {"id": 68441, "slug": "modloader"}])
        } else if url.ends_with("/api/game/versions") {
            json!([
                {"id": 11, "gameVersionTypeID": 1, "name": "1.21"},
                {"id": 12, "gameVersionTypeID": 1, "name": "1.21.1"},
                {"id": 13, "gameVersionTypeID": 1, "name": "1.21.2"},
                {"id": 14, "gameVersionTypeID": 1, "name": "1.21.3"},
                {"id": 99, "gameVersionTypeID": 2, "name": "1.21.2"},
                {"id": 7499, "gameVersionTypeID": 68441, "name": "Fabric"}
            ])
        } else if url.ends_with("/upload-file") {
            json!({"id": 500 + self.next})
        } else if url.contains("/authenticate?apiKey=") {
            json!({"token": "jwt-1", "expiresIn": 3600})
        } else if url.ends_with("/projects/Example/upload") {
            json!({"url": "https://hangar.papermc.io/x/Example/versions/1"})
        } else {
            panic!("unexpected request {method} {url}")
        };
        Ok(serde_json::to_vec(&answer).unwrap())
    }
}

fn plan(c: &Config, gh: &mut FakeGitHub) -> Vec<Unit> {
    let raw = gh.releases(false).unwrap();
    upload::plan(c, &raw, "1.1.0", false).unwrap()
}

fn all_tokens(_: &str) -> Option<String> {
    Some("secret".into())
}

fn run(c: &Config, gh: &mut FakeGitHub, stores: &mut FakeStores, token: &dyn Fn(&str) -> Option<String>) -> (upload::Outcome, Vec<String>) {
    let units = plan(c, gh);
    let raw = gh.releases(false).unwrap();
    let mut lines = Vec::new();
    let outcome = upload::run(&units, gh, &raw, token, stores, &mut |l| lines.push(l.to_string())).unwrap();
    (outcome, lines)
}

fn summary(units: &[Unit]) -> Vec<String> {
    units
        .iter()
        .map(|u| {
            let a = match &u.action {
                Action::Upload => "upload",
                Action::Relist => "relist",
                Action::Done => "done",
                Action::Skip(_) => "skip",
            };
            format!("{} {} {} [{}] {a}", u.key, u.home, u.version_number, u.game_versions.join(" "))
        })
        .collect()
}

fn example() -> (Config, FakeGitHub) {
    let c = cfg();
    let mut gh = FakeGitHub::new();
    add(&mut gh, &release_with(&["1.20.6"], Rel { plugin: "1.0.0", ..Default::default() }));
    add(&mut gh, &release(&["1.21", "1.21.1"]));
    add(&mut gh, &release(&["1.21.2"]));
    (c, gh)
}

#[test]
fn each_store_gets_what_it_can_hold() {
    let (c, mut gh) = example();
    assert_eq!(
        summary(&plan(&c, &mut gh)),
        [
            "modrinth/paper v1.1.0-mc1.21.2 1.1.0-paper [1.21 1.21.1 1.21.2] upload",
            "modrinth/fabric v1.1.0-mc1.21 1.1.0+mc1.21-fabric [1.21 1.21.1] upload",
            "modrinth/fabric v1.1.0-mc1.21.2 1.1.0+mc1.21.2-fabric [1.21.2] upload",
            "curseforge/fabric v1.1.0-mc1.21 1.1.0+mc1.21 [1.21 1.21.1] upload",
            "curseforge/fabric v1.1.0-mc1.21.2 1.1.0+mc1.21.2 [1.21.2] upload",
            "hangar/paper v1.1.0-mc1.21.2 1.1.0 [1.21 1.21.1 1.21.2] upload",
        ]
    );
    let all = upload::plan(&c, &gh.releases(false).unwrap(), "1.1.0", true).unwrap();
    assert_eq!(all.len(), 10, "the 1.0.0 release adds one jar for each store and target");
}

#[test]
fn uploads_are_sent_once_and_recorded() {
    let (c, mut gh) = example();
    let mut stores = FakeStores::default();
    let (outcome, lines) = run(&c, &mut gh, &mut stores, &all_tokens);
    assert_eq!(outcome.sent, 6, "{lines:?}");
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);

    let posts: Vec<&(String, String, String)> = stores.sent.iter().filter(|(r, _, _)| r.starts_with("POST") && !r.contains("authenticate")).collect();
    assert_eq!(posts.len(), 6);
    // Modrinth: the project and the dependency by id, the paper jar listed for every version.
    let paper = posts.iter().find(|(r, b, _)| r.contains("/v2/version") && b.contains("paper-mc1.21.2.jar")).unwrap();
    assert!(paper.1.contains(r#""game_versions":["1.21","1.21.1","1.21.2"]"#), "{}", paper.1);
    assert!(paper.1.contains(r#""project_id":"PROJ""#));
    assert!(paper.1.contains(r#""dependencies":[]"#));
    assert!(paper.1.contains("Notes for v1.1.0-mc1.21.2."));
    assert!(!paper.1.contains("<!-- versionloom"), "the hidden info is not part of the changelog");
    assert!(paper.0.contains("[secret]"));
    let fabric = posts.iter().find(|(r, b, _)| r.contains("/v2/version") && b.contains("fabric-mc1.21-1.21.1")).unwrap();
    assert!(fabric.1.contains(r#""dependencies":[{"project_id":"P7dR8mSH","dependency_type":"required"}]"#), "{}", fabric.1);
    // CurseForge: versions and the loader by number; a Java version with the same name is not taken.
    let cf = posts.iter().find(|(r, b, _)| r.contains("/api/projects/123456/upload-file") && b.contains("fabric-mc1.21-1.21.1")).unwrap();
    assert!(cf.1.contains(r#""gameVersions":[11,12,7499]"#), "{}", cf.1);
    // Hangar: signed in with the key, then the JWT on the upload.
    assert!(stores.sent.iter().any(|(r, _, _)| r.starts_with("POST https://hangar.papermc.io/api/v1/authenticate?apiKey=secret")));
    let hangar = posts.iter().find(|(r, _, _)| r.contains("/projects/Example/upload")).unwrap();
    assert!(hangar.0.contains("[jwt-1]"));
    assert!(hangar.1.contains(r#""platformDependencies":{"PAPER":["1.21","1.21.1","1.21.2"]}"#), "{}", hangar.1);

    // The records are in the releases; the next run has nothing to send and the notes read the same.
    let info = extract(gh.by_tag("v1.1.0-mc1.21.2")["body"].as_str()).unwrap();
    assert_eq!(info.uploads.keys().cloned().collect::<Vec<_>>(), ["curseforge/fabric", "hangar/paper", "modrinth/fabric", "modrinth/paper"]);
    assert!(gh.by_tag("v1.1.0-mc1.21.2")["body"].as_str().unwrap().starts_with("Notes for v1.1.0-mc1.21.2.\n\n<!-- versionloom "));
    assert!(plan(&c, &mut gh).iter().all(|u| u.action == Action::Done));
    let before = stores.sent.len();
    let (again, _) = run(&c, &mut gh, &mut stores, &all_tokens);
    assert_eq!((again.sent, stores.sent.len()), (0, before));
}

#[test]
fn a_new_version_relists_the_shared_jar_where_it_can() {
    let (c, mut gh) = example();
    let mut stores = FakeStores::default();
    run(&c, &mut gh, &mut stores, &all_tokens);
    add(&mut gh, &release(&["1.21.3"]));
    let units = plan(&c, &mut gh);
    assert_eq!(
        summary(&units).into_iter().filter(|l| !l.ends_with("done")).collect::<Vec<_>>(),
        [
            "modrinth/paper v1.1.0-mc1.21.3 1.1.0-paper [1.21 1.21.1 1.21.2 1.21.3] relist",
            "modrinth/fabric v1.1.0-mc1.21.3 1.1.0+mc1.21.3-fabric [1.21.3] upload",
            "curseforge/fabric v1.1.0-mc1.21.3 1.1.0+mc1.21.3 [1.21.3] upload",
            "hangar/paper v1.1.0-mc1.21.3 1.1.0 [1.21 1.21.1 1.21.2 1.21.3] skip",
        ]
    );
    let (outcome, _) = run(&c, &mut gh, &mut stores, &all_tokens);
    assert_eq!(outcome.sent, 3);
    let patch = stores.sent.iter().find(|(r, _, _)| r.starts_with("PATCH")).unwrap();
    assert!(patch.0.contains("/v2/version/mr"));
    assert_eq!(patch.1, r#"{"game_versions":["1.21","1.21.1","1.21.2","1.21.3"]}"#);
    // The relisted record moved to the newest release; nothing is pending afterwards except the
    // Hangar note, which is not work.
    assert!(plan(&c, &mut gh).iter().all(|u| !u.pending()));
}

#[test]
fn missing_tokens_and_refusals_are_reported() {
    let (c, mut gh) = example();
    let mut stores = FakeStores::default();
    let (outcome, lines) = run(&c, &mut gh, &mut stores, &|p| (p == "modrinth").then(|| "secret".to_string()));
    assert_eq!(outcome.sent, 3);
    assert_eq!(outcome.problems.len(), 2);
    assert!(lines.iter().any(|l| l.contains("no CURSEFORGE_TOKEN secret")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("no HANGAR_TOKEN secret")));

    let (c, mut gh) = example();
    let mut stores = FakeStores { refuse: true, ..Default::default() };
    let (outcome, lines) = run(&c, &mut gh, &mut stores, &all_tokens);
    assert_eq!(outcome.sent, 0);
    // One refusal per store, then that store is left alone.
    assert_eq!(stores.sent.iter().filter(|(r, _, _)| r.starts_with("POST")).count(), 3, "{lines:?}");
    assert!(gh.log.is_empty(), "nothing is recorded when nothing was sent");
}

#[test]
fn velocity_plugins_need_their_versions_for_hangar() {
    let extra = "[[target]]\nid = \"velocity\"\nplatform = \"velocity\"\nbuild = \"once\"\ncommand = \"x\"\nartifact = \"v/*.jar\"\n";
    let c = config_with(&format!("{extra}\n[upload.hangar]\nproject = \"Example\"\nvelocity_versions = [\"3.4\"]\ntargets = [\"velocity\"]\n")).unwrap();
    let mut info = release(&["1.21"]);
    let state = info.state_mut("velocity");
    state.status = "built".into();
    state.asset = Some("Example-velocity.jar".into());
    state.fingerprint = Some("vfp".into());
    state.loaders = vec!["velocity".into()];
    let mut gh = FakeGitHub::new();
    add(&mut gh, &info);
    let units = plan(&c, &mut gh);
    assert_eq!(units.len(), 1);
    assert_eq!(upload::hangar_platform(&units[0]).unwrap(), ("VELOCITY".to_string(), vec!["3.4".to_string()]));
}

#[test]
fn curseforge_numbers() {
    let types = vec![json!({"id": 1, "slug": "minecraft-1-20"}), json!({"id": 5, "slug": "modloader"})];
    let list = vec![
        json!({"id": 10, "gameVersionTypeID": 1, "name": "1.20.1"}),
        json!({"id": 20, "gameVersionTypeID": 5, "name": "NeoForge"}),
        json!({"id": 21, "gameVersionTypeID": 5, "name": "Forge"}),
    ];
    let (ids, missing) = upload::curseforge_game_versions(&types, &list, &["1.20.1".into(), "1.20.2".into()], &["neoforge".into()]);
    assert_eq!(ids, [10, 20]);
    assert_eq!(missing, ["1.20.2"]);
}

#[test]
fn multipart_shape() {
    let mut form = upload::Multipart::new("seed");
    form.part("data", None, "application/json", b"{}");
    form.part("file", Some("a.jar"), "application/java-archive", b"JAR");
    let boundary = form.boundary.clone();
    let (kind, body) = form.finish();
    assert_eq!(kind, format!("multipart/form-data; boundary={boundary}"));
    let text = String::from_utf8(body).unwrap();
    assert_eq!(
        text,
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"data\"\r\nContent-Type: application/json\r\n\r\n{{}}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.jar\"\r\nContent-Type: application/java-archive\r\n\r\nJAR\r\n--{boundary}--\r\n"
        )
    );
}

// ---- the README table

#[test]
fn table_lists_every_version_newest_first() {
    let c = cfg();
    let infos = vec![
        release_with(&["1.20.6"], Rel { plugin: "1.0.0", ..Default::default() }),
        release(&["1.21", "1.21.1"]),
        release_with(&["1.21.2"], Rel { fabric: "failed", ..Default::default() }),
    ];
    let t = table::render(&c, &infos, REPO, "1.1.0", true);
    assert_eq!(
        t,
        "| Minecraft | Paper server | Fabric | Download |\n\
         | --- | --- | --- | --- |\n\
         | 1.21.2 | ✓ | – | [v1.1.0-mc1.21.2](https://github.com/TheETR/Example/releases/tag/v1.1.0-mc1.21.2) |\n\
         | 1.21.1 | ✓ | ✓ | [v1.1.0-mc1.21](https://github.com/TheETR/Example/releases/tag/v1.1.0-mc1.21) |\n\
         | 1.21 | ✓ | ✓ | [v1.1.0-mc1.21](https://github.com/TheETR/Example/releases/tag/v1.1.0-mc1.21) |\n\
         \n\
         <sub>✅ loaded on a real server in a test · ✓ built</sub>\n\
         \n\
         <sub>Kept up to date by [VersionLoom](https://github.com/TheETR/VersionLoom).</sub>"
    );
    assert!(!table::render(&c, &infos, REPO, "1.1.0", false).contains("VersionLoom"));
    assert_eq!(table::render(&c, &[], REPO, "1.1.0", false), "No release of Example v1.1.0 yet.");
}

#[test]
fn table_goes_between_the_markers_only() {
    let readme = format!("# Example\n\nIntro.\n\n{}\nold table\n{}\n\n## License\n", table::START, table::END);
    let out = table::replace(&readme, "| a |").unwrap();
    assert_eq!(out, format!("# Example\n\nIntro.\n\n{}\n\n| a |\n\n{}\n\n## License\n", table::START, table::END));
    assert_eq!(table::replace(&out, "| a |").unwrap(), out, "a second run changes nothing");
    assert!(table::replace("# no markers\n", "x").is_none());
    let windows = readme.replace('\n', "\r\n");
    assert!(table::replace(&windows, "| a |\n| b |").unwrap().contains("| a |\r\n| b |"));
}

#[test]
fn readme_is_committed_through_the_repository() {
    let mut gh = FakeGitHub::new();
    let readme = format!("# Example\n{}\n{}\n", table::START, table::END);
    gh.files.insert("README.md".into(), ("sha0".into(), readme.into_bytes()));
    let (sha, content) = gh.file("README.md").unwrap().unwrap();
    let new = table::replace(&String::from_utf8(content).unwrap(), "| x |").unwrap();
    gh.put_file("README.md", new.as_bytes(), &sha, "Update the Minecraft compatibility table").unwrap();
    assert_eq!(gh.log, ["commit README.md Update the Minecraft compatibility table"]);
    assert!(String::from_utf8(gh.files["README.md"].1.clone()).unwrap().contains("| x |"));
    let _: Value = json!(null);
}

#[test]
fn table_marks_server_tested_versions_and_shows_the_card() {
    let mut c = cfg();
    c.table = Some(versionloom::config::ReadmeTable { file: "docs/README.md".into(), credit: false, card: ".github/compatibility.svg".into(), badge: String::new() });
    let mut tested = release(&["1.21", "1.21.1"]);
    tested.targets.get_mut("paper").unwrap().values.insert("tested".into(), "1.21.1".into());
    let t = table::render(&c, &[tested], REPO, "1.1.0", false);
    assert!(t.starts_with("![Example on each Minecraft version and loader](../.github/compatibility.svg)\n\n"), "{t}");
    assert!(t.contains("| 1.21.1 | ✅ | ✓ |"), "{t}");
    assert!(t.contains("| 1.21 | ✓ | ✓ |"), "{t}");
}
