// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! Labs: carrying a plugin jar back to Minecraft versions older than the API it was built against.
//!
//! The jar's bytecode is compared with the server API of each older version. Every class, field and
//! method it uses that the old API lacks is then handled in one of these ways, best first:
//!
//! 1. **Shim**: the call goes to a static method bundled into the jar that does the same job with the
//!    old API (`getItemInMainHand()` becomes `getItemInHand()`). VersionLoom brings shims for common
//!    calls; a project can add its own in Java.
//! 2. **By name**: an enum constant that is missing (often renamed in 1.13) is looked up by name when
//!    it is read, and is null where that name does not exist.
//! 3. **Turned off**: an event handler whose event does not exist yet is taken out, so the rest of its
//!    listener still registers. That feature is lost on those versions, and the report says so.
//! 4. **Not resolved**: everything else. It only fails if that code actually runs, so a call behind a
//!    version check is fine; the report lists each one with where it is.
//!
//! References inside a `try` that catches the linkage error they would throw are already guarded by
//! the code itself (javac does this for switches on enums) and are left alone.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use crate::classfile::{self, ClassFile, Code, MemberRef};
use crate::{fail, Result};

// ----------------------------------------------------------------------------- the API index

#[derive(Debug, Clone, Default)]
pub struct ClassInfo {
    pub access: u16,
    pub super_name: Option<String>,
    pub interfaces: Vec<String>,
    pub fields: HashSet<(String, String)>,
    pub methods: HashSet<(String, String)>,
}

impl ClassInfo {
    pub fn of(c: &ClassFile) -> ClassInfo {
        ClassInfo {
            access: c.access,
            super_name: c.super_name(),
            interfaces: c.interface_names(),
            fields: c.fields.iter().map(|m| (c.member_name(m), c.member_desc(m))).collect(),
            methods: c.methods.iter().map(|m| (c.member_name(m), c.member_desc(m))).collect(),
        }
    }
}

/// Every class a server offers plugins for one Minecraft version: its API, the libraries the API
/// depends on and, when it can be found, the Java runtime library.
#[derive(Debug, Default, Clone)]
pub struct Index {
    pub label: String,
    pub classes: HashMap<String, ClassInfo>,
    /// The Java runtime's own classes (rt.jar of Java 8), shared by every version
    pub jdk: Option<std::sync::Arc<HashMap<String, ClassInfo>>>,
    pub has_jdk: bool,
    /// When not empty, only classes in these packages (and Java's own) are judged; a class elsewhere
    /// that the index does not have counts as there (a library the index does not cover)
    pub checked: Vec<String>,
}

/// Classes of the Java platform. Without the runtime library they are taken to exist.
pub fn is_jdk(name: &str) -> bool {
    ["java/", "javax/", "jdk/", "sun/", "com/sun/", "org/w3c/", "org/xml/", "org/ietf/", "org/omg/"].iter().any(|p| name.starts_with(p))
}

/// Read every class file of a jar. Multi-release copies under META-INF/versions are skipped.
pub fn jar_classes(data: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(data))?;
    let mut out = Vec::new();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i)?;
        let name = file.name().to_string();
        if !name.ends_with(".class") || name.starts_with("META-INF/") || name.ends_with("module-info.class") {
            continue;
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        out.push((name, bytes));
    }
    Ok(out)
}

impl Index {
    pub fn new(label: &str) -> Index {
        Index { label: label.into(), ..Default::default() }
    }

    pub fn add_jar(&mut self, data: &[u8]) -> Result<usize> {
        let mut n = 0;
        for (_, bytes) in jar_classes(data)? {
            // A class that does not parse is skipped: the index only has to be good enough to look up names.
            if let Ok(c) = ClassFile::parse(&bytes) {
                self.classes.entry(c.name()).or_insert_with(|| ClassInfo::of(&c));
                n += 1;
            }
        }
        Ok(n)
    }

    pub fn set_jdk(&mut self, jdk: std::sync::Arc<HashMap<String, ClassInfo>>) {
        self.jdk = Some(jdk);
        self.has_jdk = true;
    }

    /// Is a class outside what this index covers?
    pub fn uncovered(&self, name: &str) -> bool {
        if is_jdk(name) {
            return !self.has_jdk;
        }
        !self.checked.is_empty() && !self.checked.iter().any(|p| name.starts_with(p.as_str()))
    }
}

/// Is something there on one version, as far as the index can tell?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lookup {
    Found,
    Missing,
    /// The answer depends on a class the index does not cover (the Java runtime without its library)
    Unknown,
}

/// The plugin's own classes on top of one version's index.
pub struct View<'a> {
    pub index: &'a Index,
    pub own: &'a HashMap<String, ClassInfo>,
}

impl<'a> View<'a> {
    pub fn get_info(&self, name: &str) -> Option<&ClassInfo> {
        self.get(name)
    }

    fn get(&self, name: &str) -> Option<&ClassInfo> {
        self.own.get(name).or_else(|| self.index.classes.get(name)).or_else(|| self.index.jdk.as_ref().and_then(|j| j.get(name)))
    }

    pub fn class(&self, name: &str) -> Lookup {
        if name.starts_with('[') || self.get(name).is_some() {
            Lookup::Found
        } else if self.index.uncovered(name) {
            Lookup::Unknown
        } else {
            Lookup::Missing
        }
    }

    /// The types `name` is: itself, its superclasses and interfaces, nearest first. Stops at classes
    /// the view does not know.
    pub fn supertypes(&self, name: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut queue = std::collections::VecDeque::from([name.to_string()]);
        let mut seen = HashSet::new();
        while let Some(n) = queue.pop_front() {
            if !seen.insert(n.clone()) {
                continue;
            }
            out.push(n.clone());
            if let Some(info) = self.get(&n) {
                if let Some(s) = &info.super_name {
                    queue.push_back(s.clone());
                }
                queue.extend(info.interfaces.iter().cloned());
            }
        }
        out
    }

    /// Find a field or method the way the JVM resolves it: in the class, its interfaces and its
    /// superclasses. Constructors only in the class itself.
    pub fn member(&self, r: &MemberRef) -> Lookup {
        if r.owner.starts_with('[') {
            return Lookup::Found;
        }
        let polymorphic = r.owner == "java/lang/invoke/MethodHandle" || r.owner == "java/lang/invoke/VarHandle";
        let mut unknown = false;
        for (i, n) in self.supertypes(&r.owner).iter().enumerate() {
            let Some(info) = self.get(n) else {
                if is_jdk(n) && !self.index.has_jdk {
                    // Without the runtime library: a Java class itself cannot be judged, and what classes
                    // inherit from java.lang (name(), equals() and so on) counts as there.
                    if i == 0 || is_object_member(r) {
                        unknown = true;
                    }
                } else if i > 0 || self.index.uncovered(n) {
                    unknown = true;
                }
                continue;
            };
            let found = if r.is_method() {
                if polymorphic {
                    info.methods.iter().any(|(name, _)| *name == r.name)
                } else {
                    info.methods.contains(&(r.name.clone(), r.desc.clone()))
                }
            } else {
                info.fields.contains(&(r.name.clone(), r.desc.clone()))
            };
            if found {
                return Lookup::Found;
            }
            if r.name == "<init>" {
                break;
            }
        }
        if unknown {
            Lookup::Unknown
        } else {
            Lookup::Missing
        }
    }
}

/// Members every class or enum has from java.lang: only used when the runtime library is not indexed.
fn is_object_member(r: &MemberRef) -> bool {
    matches!(
        r.name.as_str(),
        "equals" | "hashCode" | "toString" | "getClass" | "notify" | "notifyAll" | "wait" | "clone" | "finalize" | "name" | "ordinal"
            | "compareTo" | "getDeclaringClass" | "valueOf" | "values"
    )
}

// ----------------------------------------------------------------------------- what a jar uses

/// Where in a class something is used.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Site {
    /// An instruction in a method's code: (method index, offset in the code, opcode)
    Code { method: usize, offset: usize, opcode: u8 },
    /// A method handle argument of a bootstrap method (a method reference like `Player::getLocale`):
    /// the position of its index in the BootstrapMethods attribute, and the handle's kind
    Handle { at: usize, kind: u8 },
    /// The superclass or an interface
    Header,
    /// The descriptor of a declared field or method
    Signature { method: Option<usize> },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Ref {
    Class(String),
    Member(MemberRef),
}

impl std::fmt::Display for Ref {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Ref::Class(c) => f.write_str(&classfile::dotted(c)),
            Ref::Member(m) => write!(f, "{m}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Use {
    pub class: String,
    /// The method it is in, `name(params)`, or empty for the class itself
    pub location: String,
    pub site: Site,
    pub target: Ref,
    /// Inside a try that catches the error this would throw
    pub guarded: bool,
}

const GUARDS: [&str; 7] = [
    "java/lang/NoSuchFieldError",
    "java/lang/NoSuchMethodError",
    "java/lang/NoClassDefFoundError",
    "java/lang/IncompatibleClassChangeError",
    "java/lang/LinkageError",
    "java/lang/Error",
    "java/lang/Throwable",
];

/// Everything one class uses that could be missing on an older version.
pub fn uses(c: &ClassFile) -> Result<Vec<Use>> {
    let mut out = Vec::new();
    let me = c.name();
    let mut push = |location: String, site: Site, target: Ref, guarded: bool| {
        let (Ref::Class(n) | Ref::Member(MemberRef { owner: n, .. })) = &target;
        if *n == me {
            return;
        }
        out.push(Use { class: me.clone(), location, site, target, guarded });
    };
    for n in c.super_name().into_iter().chain(c.interface_names()) {
        push(String::new(), Site::Header, Ref::Class(n), false);
    }
    for (mi, m) in c.methods.iter().enumerate() {
        let location = format!("{}{}", c.member_name(m), classfile::pretty_params(&c.member_desc(m)));
        for n in classfile::descriptor_classes(&c.member_desc(m)) {
            push(location.clone(), Site::Signature { method: Some(mi) }, Ref::Class(n), false);
        }
        let Some(ai) = c.attribute(&m.attributes, "Code") else { continue };
        let code = Code::parse(&m.attributes[ai].data)?;
        let guard_ranges: Vec<(usize, usize)> = code
            .handlers
            .iter()
            .filter(|h| h.3 != 0 && GUARDS.contains(&c.class_name(h.3).as_str()))
            .map(|h| (h.0 as usize, h.1 as usize))
            .collect();
        let bytecode = code.bytecode();
        for (pc, op, _) in code.instructions()? {
            let guarded = guard_ranges.iter().any(|(s, e)| pc >= *s && pc < *e);
            let index = || classfile::u2_at(bytecode, pc + 1);
            let site = Site::Code { method: mi, offset: pc, opcode: op };
            match op {
                classfile::GETSTATIC..=classfile::INVOKEINTERFACE => {
                    if let Some(r) = c.member_ref(index()) {
                        push(location.clone(), site, Ref::Member(r), guarded);
                    }
                }
                classfile::NEW | classfile::ANEWARRAY | classfile::CHECKCAST | classfile::INSTANCEOF | classfile::MULTIANEWARRAY => {
                    if let Some(n) = classfile::class_of(&c.class_name(index())) {
                        push(location.clone(), site, Ref::Class(n), guarded);
                    }
                }
                classfile::LDC | classfile::LDC_W => {
                    let i = if op == classfile::LDC { bytecode[pc + 1] as u16 } else { index() };
                    if c.tag(i) == classfile::CLASS {
                        if let Some(n) = classfile::class_of(&c.class_name(i)) {
                            push(location.clone(), site, Ref::Class(n), guarded);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    for f in &c.fields {
        for n in classfile::descriptor_classes(&c.member_desc(f)) {
            push(c.member_name(f), Site::Signature { method: None }, Ref::Class(n), false);
        }
    }
    if let Some(ai) = c.attribute(&c.attributes, "BootstrapMethods") {
        let data = &c.attributes[ai].data;
        let mut at = 2;
        for _ in 0..classfile::u2_at(data, 0) {
            let nargs = classfile::u2_at(data, at + 2) as usize;
            for a in 0..nargs {
                let pos = at + 4 + a * 2;
                if let Some((kind, _, r)) = c.method_handle(classfile::u2_at(data, pos)) {
                    push(String::new(), Site::Handle { at: pos, kind }, Ref::Member(r), false);
                }
            }
            at += 4 + nargs * 2;
        }
    }
    Ok(out)
}

/// The types of the annotations on a member or class (RuntimeVisibleAnnotations only).
pub fn annotations(c: &ClassFile, attributes: &[classfile::Attribute]) -> Vec<String> {
    let Some(ai) = c.attribute(attributes, "RuntimeVisibleAnnotations") else { return vec![] };
    let data = &attributes[ai].data;
    let mut out = Vec::new();
    let mut at = 2;
    for _ in 0..classfile::u2_at(data, 0) {
        out.push(c.utf8(classfile::u2_at(data, at)));
        match skip_annotation(data, at) {
            Some(next) => at = next,
            None => break,
        }
    }
    out
}

fn skip_annotation(data: &[u8], at: usize) -> Option<usize> {
    let pairs = *data.get(at + 3)? as usize | ((*data.get(at + 2)? as usize) << 8);
    let mut at = at + 4;
    for _ in 0..pairs {
        at = skip_element(data, at + 2)?;
    }
    Some(at)
}

fn skip_element(data: &[u8], at: usize) -> Option<usize> {
    match *data.get(at)? {
        b'B' | b'C' | b'D' | b'F' | b'I' | b'J' | b'S' | b'Z' | b's' | b'c' => Some(at + 3),
        b'e' => Some(at + 5),
        b'@' => skip_annotation(data, at + 1),
        b'[' => {
            let n = ((*data.get(at + 1)? as usize) << 8) | *data.get(at + 2)? as usize;
            let mut p = at + 3;
            for _ in 0..n {
                p = skip_element(data, p)?;
            }
            Some(p)
        }
        _ => None,
    }
}

// ----------------------------------------------------------------------------- shims

pub const SHIM_PACKAGE: &str = "versionloom/shims/";

/// The shim classes a jar gets, keyed by their name before they are moved into the plugin's package.
#[derive(Debug, Default, Clone)]
pub struct Shims {
    pub classes: BTreeMap<String, Vec<u8>>,
    /// (shim class, method name, descriptor)
    methods: HashSet<(String, String, String)>,
}

impl Shims {
    pub fn add(&mut self, bytes: Vec<u8>) -> Result<()> {
        let c = ClassFile::parse(&bytes)?;
        let name = c.name();
        if !name.starts_with(SHIM_PACKAGE) {
            return Err(fail!("shim class {} is not in package {}", classfile::dotted(&name), classfile::dotted(SHIM_PACKAGE.trim_end_matches('/'))));
        }
        for m in &c.methods {
            if m.access & classfile::ACC_STATIC != 0 {
                self.methods.insert((name.clone(), c.member_name(m), c.member_desc(m)));
            }
        }
        self.classes.insert(name, bytes);
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.methods.len()
    }

    pub fn is_empty(&self) -> bool {
        self.methods.is_empty()
    }

    /// The shim for a use, as (shim class, method, descriptor) before relocation. `instance` is true
    /// when the receiver is on the stack (getfield, invokevirtual, invokeinterface).
    pub fn find(&self, r: &MemberRef, instance: bool, write: bool, supertypes: &[String]) -> Option<(String, String, String)> {
        for owner in supertypes {
            let class = format!("{SHIM_PACKAGE}{owner}");
            let (name, desc) = if r.is_method() {
                let desc = if instance { format!("(L{owner};{}", &r.desc[1..]) } else { r.desc.clone() };
                (r.name.clone(), desc)
            } else if write {
                let desc = if instance { format!("(L{owner};{})V", r.desc) } else { format!("({})V", r.desc) };
                (format!("set${}", r.name), desc)
            } else {
                let desc = if instance { format!("(L{owner};){}", r.desc) } else { format!("(){}", r.desc) };
                (format!("get${}", r.name), desc)
            };
            if self.methods.contains(&(class.clone(), name.clone(), desc.clone())) {
                return Some((class, name, desc));
            }
            if !instance {
                break;
            }
        }
        None
    }
}

/// Move a class from versionloom/shims/ to `base`: every name in its constant pool that starts with
/// the shim package (also inside descriptors) is rewritten.
pub fn relocate(bytes: &[u8], base: &str) -> Result<Vec<u8>> {
    let mut c = ClassFile::parse(bytes)?;
    for entry in c.pool.iter_mut() {
        if entry.tag != classfile::UTF8 {
            continue;
        }
        let text = String::from_utf8_lossy(&entry.data[2..]).into_owned();
        if text.contains(SHIM_PACKAGE) {
            let moved = text.replace(SHIM_PACKAGE, base);
            let mut d = (moved.len() as u16).to_be_bytes().to_vec();
            d.extend(moved.as_bytes());
            entry.data = d;
        }
    }
    Ok(c.write())
}

// ----------------------------------------------------------------------------- the backport

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Outcome {
    Shimmed,
    ByName,
    TurnedOff,
    Guarded,
    Unresolved,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub outcome: Outcome,
    pub what: String,
    pub location: String,
    /// The versions it is missing on
    pub versions: BTreeSet<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Report {
    pub jar: String,
    pub checked: Vec<String>,
    pub entries: Vec<Entry>,
    pub notes: Vec<String>,
    /// Class files newer than the Java the old servers run
    pub too_new: Vec<String>,
}

impl Report {
    pub fn count(&self, o: Outcome) -> usize {
        self.entries.iter().filter(|e| e.outcome == o).count()
    }

    /// Nothing is left that would fail if it ran.
    pub fn clean(&self) -> bool {
        self.count(Outcome::Unresolved) == 0 && self.too_new.is_empty()
    }

    /// One line for logs and release notes.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        for (o, word) in [
            (Outcome::Shimmed, "redirected to a shim"),
            (Outcome::ByName, "looked up by name"),
            (Outcome::TurnedOff, "turned off"),
            (Outcome::Unresolved, "not resolved"),
        ] {
            let n = self.count(o);
            if n > 0 {
                parts.push(format!("{n} {word}"));
            }
        }
        if !self.too_new.is_empty() {
            parts.push(format!("{} classes too new for the old Java", self.too_new.len()));
        }
        if parts.is_empty() {
            "nothing missing".into()
        } else {
            parts.join(", ")
        }
    }

    pub fn markdown(&self) -> String {
        let mut out = format!("# Labs report: {}\n\nChecked against {}.\n\n", self.jar, self.checked.join(", "));
        out.push_str(&format!("**{}**\n", self.summary()));
        for note in &self.notes {
            out.push_str(&format!("\n> {note}\n"));
        }
        let sections = [
            (Outcome::TurnedOff, "Turned off", "These event handlers or mixins are taken out because what they hook into does not exist yet. The feature they belong to does not work on these versions."),
            (Outcome::Unresolved, "Not resolved", "Missing on the versions shown. Each one fails only if that code runs, so a call behind a version check is fine."),
            (Outcome::ByName, "Looked up by name", "Missing enum constants, read by name when used: null on versions where the name is different."),
            (Outcome::Shimmed, "Redirected to a shim", "Calls that go to a bundled method doing the same job with the old API."),
            (Outcome::Guarded, "Already guarded", "Inside a try that catches the error they would throw, so the code handles it itself."),
        ];
        for (o, title, text) in sections {
            let mut rows: Vec<&Entry> = self.entries.iter().filter(|e| e.outcome == o).collect();
            if rows.is_empty() {
                continue;
            }
            rows.sort_by(|a, b| (&a.what, &a.location).cmp(&(&b.what, &b.location)));
            out.push_str(&format!("\n## {title}\n\n{text}\n\n| What | Where | Missing on |\n|:--|:--|:--|\n"));
            for e in rows {
                out.push_str(&format!("| `{}` | {} | {} |\n", e.what, e.location, e.versions.iter().cloned().collect::<Vec<_>>().join(", ")));
            }
        }
        if !self.too_new.is_empty() {
            out.push_str("\n## Built for a newer Java\n\nThese classes need a newer Java than the old servers run. Build them with `options.release = 8`.\n\n");
            for c in &self.too_new {
                out.push_str(&format!("- `{c}`\n"));
            }
        }
        out
    }
}

/// The Java version each class file major version stands for.
pub fn java_of_major(major: u16) -> u32 {
    (major as u32).saturating_sub(44)
}

pub struct Options<'a> {
    /// One index per Minecraft version to check, oldest first
    pub indexes: &'a [Index],
    pub shims: &'a Shims,
    /// The newest Java the old servers run (8 for Minecraft before 1.17)
    pub java: u32,
    /// Package the shims and generated classes are moved to, with a trailing slash
    pub base: String,
    pub jar_name: String,
    /// Missing enum constants are looked up by name (Bukkit's enums keep their names; obfuscated ones do not)
    pub enum_by_name: bool,
    /// Classes left out of the check (mixins that are turned off)
    pub skip: HashSet<String>,
    /// Lower class files newer than this Java to it, instead of only reporting them
    pub lower_to: Option<u32>,
}

const LISTENER: &str = "org/bukkit/event/Listener";
const EVENT_HANDLER: &str = "Lorg/bukkit/event/EventHandler;";

/// The package of a jar's main class from plugin.yml (or paper-plugin.yml), as an internal prefix
/// with a trailing slash; else the package of its first class.
pub fn base_package(jar: &[u8], classes: &[(String, Vec<u8>)]) -> String {
    for file in ["plugin.yml", "paper-plugin.yml", "bungee.yml"] {
        if let Ok(text) = crate::jars::read_entry(jar, file) {
            let text = String::from_utf8_lossy(&text);
            if let Some(line) = text.lines().find(|l| l.trim_start().starts_with("main:")) {
                let main = line.trim_start().trim_start_matches("main:").trim().trim_matches(|c| c == '"' || c == '\'');
                if let Some((pkg, _)) = main.rsplit_once('.') {
                    return format!("{}/shims/", pkg.replace('.', "/"));
                }
            }
        }
    }
    classes
        .iter()
        .filter_map(|(n, _)| n.rsplit_once('/').map(|(p, _)| p.to_string()))
        .min()
        .map(|p| format!("{p}/shims/"))
        .unwrap_or_else(|| "versionloom/backport/".into())
}

struct Missing {
    versions: BTreeSet<String>,
}

/// Rewrite a jar for older versions. Returns the new jar and its report.
pub fn backport(jar: &[u8], options: &Options) -> Result<(Vec<u8>, Report)> {
    let entries = jar_classes(jar)?;
    let mut classes: BTreeMap<String, ClassFile> = BTreeMap::new();
    let mut paths: HashMap<String, String> = HashMap::new();
    for (path, bytes) in &entries {
        let c = ClassFile::parse(bytes).map_err(|e| fail!("{path}: {e}"))?;
        paths.insert(c.name(), path.clone());
        classes.insert(c.name(), c);
    }
    let own: HashMap<String, ClassInfo> = classes.iter().map(|(n, c)| (n.clone(), ClassInfo::of(c))).collect();
    let base = options.base.clone();
    let mut report = Report {
        jar: options.jar_name.clone(),
        checked: options.indexes.iter().map(|i| i.label.clone()).collect(),
        ..Default::default()
    };
    if options.indexes.iter().any(|i| !i.has_jdk) {
        report.notes.push("The Java 8 runtime library was not found, so calls into Java's own classes were not checked.".into());
    }
    let mut lowered: BTreeSet<String> = BTreeSet::new();
    for (name, c) in classes.iter_mut() {
        let java = java_of_major(c.major);
        if java <= options.java {
            continue;
        }
        // Lowering the class file version is safe when the code uses nothing the older Java lacks, which
        // the check below reports. Before Java 11, private access between nested classes needs bridges
        // that newer compilers no longer write.
        let nest = c.attribute(&c.attributes, "NestHost").is_some() || c.attribute(&c.attributes, "NestMembers").is_some();
        match options.lower_to {
            Some(to) if !(to < 11 && nest) => {
                c.major = 44 + to as u16;
                c.minor = 0;
                lowered.insert(name.clone());
            }
            _ => report.too_new.push(format!("{} (Java {java})", classfile::dotted(name))),
        }
    }
    if !lowered.is_empty() {
        report.notes.push(format!("{} class files were marked for Java {} instead of the newer Java they were built for.", lowered.len(), options.java));
    }

    // What is missing where.
    let views: Vec<View> = options.indexes.iter().map(|index| View { index, own: &own }).collect();
    let mut all_uses: Vec<Use> = Vec::new();
    for (name, c) in &classes {
        if !options.skip.contains(name) {
            all_uses.extend(uses(c)?);
        }
    }
    let missing_on = |target: &Ref| -> Missing {
        let mut versions = BTreeSet::new();
        for v in &views {
            let gone = match target {
                Ref::Class(n) => v.class(n) == Lookup::Missing,
                Ref::Member(m) => v.class(&m.owner) == Lookup::Missing || v.member(m) == Lookup::Missing,
            };
            if gone {
                versions.insert(v.index.label.clone());
            }
        }
        Missing { versions }
    };
    let mut cache: HashMap<Ref, BTreeSet<String>> = HashMap::new();
    let mut missing_for = |target: &Ref| -> BTreeSet<String> { cache.entry(target.clone()).or_insert_with(|| missing_on(target).versions).clone() };

    // Event handlers whose signature names a class that is missing somewhere are taken out, with the
    // lambdas that only they use. Other methods of a listener with such a signature would stop the whole
    // listener from registering; those stay as not resolved.
    let oldest = &views[0];
    let mut removed: HashSet<(String, usize)> = HashSet::new();
    let mut off_entries: Vec<Entry> = Vec::new();
    for (name, c) in &classes {
        let is_listener = views.iter().any(|v| v.supertypes(name).iter().any(|s| s == LISTENER));
        if !is_listener {
            continue;
        }
        for (mi, m) in c.methods.iter().enumerate() {
            let desc = c.member_desc(m);
            let mut gone = BTreeSet::new();
            let mut missing_classes = Vec::new();
            for n in classfile::descriptor_classes(&desc) {
                let v = missing_for(&Ref::Class(n.clone()));
                if !v.is_empty() {
                    missing_classes.push(n);
                    gone.extend(v);
                }
            }
            if gone.is_empty() || !annotations(c, &m.attributes).iter().any(|a| a == EVENT_HANDLER) {
                continue;
            }
            let method_name = c.member_name(m);
            let called = all_uses.iter().any(|u| matches!(&u.target, Ref::Member(r) if r.owner == *name && r.name == method_name && r.desc == desc));
            if called {
                continue;
            }
            removed.insert((name.clone(), mi));
            let lambda_prefix = format!("lambda${method_name}$");
            for (li, l) in c.methods.iter().enumerate() {
                if c.member_name(l).starts_with(&lambda_prefix) {
                    removed.insert((name.clone(), li));
                }
            }
            let event = missing_classes.iter().map(|n| n.rsplit('/').next().unwrap_or(n).to_string()).collect::<Vec<_>>().join(", ");
            off_entries.push(Entry {
                outcome: Outcome::TurnedOff,
                what: event,
                location: format!("{}.{}{}", simple(name), method_name, classfile::pretty_params(&desc)),
                versions: gone,
            });
        }
    }
    report.entries.extend(off_entries);

    // Decide every other use.
    struct Patch {
        class: String,
        site: Site,
        shim: (String, String, String),
    }
    let mut patches: Vec<Patch> = Vec::new();
    let mut enum_constants: BTreeSet<(String, String)> = BTreeSet::new();
    let mut used_shims: BTreeSet<String> = BTreeSet::new();
    let mut seen: HashSet<(Outcome, String, String)> = HashSet::new();
    let mut add = |report: &mut Report, outcome: Outcome, what: String, location: String, versions: BTreeSet<String>| {
        if let Some(e) = report.entries.iter_mut().find(|e| e.outcome == outcome && e.what == what && e.location == location) {
            e.versions.extend(versions);
        } else if seen.insert((outcome, what.clone(), location.clone())) {
            report.entries.push(Entry { outcome, what, location, versions });
        }
    };
    for u in &all_uses {
        let in_removed = match &u.site {
            Site::Code { method, .. } | Site::Signature { method: Some(method) } => removed.contains(&(u.class.clone(), *method)),
            _ => false,
        };
        if in_removed {
            continue;
        }
        let versions = missing_for(&u.target);
        if versions.is_empty() {
            continue;
        }
        let where_ = if matches!(u.site, Site::Handle { .. }) { format!("{} (method reference)", simple(&u.class)) } else if u.location.is_empty() { simple(&u.class) } else { format!("{}.{}", simple(&u.class), u.location) };
        // A missing owner class is the thing to report, not each of its members.
        let what = match &u.target {
            Ref::Member(m) if !missing_for(&Ref::Class(m.owner.clone())).is_empty() => classfile::dotted(&m.owner),
            t => t.to_string(),
        };
        if u.guarded {
            add(&mut report, Outcome::Guarded, what, where_, versions);
            continue;
        }
        let owner_missing = matches!(&u.target, Ref::Member(m) if !missing_for(&Ref::Class(m.owner.clone())).is_empty());
        let mut handled = false;
        if let (Ref::Member(r), false) = (&u.target, owner_missing) {
            let supertypes = oldest.supertypes(&r.owner);
            let (instance, write, rewritable) = match &u.site {
                Site::Code { opcode, .. } => match *opcode {
                    classfile::GETSTATIC => (false, false, true),
                    classfile::PUTSTATIC => (false, true, true),
                    classfile::GETFIELD => (true, false, true),
                    classfile::PUTFIELD => (true, true, true),
                    classfile::INVOKEVIRTUAL | classfile::INVOKEINTERFACE => (true, false, true),
                    classfile::INVOKESTATIC => (false, false, true),
                    _ => (false, false, false),
                },
                // invokeVirtual, invokeStatic, invokeInterface
                Site::Handle { kind, .. } => (*kind != 6, false, matches!(*kind, 5 | 6 | 9) && r.is_method()),
                _ => (false, false, false),
            };
            if rewritable {
                if let Some(shim) = options.shims.find(r, instance, write, &supertypes) {
                    used_shims.insert(shim.0.clone());
                    patches.push(Patch { class: u.class.clone(), site: u.site.clone(), shim });
                    add(&mut report, Outcome::Shimmed, what.clone(), where_.clone(), versions.clone());
                    handled = true;
                } else if let (Site::Code { opcode: classfile::GETSTATIC, .. }, true) = (&u.site, options.enum_by_name) {
                    let enum_owner = views.iter().any(|v| v.get(&r.owner).is_some_and(|i| i.access & classfile::ACC_ENUM != 0));
                    if enum_owner && r.desc == format!("L{};", r.owner) {
                        enum_constants.insert((r.owner.clone(), r.name.clone()));
                        let getter = enum_getter(&r.owner, &r.name);
                        patches.push(Patch {
                            class: u.class.clone(),
                            site: u.site.clone(),
                            shim: (format!("{SHIM_PACKAGE}Enums"), getter, format!("()L{};", r.owner)),
                        });
                        add(&mut report, Outcome::ByName, what.clone(), where_.clone(), versions.clone());
                        handled = true;
                    }
                }
            }
        }
        if !handled {
            add(&mut report, Outcome::Unresolved, what, where_, versions);
        }
    }

    // Uses that could not be judged because a type they go through is not in the API index. Saying so
    // keeps "nothing missing" honest.
    let mut unjudged = 0usize;
    let mut gaps: BTreeSet<String> = BTreeSet::new();
    let mut counted: HashSet<String> = HashSet::new();
    for u in &all_uses {
        let Ref::Member(m) = &u.target else { continue };
        for v in &views {
            if v.class(&m.owner) != Lookup::Found || v.member(m) != Lookup::Unknown {
                continue;
            }
            if counted.insert(u.target.to_string()) {
                unjudged += 1;
            }
            for (i, n) in v.supertypes(&m.owner).iter().enumerate() {
                if i > 0 && v.get(n).is_none() && !is_jdk(n) {
                    gaps.insert(classfile::dotted(n));
                }
            }
        }
    }
    if unjudged > 0 && !gaps.is_empty() {
        let names: Vec<String> = gaps.iter().take(5).cloned().collect();
        let more = if gaps.len() > 5 { format!(" and {} more", gaps.len() - 5) } else { String::new() };
        report.notes.push(format!(
            "{unjudged} calls could not be checked because these types they inherit from are not in the API: {}{more}.",
            names.join(", ")
        ));
    }

    // Patch the classes.
    let mut changed: BTreeSet<String> = lowered;
    for p in &patches {
        let c = classes.get_mut(&p.class).unwrap();
        let owner = p.shim.0.replacen(SHIM_PACKAGE, &base, 1);
        let target = c.add_member_ref(classfile::METHODREF, &owner, &p.shim.1, &p.shim.2)?;
        match p.site {
            Site::Code { method, offset, opcode } => {
                let ai = c.attribute(&c.methods[method].attributes, "Code").unwrap();
                let data = &mut c.methods[method].attributes[ai].data;
                let at = 8 + offset;
                data[at] = classfile::INVOKESTATIC;
                data[at + 1..at + 3].copy_from_slice(&target.to_be_bytes());
                if opcode == classfile::INVOKEINTERFACE {
                    data[at + 3] = classfile::NOP;
                    data[at + 4] = classfile::NOP;
                }
            }
            Site::Handle { at, .. } => {
                let handle = c.add_method_handle(6, target)?;
                let ai = c.attribute(&c.attributes, "BootstrapMethods").unwrap();
                c.attributes[ai].data[at..at + 2].copy_from_slice(&handle.to_be_bytes());
            }
            _ => {}
        }
        changed.insert(p.class.clone());
    }
    let mut by_class: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (class, mi) in &removed {
        by_class.entry(class.clone()).or_default().push(*mi);
    }
    for (class, mut list) in by_class {
        list.sort_unstable_by(|a, b| b.cmp(a));
        let c = classes.get_mut(&class).unwrap();
        for mi in list {
            c.methods.remove(mi);
        }
        changed.insert(class);
    }

    // Write the jar: changed classes, the shims it uses (with every other shim class they might call),
    // the enum lookups, and the report.
    let mut extra: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    if !used_shims.is_empty() {
        for (name, bytes) in &options.shims.classes {
            extra.insert(format!("{}{}.class", base, &name[SHIM_PACKAGE.len()..]), relocate(bytes, &base)?);
        }
    }
    if !enum_constants.is_empty() {
        extra.insert(format!("{base}Enums.class"), enum_class(&format!("{base}Enums"), &enum_constants)?);
    }
    report.notes.extend(
        (!patches.is_empty() || !removed.is_empty())
            .then(|| format!("Shims and lookups are bundled in {}.", classfile::dotted(base.trim_end_matches('/')))),
    );
    let report_text = report.markdown();
    let mut source = zip::ZipArchive::new(Cursor::new(jar))?;
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options_zip = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let changed_paths: HashMap<&str, &String> = changed.iter().map(|n| (paths[n].as_str(), n)).collect();
    for i in 0..source.len() {
        let file = source.by_index(i)?;
        let name = file.name().to_string();
        if name == REPORT_ENTRY || extra.contains_key(&name) {
            continue;
        }
        if let Some(class) = changed_paths.get(name.as_str()) {
            writer.start_file(name.as_str(), options_zip)?;
            writer.write_all(&classes[*class].write())?;
        } else {
            writer.raw_copy_file(file)?;
        }
    }
    for (name, bytes) in &extra {
        writer.start_file(name.as_str(), options_zip)?;
        writer.write_all(bytes)?;
    }
    writer.start_file(REPORT_ENTRY, options_zip)?;
    writer.write_all(report_text.as_bytes())?;
    let out = writer.finish()?.into_inner();
    Ok((out, report))
}

pub const REPORT_ENTRY: &str = "META-INF/versionloom-labs.md";

fn simple(internal: &str) -> String {
    internal.rsplit('/').next().unwrap_or(internal).to_string()
}

fn enum_getter(owner: &str, name: &str) -> String {
    format!("{}$${}", owner.replace('/', "$"), name)
}

/// A class with one getter per missing enum constant, each a lookup by name that gives null when the
/// constant does not exist.
pub fn enum_class(name: &str, constants: &BTreeSet<(String, String)>) -> Result<Vec<u8>> {
    let mut b = classfile::Builder::new(name, "java/lang/Object")?;
    let value_of = b.class.add_member_ref(classfile::METHODREF, "java/lang/Enum", "valueOf", "(Ljava/lang/Class;Ljava/lang/String;)Ljava/lang/Enum;")?;
    // find(Class, String): try { return Enum.valueOf(c, n); } catch (IllegalArgumentException e) { return null; }
    let mut find = vec![0x2a, 0x2b, classfile::INVOKESTATIC];
    find.extend(value_of.to_be_bytes());
    find.extend([0xb0, 0x57, 0x01, 0xb0]);
    b.method("find", "(Ljava/lang/Class;Ljava/lang/String;)Ljava/lang/Enum;", 2, 2, &find, &[(0, 6, 6, "java/lang/IllegalArgumentException")])?;
    let find_ref = b.class.add_member_ref(classfile::METHODREF, name, "find", "(Ljava/lang/Class;Ljava/lang/String;)Ljava/lang/Enum;")?;
    for (owner, constant) in constants {
        let class = b.class.add_class(owner)?;
        let text = b.class.add_string(constant)?;
        let mut code = vec![classfile::LDC_W];
        code.extend(class.to_be_bytes());
        code.push(classfile::LDC_W);
        code.extend(text.to_be_bytes());
        code.push(classfile::INVOKESTATIC);
        code.extend(find_ref.to_be_bytes());
        code.push(classfile::CHECKCAST);
        code.extend(class.to_be_bytes());
        code.push(0xb0);
        b.method(&enum_getter(owner, constant), &format!("()L{owner};"), 2, 0, &code, &[])?;
    }
    Ok(b.class.write())
}

// ----------------------------------------------------------------------------- fetching old APIs

const PAPER_MAVEN: &str = "https://repo.papermc.io/repository/maven-public";
const SPIGOT_MAVEN: &str = "https://hub.spigotmc.org/nexus/content/repositories/snapshots";
const SPIGOT_PUBLIC: &str = "https://hub.spigotmc.org/nexus/content/repositories/public";
const CENTRAL: &str = "https://repo.maven.apache.org/maven2";

/// Maven coordinates (group, artifact, version) of the server API for one version.
pub fn api_coordinates(api: &str, minecraft: &str) -> Vec<(String, String, String)> {
    let v = format!("{minecraft}-R0.1-SNAPSHOT");
    let spigot = ("org.spigotmc".to_string(), "spigot-api".to_string(), v.clone());
    if api == "spigot" {
        return vec![spigot];
    }
    let key = crate::versions::key(minecraft);
    let paper = if key < crate::versions::key("1.9") {
        ("org.github.paperspigot".to_string(), "paperspigot-api".to_string(), v.clone())
    } else if key < crate::versions::key("1.17") {
        ("com.destroystokyo.paper".to_string(), "paper-api".to_string(), v.clone())
    } else {
        ("io.papermc.paper".to_string(), "paper-api".to_string(), v.clone())
    };
    vec![paper, spigot]
}

fn maven_path(group: &str, artifact: &str, version: &str) -> String {
    format!("{}/{artifact}/{version}", group.replace('.', "/"))
}

/// The file name of a jar or pom, resolving a snapshot to its newest timestamped build.
fn maven_file(repo: &str, group: &str, artifact: &str, version: &str, ext: &str) -> Result<String> {
    let dir = format!("{repo}/{}", maven_path(group, artifact, version));
    if !version.ends_with("-SNAPSHOT") {
        return Ok(format!("{dir}/{artifact}-{version}.{ext}"));
    }
    let meta = crate::sources::request("GET", &format!("{dir}/maven-metadata.xml"), &[], None, 120)?;
    let meta = String::from_utf8_lossy(&meta);
    let re = regex::Regex::new(r"(?s)<snapshotVersion>(.*?)</snapshotVersion>").unwrap();
    for block in re.captures_iter(&meta) {
        let b = &block[1];
        if b.contains("<classifier>") || !b.contains(&format!("<extension>{ext}</extension>")) {
            continue;
        }
        if let Some(value) = tag(b, "value") {
            return Ok(format!("{dir}/{artifact}-{value}.{ext}"));
        }
    }
    // Older snapshot repositories only have <timestamp> and <buildNumber>.
    if let (Some(ts), Some(build)) = (tag(&meta, "timestamp"), tag(&meta, "buildNumber")) {
        let base = version.trim_end_matches("-SNAPSHOT");
        return Ok(format!("{dir}/{artifact}-{base}-{ts}-{build}.{ext}"));
    }
    Ok(format!("{dir}/{artifact}-{version}.{ext}"))
}

fn tag(text: &str, name: &str) -> Option<String> {
    let start = text.find(&format!("<{name}>"))? + name.len() + 2;
    let end = text[start..].find(&format!("</{name}>"))? + start;
    Some(text[start..end].trim().to_string())
}

/// The dependencies a pom lists for runtime, with ${properties} filled in from the same pom.
pub fn pom_dependencies(pom: &str) -> Vec<(String, String, String)> {
    let mut properties: HashMap<String, String> = HashMap::new();
    if let Some(p) = tag(pom, "properties") {
        let re = regex::Regex::new(r"<([A-Za-z0-9_.\-]+)>([^<]*)</[A-Za-z0-9_.\-]+>").unwrap();
        for c in re.captures_iter(&p) {
            properties.insert(c[1].to_string(), c[2].trim().to_string());
        }
    }
    let project_version = {
        let without_parent = regex::Regex::new(r"(?s)<parent>.*?</parent>").unwrap().replace(pom, "");
        let without_deps = regex::Regex::new(r"(?s)<dependencies>.*</dependencies>").unwrap().replace(&without_parent, "").into_owned();
        tag(&without_deps, "version").unwrap_or_default()
    };
    properties.insert("project.version".into(), project_version);
    let fill = |s: String| -> String {
        let re = regex::Regex::new(r"\$\{([^}]+)\}").unwrap();
        re.replace_all(&s, |c: &regex::Captures| properties.get(&c[1]).cloned().unwrap_or_else(|| c[0].to_string())).into_owned()
    };
    let without_management = regex::Regex::new(r"(?s)<dependencyManagement>.*?</dependencyManagement>").unwrap().replace_all(pom, "");
    let re = regex::Regex::new(r"(?s)<dependency>(.*?)</dependency>").unwrap();
    let mut out = Vec::new();
    for c in re.captures_iter(&without_management) {
        let d = &c[1];
        let scope = tag(d, "scope").unwrap_or_default();
        if matches!(scope.as_str(), "test" | "provided" | "system") || tag(d, "optional").as_deref() == Some("true") {
            continue;
        }
        let (Some(g), Some(a), Some(v)) = (tag(d, "groupId"), tag(d, "artifactId"), tag(d, "version")) else { continue };
        let (g, a, v) = (fill(g), fill(a), fill(v));
        if v.contains("${") || v.starts_with('[') || v.starts_with('(') {
            continue;
        }
        out.push((g, a, v));
    }
    out
}

pub(crate) fn labs_cache() -> PathBuf {
    crate::smoke::cache_root().join("labs")
}

pub(crate) fn fetch_cached(url: &str, dest: &Path) -> Result<PathBuf> {
    if dest.is_file() {
        return Ok(dest.to_path_buf());
    }
    let data = crate::sources::request("GET", url, &[], None, 600)?;
    std::fs::create_dir_all(dest.parent().unwrap())?;
    let part = dest.with_extension("part");
    std::fs::write(&part, &data)?;
    std::fs::rename(&part, dest)?;
    Ok(dest.to_path_buf())
}

/// Download one artifact (jar and pom) from the first repository that has it.
fn fetch_artifact(group: &str, artifact: &str, version: &str) -> Result<(PathBuf, String)> {
    let dir = labs_cache().join(maven_path(group, artifact, version));
    let mut last = String::new();
    for repo in [PAPER_MAVEN, SPIGOT_MAVEN, SPIGOT_PUBLIC, CENTRAL] {
        let attempt = (|| -> Result<(PathBuf, String)> {
            let jar_url = maven_file(repo, group, artifact, version, "jar")?;
            let jar = fetch_cached(&jar_url, &dir.join(format!("{artifact}.jar")))?;
            let pom = maven_file(repo, group, artifact, version, "pom")
                .and_then(|u| fetch_cached(&u, &dir.join(format!("{artifact}.pom"))))
                .map(|p| std::fs::read_to_string(p).unwrap_or_default())
                .unwrap_or_default();
            Ok((jar, pom))
        })();
        match attempt {
            Ok(found) => return Ok(found),
            Err(e) => last = e.to_string(),
        }
    }
    Err(fail!("{group}:{artifact}:{version} is in none of the Paper, Spigot and Maven Central repositories ({last})"))
}

/// The jars of a server API and the libraries it depends on (two levels deep).
pub fn api_jars(api: &str, minecraft: &str, say: &dyn Fn(&str)) -> Result<(String, Vec<PathBuf>)> {
    let mut last = String::new();
    for (g, a, v) in api_coordinates(api, minecraft) {
        let (jar, pom) = match fetch_artifact(&g, &a, &v) {
            Ok(found) => found,
            Err(e) => {
                last = e.to_string();
                continue;
            }
        };
        let mut jars = vec![jar];
        let mut seen: HashSet<(String, String)> = HashSet::new();
        let mut level = pom_dependencies(&pom);
        for _ in 0..2 {
            let mut next = Vec::new();
            for (dg, da, dv) in level {
                if !seen.insert((dg.clone(), da.clone())) {
                    continue;
                }
                match fetch_artifact(&dg, &da, &dv) {
                    Ok((dj, dp)) => {
                        jars.push(dj);
                        next.extend(pom_dependencies(&dp));
                    }
                    Err(e) => say(&format!("labs: library {dg}:{da}:{dv} of the {minecraft} API not found, its classes are not checked: {e}")),
                }
            }
            level = next;
        }
        return Ok((format!("{a} {minecraft}"), jars));
    }
    Err(fail!("no server API found for Minecraft {minecraft}: {last}"))
}

/// rt.jar of a Java 8 runtime: setup-java's JAVA_HOME_8_X64, or JAVA_HOME if it is Java 8.
pub fn java8_runtime(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let mut homes = Vec::new();
    for key in ["VERSIONLOOM_JAVA8_HOME", "JAVA_HOME_8_X64", "JAVA_HOME_8_ARM64", "JAVA_HOME"] {
        if let Some(h) = env(key).filter(|h| !h.is_empty()) {
            homes.push(PathBuf::from(h));
        }
    }
    homes.into_iter().flat_map(|h| [h.join("jre/lib/rt.jar"), h.join("lib/rt.jar")]).find(|p| p.is_file())
}

// ----------------------------------------------------------------------------- one run

/// What a Labs run needs to know.
#[derive(Debug, Clone)]
pub struct Settings {
    /// Minecraft versions whose API the jar is checked against, oldest first
    pub check: Vec<String>,
    /// "paper" or "spigot"
    pub api: String,
    /// The project's own shims (Java sources)
    pub shims: Option<PathBuf>,
    /// The Java the old servers run
    pub java: u32,
    /// Instead of downloading: (label, jars) for each version
    pub local_api: Vec<(String, Vec<PathBuf>)>,
}

/// Index a jar's classes on their own (for the Java runtime library).
pub fn index_jar(path: &Path) -> Result<HashMap<String, ClassInfo>> {
    let mut index = Index::new("");
    index.add_jar(&std::fs::read(path)?)?;
    Ok(index.classes)
}

/// Check a jar against older APIs and rewrite it. Returns the new jar and the report.
pub fn run(jar: &[u8], jar_name: &str, settings: &Settings, env: &dyn Fn(&str) -> Option<String>, say: &dyn Fn(&str)) -> Result<(Vec<u8>, Report)> {
    let mut apis: Vec<(String, Vec<PathBuf>)> = settings.local_api.clone();
    if apis.is_empty() {
        let mut check = settings.check.clone();
        check.sort_by(|a, b| crate::versions::cmp(a, b));
        check.dedup();
        for v in &check {
            let (label, jars) = api_jars(&settings.api, v, say)?;
            say(&format!("labs: {label}: {} jars", jars.len()));
            apis.push((label, jars));
        }
    }
    if apis.is_empty() {
        return Err(fail!("Labs has no Minecraft version to check against"));
    }
    let jdk = match java8_runtime(env) {
        Some(rt) if settings.java <= 8 => Some(std::sync::Arc::new(index_jar(&rt)?)),
        _ => jdk_release_index(settings.java, env).map(std::sync::Arc::new),
    };
    let mut indexes = Vec::new();
    for (label, jars) in &apis {
        let mut index = Index::new(label);
        for j in jars {
            index.add_jar(&std::fs::read(j).map_err(|e| fail!("{}: {e}", j.display()))?)?;
        }
        if let Some(j) = &jdk {
            index.set_jdk(j.clone());
        }
        indexes.push(index);
    }
    let javac = javac_program(env);
    let shims = build_shims(settings.shims.as_deref(), &apis[0].1, settings.java, &javac, say)?;
    say(&format!("labs: {} shim methods ready", shims.len()));
    let classes = jar_classes(jar)?;
    let options = Options { indexes: &indexes, shims: &shims, java: settings.java, base: base_package(jar, &classes), jar_name: jar_name.into(), enum_by_name: true, skip: HashSet::new(), lower_to: None };
    backport(jar, &options)
}

// ----------------------------------------------------------------------------- built-in shims

/// Shims VersionLoom brings for calls that are common in plugins and have an old equivalent. Each file
/// is compiled on its own, so one that does not fit an API is simply left out.
pub const BUILTIN_SHIMS: &[(&str, &str)] = &[
    ("org/bukkit/inventory/PlayerInventory", include_str!("labs/PlayerInventory.java")),
    ("org/bukkit/inventory/Inventory", include_str!("labs/Inventory.java")),
    ("org/bukkit/inventory/EntityEquipment", include_str!("labs/EntityEquipment.java")),
    ("org/bukkit/Material", include_str!("labs/Material.java")),
    ("org/bukkit/entity/Player", include_str!("labs/Player.java")),
    ("org/bukkit/entity/Entity", include_str!("labs/Entity.java")),
    ("org/bukkit/inventory/meta/ItemMeta", include_str!("labs/ItemMeta.java")),
    ("org/bukkit/World", include_str!("labs/World.java")),
];

/// Compile Java sources with javac for Java `release` against `classpath`. Returns the class files.
pub fn compile(sources: &[(String, String)], classpath: &[PathBuf], release: u32, javac: &Path) -> Result<Vec<Vec<u8>>> {
    static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let work = std::env::temp_dir().join(format!("versionloom-javac-{}-{n}", std::process::id()));
    let src = work.join("src");
    let out = work.join("out");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&src)?;
    std::fs::create_dir_all(&out)?;
    let mut files = Vec::new();
    for (path, text) in sources {
        let p = src.join(path);
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(&p, text)?;
        files.push(p);
    }
    let cp = std::env::join_paths(classpath).map_err(|e| fail!("classpath: {e}"))?;
    let output = std::process::Command::new(javac)
        .arg("--release")
        .arg(release.to_string())
        .arg("-nowarn")
        .arg("-Xlint:-options")
        .arg("-cp")
        .arg(&cp)
        .arg("-d")
        .arg(&out)
        .args(&files)
        .output()
        .map_err(|e| fail!("javac could not be started ({}): {e}", javac.display()))?;
    if !output.status.success() {
        let text = String::from_utf8_lossy(&output.stderr).into_owned() + &String::from_utf8_lossy(&output.stdout);
        let _ = std::fs::remove_dir_all(&work);
        return Err(fail!("javac failed:\n{}", text.trim()));
    }
    let mut classes = Vec::new();
    collect_classes(&out, &mut classes)?;
    let _ = std::fs::remove_dir_all(&work);
    Ok(classes)
}

fn collect_classes(dir: &Path, out: &mut Vec<Vec<u8>>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let p = entry?.path();
        if p.is_dir() {
            collect_classes(&p, out)?;
        } else if p.extension().is_some_and(|e| e == "class") {
            out.push(std::fs::read(&p)?);
        }
    }
    Ok(())
}

/// Java sources in a folder, with their paths relative to it.
pub fn read_sources(dir: &Path) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).map_err(|e| fail!("{}: {e}", d.display()))? {
            let p = entry?.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|e| e == "java") {
                let rel = p.strip_prefix(dir).unwrap().to_string_lossy().into_owned();
                out.push((rel, std::fs::read_to_string(&p)?));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// The javac program: JAVA_HOME's, else from PATH.
pub fn javac_program(env: &dyn Fn(&str) -> Option<String>) -> PathBuf {
    if let Some(home) = env("JAVA_HOME").filter(|h| !h.is_empty()) {
        let p = Path::new(&home).join("bin/javac");
        if p.is_file() {
            return p;
        }
    }
    PathBuf::from("javac")
}

/// Compile the built-in shims (each file alone) and the project's own (all together; they win).
pub fn build_shims(project: Option<&Path>, classpath: &[PathBuf], release: u32, javac: &Path, say: &dyn Fn(&str)) -> Result<Shims> {
    let mut shims = Shims::default();
    let mut own_names: HashSet<String> = HashSet::new();
    let mut own_classes = Vec::new();
    if let Some(dir) = project {
        let sources = read_sources(dir)?;
        if !sources.is_empty() {
            own_classes = compile(&sources, classpath, release, javac).map_err(|e| fail!("the project's shims in {} do not compile: {e}", dir.display()))?;
            for c in &own_classes {
                own_names.insert(ClassFile::parse(c)?.name());
            }
        }
    }
    for (owner, source) in BUILTIN_SHIMS {
        if own_names.contains(&format!("{SHIM_PACKAGE}{owner}")) {
            continue;
        }
        let path = format!("{SHIM_PACKAGE}{owner}.java");
        match compile(&[(path, source.to_string())], classpath, release, javac) {
            Ok(classes) => {
                for c in classes {
                    shims.add(c)?;
                }
            }
            Err(_) => say(&format!("labs: built-in shim for {} left out: it does not compile against this API", classfile::dotted(owner))),
        }
    }
    for c in own_classes {
        shims.add(c)?;
    }
    Ok(shims)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pom_dependencies_fill_properties_and_skip_tests() {
        let pom = r#"<project><parent><version>9</version></parent><version>1.12.2-R0.1-SNAPSHOT</version>
<properties><guava.version>21.0</guava.version></properties>
<dependencies>
<dependency><groupId>com.google.guava</groupId><artifactId>guava</artifactId><version>${guava.version}</version></dependency>
<dependency><groupId>junit</groupId><artifactId>junit</artifactId><version>4</version><scope>test</scope></dependency>
<dependency><groupId>net.md-5</groupId><artifactId>bungeecord-chat</artifactId><version>${project.version}</version></dependency>
<dependency><groupId>x</groupId><artifactId>y</artifactId><version>${unknown}</version></dependency>
</dependencies></project>"#;
        assert_eq!(
            pom_dependencies(pom),
            vec![
                ("com.google.guava".to_string(), "guava".to_string(), "21.0".to_string()),
                ("net.md-5".to_string(), "bungeecord-chat".to_string(), "1.12.2-R0.1-SNAPSHOT".to_string()),
            ]
        );
    }

    #[test]
    fn coordinates() {
        assert_eq!(api_coordinates("paper", "1.8.8")[0].1, "paperspigot-api");
        assert_eq!(api_coordinates("paper", "1.12.2")[0].0, "com.destroystokyo.paper");
        assert_eq!(api_coordinates("paper", "1.20.6")[0].0, "io.papermc.paper");
        assert_eq!(api_coordinates("spigot", "1.8.8").len(), 1);
    }

    #[test]
    fn shim_lookup_walks_supertypes() {
        let mut b = classfile::Builder::new("versionloom/shims/org/bukkit/entity/Entity", "java/lang/Object").unwrap();
        b.method("getPassengers", "(Lorg/bukkit/entity/Entity;)Ljava/util/List;", 1, 1, &[0x01, 0xb0], &[]).unwrap();
        let mut shims = Shims::default();
        shims.add(b.class.write()).unwrap();
        let r = MemberRef { owner: "org/bukkit/entity/Player".into(), name: "getPassengers".into(), desc: "()Ljava/util/List;".into() };
        let sup = vec!["org/bukkit/entity/Player".to_string(), "org/bukkit/entity/HumanEntity".into(), "org/bukkit/entity/Entity".into()];
        let found = shims.find(&r, true, false, &sup).unwrap();
        assert_eq!(found.2, "(Lorg/bukkit/entity/Entity;)Ljava/util/List;");
        assert!(shims.find(&r, false, false, &sup).is_none());
    }

    #[test]
    fn enum_class_reads_back() {
        let set = BTreeSet::from([("org/bukkit/Material".to_string(), "OAK_PLANKS".to_string())]);
        let bytes = enum_class("a/labs/Enums", &set).unwrap();
        let c = ClassFile::parse(&bytes).unwrap();
        let names: Vec<String> = c.methods.iter().map(|m| c.member_name(m)).collect();
        assert_eq!(names, vec!["find", "org$bukkit$Material$$OAK_PLANKS"]);
    }

    #[test]
    fn relocation_moves_names_and_descriptors() {
        let mut b = classfile::Builder::new("versionloom/shims/org/bukkit/Material", "java/lang/Object").unwrap();
        b.class.add_member_ref(classfile::METHODREF, "versionloom/shims/Util", "x", "(Lversionloom/shims/Util;)V").unwrap();
        let moved = ClassFile::parse(&relocate(&b.class.write(), "a/b/labs/").unwrap()).unwrap();
        assert_eq!(moved.name(), "a/b/labs/org/bukkit/Material");
        let utf8: Vec<String> = (1..moved.pool.len() as u16).map(|i| moved.utf8(i)).collect();
        assert!(utf8.contains(&"(La/b/labs/Util;)V".to_string()));
        assert!(!utf8.iter().any(|s| s.contains("versionloom/shims")));
    }
}

/// The letter ct.sym uses for a Java release: 8, 9, then A for 10, B for 11 and so on.
fn ct_sym_key(release: u32) -> Option<char> {
    match release {
        8 | 9 => char::from_digit(release, 10),
        10..=35 => Some((b'A' + (release - 10) as u8) as char),
        _ => None,
    }
}

/// The JDKs setup-java and the environment point to, newest first.
pub fn jdk_homes(env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let mut keys = vec!["VERSIONLOOM_JDK_HOME".to_string(), "JAVA_HOME".to_string()];
    for v in (8..=30).rev() {
        keys.push(format!("JAVA_HOME_{v}_X64"));
        keys.push(format!("JAVA_HOME_{v}_ARM64"));
    }
    let mut out: Vec<PathBuf> = Vec::new();
    for k in keys {
        if let Some(h) = env(&k).filter(|h| !h.is_empty()) {
            let p = PathBuf::from(h);
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// Java's own classes as one release had them, read from a newer JDK's lib/ct.sym (what javac
/// --release reads). None when no JDK at hand is newer than that release.
pub fn jdk_release_index(release: u32, env: &dyn Fn(&str) -> Option<String>) -> Option<HashMap<String, ClassInfo>> {
    let key = ct_sym_key(release)?;
    for home in jdk_homes(env) {
        let Ok(data) = std::fs::read(home.join("lib/ct.sym")) else { continue };
        let Ok(mut archive) = zip::ZipArchive::new(Cursor::new(data)) else { continue };
        let mut classes = HashMap::new();
        for i in 0..archive.len() {
            let Ok(mut file) = archive.by_index(i) else { continue };
            let name = file.name().to_string();
            let mut parts = name.splitn(3, '/');
            let (Some(keys), Some(_module), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
            if !keys.contains(key) || !path.ends_with(".sig") {
                continue;
            }
            let mut bytes = Vec::new();
            if file.read_to_end(&mut bytes).is_err() {
                continue;
            }
            if let Ok(c) = ClassFile::parse(&bytes) {
                classes.insert(c.name(), ClassInfo::of(&c));
            }
        }
        if classes.contains_key("java/lang/Object") {
            return Some(classes);
        }
    }
    None
}
