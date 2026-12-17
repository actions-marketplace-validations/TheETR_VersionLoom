// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! [adapt]: a version that does not build is not simply left out. VersionLoom takes the jar of the
//! nearest version that did build (in the same job, or already released) and checks every call,
//! field, event and mixin in it against the API of the version that failed. The jar is used only
//! if all of it is there; a Fabric mod gets its fabric.mod.json set to the version, and a jar for an
//! older version goes through Labs. Whatever is missing is reported as an API break warning: in the
//! job summary, as a warning on the run, in the result and in `<target>-<version>.adapt.md`.

use std::collections::BTreeSet;
use std::path::Path;

use crate::config::Config;
use crate::group::BuildResult;
use crate::labs::{Outcome, Report};
use crate::plan::{Batch, Fallback, Item};
use crate::{fail, jars, versions, Result};

/// Platforms whose jars VersionLoom can check against another Minecraft version.
pub const PLATFORMS: &[&str] = &["paper", "fabric"];

/// The value a result and a release keep for versions that use another version's jar.
pub const ADAPTED: &str = "adapted";

/// Checking a jar against a version, and fetching a released jar. Real by default, fake in tests.
pub trait Checker {
    /// The jar to use on `minecraft` (rewritten where Labs could fit it) and what was found.
    fn check(&mut self, platform: &str, jar: &[u8], name: &str, minecraft: &str, java: u32, fabric_api: Option<&str>, log: &mut dyn FnMut(&str)) -> Result<(Vec<u8>, Report)>;
    /// A jar of an earlier release of this plugin version.
    fn released(&mut self, fallback: &Fallback) -> Result<Vec<u8>>;
}

/// What would break: calls and fields that are missing, and handlers or mixins that would be off.
pub fn breaks(report: &Report) -> Vec<&crate::labs::Entry> {
    report.entries.iter().filter(|e| matches!(e.outcome, Outcome::Unresolved | Outcome::TurnedOff | Outcome::ByName)).collect()
}

/// The jar works on the version as it is: nothing missing, nothing turned off, no class too new.
pub fn fits(report: &Report) -> bool {
    breaks(report).is_empty() && report.too_new.is_empty()
}

/// The Java a Minecraft version runs, when nothing better is known.
pub fn java_guess(minecraft: &str) -> u32 {
    let k = versions::key(minecraft);
    if k >= versions::key("26.1") {
        25
    } else if k >= versions::key("1.20.5") {
        21
    } else if k >= versions::key("1.18") {
        17
    } else if k >= versions::key("1.17") {
        16
    } else {
        8
    }
}

/// One jar a failed version may take.
enum Source<'a> {
    Built { minecraft: String, file: String },
    Released(&'a Fallback),
}

impl Source<'_> {
    fn minecraft(&self) -> &str {
        match self {
            Source::Built { minecraft, .. } => minecraft,
            Source::Released(f) => &f.minecraft,
        }
    }
}

/// Try to give every failed item of the batch a working jar. Returns the indexes of results it changed.
pub fn adapt_failed(
    config: &Config,
    batch: &Batch,
    out: &Path,
    results: &mut [BuildResult],
    checker: &mut dyn Checker,
    log: &mut dyn FnMut(&str),
    summary: &mut dyn FnMut(&str),
) -> Result<Vec<usize>> {
    let target = config.target(&batch.target);
    if !config.adapt || !PLATFORMS.contains(&target.platform.as_str()) {
        return Ok(Vec::new());
    }
    let mut changed = Vec::new();
    let mut lines = Vec::new();
    for i in 0..results.len() {
        let Some(item) = batch.items.get(i) else { continue };
        let (Some(minecraft), None) = (item.minecraft.clone(), &item.donor) else { continue };
        if results[i].status != "failed" {
            continue;
        }
        let sources = sources_for(batch, results, i, item);
        if sources.is_empty() {
            continue;
        }
        let java = item.java.or_else(|| batch.smoke.iter().find(|s| s.minecraft == minecraft).map(|s| s.java)).unwrap_or_else(|| java_guess(&minecraft));
        let fabric_api = item.values.get("fabric_api").filter(|v| !v.is_empty()).cloned();
        let stem = format!("{}-{minecraft}", target.id);
        let mut page = format!("# {} on Minecraft {minecraft}\n\nThe build for {minecraft} failed: {}\n", target.id, results[i].reason.clone().unwrap_or_default());
        let mut tried = Vec::new();
        let mut taken = None;
        for source in &sources {
            let from = source.minecraft().to_string();
            let data = match source {
                Source::Built { file, .. } => std::fs::read(out.join(file)).map_err(crate::Error::from),
                Source::Released(f) => checker.released(f),
            };
            let checked = data.and_then(|d| {
                let (jar, report) = checker.check(&target.platform, &d, &format!("{}-{from}.jar", target.id), &minecraft, java, fabric_api.as_deref(), log)?;
                Ok((d, jar, report))
            });
            match checked {
                Err(e) => {
                    page.push_str(&format!("\n## The {from} jar\n\nCould not be checked: {e}\n"));
                    tried.push(format!("the {from} jar could not be checked ({e})"));
                }
                Ok((donor, jar, report)) => {
                    let body = report.markdown();
                    let body = body.split_once('\n').map(|(_, rest)| rest).unwrap_or("");
                    page.push_str(&format!("\n## The {from} jar\n{body}"));
                    if fits(&report) {
                        taken = Some((from, donor, jar, report));
                        break;
                    }
                    let missing = breaks(&report);
                    let names: BTreeSet<String> = missing.iter().map(|e| e.what.clone()).collect();
                    let mut shown: Vec<String> = names.iter().take(3).map(|n| format!("`{n}`")).collect();
                    if names.len() > 3 {
                        shown.push(format!("{} more", names.len() - 3));
                    }
                    let what = if missing.is_empty() {
                        format!("its classes need a newer Java than {minecraft} runs")
                    } else {
                        format!("{} {} missing in {minecraft}: {}", missing.len(), if missing.len() == 1 { "thing it uses is" } else { "things it uses are" }, shown.join(", "))
                    };
                    tried.push(format!("the {from} jar does not fit, {what}"));
                }
            }
        }
        std::fs::write(out.join(format!("{stem}.adapt.md")), &page)?;
        let result = &mut results[i];
        match taken {
            Some((from, donor, jar, report)) => {
                // Unchanged classes keep the jar the same as its neighbour's, so they can share a release.
                let untouched = report.entries.iter().all(|e| e.outcome == Outcome::Guarded);
                let data = match (untouched, target.platform.as_str()) {
                    (true, "fabric") => jars::patch_fabric_mod_json(&donor, &[minecraft.clone()])?,
                    (true, _) => donor,
                    (false, _) => jar,
                };
                let name = format!("{stem}.jar");
                std::fs::write(out.join(&name), &data)?;
                result.fingerprint = Some(jars::fingerprint(&data, &target.fingerprint_ignore)?);
                result.jar = Some(name);
                result.status = "built".into();
                let note = if untouched { String::new() } else { format!(" ({})", report.summary()) };
                result.values.insert(ADAPTED.into(), format!("{minecraft} from {from}"));
                let failure = result.reason.take().unwrap_or_default();
                let line = format!("{} {minecraft}: its build failed ({failure}), so it uses the {from} jar; every call it makes exists in {minecraft}{note}", target.id);
                log(&format!("adapt: {line}"));
                for n in &report.notes {
                    log(&format!("adapt: note: {n}"));
                }
                lines.push(format!("- **Adapted:** {line}. See {stem}.adapt.md."));
            }
            None => {
                let reason = format!("{}. Adapting did not help: {}", result.reason.clone().unwrap_or_default(), tried.join("; "));
                log(&format!("::warning title=API changes in Minecraft {minecraft}::{}: {}", target.id, tried.join("; ")));
                lines.push(format!("- **API changes in {minecraft}:** {}: {}. See {stem}.adapt.md.", target.id, tried.join("; ")));
                result.reason = Some(reason);
            }
        }
        std::fs::write(out.join(format!("{stem}.result.json")), serde_json::to_string_pretty(&*result)?)?;
        changed.push(i);
    }
    if !lines.is_empty() {
        summary("");
        for line in lines {
            summary(&line);
        }
    }
    Ok(changed)
}

/// The jars a failed item may take, nearest first: an older version built in this job, a newer one,
/// then the nearest released one. At most two are checked, since each check reads a whole API.
fn sources_for<'a>(batch: &Batch, results: &[BuildResult], i: usize, item: &'a Item) -> Vec<Source<'a>> {
    let minecraft = item.minecraft.as_deref().unwrap_or_default();
    let key = versions::key(minecraft);
    let built: Vec<(String, String)> = results
        .iter()
        .enumerate()
        .filter(|(j, r)| *j != i && r.status == "built" && !r.values.contains_key(ADAPTED) && batch.items.get(*j).is_some_and(|it| it.donor.is_none()))
        .filter_map(|(_, r)| Some((r.minecraft.clone()?, r.jar.clone()?)))
        .collect();
    let older = built.iter().filter(|(v, _)| versions::key(v) < key).max_by(|a, b| versions::cmp(&a.0, &b.0));
    let newer = built.iter().filter(|(v, _)| versions::key(v) > key).min_by(|a, b| versions::cmp(&a.0, &b.0));
    let mut sources: Vec<Source> = older.into_iter().chain(newer).map(|(v, f)| Source::Built { minecraft: v.clone(), file: f.clone() }).collect();
    if let Some(f) = &item.fallback {
        if !sources.iter().any(|s| s.minecraft() == f.minecraft) {
            sources.push(Source::Released(f));
        }
    }
    sources.truncate(2);
    sources
}

/// The real checks: Labs for Paper and for Fabric, and releases fetched from GitHub.
pub struct Live;

impl Checker for Live {
    fn check(&mut self, platform: &str, jar: &[u8], name: &str, minecraft: &str, java: u32, fabric_api: Option<&str>, log: &mut dyn FnMut(&str)) -> Result<(Vec<u8>, Report)> {
        let lines = std::cell::RefCell::new(Vec::new());
        let say = |line: &str| lines.borrow_mut().push(line.to_string());
        let env = |k: &str| std::env::var(k).ok();
        let result = match platform {
            "paper" => {
                let settings = crate::labs::Settings { check: vec![minecraft.into()], api: "paper".into(), shims: None, java, local_api: Vec::new() };
                crate::labs::run(jar, name, &settings, &env, &say)
            }
            "fabric" => {
                let settings = crate::labs_fabric::Settings { minecraft: minecraft.into(), fabric_api: fabric_api.map(String::from), java };
                crate::labs_fabric::run(jar, name, &settings, &env, &say)
            }
            other => Err(fail!("VersionLoom cannot check {other} jars against another Minecraft version yet")),
        };
        for line in lines.into_inner() {
            log(&line.replacen("labs:", "adapt:", 1));
        }
        result
    }

    fn released(&mut self, fallback: &Fallback) -> Result<Vec<u8>> {
        let repository = std::env::var("GITHUB_REPOSITORY").map_err(|_| fail!("GITHUB_REPOSITORY is not set, so the released jar cannot be fetched"))?;
        let token = std::env::var("GH_TOKEN").or_else(|_| std::env::var("GITHUB_TOKEN")).unwrap_or_default();
        let mut gh = crate::github::GitHub::new(&repository, &token);
        let release = gh.call("GET", &format!("releases/tags/{}", crate::github::encode(&fallback.tag)), None)?;
        let asset = crate::github::assets(&release)
            .into_iter()
            .find(|a| crate::github::text(a, "name") == fallback.asset)
            .ok_or_else(|| fail!("release {} has no file {}", fallback.tag, fallback.asset))?;
        use crate::github::Repo;
        gh.download_asset(&asset)
    }
}
