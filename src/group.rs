// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! Turning one run's build results into release changes.
//!
//! Minecraft versions are handled oldest first. A version joins the release of the version right before
//! it (with no other Minecraft release in between) only when every target is in the same state for both:
//! the same code fingerprint, or missing on both, or failed on both. Otherwise it starts a new release.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use crate::config::{render, values, Config, Values};
use crate::model::{ReleaseInfo, TargetState};
use crate::platforms::Availability;
use crate::{versions, Result};

/// What one build reports, written by `versionloom build` as <target>-<mc>.result.json.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuildResult {
    pub target: String,
    /// None for a target built once
    pub minecraft: Option<String>,
    /// built | failed
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jar: Option<String>,
    #[serde(default)]
    pub values: Values,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default)]
    pub seconds: u64,
}

pub type Results = HashMap<(String, Option<String>), BuildResult>;

#[derive(Debug, Clone)]
pub struct Group {
    pub info: ReleaseInfo,
    pub is_new: bool,
    pub changed: bool,
    /// target -> jar built in this run to put in the release
    pub fresh: BTreeMap<String, String>,
    /// targets whose existing jar needs new metadata
    pub repatch: BTreeSet<String>,
    /// target -> asset name before this run
    pub old_assets: BTreeMap<String, String>,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub groups: Vec<Group>,
    /// not published: a build they need did not report back
    pub held: Vec<String>,
    /// not published: no build of theirs made a jar, so a release would have nothing to download
    pub nothing_built: Vec<String>,
    /// releases left unchanged, with the reason
    pub problems: Vec<String>,
}

fn new_state(config: &Config, target: &str, result: Option<&BuildResult>) -> TargetState {
    match result {
        None => TargetState::absent(),
        Some(r) if r.status == "built" => TargetState {
            status: "built".into(),
            fingerprint: r.fingerprint.clone(),
            loaders: config.target(target).loaders.clone(),
            values: r.values.clone(),
            ..Default::default()
        },
        Some(r) => TargetState {
            status: "failed".into(),
            reason: Some(r.reason.clone().unwrap_or_else(|| "the build failed".into())),
            values: r.values.clone(),
            ..Default::default()
        },
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_groups(
    config: &Config,
    plugin_version: &str,
    order: &[String],
    releases: &[ReleaseInfo],
    wants: &BTreeMap<String, Vec<String>>,
    results: &Results,
    availability: &BTreeMap<String, BTreeMap<String, Availability>>,
) -> Result<Outcome> {
    let ids = config.ids();
    let once: BTreeSet<String> = config.targets.iter().filter(|t| !t.per_version()).map(|t| t.id.clone()).collect();
    let mut groups: Vec<Group> = releases
        .iter()
        .map(|rel| Group {
            info: rel.clone(),
            is_new: false,
            changed: false,
            fresh: Default::default(),
            repatch: Default::default(),
            old_assets: rel.targets.iter().filter_map(|(t, s)| s.asset.clone().map(|a| (t.clone(), a))).collect(),
        })
        .collect();
    let mut group_of: HashMap<String, usize> = HashMap::new();
    for (i, g) in groups.iter().enumerate() {
        for v in &g.info.minecraft_versions {
            group_of.insert(v.clone(), i);
        }
    }
    let mut outcome = Outcome::default();
    let mut updates: BTreeMap<usize, BTreeMap<String, Vec<BuildResult>>> = BTreeMap::new();
    let result_for = |t: &str, v: &str| results.get(&(t.to_string(), if once.contains(t) { None } else { Some(v.to_string()) }));

    for v in versions::sort(wants.keys()) {
        let wanted = &wants[&v];
        let found: Vec<(String, Option<&BuildResult>)> = wanted.iter().map(|t| (t.clone(), result_for(t, &v))).collect();
        // A build that never reported back, or a failed build of a target made once (one jar for every
        // release), holds the version back for the next run rather than publishing it incomplete.
        if found.iter().any(|(t, r)| r.is_none() || (once.contains(t) && r.unwrap().status != "built")) {
            outcome.held.push(v.clone());
            continue;
        }
        let found: BTreeMap<String, &BuildResult> = found.into_iter().map(|(t, r)| (t, r.unwrap())).collect();

        if let Some(&gi) = group_of.get(&v) {
            let per_target = updates.entry(gi).or_default();
            for (t, r) in &found {
                per_target.entry(t.clone()).or_default().push((*r).clone());
            }
            continue;
        }
        // A new release with no jar at all would only say that every build failed. Leave the version
        // without a release, so the next run tries it again.
        if !found.values().any(|r| r.status == "built" && r.jar.is_some()) {
            outcome.nothing_built.push(v.clone());
            continue;
        }

        let mut states: BTreeMap<String, TargetState> =
            ids.iter().map(|t| (t.clone(), new_state(config, t, found.get(t).copied()))).collect();
        for t in &ids {
            if found.contains_key(t) {
                continue;
            }
            if let Some(a) = availability.get(&v).and_then(|m| m.get(t)) {
                states.get_mut(t).unwrap().reason = (!a.reason.is_empty()).then(|| a.reason.clone());
            }
        }
        let signature: Vec<_> = ids.iter().map(|t| states[t].signature()).collect();
        let before = order.iter().position(|x| *x == v).filter(|i| *i > 0).map(|i| order[i - 1].clone());
        let previous = before.as_ref().and_then(|b| group_of.get(b).copied());

        if let (Some(pi), Some(before)) = (previous, before.as_ref()) {
            let prev = &groups[pi];
            if prev.info.signature(&ids) == signature && prev.info.minecraft_versions.last() == Some(before) {
                let prev = &mut groups[pi];
                let mut list = prev.info.minecraft_versions.clone();
                list.push(v.clone());
                prev.info.minecraft_versions = versions::sort(list);
                for t in &ids {
                    // The release lists every version its jar loaded on in a server test.
                    let more = crate::model::tested(&states[t].values);
                    if !more.is_empty() {
                        if let Some(state) = prev.info.targets.get_mut(t) {
                            crate::model::add_tested(&mut state.values, &more);
                        }
                    }
                    let more = crate::model::adapted(&states[t].values);
                    if !more.is_empty() {
                        if let Some(state) = prev.info.targets.get_mut(t) {
                            crate::model::add_adapted(&mut state.values, &more);
                        }
                    }
                    if states[t].status != "built" || prev.is_new || prev.fresh.contains_key(t) {
                        continue; // the jar from this run already goes in; only its metadata needs the new list
                    }
                    if !config.target(t).patch.is_empty() {
                        prev.repatch.insert(t.clone());
                    }
                }
                prev.changed = true;
                group_of.insert(v.clone(), pi);
                continue;
            }
        }

        let tag_values = values(&[("name", &config.name), ("version", plugin_version), ("first", &v)]);
        let info = ReleaseInfo {
            name: config.name.clone(),
            plugin_version: plugin_version.into(),
            tag: render(&config.tag, &tag_values, "release.tag")?,
            version_number: render(&config.version_number, &tag_values, "release.version_number")?,
            minecraft_versions: vec![v.clone()],
            targets: states,
            uploads: Default::default(),
        };
        let mut group = Group {
            info,
            is_new: true,
            changed: true,
            fresh: Default::default(),
            repatch: Default::default(),
            old_assets: Default::default(),
        };
        for (t, r) in &found {
            if r.status == "built" {
                if let Some(jar) = &r.jar {
                    group.fresh.insert(t.clone(), jar.clone());
                }
            }
        }
        groups.push(group);
        group_of.insert(v.clone(), groups.len() - 1);
    }

    // Rebuilt or filled-in targets of existing releases: every version of the release has to agree.
    for (gi, per_target) in updates {
        let group = &mut groups[gi];
        let mut new_states: BTreeMap<String, TargetState> = BTreeMap::new();
        let mut fresh: BTreeMap<String, String> = BTreeMap::new();
        let mut problem = None;
        for (t, rs) in &per_target {
            let prints: BTreeSet<Option<String>> =
                rs.iter().filter(|r| r.status == "built").map(|r| r.fingerprint.clone()).collect();
            if let Some(failed) = rs.iter().find(|r| r.status != "built") {
                new_states.insert(t.clone(), new_state(config, t, Some(failed)));
            } else if prints.len() > 1 {
                problem = Some(format!(
                    "{}: the {t} jars for {} no longer compile to the same code, so they cannot keep sharing one release. \
                     Raise the plugin version to publish every Minecraft version again with fresh grouping.",
                    group.info.tag,
                    versions::human_list(&group.info.minecraft_versions)
                ));
                break;
            } else {
                let first = rs
                    .iter()
                    .min_by(|a, b| {
                        let ka = a.minecraft.as_deref().map(versions::key).unwrap_or([0; 3]);
                        let kb = b.minecraft.as_deref().map(versions::key).unwrap_or([0; 3]);
                        ka.cmp(&kb)
                    })
                    .unwrap();
                let mut state = new_state(config, t, Some(first));
                for r in rs {
                    crate::model::add_tested(&mut state.values, &crate::model::tested(&r.values));
                    crate::model::add_adapted(&mut state.values, &crate::model::adapted(&r.values));
                }
                new_states.insert(t.clone(), state);
                if let Some(jar) = &first.jar {
                    fresh.insert(t.clone(), jar.clone());
                }
            }
        }
        if let Some(p) = problem {
            outcome.problems.push(p);
            continue;
        }
        for (t, state) in new_states {
            group.info.targets.insert(t, state);
        }
        for t in fresh.keys() {
            group.repatch.remove(t);
        }
        group.fresh.extend(fresh);
        group.changed = true;
    }

    for mut group in groups.into_iter().filter(|g| g.changed) {
        let label = versions::range_label(&group.info.minecraft_versions);
        let first = group.info.minecraft_versions[0].clone();
        for t in &ids {
            let built = group.info.state(t).status == "built";
            let asset = if built {
                Some(render(
                    &config.asset,
                    &values(&[("name", &config.name), ("version", plugin_version), ("target", t), ("range", &label), ("first", &first)]),
                    "release.asset",
                )?)
            } else {
                None
            };
            let state = group.info.state_mut(t);
            state.asset = asset;
            if built {
                state.loaders = config.target(t).loaders.clone();
            }
        }
        outcome.groups.push(group);
    }
    outcome.groups.sort_by(|a, b| versions::cmp(&a.info.minecraft_versions[0], &b.info.minecraft_versions[0]));
    Ok(outcome)
}
