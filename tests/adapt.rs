// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use common::{jar, mod_json};
use versionloom::adapt::{adapt_failed, Checker, ADAPTED};
use versionloom::build::run_batch;
use versionloom::config::{load, values, Config};
use versionloom::labs::{Entry, Outcome, Report};
use versionloom::plan::{fallback, Batch, Fallback, Item, WorkPlan};
use versionloom::Result;

const TOML: &str = r#"
name = "Mini"
[version]
value = "0.4.2"

[[target]]
id = "fabric"
platform = "fabric"
build = "per-version"
jdk = 21
command = "build '{{minecraft}}'"
artifact = "out/*.jar"
patch = "fabric.mod.json"
"#;

fn project(text: &str) -> (PathBuf, Config) {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("vl-adapt-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("versionloom.toml"), text).unwrap();
    let config = load(&root.join("versionloom.toml")).unwrap();
    (root, config)
}

fn item(mc: &str, fallback: Option<Fallback>) -> Item {
    Item { minecraft: Some(mc.into()), java: Some(21), values: values(&[("fabric_api", "1")]), donor: None, fallback }
}

fn batch(items: Vec<Item>) -> Batch {
    Batch { id: "fabric-0".into(), name: "fabric".into(), target: "fabric".into(), jdk: 21, java_versions: "21".into(), items, smoke: vec![] }
}

fn mod_jar(mc: &str) -> Vec<u8> {
    jar(&[("fabric.mod.json", &mod_json(mc)), ("M.class", b"code")])
}

/// Builds every version except the ones in `fail`, like a project whose build broke on them.
fn gradle<'a>(fail: &'a [&'a str]) -> impl FnMut(&str, &Path) -> i32 + 'a {
    move |command, cwd| {
        let mc = command.split('\'').nth(1).unwrap().to_string();
        if fail.contains(&mc.as_str()) {
            return 1;
        }
        let out = cwd.join("out");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("mini.jar"), mod_jar(&mc)).unwrap();
        0
    }
}

/// Answers as a real check would, from a list of what is missing on each version.
#[derive(Default)]
struct Fake {
    missing: BTreeMap<String, Vec<&'static str>>,
    checked: Vec<(String, String)>,
    fetched: Vec<String>,
}

impl Checker for Fake {
    fn check(&mut self, platform: &str, jar: &[u8], name: &str, minecraft: &str, java: u32, _: Option<&str>, _: &mut dyn FnMut(&str)) -> Result<(Vec<u8>, Report)> {
        assert_eq!((platform, java), ("fabric", 21));
        self.checked.push((name.into(), minecraft.into()));
        let mut report = Report { jar: name.into(), checked: vec![minecraft.into()], ..Default::default() };
        for what in self.missing.get(minecraft).cloned().unwrap_or_default() {
            report.entries.push(Entry { outcome: Outcome::Unresolved, what: what.into(), location: "Mod.init()".into(), versions: BTreeSet::from([minecraft.to_string()]) });
        }
        Ok((jar.to_vec(), report))
    }

    fn released(&mut self, fallback: &Fallback) -> Result<Vec<u8>> {
        self.fetched.push(fallback.tag.clone());
        Ok(mod_jar(&fallback.minecraft))
    }
}

/// Build without adapting first, as run_batch does before it adapts, then adapt with the fake.
fn build_and_adapt(config: &Config, root: &Path, b: &Batch, fail: &[&str], fake: &mut Fake) -> (Vec<versionloom::group::BuildResult>, Vec<String>, Vec<String>) {
    let mut plain = config.clone();
    plain.adapt = false;
    let out = root.join("out-results");
    let mut runner = gradle(fail);
    let mut results = run_batch(&plain, b, "0.4.2", &out, &mut runner, &mut |_| {}, &mut |_| {}).unwrap();
    let (mut log, mut summary) = (Vec::new(), Vec::new());
    adapt_failed(config, b, &out, &mut results, fake, &mut |l| log.push(l.to_string()), &mut |l| summary.push(l.to_string())).unwrap();
    (results, log, summary)
}

#[test]
fn a_version_that_does_not_build_takes_its_neighbours_jar_when_everything_is_there() {
    let (root, config) = project(TOML);
    let b = batch(vec![item("1.21", None), item("1.21.1", None)]);
    let mut fake = Fake::default();
    let (results, _, summary) = build_and_adapt(&config, &root, &b, &["1.21.1"], &mut fake);
    assert_eq!(fake.checked, vec![("fabric-1.21.jar".to_string(), "1.21.1".to_string())]);
    let r = &results[1];
    assert_eq!(r.status, "built", "{:?}", r.reason);
    assert_eq!(r.values[ADAPTED], "1.21.1 from 1.21");
    assert_eq!(r.reason, None);
    // Same classes, so the two versions can share one release; fabric.mod.json names the new version.
    assert_eq!(r.fingerprint, results[0].fingerprint);
    let data = std::fs::read(root.join("out-results").join(r.jar.as_ref().unwrap())).unwrap();
    let meta: serde_json::Value = serde_json::from_slice(&versionloom::jars::read_entry(&data, "fabric.mod.json").unwrap()).unwrap();
    assert_eq!(meta["depends"]["minecraft"], "1.21.1");
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join("out-results/fabric-1.21.1.result.json")).unwrap()).unwrap();
    assert_eq!(saved["status"], "built");
    assert!(root.join("out-results/fabric-1.21.1.adapt.md").exists());
    assert!(summary.iter().any(|l| l.contains("**Adapted:**") && l.contains("uses the 1.21 jar")), "{summary:?}");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn what_is_missing_becomes_an_api_break_warning() {
    let (root, config) = project(TOML);
    let b = batch(vec![item("1.21", None), item("1.21.1", None)]);
    let mut fake = Fake::default();
    fake.missing.insert("1.21.1".into(), vec!["net/minecraft/class_1.method_2()", "net/minecraft/class_3"]);
    let (results, log, summary) = build_and_adapt(&config, &root, &b, &["1.21.1"], &mut fake);
    let r = &results[1];
    assert_eq!(r.status, "failed");
    let reason = r.reason.as_deref().unwrap();
    assert!(reason.starts_with("the build command exited with code 1. Adapting did not help: the 1.21 jar does not fit, 2 things it uses are missing in 1.21.1"), "{reason}");
    assert!(reason.contains("`net/minecraft/class_1.method_2()`"), "{reason}");
    assert!(log.iter().any(|l| l.starts_with("::warning title=API changes in Minecraft 1.21.1::")), "{log:?}");
    assert!(summary.iter().any(|l| l.contains("**API changes in 1.21.1:**")), "{summary:?}");
    let page = std::fs::read_to_string(root.join("out-results/fabric-1.21.1.adapt.md")).unwrap();
    assert!(page.contains("## The 1.21 jar") && page.contains("net/minecraft/class_3"), "{page}");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn a_version_built_alone_falls_back_to_the_nearest_release() {
    let (root, config) = project(TOML);
    let released = Fallback { minecraft: "1.21.1".into(), tag: "v0.4.2-mc1.21.1".into(), asset: "Mini-0.4.2-fabric-mc1.21.1.jar".into() };
    let b = batch(vec![item("1.21.2", Some(released))]);
    let mut fake = Fake::default();
    let (results, _, _) = build_and_adapt(&config, &root, &b, &["1.21.2"], &mut fake);
    assert_eq!(fake.fetched, vec!["v0.4.2-mc1.21.1"]);
    assert_eq!(results[0].status, "built");
    assert_eq!(results[0].values[ADAPTED], "1.21.2 from 1.21.1");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn adapting_can_be_turned_off() {
    let (root, config) = project(&format!("{TOML}\n[adapt]\nenabled = false\n"));
    assert!(!config.adapt);
    let b = batch(vec![item("1.21", None), item("1.21.1", None)]);
    let mut fake = Fake::default();
    let (results, _, _) = build_and_adapt(&config, &root, &b, &["1.21.1"], &mut fake);
    assert!(fake.checked.is_empty());
    assert_eq!(results[1].status, "failed");
    assert_eq!(results[1].reason.as_deref(), Some("the build command exited with code 1"));
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn the_fallback_is_the_nearest_older_release_then_the_nearest_newer() {
    let mut plan = WorkPlan::default();
    let entry = |v: &str| (v.to_string(), format!("t{v}"), format!("a{v}"));
    plan.released.insert("fabric".into(), vec![entry("1.20.4"), entry("1.21"), entry("1.21.1"), entry("1.21.4")]);
    assert_eq!(fallback(&plan, "fabric", "1.21.3").unwrap().minecraft, "1.21.1");
    assert_eq!(fallback(&plan, "fabric", "1.20.1").unwrap().minecraft, "1.20.4");
    assert_eq!(fallback(&plan, "fabric", "1.21.4").unwrap().minecraft, "1.21.1");
    assert!(fallback(&plan, "paper", "1.21.3").is_none());
}

#[test]
fn a_release_lists_every_version_that_uses_another_versions_jar() {
    use versionloom::model::{add_adapted, adapted};
    let mut v = values(&[]);
    add_adapted(&mut v, &[("1.21.2".into(), "1.21.1".into())]);
    add_adapted(&mut v, &[("1.21.10".into(), "1.21.9".into()), ("1.21.2".into(), "1.21.1".into())]);
    assert_eq!(v[ADAPTED], "1.21.2 from 1.21.1; 1.21.10 from 1.21.9");
    assert_eq!(adapted(&v).len(), 2);
}
