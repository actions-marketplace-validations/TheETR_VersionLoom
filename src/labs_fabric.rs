// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! Labs for Fabric: carrying a mod jar built for one Minecraft version to older ones.
//!
//! A Fabric mod refers to Minecraft through intermediary names (`net/minecraft/class_2960`), which
//! stay the same from version to version. So the jar built for the oldest version the code compiles
//! for can often run on older versions too, once these are taken care of:
//!
//! - **What the older version lacks.** The jar is checked against that version's Minecraft (server
//!   and client, renamed to intermediary names with Fabric's own mappings), its Fabric API and the
//!   Java it runs on. Calls with a known stand-in go to a shim; everything else is reported.
//! - **Mixins** whose target class, method or field is not there would stop the game from starting.
//!   They are taken out of the mixin config, and the report says which feature that costs.
//! - **Java**: class files are marked for the Java that version runs, after checking that the code
//!   uses nothing that Java lacks. The mixin configs' compatibility level follows.
//! - **fabric.mod.json** names the older version, the Java it runs and any Fabric API.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::classfile::{self, ClassFile, MemberRef};
use crate::labs::{self, ClassInfo, Entry, Index, Lookup, Outcome, Report, Shims, View};
use crate::{fail, Result};

/// The packages a Fabric index judges. Libraries (Brigadier, DataFixerUpper, LWJGL...) and other mods
/// are not indexed and count as there.
pub const CHECKED: &[&str] = &["net/minecraft/", "com/mojang/blaze3d/", "net/fabricmc/fabric/"];

// ----------------------------------------------------------------------------- mappings

/// Official (obfuscated) to intermediary names, from Fabric's mappings for one Minecraft version.
#[derive(Debug, Default)]
pub struct Mappings {
    pub classes: HashMap<String, String>,
    /// (official owner, official name, official descriptor) -> intermediary name
    pub fields: HashMap<(String, String, String), String>,
    pub methods: HashMap<(String, String, String), String>,
}

/// Read a Tiny file (version 1 or 2) with an "official" and an "intermediary" namespace.
pub fn parse_tiny(text: &str) -> Result<Mappings> {
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next().unwrap_or_default().split('\t').collect();
    let v2 = header.first() == Some(&"tiny");
    let names: Vec<&str> = if v2 { header.iter().skip(3).copied().collect() } else { header.iter().skip(1).copied().collect() };
    let from = names.iter().position(|n| *n == "official").ok_or_else(|| fail!("the mappings have no official names"))?;
    let to = names.iter().position(|n| *n == "intermediary").ok_or_else(|| fail!("the mappings have no intermediary names"))?;
    let mut m = Mappings::default();
    let mut class = String::new();
    for line in lines {
        let cols: Vec<&str> = line.split('\t').collect();
        if v2 {
            match cols.as_slice() {
                ["c", rest @ ..] => {
                    class = rest.get(from).unwrap_or(&"").to_string();
                    if let Some(i) = rest.get(to).filter(|s| !s.is_empty()) {
                        m.classes.insert(class.clone(), i.to_string());
                    }
                }
                ["", kind @ ("f" | "m"), desc, rest @ ..] => {
                    let (Some(o), Some(i)) = (rest.get(from), rest.get(to)) else { continue };
                    if i.is_empty() {
                        continue;
                    }
                    let key = (class.clone(), o.to_string(), desc.to_string());
                    if *kind == "f" { m.fields.insert(key, i.to_string()) } else { m.methods.insert(key, i.to_string()) };
                }
                _ => {}
            }
        } else {
            match cols.as_slice() {
                ["CLASS", rest @ ..] => {
                    if let (Some(o), Some(i)) = (rest.get(from), rest.get(to)) {
                        m.classes.insert(o.to_string(), i.to_string());
                    }
                }
                [kind @ ("FIELD" | "METHOD"), owner, desc, rest @ ..] => {
                    if let (Some(o), Some(i)) = (rest.get(from), rest.get(to)) {
                        let key = (owner.to_string(), o.to_string(), desc.to_string());
                        if *kind == "FIELD" { m.fields.insert(key, i.to_string()) } else { m.methods.insert(key, i.to_string()) };
                    }
                }
                _ => {}
            }
        }
    }
    if m.classes.is_empty() {
        return Err(fail!("the mappings name no classes"));
    }
    Ok(m)
}

impl Mappings {
    pub fn class(&self, name: &str) -> String {
        self.classes.get(name).cloned().unwrap_or_else(|| name.to_string())
    }

    /// A descriptor with every class in it renamed.
    pub fn desc(&self, desc: &str) -> String {
        let mut out = String::with_capacity(desc.len());
        let mut rest = desc;
        while let Some(start) = rest.find('L') {
            out.push_str(&rest[..start]);
            let Some(end) = rest[start..].find(';') else {
                out.push_str(&rest[start..]);
                return out;
            };
            out.push('L');
            out.push_str(&self.class(&rest[start + 1..start + end]));
            out.push(';');
            rest = &rest[start + end + 1..];
        }
        out.push_str(rest);
        out
    }

    /// A class of the official jar, as the index of intermediary names sees it.
    pub fn info(&self, c: &ClassFile) -> (String, ClassInfo) {
        let owner = c.name();
        let rename = |list: &[classfile::Member], map: &HashMap<(String, String, String), String>| -> HashSet<(String, String)> {
            list.iter()
                .map(|m| {
                    let (n, d) = (c.member_name(m), c.member_desc(m));
                    let name = map.get(&(owner.clone(), n.clone(), d.clone())).cloned().unwrap_or(n);
                    (name, self.desc(&d))
                })
                .collect()
        };
        let info = ClassInfo {
            access: c.access,
            super_name: c.super_name().map(|s| self.class(&s)),
            interfaces: c.interface_names().iter().map(|i| self.class(i)).collect(),
            fields: rename(&c.fields, &self.fields),
            methods: rename(&c.methods, &self.methods),
        };
        (self.class(&owner), info)
    }
}

/// Add the classes of an official Minecraft jar to an index under their intermediary names. A
/// server jar from 1.18 on is a bundler: the game is a jar inside it.
pub fn add_minecraft(index: &mut Index, jar: &[u8], mappings: &Mappings) -> Result<usize> {
    if let Ok(list) = crate::jars::read_entry(jar, "META-INF/versions.list") {
        let list = String::from_utf8_lossy(&list);
        let mut n = 0;
        for line in list.lines() {
            if let Some(path) = line.split('\t').nth(2) {
                n += add_minecraft(index, &crate::jars::read_entry(jar, &format!("META-INF/versions/{path}"))?, mappings)?;
            }
        }
        return Ok(n);
    }
    let mut n = 0;
    for (_, bytes) in labs::jar_classes(jar)? {
        if let Ok(c) = ClassFile::parse(&bytes) {
            let (name, info) = mappings.info(&c);
            index.classes.entry(name).or_insert(info);
            n += 1;
        }
    }
    Ok(n)
}

/// Add a jar and the jars nested in it (Fabric API's modules) to an index.
pub fn add_nested(index: &mut Index, jar: &[u8], depth: usize) -> Result<usize> {
    let mut n = index.add_jar(jar)?;
    if depth == 0 {
        return Ok(n);
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(jar))?;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i)?;
        if file.name().starts_with("META-INF/jars/") && file.name().ends_with(".jar") {
            let mut inner = Vec::new();
            file.read_to_end(&mut inner)?;
            drop(file);
            n += add_nested(index, &inner, depth - 1)?;
        }
    }
    Ok(n)
}

// ----------------------------------------------------------------------------- downloads

const FABRIC_MAVEN: &str = "https://maven.fabricmc.net";

fn json(url: &str) -> Result<Value> {
    Ok(serde_json::from_slice(&crate::sources::request("GET", url, &[], None, 120)?)?)
}

/// The official server and client jars of a Minecraft version, from Mojang.
pub fn minecraft_jars(minecraft: &str) -> Result<Vec<PathBuf>> {
    let dir = labs::labs_cache().join("minecraft").join(minecraft);
    let wanted = ["server", "client"];
    if wanted.iter().all(|w| dir.join(format!("{w}.jar")).is_file()) {
        return Ok(wanted.iter().map(|w| dir.join(format!("{w}.jar"))).collect());
    }
    let manifest = json(crate::sources::MOJANG_MANIFEST)?;
    let url = manifest["versions"]
        .as_array()
        .and_then(|list| list.iter().find(|v| v["id"].as_str() == Some(minecraft)))
        .and_then(|v| v["url"].as_str())
        .ok_or_else(|| fail!("Mojang does not list Minecraft {minecraft}"))?
        .to_string();
    let version = json(&url)?;
    let mut out = Vec::new();
    for w in wanted {
        let jar_url = version["downloads"][w]["url"].as_str().ok_or_else(|| fail!("Minecraft {minecraft} has no {w} jar"))?;
        out.push(labs::fetch_cached(jar_url, &dir.join(format!("{w}.jar")))?);
    }
    Ok(out)
}

/// Fabric's intermediary mappings for a Minecraft version.
pub fn intermediary(minecraft: &str) -> Result<Mappings> {
    let dir = labs::labs_cache().join("intermediary");
    let jar = labs::fetch_cached(
        &format!("{FABRIC_MAVEN}/net/fabricmc/intermediary/{minecraft}/intermediary-{minecraft}-v2.jar"),
        &dir.join(format!("{minecraft}-v2.jar")),
    )?;
    let data = std::fs::read(jar)?;
    let tiny = crate::jars::read_entry(&data, "mappings/mappings.tiny")?;
    parse_tiny(&String::from_utf8_lossy(&tiny))
}

/// The Fabric API jars of a version: the one jar with its modules nested in it, or, for releases whose
/// jar on Maven is empty and only names its modules in the POM, each module.
pub fn fabric_api(version: &str) -> Result<Vec<PathBuf>> {
    let dir = labs::labs_cache().join("fabric-api");
    let main = labs::fetch_cached(
        &format!("{FABRIC_MAVEN}/net/fabricmc/fabric-api/fabric-api/{version}/fabric-api-{version}.jar"),
        &dir.join(format!("{version}.jar")),
    )?;
    if crate::smoke::nested_jars(&std::fs::read(&main)?) > 0 {
        return Ok(vec![main]);
    }
    let pom = crate::sources::request("GET", &format!("{FABRIC_MAVEN}/net/fabricmc/fabric-api/fabric-api/{version}/fabric-api-{version}.pom"), &[], None, 120)?;
    let mut out = vec![main];
    for (module, v) in crate::smoke::fabric_api_modules(&String::from_utf8_lossy(&pom)) {
        out.push(labs::fetch_cached(
            &format!("{FABRIC_MAVEN}/net/fabricmc/fabric-api/{module}/{v}/{module}-{v}.jar"),
            &dir.join("modules").join(format!("{module}-{v}.jar")),
        )?);
    }
    Ok(out)
}

/// The index of one older version: Minecraft under intermediary names, its Fabric API and its Java.
pub fn index_for(minecraft: &str, fabric_api_version: Option<&str>, java: u32, env: &dyn Fn(&str) -> Option<String>, say: &dyn Fn(&str)) -> Result<Index> {
    let label = match fabric_api_version {
        Some(api) => format!("{minecraft} (Fabric API {api})"),
        None => minecraft.to_string(),
    };
    let mut index = Index::new(&label);
    index.checked = CHECKED.iter().map(|s| s.to_string()).collect();
    let mappings = intermediary(minecraft)?;
    let mut n = 0;
    for jar in minecraft_jars(minecraft)? {
        n += add_minecraft(&mut index, &std::fs::read(&jar)?, &mappings)?;
    }
    say(&format!("labs: Minecraft {minecraft}: {n} classes under intermediary names"));
    match fabric_api_version {
        Some(api) => {
            let mut count = 0;
            for jar in fabric_api(api)? {
                count += add_nested(&mut index, &std::fs::read(jar)?, 2)?;
            }
            if count == 0 {
                // Nothing to look things up in: calls into Fabric API count as there rather than missing.
                index.checked.retain(|p| p != "net/fabricmc/fabric/");
                say(&format!("labs: Fabric API {api}: no classes found, so calls into Fabric API are not checked"));
            } else {
                say(&format!("labs: Fabric API {api}: {count} classes"));
            }
        }
        None => index.checked.retain(|p| p != "net/fabricmc/fabric/"),
    }
    if let Some(jdk) = labs::jdk_release_index(java, env) {
        index.set_jdk(std::sync::Arc::new(jdk));
    }
    Ok(index)
}

// ----------------------------------------------------------------------------- mixins

const MIXIN: &str = "Lorg/spongepowered/asm/mixin/Mixin;";
const SHADOW: &str = "Lorg/spongepowered/asm/mixin/Shadow;";
const OVERWRITE: &str = "Lorg/spongepowered/asm/mixin/Overwrite;";

/// One value of an annotation element, as far as Labs needs it.
#[derive(Debug, Clone, PartialEq)]
pub enum Value2 {
    Str(String),
    Class(String),
    Array(Vec<Value2>),
    Other,
}

/// The elements of one annotation on a class or member, visible or not.
pub fn annotation(c: &ClassFile, attributes: &[classfile::Attribute], type_desc: &str) -> Option<Vec<(String, Value2)>> {
    for kind in ["RuntimeInvisibleAnnotations", "RuntimeVisibleAnnotations"] {
        let Some(ai) = c.attribute(attributes, kind) else { continue };
        let data = &attributes[ai].data;
        let mut at = 2;
        for _ in 0..classfile::u2_at(data, 0) {
            let (found, next) = read_annotation(c, data, at)?;
            if found.0 == type_desc {
                return Some(found.1);
            }
            at = next;
        }
    }
    None
}

type Annotation = (String, Vec<(String, Value2)>);

fn read_annotation(c: &ClassFile, data: &[u8], at: usize) -> Option<(Annotation, usize)> {
    let kind = c.utf8(classfile::u2_at(data, at));
    let pairs = classfile::u2_at(data, at + 2) as usize;
    let mut at = at + 4;
    let mut out = Vec::new();
    for _ in 0..pairs {
        let name = c.utf8(classfile::u2_at(data, at));
        let (value, next) = read_element(c, data, at + 2)?;
        out.push((name, value));
        at = next;
    }
    Some(((kind, out), at))
}

fn read_element(c: &ClassFile, data: &[u8], at: usize) -> Option<(Value2, usize)> {
    match *data.get(at)? {
        b's' => Some((Value2::Str(c.utf8(classfile::u2_at(data, at + 1))), at + 3)),
        b'c' => Some((Value2::Class(c.utf8(classfile::u2_at(data, at + 1))), at + 3)),
        b'B' | b'C' | b'D' | b'F' | b'I' | b'J' | b'S' | b'Z' => Some((Value2::Other, at + 3)),
        b'e' => Some((Value2::Other, at + 5)),
        b'@' => read_annotation(c, data, at + 1).map(|(_, n)| (Value2::Other, n)),
        b'[' => {
            let n = classfile::u2_at(data, at + 1) as usize;
            let mut p = at + 3;
            let mut items = Vec::new();
            for _ in 0..n {
                let (v, next) = read_element(c, data, p)?;
                items.push(v);
                p = next;
            }
            Some((Value2::Array(items), p))
        }
        _ => None,
    }
}

fn flat(v: &Value2) -> Vec<&Value2> {
    match v {
        Value2::Array(items) => items.iter().collect(),
        other => vec![other],
    }
}

/// A mixin config of the jar: where it is, its JSON and the mixins it lists.
#[derive(Debug, Clone)]
pub struct MixinConfig {
    pub path: String,
    pub json: Value,
    /// (array key, class name as listed, internal class name)
    pub mixins: Vec<(String, String, String)>,
    pub refmap: HashMap<String, HashMap<String, String>>,
}

/// The mixin configs fabric.mod.json lists.
pub fn mixin_configs(jar: &[u8], meta: &Value) -> Result<Vec<MixinConfig>> {
    let mut out = Vec::new();
    for entry in meta["mixins"].as_array().cloned().unwrap_or_default() {
        let path = match &entry {
            Value::String(s) => s.clone(),
            Value::Object(o) => o.get("config").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
            _ => continue,
        };
        if path.is_empty() {
            continue;
        }
        let Ok(raw) = crate::jars::read_entry(jar, &path) else { continue };
        let json: Value = serde_json::from_slice(&raw).map_err(|e| fail!("{path}: {e}"))?;
        let package = json["package"].as_str().unwrap_or_default().replace('.', "/");
        let mut mixins = Vec::new();
        for key in ["mixins", "client", "server"] {
            for m in json[key].as_array().cloned().unwrap_or_default() {
                if let Some(name) = m.as_str() {
                    let internal = if package.is_empty() { name.replace('.', "/") } else { format!("{package}/{}", name.replace('.', "/")) };
                    mixins.push((key.to_string(), name.to_string(), internal));
                }
            }
        }
        let mut refmap = HashMap::new();
        if let Some(file) = json["refmap"].as_str() {
            if let Ok(raw) = crate::jars::read_entry(jar, file) {
                let r: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
                if let Some(map) = r["mappings"].as_object() {
                    for (class, entries) in map {
                        let entries: HashMap<String, String> =
                            entries.as_object().map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()).unwrap_or_default();
                        refmap.insert(class.clone(), entries);
                    }
                }
            }
        }
        out.push(MixinConfig { path, json, mixins, refmap });
    }
    Ok(out)
}

/// A target a mixin names, from the refmap: a class, a field or a method.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Class(String),
    Member { owner: Option<String>, name: String, desc: Option<String>, method: bool },
}

pub fn parse_target(s: &str) -> Target {
    let (owner, rest) = match s.strip_prefix('L').and_then(|r| r.split_once(';')) {
        Some((o, r)) => (Some(o.to_string()), r),
        None if !s.contains('(') && !s.contains(':') && s.contains('/') => return Target::Class(s.to_string()),
        None => (None, s),
    };
    if rest.is_empty() {
        return Target::Class(owner.unwrap_or_default());
    }
    if let Some((name, desc)) = rest.split_once(':') {
        return Target::Member { owner, name: name.to_string(), desc: Some(desc.to_string()), method: false };
    }
    if let Some(p) = rest.find('(') {
        return Target::Member { owner, name: rest[..p].to_string(), desc: Some(rest[p..].to_string()), method: true };
    }
    Target::Member { owner, name: rest.trim_end_matches('*').to_string(), desc: None, method: true }
}

/// Is a member there, by name alone when the descriptor is not known?
fn member_there(view: &View, owner: &str, name: &str, desc: Option<&str>, method: bool) -> Lookup {
    if let Some(d) = desc {
        return view.member(&MemberRef { owner: owner.into(), name: name.into(), desc: d.into() });
    }
    let mut unknown = false;
    for n in view.supertypes(owner) {
        match view.get_info(&n) {
            Some(info) => {
                let list = if method { &info.methods } else { &info.fields };
                if list.iter().any(|(m, _)| m == name) {
                    return Lookup::Found;
                }
            }
            None => unknown = true,
        }
    }
    if unknown { Lookup::Unknown } else { Lookup::Missing }
}

/// Why each mixin cannot apply on a version: mixin class -> what it names that is missing.
pub fn broken_mixins(configs: &[MixinConfig], classes: &BTreeMap<String, ClassFile>, view: &View) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for config in configs {
        for (_, _, internal) in &config.mixins {
            let Some(c) = classes.get(internal) else { continue };
            let refs = config.refmap.get(internal).cloned().unwrap_or_default();
            let mut missing: Vec<String> = Vec::new();
            let mut targets: Vec<String> = Vec::new();
            if let Some(values) = annotation(c, &c.attributes, MIXIN) {
                for (key, value) in &values {
                    for v in flat(value) {
                        match (key.as_str(), v) {
                            ("value", Value2::Class(desc)) => targets.extend(classfile::class_of(desc)),
                            ("targets", Value2::Str(s)) => {
                                let mapped = refs.get(s).cloned().unwrap_or_else(|| s.replace('.', "/"));
                                targets.push(mapped);
                            }
                            _ => {}
                        }
                    }
                }
            }
            for t in &targets {
                if view.class(t) == Lookup::Missing {
                    missing.push(classfile::dotted(t));
                }
            }
            if missing.is_empty() {
                // What its injectors, accessors and invokers point at.
                for value in refs.values() {
                    let gone = match parse_target(value) {
                        Target::Class(name) => view.class(&name) == Lookup::Missing,
                        Target::Member { owner, name, desc, method } => {
                            let owners: Vec<String> = owner.map(|o| vec![o]).unwrap_or_else(|| targets.clone());
                            !owners.is_empty()
                                && owners.iter().all(|o| view.class(o) == Lookup::Missing || member_there(view, o, &name, desc.as_deref(), method) == Lookup::Missing)
                        }
                    };
                    if gone {
                        missing.push(pretty_target(value));
                    }
                }
                // Members it shadows or overwrites must be in a target.
                let members = c.fields.iter().map(|m| (m, false)).chain(c.methods.iter().map(|m| (m, true)));
                for (m, method) in members {
                    let shadow = annotation(c, &m.attributes, SHADOW).is_some();
                    if !shadow && !(method && annotation(c, &m.attributes, OVERWRITE).is_some()) {
                        continue;
                    }
                    let name = c.member_name(m);
                    let name = name.strip_prefix("shadow$").unwrap_or(&name).to_string();
                    let desc = c.member_desc(m);
                    if !targets.is_empty() && targets.iter().all(|t| member_there(view, t, &name, Some(&desc), method) == Lookup::Missing) {
                        missing.push(format!("{}.{name}", targets.first().map(|t| simple(t)).unwrap_or_default()));
                    }
                }
            }
            missing.sort();
            missing.dedup();
            if !missing.is_empty() {
                out.insert(internal.clone(), missing);
            }
        }
    }
    out
}

fn simple(internal: &str) -> String {
    internal.rsplit('/').next().unwrap_or(internal).to_string()
}

fn pretty_target(value: &str) -> String {
    match parse_target(value) {
        Target::Class(c) => classfile::dotted(&c),
        Target::Member { owner, name, desc, method } => {
            let params = if method { desc.as_deref().map(classfile::pretty_params).unwrap_or_default() } else { String::new() };
            match owner {
                Some(o) => format!("{}.{name}{params}", simple(&o)),
                None => format!("{name}{params}"),
            }
        }
    }
}

/// Mixin's name for a Java level, as compatibilityLevel takes it.
fn level(java: u32) -> String {
    format!("JAVA_{java}")
}

// ----------------------------------------------------------------------------- built-in shims

/// Stand-ins VersionLoom brings for Minecraft calls that newer versions added, in intermediary names:
/// (class, method, descriptor, what it is). Each is written as bytecode and used on a version only
/// when what it calls is there.
pub const BUILTIN: &[(&str, &str, &str, &str)] = &[
    // Identifier.of(namespace, path), from 1.21: new Identifier(namespace, path) before
    ("net/minecraft/class_2960", "method_60655", "(Ljava/lang/String;Ljava/lang/String;)Lnet/minecraft/class_2960;", "Identifier.of(String, String)"),
    // Identifier.of(id), from 1.21: new Identifier(id) before
    ("net/minecraft/class_2960", "method_60654", "(Ljava/lang/String;)Lnet/minecraft/class_2960;", "Identifier.of(String)"),
    // Identifier.ofVanilla(path), from 1.21: new Identifier("minecraft", path) before
    ("net/minecraft/class_2960", "method_60656", "(Ljava/lang/String;)Lnet/minecraft/class_2960;", "Identifier.ofVanilla(String)"),
];

/// The built-in shims, as classes in versionloom/shims/.
pub fn builtin_shims(view: &View) -> Result<Shims> {
    let mut by_class: BTreeMap<&str, Vec<(&str, &str)>> = BTreeMap::new();
    for (class, method, desc, _) in BUILTIN {
        by_class.entry(class).or_default().push((method, desc));
    }
    let mut shims = Shims::default();
    for (class, methods) in by_class {
        let name = format!("{}{class}", labs::SHIM_PACKAGE);
        let mut b = classfile::Builder::new(&name, "java/lang/Object")?;
        let mut added = 0;
        for (method, desc) in methods {
            let two = desc.starts_with("(Ljava/lang/String;Ljava/lang/String;)");
            let vanilla = method == "method_60656";
            let ctor_desc = if two || vanilla { "(Ljava/lang/String;Ljava/lang/String;)V" } else { "(Ljava/lang/String;)V" };
            let ctor = MemberRef { owner: class.to_string(), name: "<init>".into(), desc: ctor_desc.into() };
            if view.member(&ctor) == Lookup::Missing {
                continue;
            }
            let cls = b.class.add_class(class)?;
            let init = b.class.add_member_ref(classfile::METHODREF, class, "<init>", ctor_desc)?;
            let mut code = vec![classfile::NEW];
            code.extend(cls.to_be_bytes());
            code.push(0x59); // dup
            if vanilla {
                let s = b.class.add_string("minecraft")?;
                code.push(classfile::LDC_W);
                code.extend(s.to_be_bytes());
                code.push(0x2a); // aload_0
            } else if two {
                code.extend([0x2a, 0x2b]);
            } else {
                code.push(0x2a);
            }
            code.push(0xb7); // invokespecial
            code.extend(init.to_be_bytes());
            code.push(0xb0); // areturn
            let locals = if two { 2 } else { 1 };
            b.method(method, desc, 4, locals, &code, &[])?;
            added += 1;
        }
        if added > 0 {
            shims.add(b.class.write())?;
        }
    }
    Ok(shims)
}

// ----------------------------------------------------------------------------- one jar, one version

pub struct Settings {
    /// The older Minecraft version the jar is carried to
    pub minecraft: String,
    /// The Fabric API version for it, when the mod uses Fabric API
    pub fabric_api: Option<String>,
    /// The Java that version runs
    pub java: u32,
}

/// The package shims and generated classes go to: the main entrypoint's package.
pub fn base_package(meta: &Value, classes: &[(String, Vec<u8>)]) -> String {
    for kind in ["main", "server", "client"] {
        if let Some(first) = meta["entrypoints"][kind].as_array().and_then(|a| a.first()) {
            let value = first.as_str().or_else(|| first["value"].as_str()).unwrap_or_default();
            let class = value.split("::").next().unwrap_or_default();
            if let Some((pkg, _)) = class.rsplit_once('.') {
                return format!("{}/shims/", pkg.replace('.', "/"));
            }
        }
    }
    labs::base_package(&[], classes)
}

/// Rewrite fabric.mod.json for the older version: depends.minecraft names it, depends.java its Java,
/// Fabric API any version. Returns the new text and what changed.
pub fn rewrite_mod_json(meta: &Value, minecraft: &str, java: u32) -> (Value, Vec<String>) {
    let mut meta = meta.clone();
    let mut changes = Vec::new();
    if let Some(depends) = meta.get_mut("depends").and_then(|d| d.as_object_mut()) {
        for (key, value) in depends.iter_mut() {
            let new = match key.as_str() {
                "minecraft" => Value::String(minecraft.to_string()),
                "java" => Value::String(format!(">={java}")),
                k if k == "fabric" || k == "fabric-api" || k.starts_with("fabric-") => Value::String("*".into()),
                _ => continue,
            };
            if *value != new {
                changes.push(format!("{key} {} → {}", value.to_string().trim_matches('"'), new.as_str().unwrap_or_default()));
                *value = new;
            }
        }
    }
    (meta, changes)
}

/// Replace whole files of a jar, keeping everything else as it is.
pub fn replace_entries(jar: &[u8], files: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>> {
    let mut source = zip::ZipArchive::new(Cursor::new(jar))?;
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for i in 0..source.len() {
        let file = source.by_index(i)?;
        let name = file.name().to_string();
        match files.get(&name) {
            Some(bytes) => {
                drop(file);
                writer.start_file(name.as_str(), options)?;
                writer.write_all(bytes)?;
            }
            None => writer.raw_copy_file(file)?,
        }
    }
    Ok(writer.finish()?.into_inner())
}

/// Carry a Fabric mod jar to one older version with a ready index.
pub fn backport(jar: &[u8], jar_name: &str, index: &Index, settings: &Settings) -> Result<(Vec<u8>, Report)> {
    let meta: Value = serde_json::from_slice(&crate::jars::read_entry(jar, "fabric.mod.json").map_err(|_| fail!("{jar_name} has no fabric.mod.json; is it a Fabric mod?"))?)?;
    let entries = labs::jar_classes(jar)?;
    let mut classes: BTreeMap<String, ClassFile> = BTreeMap::new();
    for (path, bytes) in &entries {
        let c = ClassFile::parse(bytes).map_err(|e| fail!("{path}: {e}"))?;
        classes.insert(c.name(), c);
    }
    let own: HashMap<String, ClassInfo> = {
        let mut own: HashMap<String, ClassInfo> = classes.iter().map(|(n, c)| (n.clone(), ClassInfo::of(c))).collect();
        // Libraries the mod carries inside it (jar-in-jar) are its own too.
        let mut nested = Index::new("");
        add_nested(&mut nested, jar, 3)?;
        for (n, info) in nested.classes {
            own.entry(n).or_insert(info);
        }
        own
    };
    let view = View { index, own: &own };

    // Mixins that would not apply are taken out.
    let configs = mixin_configs(jar, &meta)?;
    let broken = broken_mixins(&configs, &classes, &view);
    let off: HashSet<String> = broken.keys().cloned().collect();

    let shims = builtin_shims(&view)?;
    let options = labs::Options {
        indexes: std::slice::from_ref(index),
        shims: &shims,
        java: settings.java,
        base: base_package(&meta, &entries),
        jar_name: jar_name.into(),
        enum_by_name: false,
        skip: off.clone(),
        lower_to: Some(settings.java),
    };
    let (out, mut report) = labs::backport(jar, &options)?;

    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (mixin, missing) in &broken {
        report.entries.push(Entry {
            outcome: Outcome::TurnedOff,
            what: format!("mixin {}", simple(mixin)),
            location: format!("needs {}", missing.join(", ")),
            versions: BTreeSet::from([index.label.clone()]),
        });
    }
    // Code of the mod that uses a mixin that is now off (an accessor or invoker) fails when it runs.
    for (name, c) in &classes {
        if off.contains(name) {
            continue;
        }
        for u in labs::uses(c)? {
            let target = match &u.target {
                labs::Ref::Class(n) => n,
                labs::Ref::Member(m) => &m.owner,
            };
            if off.contains(target) {
                let location = if u.location.is_empty() { simple(name) } else { format!("{}.{}", simple(name), u.location) };
                let what = format!("mixin {} (turned off)", simple(target));
                if !report.entries.iter().any(|e| e.what == what && e.location == location) {
                    report.entries.push(Entry { outcome: Outcome::Unresolved, what, location, versions: BTreeSet::from([index.label.clone()]) });
                }
            }
        }
    }
    for config in &configs {
        let mut json = config.json.clone();
        let mut changed = false;
        for key in ["mixins", "client", "server"] {
            if let Some(list) = json.get_mut(key).and_then(|l| l.as_array_mut()) {
                let before = list.len();
                list.retain(|m| {
                    let listed = m.as_str().unwrap_or_default();
                    !config.mixins.iter().any(|(k, name, internal)| k == key && name == listed && off.contains(internal))
                });
                changed |= list.len() != before;
            }
        }
        if let Some(l) = json.get("compatibilityLevel").and_then(|l| l.as_str()) {
            let wanted: u32 = l.trim_start_matches("JAVA_").parse().unwrap_or(0);
            if wanted > settings.java {
                json["compatibilityLevel"] = Value::String(level(settings.java));
                changed = true;
            }
        }
        if changed {
            files.insert(config.path.clone(), (serde_json::to_string_pretty(&json)? + "\n").into_bytes());
        }
    }
    let (new_meta, changes) = rewrite_mod_json(&meta, &settings.minecraft, settings.java);
    if !changes.is_empty() {
        report.notes.push(format!("fabric.mod.json: {}.", changes.join(", ")));
    }
    files.insert("fabric.mod.json".into(), (serde_json::to_string_pretty(&new_meta)? + "\n").into_bytes());
    report.notes.retain(|n| !n.starts_with("The Java 8 runtime library"));
    if !index.has_jdk {
        report.notes.push(format!("No JDK newer than Java {} was found to read its classes from, so calls into Java itself were not checked.", settings.java));
    }
    files.insert(labs::REPORT_ENTRY.into(), report.markdown().into_bytes());
    Ok((replace_entries(&out, &files)?, report))
}

/// Download what the older version has and carry the jar to it.
pub fn run(jar: &[u8], jar_name: &str, settings: &Settings, env: &dyn Fn(&str) -> Option<String>, say: &dyn Fn(&str)) -> Result<(Vec<u8>, Report)> {
    let index = index_for(&settings.minecraft, settings.fabric_api.as_deref(), settings.java, env, say)?;
    backport(jar, jar_name, &index, settings)
}

/// Where the report of a jar goes next to it.
pub fn report_path(out: &Path, stem: &str) -> PathBuf {
    out.join(format!("{stem}.labs.md"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn class_with(name: &str, super_name: &str, build: impl FnOnce(&mut classfile::Builder)) -> ClassFile {
        let mut b = classfile::Builder::new(name, super_name).unwrap();
        build(&mut b);
        ClassFile::parse(&b.class.write()).unwrap()
    }

    /// An annotation attribute with one element of class or string values.
    fn annotate(c: &mut ClassFile, on_class: bool, type_desc: &str, element: &str, class_values: &[&str], string_values: &[&str]) {
        let attr = c.add_utf8("RuntimeInvisibleAnnotations").unwrap();
        let t = c.add_utf8(type_desc).unwrap();
        let mut data = vec![0, 1];
        data.extend(t.to_be_bytes());
        if element.is_empty() {
            data.extend(0u16.to_be_bytes());
        } else {
            data.extend(1u16.to_be_bytes());
            let e = c.add_utf8(element).unwrap();
            data.extend(e.to_be_bytes());
            data.push(b'[');
            data.extend(((class_values.len() + string_values.len()) as u16).to_be_bytes());
            for v in class_values {
                let i = c.add_utf8(v).unwrap();
                data.push(b'c');
                data.extend(i.to_be_bytes());
            }
            for v in string_values {
                let i = c.add_utf8(v).unwrap();
                data.push(b's');
                data.extend(i.to_be_bytes());
            }
        }
        let a = classfile::Attribute { name: attr, data };
        if on_class { c.attributes.push(a) } else { c.methods[0].attributes.push(a) }
    }

    fn jar(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in files {
            w.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn tiny_mappings_rename_classes_members_and_descriptors() {
        let text = "tiny\t2\t0\tofficial\tintermediary\nc\tabc\tnet/minecraft/class_1\n\tm\t(Labc;)V\ta\tmethod_5\n\tf\tI\tb\tfield_7\nc\tnet/minecraft/server/Main\tnet/minecraft/server/Main\n";
        let m = parse_tiny(text).unwrap();
        assert_eq!(m.class("abc"), "net/minecraft/class_1");
        assert_eq!(m.class("com/google/Foo"), "com/google/Foo");
        assert_eq!(m.desc("(Labc;ILjava/lang/String;)[Labc;"), "(Lnet/minecraft/class_1;ILjava/lang/String;)[Lnet/minecraft/class_1;");
        assert_eq!(m.methods[&("abc".into(), "a".into(), "(Labc;)V".into())], "method_5");
        let v1 = parse_tiny("v1\tofficial\tintermediary\nCLASS\tabc\tnet/minecraft/class_1\nMETHOD\tabc\t()V\ta\tmethod_5\n").unwrap();
        assert_eq!(v1.class("abc"), "net/minecraft/class_1");
        assert_eq!(v1.methods.len(), 1);
    }

    #[test]
    fn refmap_targets() {
        assert_eq!(parse_target("net/minecraft/class_1"), Target::Class("net/minecraft/class_1".into()));
        assert_eq!(
            parse_target("Lnet/minecraft/class_1;method_5(I)V"),
            Target::Member { owner: Some("net/minecraft/class_1".into()), name: "method_5".into(), desc: Some("(I)V".into()), method: true }
        );
        assert_eq!(
            parse_target("Lnet/minecraft/class_1;field_7:I"),
            Target::Member { owner: Some("net/minecraft/class_1".into()), name: "field_7".into(), desc: Some("I".into()), method: false }
        );
        assert_eq!(parse_target("method_5*"), Target::Member { owner: None, name: "method_5".into(), desc: None, method: true });
    }

    #[test]
    fn fabric_mod_json_follows_the_old_version() {
        let meta: Value = serde_json::json!({"id": "x", "depends": {"fabricloader": ">=0.15", "minecraft": "~1.21", "java": ">=21", "fabric-api": ">=0.100"}});
        let (new, changes) = rewrite_mod_json(&meta, "1.20.4", 17);
        assert_eq!(new["depends"]["minecraft"], "1.20.4");
        assert_eq!(new["depends"]["java"], ">=17");
        assert_eq!(new["depends"]["fabric-api"], "*");
        assert_eq!(new["depends"]["fabricloader"], ">=0.15");
        assert_eq!(changes.len(), 3);
    }

    /// A mod built for a newer version: Identifier.of gets a shim, a missing method is reported, the
    /// mixin into a missing method is turned off, the other stays, and class files go to Java 17.
    #[test]
    fn carries_a_mod_to_an_older_version() {
        // The older version: Identifier with its constructors but no of(), and a class with method_1.
        let mut index = Index::new("1.20.4");
        index.checked = CHECKED.iter().map(|s| s.to_string()).collect();
        let mut identifier = class_with("net/minecraft/class_2960", "java/lang/Object", |b| {
            b.method("method_12832", "()Ljava/lang/String;", 1, 0, &[0x01, 0xb0], &[]).unwrap();
        });
        for desc in ["(Ljava/lang/String;Ljava/lang/String;)V", "(Ljava/lang/String;)V"] {
            let n = identifier.add_utf8("<init>").unwrap();
            let d = identifier.add_utf8(desc).unwrap();
            identifier.methods.push(classfile::Member { access: 1, name: n, desc: d, attributes: vec![] });
        }
        index.classes.insert("net/minecraft/class_2960".into(), ClassInfo::of(&identifier));
        let server = class_with("net/minecraft/class_3218", "java/lang/Object", |b| {
            b.method("method_1", "()V", 0, 0, &[0xb1], &[]).unwrap();
        });
        index.classes.insert("net/minecraft/class_3218".into(), ClassInfo::of(&server));

        // The mod.
        let mut main = class_with("com/example/Mod", "java/lang/Object", |b| {
            let of = b.class.add_member_ref(classfile::METHODREF, "net/minecraft/class_2960", "method_60655", "(Ljava/lang/String;Ljava/lang/String;)Lnet/minecraft/class_2960;").unwrap();
            let gone = b.class.add_member_ref(classfile::METHODREF, "net/minecraft/class_3218", "method_99", "()V").unwrap();
            let s = b.class.add_string("a").unwrap();
            let mut code = vec![classfile::LDC_W];
            code.extend(s.to_be_bytes());
            code.push(classfile::LDC_W);
            code.extend(s.to_be_bytes());
            code.push(classfile::INVOKESTATIC);
            code.extend(of.to_be_bytes());
            code.push(0x57);
            code.push(classfile::INVOKESTATIC);
            code.extend(gone.to_be_bytes());
            code.push(0xb1);
            b.method("init", "()V", 2, 0, &code, &[]).unwrap();
        });
        main.major = 65;
        let mut good = class_with("com/example/mixin/GoodMixin", "java/lang/Object", |b| {
            b.method("onTick", "()V", 0, 0, &[0xb1], &[]).unwrap();
        });
        annotate(&mut good, true, MIXIN, "value", &["Lnet/minecraft/class_3218;"], &[]);
        good.major = 65;
        let mut bad = class_with("com/example/mixin/BadMixin", "java/lang/Object", |b| {
            b.method("onOf", "()V", 0, 0, &[0xb1], &[]).unwrap();
        });
        annotate(&mut bad, true, MIXIN, "value", &["Lnet/minecraft/class_2960;"], &[]);
        bad.major = 65;
        let meta = serde_json::json!({
            "schemaVersion": 1, "id": "example", "version": "1.0",
            "entrypoints": {"main": ["com.example.Mod"]},
            "mixins": ["example.mixins.json"],
            "depends": {"minecraft": "~1.21", "java": ">=21"}
        });
        let config = serde_json::json!({"package": "com.example.mixin", "compatibilityLevel": "JAVA_21", "mixins": ["GoodMixin", "BadMixin"], "refmap": "example-refmap.json"});
        let refmap = serde_json::json!({"mappings": {
            "com/example/mixin/GoodMixin": {"tick": "Lnet/minecraft/class_3218;method_1()V"},
            "com/example/mixin/BadMixin": {"of": "Lnet/minecraft/class_2960;method_60655(Ljava/lang/String;Ljava/lang/String;)Lnet/minecraft/class_2960;"}
        }});
        let mod_jar = jar(&[
            ("fabric.mod.json", serde_json::to_vec(&meta).unwrap()),
            ("example.mixins.json", serde_json::to_vec(&config).unwrap()),
            ("example-refmap.json", serde_json::to_vec(&refmap).unwrap()),
            ("com/example/Mod.class", main.write()),
            ("com/example/mixin/GoodMixin.class", good.write()),
            ("com/example/mixin/BadMixin.class", bad.write()),
        ]);

        let settings = Settings { minecraft: "1.20.4".into(), fabric_api: None, java: 17 };
        let (out, report) = backport(&mod_jar, "example.jar", &index, &settings).unwrap();
        assert_eq!(report.count(Outcome::Shimmed), 1, "{}", report.markdown());
        assert_eq!(report.count(Outcome::TurnedOff), 1, "{}", report.markdown());
        assert!(report.entries.iter().any(|e| e.outcome == Outcome::Unresolved && e.what.contains("method_99")), "{}", report.markdown());
        assert!(report.too_new.is_empty());

        let new_meta: Value = serde_json::from_slice(&crate::jars::read_entry(&out, "fabric.mod.json").unwrap()).unwrap();
        assert_eq!(new_meta["depends"]["minecraft"], "1.20.4");
        assert_eq!(new_meta["depends"]["java"], ">=17");
        let new_config: Value = serde_json::from_slice(&crate::jars::read_entry(&out, "example.mixins.json").unwrap()).unwrap();
        assert_eq!(new_config["mixins"], serde_json::json!(["GoodMixin"]));
        assert_eq!(new_config["compatibilityLevel"], "JAVA_17");
        let main_out = ClassFile::parse(&crate::jars::read_entry(&out, "com/example/Mod.class").unwrap()).unwrap();
        assert_eq!(main_out.major, 61);
        // The call to Identifier.of now goes to the shim in the mod's own package.
        let shim = ClassFile::parse(&crate::jars::read_entry(&out, "com/example/shims/net/minecraft/class_2960.class").unwrap()).unwrap();
        assert_eq!(shim.methods.len(), 3);
        assert!(crate::jars::read_entry(&out, labs::REPORT_ENTRY).is_ok());
    }
}
