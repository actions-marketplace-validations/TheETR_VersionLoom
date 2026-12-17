// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! Running one build job: every item of a batch, one after another, each recorded on its own.

use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

use crate::config::{render, Config, Values};
use crate::group::BuildResult;
use crate::plan::{Batch, Item};
use crate::{fail, jars, Result};

/// Runs a build command in a folder and returns its exit code.
pub type Runner<'a> = &'a mut dyn FnMut(&str, &Path) -> i32;

pub fn run_shell(command: &str, cwd: &Path) -> i32 {
    Command::new("bash")
        .args(["-eo", "pipefail", "-c", command])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .status()
        .map(|s| s.code().unwrap_or(1))
        .unwrap_or(127)
}

fn build_one(
    config: &Config,
    batch: &Batch,
    item: &Item,
    version: &str,
    out: &Path,
    runner: Runner,
    log: &mut dyn FnMut(&str),
    donors: &mut HashMap<String, Vec<u8>>,
) -> Result<(String, String, Option<String>)> {
    let target = config.target(&batch.target);
    let label = item.minecraft.clone().unwrap_or_else(|| "all".into());
    let name = format!("{}-{label}.jar", target.id);
    let dest = out.join(&name);
    // Fabric Labs: a carried version is built as its donor (labs.from), once per job.
    let source = item.donor.as_deref().unwrap_or(item);
    let reused = match (&item.donor, &source.minecraft) {
        (Some(_), Some(from)) => donors.get(from).cloned(),
        _ => None,
    };
    match reused {
        Some(data) => {
            log(&format!("{} {label}: built from the {} jar made earlier in this job", target.id, source.minecraft.as_deref().unwrap_or("")));
            std::fs::write(&dest, data)?;
        }
        None => {
            let built = compile(config, batch, source, version, runner, log)?;
            std::fs::copy(&built, &dest)?;
            if let (Some(_), Some(from)) = (&item.donor, &source.minecraft) {
                donors.insert(from.clone(), std::fs::read(&dest)?);
            }
        }
    }
    let stem = format!("{}-{label}", target.id);
    let labs = match (&target.labs, &item.donor) {
        (Some(labs), Some(_)) => Some(carry_fabric(labs, item, &dest, out, &stem, log)?),
        (Some(labs), None) if labs.from.is_empty() => Some(apply_labs(config, labs, &dest, out, &stem, log)?),
        _ => None,
    };
    let fingerprint = jars::fingerprint(&std::fs::read(&dest)?, &target.fingerprint_ignore)?;
    Ok((name, fingerprint, labs))
}

/// Run the build command for one item and find the jar it made.
fn compile(config: &Config, batch: &Batch, item: &Item, version: &str, runner: Runner, log: &mut dyn FnMut(&str)) -> Result<std::path::PathBuf> {
    let target = config.target(&batch.target);
    let mut values: Values = Values::new();
    values.insert("name".into(), config.name.clone());
    values.insert("version".into(), version.into());
    values.insert("target".into(), target.id.clone());
    values.insert("jdk".into(), batch.jdk.to_string());
    if let Some(m) = &item.minecraft {
        values.insert("minecraft".into(), m.clone());
    }
    if let Some(j) = item.java {
        values.insert("java".into(), j.to_string());
    }
    values.extend(item.values.clone());
    let command = render(&target.command, &values, &format!("target {} command", target.id))?;
    let pattern = render(&target.artifact, &values, &format!("target {} artifact", target.id))?;
    let label = item.minecraft.clone().unwrap_or_else(|| "all".into());
    log(&format!("::group::{} {label}", target.id));
    // //#if lines apply to this version for the length of the build; the guard puts the sources back.
    let guard = if target.preprocess.is_empty() {
        None
    } else {
        let ctx = crate::preprocess::Context { minecraft: item.minecraft.clone(), java: item.java, platform: target.platform.clone() };
        let guard = crate::preprocess::in_place(&config.root, &target.preprocess, &ctx).inspect_err(|_| log("::endgroup::"))?;
        log(&format!("preprocess: {} file(s) set up for {} {label}", guard.changed(), target.platform));
        Some(guard)
    };
    let code = runner(&command, &config.root);
    drop(guard);
    log("::endgroup::");
    if code != 0 {
        return Err(fail!("the build command exited with code {code}"));
    }
    let full = config.root.join(&pattern);
    let options = glob::MatchOptions { require_literal_leading_dot: true, ..Default::default() };
    let mut found: Vec<std::path::PathBuf> = glob::glob_with(&full.to_string_lossy(), options)
        .map_err(|e| fail!("artifact pattern {pattern}: {e}"))?
        .flatten()
        .filter(|p| p.is_file() && !target.excluded(&p.file_name().unwrap_or_default().to_string_lossy()))
        .collect();
    found.sort();
    match found.len() {
        0 => Err(fail!("the build succeeded but nothing matches {pattern}")),
        1 => Ok(found.remove(0)),
        n => Err(fail!("{n} files match {pattern}; make the artifact pattern or exclude list stricter")),
    }
}

/// Build each item; a failing item does not stop the others. Writes <target>-<mc>.result.json files.
pub fn run_batch(
    config: &Config,
    batch: &Batch,
    version: &str,
    out: &Path,
    runner: Runner,
    log: &mut dyn FnMut(&str),
    summary: &mut dyn FnMut(&str),
) -> Result<Vec<BuildResult>> {
    if !config.has_target(&batch.target) {
        return Err(fail!("the batch is for target {}, which versionloom.toml does not have", batch.target));
    }
    std::fs::create_dir_all(out)?;
    summary(&format!("| {}: Minecraft | Result | Time | Fingerprint or reason |", batch.target));
    summary("|:--|:--|--:|:--|");
    let mut results = Vec::new();
    let mut donors = HashMap::new();
    for item in &batch.items {
        let label = item.minecraft.clone().unwrap_or_else(|| "all".into());
        let mut values = item.values.clone();
        if let Some(j) = item.java {
            values.insert("java".into(), j.to_string());
        }
        let started = Instant::now();
        let mut result = BuildResult {
            target: batch.target.clone(),
            minecraft: item.minecraft.clone(),
            status: "failed".into(),
            fingerprint: None,
            jar: None,
            values,
            reason: None,
            seconds: 0,
        };
        // A bad template or a broken jar is this item's failure, not the job's.
        match build_one(config, batch, item, version, out, &mut *runner, &mut *log, &mut donors) {
            Ok((jar, fingerprint, labs)) => {
                result.status = "built".into();
                result.jar = Some(jar);
                result.fingerprint = Some(fingerprint);
                if let Some(line) = labs {
                    result.values.insert("labs".into(), line);
                }
            }
            Err(e) => result.reason = Some(e.to_string()),
        }
        result.seconds = started.elapsed().as_secs_f64().round() as u64;
        std::fs::write(out.join(format!("{}-{label}.result.json", batch.target)), serde_json::to_string_pretty(&result)?)?;
        let detail = match (&result.fingerprint, &result.reason) {
            (Some(f), _) => match result.values.get("labs") {
                Some(labs) => format!("`{}` (Labs: {labs})", &f[..12.min(f.len())]),
                None => format!("`{}`", &f[..12.min(f.len())]),
            },
            (None, Some(r)) => r.clone(),
            _ => String::new(),
        };
        summary(&format!("| {label} | {} | {} s | {detail} |", result.status, result.seconds));
        results.push(result);
    }
    if config.adapt {
        crate::adapt::adapt_failed(config, batch, out, &mut results, &mut crate::adapt::Live, &mut *log, &mut *summary)?;
    }
    Ok(results)
}

/// Carry a built jar back to older versions in place, and write its report next to it.
fn apply_labs(config: &Config, labs: &crate::config::Labs, jar: &Path, out: &Path, stem: &str, log: &mut dyn FnMut(&str)) -> Result<String> {
    let settings = crate::labs::Settings {
        check: labs.check.clone(),
        api: labs.api.clone(),
        shims: (!labs.shims.is_empty()).then(|| config.root.join(&labs.shims)),
        java: labs.java,
        local_api: Vec::new(),
    };
    let data = std::fs::read(jar)?;
    let name = jar.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let lines = std::cell::RefCell::new(Vec::new());
    let result = crate::labs::run(&data, &name, &settings, &|k| std::env::var(k).ok(), &|line| lines.borrow_mut().push(line.to_string()));
    for line in lines.into_inner() {
        log(&line);
    }
    let (rewritten, report) = result?;
    std::fs::write(jar, rewritten)?;
    std::fs::write(out.join(format!("{stem}.labs.md")), report.markdown())?;
    log(&format!("labs: {}", report.summary()));
    if labs.strict && !report.clean() {
        return Err(fail!("Labs: {} (strict = true; see {stem}.labs.md)", report.summary()));
    }
    Ok(report.summary())
}

/// Fabric Labs: carry a jar built for labs.from back to this item's version, in place.
fn carry_fabric(labs: &crate::config::Labs, item: &Item, jar: &Path, out: &Path, stem: &str, log: &mut dyn FnMut(&str)) -> Result<String> {
    let minecraft = item.minecraft.clone().ok_or_else(|| fail!("Fabric Labs needs a Minecraft version"))?;
    let java = item.java.ok_or_else(|| fail!("Fabric Labs needs the Java that Minecraft {minecraft} runs"))?;
    let settings = crate::labs_fabric::Settings {
        minecraft,
        fabric_api: item.values.get("fabric_api").filter(|v| !v.is_empty()).cloned(),
        java,
    };
    let data = std::fs::read(jar)?;
    let name = jar.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let lines = std::cell::RefCell::new(Vec::new());
    let result = crate::labs_fabric::run(&data, &name, &settings, &|k| std::env::var(k).ok(), &|line| lines.borrow_mut().push(line.to_string()));
    for line in lines.into_inner() {
        log(&line);
    }
    let (rewritten, report) = result?;
    std::fs::write(jar, rewritten)?;
    std::fs::write(out.join(format!("{stem}.labs.md")), report.markdown())?;
    let from = item.donor.as_ref().and_then(|d| d.minecraft.clone()).unwrap_or_default();
    log(&format!("labs: carried from {from}: {}", report.summary()));
    if labs.strict && !report.clean() {
        return Err(fail!("Labs: {} (strict = true; see {stem}.labs.md)", report.summary()));
    }
    Ok(format!("from {from}, {}", report.summary()))
}
