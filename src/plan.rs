// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! Deciding what one run has to build. Pure: availability and Java versions are handed in.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use crate::config::{Config, Jdk, Values};
use crate::model::ReleaseInfo;
use crate::platforms::Availability;
use crate::{versions, Result};

/// A Minecraft release the project could be published for.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub minecraft: String,
    pub days: Option<i64>,
    pub details_url: String,
}

impl Candidate {
    pub fn new(minecraft: &str, days: Option<i64>) -> Self {
        Candidate { minecraft: minecraft.into(), days, details_url: String::new() }
    }
}

#[derive(Debug, Default, Clone)]
pub struct WorkPlan {
    /// minecraft -> target ids to build for it
    pub wants: BTreeMap<String, Vec<String>>,
    /// new hotfixes waiting for a missing piece
    pub deferred: Vec<String>,
    /// left for the next run by max_builds_per_run
    pub held: Vec<String>,
    pub availability: BTreeMap<String, BTreeMap<String, Availability>>,
    /// target -> (Minecraft version, tag, asset) of each jar already released, for [adapt]
    pub released: BTreeMap<String, Vec<(String, String, String)>>,
}

impl WorkPlan {
    pub fn touched(&self) -> Vec<String> {
        versions::sort(self.wants.keys())
    }
}

/// Rebuilding one Minecraft version rebuilds its whole release, so the release stays consistent.
pub fn expand_rebuild(releases: &[ReleaseInfo], rebuild: &BTreeSet<String>) -> BTreeSet<String> {
    let mut all = rebuild.clone();
    for rel in releases {
        if rel.minecraft_versions.iter().any(|v| rebuild.contains(v)) {
            all.extend(rel.minecraft_versions.iter().cloned());
        }
    }
    all
}

/// Decide which targets to build for which Minecraft versions.
///
/// `releases` are the releases of the current plugin version only, so raising the plugin version
/// starts from nothing and builds every version again. Nothing wanted means no build job starts,
/// which is the normal, cheap case.
pub fn plan_work(
    config: &Config,
    candidates: &[Candidate],
    releases: &[ReleaseInfo],
    rebuild: &BTreeSet<String>,
    availability: &mut dyn FnMut(&str, &Candidate) -> Result<Availability>,
) -> Result<WorkPlan> {
    let ids = config.ids();
    let covered: HashMap<&str, &ReleaseInfo> =
        releases.iter().flat_map(|r| r.minecraft_versions.iter().map(move |v| (v.as_str(), r))).collect();
    let rebuild_all = expand_rebuild(releases, rebuild);
    let mut ordered = candidates.to_vec();
    ordered.sort_by(|a, b| versions::cmp(&a.minecraft, &b.minecraft));
    let mut plan = WorkPlan::default();
    for rel in releases {
        for (t, state) in &rel.targets {
            if let (true, Some(asset)) = (state.status == "built", state.asset.as_ref().filter(|a| !a.is_empty())) {
                for v in &rel.minecraft_versions {
                    plan.released.entry(t.clone()).or_default().push((v.clone(), rel.tag.clone(), asset.clone()));
                }
            }
        }
    }
    let mut cache: HashMap<(String, String), Availability> = HashMap::new();

    let mut avail = |plan: &mut WorkPlan, target: &str, c: &Candidate| -> Result<Availability> {
        let k = (target.to_string(), c.minecraft.clone());
        if let Some(a) = cache.get(&k) {
            return Ok(a.clone());
        }
        let a = availability(target, c)?;
        plan.availability.entry(c.minecraft.clone()).or_default().insert(target.to_string(), a.clone());
        cache.insert(k, a.clone());
        Ok(a)
    };

    let mut per_version_builds = 0usize;
    for (index, candidate) in ordered.iter().enumerate() {
        let v = &candidate.minecraft;
        let mut wants: Vec<String> = Vec::new();
        match covered.get(v.as_str()) {
            None => {
                if index > 0 {
                    let previous = &ordered[index - 1];
                    if let Some(prev_release) = covered.get(previous.minecraft.as_str()) {
                        if versions::family(&previous.minecraft) == versions::family(v) {
                            // A brand-new hotfix that is missing a jar its sibling has: waiting a few days
                            // (the target's wait_days) lets it join its sibling's release instead of being
                            // published without that jar now and splitting off for good.
                            let mut wait = false;
                            for t in &ids {
                                if prev_release.state(t).status == "built" && avail(&mut plan, t, candidate)?.status == "pending" {
                                    wait = true;
                                    break;
                                }
                            }
                            if wait {
                                plan.deferred.push(v.clone());
                                continue;
                            }
                        }
                    }
                }
                for t in &ids {
                    if avail(&mut plan, t, candidate)?.is_available() {
                        wants.push(t.clone());
                    }
                }
                if !wants.is_empty() && config.max_builds_per_run > 0 {
                    let cost = wants.iter().filter(|t| config.target(t).per_version()).count();
                    if per_version_builds > 0 && per_version_builds + cost > config.max_builds_per_run {
                        plan.held.push(v.clone());
                        continue;
                    }
                    per_version_builds += cost;
                }
            }
            Some(release) => {
                let rebuilding = rebuild_all.contains(v);
                for t in &ids {
                    // Fill in a jar that could not be made when the release was published (Paper or Fabric
                    // API came out later). A failed build is not retried on its own, so a broken version does
                    // not cost minutes every day; "rebuild" or a new plugin version retries it.
                    if !rebuilding && release.state(t).status != "absent" {
                        continue;
                    }
                    if avail(&mut plan, t, candidate)?.is_available() {
                        wants.push(t.clone());
                    }
                }
            }
        }
        if !wants.is_empty() {
            plan.wants.insert(v.clone(), wants);
        }
    }

    // A release that spans several versions gets a filled-in jar only when it can be made for all of them.
    let known: BTreeSet<&str> = ordered.iter().map(|c| c.minecraft.as_str()).collect();
    for release in releases {
        let group = &release.minecraft_versions;
        if group.len() < 2 || group.iter().any(|v| rebuild_all.contains(v)) {
            continue;
        }
        for t in &ids {
            let having: Vec<&String> =
                group.iter().filter(|v| plan.wants.get(*v).is_some_and(|w| w.contains(t))).collect();
            if having.is_empty() || (having.len() == group.len() && group.iter().all(|v| known.contains(v.as_str()))) {
                continue;
            }
            for v in having {
                let list = plan.wants.get_mut(v).unwrap();
                list.retain(|x| x != t);
                if list.is_empty() {
                    plan.wants.remove(v);
                }
            }
        }
    }

    // Fabric Labs builds older versions from labs.from's jar, so that version's pieces are needed too.
    for target in &config.targets {
        let Some(labs) = target.labs.as_ref().filter(|l| !l.from.is_empty()) else { continue };
        let carried: Vec<String> =
            plan.wants.iter().filter(|(v, ts)| ts.contains(&target.id) && labs.carries(v)).map(|(v, _)| v.clone()).collect();
        if carried.is_empty() {
            continue;
        }
        if avail(&mut plan, &target.id, &Candidate::new(&labs.from, None))?.is_available() {
            continue;
        }
        for v in carried {
            let list = plan.wants.get_mut(&v).unwrap();
            list.retain(|x| x != &target.id);
            if list.is_empty() {
                plan.wants.remove(&v);
            }
        }
    }
    Ok(plan)
}

/// The item a carried version is built from: labs.from with its own pieces and variant values.
fn donor(target: &crate::config::Target, plan: &WorkPlan, java: &mut dyn FnMut(&str) -> Result<Option<u32>>) -> Result<Option<Item>> {
    let Some(labs) = target.labs.as_ref().filter(|l| !l.from.is_empty()) else { return Ok(None) };
    let from = labs.from.clone();
    let mut values = plan.availability.get(&from).and_then(|a| a.get(&target.id)).map(|a| a.values.clone()).unwrap_or_default();
    values.extend(target.variant_values(Some(&from)));
    let game_java = if target.jdk == Jdk::Game { java(&from)? } else { None };
    Ok(Some(Item { minecraft: Some(from), java: game_java, values, donor: None, fallback: None }))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub minecraft: Option<String>,
    pub java: Option<u32>,
    #[serde(default)]
    pub values: Values,
    /// Fabric Labs: build this item from the donor (labs.from), then carry the jar back to `minecraft`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub donor: Option<Box<Item>>,
    /// [adapt]: the nearest version already released for this target, tried if this one does not build
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<Fallback>,
}

/// A released jar a failed build can fall back to: the Minecraft version it was built for and where it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fallback {
    pub minecraft: String,
    pub tag: String,
    pub asset: String,
}

/// One test server: start Minecraft `minecraft` with the jar on Java `java`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SmokeRun {
    pub minecraft: String,
    pub java: u32,
    #[serde(default)]
    pub values: Values,
}

/// Add the Java versions the test servers need in front, so the last line (JAVA_HOME) stays the
/// one that runs the build.
fn with_server_java(java_versions: String, runs: &[SmokeRun]) -> String {
    let mut lines: Vec<String> = java_versions.lines().map(String::from).collect();
    let mut extra: Vec<u32> = runs.iter().map(|r| r.java).filter(|j| !lines.contains(&j.to_string())).collect();
    extra.sort();
    extra.dedup();
    for (i, j) in extra.into_iter().enumerate() {
        lines.insert(i, j.to_string());
    }
    lines.join("\n")
}

/// The Java that runs the Velocity proxy in server tests.
pub const VELOCITY_JAVA: u32 = 25;

/// One build job of the Actions matrix.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Batch {
    pub id: String,
    pub name: String,
    pub target: String,
    pub jdk: u32,
    #[serde(default)]
    pub java_versions: String,
    pub items: Vec<Item>,
    /// Servers to start with the new jar: one per Minecraft version newly covered ([smoke])
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub smoke: Vec<SmokeRun>,
}

/// Build jobs for the Actions matrix.
///
/// GitHub bills every job rounded up to a whole minute and each job spends time on setup, so several
/// Minecraft versions are built one after another in one job (release.batch_size). Versions in a job
/// share the JDK that compiles them.
pub fn batches(config: &Config, plan: &WorkPlan, java: &mut dyn FnMut(&str) -> Result<Option<u32>>) -> Result<Vec<Batch>> {
    let mut result: Vec<Batch> = Vec::new();
    let touched = plan.touched();
    for target in &config.targets {
        let wanted: Vec<&String> = touched.iter().filter(|v| plan.wants[*v].contains(&target.id)).collect();
        if wanted.is_empty() {
            continue;
        }
        let smoke = config.smoke.as_ref().filter(|s| s.wants(target));
        let server = |v: &String, game_java: Option<u32>, java: &mut dyn FnMut(&str) -> Result<Option<u32>>| -> Result<Option<SmokeRun>> {
            let Some(s) = smoke else { return Ok(None) };
            if !s.covers(v) {
                return Ok(None);
            }
            let java = match game_java {
                Some(j) => j,
                None => java(v)?.unwrap_or(21),
            };
            let mut values = plan.availability.get(v).and_then(|a| a.get(&target.id)).map(|a| a.values.clone()).unwrap_or_default();
            values.extend(target.variant_values(Some(v)));
            Ok(Some(SmokeRun { minecraft: v.clone(), java, values }))
        };
        if !target.per_version() {
            let jdk = target.jdk_for(None);
            let mut runs = Vec::new();
            for v in &wanted {
                runs.extend(server(v, None, &mut *java)?);
            }
            if target.platform == "velocity" {
                // A proxy plugin runs on the one newest Velocity, whatever Minecraft versions it covers.
                runs = runs.pop().map(|mut r| {
                    r.minecraft = "proxy".into();
                    r.java = VELOCITY_JAVA;
                    r.values.clear();
                    r
                }).into_iter().collect();
            }
            result.push(Batch {
                id: target.id.clone(),
                name: target.id.clone(),
                target: target.id.clone(),
                jdk,
                java_versions: with_server_java(target.java_versions(jdk), &runs),
                items: vec![Item { minecraft: None, java: None, values: Values::new(), donor: None, fallback: None }],
                smoke: runs,
            });
            continue;
        }
        let mut runs: HashMap<String, SmokeRun> = HashMap::new();
        let mut by_jdk: BTreeMap<u32, Vec<Item>> = BTreeMap::new();
        let from = donor(target, plan, &mut *java)?;
        for v in wanted {
            let carried = target.labs.as_ref().is_some_and(|l| l.carries(v));
            // A carried jar is lowered to the Java its version runs, so that Java is needed either way.
            let game_java = if target.jdk == Jdk::Game || carried { java(v)? } else { None };
            let mut values = plan.availability.get(v).and_then(|a| a.get(&target.id)).map(|a| a.values.clone()).unwrap_or_default();
            values.extend(target.variant_values(Some(v)));
            if let Some(run) = server(v, game_java, &mut *java)? {
                runs.insert(v.clone(), run);
            }
            let donor = if carried { from.clone().map(Box::new) } else { None };
            // Items in a job share the JDK that compiles them: a carried item compiles as its donor.
            let jdk = match &donor {
                Some(d) => target.jdk_for(d.java),
                None => target.jdk_for(game_java),
            };
            by_jdk.entry(jdk).or_default().push(Item { minecraft: Some(v.clone()), java: game_java, values, fallback: if config.adapt && donor.is_none() { fallback(plan, &target.id, v) } else { None }, donor });
        }
        for (jdk, items) in by_jdk {
            for chunk in items.chunks(config.batch_size) {
                let names: Vec<&str> = chunk.iter().filter_map(|i| i.minecraft.as_deref()).collect();
                let chunk_runs: Vec<SmokeRun> = names.iter().filter_map(|n| runs.get(*n).cloned()).collect();
                result.push(Batch {
                    id: format!("{}-{}", target.id, result.len()),
                    name: format!("{} {}", target.id, versions::span(&names)),
                    target: target.id.clone(),
                    jdk,
                    java_versions: with_server_java(target.java_versions(jdk), &chunk_runs),
                    items: chunk.to_vec(),
                    smoke: chunk_runs,
                });
            }
        }
    }
    Ok(result)
}

/// The released jar nearest to `minecraft` for a target: the closest older version first, else the
/// closest newer one. A version being built again is not its own fallback.
pub fn fallback(plan: &WorkPlan, target: &str, minecraft: &str) -> Option<Fallback> {
    let list = plan.released.get(target)?;
    let key = versions::key(minecraft);
    let older = list.iter().filter(|(v, _, _)| versions::key(v) < key).max_by(|a, b| versions::cmp(&a.0, &b.0));
    let newer = list.iter().filter(|(v, _, _)| versions::key(v) > key).min_by(|a, b| versions::cmp(&a.0, &b.0));
    older.or(newer).map(|(v, tag, asset)| Fallback { minecraft: v.clone(), tag: tag.clone(), asset: asset.clone() })
}
