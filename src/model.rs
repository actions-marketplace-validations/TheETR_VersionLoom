// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! What a release contains, kept as a hidden comment at the end of its notes.
//!
//! The next run reads it instead of rebuilding anything, and it holds what a Modrinth upload needs:
//! version_number, game_versions and the loaders of each file.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::config::Values;
use crate::{versions, Result};

const MARKER: &str = "<!-- versionloom ";
const SCHEMA: u64 = 1;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TargetState {
    /// built | failed | absent
    pub status: String,
    pub fingerprint: Option<String>,
    pub asset: Option<String>,
    pub loaders: Vec<String>,
    /// e.g. fabric_api, fabric_loader, java
    pub values: Values,
    pub reason: Option<String>,
}

pub type Signature = Vec<(String, Option<String>)>;

impl TargetState {
    pub fn absent() -> Self {
        TargetState { status: "absent".into(), ..Default::default() }
    }

    /// What has to match for two Minecraft versions to share a release.
    pub fn signature(&self) -> (String, Option<String>) {
        if self.status == "built" {
            (self.status.clone(), self.fingerprint.clone())
        } else {
            (self.status.clone(), None)
        }
    }

    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        if let Some(a) = self.asset.as_ref().filter(|s| !s.is_empty()) {
            m.insert("asset".into(), json!(a));
        }
        if let Some(f) = self.fingerprint.as_ref().filter(|s| !s.is_empty()) {
            m.insert("fingerprint".into(), json!(f));
        }
        if !self.loaders.is_empty() {
            m.insert("loaders".into(), json!(self.loaders));
        }
        if let Some(r) = self.reason.as_ref().filter(|s| !s.is_empty()) {
            m.insert("reason".into(), json!(r));
        }
        m.insert("status".into(), json!(self.status));
        if !self.values.is_empty() {
            m.insert("values".into(), json!(self.values));
        }
        Value::Object(m)
    }

    pub fn from_json(data: &Value) -> Self {
        let text = |k: &str| data[k].as_str().map(String::from);
        TargetState {
            status: text("status").unwrap_or_else(|| "absent".into()),
            fingerprint: text("fingerprint"),
            asset: text("asset"),
            loaders: strings(&data["loaders"]),
            values: string_map(&data["values"]),
            reason: text("reason"),
        }
    }
}

pub fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect()
}

pub fn string_map(v: &Value) -> Values {
    v.as_object()
        .into_iter()
        .flatten()
        .map(|(k, x)| (k.clone(), x.as_str().map(String::from).unwrap_or_else(|| x.to_string())))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ReleaseInfo {
    pub name: String,
    pub plugin_version: String,
    pub tag: String,
    pub version_number: String,
    pub minecraft_versions: Vec<String>,
    pub targets: BTreeMap<String, TargetState>,
    /// What went to Modrinth, CurseForge and Hangar, by "store/target"
    pub uploads: BTreeMap<String, UploadRecord>,
}

/// One file sent to a store: the id the store gave it, the GitHub asset it came from and the
/// Minecraft versions it was listed for.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UploadRecord {
    pub id: String,
    pub asset_id: u64,
    /// The jar's fingerprint: a jar built once is the same file in every release that holds it
    pub fingerprint: String,
    pub game_versions: Vec<String>,
}

impl UploadRecord {
    pub fn to_json(&self) -> Value {
        json!({"asset_id": self.asset_id, "fingerprint": self.fingerprint, "game_versions": self.game_versions, "id": self.id})
    }

    pub fn from_json(data: &Value) -> Option<Self> {
        Some(UploadRecord {
            id: data["id"].as_str()?.to_string(),
            asset_id: data["asset_id"].as_u64().unwrap_or(0),
            fingerprint: data["fingerprint"].as_str().unwrap_or("").to_string(),
            game_versions: strings(&data["game_versions"]),
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileInfo {
    pub name: String,
    pub target: String,
    pub loaders: Vec<String>,
}

impl ReleaseInfo {
    pub fn state(&self, target: &str) -> TargetState {
        self.targets.get(target).cloned().unwrap_or_else(TargetState::absent)
    }

    pub fn state_mut(&mut self, target: &str) -> &mut TargetState {
        self.targets.entry(target.to_string()).or_insert_with(TargetState::absent)
    }

    pub fn signature(&self, ids: &[String]) -> Signature {
        ids.iter().map(|t| self.state(t).signature()).collect()
    }

    pub fn files(&self) -> Vec<FileInfo> {
        self.targets
            .iter()
            .filter(|(_, s)| s.status == "built" && s.asset.as_ref().is_some_and(|a| !a.is_empty()))
            .map(|(t, s)| FileInfo { name: s.asset.clone().unwrap(), target: t.clone(), loaders: s.loaders.clone() })
            .collect()
    }

    pub fn loaders(&self) -> Vec<String> {
        let mut seen: Vec<String> = Vec::new();
        for f in self.files() {
            for l in f.loaders {
                if !seen.contains(&l) {
                    seen.push(l);
                }
            }
        }
        seen
    }

    pub fn to_json(&self) -> Value {
        let files: Vec<Value> = self
            .files()
            .into_iter()
            .map(|f| json!({"loaders": f.loaders, "name": f.name, "target": f.target}))
            .collect();
        let targets: Map<String, Value> = self.targets.iter().map(|(t, s)| (t.clone(), s.to_json())).collect();
        let mut m = Map::new();
        m.insert("files".into(), json!(files));
        m.insert("game_versions".into(), json!(versions::sort(&self.minecraft_versions)));
        m.insert("loaders".into(), json!(self.loaders()));
        m.insert("name".into(), json!(self.name));
        m.insert("plugin_version".into(), json!(self.plugin_version));
        m.insert("schema".into(), json!(SCHEMA));
        m.insert("tag".into(), json!(self.tag));
        m.insert("targets".into(), Value::Object(targets));
        if !self.uploads.is_empty() {
            let uploads: Map<String, Value> = self.uploads.iter().map(|(k, r)| (k.clone(), r.to_json())).collect();
            m.insert("uploads".into(), Value::Object(uploads));
        }
        m.insert("version_number".into(), json!(self.version_number));
        Value::Object(m)
    }

    pub fn from_json(data: &Value) -> Option<Self> {
        if data["schema"].as_u64() != Some(SCHEMA) {
            return None;
        }
        let text = |k: &str| data[k].as_str().map(String::from);
        Some(ReleaseInfo {
            name: text("name")?,
            plugin_version: text("plugin_version")?,
            tag: text("tag")?,
            version_number: text("version_number")?,
            minecraft_versions: versions::sort(strings(&data["game_versions"])),
            targets: data["targets"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(t, s)| (t.clone(), TargetState::from_json(s)))
                .collect(),
            uploads: data["uploads"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(k, r)| Some((k.clone(), UploadRecord::from_json(r)?)))
                .collect(),
        })
    }
}

/// JSON with every non-ASCII character and "--" escaped, so it can sit inside an HTML comment.
pub fn comment_safe_json(value: &Value) -> Result<String> {
    let raw = serde_json::to_string(value)?;
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut buf = [0u16; 2];
            for unit in c.encode_utf16(&mut buf) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    Ok(out.replace("--", "-\\u002d"))
}

pub fn embed(notes: &str, info: &ReleaseInfo) -> String {
    let payload = comment_safe_json(&info.to_json()).unwrap_or_default();
    format!("{}\n\n{MARKER}{payload} -->\n", notes.trim_end())
}

pub fn extract(body: Option<&str>) -> Option<ReleaseInfo> {
    let body = body?;
    let start = body.find(MARKER)? + MARKER.len();
    let rest = &body[start..];
    if !rest.starts_with('{') {
        return None;
    }
    let end = rest.find("} -->")?;
    let data: Value = serde_json::from_str(&rest[..=end]).ok()?;
    ReleaseInfo::from_json(&data)
}

/// GitHub may hand notes back with Windows line endings or trimmed; compare what readers see.
pub fn same_text(a: Option<&str>, b: Option<&str>) -> bool {
    let clean = |t: Option<&str>| t.unwrap_or("").replace("\r\n", "\n").trim().to_string();
    clean(a) == clean(b)
}

/// The value that lists the Minecraft versions a jar was started on in a server test and loaded.
pub const TESTED: &str = "tested";

/// The versions in a state's "tested" value.
pub fn tested(values: &Values) -> Vec<String> {
    values.get(TESTED).map(|t| t.split(',').map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).collect()).unwrap_or_default()
}

/// Add versions to the "tested" value, keeping it sorted and without repeats.
pub fn add_tested<S: AsRef<str>>(values: &mut Values, more: &[S]) {
    let mut all = tested(values);
    all.extend(more.iter().map(|v| v.as_ref().to_string()));
    let mut all = versions::sort(&all);
    all.dedup();
    if !all.is_empty() {
        values.insert(TESTED.into(), all.join(","));
    }
}

/// The versions in a state's "adapted" value, each with the version whose jar it uses.
pub fn adapted(values: &Values) -> Vec<(String, String)> {
    values
        .get(crate::adapt::ADAPTED)
        .map(|t| t.split(';').filter_map(|p| p.trim().split_once(" from ").map(|(a, b)| (a.trim().to_string(), b.trim().to_string()))).collect())
        .unwrap_or_default()
}

/// Add to the "adapted" value, sorted by version and without repeats.
pub fn add_adapted(values: &mut Values, more: &[(String, String)]) {
    let mut all = adapted(values);
    all.extend(more.iter().cloned());
    all.sort_by(|a, b| versions::cmp(&a.0, &b.0));
    all.dedup_by(|a, b| a.0 == b.0);
    if !all.is_empty() {
        values.insert(crate::adapt::ADAPTED.into(), all.iter().map(|(a, b)| format!("{a} from {b}")).collect::<Vec<_>>().join("; "));
    }
}
