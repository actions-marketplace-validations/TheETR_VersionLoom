// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! Fabric Labs end to end with javac and java: the self-test mod (tests/labs-fabric), built for 1.21.1,
//! is carried to an "older Minecraft" whose Identifier has no of(), then run there, where the JVM
//! verifies every rewritten class. The real servers are the self-test's job; this runs offline.
//! Skipped when no JDK is on PATH.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use versionloom::classfile::ClassFile;
use versionloom::labs::{self, ClassInfo, Index, Outcome};
use versionloom::labs_fabric::{self, Settings, CHECKED};

/// The JDK that javac on PATH belongs to.
fn jdk_home() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let javac = std::env::split_paths(&path).map(|d| d.join("javac")).find(|p| p.is_file())?;
    Some(std::fs::canonicalize(javac).ok()?.parent()?.parent()?.to_path_buf())
}

fn run(cmd: &mut Command) -> String {
    let out = cmd.env_remove("JAVA_TOOL_OPTIONS").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{cmd:?} failed:\n{text}");
    text
}

fn write(root: &Path, files: &[(&str, &str)]) -> Vec<PathBuf> {
    files
        .iter()
        .map(|(path, text)| {
            let p = root.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text).unwrap();
            p
        })
        .collect()
}

#[test]
fn the_self_test_mod_runs_on_an_older_identifier_after_labs() {
    let Some(home) = jdk_home() else {
        eprintln!("no JDK on PATH, skipped");
        return;
    };
    let dir = std::env::temp_dir().join(format!("versionloom-fabric-labs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/labs-fabric");
    run(Command::new(fixture.join("build.sh")).arg(&home));
    let built = std::fs::read_dir(fixture.join("out")).unwrap().next().unwrap().unwrap().path();

    // The older version: Identifier has its public constructors and toString, but no of().
    let old = write(&dir.join("old-src"), &[
        ("net/fabricmc/api/ModInitializer.java", "package net.fabricmc.api; public interface ModInitializer { void onInitialize(); }"),
        (
            "net/minecraft/class_2960.java",
            "package net.minecraft; public class class_2960 { private final String n, p; \
             public class_2960(String n, String p) { this.n = n; this.p = p; } \
             public class_2960(String id) { this(\"minecraft\", id); } \
             public String toString() { return n + \":\" + p; } }",
        ),
        (
            "Runner.java",
            "public class Runner { public static void main(String[] a) { \
             dev.versionloom.labs.Fixture.seen(); new dev.versionloom.labs.Fixture().onInitialize(); } }",
        ),
    ]);
    let old_classes = dir.join("old");
    std::fs::create_dir_all(&old_classes).unwrap();
    // Runner is compiled against the carried jar, as the server's loader would call it.
    run(Command::new(home.join("bin/javac")).args(["--release", "17", "-nowarn", "-d"]).arg(&old_classes).args(&old[..2]));

    let mut index = Index::new("1.20.1");
    index.checked = CHECKED.iter().map(|s| s.to_string()).collect();
    index.checked.retain(|p| p != "net/fabricmc/fabric/");
    let identifier = ClassFile::parse(&std::fs::read(old_classes.join("net/minecraft/class_2960.class")).unwrap()).unwrap();
    index.classes.insert("net/minecraft/class_2960".into(), ClassInfo::of(&identifier));
    let home_text = home.to_string_lossy().into_owned();
    let java = labs::jdk_release_index(17, &|k| (k == "VERSIONLOOM_JDK_HOME").then(|| home_text.clone()));
    let has_java = java.is_some();
    if let Some(java) = java {
        index.set_jdk(Arc::new(java));
    }

    let settings = Settings { minecraft: "1.20.1".into(), fabric_api: None, java: 17 };
    let (carried, report) = labs_fabric::backport(&std::fs::read(&built).unwrap(), "fixture.jar", &index, &settings).unwrap();
    let text = report.markdown();
    eprintln!("{text}");
    assert_eq!(report.count(Outcome::Shimmed), 1, "{text}");
    assert_eq!(report.count(Outcome::TurnedOff), 1, "{text}");
    assert_eq!(report.count(Outcome::Unresolved), 0, "{text}");
    assert!(text.contains("NewMixin"), "{text}");
    if has_java {
        assert!(!text.contains("No JDK newer"), "{text}");
    }

    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(carried.clone())).unwrap();
    let mut read = |name: &str| {
        let mut out = Vec::new();
        std::io::Read::read_to_end(&mut archive.by_name(name).unwrap(), &mut out).unwrap();
        out
    };
    let config: serde_json::Value = serde_json::from_slice(&read("versionloom_labs.mixins.json")).unwrap();
    assert_eq!(config["mixins"], serde_json::json!(["GoodMixin"]));
    assert_eq!(config["compatibilityLevel"], "JAVA_17");
    let meta: serde_json::Value = serde_json::from_slice(&read("fabric.mod.json")).unwrap();
    assert_eq!(meta["depends"]["minecraft"], "1.20.1");
    assert_eq!(meta["depends"]["java"], ">=17");
    assert_eq!(ClassFile::parse(&read("dev/versionloom/labs/Fixture.class")).unwrap().major, 61);
    assert!(String::from_utf8(read(labs::REPORT_ENTRY)).unwrap().contains("NewMixin"));

    // Run it on the older Identifier with a Java 17 class check: of() is the built-in stand-in now.
    let jar = dir.join("carried.jar");
    std::fs::write(&jar, carried).unwrap();
    let cp = format!("{}:{}", jar.display(), old_classes.display());
    run(Command::new(home.join("bin/javac")).args(["--release", "17", "-nowarn", "-cp", &cp, "-d"]).arg(&old_classes).arg(&old[2]));
    let out = run(Command::new(home.join("bin/java")).args(["-Xverify:all", "-cp", &cp, "Runner"]));
    assert!(out.contains("VersionLoom Labs fixture works: versionloom:labs"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}
