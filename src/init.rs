// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! `versionloom init`: look at a project, find its plugins and mods, and write a versionloom.toml and
//! the GitHub Actions workflow that runs VersionLoom.
//!
//! Detection only reads files. What it cannot know for sure (a build command, the oldest Minecraft
//! version the code compiles for) is written with a comment that says so.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::{fail, versions, Result};

/// One plugin or mod found in the project.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// Gradle project path ("" for the root project, "fabric" for :fabric)
    pub project: String,
    /// paper | folia | velocity | fabric | quilt | neoforge | forge
    pub platform: String,
    /// The file that gave it away, relative to the project root
    pub evidence: String,
    /// Extra loaders the jar declares (Folia for a Paper plugin)
    pub loaders: Vec<String>,
    /// Oldest Minecraft version the project names, if any
    pub minimum: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BuildTool {
    Gradle { wrapper: bool, kotlin: bool },
    Maven,
}

/// Everything `init` found out about a project.
#[derive(Debug, Clone)]
pub struct Project {
    pub name: String,
    pub tool: BuildTool,
    pub found: Vec<Found>,
    /// (file, pattern) that reads the plugin version
    pub version: Option<(String, String)>,
    /// gradle.properties, as read
    pub properties: BTreeMap<String, String>,
    /// A changelog file at the root, for [release] changelog
    pub changelog: Option<String>,
    /// Hints for the person, printed after the files are written
    pub hints: Vec<String>,
}

fn read(root: &Path, rel: &str) -> Option<String> {
    std::fs::read_to_string(root.join(rel)).ok()
}

/// gradle.properties as key = value pairs.
pub fn properties(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with('!'))
        .filter_map(|l| l.split_once(['=', ':']).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())))
        .collect()
}

/// Gradle subprojects named by include(...) in settings.gradle or settings.gradle.kts, as paths.
pub fn includes(settings: &str) -> Vec<String> {
    let mut out = Vec::new();
    let line = regex::Regex::new(r#"(?m)^\s*include\s*\(?\s*(.+?)\)?\s*$"#).unwrap();
    let name = regex::Regex::new(r#"["']:?([A-Za-z0-9_.:\-]+)["']"#).unwrap();
    for caps in line.captures_iter(settings) {
        for n in name.captures_iter(&caps[1]) {
            let path = n[1].replace(':', "/");
            if !out.contains(&path) {
                out.push(path);
            }
        }
    }
    out
}

/// rootProject.name from the settings file.
pub fn root_name(settings: &str) -> Option<String> {
    let re = regex::Regex::new(r#"rootProject\.name\s*=\s*["']([^"']+)["']"#).unwrap();
    re.captures(settings).map(|c| c[1].to_string())
}

/// A name VersionLoom can use in file names: letters, digits, '.', '_' and '-'.
pub fn clean_name(raw: &str) -> String {
    let mut out: String = raw.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '-' }).collect();
    while out.starts_with(|c: char| !c.is_ascii_alphanumeric()) {
        out.remove(0);
    }
    if out.is_empty() {
        "MyProject".into()
    } else {
        out
    }
}

/// The oldest release version a version range or requirement names: ">=1.20.4" → 1.20.4,
/// "~1.21" → 1.21, "[1.20.1,1.21)" → 1.20.1, "1.21.x" → 1.21.
pub fn oldest_named(text: &str) -> Option<String> {
    let re = regex::Regex::new(r"\d+\.\d+(?:\.\d+)?").unwrap();
    let mut found: Vec<String> = re.find_iter(text).map(|m| m.as_str().to_string()).filter(|v| versions::is_release(v)).collect();
    found.sort_by(|a, b| versions::cmp(a, b));
    found.into_iter().next()
}

/// Project properties a build script reads: providers.gradleProperty("x"), findProperty("x"), property("x").
pub fn script_properties(script: &str) -> Vec<String> {
    let re = regex::Regex::new(r#"(?:gradleProperty|findProperty|hasProperty|property)\(\s*["']([A-Za-z_][A-Za-z0-9_.]*)["']"#).unwrap();
    let mut out: Vec<String> = re.captures_iter(script).map(|c| c[1].to_string()).collect();
    out.dedup();
    out
}

/// Which platform a resources folder belongs to, from the files in it.
fn detect_resources(root: &Path, project: &str, build_script: &str) -> Vec<Found> {
    let base = if project.is_empty() { PathBuf::new() } else { PathBuf::from(project) };
    let res = base.join("src/main/resources");
    let rel = |name: &str| res.join(name).to_string_lossy().replace('\\', "/");
    let mut out = Vec::new();
    let found = |platform: &str, evidence: String, minimum: Option<String>, loaders: Vec<String>| Found {
        project: project.to_string(),
        platform: platform.into(),
        evidence,
        loaders,
        minimum,
    };

    if let Some(text) = read(root, &rel("quilt.mod.json")) {
        let json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let minimum = json["quilt_loader"]["depends"]
            .as_array()
            .and_then(|d| d.iter().find(|x| x["id"] == "minecraft"))
            .and_then(|x| x["versions"].as_str().map(String::from).or_else(|| Some(x["versions"].to_string())))
            .and_then(|v| oldest_named(&v));
        out.push(found("quilt", rel("quilt.mod.json"), minimum, vec![]));
    } else if let Some(text) = read(root, &rel("fabric.mod.json")) {
        let json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let minimum = match &json["depends"]["minecraft"] {
            Value::String(s) => oldest_named(s),
            Value::Array(a) => a.iter().filter_map(|x| x.as_str()).filter_map(oldest_named).min_by(|a, b| versions::cmp(a, b)),
            _ => None,
        };
        out.push(found("fabric", rel("fabric.mod.json"), minimum, vec![]));
    }
    let neo_script = build_script.contains("net.neoforged");
    if let Some(text) = read(root, &rel("META-INF/neoforge.mods.toml")) {
        out.push(found("neoforge", rel("META-INF/neoforge.mods.toml"), mods_toml_minimum(&text), vec![]));
    } else if let Some(text) = read(root, &rel("META-INF/mods.toml")) {
        // NeoForge for Minecraft 1.20.2 to 1.20.4 still used mods.toml.
        let platform = if neo_script { "neoforge" } else { "forge" };
        out.push(found(platform, rel("META-INF/mods.toml"), mods_toml_minimum(&text), vec![]));
    }
    for name in ["paper-plugin.yml", "plugin.yml"] {
        if let Some(text) = read(root, &rel(name)) {
            let api = regex::Regex::new(r#"(?m)^api-version:\s*['"]?([0-9.]+)"#).unwrap();
            let minimum = api.captures(&text).map(|c| c[1].to_string()).filter(|v| versions::is_release(v));
            let folia = regex::Regex::new(r"(?m)^folia-supported:\s*true").unwrap().is_match(&text);
            let loaders = if folia { vec!["folia".to_string()] } else { vec![] };
            out.push(found("paper", rel(name), minimum, loaders));
            break;
        }
    }
    if let Some(_text) = read(root, &rel("velocity-plugin.json")) {
        out.push(found("velocity", rel("velocity-plugin.json"), None, vec![]));
    } else if build_script.contains("com.velocitypowered") {
        let script = if project.is_empty() { "build.gradle".to_string() } else { format!("{project}/build.gradle") };
        out.push(found("velocity", script, None, vec![]));
    }
    out
}

/// The oldest Minecraft version a mods.toml's minecraft dependency allows, when it names one.
fn mods_toml_minimum(text: &str) -> Option<String> {
    let table: toml::Table = text.parse().ok()?;
    let deps = table.get("dependencies")?.as_table()?;
    for list in deps.values() {
        for dep in list.as_array().into_iter().flatten() {
            if dep.get("modId").and_then(|m| m.as_str()) == Some("minecraft") {
                if let Some(range) = dep.get("versionRange").and_then(|r| r.as_str()) {
                    return oldest_named(range);
                }
            }
        }
    }
    None
}

/// Where the plugin version lives: (file, pattern).
fn version_source(root: &Path, props: &BTreeMap<String, String>, tool: &BuildTool) -> Option<(String, String)> {
    for key in ["mod_version", "plugin_version", "version", "project_version"] {
        if props.contains_key(key) {
            return Some(("gradle.properties".into(), format!(r"^{}\s*=\s*(\S+)", regex::escape(key))));
        }
    }
    match tool {
        BuildTool::Gradle { kotlin, .. } => {
            let file = if *kotlin { "build.gradle.kts" } else { "build.gradle" };
            let text = read(root, file)?;
            let re = regex::Regex::new(r#"(?m)^\s*version\s*=\s*["']([^"']+)["']"#).unwrap();
            re.is_match(&text).then(|| (file.to_string(), r#"version\s*=\s*["']([^"']+)["']"#.to_string()))
        }
        BuildTool::Maven => {
            let text = read(root, "pom.xml")?;
            // The project's own <version>, which comes after </parent> when there is a parent.
            let start = text.find("</parent>").unwrap_or(0);
            text[start..].contains("<version>").then(|| ("pom.xml".to_string(), r"(?s)(?:</parent>.*?)?<version>([^<]+)</version>".to_string()))
        }
    }
}

/// Look at the project in `root`.
pub fn detect(root: &Path) -> Result<Project> {
    let kts = root.join("build.gradle.kts").is_file() || root.join("settings.gradle.kts").is_file();
    let gradle = kts || root.join("build.gradle").is_file() || root.join("settings.gradle").is_file();
    let tool = if gradle {
        BuildTool::Gradle { wrapper: root.join("gradlew").is_file(), kotlin: kts }
    } else if root.join("pom.xml").is_file() {
        BuildTool::Maven
    } else {
        return Err(fail!(
            "{} has no Gradle or Maven build (build.gradle, build.gradle.kts, settings.gradle or pom.xml). Run versionloom init at the root of your project.",
            root.display()
        ));
    };
    let settings = read(root, "settings.gradle.kts").or_else(|| read(root, "settings.gradle")).unwrap_or_default();
    let mut props = read(root, "gradle.properties").map(|t| properties(&t)).unwrap_or_default();
    let mut hints = Vec::new();
    let mut projects = vec![String::new()];
    projects.extend(includes(&settings));
    let mut found = Vec::new();
    for p in &projects {
        let dir = if p.is_empty() { root.to_path_buf() } else { root.join(p) };
        let script = read(&dir, "build.gradle.kts").or_else(|| read(&dir, "build.gradle")).or_else(|| read(&dir, "pom.xml")).unwrap_or_default();
        found.extend(detect_resources(root, p, &script));
        for name in script_properties(&script) {
            props.entry(name).or_default();
        }
    }
    if settings.contains("stonecutter") {
        hints.push("This project uses Stonecutter. Point each per-version command at the matching Stonecutter version (for example ./gradlew \"Set active project to {{minecraft}}\" build), see the docs' Stonecutter page.".into());
    }
    if found.is_empty() {
        hints.push("No plugin.yml, paper-plugin.yml, velocity-plugin.json, fabric.mod.json, quilt.mod.json or mods.toml was found under src/main/resources, so a generic target was written. Set its platform and command by hand.".into());
    }
    let name = root_name(&settings)
        .or_else(|| {
            let text = read(root, "pom.xml")?;
            let re = regex::Regex::new(r"<artifactId>([^<]+)</artifactId>").unwrap();
            let start = text.find("</parent>").unwrap_or(0);
            re.captures(&text[start..]).map(|c| c[1].to_string())
        })
        .or_else(|| root.canonicalize().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string())))
        .unwrap_or_else(|| "MyProject".into());
    let version = version_source(root, &props, &tool);
    if version.is_none() {
        hints.push("The plugin version was not found in gradle.properties, the build script or pom.xml. Set [version] by hand.".into());
    }
    let changelog = ["CHANGELOG.md", "changelog.md", "CHANGES.md"].iter().find(|f| root.join(f).is_file()).map(|f| f.to_string());
    Ok(Project { name: clean_name(&name), tool, found, version, properties: props, changelog, hints })
}

// ----------------------------------------------------------------------------- writing the config

fn quote(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

/// The first gradle.properties key of these that the project has.
fn prop<'a>(props: &BTreeMap<String, String>, keys: &[&'a str]) -> Option<&'a str> {
    keys.iter().copied().find(|k| props.contains_key(*k))
}

fn gradle_cmd(tool: &BuildTool) -> &'static str {
    match tool {
        BuildTool::Gradle { wrapper: true, .. } => "./gradlew",
        _ => "gradle",
    }
}

/// The build command and artifact pattern for one found target.
fn command_for(project: &Project, f: &Found) -> (String, String, Vec<String>) {
    let mut todo = Vec::new();
    let dir = if f.project.is_empty() { String::new() } else { format!("{}/", f.project) };
    let task_prefix = if f.project.is_empty() { String::new() } else { format!(":{}:", f.project.replace('/', ":")) };
    if project.tool == BuildTool::Maven {
        return ("mvn -B -q package -DskipTests".into(), format!("{dir}target/*.jar"), todo);
    }
    let gradle = gradle_cmd(&project.tool);
    let per_version = matches!(f.platform.as_str(), "fabric" | "quilt" | "neoforge" | "forge");
    let mut cmd = if per_version {
        format!("{gradle} {task_prefix}clean {task_prefix}build --stacktrace")
    } else {
        format!("{gradle} {task_prefix}build --stacktrace")
    };
    if per_version {
        let props = &project.properties;
        let mut pass = |keys: &[&str], value: &str, what: &str| match prop(props, keys) {
            Some(k) => cmd.push_str(&format!(" -P{k}={value}")),
            None => todo.push(format!("pass the {what} ({value}) to your build")),
        };
        pass(&["minecraft_version", "mc_version", "minecraftVersion", "minecraft"], "{{minecraft}}", "Minecraft version");
        if prop(props, &["java_version", "javaVersion"]).is_some() {
            pass(&["java_version", "javaVersion"], "{{java}}", "Java version");
        }
        match f.platform.as_str() {
            "fabric" => {
                pass(&["loader_version", "fabric_loader_version", "fabricLoaderVersion"], "{{fabric_loader}}", "Fabric Loader version");
                if prop(props, &["fabric_version", "fabric_api_version", "fabricApiVersion", "fabric_api"]).is_some() {
                    pass(&["fabric_version", "fabric_api_version", "fabricApiVersion", "fabric_api"], "{{fabric_api}}", "Fabric API version");
                }
                if prop(props, &["yarn_mappings", "yarn_version"]).is_some() {
                    pass(&["yarn_mappings", "yarn_version"], "{{yarn}}", "Yarn mappings");
                }
            }
            "quilt" => {
                pass(&["loader_version", "quilt_loader_version"], "{{quilt_loader}}", "Quilt Loader version");
                if prop(props, &["fabric_version", "qfapi_version", "fabric_api_version"]).is_some() {
                    pass(&["fabric_version", "qfapi_version", "fabric_api_version"], "{{fabric_api}}", "Fabric API version");
                }
            }
            "neoforge" => {
                pass(&["neo_version", "neoforge_version", "neoForgeVersion", "neoforgeVersion"], "{{neoforge}}", "NeoForge version");
                for k in ["minecraft_version_range", "neo_version_range", "parchment_minecraft_version", "parchment_mappings_version"] {
                    if props.contains_key(k) {
                        todo.push(format!("gradle.properties sets {k}; it is not passed per Minecraft version, check that your build still fits"));
                    }
                }
            }
            "forge" => {
                pass(&["forge_version", "forgeVersion"], "{{forge}}", "Forge version");
                for k in ["minecraft_version_range", "forge_version_range", "mapping_version"] {
                    if props.contains_key(k) {
                        todo.push(format!("gradle.properties sets {k}; it is not passed per Minecraft version, check that your build still fits"));
                    }
                }
            }
            _ => {}
        }
        cmd.push_str(" -Porg.gradle.java.installations.fromEnv=JAVA_HOME_{{jdk}}_X64");
    }
    if matches!(project.tool, BuildTool::Gradle { wrapper: true, .. }) {
        cmd = format!("chmod +x ./gradlew && {cmd}");
    }
    (cmd, format!("{dir}build/libs/*.jar"), todo)
}

fn target_id(f: &Found, taken: &[String]) -> String {
    let mut id = f.platform.clone();
    if taken.contains(&id) {
        let p = f.project.to_ascii_lowercase().replace(['/', '_', '.'], "-");
        id = if p.is_empty() { format!("{}-root", f.platform) } else { format!("{}-{p}", f.platform) };
    }
    id
}

/// The text of versionloom.toml for a detected project.
pub fn config_text(project: &Project) -> String {
    let mut s = String::new();
    s.push_str("# VersionLoom: one release for every Minecraft version this project supports.\n");
    s.push_str("# Written by `versionloom init`. Every key is explained at https://theetr.github.io/VersionLoom/configuration\n");
    s.push_str("# Check it with `versionloom validate`, then run the workflow once by hand with dry_run on.\n\n");
    s.push_str(&format!("name = {}\n\n", quote(&project.name)));
    s.push_str("[version]\n");
    match &project.version {
        Some((file, pattern)) => {
            s.push_str(&format!("file = {}\n", quote(file)));
            s.push_str(&format!("pattern = {}\n", quote(pattern)));
        }
        None => s.push_str("value = \"1.0.0\"                          # TODO: or file = \"...\" and pattern = \"...\"\n"),
    }
    if let Some(file) = &project.changelog {
        s.push_str(&format!("\n[release]\nchangelog = {}               # its section for each plugin version goes into the release notes\n", quote(file)));
    }
    let mut ids: Vec<String> = Vec::new();
    let targets: Vec<&Found> = project.found.iter().collect();
    if targets.is_empty() {
        s.push_str("\n[[target]]\nid = \"main\"\nplatform = \"any\"                          # TODO: paper, folia, velocity, fabric, quilt, neoforge or forge\nbuild = \"once\"\n");
        let cmd = match project.tool {
            BuildTool::Maven => "mvn -B -q package -DskipTests",
            _ => "./gradlew build",
        };
        s.push_str(&format!("command = {}\nartifact = \"build/libs/*.jar\"\n", quote(cmd)));
        return s;
    }
    for f in targets {
        let id = target_id(f, &ids);
        ids.push(id.clone());
        let per_version = matches!(f.platform.as_str(), "fabric" | "quilt" | "neoforge" | "forge");
        let (command, artifact, todo) = command_for(project, f);
        s.push_str(&format!("\n# Found from {}\n[[target]]\n", f.evidence));
        s.push_str(&format!("id = {}\n", quote(&id)));
        s.push_str(&format!("platform = {}\n", quote(&f.platform)));
        s.push_str(&format!("build = {}\n", quote(if per_version { "per-version" } else { "once" })));
        let (label, install_to) = match f.platform.as_str() {
            "paper" => ("Paper, Spigot or Purpur server", "plugins/"),
            "folia" => ("Folia server", "plugins/"),
            "velocity" => ("Velocity proxy", "plugins/"),
            "fabric" => ("Fabric", "mods/"),
            "quilt" => ("Quilt", "mods/"),
            "neoforge" => ("NeoForge", "mods/"),
            _ => ("Forge", "mods/"),
        };
        s.push_str(&format!("label = {}\ninstall_to = {}\n", quote(label), quote(install_to)));
        if f.platform == "paper" {
            let mut loaders = vec!["paper", "spigot", "bukkit", "purpur"];
            if f.loaders.iter().any(|l| l == "folia") {
                loaders.push("folia");
            }
            s.push_str(&format!("loaders = [{}]\n", loaders.iter().map(|l| quote(l)).collect::<Vec<_>>().join(", ")));
        }
        match (&f.minimum, f.platform.as_str()) {
            (_, "velocity") => {}
            (Some(m), _) => s.push_str(&format!("minimum = {}{}\n", quote(m), if per_version { "                     # the oldest version this code builds for" } else { "" })),
            (None, _) => match prop(&project.properties, &["minecraft_version", "mc_version"]).and_then(|k| project.properties.get(k)) {
                Some(v) if versions::is_release(v) => s.push_str(&format!("minimum = {}                     # TODO: lower it if older versions build too\n", quote(v))),
                _ => s.push_str("# minimum = \"1.20.1\"                     # TODO: the oldest Minecraft version this builds for\n"),
            },
        }
        if per_version {
            s.push_str("jdk = \"game\"                               # the Java each Minecraft version needs...\n");
            s.push_str("jdk_min = 17                               # ...but at least this\n");
            s.push_str("run_jdk = 21                               # Gradle itself runs on this JDK\n");
            if f.platform == "fabric" {
                s.push_str("fabric_api = ");
                s.push_str(if command.contains("{{fabric_api}}") { "true\n" } else { "false\n" });
                s.push_str("wait_days = 14                             # a new hotfix may wait this long for Fabric API\n");
            }
            if f.platform == "quilt" {
                s.push_str(&format!("fabric_api = {}\n", command.contains("{{fabric_api}}")));
            }
        } else {
            s.push_str("jdk = 21\n");
        }
        s.push_str(&format!("command = {}\n", quote(&command)));
        s.push_str(&format!("artifact = {}\n", quote(&artifact)));
        if per_version {
            s.push_str("exclude = [\"*-sources.jar\", \"*-dev.jar\", \"*-javadoc.jar\"]\n");
            let patch = if matches!(f.platform.as_str(), "fabric" | "quilt") { "fabric.mod.json" } else { "mods.toml" };
            if f.platform != "quilt" {
                s.push_str(&format!("patch = {}                  # names exactly the versions a shared jar is released for\n", quote(patch)));
            }
        }
        for t in todo {
            s.push_str(&format!("# TODO: {t}\n"));
        }
    }
    s.push_str("\n# Start a real server with each new jar before it is released. Uncomment to turn it on;\n");
    s.push_str("# eula = true accepts the Minecraft EULA (https://aka.ms/MinecraftEULA) for the test servers.\n");
    s.push_str("# [smoke]\n# eula = true\n");
    s.push_str("\n# Send each new jar on to Modrinth and CurseForge (set the MODRINTH_TOKEN and CURSEFORGE_TOKEN secrets).\n");
    s.push_str("# [upload.modrinth]\n# project = \"your-project-slug\"\n# [upload.curseforge]\n# project = 123456\n");
    s
}

/// The thin workflow that calls VersionLoom's reusable workflow.
pub fn caller_workflow(uses: &str, config_file: &str) -> String {
    let with = if config_file == crate::config::DEFAULT_FILE { String::new() } else { format!("    with:\n      config: {config_file}\n") };
    CALLER.replace("TheETR/VersionLoom/.github/workflows/versionloom.yml@v2", uses).replace("WITH\n", &with)
}

pub const CALLER: &str = r#"name: Release

# Builds and releases this project for every Minecraft version it supports, with VersionLoom
# (https://github.com/TheETR/VersionLoom). Once a day it checks what is new; most days nothing is,
# and the run ends after a few seconds.

on:
  schedule:
    - cron: '23 5 * * *'
  push:
    branches: [main]
    paths: ['versionloom.toml', 'gradle.properties', '**/build.gradle', '**/build.gradle.kts', 'pom.xml']
  workflow_dispatch:
    inputs:
      dry_run:
        description: 'Build, but change no release (the summary lists what would change)'
        type: boolean
        default: false
      rebuild:
        description: 'Build releases again: Minecraft versions, comma-separated, or "all"'
        default: ''

permissions:
  contents: write

concurrency:
  group: versionloom
  cancel-in-progress: false

jobs:
  release:
    uses: TheETR/VersionLoom/.github/workflows/versionloom.yml@v2
    secrets: inherit
WITH
"#;

/// Write the files, or show them. Returns what was written.
pub fn run(root: &Path, uses: &str, force: bool, print_only: bool, full: Option<&str>) -> Result<Vec<String>> {
    let project = detect(root)?;
    let config_path = root.join(crate::config::DEFAULT_FILE);
    let workflow_path = root.join(".github/workflows/versionloom.yml");
    let config = config_text(&project);
    let workflow = match full {
        Some(action) => crate::cli::workflow_text(action, crate::config::DEFAULT_FILE),
        None => caller_workflow(uses, crate::config::DEFAULT_FILE),
    };
    // What was written must at least be read back as a valid config.
    crate::config::parse_str(&config, root).map_err(|e| fail!("the config VersionLoom wrote does not pass its own check ({e}); please report this"))?;
    println!("Project {} ({}):", project.name, match project.tool {
        BuildTool::Maven => "Maven",
        BuildTool::Gradle { kotlin: true, .. } => "Gradle, Kotlin DSL",
        BuildTool::Gradle { .. } => "Gradle",
    });
    for f in &project.found {
        let extra = if f.loaders.is_empty() { String::new() } else { format!(", also {}", f.loaders.join(", ")) };
        let min = f.minimum.as_deref().map(|m| format!(", from Minecraft {m}")).unwrap_or_default();
        println!("  - {} in {}{extra}{min}", f.platform, if f.project.is_empty() { "the root project" } else { &f.project });
    }
    if print_only {
        println!("\n--- {}\n{config}\n--- .github/workflows/versionloom.yml\n{workflow}", crate::config::DEFAULT_FILE);
        return Ok(vec![]);
    }
    let mut written = Vec::new();
    for path in [&config_path, &workflow_path] {
        if path.exists() && !force {
            return Err(fail!("{} already exists; run with --force to replace it, or --print to only show the new text", path.display()));
        }
    }
    for (path, text) in [(&config_path, &config), (&workflow_path, &workflow)] {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, text)?;
        let rel = path.strip_prefix(root).unwrap_or(path).to_string_lossy().to_string();
        written.push(rel);
    }
    println!("\nWrote {}.", written.join(" and "));
    let todos = config.matches("TODO").count();
    if todos > 0 {
        println!("{todos} line(s) in {} are marked TODO: please read them.", crate::config::DEFAULT_FILE);
    }
    for h in &project.hints {
        println!("- {h}");
    }
    println!("\nNext: commit both files, then open Actions → Release → Run workflow with dry_run on to see what VersionLoom would build.");
    Ok(written)
}
