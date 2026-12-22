"""Prepare a local Cargo path override for the pinned ZGX script host.
Use a private copy, never writing to Cargo's shared checkouts.
"""
import json
import re
import os
from pathlib import Path
import subprocess
import tomllib

import saved_names

HERE = Path(__file__).resolve().parent
REV = '58945210de38ce529a6fd80b1e944b7f15edb2e9'
# The fork's branch holding both 72036e0 and the orchestrators' own zgx commits.
REPO = 'https://github.com/katulevskiy/zgx'
MANIFEST = HERE.parent / 'apps/zgx/Cargo.toml'


HOOKS = ["native_api10", "native_cpu32", "native_gpu31"]


def collect_hooks(names, here=HERE):
    """Merge the lanes' native edit lists (render-native.md section 5).

    Each design-lab/<name>/hooks.py may define patches() -> {(crate, name, ext): [edit, ...]}
    and FILES = {relative path in the zgx tree: source path}. Edits for one file
    are concatenated in `names` order. A missing folder is skipped."""
    import importlib.util
    merged, files = {}, {}
    for name in names:
        path = here/name/"hooks.py"
        if not path.is_file():
            continue
        spec = importlib.util.spec_from_file_location("design_lab_native_"+name, path)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        for key, edits in (module.patches() if hasattr(module, "patches") else {}).items():
            if not (isinstance(key, tuple) and len(key) == 3):
                raise ValueError(f"{name}: patch keys are (crate, name, ext), got {key!r}")
            merged.setdefault(key, []).extend(edits)
        for rel, source in getattr(module, "FILES", {}).items():
            if rel in files and Path(files[rel]).read_bytes() != Path(source).read_bytes():
                raise ValueError(f"{name}: {rel} is also supplied by another lane")
            if not str(rel).startswith("crates/") or ".." in Path(rel).parts:
                raise ValueError(f"{name}: FILES entries go under crates/: {rel}")
            files[rel] = source
    return merged, files


# What each backend lane must add once lane 10's layer API is in the tree
# (reports/cpu32.md "Route checklist", gpu31.md "Registration"). Registration
# alone is not enough: every CPU entry point must route layered canvases to
# layer_cpu, or a registered path would advertise layers it draws as a no-op.
# Lane 10's `// lane10:layer-cpu*` arms may stay (cpu32.md: unreachable, the
# walker strips layer commands first); the GPU arm must be replaced.
CPU_ROUTES = [
    # (file under crates/, function, a call it must contain)
    ("zgx-gpu/src/canvas.rs", "picture_up_to", "layer_cpu::draw"),       # 1 render_canvas, raster export, screenshots
    ("zgx-gpu/src/canvas.rs", "paint_with_text", "layer_cpu::draw"),     # 2, 3 tiles, pans, region captures
    ("zgx-gpu/src/canvas.rs", "rasterize_pixels", "layer_cpu::paint_range_words"),  # 4 window-text drawings
    ("zgx-gpu/src/canvas.rs", "paint_into", "layer_cpu::paint_range"),   # 5 rasterize, rasterize_viewed, paint
    ("zgx-script/src/canvas.rs", "install", "register_layer_cpu()"),     # 7 headless first draw
]
GPU_ROUTES = [
    # (folder under crates/, a call some file other than lane 31's own *31.rs modules must make)
    ("zgx-gpu/src", "layers31::"),  # the board's direct path draws layered passes through lane 31
]
BACKENDS = {
    # lane folder: (registration it adds, no-op marker it must replace or None, its routes)
    "native_cpu32": ("register_cpu(", None, CPU_ROUTES),
    "native_gpu31": ("register_gpu(", "// lane10:layer-gpu", GPU_ROUTES),
}


def fn_body(src, name):
    """The brace-matched body of the first `fn name` in Rust source, or None."""
    m = re.search(r"\bfn\s+" + re.escape(name) + r"\b[^{;]*\{", src)
    if not m:
        return None
    depth, i = 1, m.end()
    while i < len(src) and depth:
        c = src[i]
        depth += 1 if c == "{" else -1 if c == "}" else 0
        i += 1
    return src[m.end():i - 1]


def route_errors(base, lane, routes):
    errors = []
    for route in routes:
        if len(route) == 3:
            rel, fn, call = route
            path = base / "crates" / rel
            body = fn_body(path.read_text(), fn) if path.is_file() else None
            if body is None:
                errors.append(f"{lane}: crates/{rel} has no fn {fn}")
            elif call not in body:
                errors.append(f"{lane}: fn {fn} in crates/{rel} does not route layers ({call} missing)")
        else:
            folder, call = route
            users = [f for f in sorted((base / "crates" / folder).rglob("*.rs"))
                     if call in f.read_text() and not f.stem.endswith("31")]  # not lane 31's own modules
            if not users:
                errors.append(f"{lane}: nothing under crates/{folder} calls {call}")
    return errors


def check_backends(base, present):
    """Both backends survive the merged edits, each registered path really routes
    layered canvases (positive route checks), and nothing claims support that is
    still a no-op. Skipped until lane 10's API is in the tree."""
    zgx_canvas = base/"crates/zgx/src/canvas.rs"
    if not zgx_canvas.is_file() or "layer_support" not in zgx_canvas.read_text():
        return
    sources = {f: f.read_text() for f in sorted((base/"crates").rglob("*.rs"))
               if f.relative_to(base/"crates").parts[0] in ("zgx-gpu", "zgx-script")}
    everything = "\n".join(sources.values())
    errors = []
    for lane, (register, marker, routes) in BACKENDS.items():
        if lane in present:
            if register not in everything:
                errors.append(f"{lane} applied but never calls layer_support::{register}...)")
            if marker and marker in everything:
                errors.append(f"{lane} applied but its no-op arm {marker} is still in the tree")
            errors += route_errors(base, lane, routes)
        elif register in everything:
            errors.append(f"layer_support::{register}...) is called but {lane} is not applied: "
                          "a no-op arm would be advertised")
    if errors:
        raise ValueError("; ".join(errors))


def prepare():
    git = Path(os.environ.get('CARGO_HOME', Path.home()/'.cargo'))/'git/checkouts'
    lock = tomllib.loads(MANIFEST.with_name("Cargo.lock").read_text())
    package = next(p for p in lock["package"] if p['name'] == 'zgx-script')
    if not package['source'].endswith('#'+REV):
        raise ValueError("Recheck the middle-button bindings against the new ZGX revision")
    src = next((d for d in git.glob('zgx-*/'+REV[:7]+'*')
                if (d/'crates/zgx-script/src/node.rs').exists() and
                subprocess.check_output(['git','-C',d,'rev-parse','HEAD'], text=True).strip()==REV), None)
    if not src:
        raise ValueError("Run cargo fetch --locked --manifest-path apps/zgx/Cargo.toml first")
    base = HERE/'build'/('native-'+REV[:7])
    if not (base/"vendor/mlua/Cargo.toml").exists():
        base.mkdir(parents=True,exist_ok=True)
        subprocess.run(['git','-C',src,'archive','--format=tar','-o',base/'src.tar',REV],check=True)
        subprocess.run(['tar','-C',base,'-xf',base/'src.tar'],check=True)
        (base/'src.tar').unlink()

    workspace = tomllib.loads((base/"Cargo.toml").read_text())["workspace"]["package"]
    overrides = []
    # zgx itself joins the overrides for the native compositor API (lane 10), so
    # every crate resolves the one patched zgx (render-native.md section 5).
    for crate in ("zgx", "zgx-script", "zgx-gpu", "zgx-desktop"):
        relative = f"crates/{crate}/Cargo.toml"
        manifest = base/relative
        spec = subprocess.check_output(["git","-C",src,"show",REV+":"+relative],text=True)
        for k, v in sorted(workspace.items(), key=lambda pair: -len(pair[0])):
            spec = spec.replace(k+".workspace = true",k+" = "+json.dumps(v))
        # Preserve the locked git identity so all overrides share one graph.
        spec = re.sub(r'path = "\.\./[^"]+"', f'git = "{REPO}", rev = "{REV}"', spec)
        if manifest.read_text() != spec:
            manifest.write_text(spec)
        overrides.append(str(manifest.parent))

    extra, files = collect_hooks(HOOKS)

    def update(name, replacements, crate="zgx-script", ext="rs"):
        # One rewrite per file: design-lab's edits, then lanes 10, 32, 31 in order.
        replacements = list(replacements) + extra.pop((crate, name, ext), [])
        path = 'crates/'+crate+'/src/'+name+'.'+ext
        s = subprocess.check_output(['git','-C',src,'show',REV+':'+path],text=True)
        for edit in replacements:
            for old, new in (edit(s) if callable(edit) else [edit]):
                if s.count(old) != 1:
                    raise ValueError(f"Missing or duplicate anchor in {name}: {old[:64]}")
                s = s.replace(old, new)
        if s != (base/path).read_text():
            (base/path).write_text(s)

    import sys
    sys.path.insert(0, str(HERE / "parity"))
    import lane03_native as p03_native  # lane 03 files: stat, guarded writes, companions, reveal, drops
    update("io", [
        ("pub(crate) type Picked =", (HERE / "companions.rs").read_text() + (HERE / "saved_names.rs").read_text() + "\npub(crate) type Picked ="),
        ('let picker = picker(opts, "Open")?;', """let project = cfg!(target_os="linux") && opts.as_ref()
                    .and_then(|t| t.get::<bool>("""+ json.dumps(saved_names.HOST_COMPANIONS) + """).ok()).unwrap_or(false);
                let mut picker = picker(opts, "Open")?;
                if project {
                    picker.multiple = false;
                    picker.title = "Open design including linked design file images, shaders and scripts".into();
                }"""),
        ("Ok(Value::List(paths.iter().map(|p| file_value(p)).collect()))", """#[cfg(target_os="linux")]
                    if project && let [path] = paths.as_slice()
                        && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case(DESIGN_FILE_EXT)) {
                        let file = path.clone();
                        let (tell, mut heard) = zgx::task::latest::<Option<Vec<(String,String)>>>();
                        std::thread::spawn(move || tell.send(design_companions::read(&file)));
                        if let Some(Some(assets)) = heard.recv().await
                            && let Value::Map(fields) = file_value(path) {
                            let mut fields = fields.to_vec();
                            let items = assets.into_iter().map(|(url, data)|
                                Value::record([("url", Value::Str(url.into())), ("data", Value::Str(data.into()))]));
                            fields.push((Rc::from(""" + json.dumps(saved_names.HOST_COMPANIONS_FIELD) + """), Value::List(items.collect())));
                            return Ok(Value::List(vec![Value::record(fields)].into()));
                        }
                    }
                    Ok(Value::List(paths.iter().map(|p| file_value(p)).collect()))""")] + p03_native.io_edits())
    import board_patch_native as board
    import frame_clock_patch
    update("timers", frame_clock_patch.TIMERS)
    update("node", frame_clock_patch.NODE + board.NODE + [
        ("impl UserData for BitmapUd {", "impl UserData for BitmapUd {\n"+(HERE/"bitmap.rs").read_text()),
        ("pub aux_click: Option<Handler>,", """pub aux_click: Option<Handler>,
    pub aux_press: Option<Handler>,
    pub aux_release: Option<Handler>,"""),
        ('"on_aux_click" =>', '''"on_aux_press" => &mut events.rare.get_or_insert_default().aux_press,
        "on_aux_release" => &mut events.rare.get_or_insert_default().aux_release,
        "on_aux_click" =>''')])
    anchor = "    if let Some(handler) = &rare.aux_click {"
    update("lower", [(anchor, (HERE/'middle.rs').read_text()+anchor)] + p03_native.LOWER)
    import lod_patch, hierarchy_patch, order_patch
    import tile_patch
    import gpu_parent_patch as parents
    board.install(base)
    import raster_patch
    update("lib", raster_patch.RENDERER + [lod_patch.renderer] + board.RENDERER + parents.RENDERER, "zgx-gpu")
    update("draw", lod_patch.FILTER, "zgx-gpu", "wgsl")
    update("canvas/tiles", tile_patch.EDITS + raster_patch.TILES + [lod_patch.edits] + hierarchy_patch.TILES + frame_clock_patch.TILES + parents.TILES + order_patch.TILES, "zgx-gpu")
    update("canvas/tiles/tests", frame_clock_patch.TESTS + [("use super::*;", "use super::*;\n" + (HERE/"tests/lod.rs").read_text())] + parents.TESTS + order_patch.TESTS, "zgx-gpu")
    import pacing_patch
    update("canvas", pacing_patch.BACKDROPS + raster_patch.CANVAS + hierarchy_patch.CANVAS + frame_clock_patch.CANVAS + board.CANVAS + parents.CANVAS + order_patch.CANVAS, "zgx-gpu")
    update("application", pacing_patch.APPLICATION + frame_clock_patch.APPLICATION, "zgx-desktop")
    update("lib", pacing_patch.LOADED + frame_clock_patch.HOST)
    update("elements_report", pacing_patch.ELEMENTS)
    for (crate, name, ext) in list(extra):
        update(name, [], crate, ext)
    for rel, source in files.items():
        dest = base/rel
        data = Path(source).read_bytes()
        if not dest.exists() or dest.read_bytes() != data:
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(data)
    check_backends(base, {name for name in HOOKS if (HERE/name/"hooks.py").is_file()})
    print("paths = "+json.dumps(overrides))


if __name__ == "__main__":
    prepare()
