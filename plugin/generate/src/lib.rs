mod c;
mod consts;
mod emit;
mod layout;
mod model;
mod origin;
mod rust;

use std::fmt::Write;
use std::path::{Path, PathBuf};

pub use model::COUNTS;
pub use origin::SOURCES;

use emit::{Out, Trampoline, ffi_decl, import, trampoline};
use model::{
    Api, SET_BY_THE_HOST, STRUCTS_SPECIAL_RS_CONVERTS_WITH, TAG_CONVERTED_STRUCTS, Ty, read,
};

pub const HOST_IMPORTS: &str = "plugin/host/src/imports.rs";
pub const HOST_SOURCES_USING_ZGX_CONSTANTS: &[&str] =
    &["plugin/host/src/lib.rs", "plugin/host/src/special.rs"];
pub const GUEST_TRAMPOLINES: &str = "plugin/guest/generated.odin";
pub const GENERATED_FROM: &str = "plugin/generated_from.toml";

pub struct Generated {
    pub path: &'static str,
    pub text: String,
}

pub fn zeron() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the Zeron repository")
}

pub fn zgx_src() -> PathBuf {
    let Some(dir) = std::env::var_os("ZGX_SRC") else {
        panic!(
            "ZGX_SRC names no zgx checkout: set it to the zgx that {HOST_IMPORTS} and {GUEST_TRAMPOLINES} are generated from"
        );
    };
    PathBuf::from(dir)
}

fn set_by_the_host(api: &mut Api) -> String {
    let mut exports = String::new();
    for h in SET_BY_THE_HOST {
        assert!(
            api.funcs.iter().any(|f| f.name == h.function),
            "zgx no longer has {}, which the host sets",
            h.function
        );
        let Some(sig) = api.kinds.remove(h.kind) else {
            panic!("zgx no longer has the kind {}", h.kind)
        };
        exports.push_str(&emit::called_by_the_host(h.kind, &sig));
    }
    exports
}

fn resolver(api: &Api, kinds: &[String], problems: &mut Vec<String>) -> String {
    let mut arms = String::new();
    for k in kinds {
        let kind = format!("rs_{k}");
        if api.kinds.contains_key(&kind) {
            writeln!(
                arms,
                "        b\"{k}\" => t_{kind}::<PACKED> as *const c_void,"
            )
            .unwrap();
        } else {
            problems.push(format!(
                "zgx resolves the kind {k}, which no trampoline here calls"
            ));
        }
    }
    format!(
        "pub(super) fn resolve(kind: &[u8]) -> *const c_void {{\n    match kind {{\n{arms}        _ => ptr::null(),\n    }}\n}}\n"
    )
}

fn constants(api: &Api, zgx: &Path, zeron: &Path, problems: &mut Vec<String>) -> String {
    let mut out = String::new();
    let odin = consts::odin_bindings_consts(zgx);
    let source: String = HOST_SOURCES_USING_ZGX_CONSTANTS
        .iter()
        .map(|user| read(&zeron.join(user)))
        .collect();
    for name in consts::names_used(&source, &["ZGX_"]) {
        match api.defines.get(&name).and_then(|v| consts::c_number(v)) {
            Some((ty, value)) => writeln!(out, "pub(super) const {name}: {ty} = {value};").unwrap(),
            None => problems.push(format!(
                "the host uses {name}, which zgx's headers don't define as a number"
            )),
        }
    }
    for name in consts::names_used(&source, &["TAG_", "EXTRA_"]) {
        match odin.get(&name) {
            Some(c) => writeln!(out, "pub(super) const {name}: {} = {};", c.ty, c.value).unwrap(),
            None => problems.push(format!(
                "the host uses {name}, which zgx's Odin bindings don't declare"
            )),
        }
    }
    out.push('\n');
    out
}

pub fn generate(zgx: &Path, zeron: &Path) -> Vec<Generated> {
    let mut api = Api::default();
    c::c_api(zgx, &mut api);
    rust::rust_api(zgx, &mut api);
    c::features(zgx, &mut api);
    let host_called_exports = set_by_the_host(&mut api);
    let mut out = Out::default();

    let mut ffi = String::new();
    let mut link = String::new();
    for f in &api.funcs {
        ffi.push_str(&ffi_decl(f));
        link.push_str(&import(&api, &mut out, f));
    }
    for w in STRUCTS_SPECIAL_RS_CONVERTS_WITH {
        out.wanted.insert((w.to_string(), true));
    }

    let mut tramps = String::new();
    let mut guest_exports = host_called_exports;
    for (kind, sig) in &api.kinds {
        let Trampoline { rust, odin } = trampoline(&api, &mut out, kind, sig);
        tramps.push_str(&rust);
        guest_exports.push_str(&odin);
    }
    api.converters(&mut out);
    let resolve = resolver(&api, &rust::resolvable_kinds(zgx), &mut out.problems);
    let constants = constants(&api, zgx, zeron, &mut out.problems);
    assert!(
        out.problems.is_empty(),
        "the plugin edge can't be written:\n  {}",
        out.problems.join("\n  ")
    );

    let mut hs = String::new();
    for (s, fields) in &api.structs {
        writeln!(
            hs,
            "#[repr(C)]\n#[derive(Clone, Copy)]\npub(super) struct H_{s} {{"
        )
        .unwrap();
        for d in fields {
            writeln!(
                hs,
                "    pub {}: {},",
                layout::field_name(&d.name),
                layout::host(&d.ty)
            )
            .unwrap();
        }
        writeln!(hs, "}}\n").unwrap();
        let (size, _) = api.guest(&Ty::Struct(s.clone()));
        writeln!(hs, "pub(super) const S_{s}: u32 = {size};\n").unwrap();
    }
    for s in TAG_CONVERTED_STRUCTS {
        let offs: Vec<String> = api.offsets(s).iter().map(u32::to_string).collect();
        writeln!(
            hs,
            "pub(super) const O_{s}: [u32; {}] = [{}];\n",
            offs.len(),
            offs.join(", ")
        )
        .unwrap();
    }

    let rust = format!(
        "#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, unused_mut, unused_variables, unused_unsafe, dead_code)]\n\
         #![allow(clippy::all)]\n\n\
         use std::{{ffi::c_void, ptr}};\n\n\
         use wasmtime::{{AsContextMut, Caller, Linker, Val}};\n\n\
         use super::special::*;\n\
         use super::{{Calls, Edge, Guest, Inside, PACKED, enter, free_calls, resolved, store, target}};\n\n\
         {constants}\
         {hs}\
         pub(super) mod ffi {{\n    use super::*;\n    unsafe extern \"C\" {{\n{ffi}    }}\n}}\n\n\
         {conv}\
         {tramps}\
         pub(super) fn link(l: &mut Linker<Guest>) -> wasmtime::Result<()> {{\n{link}    Ok(())\n}}\n\n\
         {resolve}",
        conv = out.converters,
    );

    let mut mirrors = String::new();
    for s in out.mirrors.clone() {
        let (size, _) = api.guest(&Ty::Struct(s.clone()));
        writeln!(mirrors, "@(private)\nG_{s} :: struct {{").unwrap();
        for (i, d) in api.structs[&s].iter().enumerate() {
            writeln!(mirrors, "\tf{i}: {},", layout::odin(&d.ty)).unwrap();
        }
        writeln!(mirrors, "}}\n#assert(size_of(G_{s}) == {size})\n").unwrap();
    }
    let odin = format!("#+build freestanding, js, wasi\npackage guest\n\n{mirrors}{guest_exports}");
    let odin = odin.trim_end().to_string() + "\n";

    vec![
        Generated {
            path: HOST_IMPORTS,
            text: rust,
        },
        Generated {
            path: GUEST_TRAMPOLINES,
            text: odin,
        },
        Generated {
            path: GENERATED_FROM,
            text: origin::origin(zgx).toml(),
        },
    ]
}
