use crate::model::{Api, TAG_CONVERTED_STRUCTS, Ty};

impl Api {
    pub fn guest(&self, t: &Ty) -> (u32, u32) {
        match t {
            Ty::Prim("u8" | "i8" | "bool") => (1, 1),
            Ty::Prim("u16" | "i16") => (2, 2),
            Ty::Prim("u32" | "i32" | "f32") => (4, 4),
            Ty::Prim(_) | Ty::Size => (8, 8),
            Ty::Ptr(..) | Ty::Fn(_) => (4, 4),
            Ty::Arr(t, n) => {
                let (s, a) = self.guest(t);
                (s * *n as u32, a)
            }
            Ty::Struct(s) => {
                let (mut off, mut align) = (0u32, 1u32);
                for d in &self.structs[s] {
                    let (fs, fa) = self.guest(&d.ty);
                    off = off.next_multiple_of(fa) + fs;
                    align = align.max(fa);
                }
                (off.next_multiple_of(align), align)
            }
            Ty::Void | Ty::Opaque(_) => panic!("no size: {t:?}"),
        }
    }

    pub fn offsets(&self, s: &str) -> Vec<u32> {
        let mut off = 0u32;
        self.structs[s]
            .iter()
            .map(|d| {
                let (fs, fa) = self.guest(&d.ty);
                off = off.next_multiple_of(fa);
                let at = off;
                off += fs;
                at
            })
            .collect()
    }

    pub fn flat(&self, t: &Ty) -> bool {
        match t {
            Ty::Prim(_) => true,
            Ty::Arr(t, _) => self.flat(t),
            Ty::Struct(s) => {
                !TAG_CONVERTED_STRUCTS.contains(&s.as_str())
                    && self.structs[s].iter().all(|d| self.flat(&d.ty))
            }
            _ => false,
        }
    }
}

pub fn host(t: &Ty) -> String {
    match t {
        Ty::Prim(p) => p.to_string(),
        Ty::Size => "usize".into(),
        Ty::Void => "()".into(),
        Ty::Ptr(..) | Ty::Fn(_) | Ty::Opaque(_) => "*mut c_void".into(),
        Ty::Arr(t, n) => format!("[{}; {n}]", host(t)),
        Ty::Struct(s) => format!("H_{s}"),
    }
}

pub fn field_name(n: &str) -> String {
    match n {
        "type" | "ref" | "loop" | "move" | "fn" | "mod" | "use" | "match" | "box" | "self"
        | "where" | "in" | "as" | "impl" | "struct" | "enum" | "const" | "static" | "let"
        | "mut" | "pub" | "crate" | "super" | "true" | "false" | "return" | "dyn" | "trait"
        | "unsafe" | "extern" | "while" | "for" | "if" | "else" | "break" | "continue"
        | "async" | "await" | "yield" | "macro" | "override" | "priv" | "virtual" | "final"
        | "abstract" | "become" | "do" | "typeof" | "unsized" | "try" | "gen" | "e" | "r" | "l"
        | "f" | "inside" | "caller" | "key" | "plugin" | "gd" | "gu" | "args" | "back" | "ret"
        | "sret" | "at" | "v" | "k" | "g" | "h" | "n" | "i" => format!("{n}_"),
        n => n.into(),
    }
}

pub fn wasm(t: &Ty) -> &'static str {
    match t {
        Ty::Prim("u64" | "i64") | Ty::Size => "i64",
        Ty::Prim("f32") => "f32",
        Ty::Prim("f64") => "f64",
        _ => "i32",
    }
}

pub fn wasm_rust(w: &str) -> &'static str {
    match w {
        "i32" => "u32",
        "i64" => "u64",
        "f32" => "f32",
        _ => "f64",
    }
}

pub fn singular(n: &str) -> String {
    n.strip_suffix("ies")
        .map(|s| format!("{s}y"))
        .or_else(|| n.strip_suffix('s').map(str::to_string))
        .unwrap_or_else(|| n.to_string())
}

pub fn is_count_name(n: &str) -> bool {
    matches!(n, "len" | "count" | "n" | "cap") || n.ends_with("_len") || n.ends_with("_count")
}

pub fn val(t: &Ty, x: &str) -> String {
    match t {
        Ty::Prim("u64" | "i64") => format!("Val::I64({x} as i64)"),
        Ty::Prim("f32") => format!("Val::F32({x}.to_bits())"),
        Ty::Prim("f64") => format!("Val::F64({x}.to_bits())"),
        _ => format!("Val::I32({x} as i32)"),
    }
}

pub fn odin(t: &Ty) -> String {
    match t {
        Ty::Prim(p) => p.to_string(),
        Ty::Size => "uint".into(),
        Ty::Ptr(..) | Ty::Fn(_) | Ty::Opaque(_) => "rawptr".into(),
        Ty::Arr(t, n) => format!("[{n}]{}", odin(t)),
        Ty::Struct(s) => format!("G_{s}"),
        Ty::Void => unreachable!(),
    }
}
