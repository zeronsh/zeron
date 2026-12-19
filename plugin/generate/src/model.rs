use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ty {
    Prim(&'static str),
    Size,
    Void,
    Ptr(bool, Box<Ty>),
    Arr(Box<Ty>, usize),
    Struct(String),
    Opaque(String),
    Fn(String),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Decl {
    pub name: String,
    pub ty: Ty,
    pub fixed: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sig {
    pub ret: Ty,
    pub params: Vec<Decl>,
}

pub struct Func {
    pub name: String,
    pub sig: Sig,
    pub feature: Option<String>,
}

#[derive(Default)]
pub struct Api {
    pub structs: BTreeMap<String, Vec<Decl>>,
    pub kinds: BTreeMap<String, Sig>,
    pub funcs: Vec<Func>,
    pub defines: BTreeMap<String, String>,
}

pub const TAG_CONVERTED_STRUCTS: &[&str] = &["zgx_prop", "zgx_anime_value", "zgx_message_arg"];

pub const STRUCTS_SPECIAL_RS_CONVERTS_WITH: &[&str] = &[
    "zgx_key_binding",
    "zgx_form_field",
    "zgx_grid_column",
    "zgx_palette_command",
    "rs_RawBackgroundLayer",
    "zgx_str",
];

pub struct SetByTheHost {
    pub function: &'static str,
    pub kind: &'static str,
    pub for_the_plugin_alone: &'static str,
}

pub const SET_BY_THE_HOST: &[SetByTheHost] = &[SetByTheHost {
    function: "zgx_fn_resolver",
    kind: "zgx_fn_resolve",
    for_the_plugin_alone: "set_resolver_of_the_plugin",
}];

pub const COUNTS: &[(&str, &str, &str)] = &[
    ("zgx_keys", "out", "count as usize"),
    ("rs_native_KeysFn", "out", "count as usize"),
    ("rs_containers_HeightsFn", "out", "count as usize"),
    ("rs_containers_StickyFn", "out", "count as usize"),
    ("rs_media_ViewFn", "out", "16"),
    ("rs_media_ParamsFn", "out", "16"),
    ("rs_events_DragFn", "payload", "1"),
    ("zgx_anime_clean", "props", "count as usize"),
    ("zgx_bus_duck", "states", "4"),
    ("zgx_bus_add_binaural", "states", "2"),
    ("zgx_drag_fn", "payload", "1"),
    ("zgx_term_options", "env", "2 * v.env_len as usize"),
    ("zgx_session_options", "env", "2 * v.env_len as usize"),
    ("zgx_clipboard", "types", "2 * v.type_count as usize"),
    ("zgx_request", "headers", "2 * v.header_count as usize"),
    ("zgx_response", "headers", "2 * v.header_count as usize"),
];

pub fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

pub fn rust_files(dir: &Path, into: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            rust_files(&p, into);
        } else if p.extension().is_some_and(|e| e == "rs") {
            into.push(p);
        }
    }
}

pub fn prim(word: &str) -> Option<Ty> {
    Some(match word {
        "uint8_t" | "char" | "u8" => Ty::Prim("u8"),
        "int8_t" | "i8" => Ty::Prim("i8"),
        "uint16_t" | "u16" => Ty::Prim("u16"),
        "int16_t" | "i16" => Ty::Prim("i16"),
        "uint32_t" | "u32" => Ty::Prim("u32"),
        "int32_t" | "i32" => Ty::Prim("i32"),
        "uint64_t" | "u64" => Ty::Prim("u64"),
        "int64_t" | "i64" => Ty::Prim("i64"),
        "float" | "f32" => Ty::Prim("f32"),
        "double" | "f64" => Ty::Prim("f64"),
        "bool" => Ty::Prim("bool"),
        "size_t" | "usize" => Ty::Size,
        "void" | "c_void" => Ty::Void,
        _ => return None,
    })
}

pub fn split_top(s: &str, sep: char) -> Vec<String> {
    let (mut out, mut cur, mut depth) = (Vec::new(), String::new(), 0i32);
    for c in s.chars() {
        match c {
            '(' | '[' | '{' | '<' => depth += 1,
            ')' | ']' | '}' | '>' => depth -= 1,
            _ => {}
        }
        if c == sep && depth == 0 {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out.into_iter()
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty())
        .collect()
}
