// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! Server tests: start a real server (Paper, Folia, Velocity, Fabric, Quilt, NeoForge or Forge) with a
//! jar that was just built, check that the plugin or mod loaded, and stop it again. Opt-in with [smoke]
//! in versionloom.toml.

use std::collections::{BTreeSet, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{Config, Smoke, Target};
use crate::group::BuildResult;
use crate::plan::{Batch, SmokeRun};
use crate::sources::{get_json, request};
use crate::{fail, jars, versions, Result};

const PAPER_PROJECT: &str = "https://fill.papermc.io/v3/projects/paper";
const FABRIC_META: &str = "https://meta.fabricmc.net/v2";
const FABRIC_MAVEN: &str = "https://maven.fabricmc.net/net/fabricmc/fabric-api";
const FOLIA_PROJECT: &str = "https://fill.papermc.io/v3/projects/folia";
const VELOCITY_PROJECT: &str = "https://fill.papermc.io/v3/projects/velocity";
const QUILT_LOADERS: &str = "https://meta.quiltmc.org/v3/versions/loader";
const QUILT_INSTALLERS: &str = "https://meta.quiltmc.org/v3/versions/installer";
const QUILT_MAVEN: &str = "https://maven.quiltmc.org/repository/release/org/quiltmc";
const NEOFORGE_MAVEN: &str = "https://maven.neoforged.net/releases/net/neoforged/neoforge";
const FORGE_MAVEN: &str = "https://maven.minecraftforge.net/net/minecraftforge/forge";
/// Ports for the test servers; server n of a job listens on FIRST_PORT + n.
const FIRST_PORT: u16 = 30065;

/// How one test server went.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub target: String,
    pub minecraft: String,
    pub java: u32,
    pub passed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Downloading the server (0 when it came from the cache)
    pub setup_seconds: u64,
    /// From starting Java until the server stopped
    pub run_seconds: u64,
}

// ----------------------------------------------------------------------------- reading the jar

/// What was in the plugins or mods folder, for the job log of a failed test: each jar's size and, for a
/// Fabric mod, its id and how many mods it carries inside.
pub fn folder_listing(platform: &str, dir: &Path) -> Vec<String> {
    let mut names: Vec<PathBuf> = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    names.sort();
    names
        .iter()
        .filter(|p| p.is_file())
        .map(|p| {
            let data = std::fs::read(p).unwrap_or_default();
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            match jar_name(platform, &data) {
                Ok(id) if platform == "fabric" || platform == "quilt" => format!("{name}: {} bytes, mod id {id}, {} mods inside", data.len(), nested_jars(&data)),
                Ok(id) => format!("{name}: {} bytes, named {id}", data.len()),
                Err(e) => format!("{name}: {} bytes, {e}", data.len()),
            }
        })
        .collect()
}

/// How many jars a jar carries inside (Fabric's META-INF/jars).
pub(crate) fn nested_jars(data: &[u8]) -> usize {
    zip::ZipArchive::new(std::io::Cursor::new(data))
        .map(|z| z.file_names().filter(|n| n.starts_with("META-INF/jars/") && n.ends_with(".jar")).count())
        .unwrap_or(0)
}

/// The Fabric API modules a fabric-api POM depends on, as (artifact, version), test-only ones left out.
pub fn fabric_api_modules(pom: &str) -> Vec<(String, String)> {
    let block = regex::Regex::new(r"(?s)<dependency>(.*?)</dependency>").unwrap();
    let field = |text: &str, name: &str| {
        regex::Regex::new(&format!(r"<{name}>\s*([^<\s]+)\s*</{name}>")).unwrap().captures(text).map(|c| c[1].to_string())
    };
    let safe = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c));
    block
        .captures_iter(pom)
        .filter_map(|c| {
            let text = &c[1];
            let scope = field(text, "scope").unwrap_or_default();
            if field(text, "groupId").as_deref() != Some("net.fabricmc.fabric-api") || scope == "test" || scope == "provided" {
                return None;
            }
            let (module, version) = (field(text, "artifactId")?, field(text, "version")?);
            (safe(&module) && safe(&version)).then_some((module, version))
        })
        .collect()
}

/// The plugin name Paper prints when it enables the plugin.
pub fn plugin_name(jar: &[u8]) -> Result<String> {
    let text = jars::read_entry(jar, "paper-plugin.yml").or_else(|_| jars::read_entry(jar, "plugin.yml"))
        .map_err(|_| fail!("the jar has no plugin.yml or paper-plugin.yml"))?;
    let text = String::from_utf8_lossy(&text);
    let re = regex::Regex::new(r#"(?m)^name:\s*['"]?([^'"\s#]+)"#).unwrap();
    re.captures(&text).map(|c| c[1].to_string()).ok_or_else(|| fail!("plugin.yml has no name"))
}

/// The mod id Fabric Loader lists when it loads the mod.
pub fn mod_id(jar: &[u8]) -> Result<String> {
    let data = jars::read_entry(jar, "fabric.mod.json").map_err(|_| fail!("the jar has no fabric.mod.json"))?;
    let json: Value = serde_json::from_slice(&data).map_err(|e| fail!("fabric.mod.json: {e}"))?;
    json["id"].as_str().map(String::from).ok_or_else(|| fail!("fabric.mod.json has no id"))
}

/// The id Quilt Loader lists: quilt.mod.json's quilt_loader.id, or fabric.mod.json's id for a Fabric mod run on Quilt.
pub fn quilt_id(jar: &[u8]) -> Result<String> {
    let Ok(data) = jars::read_entry(jar, "quilt.mod.json") else { return mod_id(jar).map_err(|_| fail!("the jar has no quilt.mod.json or fabric.mod.json")) };
    let json: Value = serde_json::from_slice(&data).map_err(|e| fail!("quilt.mod.json: {e}"))?;
    json["quilt_loader"]["id"].as_str().map(String::from).ok_or_else(|| fail!("quilt.mod.json has no quilt_loader.id"))
}

/// The first modId in a mods.toml (NeoForge's neoforge.mods.toml, or Forge's mods.toml).
pub fn toml_mod_id(text: &str, file: &str) -> Result<String> {
    let mods = text.find("[[mods]]").ok_or_else(|| fail!("{file} has no [[mods]] table"))?;
    let re = regex::Regex::new(r#"(?m)^\s*modId\s*=\s*["']([^"']+)["']"#).unwrap();
    let id = re.captures(&text[mods..]).map(|c| c[1].to_string()).ok_or_else(|| fail!("{file} has no modId"))?;
    if id.contains("${") {
        return Err(fail!("{file} still says modId = \"{id}\": the build did not fill in its placeholders"));
    }
    Ok(id)
}

/// The mod id NeoForge or Forge loads. Forge for Minecraft 1.12.2 and older reads mcmod.info instead of mods.toml.
pub fn fml_mod_id(platform: &str, jar: &[u8]) -> Result<String> {
    let files: &[&str] = if platform == "neoforge" { &["META-INF/neoforge.mods.toml", "META-INF/mods.toml"] } else { &["META-INF/mods.toml"] };
    for file in files {
        if let Ok(data) = jars::read_entry(jar, file) {
            return toml_mod_id(&String::from_utf8_lossy(&data), file.trim_start_matches("META-INF/"));
        }
    }
    if platform == "forge" {
        if let Ok(data) = jars::read_entry(jar, "mcmod.info") {
            let json: Value = serde_json::from_slice(&data).map_err(|e| fail!("mcmod.info: {e}"))?;
            let list = json.as_array().or_else(|| json["modList"].as_array());
            return list
                .and_then(|l| l.first())
                .and_then(|m| m["modid"].as_str())
                .map(String::from)
                .ok_or_else(|| fail!("mcmod.info has no modid"));
        }
    }
    Err(fail!("the jar has no {}", if platform == "neoforge" { "neoforge.mods.toml or mods.toml" } else { "mods.toml or mcmod.info" }))
}

/// The plugin id Velocity prints when it loads the plugin.
pub fn velocity_id(jar: &[u8]) -> Result<String> {
    let data = jars::read_entry(jar, "velocity-plugin.json").map_err(|_| fail!("the jar has no velocity-plugin.json"))?;
    let json: Value = serde_json::from_slice(&data).map_err(|e| fail!("velocity-plugin.json: {e}"))?;
    json["id"].as_str().map(String::from).ok_or_else(|| fail!("velocity-plugin.json has no id"))
}

/// The name the server's log uses for the jar under test.
pub fn jar_name(platform: &str, jar: &[u8]) -> Result<String> {
    match platform {
        "paper" | "folia" => plugin_name(jar),
        "velocity" => velocity_id(jar),
        "quilt" => quilt_id(jar),
        "neoforge" | "forge" => fml_mod_id(platform, jar),
        _ => mod_id(jar),
    }
}

/// The command that stops the server: Velocity calls it `end`.
pub fn stop_command(platform: &str) -> &'static str {
    if platform == "velocity" {
        "end"
    } else {
        "stop"
    }
}

// ----------------------------------------------------------------------------- reading the log

/// The first expected text the log never showed, as a problem.
pub fn missing_text(log: &str, expect: &[String]) -> Option<String> {
    let log = plain(log);
    expect.iter().find(|e| !log.contains(e.as_str())).map(|e| format!("the log never showed \"{e}\""))
}

/// The server finished starting: Paper, Fabric and vanilla all print `Done (1.234s)!`.
pub fn started(line: &str) -> bool {
    regex::Regex::new(r"Done \(\d+[.,]\d+s\)!").unwrap().is_match(line)
}

/// Lines where a loader says a mod or plugin could not be loaded.
const LOAD_ERRORS: [&str; 13] = [
    "Incompatible mods found",
    "Incompatible mod set",
    "Mod resolution failed",
    "Missing or unsupported mandatory dependencies",
    "ModLoadingException",
    "Loading errors encountered",
    "Mod loading has failed",
    "Mod Loading has failed",
    "Error during pre-loading phase",
    "MissingModsException",
    "LoaderException",
    "Error occurred while enabling",
    "Error loading plugin",
];

/// A log line without colour codes: ANSI escapes and Minecraft's § codes.
pub fn plain(line: &str) -> String {
    let ansi = regex::Regex::new(r"\x1b\[[0-9;]*[A-Za-z]|§.").unwrap();
    ansi.replace_all(line, "").to_string()
}

/// Did the plugin or mod load? None means yes; otherwise why not. For NeoForge and Forge the log
/// should include the lines of logs/debug.log that `start` adds.
pub fn loaded(platform: &str, log: &str, name: &str) -> Option<String> {
    let log = &plain(log);
    let has_done = log.lines().any(started);
    let id = regex::escape(name);
    let first_error = |extra: &dyn Fn(&str) -> bool| log.lines().find(|l| LOAD_ERRORS.iter().any(|e| l.contains(e)) || extra(l));
    let problem = match platform {
        "paper" | "folia" => {
            let server = if platform == "paper" { "Paper" } else { "Folia" };
            let enabled = log.contains(&format!("Enabling {name} v"));
            let error = log.lines().find(|l| {
                l.contains(&format!("Error occurred while enabling {name}"))
                    || (l.contains("Could not load") && (l.contains(".jar") || l.contains(&format!("'{name} "))))
                    || l.contains(&format!("Ambiguous plugin name `{name}'"))
            });
            match (error, enabled) {
                (Some(line), _) => Some(format!("{server} reported: {}", tail(line))),
                (None, false) => Some(format!("{server} never enabled {name}")),
                _ => None,
            }
        }
        "velocity" => {
            let loaded = regex::Regex::new(&format!(r"Loaded plugin {id}\b")).unwrap().is_match(log);
            let error = log.lines().find(|l| {
                (l.contains("ERROR") || l.contains("Exception")) && (l.contains("plugin") || l.contains("Plugin")) && l.contains(name)
                    || l.contains("Unable to load plugin")
                    || l.contains(&format!("Can't create plugin {name}"))
            });
            match (error, loaded) {
                (Some(line), _) => Some(format!("Velocity reported: {}", tail(line))),
                (None, false) => Some(format!("Velocity did not load the plugin {name}")),
                _ => None,
            }
        }
        "neoforge" | "forge" => {
            let loader = if platform == "neoforge" { "NeoForge" } else { "Forge" };
            let found = [
                // logs/debug.log of Forge 1.13+ and NeoForge
                format!(r"with \{{[^}}]*\b{id}\b[^}}]*\}} mods"),
                // NeoForge's mod list
                format!(r"(?m)^\s+.+ \({id}\)\s*$"),
                // Forge 1.12.2 and older
                format!(r"Attempting connection with missing mods \[[^\]]*\b{id}\b"),
                format!(r"Enabling mod {id}\b"),
            ];
            let listed = found.iter().any(|p| regex::Regex::new(p).unwrap().is_match(log));
            match (first_error(&|_| false), listed) {
                (Some(line), _) => {
                    // The reason is usually on its own line: "Mod x requires y 1 or above".
                    let requires = regex::Regex::new(r"^(?:- )?Mod \S+ requires ").unwrap();
                    let reason = log
                        .lines()
                        .map(str::trim)
                        .find(|l| requires.is_match(l))
                        .or_else(|| log.lines().map(str::trim).find(|l| l.starts_with("Mod ID: '")))
                        .map(|l| format!(" ({})", l.trim_start_matches("- ").chars().take(200).collect::<String>()))
                        .unwrap_or_default();
                    Some(format!("{loader} reported: {}{reason}", tail(line)))
                }
                (None, false) => Some(format!("{loader} did not find the mod {name}")),
                _ => None,
            }
        }
        _ => {
            let loader = if platform == "quilt" { "Quilt Loader" } else { "Fabric Loader" };
            let listed = regex::Regex::new(&format!(r"(?m)^\s*(?:\\--|-)\s+{id}\s|\|\s*{id}\s*\|")).unwrap().is_match(log);
            match (first_error(&|_| false), listed) {
                (Some(line), _) => {
                    // Fabric names what is missing or clashing a few lines further down.
                    let detail = log
                        .lines()
                        .skip_while(|l| *l != line)
                        .skip(1)
                        .take(20)
                        .map(str::trim)
                        .find(|l| l.starts_with("- ") && (l.contains("requires") || l.contains("incompatible") || l.contains("Install") || l.contains("Replace") || l.contains("Remove")))
                        .map(|l| format!(" ({})", l.trim_start_matches("- ").chars().take(200).collect::<String>()))
                        .unwrap_or_default();
                    Some(format!("{loader} reported: {}{detail}", tail(line)))
                }
                (None, false) => Some(format!("{loader} did not list the mod {name}")),
                _ => None,
            }
        }
    };
    if problem.is_some() {
        return problem;
    }
    if !has_done {
        return Some("the server stopped before it finished starting".into());
    }
    None
}

/// The part of a failed server's log worth reading in the job log: from the first line that names
/// the problem (Fabric lists the missing or clashing mods right under it), or else the end of the log.
pub fn excerpt(log: &str) -> Vec<String> {
    const KEEP: usize = 30;
    let lines: Vec<&str> = log.lines().collect();
    let first = lines.iter().position(|l| {
        LOAD_ERRORS.iter().any(|e| l.contains(e)) || (l.contains("Could not load") && l.contains(".jar")) || l.contains("Exception in thread")
    });
    let from = first.unwrap_or(lines.len().saturating_sub(KEEP));
    lines[from..].iter().take(KEEP).map(|l| l.to_string()).collect()
}

fn tail(line: &str) -> String {
    let line = line.trim();
    // Drop the "[12:00:00 INFO]: " prefix and keep it short.
    let text = line.split_once("]: ").map(|(_, t)| t).unwrap_or(line);
    text.chars().take(200).collect()
}

// ----------------------------------------------------------------------------- the server folder

/// Settings for a quick, quiet server: a flat world, no structures, nobody online.
pub fn server_properties(port: u16) -> String {
    [
        format!("server-port={port}"),
        "online-mode=false".into(),
        "level-type=flat".into(),
        "generate-structures=false".into(),
        "spawn-animals=false".into(),
        "spawn-monsters=false".into(),
        "spawn-npcs=false".into(),
        "view-distance=2".into(),
        "simulation-distance=2".into(),
        "max-players=1".into(),
        "enable-query=false".into(),
        "enable-rcon=false".into(),
        "snooper-enabled=false".into(),
        String::new(),
    ]
    .join("\n")
}

/// Where downloaded servers are kept between runs (actions/cache saves this folder).
pub fn cache_root() -> PathBuf {
    if let Ok(dir) = std::env::var("VERSIONLOOM_SERVER_CACHE") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".cache/versionloom/servers")
}

/// The java program for a Java version: setup-java's JAVA_HOME_<n>_X64 (or _ARM64), else JAVA_HOME if it
/// is that version, else `java` from PATH.
pub fn java_program(java: u32, env: &dyn Fn(&str) -> Option<String>) -> PathBuf {
    for arch in ["X64", "ARM64", "AARCH64"] {
        if let Some(home) = env(&format!("JAVA_HOME_{java}_{arch}")).filter(|h| !h.is_empty()) {
            return Path::new(&home).join("bin/java");
        }
    }
    if let Some(home) = env("JAVA_HOME").filter(|h| !h.is_empty()) {
        let release = std::fs::read_to_string(Path::new(&home).join("release")).unwrap_or_default();
        let major = regex::Regex::new(r#"JAVA_VERSION="(?:1\.)?(\d+)"#).unwrap();
        if major.captures(&release).is_some_and(|c| c[1] == *java.to_string()) {
            return Path::new(&home).join("bin/java");
        }
    }
    PathBuf::from("java")
}

/// Download a file once; `source` remembers where it came from, so a new build is fetched again.
fn fetch(url: &str, dest: &Path, sha256: Option<&str>) -> Result<bool> {
    let marker = dest.with_extension("source");
    if dest.is_file() && std::fs::read_to_string(&marker).unwrap_or_default() == url {
        return Ok(false);
    }
    let data = request("GET", url, &[], None, 900)?;
    if let Some(want) = sha256 {
        let got = jars::sha256(&data);
        if !got.eq_ignore_ascii_case(want) {
            return Err(fail!("{url} downloaded with checksum {got}, expected {want}"));
        }
    }
    let part = dest.with_extension("part");
    std::fs::write(&part, &data)?;
    std::fs::rename(&part, dest)?;
    std::fs::write(&marker, url)?;
    Ok(true)
}

/// Remove what one test leaves behind, keeping the downloaded server and its libraries.
fn clean(dir: &Path) {
    for name in ["world", "world_nether", "world_the_end", "logs", "crash-reports", "plugins", "mods", "config"] {
        let path = dir.join(name);
        if path.is_dir() {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

/// What starting a server needs: its folder and the arguments after `java`.
pub struct Prepared {
    pub dir: PathBuf,
    pub args: Vec<String>,
    /// Where the jar under test goes
    pub drop_in: &'static str,
    /// Other jars to put next to it (Fabric API)
    pub extra: Vec<PathBuf>,
}

/// Fetch the server for one Minecraft version into the cache and install it where a loader needs that.
/// Nothing is started yet. `java` runs the NeoForge, Forge and Quilt installers.
fn prepare(target: &Target, run: &SmokeRun, root: &Path, java: &Path) -> Result<(Prepared, bool)> {
    let dir = root.join(format!("{}-{}", target.id, run.minecraft));
    std::fs::create_dir_all(&dir)?;
    let mc = run.minecraft.as_str();
    match target.platform.as_str() {
        "paper" | "folia" => {
            let (project, file) = if target.platform == "paper" { (PAPER_PROJECT, "paper.jar") } else { (FOLIA_PROJECT, "folia.jar") };
            let name = if target.platform == "paper" { "Paper" } else { "Folia" };
            let build = get_json(&format!("{project}/versions/{mc}/builds/latest")).map_err(|e| fail!("{name} has no build for {mc}: {e}"))?;
            let download = &build["downloads"]["server:default"];
            let url = download["url"].as_str().ok_or_else(|| fail!("{name}'s build for {mc} has no download"))?;
            let fetched = fetch(url, &dir.join(file), download["checksums"]["sha256"].as_str())?;
            // No "--nogui": Paper before 1.16 does not know it and stops with its help text. Without a display
            // the server opens no window anyway.
            Ok((Prepared { dir, args: vec!["-jar".into(), file.into()], drop_in: "plugins", extra: vec![] }, fetched))
        }
        "velocity" => {
            // The proxy is the same for every Minecraft version: the newest release of Velocity (not a snapshot).
            let project = get_json(VELOCITY_PROJECT)?;
            let version = velocity_pick(&project).ok_or_else(|| fail!("Velocity lists no release"))?;
            let build = get_json(&format!("{VELOCITY_PROJECT}/versions/{version}/builds/latest"))?;
            let download = &build["downloads"]["server:default"];
            let url = download["url"].as_str().ok_or_else(|| fail!("Velocity {version} has no download"))?;
            let fetched = fetch(url, &dir.join("velocity.jar"), download["checksums"]["sha256"].as_str())?;
            Ok((Prepared { dir, args: vec!["-jar".into(), "velocity.jar".into()], drop_in: "plugins", extra: vec![] }, fetched))
        }
        "fabric" => {
            let loader = match run.values.get("fabric_loader") {
                Some(v) if !v.is_empty() => v.clone(),
                _ => crate::platforms::stable_loader(&get_json(&format!("{FABRIC_META}/versions/loader"))?)
                    .ok_or_else(|| fail!("Fabric lists no stable loader"))?,
            };
            let installers = get_json(&format!("{FABRIC_META}/versions/installer"))?;
            let installer = installers
                .as_array()
                .and_then(|a| a.iter().find(|i| i["stable"].as_bool() == Some(true)))
                .and_then(|i| i["version"].as_str())
                .ok_or_else(|| fail!("Fabric lists no stable installer"))?;
            let url = format!("{FABRIC_META}/versions/loader/{mc}/{loader}/{installer}/server/jar");
            let mut fetched = fetch(&url, &dir.join("fabric-server-launch.jar"), None)?;
            let mut extra = Vec::new();
            if target.fabric_api {
                fetched |= fabric_api(run, &dir, &mut extra)?;
            }
            let args = vec!["-jar".into(), "fabric-server-launch.jar".into(), "nogui".into()];
            Ok((Prepared { dir, args, drop_in: "mods", extra }, fetched))
        }
        "quilt" => {
            let loader = match run.values.get("quilt_loader") {
                Some(v) if !v.is_empty() => v.clone(),
                _ => crate::platforms::quilt_loader_pick(&get_json(QUILT_LOADERS)?).ok_or_else(|| fail!("Quilt lists no loader"))?,
            };
            let installer = get_json(QUILT_INSTALLERS)?
                .as_array()
                .and_then(|a| a.first())
                .and_then(|i| i["version"].as_str())
                .map(String::from)
                .ok_or_else(|| fail!("Quilt lists no installer"))?;
            let url = format!("{QUILT_MAVEN}/quilt-installer/{installer}/quilt-installer-{installer}.jar");
            let key = format!("{url} {mc} {loader}");
            let mut fetched = false;
            if !installed(&dir, &key, "quilt-server-launch.jar") {
                fetch(&url, &dir.join("quilt-installer.jar"), None)?;
                let target_dir = dir.to_string_lossy().to_string();
                let args = ["-jar", "quilt-installer.jar", "install", "server", mc, &loader, "--download-server", &format!("--install-dir={target_dir}")];
                install(java, &args, &dir, &key, "Quilt")?;
                fetched = true;
            }
            let mut extra = Vec::new();
            if target.fabric_api {
                fetched |= fabric_api(run, &dir, &mut extra)?;
            }
            let args = vec!["-jar".into(), "quilt-server-launch.jar".into(), "nogui".into()];
            Ok((Prepared { dir, args, drop_in: "mods", extra }, fetched))
        }
        "neoforge" => {
            let version = run.values.get("neoforge").filter(|v| !v.is_empty()).ok_or_else(|| fail!("no NeoForge version is known for {mc}"))?;
            let url = format!("{NEOFORGE_MAVEN}/{version}/neoforge-{version}-installer.jar");
            let args_file = format!("libraries/net/neoforged/neoforge/{version}/unix_args.txt");
            let mut fetched = false;
            if !installed(&dir, &url, &args_file) {
                fetch(&url, &dir.join("installer.jar"), None)?;
                install(java, &["-jar", "installer.jar", "--installServer"], &dir, &url, "The NeoForge installer")?;
                fetched = true;
            }
            Ok((Prepared { dir, args: vec![format!("@{args_file}"), "nogui".into()], drop_in: "mods", extra: vec![] }, fetched))
        }
        "forge" => {
            let build = run.values.get("forge").filter(|v| !v.is_empty()).ok_or_else(|| fail!("no Forge version is known for {mc}"))?;
            // Forge for Minecraft 1.9.4 and older repeats the Minecraft version at the end of its own.
            let (plain, old) = (format!("{mc}-{build}"), format!("{mc}-{build}-{mc}"));
            let url_for = |full: &str| format!("{FORGE_MAVEN}/{full}/forge-{full}-installer.jar");
            let mut fetched = false;
            let full = if installed(&dir, &url_for(&plain), "") {
                plain
            } else if installed(&dir, &url_for(&old), "") {
                old
            } else {
                let full = match fetch(&url_for(&plain), &dir.join("installer.jar"), None) {
                    Ok(_) => plain,
                    Err(first) => {
                        fetch(&url_for(&old), &dir.join("installer.jar"), None).map_err(|_| first)?;
                        old
                    }
                };
                install(java, &["-jar", "installer.jar", "--installServer"], &dir, &url_for(&full), "The Forge installer")?;
                fetched = true;
                full
            };
            Ok((Prepared { args: forge_launch(&dir, &full)?, dir, drop_in: "mods", extra: vec![] }, fetched))
        }
        other => Err(fail!("no test server for {other} targets yet")),
    }
}

/// Velocity's newest release from the PaperMC download API (versions are listed newest first).
pub fn velocity_pick(project: &Value) -> Option<String> {
    let groups = project["versions"].as_object()?;
    let mut all: Vec<&str> = groups.values().filter_map(|v| v.as_array()).flatten().filter_map(|v| v.as_str()).collect();
    all.retain(|v| !v.to_ascii_uppercase().contains("SNAPSHOT"));
    all.sort_by(|a, b| versions::cmp(b, a));
    all.first().map(|v| v.to_string())
}

/// How to start an installed Forge server: the argument file newer installers write, or else the jar.
pub fn forge_launch(dir: &Path, full: &str) -> Result<Vec<String>> {
    let args_file = format!("libraries/net/minecraftforge/forge/{full}/unix_args.txt");
    if dir.join(&args_file).is_file() {
        return Ok(vec![format!("@{args_file}"), "nogui".into()]);
    }
    let mut jars: Vec<String> = std::fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect())
        .unwrap_or_default();
    jars.retain(|n| n.starts_with(&format!("forge-{full}")) && n.ends_with(".jar") && !n.contains("installer"));
    jars.sort();
    let jar = jars.first().ok_or_else(|| fail!("the Forge installer left no server to start for {full}"))?;
    Ok(vec!["-jar".into(), jar.clone(), "nogui".into()])
}

/// Was the server in `dir` installed from `key` (and is `needs` there)?
fn installed(dir: &Path, key: &str, needs: &str) -> bool {
    std::fs::read_to_string(dir.join("installed.source")).is_ok_and(|k| k == key) && (needs.is_empty() || dir.join(needs).exists())
}

/// Run a loader's installer in `dir` and remember what was installed.
fn install(java: &Path, args: &[&str], dir: &Path, key: &str, what: &str) -> Result<()> {
    let _ = std::fs::remove_file(dir.join("installed.source"));
    let output = Command::new(java).args(args).current_dir(dir).stdin(Stdio::null()).output().map_err(|e| fail!("could not start {}: {e}", java.display()))?;
    if !output.status.success() {
        let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        let lines: Vec<&str> = text.lines().collect();
        let last = lines[lines.len().saturating_sub(8)..].join(" | ");
        return Err(fail!("{what} failed ({}): {last}", output.status));
    }
    std::fs::write(dir.join("installed.source"), key)?;
    Ok(())
}

/// Fabric API for a Fabric or Quilt server, into `extra`.
fn fabric_api(run: &SmokeRun, dir: &Path, extra: &mut Vec<PathBuf>) -> Result<bool> {
    let api = run.values.get("fabric_api").filter(|v| !v.is_empty()).ok_or_else(|| fail!("no Fabric API version is known for {}", run.minecraft))?;
    let dest = dir.join("fabric-api.jar");
    let mut fetched = fetch(&format!("{FABRIC_MAVEN}/fabric-api/{api}/fabric-api-{api}.jar"), &dest, None)?;
    // Some Fabric API releases on Maven are an empty jar that only names its modules in the
    // POM (Gradle fetches them, a server does not). Then the modules go in one by one.
    if nested_jars(&std::fs::read(&dest)?) == 0 {
        let pom = request("GET", &format!("{FABRIC_MAVEN}/fabric-api/{api}/fabric-api-{api}.pom"), &[], None, 120)?;
        let modules = dir.join("fabric-api-modules");
        std::fs::create_dir_all(&modules)?;
        for (module, version) in fabric_api_modules(&String::from_utf8_lossy(&pom)) {
            let jar = modules.join(format!("{module}-{version}.jar"));
            fetched |= fetch(&format!("{FABRIC_MAVEN}/{module}/{version}/{module}-{version}.jar"), &jar, None)?;
            extra.push(jar);
        }
    } else {
        extra.push(dest);
    }
    Ok(fetched)
}

// ----------------------------------------------------------------------------- starting it

/// Start the server in `prepared.dir` with `jar`, wait for it to finish starting, stop it, and judge
/// the log. Returns (problem, seconds, log, what the plugins or mods folder held).
pub fn start(
    platform: &str,
    prepared: &Prepared,
    jar: &Path,
    name: &str,
    java: &Path,
    smoke: &Smoke,
    port: u16,
) -> Result<(Option<String>, u64, String, Vec<String>)> {
    let dir = &prepared.dir;
    clean(dir);
    let drop_in = dir.join(prepared.drop_in);
    std::fs::create_dir_all(&drop_in)?;
    std::fs::copy(jar, drop_in.join(jar.file_name().unwrap_or_default()))?;
    for extra in &prepared.extra {
        std::fs::copy(extra, drop_in.join(extra.file_name().unwrap_or_default()))?;
    }
    std::fs::write(dir.join("eula.txt"), "eula=true\n")?;
    std::fs::write(dir.join("server.properties"), server_properties(port))?;

    let mut args = vec![
        "-Xms256M".to_string(),
        format!("-Xmx{}", smoke.memory),
        "-Djava.awt.headless=true".into(),
        "-Dcom.mojang.eula.agree=true".into(),
        // Paper waits 20 seconds on a build it thinks is outdated unless told not to.
        "-DIReallyKnowWhatIAmDoingISwear=true".into(),
    ];
    args.extend(prepared.args.iter().cloned());
    let started_at = Instant::now();
    let mut tries = 0;
    let mut child = loop {
        let spawned = Command::new(java)
            .args(&args)
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        match spawned {
            // "Text file busy": a program written a moment ago can still be open for writing in a process
            // another thread is starting at the same time. That clears within milliseconds.
            Err(e) if e.raw_os_error() == Some(26) && tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            other => break other.map_err(|e| fail!("could not start {}: {e}", java.display()))?,
        }
    };
    let (tx, rx) = mpsc::channel::<String>();
    for stream in [child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>)]
        .into_iter()
        .flatten()
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stream).lines().map_while(|l| l.ok()) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);
    let mut stdin = child.stdin.take();
    let deadline = started_at + Duration::from_secs(smoke.timeout);
    let mut log = String::new();
    let mut stop_sent: Option<Instant> = None;
    let mut timed_out = false;
    loop {
        let now = Instant::now();
        let limit = match stop_sent {
            Some(at) => at + Duration::from_secs(60),
            None => deadline,
        };
        if now >= limit {
            timed_out = true;
            break;
        }
        match rx.recv_timeout(limit - now) {
            Ok(line) => {
                if stop_sent.is_none() && started(&line) {
                    if let Some(input) = stdin.as_mut() {
                        // The server runs console commands in order, so their output comes before it stops.
                        for command in &smoke.commands {
                            let _ = input.write_all(format!("{command}\n").as_bytes());
                        }
                        let _ = input.write_all(format!("{}\n", stop_command(platform)).as_bytes());
                        let _ = input.flush();
                    }
                    stop_sent = Some(Instant::now());
                }
                log.push_str(&line);
                log.push('\n');
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                timed_out = true;
                break;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    drop(stdin);
    if timed_out {
        let _ = child.kill();
    }
    let _ = child.wait();
    let seconds = started_at.elapsed().as_secs_f64().round() as u64;
    if platform == "neoforge" || platform == "forge" {
        // Forge names the mods it found only in logs/debug.log.
        let debug = std::fs::read_to_string(dir.join("logs/debug.log")).unwrap_or_default();
        let found: Vec<&str> = debug.lines().filter(|l| l.contains("Found valid mod file") || l.contains("Enabling mod ")).collect();
        if !found.is_empty() {
            log.push_str("---- from logs/debug.log ----\n");
            for line in found {
                log.push_str(line);
                log.push('\n');
            }
        }
    }
    let mut problem = loaded(platform, &log, name);
    if problem.is_none() {
        problem = missing_text(&log, &smoke.expect);
    }
    if timed_out {
        problem = Some(match stop_sent {
            None => format!("the server did not finish starting within {} s", smoke.timeout),
            Some(_) => problem.unwrap_or_else(|| "the server did not stop within 60 s of the stop command".into()),
        });
    }
    // Read before cleaning up, which removes the folder.
    let held = folder_listing(platform, &drop_in);
    clean(dir);
    Ok((problem, seconds, log, held))
}

// ----------------------------------------------------------------------------- one build job

/// Test every server the batch asks for, `smoke.parallel` at a time.
pub fn run(config: &Config, batch: &Batch, results: &[BuildResult], out: &Path, say: &(dyn Fn(&str) + Sync)) -> Result<Vec<Outcome>> {
    let Some(smoke) = &config.smoke else { return Ok(vec![]) };
    let target = config.target(&batch.target);
    let smoke = &smoke.for_target(target);
    let jar_for = |mc: &str| -> Option<PathBuf> {
        results
            .iter()
            .find(|r| r.status == "built" && (r.minecraft.as_deref() == Some(mc) || r.minecraft.is_none()))
            .and_then(|r| r.jar.as_ref())
            .map(|j| out.join(j))
    };
    let todo: VecDeque<(SmokeRun, PathBuf)> = batch.smoke.iter().filter_map(|r| jar_for(&r.minecraft).map(|j| (r.clone(), j))).collect();
    if todo.is_empty() {
        return Ok(vec![]);
    }
    let root = cache_root();
    std::fs::create_dir_all(&root)?;
    let logs = out.join("server-tests");
    std::fs::create_dir_all(&logs)?;
    let queue = Mutex::new(todo);
    let outcomes = Mutex::new(Vec::new());
    let env = |k: &str| std::env::var(k).ok();
    std::thread::scope(|scope| {
        for slot in 0..smoke.parallel {
            let (queue, outcomes, root, logs) = (&queue, &outcomes, &root, &logs);
            scope.spawn(move || loop {
                let Some((run, jar)) = queue.lock().unwrap().pop_front() else { break };
                let mut outcome = Outcome {
                    target: target.id.clone(),
                    minecraft: run.minecraft.clone(),
                    java: run.java,
                    passed: false,
                    reason: None,
                    setup_seconds: 0,
                    run_seconds: 0,
                };
                let began = Instant::now();
                let attempt = (|| -> Result<()> {
                    let data = std::fs::read(&jar)?;
                    let name = jar_name(&target.platform, &data)?;
                    let java = java_program(run.java, &env);
                    let (prepared, _) = prepare(target, &run, root, &java)?;
                    outcome.setup_seconds = began.elapsed().as_secs_f64().round() as u64;
                    let (problem, seconds, log, held) = start(&target.platform, &prepared, &jar, &name, &java, smoke, FIRST_PORT + slot as u16)?;
                    // Without JAVA_HOME_<n>_X64 the server runs on whatever java is in PATH, which an old
                    // Minecraft version may refuse, so a failure says which Java was missing.
                    let problem = problem.map(|p| {
                        if java == Path::new("java") {
                            format!("{p} (Java {} was not found, so the server ran on the java in PATH; set JAVA_HOME_{}_X64)", run.java, run.java)
                        } else {
                            p
                        }
                    });
                    outcome.run_seconds = seconds;
                    let _ = std::fs::write(logs.join(format!("{}-{}.log", target.id, run.minecraft)), &log);
                    outcome.passed = problem.is_none();
                    if problem.is_some() {
                        let group = std::env::var_os("GITHUB_ACTIONS").is_some();
                        let mut text = String::new();
                        if group {
                            text.push_str(&format!("::group::{} {} server log\n", target.id, run.minecraft));
                        }
                        text.push_str(&format!("{}/ held:\n", prepared.drop_in));
                        for line in &held {
                            text.push_str(&format!("  {line}\n"));
                        }
                        for line in excerpt(&log) {
                            text.push_str(&line);
                            text.push('\n');
                        }
                        if group {
                            text.push_str("::endgroup::");
                        }
                        say(text.trim_end());
                    }
                    outcome.reason = problem;
                    Ok(())
                })();
                if let Err(e) = attempt {
                    outcome.reason = Some(e.to_string());
                }
                say(&format!(
                    "{} {} on Java {}: {} ({} s download, {} s server){}",
                    target.id,
                    run.minecraft,
                    run.java,
                    if outcome.passed { "loaded" } else { "FAILED" },
                    outcome.setup_seconds,
                    outcome.run_seconds,
                    outcome.reason.as_ref().map(|r| format!(": {r}")).unwrap_or_default()
                ));
                outcomes.lock().unwrap().push(outcome);
            });
        }
    });
    let mut outcomes = outcomes.into_inner().unwrap();
    outcomes.sort_by(|a, b| versions::cmp(&a.minecraft, &b.minecraft));
    std::fs::write(logs.join(format!("{}.json", batch.id)), serde_json::to_string_pretty(&outcomes)?)?;
    prune(&root, &target.id, &outcomes);
    Ok(outcomes)
}

/// Keep only this job's servers of this target in the cache, so the saved cache stays small.
fn prune(root: &Path, target: &str, outcomes: &[Outcome]) {
    let keep: BTreeSet<String> = outcomes.iter().map(|o| format!("{target}-{}", o.minecraft)).collect();
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let ours = name.strip_prefix(&format!("{target}-")).is_some_and(versions::is_release);
        if ours && !keep.contains(&name) && entry.path().is_dir() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Note in the build results which versions each jar loaded on, for release notes and the compatibility
/// card ("tested" value).
pub fn record(results: &mut [BuildResult], outcomes: &[Outcome]) -> Vec<usize> {
    let mut changed = Vec::new();
    for (i, result) in results.iter_mut().enumerate() {
        if result.status != "built" {
            continue;
        }
        let passed: Vec<&str> = outcomes
            .iter()
            .filter(|o| o.passed && o.target == result.target && (result.minecraft.is_none() || result.minecraft.as_deref() == Some(o.minecraft.as_str())))
            .map(|o| o.minecraft.as_str())
            .collect();
        if !passed.is_empty() {
            crate::model::add_tested(&mut result.values, &passed);
            changed.push(i);
        }
    }
    changed
}

/// Write failed tests into the build results, so the jar is not released for them ([smoke] block).
pub fn apply(results: &mut [BuildResult], outcomes: &[Outcome]) -> Vec<usize> {
    let mut changed = Vec::new();
    for (i, result) in results.iter_mut().enumerate() {
        if result.status != "built" {
            continue;
        }
        let failed: Vec<&Outcome> = outcomes
            .iter()
            .filter(|o| !o.passed && (result.minecraft.is_none() || result.minecraft.as_deref() == Some(o.minecraft.as_str())))
            .collect();
        let Some(first) = failed.first() else { continue };
        let reason = first.reason.clone().unwrap_or_default();
        result.status = "failed".into();
        result.reason = Some(if result.minecraft.is_some() {
            format!("the jar built, but the server test failed: {reason}")
        } else {
            let names: Vec<&str> = failed.iter().map(|o| o.minecraft.as_str()).collect();
            format!("the jar built, but the server test failed on {}: {reason}", versions::human_list(&names))
        });
        changed.push(i);
    }
    changed
}

/// Lines for the job summary.
pub fn summary_lines(target: &str, outcomes: &[Outcome]) -> Vec<String> {
    let mut lines = vec![
        format!("| {target}: server test | Java | Result | Download | Server | Reason |"),
        "|:--|--:|:--|--:|--:|:--|".into(),
    ];
    for o in outcomes {
        lines.push(format!(
            "| {} | {} | {} | {} s | {} s | {} |",
            o.minecraft,
            o.java,
            if o.passed { "loaded" } else { "failed" },
            o.setup_seconds,
            o.run_seconds,
            o.reason.clone().unwrap_or_default()
        ));
    }
    let total: u64 = outcomes.iter().map(|o| o.setup_seconds + o.run_seconds).sum();
    if !outcomes.is_empty() {
        lines.push(String::new());
        lines.push(format!("{} server test(s), {} s of server time, {:.0} s on average", outcomes.len(), total, total as f64 / outcomes.len() as f64));
    }
    lines
}

/// After a build job: test the new jars on real servers, report, and hold back the ones that failed.
pub fn after_build(
    config: &Config,
    batch: &Batch,
    results: &mut [BuildResult],
    out: &Path,
    say: &(dyn Fn(&str) + Sync),
    summary: &mut dyn FnMut(&str),
) -> Result<Vec<Outcome>> {
    let Some(smoke) = &config.smoke else { return Ok(vec![]) };
    if batch.smoke.is_empty() {
        return Ok(vec![]);
    }
    let outcomes = run(config, batch, results, out, say)?;
    if outcomes.is_empty() {
        return Ok(outcomes);
    }
    summary("");
    for line in summary_lines(&batch.target, &outcomes) {
        summary(&line);
    }
    let mut changed: std::collections::BTreeSet<usize> = record(results, &outcomes).into_iter().collect();
    if smoke.block {
        changed.extend(apply(results, &outcomes));
    }
    for i in changed {
        let r = &results[i];
        let label = r.minecraft.clone().unwrap_or_else(|| "all".into());
        std::fs::write(out.join(format!("{}-{label}.result.json", r.target)), serde_json::to_string_pretty(r)?)?;
    }
    Ok(outcomes)
}
