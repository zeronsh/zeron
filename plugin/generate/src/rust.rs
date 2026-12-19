use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::model::{Api, Decl, Sig, Ty, prim, read, rust_files, split_top};

fn strip_rust(src: &str) -> String {
    src.lines()
        .map(|l| {
            if l.trim_start().starts_with("//") {
                ""
            } else {
                l.split(" // ").next().unwrap()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn rs_ty(s: &str, structs: &BTreeSet<String>) -> Ty {
    let s = s.trim();
    if let Some(r) = s.strip_prefix("*const ") {
        return Ty::Ptr(true, Box::new(rs_ty(r, structs)));
    }
    if let Some(r) = s.strip_prefix("*mut ") {
        return Ty::Ptr(false, Box::new(rs_ty(r, structs)));
    }
    if let Some(r) = s.strip_prefix('[') {
        let r = r.strip_suffix(']').unwrap();
        let (t, len) = r.rsplit_once(';').unwrap();
        return Ty::Arr(Box::new(rs_ty(t, structs)), len.trim().parse().unwrap());
    }
    if let Some(inner) = s.strip_prefix("Option<").and_then(|r| r.strip_suffix('>')) {
        return rs_ty(inner, structs);
    }
    let last = s.rsplit("::").next().unwrap();
    if let Some(t) = prim(last) {
        return t;
    }
    if structs.contains(last) {
        Ty::Struct(format!("rs_{last}"))
    } else {
        Ty::Opaque(last.into())
    }
}

fn closing_paren(s: &str) -> usize {
    let mut depth = 0;
    s.char_indices()
        .find(|(_, c)| {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            depth == 0
        })
        .unwrap()
        .0
}

pub fn rust_api(zgx: &Path, api: &mut Api) {
    let dir = zgx.join("crates/zgx-script/src");
    let mut files = vec![dir.join("native.rs")];
    rust_files(&dir.join("native"), &mut files);
    let texts: Vec<(PathBuf, String)> = files
        .iter()
        .map(|f| (f.clone(), strip_rust(&read(f))))
        .collect();
    let mut names = BTreeSet::new();
    let mut bodies = Vec::new();
    for (_, t) in &texts {
        let mut rest = t.as_str();
        while let Some(i) = rest.find("#[repr(C)]") {
            rest = &rest[i + 10..];
            let Some(s) = rest.find("pub struct ") else {
                break;
            };
            if rest[..s].lines().any(|l| {
                let l = l.trim();
                !l.is_empty() && !l.starts_with("#[")
            }) {
                continue;
            }
            let after = &rest[s + 11..];
            let name: String = after
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            let after = after[name.len()..].trim_start();
            if !after.starts_with('{') {
                continue;
            }
            let body = &after[1..after.find("\n}").or_else(|| after.find('}')).unwrap()];
            assert!(
                names.insert(name.clone()),
                "two zgx-script structs named {name}"
            );
            bodies.push((name, body.to_string()));
        }
    }
    for (name, body) in bodies {
        let fields = split_top(&body, ',')
            .into_iter()
            .filter(|f| !f.starts_with("#["))
            .map(|f| {
                let f = f.trim_start_matches("pub ");
                let (n, t) = f
                    .split_once(':')
                    .unwrap_or_else(|| panic!("{name}: a field `{f}`"));
                Decl {
                    name: n.trim().into(),
                    ty: rs_ty(t, &names),
                    fixed: None,
                }
            })
            .collect();
        api.structs.insert(format!("rs_{name}"), fields);
    }
    for (path, t) in &texts {
        let rel = path.strip_prefix(&dir).unwrap().with_extension("");
        let mut module: Vec<String> = rel
            .iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        if let Some(parent) = texts
            .iter()
            .find(|(p, _)| p.with_extension("") == path.parent().unwrap())
        {
            let m = module.last().unwrap().clone();
            if parent.1.contains(&format!("\nmod {m};")) {
                module.pop();
            }
        }
        let lines: Vec<&str> = t.lines().collect();
        let mut i = 0;
        while i < lines.len() {
            let l = lines[i];
            if !l.trim_start().starts_with("pub type ") {
                i += 1;
                continue;
            }
            let mut decl = l.trim_start().to_string();
            let mut j = i;
            while !(decl.trim_end().ends_with(';')
                && decl.matches('(').count() == decl.matches(')').count())
            {
                j += 1;
                decl.push(' ');
                decl.push_str(lines[j].trim());
            }
            i = j + 1;
            let Some(eq) = decl.find("= unsafe extern \"C\" fn") else {
                continue;
            };
            let name = decl[9..eq].trim().to_string();
            let rest = &decl[eq + 22..];
            let open = rest.find('(').unwrap();
            let close = open + closing_paren(&rest[open..]);
            let params: Vec<Decl> = split_top(&rest[open + 1..close], ',')
                .into_iter()
                .map(|p| {
                    let (n, t) = p.split_once(':').unwrap();
                    Decl {
                        name: n.trim().into(),
                        ty: rs_ty(t, &names),
                        fixed: None,
                    }
                })
                .collect();
            let ret = rest[close + 1..].trim().trim_end_matches(';').trim();
            let ret = ret
                .strip_prefix("->")
                .map_or(Ty::Void, |r| rs_ty(r, &names));
            if !params.iter().any(|p| p.name == "data") {
                continue;
            }
            let short: Vec<&str> = module
                .iter()
                .map(String::as_str)
                .filter(|m| *m != "native" && *m != "areas")
                .collect();
            let kind = format!(
                "rs_{}_{name}",
                if short.is_empty() {
                    "native".to_string()
                } else {
                    short.join("_")
                }
            );
            api.kinds.insert(kind, Sig { ret, params });
        }
    }
    let kinds: Vec<String> = api
        .kinds
        .keys()
        .filter(|k| k.starts_with("rs_"))
        .cloned()
        .collect();
    for (name, fields) in api.structs.iter_mut().filter(|(k, _)| k.starts_with("rs_")) {
        for d in fields {
            if let Ty::Opaque(n) = &d.ty {
                let found: Vec<&String> = kinds
                    .iter()
                    .filter(|k| k.ends_with(&format!("_{n}")))
                    .collect();
                match found.as_slice() {
                    [k] => d.ty = Ty::Fn((*k).clone()),
                    [] => {}
                    _ => panic!("{name}.{}: which {n}?", d.name),
                }
            }
        }
    }
    let mut same: BTreeMap<String, String> = BTreeMap::new();
    loop {
        let mut changed = false;
        for (r, rf) in api.structs.iter().filter(|(k, _)| k.starts_with("rs_")) {
            if same.contains_key(r) {
                continue;
            }
            let rf: Vec<Decl> = rf
                .iter()
                .map(|d| Decl {
                    ty: renamed(&d.ty, &same),
                    ..d.clone()
                })
                .collect();
            if let Some((c, _)) = api
                .structs
                .iter()
                .find(|(c, cf)| !c.starts_with("rs_") && loosely(cf) == loosely(&rf))
            {
                same.insert(r.clone(), c.clone());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    for fields in api.structs.values_mut() {
        for d in fields {
            d.ty = renamed(&d.ty, &same);
        }
    }
    for sig in api.kinds.values_mut() {
        sig.ret = renamed(&sig.ret, &same);
        for d in &mut sig.params {
            d.ty = renamed(&d.ty, &same);
        }
    }
    for r in same.keys() {
        api.structs.remove(r);
    }
}

fn renamed(t: &Ty, same: &BTreeMap<String, String>) -> Ty {
    match t {
        Ty::Struct(s) => Ty::Struct(same.get(s).cloned().unwrap_or_else(|| s.clone())),
        Ty::Ptr(k, t) => Ty::Ptr(*k, Box::new(renamed(t, same))),
        Ty::Arr(t, n) => Ty::Arr(Box::new(renamed(t, same)), *n),
        t => t.clone(),
    }
}

fn loosely(fields: &[Decl]) -> Vec<(String, Ty)> {
    fn bare(t: &Ty) -> Ty {
        match t {
            Ty::Ptr(_, t) => Ty::Ptr(false, Box::new(bare(t))),
            Ty::Arr(t, n) => Ty::Arr(Box::new(bare(t)), *n),
            Ty::Opaque(_) => Ty::Void,
            t => t.clone(),
        }
    }
    fields
        .iter()
        .map(|d| (d.name.clone(), bare(&d.ty)))
        .collect()
}

pub fn resolvable_kinds(zgx: &Path) -> Vec<String> {
    let path = zgx.join("crates/zgx-script/src/native/fn_kinds.rs");
    let text = strip_rust(&read(&path));
    let start = text
        .find("kinds! {")
        .unwrap_or_else(|| panic!("{} lists no kinds! {{ … }}", path.display()));
    let body = &text[start..start + text[start..].find("\n}").expect("kinds! closed")];
    let mut names = Vec::new();
    let mut rest = body;
    while let Some(at) = rest.find("c\"") {
        rest = &rest[at + 2..];
        let end = rest.find('"').expect("a closed C string");
        names.push(rest[..end].to_string());
        rest = &rest[end + 1..];
    }
    assert!(!names.is_empty(), "{} names no kinds", path.display());
    names
}
