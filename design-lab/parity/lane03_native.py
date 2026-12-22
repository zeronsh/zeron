"""Lane 03 Files: ZGX script host edits, applied by native.py to its private
copy of the pinned zgx-script sources (never to Cargo's checkouts).

- ui.file_info(file): {exists, size, modified, readonly} of a picked file.
- ui.write_file(file, data, {expect = {size, modified} | {absent = true}}):
  the existing whole-file write, now with a unique temporary name, fsync of
  the file and its folder, permissions kept, a read-only file refused and a
  guard against a change made by another app ("changed on disk").
- ui.write_companion(file, rel, data | {base64}): a new asset in
  images|shaders|scripts|fonts beside a picked design file; never overwrites.
- the companions function (name in saved_names.py): the companions of a picked design
  file (Linux), as ui.open_files gives them with the same option.
- ui.reveal_file(file): shows a picked file in the file manager.
- on_file_drop: dropped files become picked files, so a script can read them
  as it reads what the person chose in a dialog.

Pure rules live in design-lab/file_io.rs (tests/file_io_test.sh).
"""
from pathlib import Path

import saved_names

LAB = Path(__file__).resolve().parent.parent

HELPER = r'''
/// (lane 03) Work off the main thread whose result becomes a script value on it.
fn lab_off_thread<T: Send + 'static>(
    lua: &Lua,
    name: String,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
    done: impl FnOnce(T) -> Value + 'static,
) -> mlua::Result<PromiseUd> {
    let (tell, mut heard) = zgx::task::latest::<Result<T, String>>();
    let promise = pending(lua, name)?;
    #[cfg(target_arch = "wasm32")]
    tell.send(work());
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::spawn(move || {
        tell.send(work());
    });
    settle_with(lua, &promise, crate::errors::Kind::Io, async move {
        match heard.recv().await {
            Some(Ok(value)) => Ok(done(value)),
            Some(Err(error)) => Err(error),
            None => Err("the file thread stopped".into()),
        }
    })?;
    Ok(PromiseUd(promise))
}

/// (lane 03) A string's bytes, or `{ base64 = … }` decoded.
fn lab_bytes(data: &mlua::Value, what: &str) -> mlua::Result<(Vec<u8>, bool)> {
    match data {
        mlua::Value::String(text) => Ok((text.as_bytes().to_vec(), false)),
        mlua::Value::Table(t) => match t.get::<Option<mlua::LuaString>>("base64")? {
            Some(encoded) => Ok((encoded.as_bytes().to_vec(), true)),
            None => Err(mlua::Error::runtime(format!("{what}: a table gives the bytes as `base64`"))),
        },
        other => Err(mlua::Error::runtime(format!("{what} writes a string or {{ base64 = … }}, not {}", other.type_name()))),
    }
}
'''

FUNCTIONS = r'''    // (lane 03) ui.file_info, ui.write_companion, the companions function, ui.reveal_file:
    // only for files the person picked (design-lab/file_io.rs).
    {
        let picked = picked.clone();
        ui.set(
            "file_info",
            lua.create_function(move |lua, file: mlua::Value| {
                if !files {
                    return Err(denied("ui.file_info", "Files"));
                }
                let path = chosen(&picked, &file, "ui.file_info")?;
                crate::rules::guard(lua, crate::GuardKind::File, &path.to_string_lossy())?;
                lab_off_thread(lua, format!("stat {}", path.display()), move || lab_files::info(&path), |i| {
                    Value::record([
                        ("exists", Value::Bool(i.exists)),
                        ("size", Value::Num(i.size as f64)),
                        ("modified", Value::Num(i.modified)),
                        ("readonly", Value::Bool(i.readonly)),
                    ])
                })
            })?,
        )?;
    }
    {
        let picked = picked.clone();
        ui.set(
            "write_companion",
            lua.create_function(move |lua, (file, rel, data): (mlua::Value, String, mlua::Value)| {
                if !files {
                    return Err(denied("ui.write_companion", "Files"));
                }
                let doc_file = chosen(&picked, &file, "ui.write_companion")?;
                lab_files::companion_path(&rel).map_err(mlua::Error::runtime)?;
                crate::rules::guard(lua, crate::GuardKind::File, &doc_file.to_string_lossy())?;
                let (bytes, encoded) = lab_bytes(&data, "ui.write_companion")?;
                lab_off_thread(lua, format!("write {rel}"), move || {
                    let bytes = match encoded {
                        true => crate::b64::decode(&bytes, lab_files::COMPANION_LIMIT, &rel)?,
                        false => bytes,
                    };
                    lab_files::companion(&doc_file, &rel, &bytes)
                }, |()| Value::Nil)
            })?,
        )?;
    }
    {
        let picked = picked.clone();
        ui.set(
            "''' + saved_names.HOST_COMPANIONS + r'''",
            lua.create_function(move |lua, file: mlua::Value| {
                if !files {
                    return Err(denied("ui.''' + saved_names.HOST_COMPANIONS + r'''", "Files"));
                }
                let path = chosen(&picked, &file, "ui.''' + saved_names.HOST_COMPANIONS + r'''")?;
                crate::rules::guard(lua, crate::GuardKind::File, &path.to_string_lossy())?;
                lab_off_thread(lua, format!("assets of {}", path.display()), move || {
                    #[cfg(target_os = "linux")]
                    let found = design_companions::read(&path).unwrap_or_default();
                    #[cfg(not(target_os = "linux"))]
                    let found: Vec<(String, String)> = { let _ = &path; Vec::new() };
                    Ok(found)
                }, |found| {
                    Value::List(found.into_iter().map(|(url, data)|
                        Value::record([("url", Value::Str(url.into())), ("data", Value::Str(data.into()))])).collect())
                })
            })?,
        )?;
    }
    {
        let picked = picked.clone();
        ui.set(
            "reveal_file",
            lua.create_function(move |lua, file: mlua::Value| {
                if !files {
                    return Err(denied("ui.reveal_file", "Files"));
                }
                let path = chosen(&picked, &file, "ui.reveal_file")?;
                crate::rules::guard(lua, crate::GuardKind::File, &path.to_string_lossy())?;
                lab_off_thread(lua, format!("reveal {}", path.display()), move || lab_files::reveal(&path), |()| Value::Nil)
            })?,
        )?;
    }
    ui.set(
        "write_file",'''

EXPECT = r'''                // (lane 03) `expect = { size, modified }` or `{ absent = true }`:
                // refuse if another app changed the file since (file_io.rs).
                let expect = match opts.as_ref().map(|o| o.get::<Option<mlua::Table>>("expect")).transpose()?.flatten() {
                    Some(e) if e.get::<Option<bool>>("absent")?.unwrap_or(false) => lab_files::Expect::Absent,
                    Some(e) => lab_files::Expect::Stat {
                        size: e.get::<Option<f64>>("size")?.map(|s| s as u64),
                        modified: e.get::<Option<f64>>("modified")?,
                    },
                    None => lab_files::Expect::Any,
                };
                let path = chosen(&picked, &file, "ui.write_file")?;'''

REPLACE_OLD = '''                    // Beside it, then over it: never half a file.
                    let temp = path.with_extension("zgx-write");
                    std::fs::write(&temp, bytes)
                        .and_then(|()| std::fs::rename(&temp, &path))
                        .map(|()| None)
                        .map_err(|e| format!("{}: {e}", path.display()))'''

REPLACE_NEW = '''                    // Beside it, then over it: never half a file (lane 03:
                    // a unique temporary, synced, permissions kept, guarded).
                    lab_files::replace(&path, &bytes, &expect).map(|()| None)'''


def io_edits():
    return [
        ("pub(crate) type Picked =", (LAB / "file_io.rs").read_text().replace('include!("saved_names.rs");', (LAB / "saved_names.rs").read_text()) + HELPER + "\npub(crate) type Picked ="),
        ('    ui.set(\n        "write_file",', FUNCTIONS),
        ('                let path = chosen(&picked, &file, "ui.write_file")?;', EXPECT),
        (REPLACE_OLD, REPLACE_NEW),
    ]


LOWER = [
    ("        let files = Value::List(paths.iter().map(|p| crate::io::file_value(p)).collect());",
     "        // (lane 03) the regular files a person drops are theirs to hand over, as a dialog's pick;\n"
     "        // only with Files granted, never a folder or anything beside them\n"
     "        if let Ok(env) = crate::node::env(&vm.lua)\n"
     "            && env.grants.allows(&crate::Capability::Files)\n"
     "        {\n"
     "            env.picked.borrow_mut().extend(crate::io::lab_files::droppable(paths));\n"
     "        }\n"
     "        let files = Value::List(paths.iter().map(|p| crate::io::file_value(p)).collect());"),
]


def check(sources):
    """Every anchor once in the pinned sources: {name: text}. Raises otherwise."""
    io = sources["io"]
    for old, new in io_edits():
        if io.count(old) != 1:
            raise ValueError(f"io.rs anchor {old[:60]!r} found {io.count(old)} times")
        io = io.replace(old, new)
    lower = sources["lower"]
    for old, new in LOWER:
        if lower.count(old) != 1:
            raise ValueError(f"lower.rs anchor {old[:60]!r} found {lower.count(old)} times")
        lower = lower.replace(old, new)
    return {"io": io, "lower": lower}
