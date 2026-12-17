// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! versionloom.toml: what a project tells VersionLoom about itself.
//!
//! Every text field that ends up in a command, a file name or a release page is a template: {{name}}
//! is replaced by a value. An unknown {{name}} is an error, so a typo never reaches a release page.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use toml::{Table, Value};

use crate::{config_error, versions, Error, Result};

pub const DEFAULT_FILE: &str = "versionloom.toml";
const PLATFORMS: [&str; 8] = ["paper", "folia", "fabric", "quilt", "forge", "neoforge", "velocity", "any"];
const PATCHES: [&str; 2] = ["fabric.mod.json", "mods.toml"];
/// Where Forge and NeoForge keep the mod's metadata inside the jar.
pub const MODS_TOML: [&str; 2] = ["META-INF/neoforge.mods.toml", "META-INF/mods.toml"];
const BUILD_MODES: [&str; 2] = ["once", "per-version"];

pub type Values = BTreeMap<String, String>;

/// Fill {{name}} placeholders. An unknown name is an error.
pub fn render(template: &str, values: &Values, place: &str) -> Result<String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let inner_end = after.find("}}");
        let name = inner_end.map(|e| after[..e].trim());
        let valid = name.is_some_and(|n| {
            let mut chars = n.chars();
            chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
        if !valid {
            out.push_str("{{");
            rest = after;
            continue;
        }
        let name = name.unwrap();
        match values.get(name) {
            Some(value) => out.push_str(value),
            None => {
                let known: Vec<&str> = values.keys().map(|k| k.as_str()).collect();
                return Err(config_error!("{place}: {{{{{name}}}}} has no value here (known: {})", known.join(", ")));
            }
        }
        rest = &after[inner_end.unwrap() + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Shell-style pattern match (*, ?, [abc], [!abc]); * also matches '/'.
pub fn fnmatch(name: &str, pattern: &str) -> bool {
    fn go(n: &[char], p: &[char]) -> bool {
        match p.first() {
            None => n.is_empty(),
            Some('*') => (0..=n.len()).any(|i| go(&n[i..], &p[1..])),
            Some('?') => !n.is_empty() && go(&n[1..], &p[1..]),
            Some('[') => {
                let Some(close) = p.iter().skip(2).position(|c| *c == ']').map(|i| i + 2) else {
                    return n.first() == Some(&'[') && go(&n[1..], &p[1..]);
                };
                let Some(c) = n.first() else { return false };
                let (negate, set) = match p[1] {
                    '!' => (true, &p[2..close]),
                    _ => (false, &p[1..close]),
                };
                let mut hit = false;
                let mut i = 0;
                while i < set.len() {
                    if i + 2 < set.len() && set[i + 1] == '-' {
                        hit |= set[i] <= *c && *c <= set[i + 2];
                        i += 3;
                    } else {
                        hit |= set[i] == *c;
                        i += 1;
                    }
                }
                hit != negate && go(&n[1..], &p[close + 1..])
            }
            Some(x) => n.first() == Some(x) && go(&n[1..], &p[1..]),
        }
    }
    let n: Vec<char> = name.chars().collect();
    let p: Vec<char> = pattern.chars().collect();
    go(&n, &p)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Jdk {
    Fixed(u32),
    /// The Java version the Minecraft version needs, at least jdk_min.
    Game,
}

#[derive(Debug, Clone)]
pub struct Variant {
    pub when: String,
    pub values: Values,
}

#[derive(Debug, Clone)]
pub struct Target {
    pub id: String,
    pub platform: String,
    pub build: String,
    pub command: String,
    pub artifact: String,
    pub label: String,
    pub install_to: String,
    pub loaders: Vec<String>,
    pub minimum: String,
    pub maximum: String,
    pub jdk: Jdk,
    pub jdk_min: u32,
    /// JDK that runs the build tool (e.g. Gradle with a new Loom); 0 means the same as jdk.
    pub run_jdk: u32,
    pub exclude: Vec<String>,
    pub fingerprint_ignore: Vec<String>,
    pub patch: String,
    pub fabric_api: bool,
    /// NeoForge: also build against a beta when no stable NeoForge is out for that Minecraft version
    pub neoforge_beta: bool,
    pub wait_days: i64,
    pub requirements: String,
    pub missing: String,
    pub failed: String,
    pub variants: Vec<Variant>,
    /// Labs: the built jar is carried back to older Minecraft versions ([target.labs])
    pub labs: Option<Labs>,
    /// Files and folders whose //#if MC >= ... lines are applied before each build
    pub preprocess: Vec<String>,
    /// [target.smoke]: commands and expected log text for this target, instead of [smoke]'s
    pub smoke_commands: Option<Vec<String>>,
    pub smoke_expect: Option<Vec<String>>,
}

/// The JDK whose ct.sym gives Fabric Labs Java's classes as older releases had them.
pub const FABRIC_LABS_JDK: u32 = 25;

/// [target.labs]: check the jar against older server APIs and rewrite what they lack.
#[derive(Debug, Clone, PartialEq)]
pub struct Labs {
    /// Minecraft versions whose API the jar is checked against (default: the target's minimum and maximum)
    pub check: Vec<String>,
    /// "paper" or "spigot"
    pub api: String,
    /// Folder with the project's own shims (Java sources), relative to the config
    pub shims: String,
    /// The Java the old servers run
    pub java: u32,
    /// Fail the build when something is not resolved
    pub strict: bool,
    /// Fabric: older versions are built from this version's jar and carried back (empty for Paper)
    pub from: String,
}

impl Labs {
    /// Fabric Labs: versions below `from` are carried from its jar.
    pub fn carries(&self, minecraft: &str) -> bool {
        !self.from.is_empty() && versions::key(minecraft) < versions::key(&self.from)
    }

    /// The versions a Labs jar was made to run on: carried ones for Fabric, up to the newest checked
    /// version for Paper.
    pub fn covers(&self, minecraft: &str) -> bool {
        if !self.from.is_empty() {
            return self.carries(minecraft);
        }
        self.check.iter().any(|c| versions::key(minecraft) <= versions::key(c))
    }
}

impl Target {
    pub fn per_version(&self) -> bool {
        self.build == "per-version"
    }

    pub fn supports(&self, minecraft: &str) -> bool {
        if !self.minimum.is_empty() && versions::key(minecraft) < versions::key(&self.minimum) {
            return false;
        }
        if !self.maximum.is_empty() && versions::key(minecraft) > versions::key(&self.maximum) {
            return false;
        }
        true
    }

    pub fn variant_values(&self, minecraft: Option<&str>) -> Values {
        let Some(minecraft) = minecraft else { return Values::new() };
        self.variants
            .iter()
            .find(|v| versions::matches(minecraft, &v.when))
            .map(|v| v.values.clone())
            .unwrap_or_default()
    }

    pub fn jdk_for(&self, game_java: Option<u32>) -> u32 {
        match self.jdk {
            Jdk::Fixed(v) => v,
            Jdk::Game => game_java.unwrap_or(8).max(self.jdk_min),
        }
    }

    /// What setup-java installs, one per line. The last one becomes JAVA_HOME and runs the build.
    pub fn java_versions(&self, jdk: u32) -> String {
        let mut text = if self.run_jdk != 0 && self.run_jdk != jdk { format!("{jdk}\n{}", self.run_jdk) } else { jdk.to_string() };
        // Labs reads the old Java's runtime library to check calls into Java itself.
        // Fabric Labs reads Java's classes as the old versions have them from a newer JDK's ct.sym.
        if let Some(labs) = &self.labs {
            let needed = if labs.from.is_empty() { labs.java } else { FABRIC_LABS_JDK };
            if !text.lines().any(|l| l == needed.to_string()) {
                text = format!("{needed}\n{text}");
            }
        }
        text
    }

    pub fn excluded(&self, filename: &str) -> bool {
        self.exclude.iter().any(|p| fnmatch(filename, p))
    }
}

#[derive(Debug, Clone)]
pub struct Note {
    pub when: String,
    pub text: String,
}

/// A project on Modrinth, CurseForge or Hangar that the current plugin version is uploaded to.
#[derive(Debug, Clone, Default)]
pub struct Dependency {
    /// Modrinth: project slug or id; CurseForge: project slug; Hangar: project slug
    pub project: String,
    /// Modrinth: required | optional | incompatible | embedded
    /// CurseForge: requiredDependency | optionalDependency | incompatible | embeddedLibrary | tool
    pub kind: String,
    /// Only for these targets; empty means every target
    pub targets: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Store {
    /// modrinth | curseforge | hangar
    pub platform: String,
    /// Modrinth: slug or id; CurseForge: numeric project id; Hangar: slug
    pub project: String,
    /// Targets to upload; empty means every target the platform can take
    pub targets: Vec<String>,
    /// release | beta | alpha (Hangar: the channel name, default "Release")
    pub channel: String,
    /// Name of the version on the platform
    pub version: String,
    pub featured: bool,
    /// Hangar, Velocity plugins: the Velocity versions they run on
    pub velocity_versions: Vec<String>,
    pub dependencies: Vec<Dependency>,
}

impl Store {
    /// Can this store hold files for a target of this platform? CurseForge here means its Minecraft
    /// mods section; Hangar holds Paper and Velocity plugins.
    pub fn takes(&self, platform: &str) -> bool {
        match self.platform.as_str() {
            "curseforge" => ["fabric", "quilt", "forge", "neoforge", "any"].contains(&platform),
            "hangar" => ["paper", "folia", "velocity", "any"].contains(&platform),
            _ => true,
        }
    }

    /// Should this target's jars go to this store?
    pub fn wants(&self, target: &Target) -> bool {
        if self.targets.is_empty() {
            self.takes(&target.platform)
        } else {
            self.targets.contains(&target.id)
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Upload {
    pub stores: Vec<Store>,
}

impl Upload {
    pub fn is_empty(&self) -> bool {
        self.stores.is_empty()
    }
}

/// Starting a real server with each new jar before it is released.
#[derive(Debug, Clone)]
pub struct Smoke {
    /// Targets to test; empty means every target whose platform a test server exists for
    pub targets: Vec<String>,
    /// Only Minecraft versions matching this condition (like ">=1.16"); empty means every version
    pub when: String,
    /// Seconds one server may take to start and stop
    pub timeout: u64,
    /// Servers started at the same time in one build job
    pub parallel: usize,
    /// Java heap for one server, like "2G"
    pub memory: String,
    /// A jar that fails the test is not released
    pub block: bool,
    /// Console commands sent once the server has started, before it is stopped
    pub commands: Vec<String>,
    /// Text the log must show (after the commands ran); a missing one fails the test
    pub expect: Vec<String>,
}

/// Platforms a test server can be started for.
pub const SMOKE_PLATFORMS: [&str; 7] = ["paper", "folia", "velocity", "fabric", "quilt", "neoforge", "forge"];

impl Smoke {
    pub fn wants(&self, target: &Target) -> bool {
        let fits = SMOKE_PLATFORMS.contains(&target.platform.as_str());
        fits && (self.targets.is_empty() || self.targets.contains(&target.id))
    }

    pub fn covers(&self, minecraft: &str) -> bool {
        self.when.is_empty() || versions::matches(minecraft, &self.when)
    }

    /// These settings with the target's own [target.smoke] commands and expected text.
    pub fn for_target(&self, target: &Target) -> Smoke {
        let mut smoke = self.clone();
        if let Some(c) = &target.smoke_commands {
            smoke.commands = c.clone();
        }
        if let Some(e) = &target.smoke_expect {
            smoke.expect = e.clone();
        }
        smoke
    }
}

/// A table of supported Minecraft versions that VersionLoom keeps up to date in a Markdown file.
#[derive(Debug, Clone)]
pub struct ReadmeTable {
    pub file: String,
    /// Add a short line saying the table is kept up to date by VersionLoom
    pub credit: bool,
    /// Where the loom card (an SVG of every version and loader) is kept, shown above the table
    pub card: String,
    /// Where the badge SVG is kept
    pub badge: String,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub name: String,
    pub targets: Vec<Target>,
    pub version_value: String,
    pub version_file: String,
    pub version_pattern: String,
    pub minecraft_minimum: String,
    pub minecraft_maximum: String,
    pub minecraft_exclude: Vec<String>,
    pub title: String,
    pub latest_label: String,
    /// A changelog file whose section for the plugin version goes into the release notes
    pub changelog: String,
    pub tag: String,
    pub version_number: String,
    pub asset: String,
    pub batch_size: usize,
    pub max_builds_per_run: usize,
    pub notes: Vec<Note>,
    pub legacy_before: String,
    /// `check --ci`: the Minecraft versions a pull request check builds
    pub ci_versions: Vec<String>,
    /// `check --ci`: also build the newest Minecraft version every target can build
    pub ci_newest: bool,
    pub upload: Upload,
    pub table: Option<ReadmeTable>,
    pub smoke: Option<Smoke>,
    /// [announce.discord]: a message to a Discord channel when new releases come out
    pub discord: Option<Discord>,
    /// [adapt]: when a version does not build, try the jar of a neighbouring version that fits it
    pub adapt: bool,
    pub root: PathBuf,
}

impl Config {
    pub fn target(&self, id: &str) -> &Target {
        self.targets.iter().find(|t| t.id == id).unwrap_or_else(|| panic!("no target {id}"))
    }

    pub fn has_target(&self, id: &str) -> bool {
        self.targets.iter().any(|t| t.id == id)
    }

    pub fn target_mut(&mut self, id: &str) -> &mut Target {
        self.targets.iter_mut().find(|t| t.id == id).unwrap_or_else(|| panic!("no target {id}"))
    }

    pub fn ids(&self) -> Vec<String> {
        self.targets.iter().map(|t| t.id.clone()).collect()
    }

    pub fn plugin_version(&self) -> Result<String> {
        if !self.version_value.is_empty() {
            return Ok(self.version_value.clone());
        }
        let path = self.root.join(&self.version_file);
        let text = std::fs::read_to_string(&path)
            .map_err(|e| config_error!("[version] file {} cannot be read: {e}", self.version_file))?;
        let re = regex::Regex::new(&format!("(?m){}", self.version_pattern))
            .map_err(|e| config_error!("version.pattern is not a valid regular expression: {e}"))?;
        let caps = re.captures(&text).ok_or_else(|| {
            config_error!("[version] pattern '{}' finds nothing in {}", self.version_pattern, self.version_file)
        })?;
        Ok(caps.get(1).or_else(|| caps.get(0)).map(|m| m.as_str().to_string()).unwrap_or_default())
    }

    pub fn minecraft_wanted(&self, minecraft: &str) -> bool {
        if self.minecraft_exclude.iter().any(|v| v == minecraft) {
            return false;
        }
        if !self.minecraft_minimum.is_empty() && versions::key(minecraft) < versions::key(&self.minecraft_minimum) {
            return false;
        }
        if !self.minecraft_maximum.is_empty() && versions::key(minecraft) > versions::key(&self.minecraft_maximum) {
            return false;
        }
        true
    }
}

// ----------------------------------------------------------------------------- reading TOML

fn kind(v: &Value) -> &'static str {
    match v {
        Value::String(_) => "text",
        Value::Integer(_) => "a number",
        Value::Float(_) => "a decimal number",
        Value::Boolean(_) => "true or false",
        Value::Datetime(_) => "a date",
        Value::Array(_) => "a list",
        Value::Table(_) => "a table",
    }
}

struct Reader<'a> {
    table: &'a Table,
    place: String,
}

impl<'a> Reader<'a> {
    fn new(table: &'a Table, place: &str) -> Self {
        Reader { table, place: place.to_string() }
    }

    fn wrong(&self, name: &str, expected: &str, v: &Value) -> Error {
        config_error!("{}{name} must be {expected}, not {}", self.place, kind(v))
    }

    fn str(&self, name: &str, default: &str) -> Result<String> {
        match self.table.get(name) {
            None => Ok(default.to_string()),
            Some(Value::String(s)) => Ok(s.clone()),
            Some(v) => Err(self.wrong(name, "text", v)),
        }
    }

    fn int(&self, name: &str, default: i64) -> Result<i64> {
        match self.table.get(name) {
            None => Ok(default),
            Some(Value::Integer(i)) => Ok(*i),
            Some(v) => Err(self.wrong(name, "a number", v)),
        }
    }

    fn uint(&self, name: &str, default: i64) -> Result<u32> {
        let v = self.int(name, default)?;
        u32::try_from(v).map_err(|_| config_error!("{}{name} must not be negative", self.place))
    }

    fn bool(&self, name: &str, default: bool) -> Result<bool> {
        match self.table.get(name) {
            None => Ok(default),
            Some(Value::Boolean(b)) => Ok(*b),
            Some(v) => Err(self.wrong(name, "true or false", v)),
        }
    }

    fn list(&self, name: &str, default: &[&str]) -> Result<Vec<String>> {
        match self.table.get(name) {
            None => Ok(default.iter().map(|s| s.to_string()).collect()),
            Some(Value::Array(items)) => items
                .iter()
                .map(|i| match i {
                    Value::String(s) => Ok(s.clone()),
                    other => Err(config_error!("{}{name} must list texts, not {}", self.place, kind(other))),
                })
                .collect(),
            Some(v) => Err(self.wrong(name, "a list", v)),
        }
    }

    fn table(&self, name: &str) -> Result<Option<&'a Table>> {
        match self.table.get(name) {
            None => Ok(None),
            Some(Value::Table(t)) => Ok(Some(t)),
            Some(v) => Err(self.wrong(name, "a table", v)),
        }
    }

    fn tables(&self, name: &str) -> Result<Vec<&'a Table>> {
        match self.table.get(name) {
            None => Ok(Vec::new()),
            Some(Value::Array(items)) => items
                .iter()
                .map(|i| match i {
                    Value::Table(t) => Ok(t),
                    other => Err(config_error!("{}{name} must hold tables, not {}", self.place, kind(other))),
                })
                .collect(),
            Some(v) => Err(self.wrong(name, "a list of tables ([[...]])", v)),
        }
    }

    fn unknown(&self, known: &[&str]) -> Result<()> {
        let mut extra: Vec<&str> = self.table.keys().map(|k| k.as_str()).filter(|k| !known.contains(k)).collect();
        if extra.is_empty() {
            return Ok(());
        }
        extra.sort();
        Err(config_error!("{}unknown keys: {}", self.place, extra.join(", ")))
    }
}

fn release_version(value: String, place: &str) -> Result<String> {
    if !value.is_empty() && !versions::is_release(&value) {
        return Err(config_error!("{place} must be a Minecraft release version like 1.20.5, not '{value}'"));
    }
    Ok(value)
}

fn name_ok(name: &str, first: fn(char) -> bool, rest: fn(char) -> bool) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(first) && chars.all(rest)
}

const KNOWN_TOP: [&str; 13] = ["name", "version", "minecraft", "release", "note", "legacy", "ci", "upload", "table", "smoke", "target", "announce", "adapt"];
const KNOWN_TARGET: [&str; 26] = [
    "id", "platform", "build", "command", "artifact", "label", "install_to", "loaders", "minimum", "maximum", "jdk",
    "jdk_min", "run_jdk", "exclude", "fingerprint_ignore", "patch", "fabric_api", "neoforge_beta", "wait_days", "requirements",
    "missing", "failed", "variant", "labs", "preprocess", "smoke",
];

const STORES: [&str; 3] = ["modrinth", "curseforge", "hangar"];

fn parse_upload(table: Option<&Table>) -> Result<Upload> {
    let mut upload = Upload::default();
    let Some(table) = table else { return Ok(upload) };
    Reader::new(table, "upload.").unknown(&STORES)?;
    for platform in STORES {
        let Some(raw) = Reader::new(table, "upload.").table(platform)? else { continue };
        let place = format!("upload.{platform}.");
        let r = Reader::new(raw, &place);
        r.unknown(&["project", "targets", "channel", "version", "featured", "velocity_versions", "dependency"])?;
        let project = match raw.get("project") {
            Some(Value::Integer(i)) => i.to_string(),
            _ => r.str("project", "")?,
        };
        if project.is_empty() {
            return Err(config_error!("{place}project is required"));
        }
        if platform == "curseforge" && !project.chars().all(|c| c.is_ascii_digit()) {
            return Err(config_error!("{place}project must be the numeric project id shown on the project's CurseForge page"));
        }
        let default_channel = if platform == "hangar" { "Release" } else { "release" };
        let channel = r.str("channel", default_channel)?;
        if platform != "hangar" && !["release", "beta", "alpha"].contains(&channel.as_str()) {
            return Err(config_error!("{place}channel must be release, beta or alpha"));
        }
        let mut dependencies = Vec::new();
        for (i, d) in r.tables("dependency")?.into_iter().enumerate() {
            let dr = Reader::new(d, &format!("{place}dependency #{}: ", i + 1));
            dr.unknown(&["project", "type", "targets"])?;
            let kinds: &[&str] = match platform {
                "modrinth" => &["required", "optional", "incompatible", "embedded"],
                "curseforge" => &["requiredDependency", "optionalDependency", "incompatible", "embeddedLibrary", "tool"],
                _ => &["required", "optional"],
            };
            let kind = dr.str("type", kinds[0])?;
            if !kinds.contains(&kind.as_str()) {
                return Err(config_error!("{place}dependency #{}: type must be one of {}", i + 1, kinds.join(", ")));
            }
            let project = dr.str("project", "")?;
            if project.is_empty() {
                return Err(config_error!("{place}dependency #{}: project is required", i + 1));
            }
            dependencies.push(Dependency { project, kind, targets: dr.list("targets", &[])? });
        }
        upload.stores.push(Store {
            platform: platform.to_string(),
            project,
            targets: r.list("targets", &[])?,
            channel,
            version: r.str("version", "")?,
            featured: r.bool("featured", false)?,
            velocity_versions: r.list("velocity_versions", &[])?,
            dependencies,
        });
    }
    Ok(upload)
}

fn parse_table(table: Option<&Table>) -> Result<Option<ReadmeTable>> {
    let Some(table) = table else { return Ok(None) };
    let r = Reader::new(table, "table.");
    r.unknown(&["file", "credit", "card", "badge"])?;
    let inside = |key: &str, value: &str, example: &str| -> Result<()> {
        if value.starts_with('/') || value.split('/').any(|p| p == "..") || value.ends_with('/') {
            return Err(config_error!("table.{key} must be a path inside the repository, like {example}"));
        }
        Ok(())
    };
    let file = r.str("file", "README.md")?;
    if file.is_empty() {
        return Err(config_error!("table.file must be a path inside the repository, like README.md"));
    }
    inside("file", &file, "README.md")?;
    let card = r.str("card", "")?;
    inside("card", &card, ".github/compatibility.svg")?;
    let badge = r.str("badge", "")?;
    inside("badge", &badge, ".github/compatibility-badge.svg")?;
    for (key, value) in [("card", &card), ("badge", &badge)] {
        if !value.is_empty() && !value.ends_with(".svg") {
            return Err(config_error!("table.{key} must end in .svg"));
        }
    }
    Ok(Some(ReadmeTable { file, credit: r.bool("credit", true)?, card, badge }))
}

/// [announce.discord]: post to a Discord channel through a webhook when new releases come out.
#[derive(Debug, Clone, PartialEq)]
pub struct Discord {
    /// The first line of the message; {{name}}, {{version}} and {{count}} are filled in
    pub text: String,
    /// Let role and user mentions in text notify people
    pub ping: bool,
    /// The name the message is posted under (default: the webhook's own)
    pub username: String,
}

fn parse_discord(table: Option<&Table>) -> Result<Option<Discord>> {
    let Some(table) = table else { return Ok(None) };
    let r = Reader::new(table, "announce.");
    r.unknown(&["discord"])?;
    let Some(raw) = r.table("discord")? else { return Ok(None) };
    let d = Reader::new(raw, "announce.discord.");
    d.unknown(&["text", "ping", "username"])?;
    let text = d.str("text", "**{{name}} v{{version}}** is out.")?;
    // Catch a typo now rather than at release time.
    render(&text, &values(&[("name", "x"), ("version", "1"), ("count", "1")]), "announce.discord.text")?;
    Ok(Some(Discord { text, ping: d.bool("ping", false)?, username: d.str("username", "")? }))
}

/// Console commands for the test server: one line each, no leading slash needed.
fn commands(r: &Reader) -> Result<Vec<String>> {
    let list = r.list("commands", &[])?;
    for c in &list {
        if c.trim().is_empty() || c.contains('\n') {
            return Err(config_error!("{}commands: each command is one non-empty line", r.place));
        }
    }
    Ok(list.into_iter().map(|c| c.trim().trim_start_matches('/').to_string()).collect())
}

fn parse_smoke(table: Option<&Table>) -> Result<Option<Smoke>> {
    let Some(table) = table else { return Ok(None) };
    let r = Reader::new(table, "smoke.");
    r.unknown(&["eula", "targets", "when", "timeout", "parallel", "memory", "block", "commands", "expect"])?;
    if !r.bool("eula", false)? {
        return Err(config_error!(
            "smoke.eula must be true: a Minecraft server only starts once you accept the Minecraft EULA (https://aka.ms/MinecraftEULA), and setting it is how you do that for the test servers"
        ));
    }
    let when = r.str("when", "")?;
    versions::check_condition(&when).map_err(|e| config_error!("smoke.when: {e}"))?;
    let timeout = r.int("timeout", 300)?;
    if timeout < 30 {
        return Err(config_error!("smoke.timeout is in seconds and must be at least 30"));
    }
    let parallel = r.int("parallel", 2)?;
    if !(1..=8).contains(&parallel) {
        return Err(config_error!("smoke.parallel must be between 1 and 8"));
    }
    let memory = r.str("memory", "2G")?;
    if !regex::Regex::new(r"^[1-9][0-9]*[MG]$").unwrap().is_match(&memory) {
        return Err(config_error!("smoke.memory must look like 2G or 1536M"));
    }
    Ok(Some(Smoke { targets: r.list("targets", &[])?, when, timeout: timeout as u64, parallel: parallel as usize, memory, block: r.bool("block", true)?, commands: commands(&r)?, expect: r.list("expect", &[])? }))
}

pub fn parse(data: &Table, root: &Path) -> Result<Config> {
    let top = Reader::new(data, "");
    if let Err(Error::Config(m)) = top.unknown(&KNOWN_TOP) {
        return Err(Error::Config(m.replace("unknown keys", "unknown top-level keys")));
    }
    let name = top.str("name", "")?;
    if !name_ok(&name, |c| c.is_ascii_alphanumeric(), |c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
        return Err(config_error!(
            "name is required and may hold letters, digits, '.', '_' and '-' only (it is used in file names)"
        ));
    }
    let empty = Table::new();
    let version = Reader::new(top.table("version")?.unwrap_or(&empty), "version.");
    let minecraft = Reader::new(top.table("minecraft")?.unwrap_or(&empty), "minecraft.");
    let release = Reader::new(top.table("release")?.unwrap_or(&empty), "release.");
    let legacy = Reader::new(top.table("legacy")?.unwrap_or(&empty), "legacy.");
    let ci = Reader::new(top.table("ci")?.unwrap_or(&empty), "ci.");
    ci.unknown(&["versions", "newest"])?;
    let adapt = Reader::new(top.table("adapt")?.unwrap_or(&empty), "adapt.");
    adapt.unknown(&["enabled"])?;
    let mut ci_versions = Vec::new();
    for v in ci.list("versions", &[])? {
        ci_versions.push(release_version(v, "ci.versions")?);
    }

    let mut config = Config {
        name,
        targets: Vec::new(),
        version_value: version.str("value", "")?,
        version_file: version.str("file", "")?,
        version_pattern: version.str("pattern", "")?,
        minecraft_minimum: release_version(minecraft.str("minimum", "")?, "minecraft.minimum")?,
        minecraft_maximum: release_version(minecraft.str("maximum", "")?, "minecraft.maximum")?,
        minecraft_exclude: minecraft.list("exclude", &[])?,
        title: release.str("title", "{{name}} v{{version}}, MC {{span}}{{latest}}")?,
        latest_label: release.str("latest_label", " (latest)")?,
        changelog: release.str("changelog", "")?,
        tag: release.str("tag", "v{{version}}-mc{{first}}")?,
        version_number: release.str("version_number", "{{version}}+mc{{first}}")?,
        asset: release.str("asset", "{{name}}-{{version}}-{{target}}-mc{{range}}.jar")?,
        batch_size: release.int("batch_size", 8)?.max(0) as usize,
        max_builds_per_run: release.int("max_builds_per_run", 0)?.max(0) as usize,
        notes: Vec::new(),
        legacy_before: legacy.str("before", "")?,
        ci_versions,
        ci_newest: ci.bool("newest", true)?,
        upload: parse_upload(top.table("upload")?)?,
        table: parse_table(top.table("table")?)?,
        smoke: parse_smoke(top.table("smoke")?)?,
        discord: parse_discord(top.table("announce")?)?,
        adapt: adapt.bool("enabled", true)?,
        root: root.to_path_buf(),
    };
    if config.version_value.is_empty() && (config.version_file.is_empty() || config.version_pattern.is_empty()) {
        return Err(config_error!("[version] needs either value, or file and pattern"));
    }
    if !config.version_pattern.is_empty() {
        regex::Regex::new(&config.version_pattern)
            .map_err(|e| config_error!("version.pattern is not a valid regular expression: {e}"))?;
    }
    if config.batch_size < 1 {
        return Err(config_error!("release.batch_size must be at least 1"));
    }
    let tag = config.tag.replace(' ', "");
    if !tag.contains("{{first}}") || !tag.contains("{{version}}") {
        return Err(config_error!(
            "release.tag must contain {{{{version}}}} and {{{{first}}}}, so every release gets its own tag"
        ));
    }

    for (index, note) in top.tables("note")?.into_iter().enumerate() {
        let r = Reader::new(note, &format!("note #{}: ", index + 1));
        let when = r.str("when", "")?;
        versions::check_condition(&when).map_err(|e| config_error!("note #{}: {e}", index + 1))?;
        let text = r.str("text", "")?;
        if text.is_empty() {
            return Err(config_error!("note #{} has no text", index + 1));
        }
        config.notes.push(Note { when, text });
    }

    let raw_targets = top.tables("target")?;
    if raw_targets.is_empty() {
        return Err(config_error!("at least one [[target]] is required"));
    }
    for raw in raw_targets {
        let label_id = raw.get("id").and_then(|v| v.as_str()).unwrap_or("?");
        let r = Reader::new(raw, &format!("target {label_id}: "));
        r.unknown(&KNOWN_TARGET)?;
        let where_ = r.place.clone();
        let id = r.str("id", "")?;
        if !name_ok(&id, |c| c.is_ascii_lowercase() || c.is_ascii_digit(), |c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'
        }) {
            return Err(config_error!("{where_}id is required: lower-case letters, digits and '-'"));
        }
        if config.has_target(&id) {
            return Err(config_error!("{where_}id is used twice"));
        }
        let platform = r.str("platform", "any")?;
        let build = r.str("build", "per-version")?;
        if !PLATFORMS.contains(&platform.as_str()) {
            return Err(config_error!("{where_}platform must be one of {}", PLATFORMS.join(", ")));
        }
        if !BUILD_MODES.contains(&build.as_str()) {
            return Err(config_error!("{where_}build must be one of {}", BUILD_MODES.join(", ")));
        }
        let jdk = match raw.get("jdk") {
            None => Jdk::Fixed(21),
            Some(Value::Integer(i)) if *i > 0 => Jdk::Fixed(*i as u32),
            Some(Value::String(s)) if s == "game" => Jdk::Game,
            Some(_) => return Err(config_error!("{where_}jdk must be a number or \"game\"")),
        };
        if jdk == Jdk::Game && build == "once" {
            return Err(config_error!("{where_}jdk = \"game\" only makes sense with build = \"per-version\""));
        }
        let mut variants = Vec::new();
        for v in r.tables("variant")? {
            let when = Reader::new(v, &where_).str("when", "")?;
            versions::check_condition(&when).map_err(|e| config_error!("{where_}variant: {e}"))?;
            let values = v
                .iter()
                .filter(|(k, _)| *k != "when")
                .map(|(k, val)| {
                    let text = match val {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    (k.clone(), text)
                })
                .collect();
            variants.push(Variant { when, values });
        }
        let default_loaders: Vec<&str> = if platform == "any" { vec![] } else { vec![platform.as_str()] };
        let mut target = Target {
            label: r.str("label", &id)?,
            command: r.str("command", "")?,
            artifact: r.str("artifact", "")?,
            install_to: r.str("install_to", "")?,
            loaders: r.list("loaders", &default_loaders)?,
            minimum: release_version(r.str("minimum", if platform == "velocity" { "1.7.2" } else { "" })?, &format!("{where_}minimum"))?,
            maximum: release_version(r.str("maximum", "")?, &format!("{where_}maximum"))?,
            jdk,
            jdk_min: r.uint("jdk_min", 21)?,
            run_jdk: r.uint("run_jdk", 0)?,
            exclude: r.list("exclude", &["*-sources.jar", "*-dev.jar", "*-javadoc.jar"])?,
            fingerprint_ignore: r.list("fingerprint_ignore", &["META-INF/MANIFEST.MF"])?,
            patch: r.str("patch", "")?,
            fabric_api: r.bool("fabric_api", platform == "fabric")?,
            neoforge_beta: r.bool("neoforge_beta", false)?,
            wait_days: r.int("wait_days", 0)?,
            requirements: r.str("requirements", "")?,
            missing: r.str("missing", "")?,
            failed: r.str("failed", "")?,
            variants,
            labs: None,
            preprocess: r.list("preprocess", &[])?,
            smoke_commands: None,
            smoke_expect: None,
            id,
            platform,
            build,
        };
        if let Some(raw) = r.table("smoke")? {
            let sr = Reader::new(raw, &format!("{where_}smoke."));
            sr.unknown(&["commands", "expect"])?;
            if raw.contains_key("commands") {
                target.smoke_commands = Some(commands(&sr)?);
            }
            if raw.contains_key("expect") {
                target.smoke_expect = Some(sr.list("expect", &[])?);
            }
        }
        if let Some(raw) = r.table("labs")? {
            let place = format!("{where_}labs.");
            let lr = Reader::new(raw, &place);
            lr.unknown(&["check", "api", "shims", "java", "strict", "from"])?;
            if target.platform == "fabric" {
                // Fabric: versions below `from` are built from its jar, then carried back one by one.
                for key in ["check", "api", "shims", "java"] {
                    if raw.contains_key(key) {
                        return Err(config_error!("{place}{key} is for Paper Labs; Fabric Labs takes from = \"...\" and strict"));
                    }
                }
                let from = release_version(lr.str("from", "")?, &format!("{place}from"))?;
                if from.is_empty() {
                    return Err(config_error!("{where_}labs needs from = \"...\": the oldest version the mod builds for; older ones are carried from its jar"));
                }
                if !target.per_version() {
                    return Err(config_error!("{where_}labs on Fabric needs build = \"per-version\""));
                }
                if target.minimum.is_empty() || versions::key(&target.minimum) >= versions::key(&from) {
                    return Err(config_error!("{where_}minimum must be older than labs.from ({from}); the versions in between are the ones Labs carries"));
                }
                if !target.supports(&from) {
                    return Err(config_error!("{place}from ({from}) must be inside the target's minimum and maximum"));
                }
                if !target.fingerprint_ignore.iter().any(|p| p == crate::labs::REPORT_ENTRY) {
                    target.fingerprint_ignore.push(crate::labs::REPORT_ENTRY.into());
                }
                target.labs = Some(Labs { check: vec![], api: String::new(), shims: String::new(), java: 0, strict: lr.bool("strict", false)?, from });
            } else if target.platform != "paper" {
                return Err(config_error!("{where_}labs works for platform = \"paper\" (Paper, Spigot and Bukkit plugins) and \"fabric\" (Fabric mods)"));
            } else {
                if raw.contains_key("from") {
                    return Err(config_error!("{place}from is for Fabric Labs; Paper Labs builds once and checks against check = [...]"));
                }
                let mut check = Vec::new();
                for v in lr.list("check", &[])? {
                    check.push(release_version(v, &format!("{place}check"))?);
                }
                if check.is_empty() {
                    check = [target.minimum.clone(), target.maximum.clone()].into_iter().filter(|v| !v.is_empty()).collect();
                    check.dedup();
                }
                if check.is_empty() {
                    return Err(config_error!("{where_}labs needs check = [...] or the target's minimum and maximum"));
                }
                let api = lr.str("api", "paper")?;
                if api != "paper" && api != "spigot" {
                    return Err(config_error!("{place}api must be \"paper\" or \"spigot\""));
                }
                target.labs = Some(Labs { check, api, shims: lr.str("shims", "")?, java: lr.uint("java", 8)?, strict: lr.bool("strict", false)?, from: String::new() });
            }
        }
        for p in &target.preprocess {
            if p.is_empty() || Path::new(p).is_absolute() || p.split(['/', '\\']).any(|part| part == "..") {
                return Err(config_error!("{where_}preprocess: {p:?} must be a path inside the project"));
            }
        }
        if target.command.is_empty() || target.artifact.is_empty() {
            return Err(config_error!("{where_}command and artifact are required"));
        }
        if !target.patch.is_empty() && !PATCHES.contains(&target.patch.as_str()) {
            return Err(config_error!("{where_}patch must be \"fabric.mod.json\", \"mods.toml\" or left out"));
        }
        let fits = match target.patch.as_str() {
            "fabric.mod.json" => ["fabric", "quilt", "any"].contains(&target.platform.as_str()),
            "mods.toml" => ["forge", "neoforge", "any"].contains(&target.platform.as_str()),
            _ => true,
        };
        if !fits {
            return Err(config_error!("{where_}patch = \"{}\" does not fit platform = \"{}\"", target.patch, target.platform));
        }
        if !target.patch.is_empty() && !target.per_version() {
            return Err(config_error!("{where_}patch only applies to per-version targets"));
        }
        // The patched file names the Minecraft version; VersionLoom rewrites it for shared releases.
        let patched: Vec<String> = match target.patch.as_str() {
            "" => vec![],
            "mods.toml" => MODS_TOML.iter().map(|s| s.to_string()).collect(),
            other => vec![other.to_string()],
        };
        for file in patched {
            if !target.fingerprint_ignore.contains(&file) {
                target.fingerprint_ignore.push(file);
            }
        }
        config.targets.push(target);
    }
    for store in &config.upload.stores {
        for t in store.targets.iter().chain(store.dependencies.iter().flat_map(|d| d.targets.iter())) {
            if !config.has_target(t) {
                return Err(config_error!("upload.{} names target {t}, which is not a [[target]]", store.platform));
            }
        }
        for t in &store.targets {
            let platform = &config.target(t).platform;
            if !store.takes(platform) {
                return Err(config_error!("upload.{} cannot take target {t}: {} does not host {platform} files", store.platform, store.platform));
            }
        }
    }
    if let Some(smoke) = &config.smoke {
        for t in &smoke.targets {
            if !config.has_target(t) {
                return Err(config_error!("smoke.targets names {t}, which is not a [[target]]"));
            }
            let platform = &config.target(t).platform;
            if !SMOKE_PLATFORMS.contains(&platform.as_str()) {
                return Err(config_error!("smoke.targets: no test server for target {t}: {platform} targets have none (only {})", SMOKE_PLATFORMS.join(", ")));
            }
        }
    }
    Ok(config)
}

pub fn parse_str(text: &str, root: &Path) -> Result<Config> {
    let table: Table = text.parse().map_err(|e: toml::de::Error| config_error!("{}", e.to_string().trim()))?;
    parse(&table, root)
}

pub fn load(path: &Path) -> Result<Config> {
    let text = std::fs::read_to_string(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => config_error!("{} not found", path.display()),
        _ => config_error!("{}: {e}", path.display()),
    })?;
    let root = std::fs::canonicalize(path)
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    parse_str(&text, &root).map_err(|e| match e {
        Error::Config(m) => config_error!("{}: {m}", path.display()),
        other => other,
    })
}

pub fn values(pairs: &[(&str, &str)]) -> Values {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_refuses_unknown_names() {
        let v = values(&[("name", "X")]);
        assert_eq!(render("{{name}}-{{ name }}", &v, "t").unwrap(), "X-X");
        assert!(render("{{nmae}}", &v, "t").unwrap_err().to_string().contains("{{nmae}}"));
        assert_eq!(render("a {{ b", &v, "t").unwrap(), "a {{ b");
    }

    #[test]
    fn fnmatch_matches_like_a_shell() {
        assert!(fnmatch("x-sources.jar", "*-sources.jar"));
        assert!(fnmatch("META-INF/MANIFEST.MF", "META-INF/MANIFEST.MF"));
        assert!(fnmatch("a/b/c.class", "*.class"));
        assert!(fnmatch("b.jar", "[ab].jar"));
        assert!(!fnmatch("c.jar", "[!c].jar"));
        assert!(!fnmatch("x.jar", "*-dev.jar"));
    }
}
