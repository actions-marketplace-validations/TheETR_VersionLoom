// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! One set of sources for every Minecraft version: lines between `//#if MC >= 1.20.5` and
//! `//#endif` are kept or blanked for the version being built.
//!
//! ```text
//! //#if MC >= 1.19.3
//! ... newer code ...
//! //#elseif MC >= 1.19 && FABRIC
//! ... ...
//! //#else
//! ... older code ...
//! //#endif
//! ```
//!
//! A condition compares `MC` or `JAVA` with a version (`>=`, `>`, `<=`, `<`, `==`, `!=`), or names the
//! platform being built (`PAPER`, `FABRIC`, ...), optionally negated with `!`. Parts join with `&&`,
//! which binds tighter than `||`. Lines of branches that do not apply are blanked, so line numbers
//! (and stack traces) stay the same. Files whose comments start with `#` (YAML, properties, TOML)
//! use `#if`, `#elseif`, `#else`, `#endif` instead.

use std::path::{Path, PathBuf};

use crate::{fail, versions, Result};

/// What a condition can ask about.
#[derive(Debug, Clone, Default)]
pub struct Context {
    pub minecraft: Option<String>,
    pub java: Option<u32>,
    pub platform: String,
}

/// How a file marks its directives, from its extension. None: the file is copied unchanged.
pub fn marker(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    match ext.as_str() {
        "java" | "kt" | "kts" | "groovy" | "gradle" | "scala" | "js" | "ts" | "json5" => Some("//#"),
        "yml" | "yaml" | "properties" | "toml" | "cfg" | "conf" | "mcfunction" => Some("#"),
        _ => None,
    }
}

fn evaluate_part(part: &str, ctx: &Context, place: &str) -> Result<bool> {
    let part = part.trim();
    if let Some(rest) = part.strip_prefix('!') {
        return Ok(!evaluate_part(rest, ctx, place)?);
    }
    if !part.is_empty() && part.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') && part != "MC" && part != "JAVA" {
        return Ok(part.eq_ignore_ascii_case(&ctx.platform));
    }
    for op in [">=", "<=", "!=", "==", ">", "<"] {
        if let Some((left, right)) = part.split_once(op) {
            let (left, right) = (left.trim(), right.trim());
            if right.is_empty() || !right.chars().all(|c| c.is_ascii_digit() || c == '.') {
                return Err(fail!("{place}: cannot read the version in '{part}'"));
            }
            let value = match left {
                "MC" => ctx.minecraft.clone().ok_or_else(|| {
                    fail!("{place}: '{part}' needs a Minecraft version, but this build has none (a target with build = \"once\")")
                })?,
                "JAVA" => ctx.java.ok_or_else(|| fail!("{place}: '{part}' needs a Java version, but this build has none"))?.to_string(),
                other => return Err(fail!("{place}: unknown name '{other}' in '{part}' (use MC, JAVA or a platform such as FABRIC)")),
            };
            let order = versions::key(&value).cmp(&versions::key(right));
            use std::cmp::Ordering::*;
            return Ok(match op {
                ">=" => order != Less,
                "<=" => order != Greater,
                ">" => order == Greater,
                "<" => order == Less,
                "==" => order == Equal,
                _ => order != Equal,
            });
        }
    }
    Err(fail!("{place}: cannot read the condition '{part}'"))
}

/// `a && b || c`: && binds tighter than ||.
pub fn evaluate(condition: &str, ctx: &Context, place: &str) -> Result<bool> {
    if condition.trim().is_empty() {
        return Err(fail!("{place}: empty condition"));
    }
    let mut any = false;
    for alternative in condition.split("||") {
        let mut all = true;
        for part in alternative.split("&&") {
            // Evaluate every part, so a typo is reported whatever the other parts say.
            all &= evaluate_part(part, ctx, place)?;
        }
        any |= all;
    }
    Ok(any)
}

struct Open {
    active: bool,
    taken: bool,
    parent: bool,
    line: usize,
}

/// Process one file's text. Ok(None): the file has no directives.
pub fn process(text: &str, marker: &str, ctx: &Context, name: &str) -> Result<Option<String>> {
    let directive = |trimmed: &str| -> Option<(String, String)> {
        let rest = trimmed.strip_prefix(marker)?;
        let (word, arg) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        matches!(word, "if" | "elseif" | "else" | "endif").then(|| (word.to_string(), arg.trim().to_string()))
    };
    if !text.lines().any(|l| directive(l.trim()).is_some()) {
        return Ok(None);
    }
    let mut stack: Vec<Open> = Vec::new();
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split_inclusive('\n').enumerate() {
        let number = index + 1;
        let place = format!("{name}:{number}");
        let ending = if line.ends_with("\r\n") { "\r\n" } else if line.ends_with('\n') { "\n" } else { "" };
        let body = &line[..line.len() - ending.len()];
        let active = stack.iter().all(|o| o.active);
        match directive(body.trim()) {
            Some((word, arg)) => {
                match word.as_str() {
                    "if" => {
                        let result = evaluate(&arg, ctx, &place)? && active;
                        stack.push(Open { active: result, taken: result, parent: active, line: number });
                    }
                    "elseif" => {
                        let top = stack.last_mut().ok_or_else(|| fail!("{place}: {marker}elseif without {marker}if"))?;
                        let result = evaluate(&arg, ctx, &place)?;
                        top.active = top.parent && !top.taken && result;
                        top.taken |= top.active;
                    }
                    "else" => {
                        if !arg.is_empty() {
                            return Err(fail!("{place}: {marker}else takes no condition (use {marker}elseif)"));
                        }
                        let top = stack.last_mut().ok_or_else(|| fail!("{place}: {marker}else without {marker}if"))?;
                        top.active = top.parent && !top.taken;
                        top.taken = true;
                    }
                    _ => {
                        stack.pop().ok_or_else(|| fail!("{place}: {marker}endif without {marker}if"))?;
                    }
                }
                out.push_str(ending);
            }
            None if active => out.push_str(line),
            None => out.push_str(ending),
        }
    }
    if let Some(open) = stack.last() {
        return Err(fail!("{name}:{}: {marker}if without {marker}endif", open.line));
    }
    Ok(Some(out))
}

/// Every file under the paths (files or folders, relative to root) that may hold directives.
pub fn files(root: &Path, paths: &[String]) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for p in paths {
        let full = root.join(p);
        if full.is_file() {
            found.push(full);
        } else if full.is_dir() {
            walk(&full, &mut found)?;
        } else {
            return Err(fail!("preprocess: {p} does not exist"));
        }
    }
    found.retain(|f| marker(f).is_some());
    found.sort();
    found.dedup();
    Ok(found)
}

fn walk(dir: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            walk(&path, found)?;
        } else {
            found.push(path);
        }
    }
    Ok(())
}

const BACKUP: &str = ".versionloom-preprocess";

/// Sources rewritten in place for one build. Dropping it puts the originals back.
pub struct InPlace {
    root: PathBuf,
    saved: Vec<(PathBuf, Vec<u8>)>,
}

impl InPlace {
    pub fn changed(&self) -> usize {
        self.saved.len()
    }

    fn restore(&mut self) {
        for (path, data) in self.saved.drain(..) {
            let _ = std::fs::write(&path, data);
        }
        let _ = std::fs::remove_dir_all(self.root.join(BACKUP));
    }
}

impl Drop for InPlace {
    fn drop(&mut self) {
        self.restore();
    }
}

/// Put back originals left behind by a build that was killed before it could restore them.
pub fn recover(root: &Path) -> Result<usize> {
    let backup = root.join(BACKUP);
    if !backup.is_dir() {
        return Ok(0);
    }
    let mut saved = Vec::new();
    walk(&backup, &mut saved)?;
    for copy in &saved {
        let relative = copy.strip_prefix(&backup).map_err(|e| fail!("{e}"))?;
        std::fs::write(root.join(relative), std::fs::read(copy)?)?;
    }
    std::fs::remove_dir_all(&backup)?;
    Ok(saved.len())
}

/// Rewrite the sources in place for this build; a copy of each original is kept in
/// `.versionloom-preprocess/` until they are put back.
pub fn in_place(root: &Path, paths: &[String], ctx: &Context) -> Result<InPlace> {
    recover(root)?;
    let mut changes = Vec::new();
    for file in files(root, paths)? {
        let data = std::fs::read(&file)?;
        let Ok(text) = std::str::from_utf8(&data) else { continue };
        let name = file.strip_prefix(root).unwrap_or(&file).to_string_lossy().into_owned();
        if let Some(new) = process(text, marker(&file).unwrap_or("//#"), ctx, &name)? {
            if new.as_bytes() != data.as_slice() {
                changes.push((file, data, new));
            }
        }
    }
    let mut guard = InPlace { root: root.to_path_buf(), saved: Vec::new() };
    for (file, data, new) in changes {
        let copy = root.join(BACKUP).join(file.strip_prefix(root).map_err(|e| fail!("{e}"))?);
        std::fs::create_dir_all(copy.parent().unwrap_or(root))?;
        std::fs::write(&copy, &data)?;
        guard.saved.push((file.clone(), data));
        std::fs::write(&file, new)?;
    }
    Ok(guard)
}

/// Write processed copies of the files under `paths` into `out`, keeping their relative paths.
/// Other files are copied as they are. Returns how many files had directives.
pub fn to_folder(root: &Path, paths: &[String], out: &Path, ctx: &Context) -> Result<usize> {
    let mut count = 0;
    for p in paths {
        let base = root.join(p);
        let mut all = Vec::new();
        if base.is_dir() {
            walk(&base, &mut all)?;
        } else if base.is_file() {
            all.push(base.clone());
        } else {
            return Err(fail!("{p} does not exist"));
        }
        for file in all {
            let relative = if base.is_dir() { file.strip_prefix(&base).unwrap_or(&file).to_path_buf() } else { PathBuf::from(file.file_name().unwrap_or_default()) };
            let dest = out.join(&relative);
            std::fs::create_dir_all(dest.parent().unwrap_or(out))?;
            let data = std::fs::read(&file)?;
            let name = file.strip_prefix(root).unwrap_or(&file).to_string_lossy().into_owned();
            let processed = match (marker(&file), std::str::from_utf8(&data)) {
                (Some(m), Ok(text)) => process(text, m, ctx, &name)?,
                _ => None,
            };
            match processed {
                Some(text) => {
                    count += 1;
                    std::fs::write(&dest, text)?;
                }
                None => std::fs::write(&dest, &data)?,
            }
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(mc: &str) -> Context {
        Context { minecraft: Some(mc.into()), java: Some(17), platform: "fabric".into() }
    }

    const SOURCE: &str = "a\n//#if MC >= 1.19.3\nnew\n//#elseif MC >= 1.19\nmid\n//#else\nold\n//#endif\nb\n";

    #[test]
    fn picks_one_branch_and_keeps_lines() {
        let out = |mc| process(SOURCE, "//#", &ctx(mc), "A.java").unwrap().unwrap();
        assert_eq!(out("1.21"), "a\n\nnew\n\n\n\n\n\nb\n");
        assert_eq!(out("1.19.2"), "a\n\n\n\nmid\n\n\n\nb\n");
        assert_eq!(out("1.18.2"), "a\n\n\n\n\n\nold\n\nb\n");
        assert_eq!(out("1.21").lines().count(), SOURCE.lines().count());
    }

    #[test]
    fn nesting_platforms_and_operators() {
        let text = "  //#if FABRIC && MC < 1.20 || JAVA >= 21\nx\n  //#if !PAPER\ny\n  //#endif\n  //#endif\n";
        assert_eq!(process(text, "//#", &ctx("1.19"), "B.java").unwrap().unwrap(), "\nx\n\ny\n\n\n");
        assert_eq!(process(text, "//#", &ctx("1.20"), "B.java").unwrap().unwrap(), "\n\n\n\n\n\n");
        let inactive_parent = "//#if MC < 1.0\n//#if FABRIC\nz\n//#endif\n//#else\nw\n//#endif\n";
        assert_eq!(process(inactive_parent, "//#", &ctx("1.20"), "C.java").unwrap().unwrap(), "\n\n\n\n\nw\n\n");
    }

    #[test]
    fn hash_files_and_untouched_files() {
        let yml = "name: X\n#if MC >= 1.20.5\napi-version: '1.20.5'\n#else\napi-version: '1.13'\n#endif\n";
        let out = process(yml, "#", &ctx("1.20.4"), "plugin.yml").unwrap().unwrap();
        assert_eq!(out, "name: X\n\n\n\napi-version: '1.13'\n\n");
        assert!(process("# just a comment\n#iffy\n", "#", &ctx("1.20"), "x.yml").unwrap().is_none());
        assert_eq!(marker(Path::new("A.java")), Some("//#"));
        assert_eq!(marker(Path::new("logo.png")), None);
    }

    #[test]
    fn errors_name_the_line() {
        let e = |text: &str| process(text, "//#", &ctx("1.20"), "D.java").unwrap_err().to_string();
        assert!(e("//#if MC >= 1.20\n").contains("D.java:1"));
        assert!(e("x\n//#endif\n").contains("D.java:2"));
        assert!(e("//#if MC >= one\n//#endif\n").contains("cannot read the version"));
        assert!(e("//#if VERSION >= 1.2\n//#endif\n").contains("unknown name"));
        let once = Context { minecraft: None, java: None, platform: "paper".into() };
        assert!(process("//#if MC >= 1.20\n//#endif\n", "//#", &once, "E.java").unwrap_err().to_string().contains("build = \"once\""));
        // A platform-only condition works without a Minecraft version.
        assert_eq!(process("//#if PAPER\np\n//#endif\n", "//#", &once, "F.java").unwrap().unwrap(), "\np\n\n");
    }

    #[test]
    fn in_place_restores_and_recovers() {
        let dir = std::env::temp_dir().join(format!("vl-pre-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/a")).unwrap();
        std::fs::write(dir.join("src/a/A.java"), SOURCE).unwrap();
        std::fs::write(dir.join("src/a/B.java"), "plain\n").unwrap();
        {
            let guard = in_place(&dir, &["src".into()], &ctx("1.18")).unwrap();
            assert_eq!(guard.changed(), 1);
            assert!(std::fs::read_to_string(dir.join("src/a/A.java")).unwrap().contains("old"));
            assert!(!std::fs::read_to_string(dir.join("src/a/A.java")).unwrap().contains("new"));
            assert!(dir.join(BACKUP).is_dir());
        }
        assert_eq!(std::fs::read_to_string(dir.join("src/a/A.java")).unwrap(), SOURCE);
        assert!(!dir.join(BACKUP).exists());
        // A killed build leaves its backup; the next run puts it back.
        let guard = in_place(&dir, &["src".into()], &ctx("1.18")).unwrap();
        std::mem::forget(guard);
        assert_ne!(std::fs::read_to_string(dir.join("src/a/A.java")).unwrap(), SOURCE);
        assert_eq!(recover(&dir).unwrap(), 1);
        assert_eq!(std::fs::read_to_string(dir.join("src/a/A.java")).unwrap(), SOURCE);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
