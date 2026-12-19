use std::collections::BTreeSet;
use std::fmt::Write;

use crate::layout::{field_name, host, is_count_name, odin, singular, val, wasm, wasm_rust};
use crate::model::{Api, COUNTS, Decl, Func, SET_BY_THE_HOST, Sig, TAG_CONVERTED_STRUCTS, Ty};

#[derive(Default)]
pub struct Out {
    pub wanted: BTreeSet<(String, bool)>,
    made: BTreeSet<(String, bool)>,
    pub converters: String,
    pub mirrors: BTreeSet<String>,
    pub problems: Vec<String>,
}

struct Group {
    fns: Vec<usize>,
    free: Option<usize>,
    data: usize,
    user: Option<usize>,
}

fn groups(params: &[Decl], owner: &str, problems: &mut Vec<String>) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    let mut pending = Vec::new();
    let mut free = None;
    for (i, d) in params.iter().enumerate() {
        match &d.ty {
            Ty::Fn(_) if d.name == "free" => match out.last_mut() {
                Some(g) if g.free.is_none() && g.user.unwrap_or(g.data) + 1 == i => {
                    g.free = Some(i)
                }
                _ => free = Some(i),
            },
            Ty::Fn(_) => pending.push(i),
            Ty::Ptr(false, t)
                if **t == Ty::Void && (d.name == "data" || d.name.ends_with("_data")) =>
            {
                let user = params
                    .get(i + 1)
                    .filter(|u| u.name == "user")
                    .map(|_| i + 1);
                out.push(Group {
                    fns: std::mem::take(&mut pending),
                    free: free.take(),
                    data: i,
                    user,
                });
            }
            _ => {}
        }
    }
    if free.is_some() {
        problems.push(format!("{owner}: `free` with no data"));
    }
    if !pending.is_empty() {
        problems.push(format!(
            "{owner}: functions with no data: {:?}",
            pending.iter().map(|i| &params[*i].name).collect::<Vec<_>>()
        ));
    }
    for g in &out {
        if g.fns.len() > 8 {
            problems.push(format!("{owner}: more than eight functions with one data"));
        }
    }
    out
}

fn pad8(fns: &[String]) -> String {
    let mut v = fns.to_vec();
    v.resize(8, "0".into());
    v.join(", ")
}

impl Api {
    fn counted(&self, owner: &str, params: &[Decl], i: usize) -> Option<String> {
        let d = &params[i];
        if let Some((_, _, e)) = COUNTS.iter().find(|(o, p, _)| *o == owner && *p == d.name) {
            return Some(e.to_string());
        }
        if let Some(n) = d.fixed {
            return Some(n.to_string());
        }
        let s = singular(&d.name);
        for (j, p) in params.iter().enumerate().skip(i + 1).take(4) {
            if p.ty != Ty::Size {
                continue;
            }
            let named = p.name == format!("{}_len", d.name)
                || p.name == format!("{}_count", d.name)
                || p.name == format!("{s}_count");
            if named || (j == i + 1 && is_count_name(&p.name)) {
                return Some(format!("{} as usize", field_name(&p.name)));
            }
        }
        None
    }

    fn field_count(&self, s: &str, i: usize) -> Option<String> {
        let fields = &self.structs[s];
        let d = &fields[i];
        if let Some((_, _, e)) = COUNTS.iter().find(|(o, p, _)| *o == s && *p == d.name) {
            return Some(e.to_string());
        }
        let sg = singular(&d.name);
        for (j, p) in fields.iter().enumerate() {
            if p.ty != Ty::Size {
                continue;
            }
            let named = p.name == format!("{}_len", d.name)
                || p.name == format!("{}_count", d.name)
                || p.name == format!("{sg}_count");
            if named || (j == i + 1 && matches!(p.name.as_str(), "len" | "count")) {
                return Some(format!("v.{} as usize", field_name(&p.name)));
            }
        }
        None
    }

    fn ptr_in(&self, out: &mut Out, owner: &str, t: &Ty, g: &str, n: Option<&str>) -> String {
        match t {
            Ty::Void | Ty::Opaque(_) => format!("e.handle({g})"),
            t if self.flat(t) => format!("e.ptr({g})"),
            Ty::Struct(s) => {
                out.wanted.insert((s.clone(), true));
                let (size, _) = self.guest(t);
                let n = n.unwrap_or("1");
                format!("e.array({g}, {n}, {size}, |e, at| g_{s}(e, at))")
            }
            Ty::Size => {
                let Some(n) = n else {
                    out.problems.push(format!("{owner}: sizes uncounted"));
                    return "ptr::null_mut()".into();
                };
                format!("e.array({g}, {n}, 8, |e, at| e.rd::<u64>(at) as usize)")
            }
            Ty::Ptr(_, inner) => {
                let Some(n) = n else {
                    out.problems.push(format!("{owner}: pointers uncounted"));
                    return "ptr::null_mut()".into();
                };
                let each = self.ptr_in(out, owner, inner, "e.rd::<u32>(at)", None);
                format!("e.array({g}, {n}, 4, |e, at| {each})")
            }
            t => {
                out.problems
                    .push(format!("{owner}: a pointer to {t:?} from a plugin"));
                "ptr::null_mut()".into()
            }
        }
    }

    fn ptr_out(&self, out: &mut Out, owner: &str, t: &Ty, p: &str, n: Option<&str>) -> String {
        match t {
            Ty::Void | Ty::Opaque(_) => format!("e.hold({p})"),
            _ => {
                let Some(n) = n else {
                    out.problems.push(format!(
                        "{owner}: a pointer to {t:?} for a plugin, uncounted"
                    ));
                    return "0".into();
                };
                let (size, align) = self.guest(t);
                if self.flat(t) {
                    return format!("e.out({p}, ({n}) * {size}, {align})");
                }
                match t {
                    Ty::Struct(s) => {
                        out.wanted.insert((s.clone(), false));
                        format!(
                            "e.out_with({p}, {n}, {size}, {align}, |e, v: &H_{s}, at| h_{s}(e, v, at))"
                        )
                    }
                    Ty::Size => format!(
                        "e.out_with({p}, {n}, 8, 8, |e, v: &usize, at| e.wr(at, *v as u64))"
                    ),
                    Ty::Ptr(_, inner) if matches!(**inner, Ty::Void | Ty::Opaque(_)) => format!(
                        "e.out_with({p}, {n}, 4, 4, |e, v: &*mut c_void, at| {{ let h = e.hold(*v); e.wr(at, h) }})"
                    ),
                    t => {
                        out.problems
                            .push(format!("{owner}: a pointer to {t:?} for a plugin"));
                        "0".into()
                    }
                }
            }
        }
    }

    pub fn converters(&self, out: &mut Out) {
        while let Some(w) = out.wanted.iter().find(|w| !out.made.contains(*w)).cloned() {
            out.made.insert(w.clone());
            let (s, to_host) = w;
            if TAG_CONVERTED_STRUCTS.contains(&s.as_str()) {
                if !to_host && s == "zgx_message_arg" {
                    out.problems
                        .push(format!("{s} for a plugin: not converted"));
                }
                continue;
            }
            let code = if to_host {
                self.converter_to_host(out, &s)
            } else {
                self.converter_to_guest(out, &s)
            };
            out.converters.push_str(&code);
        }
    }

    fn converter_to_host(&self, out: &mut Out, s: &str) -> String {
        let fields = self.structs[s].clone();
        let offs = self.offsets(s);
        let mut code = String::new();
        let gs = groups(&fields, s, &mut out.problems);
        writeln!(
            code,
            "pub(super) unsafe fn g_{s}(e: &mut Edge, at: u32) -> H_{s} {{"
        )
        .unwrap();
        writeln!(
            code,
            "    let mut v: H_{s} = unsafe {{ std::mem::zeroed() }};"
        )
        .unwrap();
        writeln!(code, "    unsafe {{").unwrap();
        let mut later = String::new();
        for (i, d) in fields.iter().enumerate() {
            let f = field_name(&d.name);
            let at = format!("at + {}", offs[i]);
            match &d.ty {
                t if self.flat(t) => writeln!(code, "        v.{f} = e.rd({at});").unwrap(),
                Ty::Size => writeln!(code, "        v.{f} = e.rd::<u64>({at}) as usize;").unwrap(),
                Ty::Struct(x) => {
                    out.wanted.insert((x.clone(), true));
                    writeln!(code, "        v.{f} = g_{x}(e, {at});").unwrap()
                }
                Ty::Arr(t, n) => {
                    let each = self.ptr_in(
                        out,
                        &format!("{s}.{}", d.name),
                        match &**t {
                            Ty::Ptr(_, p) => p,
                            t => t,
                        },
                        "e.rd::<u32>(at)",
                        None,
                    );
                    let (size, _) = self.guest(t);
                    writeln!(code, "        for i in 0..{n} {{ let at = {at} + i * {size}; v.{f}[i as usize] = {each}; }}").unwrap()
                }
                Ty::Fn(_) => {}
                Ty::Ptr(false, t)
                    if **t == Ty::Void && gs.iter().any(|g| g.data == i || g.user == Some(i)) => {}
                Ty::Ptr(_, t) => {
                    let n = self.field_count(s, i);
                    let conv = self.ptr_in(
                        out,
                        &format!("{s}.{}", d.name),
                        t,
                        &format!("e.rd::<u32>({at})"),
                        n.as_deref(),
                    );
                    writeln!(later, "        v.{f} = {conv};").unwrap()
                }
                t => out
                    .problems
                    .push(format!("{s}.{}: {t:?} from a plugin", d.name)),
            }
        }
        code.push_str(&later);
        for g in &gs {
            let fns: Vec<String> = g
                .fns
                .iter()
                .map(|&i| format!("e.rd::<u32>(at + {})", offs[i]))
                .collect();
            let user = g
                .user
                .map_or("0".into(), |u| format!("e.rd::<u32>(at + {})", offs[u]));
            let data = format!("e.rd::<u32>(at + {})", offs[g.data]);
            let make = match g.free {
                Some(fi) => format!(
                    "Calls::make(e.plugin(), [{}], {data}, {user}, e.rd::<u32>(at + {}))",
                    pad8(&fns),
                    offs[fi]
                ),
                None => format!(
                    "Calls::shared(e.plugin(), [{}], {data}, {user})",
                    pad8(&fns)
                ),
            };
            writeln!(code, "        let calls = {make};").unwrap();
            for (k, &i) in g.fns.iter().enumerate() {
                let Ty::Fn(kind) = &fields[i].ty else {
                    unreachable!()
                };
                writeln!(
                    code,
                    "        v.{} = if e.rd::<u32>(at + {}) == 0 {{ ptr::null_mut() }} else {{ t_{kind}::<{k}> as *mut c_void }};",
                    field_name(&fields[i].name),
                    offs[i]
                )
                .unwrap();
            }
            if let Some(fi) = g.free {
                writeln!(
                    code,
                    "        v.{} = free_calls as *mut c_void;",
                    field_name(&fields[fi].name)
                )
                .unwrap();
            }
            writeln!(
                code,
                "        v.{} = calls;",
                field_name(&fields[g.data].name)
            )
            .unwrap();
        }
        writeln!(code, "    }}\n    v\n}}\n").unwrap();
        code
    }

    fn converter_to_guest(&self, out: &mut Out, s: &str) -> String {
        let fields = self.structs[s].clone();
        let offs = self.offsets(s);
        let mut code = String::new();
        writeln!(
            code,
            "pub(super) unsafe fn h_{s}(e: &mut Edge, v: &H_{s}, at: u32) {{"
        )
        .unwrap();
        writeln!(code, "    unsafe {{").unwrap();
        for (i, d) in fields.iter().enumerate() {
            let f = field_name(&d.name);
            let at = format!("at + {}", offs[i]);
            match &d.ty {
                t if self.flat(t) => writeln!(code, "        e.wr({at}, v.{f});").unwrap(),
                Ty::Size => writeln!(code, "        e.wr({at}, v.{f} as u64);").unwrap(),
                Ty::Struct(x) => {
                    out.wanted.insert((x.clone(), false));
                    writeln!(code, "        h_{x}(e, &v.{f}, {at});").unwrap()
                }
                Ty::Arr(t, n) if matches!(&**t, Ty::Ptr(_, p) if matches!(**p, Ty::Void | Ty::Opaque(_))) => {
                    writeln!(code, "        for i in 0..{n} {{ let h = e.hold(v.{f}[i]); e.wr({at} + i as u32 * 4, h); }}").unwrap()
                }
                Ty::Ptr(_, t) => {
                    let n = self.field_count(s, i);
                    let conv = self.ptr_out(out, &format!("{s}.{}", d.name), t, &format!("v.{f}"), n.as_deref());
                    writeln!(code, "        {{ let g = {conv}; e.wr({at}, g); }}").unwrap()
                }
                Ty::Fn(_) => writeln!(code, "        e.wr::<u32>({at}, 0);").unwrap(),
                t => out
                    .problems
                    .push(format!("{s}.{}: {t:?} for a plugin", d.name)),
            }
        }
        writeln!(code, "    }}\n}}\n").unwrap();
        code
    }

    pub fn mirror(&self, out: &mut Out, s: &str) {
        if out.mirrors.insert(s.to_string()) {
            for d in &self.structs[s].clone() {
                let mut t = &d.ty;
                while let Ty::Arr(inner, _) = t {
                    t = inner;
                }
                if let Ty::Struct(x) = t {
                    self.mirror(out, x);
                }
            }
        }
    }
}

fn wasm_params(sret: bool, params: &[Decl]) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    if sret {
        args.push("sret: u32".into());
    }
    for (i, d) in params.iter().enumerate() {
        args.push(format!("p{i}: {}", wasm_rust(wasm(&d.ty))));
    }
    args
}

pub fn ffi_decl(f: &Func) -> String {
    let cfg = f.feature.as_ref().map_or(String::new(), |x| {
        format!("        #[cfg(feature = \"{x}\")]\n")
    });
    let params: Vec<String> = f
        .sig
        .params
        .iter()
        .map(|d| format!("{}: {}", field_name(&d.name), host(&d.ty)))
        .collect();
    let ret = if f.sig.ret == Ty::Void {
        String::new()
    } else {
        format!(" -> {}", host(&f.sig.ret))
    };
    format!(
        "{cfg}        pub fn {}({}){ret};\n",
        f.name,
        params.join(", ")
    )
}

pub fn import(api: &Api, out: &mut Out, f: &Func) -> String {
    let ps = &f.sig.params;
    let sret = matches!(f.sig.ret, Ty::Struct(_));
    let cfg = f.feature.as_ref().map_or(String::new(), |x| {
        format!("    #[cfg(feature = \"{x}\")]\n")
    });
    if let Some(h) = SET_BY_THE_HOST.iter().find(|h| h.function == f.name) {
        let (ret, back) = match &f.sig.ret {
            Ty::Void => ("", ""),
            Ty::Prim("bool") => (" -> u32", " as u32"),
            t => panic!(
                "{} is set by the host and returns {t:?}, which isn't a bool",
                f.name
            ),
        };
        let words: Vec<String> = (0..ps.len()).map(|i| format!("p{i}")).collect();
        return format!(
            "{cfg}    l.func_wrap(\"zgx\", \"{}\", |mut caller: Caller<'_, Guest>, {}|{ret} {{ super::{}(caller.data_mut(), {}){back} }})?;\n",
            f.name,
            wasm_params(sret, ps).join(", "),
            h.for_the_plugin_alone,
            words.join(", ")
        );
    }
    let args = wasm_params(sret, ps);
    let ret = match &f.sig.ret {
        Ty::Void | Ty::Struct(_) => String::new(),
        t => format!(" -> {}", wasm_rust(wasm(t))),
    };
    let gs = groups(ps, &f.name, &mut out.problems);
    let mut scalars = String::new();
    let mut pre = String::new();
    let mut post = String::new();
    let mut call = Vec::new();
    for (i, d) in ps.iter().enumerate() {
        let a = field_name(&d.name);
        let g = format!("p{i}");
        let owner = format!("{}.{}", f.name, d.name);
        let conv = match &d.ty {
            Ty::Prim("bool") => format!("{g} != 0"),
            Ty::Prim(p) => format!("{g} as {p}"),
            Ty::Size => format!("{g} as usize"),
            Ty::Fn(_) => String::new(),
            Ty::Ptr(false, t)
                if **t == Ty::Void && gs.iter().any(|x| x.data == i || x.user == Some(i)) =>
            {
                String::new()
            }
            Ty::Struct(s) if api.flat(&d.ty) => format!("e.rd::<H_{s}>({g})"),
            Ty::Struct(s) => {
                out.wanted.insert((s.clone(), true));
                format!("g_{s}(&mut e, {g})")
            }
            Ty::Ptr(false, t) if **t == Ty::Size => {
                writeln!(pre, "        let mut w{i}: usize = 0;").unwrap();
                writeln!(post, "        if {g} != 0 {{ e.wr({g}, w{i} as u64); }}").unwrap();
                format!(
                    "if {g} == 0 {{ ptr::null_mut() }} else {{ &mut w{i} as *mut usize as *mut c_void }}"
                )
            }
            Ty::Ptr(false, t)
                if !api.flat(t) && !matches!(**t, Ty::Void | Ty::Opaque(_) | Ty::Ptr(..)) =>
            {
                let Ty::Struct(s) = &**t else {
                    out.problems
                        .push(format!("{owner}: {t:?} written for a plugin"));
                    continue;
                };
                let n = api.counted(&f.name, ps, i);
                let n = n.as_deref().unwrap_or("1");
                let (size, _) = api.guest(t);
                out.wanted.insert((s.clone(), false));
                writeln!(pre, "        let mut o{i}: Vec<H_{s}> = vec![std::mem::zeroed(); if {g} == 0 {{ 0 }} else {{ {n} }}];").unwrap();
                writeln!(post, "        for (k, v) in o{i}.iter().enumerate() {{ h_{s}(&mut e, v, {g} + k as u32 * {size}); }}").unwrap();
                format!(
                    "if {g} == 0 {{ ptr::null_mut() }} else {{ o{i}.as_mut_ptr() as *mut c_void }}"
                )
            }
            Ty::Ptr(_, t) => {
                let n = api.counted(&f.name, ps, i);
                let n = if matches!(**t, Ty::Struct(_)) && n.is_none() {
                    Some("1".to_string())
                } else {
                    n
                };
                api.ptr_in(out, &owner, t, &g, n.as_deref())
            }
            Ty::Opaque(_) | Ty::Void | Ty::Arr(..) => {
                out.problems.push(format!("{owner}: {:?}", d.ty));
                String::new()
            }
        };
        if !conv.is_empty() {
            let scalar = matches!(d.ty, Ty::Prim(_) | Ty::Size);
            writeln!(
                if scalar { &mut scalars } else { &mut pre },
                "        let {a} = {conv};"
            )
            .unwrap();
        }
        call.push(a);
    }
    for (gi, g) in gs.iter().enumerate() {
        let fns: Vec<String> = g.fns.iter().map(|&i| format!("p{i}")).collect();
        let user = g.user.map_or("0".into(), |u| format!("p{u}"));
        let make = match g.free {
            Some(fi) => format!(
                "Calls::make(e.plugin(), [{}], p{}, {user}, p{fi})",
                pad8(&fns),
                g.data
            ),
            None => format!(
                "Calls::shared(e.plugin(), [{}], p{}, {user})",
                pad8(&fns),
                g.data
            ),
        };
        writeln!(pre, "        let calls{gi} = {make};").unwrap();
        for (k, &i) in g.fns.iter().enumerate() {
            let Ty::Fn(kind) = &ps[i].ty else {
                unreachable!()
            };
            writeln!(
                pre,
                "        let {} = if p{i} == 0 {{ ptr::null_mut() }} else {{ t_{kind}::<{k}> as *mut c_void }};",
                field_name(&ps[i].name)
            )
            .unwrap();
        }
        if let Some(fi) = g.free {
            writeln!(
                pre,
                "        let {} = free_calls as *mut c_void;",
                field_name(&ps[fi].name)
            )
            .unwrap();
        }
        writeln!(
            pre,
            "        let {} = calls{gi};",
            field_name(&ps[g.data].name)
        )
        .unwrap();
        if let Some(u) = g.user {
            writeln!(
                pre,
                "        let {}: *mut c_void = ptr::null_mut();",
                field_name(&ps[u].name)
            )
            .unwrap();
        }
    }
    let back = match &f.sig.ret {
        Ty::Void => String::new(),
        Ty::Prim("bool") => "r as u32".into(),
        Ty::Prim("u64" | "i64") => "r as u64".into(),
        Ty::Prim("f32" | "f64") => "r".into(),
        Ty::Prim(_) => "r as u32".into(),
        Ty::Size => "r as u64".into(),
        Ty::Opaque(_) => "e.hold(r as *const c_void)".into(),
        Ty::Ptr(_, t) if matches!(**t, Ty::Void | Ty::Opaque(_)) => {
            "e.hold(r as *const c_void)".into()
        }
        Ty::Ptr(_, t) => {
            let n = ps
                .iter()
                .position(|d| d.name == "len" && d.ty == Ty::Ptr(false, Box::new(Ty::Size)));
            match n {
                Some(i) => {
                    let len = format!("w{i}");
                    api.ptr_out(out, &f.name, t, "r as *const c_void", Some(&len))
                }
                None => {
                    out.problems
                        .push(format!("{}: returns {t:?} uncounted", f.name));
                    "0".into()
                }
            }
        }
        Ty::Struct(_) if api.flat(&f.sig.ret) => "e.wr(sret, r)".to_string(),
        Ty::Struct(s) => {
            out.wanted.insert((s.clone(), false));
            format!("h_{s}(&mut e, &r, sret)")
        }
        t => {
            out.problems.push(format!("{}: returns {t:?}", f.name));
            String::new()
        }
    };
    let tail = if back.is_empty() {
        String::new()
    } else if sret || f.sig.ret == Ty::Void {
        format!("        {back};\n")
    } else {
        format!("        {back}\n")
    };
    format!(
        "{cfg}    l.func_wrap(\"zgx\", \"{name}\", |mut caller: Caller<'_, Guest>, {args}|{ret} {{\n\
         \x20       let inside = Inside::of(&mut caller);\n\
         \x20       let mut e = Edge::new(caller.as_context_mut());\n\
         \x20       unsafe {{\n{scalars}{pre}\
         \x20       #[allow(clippy::let_unit_value)]\n\
         \x20       let r = inside.run(|| ffi::{name}({call}));\n\
         \x20       e.kept = true;\n{post}{tail}\
         \x20       }}\n    }})?;\n",
        name = f.name,
        args = args.join(", "),
        call = call.join(", "),
    )
}

pub struct Trampoline {
    pub rust: String,
    pub odin: String,
}

pub fn trampoline(api: &Api, out: &mut Out, kind: &str, sig: &Sig) -> Trampoline {
    let none = || Trampoline {
        rust: String::new(),
        odin: String::new(),
    };
    let ps = &sig.params;
    let Some(data) = ps.iter().position(|d| d.name == "data") else {
        out.problems.push(format!("{kind}: no data"));
        return none();
    };
    let user = ps.iter().position(|d| d.name == "user");
    let params: Vec<String> = ps
        .iter()
        .map(|d| format!("{}: {}", field_name(&d.name), host(&d.ty)))
        .collect();
    let ret_host = if sig.ret == Ty::Void {
        String::new()
    } else {
        format!(" -> {}", host(&sig.ret))
    };
    let mut pre = String::new();
    let mut post = String::new();
    let mut vals = vec!["Val::I32(f as i32)".to_string()];
    let mut gparams = vec!["f: rawptr".to_string()];
    let mut gtypes = Vec::new();
    let mut gargs = Vec::new();
    let sret = matches!(sig.ret, Ty::Struct(_));
    if let Ty::Struct(s) = &sig.ret {
        let (size, align) = api.guest(&sig.ret);
        writeln!(
            pre,
            "        let ret = e.room(ptr::null(), {size}, {align});"
        )
        .unwrap();
        vals.push("Val::I32(ret as i32)".into());
        gparams.push(format!("out: ^G_{s}"));
        api.mirror(out, s);
    }
    for (i, d) in ps.iter().enumerate() {
        let a = field_name(&d.name);
        let owner = format!("{kind}.{}", d.name);
        let gp = format!("p{i}");
        let v = if i == data {
            "Val::I32(gd as i32)".to_string()
        } else if Some(i) == user {
            "Val::I32(gu as i32)".to_string()
        } else {
            match &d.ty {
                Ty::Prim(_) => val(&d.ty, &a),
                Ty::Size => format!("Val::I64({a} as i64)"),
                Ty::Struct(s) => {
                    let (size, align) = api.guest(&d.ty);
                    if api.flat(&d.ty) {
                        writeln!(pre, "        let g{i} = e.room(ptr::null(), {size}, {align});\n        e.wr(g{i}, {a});").unwrap();
                    } else {
                        out.wanted.insert((s.clone(), false));
                        writeln!(pre, "        let g{i} = e.room(ptr::null(), {size}, {align});\n        h_{s}(&mut e, &{a}, g{i});").unwrap();
                    }
                    api.mirror(out, s);
                    format!("Val::I32(g{i} as i32)")
                }
                Ty::Ptr(_, t) if matches!(**t, Ty::Void | Ty::Opaque(_)) => {
                    format!("Val::I32(e.hold({a}) as i32)")
                }
                Ty::Opaque(_) => format!("Val::I32(e.hold({a}) as i32)"),
                Ty::Ptr(true, t) => {
                    let n = api.counted(kind, ps, i);
                    let n = match (&**t, n) {
                        (_, Some(n)) => Some(n),
                        (Ty::Struct(_) | Ty::Arr(..), None) => Some("1".to_string()),
                        (_, None) => None,
                    };
                    let g = api.ptr_out(
                        out,
                        &owner,
                        t,
                        &format!("{a} as *const c_void"),
                        n.as_deref(),
                    );
                    format!("Val::I32({g} as i32)")
                }
                Ty::Ptr(false, t) => {
                    match &**t {
                        Ty::Ptr(_, inner) => {
                            let len = ps
                                .iter()
                                .position(|p| p.ty == Ty::Ptr(false, Box::new(Ty::Size)));
                            let Some(li) = len else {
                                out.problems
                                    .push(format!("{owner}: an array with no length"));
                                continue;
                            };
                            writeln!(pre, "        let g{i} = e.room(ptr::null(), 4, 4);").unwrap();
                            let conv = api.ptr_in(
                                out,
                                &owner,
                                inner,
                                &format!("e.rd::<u32>(g{i})"),
                                Some(&format!("e.rd::<u64>(g{li}) as usize")),
                            );
                            writeln!(post, "        if !{a}.is_null() {{ *({a} as *mut *mut c_void) = {conv}; }}").unwrap();
                            format!("Val::I32(g{i} as i32)")
                        }
                        Ty::Size => {
                            writeln!(pre, "        let g{i} = e.room(ptr::null(), 8, 8);").unwrap();
                            writeln!(post, "        if !{a}.is_null() {{ *({a} as *mut usize) = e.rd::<u64>(g{i}) as usize; }}").unwrap();
                            format!("Val::I32(g{i} as i32)")
                        }
                        t if api.flat(t) => {
                            let n = api.counted(kind, ps, i).or_else(|| {
                                matches!(t, Ty::Struct(_) | Ty::Arr(..)).then(|| "1".to_string())
                            });
                            let Some(n) = n else {
                                out.problems
                                    .push(format!("{owner}: {t:?} written uncounted"));
                                continue;
                            };
                            let (size, align) = api.guest(t);
                            writeln!(pre, "        let n{i} = if {a}.is_null() {{ 0 }} else {{ {n} }};\n        let g{i} = e.out({a}, n{i} * {size}, {align});").unwrap();
                            writeln!(post, "        e.copy_out(g{i}, {a}, n{i} * {size});")
                                .unwrap();
                            format!("Val::I32(g{i} as i32)")
                        }
                        Ty::Struct(s) => {
                            let n = api.counted(kind, ps, i).unwrap_or_else(|| "1".into());
                            let (size, align) = api.guest(t);
                            out.wanted.insert((s.clone(), true));
                            writeln!(pre, "        let n{i} = if {a}.is_null() {{ 0 }} else {{ {n} }};\n        let g{i} = e.room(ptr::null(), n{i} * {size}, {align});").unwrap();
                            writeln!(post, "        for k in 0..n{i} {{ *({a} as *mut H_{s}).add(k) = g_{s}(&mut e, g{i} + k as u32 * {size}); }}").unwrap();
                            format!("Val::I32(g{i} as i32)")
                        }
                        t => {
                            out.problems.push(format!("{owner}: {t:?} written"));
                            continue;
                        }
                    }
                }
                Ty::Fn(_) => {
                    out.problems
                        .push(format!("{owner}: a function for a plugin"));
                    continue;
                }
                t => {
                    out.problems.push(format!("{owner}: {t:?}"));
                    continue;
                }
            }
        };
        vals.push(v);
        match &d.ty {
            Ty::Struct(s) => {
                gparams.push(format!("{gp}: ^G_{s}"));
                gtypes.push(format!("G_{s}"));
                gargs.push(format!("{gp}^"));
            }
            t => {
                gparams.push(format!("{gp}: {}", odin(t)));
                gtypes.push(odin(t));
                gargs.push(gp);
            }
        }
    }
    let results = if sig.ret == Ty::Void || sret { 0 } else { 1 };
    let back = match &sig.ret {
        Ty::Void => String::new(),
        Ty::Prim("bool") => "r.map_or(false, |v| v.unwrap_i32() != 0)".into(),
        Ty::Prim("u64" | "i64") => format!("r.map_or(0, |v| v.unwrap_i64() as {})", host(&sig.ret)),
        Ty::Prim("f32") => "r.map_or(0., |v| v.unwrap_f32())".into(),
        Ty::Prim("f64") => "r.map_or(0., |v| v.unwrap_f64())".into(),
        Ty::Prim(_) => format!("r.map_or(0, |v| v.unwrap_i32() as {})", host(&sig.ret)),
        Ty::Size => "r.map_or(0, |v| v.unwrap_i64() as usize)".into(),
        Ty::Opaque(_) => "e.handle(r.map_or(0, |v| v.unwrap_i32() as u32))".into(),
        Ty::Ptr(_, t) if matches!(**t, Ty::Void | Ty::Opaque(_)) => {
            "e.handle(r.map_or(0, |v| v.unwrap_i32() as u32))".into()
        }
        Ty::Ptr(_, t) if api.flat(t) => "e.ptr(r.map_or(0, |v| v.unwrap_i32() as u32))".into(),
        Ty::Struct(s) => {
            if api.flat(&sig.ret) {
                "e.rd(ret)".into()
            } else {
                out.wanted.insert((s.clone(), true));
                format!("g_{s}(&mut e, ret)")
            }
        }
        t => {
            out.problems.push(format!("{kind}: returns {t:?}"));
            String::new()
        }
    };
    let lend = "        e.lend(key);\n";
    let tail = if back.is_empty() {
        lend.to_string()
    } else {
        format!("        let back = {back};\n{lend}        back\n")
    };
    let user_arg = if user.is_some() {
        field_name("user")
    } else {
        "ptr::null_mut()".into()
    };
    let told_from_another_thread = sig.ret == Ty::Void
        && ps
            .iter()
            .enumerate()
            .all(|(i, d)| i == data || Some(i) == user || matches!(d.ty, Ty::Prim(_) | Ty::Size));
    let gone = if sig.ret == Ty::Void {
        "return"
    } else {
        "return std::mem::zeroed()"
    };
    let resolved = match kind.strip_prefix("rs_") {
        Some(name) => format!(
            "        let Some(f) = resolved::<K>(plugin, f, b\"{name}\\0\") else {{ {gone} }};\n"
        ),
        None => String::new(),
    };
    let args = format!("        let args = [{}];\n", vals.join(", "));
    let (args_before, enter, args_after) = if told_from_another_thread {
        (
            args,
            format!(
                "        let Some(_entered) = enter(plugin, Some((\"zgx_guest_{kind}\", &args))) else {{ {gone} }};\n"
            ),
            String::new(),
        )
    } else {
        (
            String::new(),
            format!("        let Some(_entered) = enter(plugin, None) else {{ {gone} }};\n"),
            args,
        )
    };
    let rust = format!(
        "pub(super) unsafe extern \"C\" fn t_{kind}<const K: usize>({params}){ret_host} {{\n\
         \x20   unsafe {{\n\
         \x20       let (plugin, f, gd, gu, key) = target::<K>(data, {user_arg});\n{resolved}{args_before}{enter}\
         \x20       let mut e = Edge::new(store(plugin));\n{pre}{args_after}\
         \x20       let r = e.call(\"zgx_guest_{kind}\", &args, {results});\n{post}{tail}\
         \x20   }}\n}}\n\n",
        params = params.join(", "),
    );
    let gret = match &sig.ret {
        Ty::Void => String::new(),
        Ty::Struct(s) => format!(" -> G_{s}"),
        t => format!(" -> {}", odin(t)),
    };
    let call = format!(
        "(cast(proc \"c\" ({}){gret})f)({})",
        gtypes.join(", "),
        gargs.join(", ")
    );
    let body = if sret {
        format!("out^ = {call}")
    } else if sig.ret == Ty::Void {
        call
    } else {
        format!("return {call}")
    };
    let dret = if sret || sig.ret == Ty::Void {
        String::new()
    } else {
        gret
    };
    let odin = format!(
        "@(export, link_name = \"zgx_guest_{kind}\")\nguest_{kind} :: proc \"c\" ({}){dret} {{\n\t{body}\n}}\n\n",
        gparams.join(", "),
    );
    Trampoline { rust, odin }
}

pub fn called_by_the_host(kind: &str, sig: &Sig) -> String {
    let params: Vec<String> = sig
        .params
        .iter()
        .enumerate()
        .map(|(i, d)| format!("p{i}: {}", odin(&d.ty)))
        .collect();
    let types: Vec<String> = sig.params.iter().map(|d| odin(&d.ty)).collect();
    let args: Vec<String> = (0..sig.params.len()).map(|i| format!("p{i}")).collect();
    let ret = match &sig.ret {
        Ty::Void => String::new(),
        t => format!(" -> {}", odin(t)),
    };
    let call = format!(
        "(cast(proc \"c\" ({}){ret})f)({})",
        types.join(", "),
        args.join(", ")
    );
    let body = if sig.ret == Ty::Void {
        call
    } else {
        format!("return {call}")
    };
    let mut all = vec!["f: rawptr".to_string()];
    all.extend(params);
    format!(
        "@(export, link_name = \"zgx_guest_{kind}\")\nguest_{kind} :: proc \"c\" ({}){ret} {{\n\t{body}\n}}\n\n",
        all.join(", ")
    )
}
