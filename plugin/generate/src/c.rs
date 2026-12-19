use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::model::{Api, Decl, Func, Sig, Ty, prim, read, rust_files, split_top};

struct CNames {
    opaque: BTreeSet<String>,
    structs: BTreeSet<String>,
    kinds: BTreeSet<String>,
    aliases: BTreeMap<String, String>,
}

impl CNames {
    fn base(&self, word: &str) -> Ty {
        if let Some(t) = prim(word) {
            return t;
        }
        if let Some(a) = self.aliases.get(word) {
            return self.base(a);
        }
        if self.opaque.contains(word) {
            return Ty::Opaque(word.into());
        }
        if self.structs.contains(word) {
            return Ty::Struct(word.into());
        }
        if self.kinds.contains(word) {
            return Ty::Fn(word.into());
        }
        panic!("a C type zgx's headers don't declare: {word}")
    }
}

fn without_comments(src: &str) -> String {
    let mut out = String::new();
    let mut rest = src;
    while let Some(i) = rest.find("/*") {
        out.push_str(&rest[..i]);
        rest = &rest[i + rest[i..].find("*/").expect("a closed comment") + 2..];
    }
    out.push_str(rest);
    out
}

fn strip_c(src: &str) -> String {
    without_comments(src)
        .lines()
        .map(|l| l.split("//").next().unwrap_or(""))
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n")
        .replace("extern \"C\" {", "")
}

fn defines(src: &str, into: &mut BTreeMap<String, String>) {
    for l in without_comments(src).lines() {
        let Some(rest) = l.trim_start().strip_prefix("#define ") else {
            continue;
        };
        let mut words = rest.split_whitespace();
        if let (Some(name), Some(value)) = (words.next(), words.next()) {
            into.insert(name.to_string(), value.to_string());
        }
    }
}

fn enumerators(s: &str, into: &mut BTreeMap<String, String>) {
    let (Some(open), Some(close)) = (s.find('{'), s.rfind('}')) else {
        return;
    };
    for e in s[open + 1..close].split(',') {
        if let Some((name, value)) = e.split_once('=') {
            into.insert(name.trim().to_string(), value.trim().to_string());
        }
    }
}

fn statements(src: &str) -> Vec<String> {
    let (mut out, mut cur, mut depth) = (Vec::new(), String::new(), 0i32);
    for c in src.chars() {
        match c {
            '{' | '(' => depth += 1,
            '}' | ')' => {
                if depth == 0 {
                    continue;
                }
                depth -= 1
            }
            _ => {}
        }
        if c == ';' && depth == 0 {
            out.push(
                std::mem::take(&mut cur)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        } else {
            cur.push(c);
        }
    }
    out
}

fn c_decl(
    n: &CNames,
    s: &str,
    owner: &str,
    kinds: &mut BTreeMap<String, Sig>,
    field: bool,
) -> Decl {
    let s = s.replace("struct ", "");
    if let Some(i) = s.find("(*") {
        let close = i + s[i..].find(')').expect("a declarator");
        let name = s[i + 2..close].trim().to_string();
        let after = s[close + 1..].trim();
        let before = s[..i].trim();
        if after.starts_with('(') {
            let params = &after[1..after.rfind(')').expect("parameters")];
            let kind = format!("{owner}_{name}");
            let sig = c_sig(n, before, params, &kind, kinds);
            kinds.insert(kind.clone(), sig);
            return Decl {
                name,
                ty: Ty::Fn(kind),
                fixed: None,
            };
        }
        let len: usize = after
            .trim_matches(|c| c == '[' || c == ']')
            .parse()
            .expect("an array's length");
        let konst = before.starts_with("const ");
        let base = n.base(before.trim_start_matches("const ").trim());
        return Decl {
            name,
            ty: Ty::Ptr(konst, Box::new(Ty::Arr(Box::new(base), len))),
            fixed: None,
        };
    }
    let s = s.replace('*', " * ");
    let mut words: Vec<&str> = s.split_whitespace().collect();
    let mut last = words.pop().expect("a name").to_string();
    let mut arr = None;
    if let Some(i) = last.find('[') {
        arr = Some(
            last[i + 1..last.len() - 1]
                .parse::<usize>()
                .expect("an array's length"),
        );
        last.truncate(i);
    }
    let mut konst = false;
    let mut ty: Option<Ty> = None;
    for w in words {
        match (w, &ty) {
            ("const", _) => konst = true,
            ("*", Some(t)) => {
                ty = Some(Ty::Ptr(konst, Box::new(t.clone())));
                konst = false;
            }
            (w, None) => ty = Some(n.base(w)),
            (w, Some(_)) => panic!("{owner}: unread `{w}` in `{s}`"),
        }
    }
    let ty = ty.expect("a type");
    match arr {
        Some(len) if field => Decl {
            name: last,
            ty: Ty::Arr(Box::new(ty), len),
            fixed: None,
        },
        Some(len) => Decl {
            name: last,
            ty: Ty::Ptr(konst, Box::new(ty)),
            fixed: Some(len),
        },
        None => Decl {
            name: last,
            ty,
            fixed: None,
        },
    }
}

fn c_sig(
    n: &CNames,
    ret: &str,
    params: &str,
    owner: &str,
    kinds: &mut BTreeMap<String, Sig>,
) -> Sig {
    let ret = c_decl(n, &format!("{ret} ret"), owner, kinds, false).ty;
    let params = split_top(params, ',')
        .into_iter()
        .filter(|p| p != "void")
        .map(|p| c_decl(n, &p, owner, kinds, false))
        .collect();
    Sig { ret, params }
}

fn c_fields(n: &CNames, body: &str, owner: &str, kinds: &mut BTreeMap<String, Sig>) -> Vec<Decl> {
    let mut out = Vec::new();
    for f in body.split(';').map(str::trim).filter(|f| !f.is_empty()) {
        let parts = split_top(f, ',');
        let first = &parts[0];
        let head = first.replace('*', " * ");
        let words: Vec<&str> = head.split_whitespace().collect();
        let base: Vec<&str> = words
            .iter()
            .take_while(|w| **w == "const" || **w == "struct")
            .copied()
            .collect();
        let base = format!("{} {}", base.join(" "), words[base.len()]);
        out.push(c_decl(n, first, owner, kinds, true));
        for p in &parts[1..] {
            out.push(c_decl(n, &format!("{base} {p}"), owner, kinds, true));
        }
    }
    out
}

pub fn headers(zgx: &Path) -> Vec<PathBuf> {
    let dir = zgx.join("crates/zgx-c/include");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("zgx's headers at {}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "h"))
        .collect();
    files.sort();
    files
}

pub fn c_api(zgx: &Path, api: &mut Api) {
    let mut src = String::new();
    for p in headers(zgx) {
        let text = read(&p);
        defines(&text, &mut api.defines);
        src.push_str(&strip_c(&text));
        src.push('\n');
    }
    let stmts = statements(&src);
    let mut n = CNames {
        opaque: BTreeSet::new(),
        structs: BTreeSet::new(),
        kinds: BTreeSet::new(),
        aliases: BTreeMap::new(),
    };
    for s in &stmts {
        if let Some(t) = s.strip_prefix("struct ").filter(|t| t.contains('{')) {
            let name = t[..t.find('{').unwrap()].trim().to_string();
            n.structs.insert(name);
            continue;
        }
        let Some(t) = s.strip_prefix("typedef ") else {
            continue;
        };
        if t.starts_with("struct") && t.contains('{') {
            n.structs
                .insert(t[t.rfind('}').unwrap() + 1..].trim().into());
        } else if t.starts_with("struct ") {
            n.opaque.insert(t.split_whitespace().last().unwrap().into());
        } else if let Some(i) = t.find("(*") {
            n.kinds
                .insert(t[i + 2..i + t[i..].find(')').unwrap()].trim().into());
        } else {
            let w: Vec<&str> = t.split_whitespace().collect();
            n.aliases
                .insert(w[w.len() - 1].into(), w[..w.len() - 1].join(" "));
        }
    }
    let defined: Vec<String> = n.structs.iter().cloned().collect();
    for d in defined {
        n.opaque.remove(&d);
    }
    for s in &stmts {
        if let Some(t) = s.strip_prefix("typedef ") {
            if t.starts_with("struct") && t.contains('{') {
                let name = t[t.rfind('}').unwrap() + 1..].trim().to_string();
                let body = &t[t.find('{').unwrap() + 1..t.rfind('}').unwrap()];
                let fields = c_fields(&n, body, &name, &mut api.kinds);
                api.structs.insert(name, fields);
            } else if let Some(i) = t.find("(*") {
                let close = i + t[i..].find(')').unwrap();
                let name = t[i + 2..close].trim().to_string();
                let rest = t[close + 1..].trim();
                let sig = c_sig(&n, &t[..i], &rest[1..rest.len() - 1], &name, &mut api.kinds);
                api.kinds.insert(name, sig);
            }
            continue;
        }
        if let Some(t) = s.strip_prefix("struct ").filter(|t| t.contains('{')) {
            let name = t[..t.find('{').unwrap()].trim().to_string();
            let body = &t[t.find('{').unwrap() + 1..t.rfind('}').unwrap()];
            let fields = c_fields(&n, body, &name, &mut api.kinds);
            api.structs.insert(name, fields);
            continue;
        }
        if s.starts_with("enum") {
            enumerators(s, &mut api.defines);
            continue;
        }
        if s.is_empty() {
            continue;
        }
        let open = s
            .find('(')
            .unwrap_or_else(|| panic!("an unread declaration: {s}"));
        let head = &s[..open];
        let name_at = head
            .rfind(|c: char| !(c.is_alphanumeric() || c == '_'))
            .map_or(0, |i| i + 1);
        let name = head[name_at..].to_string();
        let params = &s[open + 1..s.rfind(')').unwrap()];
        let sig = c_sig(&n, &head[..name_at], params, &name, &mut api.kinds);
        api.funcs.push(Func {
            name,
            sig,
            feature: None,
        });
    }
}

pub fn features(zgx: &Path, api: &mut Api) {
    let src = zgx.join("crates/zgx-c/src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    let mut gated: BTreeMap<PathBuf, String> = BTreeMap::new();
    for f in &files {
        let text = read(f);
        let lines: Vec<&str> = text.lines().collect();
        for (i, l) in lines.iter().enumerate() {
            let Some(feature) = l
                .trim()
                .strip_prefix("#[cfg(feature = \"")
                .and_then(|r| r.strip_suffix("\")]"))
            else {
                continue;
            };
            let Some(next) = lines.get(i + 1) else {
                continue;
            };
            let next = next.trim();
            let Some(m) = next
                .strip_prefix("pub mod ")
                .or_else(|| next.strip_prefix("mod "))
                .and_then(|r| r.strip_suffix(';'))
            else {
                continue;
            };
            let dir = if f
                .file_name()
                .is_some_and(|n| n == "lib.rs" || n == "mod.rs")
            {
                f.parent().unwrap().to_path_buf()
            } else {
                f.with_extension("")
            };
            gated.insert(dir.join(m), feature.to_string());
        }
    }
    let mut defined: BTreeMap<String, Option<String>> = BTreeMap::new();
    for f in &files {
        let text = read(f);
        let feature = gated
            .iter()
            .find(|(m, _)| f.with_extension("").starts_with(m))
            .map(|(_, x)| x.clone());
        for l in text.lines() {
            if let Some(i) = l.find("extern \"C\" fn zgx_") {
                let name: String = l[i + 14..]
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                defined.insert(name, feature.clone());
            }
        }
    }
    for f in &mut api.funcs {
        f.feature = defined.get(&f.name).cloned().flatten();
    }
}
