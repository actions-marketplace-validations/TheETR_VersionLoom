// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! Creating and updating GitHub releases from one run's build results.
//!
//! Every step is safe to repeat: a run that stops halfway leaves things the next run finishes. New
//! releases are made as drafts first and only published once all their files are uploaded, so a
//! release that readers can see always has its files.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::Config;
use crate::github::{assets, id, text, Repo};
use crate::group::{build_groups, BuildResult, Group, Results};
use crate::model::{extract, same_text, ReleaseInfo};
use crate::plan::Batch;
use crate::platforms::Availability;
use crate::{fail, jars, notes, Result};

pub const SUMS: &str = "SHA256SUMS.txt";

/// What `check` hands to the build jobs and to `publish`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    pub versionloom: String,
    pub plugin_version: String,
    pub repository: String,
    pub order: Vec<String>,
    pub releases: Vec<Value>,
    pub rebuild: Vec<String>,
    pub wants: BTreeMap<String, Vec<String>>,
    pub deferred: Vec<String>,
    pub held: Vec<String>,
    pub availability: BTreeMap<String, BTreeMap<String, Availability>>,
    pub batches: Vec<Batch>,
}

impl Plan {
    pub fn release_infos(&self) -> Vec<ReleaseInfo> {
        self.releases.iter().filter_map(ReleaseInfo::from_json).collect()
    }
}

fn find_results(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            find_results(&path, out);
        } else if path.to_string_lossy().ends_with(".result.json") {
            out.push(path);
        }
    }
}

pub fn load_results(dir: Option<&Path>) -> Result<Results> {
    let mut results = Results::new();
    let Some(dir) = dir else { return Ok(results) };
    let mut files = Vec::new();
    find_results(dir, &mut files);
    files.sort();
    for path in files {
        let mut result: BuildResult = serde_json::from_slice(&std::fs::read(&path)?)?;
        if let (Some(jar), Some(parent)) = (&result.jar, path.parent()) {
            result.jar = Some(parent.join(jar).to_string_lossy().to_string());
        }
        results.insert((result.target.clone(), result.minecraft.clone()), result);
    }
    Ok(results)
}

#[derive(Debug, Default)]
pub struct Summary {
    pub published: Vec<String>,
    /// (tag, title) of the releases this run created, oldest Minecraft first
    pub created: Vec<(String, String)>,
    pub held: Vec<String>,
    pub nothing_built: Vec<String>,
    pub problems: Vec<String>,
}

pub struct Publisher<'a> {
    pub config: &'a Config,
    pub gh: &'a mut dyn Repo,
    pub dry: bool,
    pub summary: &'a mut dyn FnMut(&str),
    work: PathBuf,
}

impl<'a> Publisher<'a> {
    pub fn new(config: &'a Config, gh: &'a mut dyn Repo, dry: bool, summary: &'a mut dyn FnMut(&str)) -> Self {
        static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let work = std::env::temp_dir().join(format!("versionloom-{}-{}-{n}", std::process::id(), crate::time::now()));
        Publisher { config, gh, dry, summary, work }
    }

    fn say(&mut self, line: &str) {
        (self.summary)(line);
    }

    fn asset_named(release: Option<&Value>, name: Option<&str>) -> Option<Value> {
        let (release, name) = (release?, name?);
        assets(release).into_iter().find(|a| text(a, "name") == name)
    }

    pub fn publish_group(&mut self, group: &Group, live: Option<&Value>, repository: &str, current: &str) -> Result<()> {
        let info = &group.info;
        // final asset name -> new bytes, or None to keep (and maybe rename) an existing one
        let mut files: Vec<(String, Option<Vec<u8>>)> = Vec::new();
        let mut renames: Vec<(String, String)> = Vec::new();
        let mut digests: BTreeMap<String, String> = BTreeMap::new();

        for target in &self.config.targets {
            let state = info.state(&target.id);
            if state.status != "built" {
                continue;
            }
            let name = state.asset.clone().unwrap_or_default();
            if let Some(jar) = group.fresh.get(&target.id) {
                let mut data = std::fs::read(jar).map_err(|e| fail!("{jar}: {e}"))?;
                data = jars::patch(&target.patch, &data, &info.minecraft_versions)?;
                files.push((name, Some(data)));
                continue;
            }
            let old = group.old_assets.get(&target.id).cloned();
            let asset = Self::asset_named(live, old.as_deref());
            if group.repatch.contains(&target.id) {
                let asset = asset.ok_or_else(|| {
                    fail!("{}: {} is missing from the release, so it cannot be updated", info.tag, old.clone().unwrap_or_default())
                })?;
                let data = self.gh.download_asset(&asset)?;
                files.push((name, Some(jars::patch(&target.patch, &data, &info.minecraft_versions)?)));
                continue;
            }
            let asset = asset.ok_or_else(|| fail!("{}: {} is missing from the release", info.tag, old.clone().unwrap_or_default()))?;
            let old = old.unwrap_or_default();
            if old != name {
                renames.push((old, name.clone()));
            }
            let digest = text(&asset, "digest").to_string();
            let sum = match digest.strip_prefix("sha256:") {
                Some(d) => d.to_string(),
                None => jars::sha256(&self.gh.download_asset(&asset)?),
            };
            digests.insert(name.clone(), sum);
            files.push((name, None));
        }
        for (name, data) in &files {
            if let Some(d) = data {
                digests.insert(name.clone(), jars::sha256(d));
            }
        }
        let sums: String = digests.iter().map(|(n, d)| format!("{d}  {n}\n")).collect();
        let built: Vec<String> = files.iter().map(|(n, _)| n.clone()).collect();
        if !sums.is_empty() {
            files.push((SUMS.into(), Some(sums.into_bytes())));
        }

        let title = notes::title(self.config, info, current)?;
        let body = notes::body(self.config, info, repository, current)?;
        let list = if built.is_empty() { "no jars".to_string() } else { built.join(", ") };
        self.say(&format!("- {} **{title}** (`{}`): {list}", if group.is_new { "Create" } else { "Update" }, info.tag));
        if self.dry {
            return Ok(());
        }

        let folder = self.work.join(&info.tag);
        std::fs::create_dir_all(&folder)?;
        if group.is_new {
            let release = match live {
                Some(draft) => draft.clone(), // a draft left by an interrupted run
                None => {
                    if self.gh.tag_exists(&info.tag)? {
                        return Err(fail!(
                            "tag {} already exists without a release made by VersionLoom. Delete that tag or raise the plugin version, then run again.",
                            info.tag
                        ));
                    }
                    let sha = std::env::var("GITHUB_SHA").unwrap_or_else(|_| "main".into());
                    self.gh.create_release(&info.tag, &sha, &title, &body)?
                }
            };
            self.sync_assets(&release, &files, &renames, &folder)?;
            self.gh.edit_release(id(&release), json!({"name": title, "body": body, "draft": false, "make_latest": "false"}))?;
        } else {
            let live = live.ok_or_else(|| fail!("{}: the release is gone", info.tag))?;
            self.sync_assets(live, &files, &renames, &folder)?;
            self.gh.edit_release(id(live), json!({"name": title, "body": body}))?;
        }
        Ok(())
    }

    fn sync_assets(&mut self, release: &Value, files: &[(String, Option<Vec<u8>>)], renames: &[(String, String)], folder: &Path) -> Result<()> {
        let mut existing: HashMap<String, Value> = assets(release).into_iter().map(|a| (text(&a, "name").to_string(), a)).collect();
        let renamed: BTreeSet<&str> = renames.iter().map(|(o, _)| o.as_str()).collect();
        // Upload what is new first, so a stop halfway never leaves a release without its files.
        for (name, data) in files {
            let Some(data) = data else { continue };
            if existing.contains_key(name) && !renamed.contains(name.as_str()) {
                let old = existing.remove(name).unwrap();
                self.gh.delete_asset(id(&old))?;
            }
            let path = folder.join(name);
            std::fs::write(&path, data)?;
            let uploaded = self.gh.upload_asset(release, &path, name)?;
            existing.insert(name.clone(), uploaded);
        }
        for (old, new) in renames {
            if new != old {
                if let Some(taken) = existing.remove(new) {
                    self.gh.delete_asset(id(&taken))?;
                }
            }
            let asset = existing.remove(old).ok_or_else(|| fail!("{old} is missing from the release"))?;
            let renamed = self.gh.rename_asset(id(&asset), new)?;
            existing.insert(new.clone(), renamed);
        }
        let wanted: BTreeSet<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        let mut extra: Vec<&Value> = existing.iter().filter(|(n, _)| !wanted.contains(n.as_str())).map(|(_, a)| a).collect();
        extra.sort_by_key(|a| id(a));
        let extra: Vec<u64> = extra.into_iter().map(id).collect();
        for asset in extra {
            self.gh.delete_asset(asset)?;
        }
        Ok(())
    }

    pub fn run(&mut self, plan: &Plan, results_dir: Option<&Path>) -> Result<Summary> {
        let repository = plan.repository.clone();
        let current = plan.plugin_version.clone();
        let results = load_results(results_dir)?;
        let releases = plan.release_infos();
        let outcome = build_groups(self.config, &current, &plan.order, &releases, &plan.wants, &results, &plan.availability)?;

        let mode = if self.dry { "dry run, nothing is changed" } else { "publishing" };
        self.say(&format!("### {} v{current}: {mode}", self.config.name));
        let live_all = if !self.dry || self.gh.has_token() { self.gh.releases(true)? } else { Vec::new() };
        let by_tag: HashMap<String, Value> = live_all.iter().map(|r| (text(r, "tag_name").to_string(), r.clone())).collect();
        let mut done: BTreeSet<String> = BTreeSet::new();
        let mut created: Vec<(String, String)> = Vec::new();
        let mut failures: Vec<String> = Vec::new();
        for group in &outcome.groups {
            let live = by_tag.get(&group.info.tag);
            if group.is_new && live.is_some_and(|r| r["draft"].as_bool() != Some(true)) {
                failures.push(format!("{}: a published release with this tag already exists; left as it is", group.info.tag));
                continue;
            }
            // One broken release must not stop the others.
            match self.publish_group(group, live, &repository, &current) {
                Ok(()) => {
                    done.insert(group.info.tag.clone());
                    if group.is_new {
                        created.push((group.info.tag.clone(), notes::title(self.config, &group.info, &current)?));
                    }
                }
                Err(e) => failures.push(format!("{}: {e}", group.info.tag)),
            }
        }

        // Titles and notes of every other VersionLoom release (only the current version says "latest"),
        // and GitHub's Latest mark on the newest release of the current version.
        let mut finals: BTreeMap<String, ReleaseInfo> = releases.iter().map(|r| (r.tag.clone(), r.clone())).collect();
        for g in &outcome.groups {
            if done.contains(&g.info.tag) || self.dry {
                finals.insert(g.info.tag.clone(), g.info.clone());
            }
        }
        let live_now: Vec<Value> = if !self.dry && self.gh.has_token() { self.gh.releases(false)? } else { live_all.clone() };
        for release in live_now.iter().filter(|r| r["draft"].as_bool() != Some(true)) {
            let tag = text(release, "tag_name");
            if done.contains(tag) {
                continue;
            }
            let Some(info) = extract(release["body"].as_str()) else { continue };
            let want_title = notes::title(self.config, &info, &current)?;
            let want_body = notes::body(self.config, &info, &repository, &current)?;
            if want_title != text(release, "name") || !same_text(Some(&want_body), release["body"].as_str()) {
                self.say(&format!("- Refresh title and notes of `{tag}` → \"{want_title}\""));
                if !self.dry {
                    if let Err(e) = self.gh.edit_release(id(release), json!({"name": want_title, "body": want_body})) {
                        failures.push(format!("{tag}: {e}"));
                    }
                }
            }
        }

        let finals: Vec<ReleaseInfo> = finals.into_values().collect();
        if let Some(top) = notes::newest(&finals, &current) {
            let latest = if self.gh.has_token() { self.gh.latest_tag()? } else { None };
            if latest.as_deref() != Some(top.tag.as_str()) {
                self.say(&format!("- GitHub's Latest mark → `{}`", top.tag));
                if !self.dry {
                    let target = self.gh.releases(false)?.into_iter().find(|r| text(r, "tag_name") == top.tag);
                    if let Some(r) = target {
                        self.gh.make_latest(id(&r))?;
                    }
                }
            }
        }

        if !outcome.nothing_built.is_empty() {
            self.say(&format!("- Not released, no jar was built (tried again next run): {}", outcome.nothing_built.join(", ")));
        }
        if !outcome.held.is_empty() {
            self.say(&format!("- Held back for the next run (a build they need did not finish): {}", outcome.held.join(", ")));
        }
        let mut problems = outcome.problems.clone();
        problems.extend(failures);
        for p in &problems {
            self.say(&format!("- ⚠️ {p}"));
        }
        let _ = std::fs::remove_dir_all(&self.work);
        Ok(Summary { published: done.into_iter().collect(), created, held: outcome.held, nothing_built: outcome.nothing_built, problems })
    }
}
