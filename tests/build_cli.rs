// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::{jar, mod_json};
use versionloom::build::run_batch;
use versionloom::config::{load, values};
use versionloom::plan::{Batch, Item};

const TOML: &str = r#"
name = "Mini"
[version]
file = "gradle.properties"
pattern = "mod_version=(.+)"

[[target]]
id = "fabric"
platform = "fabric"
build = "per-version"
jdk = "game"
command = "mkdir -p out && printf '%s' '{{minecraft}}' > out/mc.txt"
artifact = "out/*.jar"
exclude = ["*-sources.jar"]
patch = "fabric.mod.json"

[adapt]
enabled = false
"#;

fn project(text: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("vl-cli-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("versionloom.toml"), text).unwrap();
    std::fs::write(root.join("gradle.properties"), "mod_version=0.4.2\n").unwrap();
    root
}

fn batch(mcs: &[&str]) -> Batch {
    Batch {
        id: "fabric-0".into(),
        name: "fabric".into(),
        target: "fabric".into(),
        jdk: 21,
        java_versions: "21".into(),
        items: mcs
            .iter()
            .map(|mc| Item { minecraft: Some(mc.to_string()), java: Some(21), values: values(&[("fabric_api", "1"), ("fabric_loader", "2")]), donor: None, fallback: None })
            .collect(),
        smoke: vec![],
    }
}

fn fake_gradle<'a>(fail: &'a [&'a str], extra: &'a [&'a str]) -> impl FnMut(&str, &Path) -> i32 + 'a {
    move |command, cwd| {
        let mc = command.split('\'').nth(3).unwrap().to_string();
        if fail.contains(&mc.as_str()) {
            return 1;
        }
        let out = cwd.join("out");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let meta = mod_json(&mc);
        std::fs::write(out.join("mini.jar"), jar(&[("fabric.mod.json", &meta), ("M.class", b"code")])).unwrap();
        std::fs::write(out.join("mini-sources.jar"), b"src").unwrap();
        for name in extra {
            std::fs::write(out.join(name), b"x").unwrap();
        }
        0
    }
}

#[test]
fn each_item_recorded_and_failures_do_not_stop_the_rest() {
    let root = project(TOML);
    let config = load(&root.join("versionloom.toml")).unwrap();
    let out = root.join("results");
    let mut runner = fake_gradle(&["1.21.1"], &[]);
    let results =
        run_batch(&config, &batch(&["1.21", "1.21.1", "1.21.2"]), "0.4.2", &out, &mut runner, &mut |_| {}, &mut |_| {}).unwrap();
    assert_eq!(results.iter().map(|r| r.status.as_str()).collect::<Vec<_>>(), ["built", "failed", "built"]);
    assert_eq!(results[0].fingerprint, results[2].fingerprint);
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(out.join("fabric-1.21.result.json")).unwrap()).unwrap();
    assert_eq!(saved["jar"], "fabric-1.21.jar");
    assert_eq!(saved["values"]["java"], "21");
    assert!(out.join("fabric-1.21.jar").exists());
    assert!(results[1].reason.as_deref().unwrap().contains("exited with code 1"));
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn ambiguous_artifact_is_a_clear_failure() {
    let root = project(TOML);
    let config = load(&root.join("versionloom.toml")).unwrap();
    let mut runner = fake_gradle(&[], &["other.jar"]);
    let results = run_batch(&config, &batch(&["1.21"]), "0.4.2", &root.join("r"), &mut runner, &mut |_| {}, &mut |_| {}).unwrap();
    assert_eq!(results[0].status, "failed");
    assert!(results[0].reason.as_deref().unwrap().contains("2 files match"));
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn real_shell_runs_the_command() {
    let root = project(&TOML.replace(
        "command = \"mkdir -p out && printf '%s' '{{minecraft}}' > out/mc.txt\"",
        "command = \"mkdir -p out && cd out && printf '{\\\"depends\\\":{\\\"minecraft\\\":\\\"{{minecraft}}\\\"}}' > fabric.mod.json && zip -q m.jar fabric.mod.json\"",
    ));
    if Command::new("zip").arg("-v").output().is_err() {
        return;
    }
    let config = load(&root.join("versionloom.toml")).unwrap();
    let mut runner = |c: &str, cwd: &Path| versionloom::build::run_shell(c, cwd);
    let results = run_batch(&config, &batch(&["1.21"]), "0.4.2", &root.join("r"), &mut runner, &mut |_| {}, &mut |_| {}).unwrap();
    assert_eq!(results[0].status, "built", "{:?}", results[0].reason);
    std::fs::remove_dir_all(&root).ok();
}

fn cli(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_versionloom")).args(args).env_remove("GITHUB_OUTPUT").env_remove("GITHUB_STEP_SUMMARY").output().unwrap();
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into(), String::from_utf8_lossy(&out.stderr).into())
}

#[test]
fn validate_and_workflow() {
    let root = project(TOML);
    let file = root.join("versionloom.toml");
    let (code, out, err) = cli(&["validate", "--config", file.to_str().unwrap()]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("Mini v0.4.2"), "{out}");
    let target = root.join("wf.yml");
    let (code, _, err) = cli(&["workflow", "--uses", "TheETR/VersionLoom-Private@v0", "--out", target.to_str().unwrap()]);
    assert_eq!(code, 0, "{err}");
    let text = std::fs::read_to_string(&target).unwrap();
    assert!(text.contains("uses: TheETR/VersionLoom-Private@v0"));
    assert!(!text.contains("TheETR/VersionLoom@main"));
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn bad_config_exit_code() {
    let root = project("name = \"x\"\n");
    let (code, _, err) = cli(&["validate", "--config", root.join("versionloom.toml").to_str().unwrap()]);
    assert_eq!(code, 2);
    assert!(err.contains("[version]"), "{err}");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn unknown_command_and_version() {
    assert_eq!(cli(&["frobnicate"]).0, 2);
    let (code, out, _) = cli(&["--version"]);
    assert_eq!(code, 0);
    assert!(out.starts_with("VersionLoom "));
}

#[test]
fn preprocess_applies_per_version_and_puts_sources_back() {
    let text = TOML.replace("patch = \"fabric.mod.json\"", "patch = \"fabric.mod.json\"\npreprocess = [\"src\"]");
    let root = project(&text);
    std::fs::create_dir_all(root.join("src")).unwrap();
    let source = "//#if MC >= 1.20.5\nnew\n//#else\nold\n//#endif\n";
    std::fs::write(root.join("src/Mod.java"), source).unwrap();
    let config = load(&root.join("versionloom.toml")).unwrap();
    let seen = std::cell::RefCell::new(Vec::new());
    let mut runner = |command: &str, cwd: &Path| {
        let mc = command.split('\'').nth(3).unwrap().to_string();
        let compiled = std::fs::read_to_string(cwd.join("src/Mod.java")).unwrap();
        seen.borrow_mut().push((mc.clone(), compiled.split_whitespace().collect::<Vec<_>>().join(" ")));
        std::fs::create_dir_all(cwd.join("out")).unwrap();
        std::fs::write(cwd.join("out/mini.jar"), jar(&[("fabric.mod.json", &mod_json(&mc)), ("Mod.class", compiled.as_bytes())])).unwrap();
        0
    };
    let out = root.join("vl-out");
    let results = run_batch(&config, &batch(&["1.20.4", "1.21"]), "0.4.2", &out, &mut runner, &mut |_| {}, &mut |_| {}).unwrap();
    assert!(results.iter().all(|r| r.status == "built"), "{results:?}");
    assert_eq!(seen.into_inner(), vec![("1.20.4".to_string(), "old".to_string()), ("1.21".to_string(), "new".to_string())]);
    assert_eq!(std::fs::read_to_string(root.join("src/Mod.java")).unwrap(), source);
    assert!(!root.join(".versionloom-preprocess").exists());
    // Different code, so the two versions cannot share a jar.
    assert_ne!(results[0].fingerprint, results[1].fingerprint);
    let _ = std::fs::remove_dir_all(&root);
}
