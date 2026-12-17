// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! Setting a project up: `versionloom init`, the token check of `versionloom stores`, and the files a
//! project uses to call VersionLoom.

mod common;

use std::path::{Path, PathBuf};

use serde_json::json;
use versionloom::init::{self, BuildTool};
use versionloom::stores;
use versionloom::upload::Http;
use versionloom::Result;

fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("vl-init-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (path, text) in files {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

const FABRIC_MOD: &str = r#"{"schemaVersion":1,"id":"stacks","version":"${version}","depends":{"minecraft":">=1.20.5","fabricloader":">=0.15"}}"#;

#[test]
fn init_finds_a_paper_plugin_and_a_fabric_mod() {
    let dir = project(
        "two",
        &[
            ("settings.gradle", "rootProject.name = 'Stacks'\ninclude 'paper', 'fabric'\n"),
            ("gradlew", "#!/bin/sh\n"),
            ("gradle.properties", "mod_version=1.4.0\nminecraft_version=1.21.1\nloader_version=0.16.14\nfabric_version=0.102.0+1.21.1\n"),
            ("paper/build.gradle", "plugins { id 'java' }\n"),
            ("paper/src/main/resources/plugin.yml", "name: Stacks\nmain: a.B\napi-version: '1.16'\nfolia-supported: true\n"),
            ("fabric/build.gradle", "dependencies { minecraft \"com.mojang:minecraft:${project.minecraft_version}\"\n modImplementation \"net.fabricmc.fabric-api:fabric-api:${project.fabric_version}\" }\n"),
            ("fabric/src/main/resources/fabric.mod.json", FABRIC_MOD),
        ],
    );
    let p = init::detect(&dir).unwrap();
    assert_eq!(p.name, "Stacks");
    assert_eq!(p.tool, BuildTool::Gradle { wrapper: true, kotlin: false });
    let platforms: Vec<(&str, &str)> = p.found.iter().map(|f| (f.project.as_str(), f.platform.as_str())).collect();
    assert_eq!(platforms, vec![("paper", "paper"), ("fabric", "fabric")]);
    assert_eq!(p.found[0].loaders, vec!["folia"]);
    assert_eq!(p.found[0].minimum.as_deref(), Some("1.16"));
    assert_eq!(p.found[1].minimum.as_deref(), Some("1.20.5"));
    assert_eq!(p.version.as_ref().unwrap().0, "gradle.properties");

    let text = init::config_text(&p);
    // What init writes is a config VersionLoom reads without complaint.
    let config = versionloom::config::parse_str(&text, &dir).unwrap();
    let ids: Vec<&str> = config.targets.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec!["paper", "fabric"]);
    let fabric = config.target("fabric");
    assert!(fabric.fabric_api);
    for wanted in ["-Pminecraft_version={{minecraft}}", "-Ploader_version={{fabric_loader}}", "-Pfabric_version={{fabric_api}}", "chmod +x ./gradlew"] {
        assert!(fabric.command.contains(wanted), "{wanted} missing from {}", fabric.command);
    }
    // The EULA is the person's to accept, so init never does.
    assert!(config.smoke.is_none());
    assert!(text.contains("# [smoke]"));

    // Files are written once; a second run needs --force.
    let written = init::run(&dir, "TheETR/VersionLoom/.github/workflows/versionloom.yml@v3", false, false, None).unwrap();
    assert_eq!(written, vec!["versionloom.toml", ".github/workflows/versionloom.yml"]);
    let workflow = std::fs::read_to_string(dir.join(".github/workflows/versionloom.yml")).unwrap();
    assert!(workflow.contains("uses: TheETR/VersionLoom/.github/workflows/versionloom.yml@v3\n    secrets: inherit"));
    assert!(init::run(&dir, "x", false, false, None).unwrap_err().to_string().contains("--force"));
    assert!(init::run(&dir, "x", true, false, None).is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn init_knows_the_other_loaders() {
    let neo = project(
        "neo",
        &[
            ("build.gradle.kts", "plugins { id(\"net.neoforged.moddev\") version \"2.0.0\" }\n"),
            ("gradle.properties", "mod_version=2.0.0\nminecraft_version=1.21.1\nneo_version=21.1.200\n"),
            ("src/main/resources/META-INF/neoforge.mods.toml", "modLoader=\"javafml\"\n[[mods]]\nmodId=\"stacks\"\n[[dependencies.stacks]]\nmodId=\"minecraft\"\nversionRange=\"[1.21,)\"\n"),
        ],
    );
    let p = init::detect(&neo).unwrap();
    assert_eq!(p.tool, BuildTool::Gradle { wrapper: false, kotlin: true });
    assert_eq!(p.found[0].platform, "neoforge");
    let config = versionloom::config::parse_str(&init::config_text(&p), &neo).unwrap();
    assert!(config.targets[0].command.contains("-Pneo_version={{neoforge}}"), "{}", config.targets[0].command);

    let proxy = project("velocity", &[("pom.xml", "<project><artifactId>proxyplugin</artifactId><dependencies>com.velocitypowered</dependencies></project>"), ("src/main/resources/velocity-plugin.json", "{\"id\":\"p\"}")]);
    let p = init::detect(&proxy).unwrap();
    assert_eq!((p.tool.clone(), p.found[0].platform.as_str()), (BuildTool::Maven, "velocity"));
    versionloom::config::parse_str(&init::config_text(&p), &proxy).unwrap();

    let quilt = project("quilt", &[("build.gradle", ""), ("src/main/resources/quilt.mod.json", "{\"quilt_loader\":{\"id\":\"q\"}}")]);
    assert_eq!(init::detect(&quilt).unwrap().found[0].platform, "quilt");

    let empty = project("empty", &[("build.gradle", "")]);
    let p = init::detect(&empty).unwrap();
    assert!(p.found.is_empty() && !p.hints.is_empty());
    versionloom::config::parse_str(&init::config_text(&p), &empty).unwrap();

    assert!(init::detect(&project("nothing", &[("README.md", "")])).unwrap_err().to_string().contains("no Gradle or Maven build"));
    for d in [neo, proxy, quilt, empty] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn the_reusable_workflow_follows_the_major_version() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let reusable = std::fs::read_to_string(root.join(".github/workflows/versionloom.yml")).unwrap();
    let major = versionloom::cli::major_tag();
    assert!(reusable.contains(&format!("default: '{major}'")), "the reusable workflow should check out VersionLoom {major} by default");
    assert!(reusable.contains("workflow_call:"));
    for secret in ["MODRINTH_TOKEN", "CURSEFORGE_TOKEN", "HANGAR_TOKEN"] {
        assert!(reusable.contains(&format!("{secret}:")), "{secret}");
    }
    let caller = init::caller_workflow(&format!("TheETR/VersionLoom/.github/workflows/versionloom.yml@{major}"), "build/vl.toml");
    assert!(caller.contains("    with:\n      config: build/vl.toml\n"));
    assert!(!init::caller_workflow("x@v1", "versionloom.toml").contains("with:"));
}

/// Answers like the stores' read-only endpoints do.
struct Stores {
    refuse: bool,
    asked: Vec<String>,
}

impl Http for Stores {
    fn send(&mut self, method: &str, url: &str, _headers: &[(String, String)], _body: Option<(String, Vec<u8>)>) -> Result<Vec<u8>> {
        self.asked.push(format!("{method} {url}"));
        if self.refuse {
            return Err(versionloom::Error::Http { url: url.into(), status: Some(401), message: "bad token".into() });
        }
        let answer = if url.ends_with("/v2/user") {
            json!({"id": "U1", "username": "efe"})
        } else if url.ends_with("/project/stacks") {
            json!({"title": "Stacks", "team": "T1", "project_type": "mod"})
        } else if url.ends_with("/project/missing") {
            return Err(versionloom::Error::Http { url: url.into(), status: Some(404), message: "not found".into() });
        } else if url.ends_with("/team/T1/members") {
            json!([{"user": {"id": "U2"}, "permissions": 1}, {"user": {"id": "U1"}, "permissions": 1023}])
        } else if url.ends_with("/api/game/versions") {
            json!([{"id": 1}, {"id": 2}])
        } else if url.contains("/authenticate?apiKey=") {
            json!({"token": "jwt"})
        } else if url.ends_with("/projects/Stacks") {
            json!({"name": "Stacks", "namespace": {"owner": "efe"}})
        } else {
            panic!("unexpected request {method} {url}")
        };
        Ok(serde_json::to_vec(&answer).unwrap())
    }
}

fn store(platform: &str, project: &str) -> versionloom::config::Store {
    let config = common::config_with(&format!("[upload.{platform}]\nproject = \"{project}\"\n")).unwrap();
    config.upload.stores.into_iter().next().unwrap()
}

#[test]
fn stores_checks_tokens_without_changing_anything() {
    let mut http = Stores { refuse: false, asked: vec![] };
    let all = [store("modrinth", "stacks"), store("curseforge", "123"), store("hangar", "Stacks")];
    let token = |p: &str| (p != "hangar").then(|| "secret".to_string());
    let checks = stores::run(&all, &token, &mut http).unwrap();
    assert!(checks[0].ok, "{:?}", checks[0]);
    assert!(checks[0].lines.iter().any(|l| l == "efe may upload to \"Stacks\" (mod)"), "{:?}", checks[0]);
    assert!(checks[1].ok);
    assert!(!checks[2].ok);
    assert_eq!(checks[2].lines, vec!["no HANGAR_TOKEN is set, so nothing is sent there"]);
    // Only reads.
    assert!(http.asked.iter().all(|a| a.starts_with("GET ")), "{:?}", http.asked);

    let missing = stores::run(&[store("modrinth", "missing")], &token, &mut http).unwrap();
    assert!(!missing[0].ok && missing[0].lines[1].contains("no project \"missing\""));
    let hangar = stores::run(&[store("hangar", "Stacks")], &|_| Some("k".into()), &mut http).unwrap();
    assert!(hangar[0].ok && hangar[0].lines[1].contains("by efe"), "{:?}", hangar[0]);

    let mut refusing = Stores { refuse: true, asked: vec![] };
    let refused = stores::run(&all[..1], &token, &mut refusing).unwrap();
    assert!(refused[0].lines[0].contains("turned the token down"));
    // Without [upload], each store whose token is set is checked.
    let mut http = Stores { refuse: false, asked: vec![] };
    let found = stores::run(&[], &|p| (p == "curseforge").then(|| "t".into()), &mut http).unwrap();
    assert_eq!(found.iter().map(|c| c.store.as_str()).collect::<Vec<_>>(), vec!["curseforge"]);
}

#[test]
fn yarn_takes_the_highest_build() {
    let list = json!([{"version": "1.21.1+build.2", "build": 2}, {"version": "1.21.1+build.3", "build": 3}, {"version": "1.21.1+build.1", "build": 1}]);
    assert_eq!(versionloom::platforms::yarn_pick(&list).as_deref(), Some("1.21.1+build.3"));
    assert_eq!(versionloom::platforms::yarn_pick(&json!([])), None);
}
