// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::*;
use serde_json::Value;
use versionloom::config::{parse, render, values, Config};
use versionloom::model::{embed, extract, same_text};
use versionloom::plan::{batches, plan_work, Candidate, WorkPlan};
use versionloom::platforms::{availability, fabric_api_for, modrinth_index, paper_version_list};
use versionloom::{jars, notes, Error};

fn vals(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

// ---- config

#[test]
fn example_loads() {
    let c = config();
    assert_eq!(c.plugin_version().unwrap(), "1.1.0");
    assert_eq!(c.ids(), s(&["paper", "fabric"]));
    let f = c.target("fabric");
    assert_eq!(f.variant_values(Some("26.1.2")).into_iter().collect::<BTreeMap<_, _>>(), vals(&[("project", "fabric")]));
    assert_eq!(f.variant_values(Some("1.21")).into_iter().collect::<BTreeMap<_, _>>(), vals(&[("project", "fabric-legacy")]));
    assert_eq!([8, 17, 21, 25].map(|j| f.jdk_for(Some(j))), [21, 21, 21, 25]);
    assert_eq!(c.target("paper").jdk_for(None), 21);
}

fn table() -> toml::Table {
    CONFIG.parse::<toml::Table>().unwrap()
}

fn config_error(data: &toml::Table) -> String {
    match parse(data, std::path::Path::new(".")) {
        Err(Error::Config(m)) => m,
        Err(e) => panic!("not a config error: {e}"),
        Ok(_) => panic!("accepted"),
    }
}

#[test]
fn mistakes_are_reported() {
    let cases: Vec<(&str, toml::Value, &str)> = vec![
        ("name", toml::Value::String("has space".into()), "name"),
        ("version", toml::Value::Table(Default::default()), "[version]"),
        ("target", toml::Value::Array(vec![]), "at least one"),
        ("release", toml::toml! { tag = "v{{version}}" }.into(), "release.tag"),
        ("surprise", toml::Value::Integer(1), "unknown top-level"),
    ];
    for (key, value, message) in cases {
        let mut data = table();
        data.insert(key.into(), value);
        let m = config_error(&data);
        assert!(m.contains(message), "{key}: {m}");
    }
}

#[test]
fn bad_target_is_reported() {
    let mut data = table();
    data["target"].as_array_mut().unwrap()[1].as_table_mut().unwrap().insert("platform".into(), "spigot".into());
    config_error(&data);
    let mut data = table();
    data["target"].as_array_mut().unwrap()[0].as_table_mut().unwrap().insert("jdk".into(), "game".into());
    config_error(&data);
    let mut data = table();
    data["target"].as_array_mut().unwrap()[1].as_table_mut().unwrap().insert("platform".into(), "forge".into());
    assert!(config_error(&data).contains("does not fit"));
}

#[test]
fn render_refuses_unknown_names() {
    assert_eq!(render("v{{ version }}-{{x}}", &values(&[("version", "1"), ("x", "2")]), "t").unwrap(), "v1-2");
    assert!(matches!(render("{{verison}}", &values(&[("version", "1")]), "t"), Err(Error::Config(_))));
}

#[test]
fn version_from_file() {
    let dir = std::env::temp_dir().join(format!("vl-version-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("build.gradle"), "allprojects {\n    version = '2.3.4'\n}\n").unwrap();
    let mut data = table();
    data.insert("version".into(), toml::toml! { file = "build.gradle"
        pattern = "version\\s*=\\s*'([^']+)'" }.into());
    let c = parse(&data, &dir).unwrap();
    assert_eq!(c.plugin_version().unwrap(), "2.3.4");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn run_jdk_is_read() {
    let mut data = table();
    data["target"].as_array_mut().unwrap()[1].as_table_mut().unwrap().insert("run_jdk".into(), 25.into());
    let c = parse(&data, std::path::Path::new(".")).unwrap();
    assert_eq!(c.target("fabric").run_jdk, 25);
    assert_eq!(c.target("fabric").java_versions(21), "21\n25");
    assert_eq!(c.target("fabric").java_versions(25), "25");
}

// ---- platforms

#[test]
fn exact_fabric_api_first() {
    let maven = s(&["0.100.0+1.21", "0.102.0+1.21", "0.102.0+1.21.1"]);
    assert_eq!(fabric_api_for("1.21", &maven, &BTreeMap::new()).as_deref(), Some("0.102.0+1.21"));
    assert_eq!(fabric_api_for("1.21.4", &maven, &BTreeMap::new()), None);
}

#[test]
fn old_fabric_api_from_modrinth() {
    let maven = s(&["0.28.4+1.14", "0.28.5+1.14"]);
    let list: Value = serde_json::json!([
        {"version_number": "0.28.5+1.14", "loaders": ["fabric"], "game_versions": ["1.14.4"]},
        {"version_number": "9.9.9+1.14", "loaders": ["fabric"], "game_versions": ["1.14.4"]}
    ]);
    let modrinth = modrinth_index(&list);
    assert_eq!(fabric_api_for("1.14.4", &maven, &modrinth).as_deref(), Some("0.28.5+1.14"));
}

#[test]
fn paper_version_list_reads_every_family() {
    let got = paper_version_list(&serde_json::json!({"versions": {"1.21": ["1.21", "1.21.1"], "1.20": ["1.20.6"]}}));
    let got: BTreeSet<String> = got.into_iter().collect();
    assert_eq!(got, s(&["1.20.6", "1.21", "1.21.1"]).into_iter().collect());
}

#[test]
fn availability_states() {
    let c = config();
    let mut cat = FakeCatalog::all().paper(&["1.21"]).fabric(&[("1.21", "0.1+1.21")]);
    assert_eq!(availability(c.target("paper"), "1.21", Some(100), &mut cat).unwrap().status, "available");
    assert_eq!(availability(c.target("paper"), "1.21.1", Some(1), &mut cat).unwrap().status, "unavailable");
    let fabric = availability(c.target("fabric"), "1.21", Some(100), &mut cat).unwrap();
    assert_eq!(fabric.values.into_iter().collect::<BTreeMap<_, _>>(), vals(&[("fabric_api", "0.1+1.21"), ("fabric_loader", "0.18.6")]));
    assert_eq!(availability(c.target("fabric"), "1.21.1", Some(3), &mut cat).unwrap().status, "pending");
    assert_eq!(availability(c.target("fabric"), "1.21.1", Some(30), &mut cat).unwrap().status, "unavailable");
    assert_eq!(availability(c.target("fabric"), "1.14", Some(900), &mut cat).unwrap().status, "unavailable");
}

// ---- release info

#[test]
fn info_survives_notes() {
    let info = release(&["1.21", "1.21.1"]);
    let body = notes::body(&config(), &info, REPO, "1.1.0").unwrap();
    assert_eq!(extract(Some(&body)).unwrap().to_json(), info.to_json());
}

#[test]
fn info_has_what_modrinth_needs() {
    let data = release(&["1.21", "1.21.1"]).to_json();
    assert_eq!(data["version_number"], "1.1.0+mc1.21");
    assert_eq!(data["game_versions"], serde_json::json!(["1.21", "1.21.1"]));
    assert_eq!(data["loaders"], serde_json::json!(["fabric", "paper", "spigot"]));
    let file = data["files"].as_array().unwrap().iter().find(|f| f["name"] == "Example-1.1.0-fabric-mc1.21-1.21.1.jar").unwrap();
    assert_eq!(file["loaders"], serde_json::json!(["fabric"]));
}

#[test]
fn foreign_or_broken_markers_are_ignored() {
    assert!(extract(Some("# Old release\nlots of files")).is_none());
    assert!(extract(Some("<!-- versionloom {not json} -->")).is_none());
    assert!(extract(None).is_none());
    assert!(same_text(Some("a\r\nb\n"), Some("a\nb")));
}

#[test]
fn marker_never_closes_early() {
    let mut info = release(&["1.21"]);
    info.state_mut("fabric").reason = Some("odd -- text --> ü".into());
    let body = embed("x", &info);
    assert!(!body[..body.len() - 4].contains("-->x"));
    assert_eq!(extract(Some(&body)).unwrap().state("fabric").reason.as_deref(), Some("odd -- text --> ü"));
}

// ---- notes

#[test]
fn titles_say_latest_only_for_the_current_version() {
    let info = release(&["1.21", "1.21.1"]);
    assert_eq!(notes::title(&config(), &info, "1.1.0").unwrap(), "Example v1.1.0, MC 1.21–1.21.1 (latest)");
    assert_eq!(notes::title(&config(), &info, "1.2.0").unwrap(), "Example v1.1.0, MC 1.21–1.21.1");
}

#[test]
fn notes_are_searchable_and_list_files() {
    let body = notes::body(&config(), &release(&["1.21", "1.21.1"]), REPO, "1.1.0").unwrap();
    for part in [
        "Minecraft: `1.21` `1.21.1`",
        "Families: `1.21`",
        "Loaders: `fabric` `paper` `spigot`",
        "[Example-1.1.0-fabric-mc1.21-1.21.1.jar](https://github.com/TheETR/Example/releases/download/v1.1.0-mc1.21/Example-1.1.0-fabric-mc1.21-1.21.1.jar)",
        "Needs Fabric Loader 0.18.6 and Java 21.",
        "share one release",
    ] {
        assert!(body.contains(part), "missing {part}\n{body}");
    }
}

#[test]
fn older_version_points_to_the_new_one() {
    let body = notes::body(&config(), &release(&["1.21"]), REPO, "1.2.0").unwrap();
    assert!(body.contains("A newer version, v1.2.0, is out"));
    assert!(!body.contains("newest version"));
}

#[test]
fn notes_with_conditions() {
    assert!(notes::body(&config(), &release(&["1.20.4"]), REPO, "1.1.0").unwrap().contains("at most 64"));
    assert!(!notes::body(&config(), &release(&["1.20.5"]), REPO, "1.1.0").unwrap().contains("at most 64"));
}

#[test]
fn missing_and_out_of_range_targets() {
    let c = config();
    let early = notes::body(&c, &release_with(&["1.13", "1.14"], Rel { fabric: "absent", ..Default::default() }), REPO, "1.1.0").unwrap();
    assert!(early.contains("starts at Minecraft 1.14.4"), "{early}");
    let mut info = release_with(&["26.2"], Rel { fabric: "absent", ..Default::default() });
    info.state_mut("fabric").reason = Some("Fabric API is not out for it yet".into());
    assert!(notes::body(&c, &info, REPO, "1.1.0").unwrap().contains("added to this release automatically"));
    let failed = notes::body(&c, &release_with(&["1.21"], Rel { fabric: "failed", ..Default::default() }), REPO, "1.1.0").unwrap();
    assert!(failed.contains("its build failed"));
}

#[test]
fn legacy_label_points_per_version_and_repeats_cleanly() {
    let c = config();
    let current = vec![release(&["26.1", "26.1.1", "26.1.2"]), release(&["26.2"])];
    let known = s(&["26.1.2", "26.2"]);
    let (title, body) = notes::legacy(&c, "Example v1.0.0-mc26.2", Some("Old notes."), &known, &current, REPO, "1.1.0").unwrap();
    assert_eq!(title, "[Legacy] Example v1.0.0-mc26.2");
    assert!(body.contains("Minecraft 26.1.2: [Example v1.1.0, MC 26.1–26.1.2 (latest)]"), "{body}");
    assert!(body.contains("Minecraft 26.2: [Example v1.1.0, MC 26.2 (latest)]"));
    assert!(body.trim_end().ends_with("Old notes."));
    let again = notes::legacy(&c, &title, Some(&body), &known, &current, REPO, "1.1.0").unwrap();
    assert_eq!(again, (title, body));
}

#[test]
fn legacy_without_known_versions_points_to_newest() {
    let (_, body) =
        notes::legacy(&config(), "Old", Some(""), &[], &[release(&["1.21"]), release(&["26.2"])], REPO, "1.1.0").unwrap();
    assert!(body.contains("Newest: [Example v1.1.0, MC 26.2 (latest)]"), "{body}");
}

// ---- planning

fn cands(specs: &[(&str, i64)]) -> Vec<Candidate> {
    specs.iter().map(|(v, d)| Candidate::new(v, Some(*d))).collect()
}

fn all_old(list: &[&str]) -> Vec<Candidate> {
    list.iter().map(|v| Candidate::new(v, Some(500))).collect()
}

fn plan_in(c: &Config, cs: &[Candidate], rels: &[versionloom::model::ReleaseInfo], rebuild: &[&str], cat: &mut FakeCatalog) -> WorkPlan {
    let rebuild: BTreeSet<String> = rebuild.iter().map(|x| x.to_string()).collect();
    plan_work(c, cs, rels, &rebuild, &mut |t, cand| availability(c.target(t), &cand.minecraft, cand.days, cat)).unwrap()
}

fn plan(cs: &[Candidate], rels: &[versionloom::model::ReleaseInfo]) -> WorkPlan {
    plan_in(&config(), cs, rels, &[], &mut FakeCatalog::all())
}

fn wants(w: &WorkPlan) -> Vec<(String, Vec<String>)> {
    w.wants.iter().map(|(k, v)| (k.clone(), v.clone())).collect::<Vec<_>>()
}

fn want_list(pairs: &[(&str, &[&str])]) -> Vec<(String, Vec<String>)> {
    let mut v: Vec<(String, Vec<String>)> = pairs.iter().map(|(a, b)| (a.to_string(), s(b))).collect();
    v.sort();
    v
}

#[test]
fn nothing_to_do_when_everything_is_published() {
    assert!(plan(&all_old(&["1.21", "1.21.1"]), &[release(&["1.21", "1.21.1"])]).wants.is_empty());
}

#[test]
fn first_run_builds_everything() {
    let w = plan(&all_old(&["1.13", "1.14.4", "1.21", "26.1"]), &[]);
    assert_eq!(
        wants(&w),
        want_list(&[("1.13", &["paper"]), ("1.14.4", &["paper", "fabric"]), ("1.21", &["paper", "fabric"]), ("26.1", &["paper", "fabric"])])
    );
}

#[test]
fn daily_check_asks_paper_only_about_what_is_missing() {
    let mut cat = FakeCatalog::all();
    plan_in(&config(), &all_old(&["1.21", "1.21.1", "1.21.2"]), &[release(&["1.21", "1.21.1"])], &[], &mut cat);
    assert_eq!(cat.asked, vec![("paper".to_string(), "1.21.2".to_string())]);
}

#[test]
fn late_paper_is_filled_in() {
    let w = plan(&all_old(&["26.2"]), &[release_with(&["26.2"], Rel { paper: "absent", ..Default::default() })]);
    assert_eq!(wants(&w), want_list(&[("26.2", &["paper"])]));
}

#[test]
fn failed_build_is_not_retried_every_day() {
    let w = plan(&all_old(&["1.21"]), &[release_with(&["1.21"], Rel { fabric: "failed", ..Default::default() })]);
    assert!(w.wants.is_empty());
}

#[test]
fn rebuild_covers_the_whole_release() {
    let w = plan_in(&config(), &all_old(&["1.21", "1.21.1"]), &[release(&["1.21", "1.21.1"])], &["1.21.1"], &mut FakeCatalog::all());
    assert_eq!(w.touched(), s(&["1.21", "1.21.1"]));
}

#[test]
fn new_hotfix_waits_for_fabric_api() {
    let mut cat = FakeCatalog::all().fabric(&[("26.2", "0.1+26.2")]);
    let w = plan_in(&config(), &cands(&[("26.2", 60), ("26.2.1", 3)]), &[release(&["26.2"])], &[], &mut cat);
    assert_eq!(w.deferred, s(&["26.2.1"]));
    assert!(w.wants.is_empty());
}

#[test]
fn hotfix_stops_waiting_after_wait_days() {
    let mut cat = FakeCatalog::all().fabric(&[("26.2", "0.1+26.2")]);
    let w = plan_in(&config(), &cands(&[("26.2", 60), ("26.2.1", 20)]), &[release(&["26.2"])], &[], &mut cat);
    assert_eq!(wants(&w), want_list(&[("26.2.1", &["paper"])]));
}

#[test]
fn new_family_does_not_wait() {
    let mut cat = FakeCatalog::all().fabric(&[("26.1.2", "0.1+26.1.2")]);
    let w = plan_in(&config(), &cands(&[("26.1.2", 60), ("26.2", 1)]), &[release(&["26.1.2"])], &[], &mut cat);
    assert_eq!(wants(&w), want_list(&[("26.2", &["paper"])]));
}

#[test]
fn fill_in_needs_every_version_of_a_shared_release() {
    let shared = [release_with(&["1.21", "1.21.1"], Rel { fabric: "absent", ..Default::default() })];
    let mut cat = FakeCatalog::all().fabric(&[("1.21", "0.1+1.21")]);
    assert!(plan_in(&config(), &all_old(&["1.21", "1.21.1"]), &shared, &[], &mut cat).wants.is_empty());
    let w = plan(&all_old(&["1.21", "1.21.1"]), &shared);
    assert_eq!(wants(&w), want_list(&[("1.21", &["fabric"]), ("1.21.1", &["fabric"])]));
}

#[test]
fn new_plugin_version_starts_from_nothing() {
    assert_eq!(plan(&all_old(&["1.21", "1.21.1"]), &[]).touched(), s(&["1.21", "1.21.1"]));
}

#[test]
fn max_builds_per_run_leaves_the_rest() {
    let mut c = config();
    c.max_builds_per_run = 2;
    let w = plan_in(&c, &all_old(&["1.13", "1.20.4", "1.20.5", "1.20.6"]), &[], &[], &mut FakeCatalog::all());
    assert_eq!(w.touched(), s(&["1.13", "1.20.4", "1.20.5"]));
    assert_eq!(w.held, s(&["1.20.6"]));
}

fn java(v: &str) -> Option<u32> {
    match v {
        "1.20.4" => Some(17),
        "26.1" | "26.1.1" => Some(25),
        _ => Some(21),
    }
}

#[test]
fn batches_by_jdk_and_size() {
    let c = config_with("[release]\nbatch_size = 3").unwrap();
    let vs = ["1.20.4", "1.20.5", "1.20.6", "1.21", "1.21.1", "26.1", "26.1.1"];
    let w = plan_in(&c, &all_old(&vs), &[], &[], &mut FakeCatalog::all());
    let jobs = batches(&c, &w, &mut |v| Ok(java(v))).unwrap();
    let shape: Vec<(String, u32, usize)> = jobs.iter().map(|j| (j.target.clone(), j.jdk, j.items.len())).collect();
    assert_eq!(shape, vec![("paper".into(), 21, 1), ("fabric".into(), 21, 3), ("fabric".into(), 21, 2), ("fabric".into(), 25, 2)]);
    let first = &jobs[1].items[0];
    assert_eq!(first.minecraft.as_deref(), Some("1.20.4"));
    assert_eq!(first.java, Some(17));
    assert_eq!(
        first.values.clone().into_iter().collect::<BTreeMap<_, _>>(),
        vals(&[("fabric_api", "0.1+1.20.4"), ("fabric_loader", "0.18.6"), ("project", "fabric-legacy")])
    );
    assert_eq!(jobs[3].name, "fabric 26.1–26.1.1");
    assert_eq!(jobs[3].items[0].values["project"], "fabric");
    let ids: BTreeSet<&String> = jobs.iter().map(|j| &j.id).collect();
    assert_eq!(ids.len(), jobs.len());
    assert!(jobs.iter().all(|j| j.java_versions == j.jdk.to_string()));
}

#[test]
fn run_jdk_is_installed_last() {
    let mut c = config();
    c.target_mut("fabric").run_jdk = 25;
    let w = plan_in(&c, &all_old(&["1.21.1", "26.1"]), &[], &[], &mut FakeCatalog::all());
    let jobs = batches(&c, &w, &mut |v| Ok(java(v))).unwrap();
    let shape: Vec<(String, u32, String)> = jobs.iter().map(|j| (j.target.clone(), j.jdk, j.java_versions.clone())).collect();
    assert_eq!(shape, vec![("paper".into(), 21, "21".into()), ("fabric".into(), 21, "21\n25".into()), ("fabric".into(), 25, "25".into())]);
}

// ---- jars

#[test]
fn fingerprint_ignores_version_metadata_only() {
    let ignore = s(&["META-INF/MANIFEST.MF", "fabric.mod.json"]);
    let common = jar(&[("c/D.class", b"x")]);
    let other = jar(&[("c/D.class", b"y")]);
    let make = |class: &[u8], nested: &[u8], mc: &str| {
        let meta = mod_json(mc);
        let manifest = format!("MC: {mc}");
        jar(&[("a/B.class", class), ("META-INF/jars/common.jar", nested), ("fabric.mod.json", &meta), ("META-INF/MANIFEST.MF", manifest.as_bytes())])
    };
    let fp = |data: Vec<u8>| jars::fingerprint(&data, &ignore).unwrap();
    let first = fp(make(b"\xca\xfe", &common, "1.21"));
    assert_eq!(first, fp(make(b"\xca\xfe", &common, "1.21.1")));
    assert_ne!(first, fp(make(b"\xca\xfe\x00", &common, "1.21")));
    assert_ne!(first, fp(make(b"\xca\xfe", &other, "1.21")));
}

#[test]
fn patch_lists_every_version() {
    let meta = mod_json("1.21");
    let patched = jars::patch_fabric_mod_json(&jar(&[("fabric.mod.json", &meta), ("a/B.class", b"1")]), &s(&["1.21.1", "1.21"])).unwrap();
    assert_eq!(jars::read_entry(&patched, "a/B.class").unwrap(), b"1");
    let data: Value = serde_json::from_slice(&jars::read_entry(&patched, "fabric.mod.json").unwrap()).unwrap();
    assert_eq!(data["depends"]["minecraft"], serde_json::json!(["1.21", "1.21.1"]));
    assert_eq!(data["depends"]["fabric-lifecycle-events-v1"], "*");
    assert_eq!(data["description"], "Example for Minecraft 1.21 and 1.21.1.");
}

#[test]
fn patch_single_version_stays_a_string() {
    let meta = mod_json("1.21.4");
    let patched = jars::patch_fabric_mod_json(&jar(&[("fabric.mod.json", &meta)]), &s(&["1.21.4"])).unwrap();
    let data: Value = serde_json::from_slice(&jars::read_entry(&patched, "fabric.mod.json").unwrap()).unwrap();
    assert_eq!(data["depends"]["minecraft"], "1.21.4");
}

#[test]
fn ci_versions_are_read_and_checked() {
    let c = config_with("[ci]\nversions = [\"1.14.4\", \"1.20.5\"]\nnewest = false").unwrap();
    assert_eq!(c.ci_versions, s(&["1.14.4", "1.20.5"]));
    assert!(!c.ci_newest);
    assert!(config().ci_newest);
    assert!(matches!(config_with("[ci]\nversions = [\"1.21-rc1\"]"), Err(Error::Config(_))));
    assert!(matches!(config_with("[ci]\nsurprise = 1"), Err(Error::Config(_))));
}

// ---- other loaders, uploads and the README table

const MORE_TARGETS: &str = r#"
[[target]]
id = "neoforge"
platform = "neoforge"
build = "per-version"
minimum = "1.20.4"
command = "make neo MC={{minecraft}} NEO={{neoforge}}"
artifact = "neo/*.jar"
patch = "mods.toml"

[[target]]
id = "forge"
platform = "forge"
build = "per-version"
minimum = "1.20.4"
command = "make forge MC={{minecraft}} FORGE={{forge}}"
artifact = "forge/*.jar"

[[target]]
id = "quilt"
platform = "quilt"
build = "per-version"
wait_days = 14
minimum = "1.20.4"
command = "make quilt MC={{minecraft}} QL={{quilt_loader}}"
artifact = "quilt/*.jar"

[[target]]
id = "velocity"
platform = "velocity"
build = "once"
command = "make velocity"
artifact = "velocity/*.jar"
"#;

#[test]
fn other_loaders() {
    let c = config_with(MORE_TARGETS).unwrap();
    assert_eq!(c.ids(), s(&["paper", "fabric", "neoforge", "forge", "quilt", "velocity"]));
    let neo = c.target("neoforge");
    assert!(neo.fingerprint_ignore.contains(&"META-INF/neoforge.mods.toml".to_string()));
    assert!(neo.fingerprint_ignore.contains(&"META-INF/mods.toml".to_string()));
    assert!(!c.target("quilt").fabric_api);
    assert_eq!(c.target("velocity").minimum, "1.7.2");

    let mut cat = FakeCatalog::all();
    cat.neoforge.insert("1.21.2".into(), ("21.2.1-beta".into(), true));
    cat.neoforge.remove("1.21.3");
    cat.forge.remove("1.21.3");
    cat.quilt.remove("1.21.3");
    let got = |t: &str, mc: &str, cat: &mut FakeCatalog| availability(c.target(t), mc, Some(100), cat).unwrap();
    assert_eq!(got("neoforge", "1.21", &mut cat).values.into_iter().collect::<BTreeMap<_, _>>(), vals(&[("neoforge", "nf-1.21")]));
    let beta = got("neoforge", "1.21.2", &mut cat);
    assert_eq!(beta.status, "unavailable");
    assert!(beta.reason.contains("neoforge_beta"));
    assert_eq!(got("neoforge", "1.21.3", &mut cat).status, "unavailable");
    assert_eq!(got("forge", "1.21", &mut cat).values.into_iter().collect::<BTreeMap<_, _>>(), vals(&[("forge", "forge-1.21")]));
    assert_eq!(got("forge", "1.21.3", &mut cat).status, "unavailable");
    assert_eq!(got("quilt", "1.21", &mut cat).values.into_iter().collect::<BTreeMap<_, _>>(), vals(&[("quilt_loader", "0.29.2")]));
    assert_eq!(availability(c.target("quilt"), "1.21.3", Some(2), &mut cat).unwrap().status, "pending");
    assert!(got("velocity", "1.21.3", &mut cat).is_available());

    let beta_ok = config_with(&MORE_TARGETS.replace("patch = \"mods.toml\"", "patch = \"mods.toml\"\nneoforge_beta = true")).unwrap();
    let beta = availability(beta_ok.target("neoforge"), "1.21.2", Some(100), &mut cat).unwrap();
    assert_eq!(beta.values.into_iter().collect::<BTreeMap<_, _>>(), vals(&[("neoforge", "21.2.1-beta")]));
}

const UPLOADS: &str = r#"
[upload.modrinth]
project = "example"
featured = true
[[upload.modrinth.dependency]]
project = "fabric-api"
targets = ["fabric"]

[upload.curseforge]
project = 123456
channel = "beta"

[upload.hangar]
project = "Example"

[table]
credit = false
"#;

#[test]
fn uploads_and_table_are_read() {
    let c = config_with(UPLOADS).unwrap();
    assert_eq!(c.upload.stores.iter().map(|s| s.platform.as_str()).collect::<Vec<_>>(), ["modrinth", "curseforge", "hangar"]);
    let [modrinth, curseforge, hangar] = [&c.upload.stores[0], &c.upload.stores[1], &c.upload.stores[2]];
    assert!(modrinth.wants(c.target("paper")) && modrinth.wants(c.target("fabric")));
    assert!(!curseforge.wants(c.target("paper")) && curseforge.wants(c.target("fabric")));
    assert!(hangar.wants(c.target("paper")) && !hangar.wants(c.target("fabric")));
    assert_eq!(curseforge.project, "123456");
    assert_eq!(curseforge.channel, "beta");
    assert_eq!(hangar.channel, "Release");
    assert_eq!(modrinth.dependencies[0].kind, "required");
    let table = c.table.as_ref().unwrap();
    assert_eq!((table.file.as_str(), table.credit), ("README.md", false));
    assert!(config_with("").unwrap().upload.is_empty());
}

#[test]
fn upload_mistakes_are_reported() {
    for (extra, expect) in [
        ("[upload.curseforge]\nproject = \"example\"", "numeric"),
        ("[upload.modrinth]\nchannel = \"release\"", "project is required"),
        ("[upload.modrinth]\nproject = \"x\"\nchannel = \"nightly\"", "channel"),
        ("[upload.hangar]\nproject = \"x\"\ntargets = [\"fabric\"]", "cannot take"),
        ("[upload.modrinth]\nproject = \"x\"\ntargets = [\"nope\"]", "not a [[target]]"),
        ("[upload.modrinth]\nproject = \"x\"\n[[upload.modrinth.dependency]]\nproject = \"y\"\ntype = \"needed\"", "type must be"),
        ("[upload.github]\nproject = \"x\"", "unknown"),
        ("[table]\nfile = \"../README.md\"", "inside the repository"),
    ] {
        match config_with(extra) {
            Err(Error::Config(m)) => assert!(m.contains(expect), "{extra}: {m}"),
            other => panic!("{extra}: {:?}", other.map(|_| ())),
        }
    }
}

#[test]
fn smoke_commands_and_expected_text() {
    let c = config_with("[smoke]\neula = true\ncommands = [\"/version\", \"plugins\"]\nexpect = [\"is enabled\"]\n[target.smoke]\nexpect = [\"Example ready\"]\n").unwrap();
    let smoke = c.smoke.clone().unwrap();
    assert_eq!(smoke.commands, s(&["version", "plugins"]));
    let paper = smoke.for_target(c.target("paper"));
    assert_eq!((paper.commands.clone(), paper.expect.clone()), (s(&["version", "plugins"]), s(&["is enabled"])));
    // [target.smoke] in the last [[target]] (fabric) replaces the expected text only.
    let fabric = smoke.for_target(c.target("fabric"));
    assert_eq!((fabric.commands.clone(), fabric.expect.clone()), (s(&["version", "plugins"]), s(&["Example ready"])));
    assert!(config_with("[smoke]\neula = true\ncommands = [\" \"]\n").is_err());
    let log = "[12:00:01 INFO]: [Example] Example ready\n";
    assert_eq!(versionloom::smoke::missing_text(log, &s(&["Example ready"])), None);
    assert_eq!(versionloom::smoke::missing_text(log, &s(&["status: ok"])).unwrap(), "the log never showed \"status: ok\"");
}

#[test]
fn preprocess_paths_stay_inside() {
    assert!(config_with("[target.smoke]\n").is_ok());
    let bad = CONFIG.replacen("id = \"fabric\"", "id = \"fabric\"\npreprocess = [\"../elsewhere\"]", 1);
    let e = match parse_str_err(&bad) { Some(m) => m, None => panic!("accepted") };
    assert!(e.contains("inside the project"), "{e}");
}

fn parse_str_err(text: &str) -> Option<String> {
    versionloom::config::parse_str(text, std::path::Path::new(".")).err().map(|e| e.to_string())
}

// ---- Fabric Labs

#[test]
fn fabric_labs_builds_older_versions_from_labs_from() {
    let c = config_with("[target.labs]\nfrom = \"1.20.5\"").unwrap();
    let labs = c.target("fabric").labs.clone().unwrap();
    assert_eq!(labs.from, "1.20.5");
    assert!(labs.carries("1.20.4") && !labs.carries("1.20.5"));
    assert!(c.target("fabric").fingerprint_ignore.contains(&"META-INF/versionloom-labs.md".to_string()));
    let w = plan_in(&c, &all_old(&["1.20.4", "1.20.5", "1.21"]), &[], &[], &mut FakeCatalog::all());
    let jobs = batches(&c, &w, &mut |v| Ok(java(v))).unwrap();
    let fabric: Vec<&versionloom::plan::Batch> = jobs.iter().filter(|j| j.target == "fabric").collect();
    assert_eq!(fabric.len(), 1);
    assert_eq!(fabric[0].jdk, 21);
    assert_eq!(fabric[0].java_versions, "25\n21");
    let old = &fabric[0].items[0];
    assert_eq!(old.minecraft.as_deref(), Some("1.20.4"));
    assert_eq!(old.java, Some(17));
    assert_eq!(old.values["fabric_api"], "0.1+1.20.4");
    let donor = old.donor.as_ref().unwrap();
    assert_eq!(donor.minecraft.as_deref(), Some("1.20.5"));
    assert_eq!(donor.java, Some(21));
    assert_eq!(donor.values["fabric_api"], "0.1+1.20.5");
    assert!(fabric[0].items[1].donor.is_none());
}

#[test]
fn fabric_labs_waits_when_labs_from_cannot_be_built() {
    let c = config_with("[target.labs]\nfrom = \"1.20.5\"").unwrap();
    let mut cat = FakeCatalog::all().fabric(&[("1.20.4", "0.1+1.20.4")]);
    let w = plan_in(&c, &all_old(&["1.20.4"]), &[], &[], &mut cat);
    assert!(!w.wants.get("1.20.4").is_some_and(|t| t.contains(&"fabric".to_string())));
}

#[test]
fn fabric_labs_settings_are_checked() {
    let err = |extra: &str| config_with(extra).err().map(|e| e.to_string()).unwrap_or_default();
    assert!(err("[target.labs]\ncheck = [\"1.13\"]").contains("for Paper Labs"));
    assert!(err("[target.labs]\nstrict = true").contains("needs from"));
    assert!(err("[target.labs]\nfrom = \"1.14\"").contains("older than labs.from"));
}
