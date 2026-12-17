// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! VersionLoom command line.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{json, Value};

use crate::build::{run_batch, run_shell};
use crate::config::{load, render, values, Config, DEFAULT_FILE};
use crate::github::{text, GitHub, Repo};
use crate::model::{extract, same_text, ReleaseInfo};
use crate::plan::{batches, expand_rebuild, plan_work, Batch, Candidate};
use crate::platforms::availability;
use crate::publish::{Plan, Publisher};
use crate::sources::LiveCatalog;
use crate::{fail, notes, time, versions, Error, Result, VERSION};

const HELP: &str = "VersionLoom by TheETR: one GitHub release per group of Minecraft versions that share the same build.

Usage: versionloom <command> [options]

  init       look at this project and write versionloom.toml and the GitHub Actions workflow
  check      ask Mojang, the loaders and the repository's releases what is missing; write the plan
             (cheap: no Java, no Gradle; this is the whole daily run when nothing is new)
  build      build one batch of the plan (one Actions job)
  publish    create and update releases from the build results
  upload     send new jars on to Modrinth, CurseForge and Hangar ([upload] in versionloom.toml)
  table      update the compatibility table in the README ([table] in versionloom.toml)
  legacy     mark releases made before VersionLoom with \"[Legacy]\" (dry run unless --apply)
  stores     check the Modrinth, CurseForge and Hangar tokens (reads only, sends nothing)
  labs       carry a Paper plugin or Fabric mod jar back to older Minecraft versions (Labs)
  breaks     API break warnings: what in a Paper plugin or Fabric mod jar is missing on another
             Minecraft version (exit 1 when something is)
  preprocess apply //#if MC >= 1.20.5 lines for one Minecraft version (checks them, or writes copies)
  modrinth   print what each current release would send to Modrinth
  validate   read versionloom.toml and report problems
  workflow   write the full GitHub Actions workflow, every step spelled out (init writes a short one)
  version    print the version

Options (where they apply):
  init:     --print (show the files, write nothing)   --force (replace existing files)
            --uses OWNER/REPO/.github/workflows/versionloom.yml@REF   --full (the long workflow)
  --config FILE          project config (default versionloom.toml)
  --repository OWNER/NAME   default: GITHUB_REPOSITORY
  --plugin-version V     use this instead of reading it from the project
  check:    --rebuild LIST|all   --out FILE (default versionloom-plan.json)   --dry-run
            --ci   plan a check build of the versions in [ci] instead, whatever is released
  build:    --batch JSON | --batch-id ID [--plan FILE] | --all [--plan FILE]
            --out DIR (default versionloom-out)   --strict (exit 1 if a version failed)
            --no-smoke   skip the server tests that [smoke] in versionloom.toml asks for
  publish:  --plan FILE   --results DIR   --dry-run   --strict
  upload:   --dry-run [--out FILE]   --all (every plugin version, not only the current one)   --strict
            tokens come from MODRINTH_TOKEN, CURSEFORGE_TOKEN and HANGAR_TOKEN
  table:    --dry-run
  legacy:   --apply   --before DATE
  modrinth: --all
  stores:   --strict (exit 1 when a store is not ready)
  labs:     --jar FILE   --check 1.8.8,1.12.2 (the APIs to check against)   --api paper|spigot
            --shims DIR (your own shims, Java sources)   --java 8   --out FILE (default: FILE-labs.jar)
            --report FILE (default: the out file with .md)   --strict (exit 1 when something is not resolved)
            --api-jars LABEL=JAR:JAR;LABEL=JAR (use these jars instead of downloading the APIs)
            --platform fabric --minecraft 1.20.1 (carry a Fabric mod to that version)   --fabric-api VERSION
            --java 17 (default: the Java that version runs)   --out FILE (default: FILE-1.20.1.jar)
  breaks:   --jar FILE   --minecraft 1.21.5   --platform paper|fabric (default paper)
            --java 21 (default: the Java that version runs)   --fabric-api VERSION   --report FILE
  preprocess: --minecraft 1.20.4   --target ID (default: the one target with preprocess) | --paths A,B
            --platform fabric   --java 21   --out DIR (write processed copies; without it, only check)
  workflow: --uses OWNER/REPO@REF   --out FILE|-

Documentation: https://theetr.github.io/VersionLoom/
";

const TEMPLATE: &str = include_str!("workflow.yml");

struct Args {
    command: String,
    values: HashMap<String, String>,
    flags: BTreeSet<String>,
}

impl Args {
    fn parse(argv: &[String]) -> Result<Args> {
        const VALUE: [&str; 22] = [
            "config", "repository", "plugin-version", "rebuild", "out", "plan", "batch", "batch-id", "results", "before", "uses", "jar", "check",
            "api", "shims", "java", "api-jars", "report", "minecraft", "platform", "paths", "target",
        ];
        const FLAG: [&str; 10] = ["dry-run", "strict", "apply", "all", "ci", "help", "no-smoke", "print", "force", "full"];
        let mut it = argv.iter();
        let command = it.next().cloned().unwrap_or_else(|| "help".into());
        let mut args = Args { command, values: HashMap::new(), flags: BTreeSet::new() };
        while let Some(raw) = it.next() {
            let Some(name) = raw.strip_prefix("--") else { return Err(fail!("unexpected argument {raw}")) };
            let (name, inline) = match name.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (name, None),
            };
            if FLAG.contains(&name) {
                args.flags.insert(name.into());
            } else if VALUE.contains(&name) {
                let value = match inline {
                    Some(v) => v,
                    None => it.next().cloned().ok_or_else(|| fail!("--{name} needs a value"))?,
                };
                args.values.insert(name.into(), value);
            } else {
                return Err(fail!("unknown option --{name}"));
            }
        }
        Ok(args)
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(|s| s.as_str()).filter(|s| !s.is_empty())
    }

    fn or(&self, name: &str, default: &str) -> String {
        self.get(name).unwrap_or(default).to_string()
    }

    fn flag(&self, name: &str) -> bool {
        self.flags.contains(name)
    }

    fn config(&self) -> Result<Config> {
        load(Path::new(&self.or("config", DEFAULT_FILE)))
    }

    fn plugin_version(&self, config: &Config) -> Result<String> {
        match self.get("plugin-version") {
            Some(v) => Ok(v.into()),
            None => config.plugin_version(),
        }
    }

    fn github(&self) -> Result<GitHub> {
        let repository = self
            .get("repository")
            .map(String::from)
            .or_else(|| std::env::var("GITHUB_REPOSITORY").ok().filter(|s| !s.is_empty()))
            .ok_or_else(|| fail!("Set --repository owner/name or GITHUB_REPOSITORY"))?;
        let token = std::env::var("GH_TOKEN").ok().filter(|s| !s.is_empty()).or_else(|| std::env::var("GITHUB_TOKEN").ok()).unwrap_or_default();
        Ok(GitHub::new(&repository, &token))
    }
}

fn append(var: &str, line: &str) {
    if let Ok(path) = std::env::var(var) {
        if !path.is_empty() {
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                let _ = writeln!(f, "{line}");
            }
        }
    }
}

fn set_output(name: &str, value: &str) {
    if std::env::var("GITHUB_OUTPUT").is_ok_and(|p| !p.is_empty()) {
        append("GITHUB_OUTPUT", &format!("{name}={value}"));
    } else {
        println!("{name}={value}");
    }
}

fn summary(line: &str) {
    append("GITHUB_STEP_SUMMARY", line);
    println!("{line}");
}

fn log(line: &str) {
    println!("{line}");
}

fn infos(raw: &[Value]) -> Vec<ReleaseInfo> {
    raw.iter().filter_map(|r| extract(r["body"].as_str())).collect()
}

// ----------------------------------------------------------------------------- check

fn check(args: &Args) -> Result<i32> {
    let started = Instant::now();
    let config = args.config()?;
    let version = args.plugin_version(&config)?;
    if args.flag("ci") {
        return check_ci(args, &config, &version, started);
    }
    let mut gh = args.github()?;
    let raw = gh.releases(false)?;
    let current: Vec<ReleaseInfo> = infos(&raw).into_iter().filter(|i| i.plugin_version == version).collect();
    let covered: BTreeSet<String> = current.iter().flat_map(|r| r.minecraft_versions.iter().cloned()).collect();

    let mut catalog = LiveCatalog::new();
    let minecraft = catalog.minecraft()?;
    let order: Vec<String> = minecraft.iter().map(|r| r.version.clone()).collect();
    let url_of: HashMap<String, String> = minecraft.iter().map(|r| (r.version.clone(), r.details_url.clone())).collect();
    let candidates = candidates_of(&config, &minecraft);

    // Releases another tool made under the tags this plugin version would get. Publishing would
    // collide with them, so building for them every day would only waste minutes.
    let foreign: Vec<String> = raw
        .iter()
        .filter(|r| extract(r["body"].as_str()).is_none())
        .map(|r| text(r, "tag_name").to_string())
        .filter(|tag| {
            candidates.iter().any(|c| {
                let v = values(&[("name", &config.name), ("version", &version), ("first", &c.minecraft)]);
                render(&config.tag, &v, "release.tag").ok().as_deref() == Some(tag.as_str())
            })
        })
        .collect();
    if !foreign.is_empty() {
        summary(&format!("### {} v{version}: release check", config.name));
        summary(&format!(
            "- {} release(s) not made by VersionLoom already use the tags v{version} needs: {}",
            foreign.len(),
            foreign.join(", ")
        ));
        summary("- Remove them, or raise the plugin version, then run again. Nothing is built until then.");
        if !args.flag("dry-run") {
            set_output("has_work", "false");
            set_output("build_count", "0");
            set_output("matrix", "{\"include\":[]}");
            return Err(fail!("releases not made by VersionLoom use the tags v{version} needs: {}", foreign.join(", ")));
        }
        summary("- Dry run: planning anyway; publishing would leave those tags alone.");
    }

    let wanted_rebuild = args.or("rebuild", "");
    let mut rebuild: BTreeSet<String> = if wanted_rebuild.trim() == "all" {
        covered.clone()
    } else {
        wanted_rebuild.split(',').map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).collect()
    };
    let unknown: Vec<String> = versions::sort(rebuild.difference(&covered));
    if !unknown.is_empty() {
        summary(&format!("- Not rebuilt because v{version} has no release for them: {}", unknown.join(", ")));
        rebuild.retain(|v| covered.contains(v));
    }

    let work = {
        let config = &config;
        let catalog = &mut catalog;
        plan_work(config, &candidates, &current, &rebuild, &mut |t, c| availability(config.target(t), &c.minecraft, c.days, catalog))?
    };
    let jobs = batches(&config, &work, &mut |v| match url_of.get(v) {
        Some(url) if !url.is_empty() => catalog.java(url).map(Some),
        _ => Ok(None),
    })?;

    // Releases whose title or notes no longer match (for example after a plugin version bump, only the
    // current version says "latest"), and GitHub's Latest mark.
    let mut refresh = Vec::new();
    for release in &raw {
        let Some(info) = extract(release["body"].as_str()) else { continue };
        if notes::title(&config, &info, &version)? != text(release, "name")
            || !same_text(Some(&notes::body(&config, &info, &gh.repository, &version)?), release["body"].as_str())
        {
            refresh.push(text(release, "tag_name").to_string());
        }
    }
    let top = notes::newest(&current, &version).cloned();
    let latest_off = match &top {
        Some(t) => gh.latest_tag()?.as_deref() != Some(t.tag.as_str()),
        None => false,
    };

    let availability: BTreeMap<_, _> = work.availability.iter().filter(|(v, _)| work.wants.contains_key(*v)).map(|(k, v)| (k.clone(), v.clone())).collect();
    let plan = Plan {
        versionloom: VERSION.into(),
        plugin_version: version.clone(),
        repository: gh.repository.clone(),
        order,
        releases: current.iter().map(|r| r.to_json()).collect(),
        rebuild: versions::sort(expand_rebuild(&current, &rebuild)),
        wants: work.wants.clone(),
        deferred: work.deferred.clone(),
        held: work.held.clone(),
        availability,
        batches: jobs.clone(),
    };
    std::fs::write(args.or("out", "versionloom-plan.json"), serde_json::to_string_pretty(&plan)?)?;

    // Jars that a store with a token set is still waiting for, and a README table that is behind.
    let mut waiting_uploads = 0;
    if !config.upload.is_empty() {
        match crate::upload::plan(&config, &raw, &version, false) {
            Ok(units) => waiting_uploads = units.iter().filter(|u| u.pending() && crate::upload::token(&u.store.platform).is_some()).count(),
            Err(e) => summary(&format!("- Uploads could not be checked: {e}")),
        }
    }
    let table_behind = match table_change(&config, &mut gh, &raw, &version) {
        Ok(files) => files.iter().any(|f| f.old != f.new),
        Err(e) => {
            summary(&format!("- Compatibility table: {e}"));
            false
        }
    };

    let has_work = !work.wants.is_empty() || !refresh.is_empty() || latest_off || waiting_uploads > 0 || table_behind;
    set_output("has_work", if has_work { "true" } else { "false" });
    set_output("build_count", &jobs.len().to_string());
    set_output("matrix", &serde_json::to_string(&json!({"include": jobs}))?);

    let supported: Vec<&String> = candidates.iter().map(|c| &c.minecraft).collect();
    summary(&format!("### {} v{version}: release check", config.name));
    match (supported.first(), supported.last()) {
        (Some(a), Some(b)) => summary(&format!("- Minecraft versions in range: {} ({a} to {b})", supported.len())),
        _ => summary("- No Minecraft version is in range"),
    }
    summary(&format!("- Already published for v{version}: {} Minecraft versions in {} releases", covered.len(), current.len()));
    if !work.wants.is_empty() {
        summary(&format!("- To publish or update now: {}", work.touched().join(", ")));
        for job in &jobs {
            let jdks: Vec<&str> = job.java_versions.lines().collect();
            summary(&format!("  - build job **{}** (JDK {}, {} item(s))", job.name, jdks.join(" + "), job.items.len()));
        }
    }
    if !work.deferred.is_empty() {
        summary(&format!("- Waiting a few days for a missing piece before publishing: {}", work.deferred.join(", ")));
    }
    if !work.held.is_empty() {
        summary(&format!("- Left for the next run (release.max_builds_per_run): {}", work.held.join(", ")));
    }
    if !refresh.is_empty() {
        summary(&format!("- Titles or notes to refresh: {}", refresh.join(", ")));
    }
    if let (true, Some(t)) = (latest_off, &top) {
        summary(&format!("- GitHub's Latest mark moves to `{}`", t.tag));
    }
    if waiting_uploads > 0 {
        summary(&format!("- Files still to send to Modrinth, CurseForge or Hangar: {waiting_uploads}"));
    }
    if table_behind {
        summary("- The compatibility table is behind the releases");
    }
    if !has_work {
        summary("- Nothing to do. No build job starts.");
    }
    summary(&format!(
        "- Check took {:.1} s ({} requests to Mojang, Paper and Fabric, {} to GitHub)",
        started.elapsed().as_secs_f64(),
        catalog.requests,
        gh.calls
    ));
    Ok(0)
}

fn candidates_of(config: &Config, minecraft: &[crate::platforms::Release]) -> Vec<Candidate> {
    minecraft
        .iter()
        .filter(|r| config.minecraft_wanted(&r.version) && config.targets.iter().any(|t| t.supports(&r.version)))
        .map(|r| Candidate { minecraft: r.version.clone(), days: Some(r.days), details_url: r.details_url.clone() })
        .collect()
}

/// `check --ci`: a plan for a pull request check. It builds the versions in [ci] (and the newest one
/// every target can build) from scratch, whatever is released, and never publishes.
fn check_ci(args: &Args, config: &Config, version: &str, started: Instant) -> Result<i32> {
    let mut catalog = LiveCatalog::new();
    let minecraft = catalog.minecraft()?;
    let order: Vec<String> = minecraft.iter().map(|r| r.version.clone()).collect();
    let url_of: HashMap<String, String> = minecraft.iter().map(|r| (r.version.clone(), r.details_url.clone())).collect();
    let all = candidates_of(config, &minecraft);
    let unknown: Vec<&String> = config.ci_versions.iter().filter(|v| !all.iter().any(|c| &c.minecraft == *v)).collect();
    if !unknown.is_empty() {
        return Err(fail!("ci.versions names versions that are not released Minecraft versions in range: {}", unknown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
    }
    let mut chosen: Vec<Candidate> = all.iter().filter(|c| config.ci_versions.contains(&c.minecraft)).cloned().collect();
    let mut newest = None;
    if config.ci_newest {
        let mut sorted = all.clone();
        sorted.sort_by(|a, b| versions::cmp(&b.minecraft, &a.minecraft));
        'find: for c in sorted {
            for t in &config.targets {
                if t.supports(&c.minecraft) && availability(t, &c.minecraft, None, &mut catalog)?.status != "available" {
                    continue 'find;
                }
            }
            newest = Some(c.minecraft.clone());
            if !chosen.iter().any(|x| x.minecraft == c.minecraft) {
                chosen.push(c);
            }
            break;
        }
    }
    // Days unknown: nothing waits for a missing piece, it is simply not built.
    for c in chosen.iter_mut() {
        c.days = None;
    }
    let work = {
        let catalog = &mut catalog;
        plan_work(config, &chosen, &[], &BTreeSet::new(), &mut |t, c| availability(config.target(t), &c.minecraft, c.days, catalog))?
    };
    let jobs = batches(config, &work, &mut |v| match url_of.get(v) {
        Some(url) if !url.is_empty() => catalog.java(url).map(Some),
        _ => Ok(None),
    })?;
    let plan = Plan {
        versionloom: VERSION.into(),
        plugin_version: version.to_string(),
        repository: String::new(),
        order,
        releases: vec![],
        rebuild: vec![],
        wants: work.wants.clone(),
        deferred: vec![],
        held: vec![],
        availability: work.availability.iter().filter(|(v, _)| work.wants.contains_key(*v)).map(|(k, v)| (k.clone(), v.clone())).collect(),
        batches: jobs.clone(),
    };
    std::fs::write(args.or("out", "versionloom-plan.json"), serde_json::to_string_pretty(&plan)?)?;
    set_output("has_work", if work.wants.is_empty() { "false" } else { "true" });
    set_output("build_count", &jobs.len().to_string());
    set_output("matrix", &serde_json::to_string(&json!({"include": jobs}))?);
    summary(&format!("### {} v{version}: check build", config.name));
    summary(&format!("- Minecraft versions: {}", work.touched().join(", ")));
    if let Some(n) = newest {
        summary(&format!("- Newest version every target can build: {n}"));
    }
    let missing: Vec<String> = chosen.iter().filter(|c| !work.wants.contains_key(&c.minecraft)).map(|c| c.minecraft.clone()).collect();
    if !missing.is_empty() {
        summary(&format!("- Not buildable now: {}", missing.join(", ")));
    }
    for job in &jobs {
        let jdks: Vec<&str> = job.java_versions.lines().collect();
        summary(&format!("  - build job **{}** (JDK {}, {} item(s))", job.name, jdks.join(" + "), job.items.len()));
    }
    summary(&format!("- Check took {:.1} s ({} requests to Mojang, Paper and Fabric)", started.elapsed().as_secs_f64(), catalog.requests));
    Ok(0)
}

// ----------------------------------------------------------------------------- build

fn build(args: &Args) -> Result<i32> {
    let config = args.config()?;
    if args.flag("all") {
        let plan: Plan = serde_json::from_slice(&std::fs::read(args.or("plan", "versionloom-plan.json"))?)?;
        let version = args.get("plugin-version").map(String::from).unwrap_or(plan.plugin_version.clone());
        let out = PathBuf::from(args.or("out", "versionloom-out"));
        let started = Instant::now();
        let (mut built, mut total) = (0, 0);
        for batch in &plan.batches {
            let mut results = run_batch(&config, batch, &version, &out, &mut run_shell, &mut log, &mut summary)?;
            if !args.flag("no-smoke") {
                crate::smoke::after_build(&config, batch, &mut results, &out, &log, &mut summary)?;
            }
            built += results.iter().filter(|r| r.status == "built").count();
            total += results.len();
            summary("");
        }
        summary(&format!("{built} of {total} built in {:.0} s", started.elapsed().as_secs_f64()));
        return Ok(if built < total && args.flag("strict") { 1 } else { 0 });
    }
    let (batch, version): (Batch, String) = if let Some(raw) = args.get("batch") {
        (serde_json::from_str(raw)?, args.plugin_version(&config)?)
    } else if let Some(id) = args.get("batch-id") {
        let plan: Plan = serde_json::from_slice(&std::fs::read(args.or("plan", "versionloom-plan.json"))?)?;
        let batch = plan.batches.iter().find(|b| b.id == id).cloned().ok_or_else(|| fail!("No batch {id} in the plan"))?;
        let version = args.get("plugin-version").map(String::from).unwrap_or(plan.plugin_version.clone());
        (batch, version)
    } else {
        return Err(fail!("build needs --batch or --batch-id"));
    };
    let started = Instant::now();
    let out = PathBuf::from(args.or("out", "versionloom-out"));
    let mut results = run_batch(&config, &batch, &version, &out, &mut run_shell, &mut log, &mut summary)?;
    if !args.flag("no-smoke") {
        crate::smoke::after_build(&config, &batch, &mut results, &out, &log, &mut summary)?;
    }
    let built = results.iter().filter(|r| r.status == "built").count();
    summary(&format!("\n{built} of {} built in {:.0} s", results.len(), started.elapsed().as_secs_f64()));
    Ok(if built < results.len() && args.flag("strict") { 1 } else { 0 })
}

// ----------------------------------------------------------------------------- publish

fn publish(args: &Args) -> Result<i32> {
    let config = args.config()?;
    let plan: Plan = serde_json::from_slice(&std::fs::read(args.or("plan", "versionloom-plan.json"))?)?;
    let mut gh = args.github()?;
    if gh.repository != plan.repository {
        return Err(fail!("The plan is for {}, not {}", plan.repository, gh.repository));
    }
    let results = args.get("results").map(PathBuf::from);
    let mut say = summary;
    let outcome = Publisher::new(&config, &mut gh, args.flag("dry-run"), &mut say).run(&plan, results.as_deref())?;
    if let Some(discord) = &config.discord {
        announce(discord, &config.name, &plan.plugin_version, &plan.repository, &outcome.created, args.flag("dry-run"));
    }
    Ok(if !outcome.problems.is_empty() && args.flag("strict") { 1 } else { 0 })
}


/// Post one Discord message about the releases this run created. A failure is reported, not fatal:
/// the releases are out either way.
fn announce(discord: &crate::config::Discord, name: &str, version: &str, repository: &str, created: &[(String, String)], dry: bool) {
    let payload = match crate::announce::message(discord, name, version, repository, created) {
        Ok(Some(p)) => p,
        Ok(None) => return,
        Err(e) => return summary(&format!("- ⚠️ Discord: {e}")),
    };
    let url = std::env::var("DISCORD_WEBHOOK_URL").unwrap_or_default();
    if dry {
        summary(&format!("- Discord (dry run, not sent): {}", payload["content"].as_str().unwrap_or_default().lines().next().unwrap_or_default()));
    } else if url.trim().is_empty() {
        summary("- Discord: the DISCORD_WEBHOOK_URL secret is not set, so nothing was posted");
    } else {
        match crate::announce::send(url.trim(), &payload) {
            Ok(()) => summary(&format!("- Discord: announced {} new release(s)", created.len())),
            Err(e) => summary(&format!("- ⚠️ Discord: {e}")),
        }
    }
}
// ----------------------------------------------------------------------------- legacy

fn legacy(args: &Args) -> Result<i32> {
    let config = args.config()?;
    let version = args.plugin_version(&config)?;
    let mut gh = args.github()?;
    let raw = gh.releases(false)?;
    let all = infos(&raw);
    let before = match args.get("before").map(String::from).or_else(|| Some(config.legacy_before.clone()).filter(|s| !s.is_empty())) {
        Some(b) => b,
        None => raw
            .iter()
            .filter(|r| extract(r["body"].as_str()).is_some())
            .map(|r| text(r, "created_at").to_string())
            .min()
            .ok_or_else(|| {
                fail!("There is no VersionLoom release yet, so old releases have nothing to point to. Run the first release first, or set legacy.before / --before.")
            })?,
    };
    let cutoff = time::parse(&before).ok_or_else(|| fail!("cannot read the date {before}"))?;
    let known: Vec<String> = LiveCatalog::new().minecraft()?.into_iter().map(|r| r.version).collect();

    let apply = args.flag("apply");
    summary(&format!("### {}: legacy label ({})", config.name, if apply { "applying" } else { "dry run, nothing is changed" }));
    let mut changed = 0;
    for release in &raw {
        if extract(release["body"].as_str()).is_some() {
            continue;
        }
        let tag = text(release, "tag_name");
        let created = time::parse(text(release, "created_at")).unwrap_or(i64::MAX);
        if created >= cutoff {
            summary(&format!("- `{tag}` is newer than {before}; left alone"));
            continue;
        }
        let mut words = vec![text(release, "name").to_string(), text(release, "body").to_string()];
        words.extend(crate::github::assets(release).iter().map(|a| text(a, "name").to_string()));
        let mentioned = versions::mentioned(&words.join(" "), &known);
        let name = if text(release, "name").is_empty() { tag } else { text(release, "name") };
        let (title, body) = notes::legacy(&config, name, release["body"].as_str(), &mentioned, &all, &gh.repository, &version)?;
        if title == text(release, "name") && same_text(Some(&body), release["body"].as_str()) {
            summary(&format!("- `{tag}` is already labelled"));
            continue;
        }
        changed += 1;
        let points = if mentioned.is_empty() { String::new() } else { format!(" (points to Minecraft {})", versions::human_list(&mentioned)) };
        summary(&format!("- `{tag}`: \"{}\" → \"{title}\"{points}", text(release, "name")));
        if apply {
            gh.edit_release(crate::github::id(release), json!({"name": title, "body": body}))?;
        }
    }
    if changed == 0 {
        summary("- Nothing to change.");
    }
    summary("Tags and files are never touched.");
    Ok(0)
}

// ----------------------------------------------------------------------------- upload / table

fn upload(args: &Args) -> Result<i32> {
    let config = args.config()?;
    let version = args.plugin_version(&config)?;
    if config.upload.is_empty() {
        summary("No [upload] in versionloom.toml, so nothing is sent anywhere.");
        return Ok(0);
    }
    let mut gh = args.github()?;
    let raw = gh.releases(false)?;
    let units = crate::upload::plan(&config, &raw, &version, args.flag("all"))?;
    let dry = args.flag("dry-run");
    summary(&format!("### {} v{version}: uploads{}", config.name, if dry { " (dry run, nothing is sent)" } else { "" }));
    if dry {
        let list: Vec<Value> = units.iter().map(crate::upload::describe).collect();
        for (u, d) in units.iter().zip(&list) {
            let what = match &u.action {
                crate::upload::Action::Upload => "would send".to_string(),
                crate::upload::Action::Relist => "would list for more versions".to_string(),
                crate::upload::Action::Done => "already there".to_string(),
                crate::upload::Action::Skip(r) => format!("not sent: {r}"),
            };
            let token = if crate::upload::token(&u.store.platform).is_some() { "" } else { " (no token set)" };
            summary(&format!(
                "- {}{token}: {} as \"{}\" {}, Minecraft {}, loaders {}: {what}",
                u.store.platform,
                u.file,
                d["name"].as_str().unwrap_or(""),
                u.version_number,
                versions::human_list(&u.game_versions),
                u.loaders.join(", ")
            ));
        }
        if let Some(out) = args.get("out") {
            std::fs::write(out, serde_json::to_string_pretty(&list)?)?;
        }
        return Ok(0);
    }
    let mut http = crate::upload::LiveHttp;
    let mut say = summary;
    let outcome = crate::upload::run(&units, &mut gh, &raw, &|p| crate::upload::token(p), &mut http, &mut say)?;
    summary(&format!("{} file(s) sent", outcome.sent));
    Ok(if !outcome.problems.is_empty() && args.flag("strict") { 1 } else { 0 })
}

/// The README table as it should be now, and the file around it: (path, sha, old text, new text).
/// One file the [table] keeps: its path, the sha GitHub has (empty when it is new), and the old and
/// new content.
struct TableFile {
    path: String,
    sha: String,
    old: Vec<u8>,
    new: Vec<u8>,
}

/// The README with its table, and the loom card and badge when [table] asks for them.
fn table_change(config: &Config, gh: &mut dyn Repo, raw: &[Value], version: &str) -> Result<Vec<TableFile>> {
    let Some(setting) = &config.table else { return Ok(vec![]) };
    let infos = infos(raw);
    let table = crate::table::render(config, &infos, gh.repository(), version, setting.credit);
    let (sha, content) = gh.file(&setting.file)?.ok_or_else(|| fail!("{} is not in the repository", setting.file))?;
    let old = String::from_utf8(content).map_err(|_| fail!("{} is not UTF-8 text", setting.file))?;
    let new = crate::table::replace(&old, &table).ok_or_else(|| {
        fail!(
            "{} has no place for the table yet. Put these two lines where it should go:\n{}\n{}",
            setting.file,
            crate::table::START,
            crate::table::END
        )
    })?;
    let mut files = vec![TableFile { path: setting.file.clone(), sha, old: old.into_bytes(), new: new.into_bytes() }];
    let matrix = crate::compat::Matrix::new(config, &infos, version);
    for (path, svg) in [(&setting.card, crate::compat::card(&matrix)), (&setting.badge, crate::compat::badge(&matrix))] {
        if path.is_empty() {
            continue;
        }
        let (sha, old) = gh.file(path)?.unwrap_or_default();
        files.push(TableFile { path: path.clone(), sha, old, new: svg.into_bytes() });
    }
    Ok(files)
}

fn table(args: &Args) -> Result<i32> {
    let config = args.config()?;
    let version = args.plugin_version(&config)?;
    if config.table.is_none() {
        summary("No [table] in versionloom.toml, so no table is kept.");
        return Ok(0);
    }
    let mut gh = args.github()?;
    let raw = gh.releases(false)?;
    let files = table_change(&config, &mut gh, &raw, &version)?;
    if args.flag("dry-run") {
        let infos = infos(&raw);
        println!("{}", crate::table::render(&config, &infos, &gh.repository, &version, config.table.as_ref().is_some_and(|t| t.credit)));
        for f in &files {
            summary(&format!("{}: {}", f.path, if f.old == f.new { "already up to date" } else { "would be updated (dry run)" }));
        }
        return Ok(0);
    }
    for f in files {
        if f.old == f.new {
            summary(&format!("{}: already up to date", f.path));
            continue;
        }
        let what = if f.path.ends_with(".svg") { "Update the Minecraft compatibility card" } else { "Update the Minecraft compatibility table" };
        gh.put_file(&f.path, &f.new, &f.sha, what)?;
        summary(&format!("{}: updated", f.path));
    }
    Ok(0)
}

// ----------------------------------------------------------------------------- modrinth / validate / workflow

fn modrinth(args: &Args) -> Result<i32> {
    let config = args.config()?;
    let version = args.plugin_version(&config)?;
    let mut gh = args.github()?;
    let mut out: Vec<(crate::versions::Key, Value)> = Vec::new();
    for release in gh.releases(false)? {
        let Some(info) = extract(release["body"].as_str()) else { continue };
        if info.plugin_version != version && !args.flag("all") {
            continue;
        }
        let urls: HashMap<String, String> = crate::github::assets(&release)
            .iter()
            .map(|a| (text(a, "name").to_string(), text(a, "browser_download_url").to_string()))
            .collect();
        let files: Vec<Value> = info
            .files()
            .into_iter()
            .map(|f| json!({"name": f.name, "target": f.target, "loaders": f.loaders, "url": urls.get(&f.name)}))
            .collect();
        let first = info.minecraft_versions.first().map(|v| versions::key(v)).unwrap_or([0; 3]);
        out.push((
            first,
            json!({
                "name": notes::title(&config, &info, &version)?,
                "version_number": info.version_number,
                "game_versions": info.minecraft_versions,
                "loaders": info.loaders(),
                "version_type": "release",
                "files": files,
                "github_release": text(&release, "html_url"),
            }),
        ));
    }
    out.sort_by_key(|a| a.0);
    let list: Vec<Value> = out.into_iter().map(|(_, v)| v).collect();
    println!("{}", serde_json::to_string_pretty(&list)?);
    Ok(0)
}

fn validate(args: &Args) -> Result<i32> {
    let config = args.config()?;
    let checked = check_preprocess(&config)?;
    let targets: Vec<String> = config.targets.iter().map(|t| format!("{} ({}, {})", t.id, t.platform, t.build)).collect();
    println!(
        "{}: OK, {} v{}, targets: {}",
        args.or("config", DEFAULT_FILE),
        config.name,
        args.plugin_version(&config)?,
        targets.join(", ")
    );
    if checked > 0 {
        println!("preprocess: {checked} file(s) checked");
    }
    Ok(0)
}


/// Check every //#if line of the targets that preprocess, for their oldest and newest version.
fn check_preprocess(config: &Config) -> Result<usize> {
    let mut files = 0;
    for target in config.targets.iter().filter(|t| !t.preprocess.is_empty()) {
        let first = if target.minimum.is_empty() { config.minecraft_minimum.clone() } else { target.minimum.clone() };
        let last = if target.maximum.is_empty() { "99.0".to_string() } else { target.maximum.clone() };
        let picks: Vec<Option<String>> = if target.per_version() { vec![Some(first), Some(last)] } else { vec![None] };
        let found = crate::preprocess::files(&config.root, &target.preprocess)?;
        for file in &found {
            let Ok(text) = std::fs::read_to_string(file) else { continue };
            let name = file.strip_prefix(&config.root).unwrap_or(file).to_string_lossy().into_owned();
            for minecraft in &picks {
                let ctx = crate::preprocess::Context { minecraft: minecraft.clone(), java: Some(21), platform: target.platform.clone() };
                crate::preprocess::process(&text, crate::preprocess::marker(file).unwrap_or("//#"), &ctx, &name)
                    .map_err(|e| fail!("target {}: {e}", target.id))?;
            }
        }
        files += found.len();
    }
    Ok(files)
}

fn preprocess(args: &Args) -> Result<i32> {
    let minecraft = args.get("minecraft").map(String::from);
    let (root, paths, platform) = match args.get("paths") {
        Some(list) => (PathBuf::from("."), list.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>(), args.or("platform", "")),
        None => {
            let config = args.config()?;
            let target = match args.get("target") {
                Some(id) if config.has_target(id) => config.target(id).clone(),
                Some(id) => return Err(fail!("versionloom.toml has no target {id}")),
                None => match config.targets.iter().filter(|t| !t.preprocess.is_empty()).collect::<Vec<_>>().as_slice() {
                    [one] => (*one).clone(),
                    [] => return Err(fail!("no target has preprocess = [...]; name the files with --paths")),
                    _ => return Err(fail!("more than one target preprocesses; pick one with --target")),
                },
            };
            if target.preprocess.is_empty() {
                return Err(fail!("target {} has no preprocess = [...]", target.id));
            }
            (config.root.clone(), target.preprocess.clone(), args.get("platform").map(String::from).unwrap_or(target.platform.clone()))
        }
    };
    let java = match args.get("java") {
        Some(j) => Some(j.parse::<u32>().map_err(|_| fail!("--java must be a number"))?),
        None => None,
    };
    let ctx = crate::preprocess::Context { minecraft, java, platform };
    match args.get("out") {
        Some(out) => {
            let count = crate::preprocess::to_folder(&root, &paths, Path::new(out), &ctx)?;
            println!("preprocess: {count} file(s) with //#if lines written to {out}");
        }
        None => {
            let mut count = 0;
            for file in crate::preprocess::files(&root, &paths)? {
                let Ok(text) = std::fs::read_to_string(&file) else { continue };
                let name = file.strip_prefix(&root).unwrap_or(&file).to_string_lossy().into_owned();
                if crate::preprocess::process(&text, crate::preprocess::marker(&file).unwrap_or("//#"), &ctx, &name)?.is_some() {
                    count += 1;
                }
            }
            println!("preprocess: {count} file(s) with //#if lines, all readable (use --out DIR to write them)");
        }
    }
    Ok(0)
}
pub fn workflow_text(uses: &str, config_file: &str) -> String {
    TEMPLATE.replace("TheETR/VersionLoom@main", uses).replace("versionloom.toml", config_file)
}

fn workflow(args: &Args) -> Result<i32> {
    let text = workflow_text(&args.or("uses", "TheETR/VersionLoom@main"), &args.or("config", DEFAULT_FILE));
    let out = args.or("out", ".github/workflows/versionloom.yml");
    if out == "-" {
        print!("{text}");
    } else {
        let path = PathBuf::from(&out);
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, text)?;
        println!("Wrote {out}");
    }
    Ok(0)
}

pub fn main(argv: Vec<String>) -> i32 {
    let args = match Args::parse(&argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("versionloom: {e}\n\n{HELP}");
            return 2;
        }
    };
    if args.flag("help") || matches!(args.command.as_str(), "help" | "-h" | "--help") {
        print!("{HELP}");
        return 0;
    }
    if matches!(args.command.as_str(), "version" | "--version" | "-V") {
        println!("VersionLoom {VERSION} by TheETR");
        return 0;
    }
    let run = match args.command.as_str() {
        "check" => check,
        "build" => build,
        "publish" => publish,
        "legacy" => legacy,
        "modrinth" => modrinth,
        "upload" => upload,
        "table" => table,
        "validate" => validate,
        "workflow" => workflow,
        "init" => init,
        "stores" => stores,
        "labs" => labs,
        "breaks" => breaks,
        "preprocess" => preprocess,
        other => {
            eprintln!("versionloom: unknown command {other}\n\n{HELP}");
            return 2;
        }
    };
    match run(&args) {
        Ok(code) => code,
        Err(Error::Config(m)) => {
            eprintln!("versionloom.toml: {m}");
            2
        }
        Err(e) => {
            eprintln!("versionloom: {e}");
            1
        }
    }
}

// ----------------------------------------------------------------------------- init / stores

/// The major version tag (v1) that the reusable workflow and the action are called with.
pub fn major_tag() -> String {
    format!("v{}", VERSION.split('.').next().unwrap_or("0"))
}

fn init(args: &Args) -> Result<i32> {
    let default_uses = format!("TheETR/VersionLoom/.github/workflows/versionloom.yml@{}", major_tag());
    let uses = args.or("uses", &default_uses);
    let full = args.flag("full").then(|| {
        let action = uses.split("/.github/").next().unwrap_or("TheETR/VersionLoom").to_string();
        let at = uses.rsplit_once('@').map(|(_, r)| r.to_string()).unwrap_or_else(major_tag);
        format!("{action}@{at}")
    });
    crate::init::run(Path::new("."), &uses, args.flag("force"), args.flag("print"), full.as_deref())?;
    Ok(0)
}

fn stores(args: &Args) -> Result<i32> {
    let path = PathBuf::from(args.or("config", DEFAULT_FILE));
    let configured = if path.is_file() { load(&path)?.upload.stores } else { Vec::new() };
    let mut http = crate::upload::LiveHttp;
    let checks = crate::stores::run(&configured, &|p| crate::upload::token(p), &mut http)?;
    if checks.is_empty() {
        summary("No store to check: there is no [upload] in versionloom.toml and none of MODRINTH_TOKEN, CURSEFORGE_TOKEN or HANGAR_TOKEN is set.");
        return Ok(if args.flag("strict") { 1 } else { 0 });
    }
    summary("### Stores");
    for c in &checks {
        summary(&format!("- {} {}: {}", if c.ok { "✓" } else { "✗" }, c.store, c.lines.join("; ")));
    }
    Ok(if checks.iter().any(|c| !c.ok) && args.flag("strict") { 1 } else { 0 })
}

// ----------------------------------------------------------------------------- labs

fn labs(args: &Args) -> Result<i32> {
    let jar_path = PathBuf::from(args.get("jar").ok_or_else(|| fail!("labs needs --jar FILE"))?);
    let jar = std::fs::read(&jar_path).map_err(|e| fail!("{}: {e}", jar_path.display()))?;
    let jar_name = jar_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if args.or("platform", "paper") == "fabric" {
        return labs_fabric(args, &jar_path, &jar, &jar_name);
    }
    let mut local_api = Vec::new();
    if let Some(spec) = args.get("api-jars") {
        for part in spec.split(';').filter(|p| !p.is_empty()) {
            let (label, jars) = part.split_once('=').ok_or_else(|| fail!("--api-jars wants LABEL=JAR:JAR;LABEL=JAR, not {part}"))?;
            local_api.push((label.to_string(), jars.split(':').map(PathBuf::from).collect()));
        }
    }
    let check: Vec<String> = args.or("check", "").split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    if check.is_empty() && local_api.is_empty() {
        return Err(fail!("labs needs --check with the Minecraft versions to check against, like --check 1.8.8,1.12.2"));
    }
    let java: u32 = args.or("java", "8").parse().map_err(|_| fail!("--java must be a number"))?;
    let settings = crate::labs::Settings { check, api: args.or("api", "paper"), shims: args.get("shims").map(PathBuf::from), java, local_api };
    let (out_jar, report) = crate::labs::run(&jar, &jar_name, &settings, &|k| std::env::var(k).ok(), &|line| log(line))?;
    let default_out = jar_path.with_file_name(format!("{}-labs.jar", jar_name.trim_end_matches(".jar")));
    let out = args.get("out").map(PathBuf::from).unwrap_or(default_out);
    std::fs::write(&out, out_jar)?;
    let report_path = args.get("report").map(PathBuf::from).unwrap_or_else(|| out.with_extension("md"));
    std::fs::write(&report_path, report.markdown())?;
    summary(&format!("Labs: {} → {}: {}", jar_name, out.display(), report.summary()));
    summary(&format!("Report: {}", report_path.display()));
    Ok(if args.flag("strict") && !report.clean() { 1 } else { 0 })
}

/// Fabric Labs on one jar: carry a mod built for a newer version to --minecraft.
fn labs_fabric(args: &Args, jar_path: &Path, jar: &[u8], jar_name: &str) -> Result<i32> {
    let minecraft = args.get("minecraft").ok_or_else(|| fail!("labs --platform fabric needs --minecraft with the older version, like --minecraft 1.20.1"))?;
    let java: u32 = match args.get("java") {
        Some(j) => j.parse().map_err(|_| fail!("--java must be a number"))?,
        None => {
            let mut catalog = LiveCatalog::new();
            let url = catalog.minecraft()?.into_iter().find(|r| r.version == minecraft).map(|r| r.details_url).ok_or_else(|| fail!("Minecraft {minecraft} is not a release Mojang lists; pass --java"))?;
            catalog.java(&url)?
        }
    };
    let settings = crate::labs_fabric::Settings { minecraft: minecraft.to_string(), fabric_api: args.get("fabric-api").map(String::from), java };
    let (out_jar, report) = crate::labs_fabric::run(jar, jar_name, &settings, &|k| std::env::var(k).ok(), &|line| log(line))?;
    let default_out = jar_path.with_file_name(format!("{}-{minecraft}.jar", jar_name.trim_end_matches(".jar")));
    let out = args.get("out").map(PathBuf::from).unwrap_or(default_out);
    std::fs::write(&out, out_jar)?;
    let report_path = args.get("report").map(PathBuf::from).unwrap_or_else(|| out.with_extension("md"));
    std::fs::write(&report_path, report.markdown())?;
    summary(&format!("Labs: {jar_name} → {} (Minecraft {minecraft}, Java {java}): {}", out.display(), report.summary()));
    summary(&format!("Report: {}", report_path.display()));
    Ok(if args.flag("strict") && !report.clean() { 1 } else { 0 })
}

/// API break warnings for one jar: everything in it that another Minecraft version does not have.
fn breaks(args: &Args) -> Result<i32> {
    let jar_path = PathBuf::from(args.get("jar").ok_or_else(|| fail!("breaks needs --jar FILE"))?);
    let jar = std::fs::read(&jar_path).map_err(|e| fail!("{}: {e}", jar_path.display()))?;
    let jar_name = jar_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let minecraft = args.get("minecraft").ok_or_else(|| fail!("breaks needs --minecraft with the version to check against, like --minecraft 1.21.5"))?;
    let platform = args.or("platform", "paper");
    if !crate::adapt::PLATFORMS.contains(&platform.as_str()) {
        return Err(fail!("breaks checks platform paper or fabric, not {platform}"));
    }
    let java: u32 = match args.get("java") {
        Some(j) => j.parse().map_err(|_| fail!("--java must be a number"))?,
        None => {
            let mut catalog = LiveCatalog::new();
            let url = catalog.minecraft().ok().and_then(|list| list.into_iter().find(|r| r.version == minecraft).map(|r| r.details_url));
            url.and_then(|u| catalog.java(&u).ok()).unwrap_or_else(|| crate::adapt::java_guess(minecraft))
        }
    };
    use crate::adapt::Checker;
    let (_, report) = crate::adapt::Live.check(&platform, &jar, &jar_name, minecraft, java, args.get("fabric-api"), &mut |line| log(line))?;
    if let Some(path) = args.get("report") {
        std::fs::write(path, report.markdown())?;
    }
    for note in &report.notes {
        summary(&format!("Note: {note}"));
    }
    let missing = crate::adapt::breaks(&report);
    if crate::adapt::fits(&report) {
        summary(&format!("{jar_name} on Minecraft {minecraft} (Java {java}): everything it uses is there."));
        return Ok(0);
    }
    if missing.is_empty() {
        summary(&format!("{jar_name} on Minecraft {minecraft}: its classes need a newer Java than {java}."));
    } else {
        let (thing, is) = if missing.len() == 1 { ("thing", "is") } else { ("things", "are") };
        summary(&format!("{jar_name} on Minecraft {minecraft} (Java {java}): {} {thing} it uses {is} missing or off there.", missing.len()));
        for e in missing.iter().take(30) {
            let how = match e.outcome {
                crate::labs::Outcome::TurnedOff => "would not run",
                crate::labs::Outcome::ByName => "enum constant missing",
                _ => "missing",
            };
            summary(&format!("- `{}` in {} ({how})", e.what, e.location));
        }
        if missing.len() > 30 {
            summary(&format!("- and {} more (--report FILE lists them all)", missing.len() - 30));
        }
    }
    Ok(1)
}
