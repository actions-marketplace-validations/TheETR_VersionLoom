// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! Reading, patching and writing Java class files, as far as Labs needs it.
//!
//! A class is read into its constant pool, its members and their attributes, kept as raw bytes, and
//! written back byte for byte. Patches never change the length of code: an instruction is swapped for
//! one of the same size (an interface call of five bytes becomes a static call and two `nop`s), so
//! jump offsets, exception tables and stack map frames stay valid. New constants go at the end of
//! the pool.

use crate::{fail, Result};

pub const UTF8: u8 = 1;
pub const CLASS: u8 = 7;
pub const STRING: u8 = 8;
pub const FIELDREF: u8 = 9;
pub const METHODREF: u8 = 10;
pub const INTERFACE_METHODREF: u8 = 11;
pub const NAME_AND_TYPE: u8 = 12;
pub const METHOD_HANDLE: u8 = 15;

pub const ACC_STATIC: u16 = 0x0008;
pub const ACC_INTERFACE: u16 = 0x0200;
pub const ACC_ENUM: u16 = 0x4000;

pub const GETSTATIC: u8 = 0xb2;
pub const PUTSTATIC: u8 = 0xb3;
pub const GETFIELD: u8 = 0xb4;
pub const PUTFIELD: u8 = 0xb5;
pub const INVOKEVIRTUAL: u8 = 0xb6;
pub const INVOKESPECIAL: u8 = 0xb7;
pub const INVOKESTATIC: u8 = 0xb8;
pub const INVOKEINTERFACE: u8 = 0xb9;
pub const INVOKEDYNAMIC: u8 = 0xba;
pub const NEW: u8 = 0xbb;
pub const ANEWARRAY: u8 = 0xbd;
pub const CHECKCAST: u8 = 0xc0;
pub const INSTANCEOF: u8 = 0xc1;
pub const MULTIANEWARRAY: u8 = 0xc5;
pub const LDC: u8 = 0x12;
pub const LDC_W: u8 = 0x13;
pub const NOP: u8 = 0x00;

/// One constant pool entry: its tag and the bytes after the tag. Index 0 and the slot after a long
/// or double hold tag 0.
#[derive(Debug, Clone, PartialEq)]
pub struct Const {
    pub tag: u8,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Attribute {
    pub name: u16,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Member {
    pub access: u16,
    pub name: u16,
    pub desc: u16,
    pub attributes: Vec<Attribute>,
}

#[derive(Debug, Clone)]
pub struct ClassFile {
    pub minor: u16,
    pub major: u16,
    pub pool: Vec<Const>,
    pub access: u16,
    pub this_class: u16,
    pub super_class: u16,
    pub interfaces: Vec<u16>,
    pub fields: Vec<Member>,
    pub methods: Vec<Member>,
    pub attributes: Vec<Attribute>,
}

/// A field or method named by the constant pool.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MemberRef {
    pub owner: String,
    pub name: String,
    pub desc: String,
}

impl MemberRef {
    pub fn is_method(&self) -> bool {
        self.desc.starts_with('(')
    }
}

impl std::fmt::Display for MemberRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_method() {
            write!(f, "{}.{}{}", dotted(&self.owner), self.name, pretty_params(&self.desc))
        } else {
            write!(f, "{}.{}", dotted(&self.owner), self.name)
        }
    }
}

/// `org/bukkit/Material` as `org.bukkit.Material`.
pub fn dotted(internal: &str) -> String {
    internal.replace('/', ".")
}

/// The parameter list of a method descriptor with simple type names: `(ItemStack, int)`.
pub fn pretty_params(desc: &str) -> String {
    let params = desc.split(')').next().unwrap_or("").trim_start_matches('(');
    let names: Vec<String> = descriptor_types(params).iter().map(|t| simple_type(t)).collect();
    format!("({})", names.join(", "))
}

fn simple_type(t: &str) -> String {
    let dims = t.chars().take_while(|c| *c == '[').count();
    let base = &t[dims..];
    let name = match base {
        "B" => "byte".to_string(),
        "C" => "char".to_string(),
        "D" => "double".to_string(),
        "F" => "float".to_string(),
        "I" => "int".to_string(),
        "J" => "long".to_string(),
        "S" => "short".to_string(),
        "Z" => "boolean".to_string(),
        "V" => "void".to_string(),
        _ => base.trim_start_matches('L').trim_end_matches(';').rsplit('/').next().unwrap_or(base).to_string(),
    };
    format!("{name}{}", "[]".repeat(dims))
}

/// Split a run of field descriptors (`ILjava/lang/String;[J`) into single descriptors.
pub fn descriptor_types(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        while i < bytes.len() && bytes[i] == b'[' {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'L' {
            while i < bytes.len() && bytes[i] != b';' {
                i += 1;
            }
        }
        i += 1;
        out.push(s[start..i.min(s.len())].to_string());
    }
    out
}

/// The classes a descriptor names (array element types included), as internal names.
pub fn descriptor_classes(desc: &str) -> Vec<String> {
    let inner: String = desc.chars().filter(|c| *c != '(' && *c != ')').collect();
    descriptor_types(&inner)
        .into_iter()
        .filter_map(|t| {
            let t = t.trim_start_matches('[');
            t.strip_prefix('L').and_then(|s| s.strip_suffix(';')).map(String::from)
        })
        .collect()
}

/// The internal class name inside a CONSTANT_Class name, which may be an array descriptor.
pub fn class_of(name: &str) -> Option<String> {
    if let Some(rest) = name.strip_prefix('[') {
        let t = rest.trim_start_matches('[');
        return t.strip_prefix('L').and_then(|s| s.strip_suffix(';')).map(String::from);
    }
    Some(name.to_string())
}

struct Input<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Input<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.at + n > self.data.len() {
            return Err(fail!("the class file ends early"));
        }
        let s = &self.data[self.at..self.at + n];
        self.at += n;
        Ok(s)
    }
    fn u1(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u2(&mut self) -> Result<u16> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    fn u4(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
}

pub fn u2_at(data: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([data[at], data[at + 1]])
}

fn u4_at(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

fn read_attributes(input: &mut Input) -> Result<Vec<Attribute>> {
    let count = input.u2()?;
    let mut out = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let name = input.u2()?;
        let len = input.u4()? as usize;
        out.push(Attribute { name, data: input.take(len)?.to_vec() });
    }
    Ok(out)
}

fn read_members(input: &mut Input) -> Result<Vec<Member>> {
    let count = input.u2()?;
    let mut out = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let access = input.u2()?;
        let name = input.u2()?;
        let desc = input.u2()?;
        out.push(Member { access, name, desc, attributes: read_attributes(input)? });
    }
    Ok(out)
}

fn write_attributes(out: &mut Vec<u8>, attributes: &[Attribute]) {
    out.extend((attributes.len() as u16).to_be_bytes());
    for a in attributes {
        out.extend(a.name.to_be_bytes());
        out.extend((a.data.len() as u32).to_be_bytes());
        out.extend(&a.data);
    }
}

fn write_members(out: &mut Vec<u8>, members: &[Member]) {
    out.extend((members.len() as u16).to_be_bytes());
    for m in members {
        out.extend(m.access.to_be_bytes());
        out.extend(m.name.to_be_bytes());
        out.extend(m.desc.to_be_bytes());
        write_attributes(out, &m.attributes);
    }
}

/// Decode modified UTF-8 well enough for names: anything that is not plain ASCII comes out lossy.
fn decode(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

impl ClassFile {
    pub fn parse(data: &[u8]) -> Result<ClassFile> {
        let mut input = Input { data, at: 0 };
        if input.u4()? != 0xCAFEBABE {
            return Err(fail!("not a class file"));
        }
        let minor = input.u2()?;
        let major = input.u2()?;
        let count = input.u2()? as usize;
        let mut pool = vec![Const { tag: 0, data: vec![] }];
        while pool.len() < count {
            let tag = input.u1()?;
            let size = match tag {
                UTF8 => {
                    let len = input.u2()? as usize;
                    let mut d = (len as u16).to_be_bytes().to_vec();
                    d.extend(input.take(len)?);
                    pool.push(Const { tag, data: d });
                    continue;
                }
                3 | 4 => 4,
                5 | 6 => 8,
                CLASS | STRING | 16 | 19 | 20 => 2,
                FIELDREF | METHODREF | INTERFACE_METHODREF | NAME_AND_TYPE | 17 | 18 => 4,
                METHOD_HANDLE => 3,
                other => return Err(fail!("unknown constant pool tag {other}")),
            };
            pool.push(Const { tag, data: input.take(size)?.to_vec() });
            if tag == 5 || tag == 6 {
                pool.push(Const { tag: 0, data: vec![] });
            }
        }
        let access = input.u2()?;
        let this_class = input.u2()?;
        let super_class = input.u2()?;
        let n = input.u2()?;
        let mut interfaces = Vec::with_capacity(n as usize);
        for _ in 0..n {
            interfaces.push(input.u2()?);
        }
        let fields = read_members(&mut input)?;
        let methods = read_members(&mut input)?;
        let attributes = read_attributes(&mut input)?;
        Ok(ClassFile { minor, major, pool, access, this_class, super_class, interfaces, fields, methods, attributes })
    }

    pub fn write(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(0xCAFEBABEu32.to_be_bytes());
        out.extend(self.minor.to_be_bytes());
        out.extend(self.major.to_be_bytes());
        out.extend((self.pool.len() as u16).to_be_bytes());
        for c in self.pool.iter().skip(1) {
            if c.tag == 0 {
                continue;
            }
            out.push(c.tag);
            out.extend(&c.data);
        }
        out.extend(self.access.to_be_bytes());
        out.extend(self.this_class.to_be_bytes());
        out.extend(self.super_class.to_be_bytes());
        out.extend((self.interfaces.len() as u16).to_be_bytes());
        for i in &self.interfaces {
            out.extend(i.to_be_bytes());
        }
        write_members(&mut out, &self.fields);
        write_members(&mut out, &self.methods);
        write_attributes(&mut out, &self.attributes);
        out
    }

    fn entry(&self, index: u16) -> Option<&Const> {
        self.pool.get(index as usize).filter(|c| c.tag != 0)
    }

    pub fn tag(&self, index: u16) -> u8 {
        self.entry(index).map(|c| c.tag).unwrap_or(0)
    }

    pub fn utf8(&self, index: u16) -> String {
        match self.entry(index) {
            Some(c) if c.tag == UTF8 => decode(&c.data[2..]),
            _ => String::new(),
        }
    }

    /// The name of a CONSTANT_Class entry (internal form, or an array descriptor).
    pub fn class_name(&self, index: u16) -> String {
        match self.entry(index) {
            Some(c) if c.tag == CLASS => self.utf8(u2_at(&c.data, 0)),
            _ => String::new(),
        }
    }

    pub fn name(&self) -> String {
        self.class_name(self.this_class)
    }

    pub fn super_name(&self) -> Option<String> {
        (self.super_class != 0).then(|| self.class_name(self.super_class))
    }

    pub fn interface_names(&self) -> Vec<String> {
        self.interfaces.iter().map(|i| self.class_name(*i)).collect()
    }

    pub fn member_name(&self, m: &Member) -> String {
        self.utf8(m.name)
    }

    pub fn member_desc(&self, m: &Member) -> String {
        self.utf8(m.desc)
    }

    /// The owner, name and descriptor of a Fieldref, Methodref or InterfaceMethodref.
    pub fn member_ref(&self, index: u16) -> Option<MemberRef> {
        let c = self.entry(index)?;
        if !matches!(c.tag, FIELDREF | METHODREF | INTERFACE_METHODREF) {
            return None;
        }
        let owner = self.class_name(u2_at(&c.data, 0));
        let nat = self.entry(u2_at(&c.data, 2))?;
        if nat.tag != NAME_AND_TYPE {
            return None;
        }
        Some(MemberRef { owner, name: self.utf8(u2_at(&nat.data, 0)), desc: self.utf8(u2_at(&nat.data, 2)) })
    }

    /// The member a CONSTANT_MethodHandle points at, with its reference kind.
    pub fn method_handle(&self, index: u16) -> Option<(u8, u16, MemberRef)> {
        let c = self.entry(index)?;
        if c.tag != METHOD_HANDLE {
            return None;
        }
        let target = u2_at(&c.data, 1);
        Some((c.data[0], target, self.member_ref(target)?))
    }

    pub fn attribute(&self, attributes: &[Attribute], name: &str) -> Option<usize> {
        attributes.iter().position(|a| self.utf8(a.name) == name)
    }

    fn push(&mut self, c: Const) -> Result<u16> {
        if let Some(i) = self.pool.iter().position(|x| *x == c) {
            return Ok(i as u16);
        }
        if self.pool.len() >= 0xFFFF {
            return Err(fail!("the constant pool of {} is full", self.name()));
        }
        self.pool.push(c);
        Ok((self.pool.len() - 1) as u16)
    }

    pub fn add_utf8(&mut self, s: &str) -> Result<u16> {
        let mut d = (s.len() as u16).to_be_bytes().to_vec();
        d.extend(s.as_bytes());
        self.push(Const { tag: UTF8, data: d })
    }

    pub fn add_class(&mut self, name: &str) -> Result<u16> {
        let n = self.add_utf8(name)?;
        self.push(Const { tag: CLASS, data: n.to_be_bytes().to_vec() })
    }

    pub fn add_string(&mut self, s: &str) -> Result<u16> {
        let n = self.add_utf8(s)?;
        self.push(Const { tag: STRING, data: n.to_be_bytes().to_vec() })
    }

    pub fn add_member_ref(&mut self, tag: u8, owner: &str, name: &str, desc: &str) -> Result<u16> {
        let class = self.add_class(owner)?;
        let n = self.add_utf8(name)?;
        let d = self.add_utf8(desc)?;
        let mut nat = n.to_be_bytes().to_vec();
        nat.extend(d.to_be_bytes());
        let nat = self.push(Const { tag: NAME_AND_TYPE, data: nat })?;
        let mut data = class.to_be_bytes().to_vec();
        data.extend(nat.to_be_bytes());
        self.push(Const { tag, data })
    }

    pub fn add_method_handle(&mut self, kind: u8, target: u16) -> Result<u16> {
        let mut data = vec![kind];
        data.extend(target.to_be_bytes());
        self.push(Const { tag: METHOD_HANDLE, data })
    }

    /// Every class name the class refers to: this and super classes, interfaces, CONSTANT_Class
    /// entries and the descriptors of its own members.
    pub fn referenced_classes(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (i, c) in self.pool.iter().enumerate() {
            if c.tag == CLASS {
                if let Some(n) = class_of(&self.class_name(i as u16)) {
                    out.push(n);
                }
            }
        }
        for m in self.fields.iter().chain(&self.methods) {
            out.extend(descriptor_classes(&self.member_desc(m)));
        }
        out.sort();
        out.dedup();
        out
    }
}

/// The Code attribute of a method, split up. `code_at` is where the bytecode starts in the
/// attribute's data.
pub struct Code<'a> {
    pub data: &'a [u8],
    pub code_at: usize,
    pub code_len: usize,
    /// (start, end, handler, catch type index)
    pub handlers: Vec<(u16, u16, u16, u16)>,
}

impl<'a> Code<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Code<'a>> {
        if data.len() < 8 {
            return Err(fail!("a Code attribute is too short"));
        }
        let code_len = u4_at(data, 4) as usize;
        let code_at = 8;
        let mut at = code_at + code_len;
        if at + 2 > data.len() {
            return Err(fail!("a Code attribute is too short"));
        }
        let n = u2_at(data, at) as usize;
        at += 2;
        let mut handlers = Vec::with_capacity(n);
        for _ in 0..n {
            if at + 8 > data.len() {
                return Err(fail!("a Code attribute is too short"));
            }
            handlers.push((u2_at(data, at), u2_at(data, at + 2), u2_at(data, at + 4), u2_at(data, at + 6)));
            at += 8;
        }
        Ok(Code { data, code_at, code_len, handlers })
    }

    pub fn bytecode(&self) -> &'a [u8] {
        &self.data[self.code_at..self.code_at + self.code_len]
    }

    /// Every instruction: (offset, opcode, length).
    pub fn instructions(&self) -> Result<Vec<(usize, u8, usize)>> {
        let code = self.bytecode();
        let mut out = Vec::new();
        let mut pc = 0;
        while pc < code.len() {
            let op = code[pc];
            let len = instruction_length(code, pc)?;
            out.push((pc, op, len));
            pc += len;
        }
        Ok(out)
    }
}

/// How many bytes the instruction at `pc` takes.
pub fn instruction_length(code: &[u8], pc: usize) -> Result<usize> {
    let op = code[pc];
    let len = match op {
        0x10 | 0x12 | 0x15..=0x19 | 0x36..=0x3a | 0xa9 | 0xbc => 2,
        0x11 | 0x13 | 0x14 | 0x84 | 0x99..=0xa8 | 0xb2..=0xb8 | 0xbb | 0xbd | 0xc0 | 0xc1 | 0xc6 | 0xc7 => 3,
        0xc5 => 4,
        0xb9 | 0xba | 0xc8 | 0xc9 => 5,
        0xaa | 0xab => {
            let pad = (4 - (pc + 1) % 4) % 4;
            let base = pc + 1 + pad;
            if base + 12 > code.len() {
                return Err(fail!("a switch runs past the end of the code"));
            }
            if op == 0xaa {
                let low = u4_at(code, base + 4) as i32 as i64;
                let high = u4_at(code, base + 8) as i32 as i64;
                1 + pad + 12 + ((high - low + 1).max(0) as usize) * 4
            } else {
                let pairs = u4_at(code, base + 4) as usize;
                1 + pad + 8 + pairs * 8
            }
        }
        0xc4 => {
            if pc + 1 < code.len() && code[pc + 1] == 0x84 {
                6
            } else {
                4
            }
        }
        0xcb..=0xff => return Err(fail!("unknown opcode {op:#x}")),
        _ => 1,
    };
    if pc + len > code.len() {
        return Err(fail!("an instruction runs past the end of the code"));
    }
    Ok(len)
}

/// Build a class file from scratch: a public final class with static methods that have no branches.
/// Version 49 (Java 5) needs no stack map frames, which keeps generated code simple.
pub struct Builder {
    pub class: ClassFile,
}

impl Builder {
    pub fn new(name: &str, super_name: &str) -> Result<Builder> {
        let mut class = ClassFile {
            minor: 0,
            major: 49,
            pool: vec![Const { tag: 0, data: vec![] }],
            access: 0x0001 | 0x0010 | 0x0020,
            this_class: 0,
            super_class: 0,
            interfaces: vec![],
            fields: vec![],
            methods: vec![],
            attributes: vec![],
        };
        class.this_class = class.add_class(name)?;
        class.super_class = class.add_class(super_name)?;
        Ok(Builder { class })
    }

    /// Add a public static method. `handlers` are (start, end, handler, catch type) offsets.
    pub fn method(&mut self, name: &str, desc: &str, max_stack: u16, max_locals: u16, code: &[u8], handlers: &[(u16, u16, u16, &str)]) -> Result<()> {
        let n = self.class.add_utf8(name)?;
        let d = self.class.add_utf8(desc)?;
        let code_name = self.class.add_utf8("Code")?;
        let mut data = Vec::new();
        data.extend(max_stack.to_be_bytes());
        data.extend(max_locals.to_be_bytes());
        data.extend((code.len() as u32).to_be_bytes());
        data.extend(code);
        data.extend((handlers.len() as u16).to_be_bytes());
        for (start, end, handler, catch) in handlers {
            let c = if catch.is_empty() { 0 } else { self.class.add_class(catch)? };
            for v in [*start, *end, *handler, c] {
                data.extend(v.to_be_bytes());
            }
        }
        data.extend(0u16.to_be_bytes());
        self.class.methods.push(Member { access: 0x0001 | ACC_STATIC, name: n, desc: d, attributes: vec![Attribute { name: code_name, data }] });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptors() {
        assert_eq!(descriptor_types("ILjava/lang/String;[J[[Lfoo/Bar;"), vec!["I", "Ljava/lang/String;", "[J", "[[Lfoo/Bar;"]);
        assert_eq!(descriptor_classes("(Lorg/bukkit/Material;[Lfoo/Bar;I)Ljava/lang/String;"), vec!["org/bukkit/Material", "foo/Bar", "java/lang/String"]);
        assert_eq!(pretty_params("(Lorg/bukkit/inventory/ItemStack;I[Ljava/lang/String;)V"), "(ItemStack, int, String[])");
        assert_eq!(class_of("[[Lorg/bukkit/Material;").as_deref(), Some("org/bukkit/Material"));
        assert_eq!(class_of("[I"), None);
    }

    #[test]
    fn builds_and_reads_back() {
        let mut b = Builder::new("a/B", "java/lang/Object").unwrap();
        let s = b.class.add_string("x").unwrap();
        b.method("f", "()Ljava/lang/Object;", 1, 0, &[LDC, s as u8, 0xb0], &[]).unwrap();
        let bytes = b.class.write();
        let c = ClassFile::parse(&bytes).unwrap();
        assert_eq!(c.name(), "a/B");
        assert_eq!(c.super_name().as_deref(), Some("java/lang/Object"));
        assert_eq!(c.methods.len(), 1);
        assert_eq!(c.write(), bytes);
        let code = Code::parse(&c.methods[0].attributes[0].data).unwrap();
        assert_eq!(code.instructions().unwrap(), vec![(0, LDC, 2), (2, 0xb0, 1)]);
    }

    #[test]
    fn switch_lengths() {
        // tableswitch at 0: pad 3, default, low 0, high 1, two offsets
        let mut code = vec![0xaa, 0, 0, 0];
        code.extend(0u32.to_be_bytes());
        code.extend(0u32.to_be_bytes());
        code.extend(1u32.to_be_bytes());
        code.extend([0u8; 8]);
        assert_eq!(instruction_length(&code, 0).unwrap(), code.len());
        let wide_iinc = [0xc4, 0x84, 0, 1, 0, 1];
        assert_eq!(instruction_length(&wide_iinc, 0).unwrap(), 6);
    }
}
