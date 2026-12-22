// Design Lab batch CLI (`zeron plugin design-batch | design-export | design-tools |
// design-shell`). Pure parsing, file naming and the run loops live here, generic over
// the IPC call, so they are tested without an engine. Only plugin_cli.rs talks IPC.
mod design_batch {
    use super::DESIGN_FILE_EXT;
    use serde_json::{Map, Value, json};
    use std::future::Future;
    use std::io::Write;
    use std::path::{Component, Path, PathBuf};

    pub const MAX_STEPS: usize = 500;
    const MAX_FILE: usize = 64 << 20;

    #[derive(Debug, Clone, PartialEq)]
    pub struct Step {
        pub tool: String,
        pub args: Value,
        pub label: Option<String>,
    }

    /// `state` and `design_state` both name design_state. Only design_* tools.
    pub fn tool_name(raw: &str) -> Result<String, String> {
        let raw = raw.trim();
        let name = if raw.starts_with("design_") {
            raw.to_owned()
        } else {
            format!("design_{raw}")
        };
        let ok = name.len() <= 64
            && name.len() > "design_".len()
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if ok {
            Ok(name)
        } else {
            Err(format!("Not a Design Lab tool: {raw}"))
        }
    }

    fn step(value: &Value, at: usize) -> Result<Step, String> {
        let tool = value["tool"]
            .as_str()
            .ok_or_else(|| format!("Step {at}: needs \"tool\""))?;
        let args = match &value["args"] {
            Value::Null => json!({}),
            Value::Object(_) => value["args"].clone(),
            _ => return Err(format!("Step {at}: \"args\" must be an object")),
        };
        let label = match &value["label"] {
            Value::Null => None,
            Value::String(s) if !s.is_empty() && s.len() <= 64 => Some(s.clone()),
            _ => return Err(format!("Step {at}: \"label\" must be a short string")),
        };
        Ok(Step {
            tool: tool_name(tool).map_err(|e| format!("Step {at}: {e}"))?,
            args,
            label,
        })
    }

    /// A JSON array of steps, `{"steps":[...]}`, or JSON lines (blank and `#` lines skipped).
    pub fn parse(text: &str) -> Result<Vec<Step>, String> {
        let values: Vec<Value> = match serde_json::from_str::<Value>(text) {
            Ok(Value::Array(xs)) => xs,
            Ok(Value::Object(mut o)) if o.contains_key("steps") => match o.remove("steps") {
                Some(Value::Array(xs)) => xs,
                _ => return Err("\"steps\" must be an array".into()),
            },
            Ok(v @ Value::Object(_)) => vec![v],
            Ok(_) => return Err("Expected a list of steps".into()),
            Err(e) if text.trim_start().starts_with('[') => {
                return Err(format!("Not valid JSON: {e}"));
            }
            Err(_) => {
            let mut out = Vec::new();
            for (n, line) in text.lines().enumerate() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                out.push(
                    serde_json::from_str(line)
                        .map_err(|e| format!("Line {}: not valid JSON: {e}", n + 1))?,
                );
            }
            out
            }
        };
        if values.is_empty() {
            return Err("No steps".into());
        }
        if values.len() > MAX_STEPS {
            return Err(format!("At most {MAX_STEPS} steps"));
        }
        values
            .iter()
            .enumerate()
            .map(|(i, v)| step(v, i + 1))
            .collect()
    }

    fn lookup<'a>(vars: &'a Map<String, Value>, path: &str) -> Option<&'a Value> {
        let mut parts = path.split('.');
        let mut cur = vars.get(parts.next()?)?;
        for p in parts {
            cur = match cur {
                Value::Array(xs) => xs.get(p.parse::<usize>().ok()?)?,
                _ => cur.get(p)?,
            };
        }
        Some(cur)
    }

    /// `"${did}"` becomes the value itself; `${name}` inside longer text is spliced in.
    pub fn substitute(args: &Value, vars: &Map<String, Value>) -> Result<Value, String> {
        Ok(match args {
            Value::String(s) => {
                if let Some(name) = s.strip_prefix("${").and_then(|r| r.strip_suffix('}'))
                    && !name.contains("${")
                {
                    return lookup(vars, name)
                        .cloned()
                        .ok_or_else(|| format!("Unknown ${{{name}}}"));
                }
                let mut out = String::new();
                let mut rest = s.as_str();
                while let Some(start) = rest.find("${") {
                    out.push_str(&rest[..start]);
                    let tail = &rest[start + 2..];
                    let end = tail.find('}').ok_or("Unclosed ${ in a value")?;
                    let name = &tail[..end];
                    match lookup(vars, name).ok_or_else(|| format!("Unknown ${{{name}}}"))? {
                        Value::String(v) => out.push_str(v),
                        v => out.push_str(&v.to_string()),
                    }
                    rest = &tail[end + 1..];
                }
                out.push_str(rest);
                Value::String(out)
            }
            Value::Array(xs) => Value::Array(
                xs.iter()
                    .map(|x| substitute(x, vars))
                    .collect::<Result<_, _>>()?,
            ),
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, v)| Ok((k.clone(), substitute(v, vars)?)))
                    .collect::<Result<_, String>>()?,
            ),
            other => other.clone(),
        })
    }

    /// After a step: `did`/`version` track the design last touched, `last` is the
    /// whole result, and a labelled step is kept under its label.
    pub fn capture(result: &Value, label: Option<&str>, vars: &mut Map<String, Value>) {
        let did = result["did"]
            .as_str()
            .or_else(|| result["design"]["did"].as_str());
        if let Some(did) = did {
            vars.insert("did".into(), json!(did));
        }
        let version = if result["version"].is_number() {
            &result["version"]
        } else {
            &result["design"]["version"]
        };
        if version.is_number() {
            vars.insert("version".into(), version.clone());
        }
        vars.insert("last".into(), result.clone());
        if let Some(label) = label {
            vars.insert(label.into(), result.clone());
        }
    }

    pub struct Options {
        pub keep_going: bool,
    }

    #[derive(Debug, Default, PartialEq)]
    pub struct Summary {
        pub ok: usize,
        pub failed: usize,
        pub skipped: usize,
    }

    fn error_of(result: &Value) -> Option<String> {
        match &result["error"] {
            Value::Null => None,
            Value::String(s) => Some(s.clone()),
            other => Some(other.to_string()),
        }
    }

    /// Runs the steps in order, one JSON line per step on `out`. Stops at the first
    /// failure unless `keep_going`; later steps are reported as skipped.
    pub async fn run<C, F>(
        steps: &[Step],
        mut call: C,
        opts: &Options,
        out: &mut dyn Write,
    ) -> Result<Summary, String>
    where
        C: FnMut(String, Value) -> F,
        F: Future<Output = Result<Value, String>>,
    {
        let mut vars = Map::new();
        let mut sum = Summary::default();
        let mut stop = false;
        for (i, s) in steps.iter().enumerate() {
            let n = i + 1;
            let line = if stop {
                sum.skipped += 1;
                json!({"step": n, "tool": s.tool, "skipped": true})
            } else {
                let reply = match substitute(&s.args, &vars) {
                    Ok(args) => call(s.tool.clone(), args).await,
                    Err(e) => Err(e),
                };
                match reply {
                    Ok(result) => match error_of(&result) {
                        None => {
                            sum.ok += 1;
                            capture(&result, s.label.as_deref(), &mut vars);
                            json!({"step": n, "tool": s.tool, "ok": true, "result": result})
                        }
                        Some(e) => {
                            sum.failed += 1;
                            stop = !opts.keep_going;
                            json!({"step": n, "tool": s.tool, "ok": false, "error": e, "result": result})
                        }
                    },
                    Err(e) => {
                        sum.failed += 1;
                        stop = !opts.keep_going;
                        json!({"step": n, "tool": s.tool, "ok": false, "error": e})
                    }
                }
            };
            writeln!(out, "{line}").map_err(|e| e.to_string())?;
        }
        out.flush().map_err(|e| e.to_string())?;
        Ok(sum)
    }

    /// A file name from the plugin, as a relative path under the chosen folder.
    pub fn safe_name(name: &str) -> Result<PathBuf, String> {
        let bad = || Err(format!("Refusing file name {name:?}"));
        if name.is_empty() || name.len() > 255 || name.contains(['\\', '\0', ':']) {
            return bad();
        }
        let path = Path::new(name);
        let mut out = PathBuf::new();
        for c in path.components() {
            match c {
                Component::Normal(part) => {
                    let s = part.to_str().unwrap_or("");
                    if s.is_empty() || s.starts_with('.') {
                        return bad();
                    }
                    out.push(part);
                }
                _ => return bad(),
            }
        }
        if out.as_os_str().is_empty() {
            return bad();
        }
        Ok(out)
    }

    #[derive(Debug)]
    pub struct Export {
        pub files: Vec<(PathBuf, Vec<u8>)>,
        pub warnings: Vec<String>,
        pub partial: bool,
    }

    /// design_export's `{files=[{name,mime,text|base64}], warnings, partial}` or `{error}`.
    pub fn decode(result: &Value) -> Result<Export, String> {
        use base64::Engine as _;
        if let Some(e) = error_of(result) {
            return Err(e);
        }
        let list = result["files"]
            .as_array()
            .filter(|xs| !xs.is_empty())
            .ok_or("The export returned no files")?;
        let mut files = Vec::new();
        for f in list {
            let name = safe_name(f["name"].as_str().unwrap_or(""))?;
            let bytes = if let Some(t) = f["text"].as_str() {
                t.as_bytes().to_vec()
            } else if let Some(b) = f["base64"].as_str() {
                base64::engine::general_purpose::STANDARD
                    .decode(b)
                    .map_err(|e| format!("{}: bad base64 ({e})", name.display()))?
            } else {
                return Err(format!("{}: no content", name.display()));
            };
            if bytes.len() > MAX_FILE {
                return Err(format!("{}: larger than 64 MiB", name.display()));
            }
            if files.iter().any(|(n, _): &(PathBuf, Vec<u8>)| *n == name) {
                return Err(format!("{}: named twice", name.display()));
            }
            files.push((name, bytes));
        }
        let warnings = result["warnings"]
            .as_array()
            .map(|xs| {
                xs.iter()
                    .map(|w| w.as_str().map_or_else(|| w.to_string(), str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        Ok(Export {
            files,
            warnings,
            partial: result["partial"] == true,
        })
    }

    /// Where each file goes: `out` itself when it names a file (has an extension and
    /// the export is one file), otherwise `out/<name>`.
    pub fn targets(out: &Path, files: &[(PathBuf, Vec<u8>)]) -> Vec<PathBuf> {
        let single = files.len() == 1 && out.extension().is_some() && !out.is_dir();
        files
            .iter()
            .map(|(n, _)| if single { out.to_path_buf() } else { out.join(n) })
            .collect()
    }

    /// Writes all files or none: every target is checked first, then each is
    /// written beside itself and renamed into place.
    pub fn write(out: &Path, export: &Export, force: bool) -> Result<Vec<PathBuf>, String> {
        let paths = targets(out, &export.files);
        for p in &paths {
            if !force && p.exists() {
                return Err(format!("{} exists (pass --force to replace it)", p.display()));
            }
            if p.is_dir() {
                return Err(format!("{} is a folder", p.display()));
            }
        }
        for (p, (_, bytes)) in paths.iter().zip(&export.files) {
            if let Some(dir) = p.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            let tmp = p.with_file_name(format!(
                ".{}.part",
                p.file_name().and_then(|s| s.to_str()).unwrap_or("export")
            ));
            std::fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
            std::fs::rename(&tmp, p).map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                format!("{}: {e}", p.display())
            })?;
        }
        Ok(paths)
    }

    /// design_export's arguments from the command line.
    pub fn export_args(
        did: &str,
        format: &str,
        page: Option<&str>,
        nodes: &[String],
        scale: Option<f64>,
        partial: bool,
    ) -> Result<Value, String> {
        const FORMATS: [&str; 7] = ["svg", "pdf", "png", "html", "file", "project", "zdesign"];
        let format = format.to_ascii_lowercase();
        // The saved format tags are accepted too, as older callers send them.
        let saved = format == DESIGN_FILE_EXT || format == format!("{DESIGN_FILE_EXT}-project");
        if !saved && !FORMATS.contains(&format.as_str()) {
            return Err(format!("Format is one of {}", FORMATS.join(", ")));
        }
        if did.trim().is_empty() {
            return Err("Give the document ID (design_state lists them)".into());
        }
        if page.is_some() && !nodes.is_empty() {
            return Err("Give --page or --node, not both".into());
        }
        let mut args = json!({"did": did, "format": format});
        if let Some(p) = page {
            args["page"] = json!(p);
        }
        if !nodes.is_empty() {
            args["ids"] = json!(nodes);
        }
        if let Some(s) = scale {
            if !(0.1..=4.0).contains(&s) {
                return Err("--scale is between 0.1 and 4".into());
            }
            args["scale"] = json!(s);
        }
        if partial {
            args["partial"] = json!(true);
        }
        Ok(args)
    }

    #[derive(Debug, PartialEq)]
    pub enum Line {
        Empty,
        Quit,
        Help,
        Tools,
        Call(String, Value),
    }

    pub const HELP: &str = "TOOL [JSON args]   call a tool, e.g. state {} or design_style {\"query\":\"warm\"}\n\
        :tools             list tools\n\
        :quit              leave (or end input)\n\
        ${did} ${version} ${last.x} reuse the previous results";

    /// One interactive line: a command, or a tool name and optional JSON object.
    pub fn shell_line(line: &str) -> Result<Line, String> {
        let line = line.trim();
        match line {
            "" => return Ok(Line::Empty),
            ":q" | ":quit" | ":exit" => return Ok(Line::Quit),
            ":h" | ":help" | "?" => return Ok(Line::Help),
            ":tools" | ":t" => return Ok(Line::Tools),
            _ if line.starts_with(':') => return Err(format!("Unknown command {line}")),
            _ => {}
        }
        let (name, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        let args = if rest.is_empty() {
            json!({})
        } else {
            match serde_json::from_str::<Value>(rest) {
                Ok(v @ Value::Object(_)) => v,
                Ok(_) => return Err("Arguments must be a JSON object".into()),
                Err(e) => return Err(format!("Not valid JSON: {e}")),
            }
        };
        Ok(Line::Call(tool_name(name)?, args))
    }

    /// The interactive session: reads lines until `:quit` or the end of input.
    pub async fn shell<C, F, L, LF>(
        input: &mut dyn std::io::BufRead,
        out: &mut dyn Write,
        mut call: C,
        mut list: L,
    ) -> Result<Summary, String>
    where
        C: FnMut(String, Value) -> F,
        F: Future<Output = Result<Value, String>>,
        L: FnMut() -> LF,
        LF: Future<Output = Result<Vec<String>, String>>,
    {
        let mut vars = Map::new();
        let mut sum = Summary::default();
        let mut buf = String::new();
        let io = |e: std::io::Error| e.to_string();
        loop {
            buf.clear();
            if input.read_line(&mut buf).map_err(io)? == 0 {
                break;
            }
            match shell_line(&buf) {
                Ok(Line::Empty) => {}
                Ok(Line::Quit) => break,
                Ok(Line::Help) => writeln!(out, "{HELP}").map_err(io)?,
                Ok(Line::Tools) => match list().await {
                    Ok(names) => writeln!(out, "{}", names.join("\n")).map_err(io)?,
                    Err(e) => writeln!(out, "error: {e}").map_err(io)?,
                },
                Ok(Line::Call(tool, args)) => {
                    let reply = match substitute(&args, &vars) {
                        Ok(args) => call(tool, args).await,
                        Err(e) => Err(e),
                    };
                    match reply {
                        Ok(result) => {
                            if let Some(e) = error_of(&result) {
                                sum.failed += 1;
                                writeln!(out, "error: {e}").map_err(io)?;
                            } else {
                                sum.ok += 1;
                                capture(&result, None, &mut vars);
                                let pretty = serde_json::to_string_pretty(&result)
                                    .unwrap_or_else(|_| result.to_string());
                                writeln!(out, "{pretty}").map_err(io)?;
                            }
                        }
                        Err(e) => {
                            sum.failed += 1;
                            writeln!(out, "error: {e}").map_err(io)?;
                        }
                    }
                }
                Err(e) => writeln!(out, "error: {e}").map_err(io)?,
            }
            out.flush().map_err(io)?;
        }
        Ok(sum)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::cell::RefCell;

        fn block<F: Future>(f: F) -> F::Output {
            // The futures here never wait on anything, so one poll finishes them.
            use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
            fn raw() -> RawWaker {
                RawWaker::new(std::ptr::null(), &VT)
            }
            static VT: RawWakerVTable = RawWakerVTable::new(|_| raw(), |_| {}, |_| {}, |_| {});
            let waker = unsafe { Waker::from_raw(raw()) };
            let mut f = std::pin::pin!(f);
            match f.as_mut().poll(&mut Context::from_waker(&waker)) {
                Poll::Ready(v) => v,
                Poll::Pending => panic!("pending"),
            }
        }

        #[test]
        fn parses_arrays_steps_and_lines() {
            let a = parse(r#"[{"tool":"state"},{"tool":"design_style","args":{"query":"warm"},"label":"s"}]"#).unwrap();
            assert_eq!(a[0].tool, "design_state");
            assert_eq!(a[0].args, json!({}));
            assert_eq!(a[1].label.as_deref(), Some("s"));
            let b = parse(r#"  { "steps" : [{"tool":"export","args":{"did":"x"}}]}"#).unwrap();
            assert_eq!(parse(r#"{"tool":"state"}"#).unwrap().len(), 1);
            assert!(parse("[1,").unwrap_err().contains("Not valid JSON"));
            assert!(parse("3").unwrap_err().contains("list of steps"));
            assert_eq!(b[0].tool, "design_export");
            let c = parse("# setup\n{\"tool\":\"state\"}\n\n{\"tool\":\"guide\",\"args\":{\"topic\":\"logo\"}}\n").unwrap();
            assert_eq!(c.len(), 2);
        }

        #[test]
        fn refuses_bad_steps() {
            assert!(parse("").unwrap_err().contains("No steps"));
            assert!(parse(r#"[{"args":{}}]"#).unwrap_err().contains("needs \"tool\""));
            assert!(parse(r#"[{"tool":"state","args":[1]}]"#).unwrap_err().contains("object"));
            assert!(parse(r#"[{"tool":"../x"}]"#).unwrap_err().contains("Not a Design Lab tool"));
            assert!(parse(r#"[{"tool":"Design_X"}]"#).is_err());
            assert!(parse("{\"tool\":\"state\"}\nnot json").unwrap_err().starts_with("Line 2"));
            let many = format!("[{}]", vec![r#"{"tool":"state"}"#; MAX_STEPS + 1].join(","));
            assert!(parse(&many).unwrap_err().contains("At most"));
        }

        #[test]
        fn substitutes_values_and_text() {
            let mut vars = Map::new();
            vars.insert("did".into(), json!("d1"));
            vars.insert("version".into(), json!(4));
            vars.insert("last".into(), json!({"ids":["n1","n2"],"x":{"y":true}}));
            let out = substitute(
                &json!({"did":"${did}","expectedVersion":"${version}","ids":["${last.ids.1}"],"note":"v${version} of ${did}","flag":"${last.x.y}"}),
                &vars,
            )
            .unwrap();
            assert_eq!(out, json!({"did":"d1","expectedVersion":4,"ids":["n2"],"note":"v4 of d1","flag":true}));
            assert!(substitute(&json!("${nope}"), &vars).unwrap_err().contains("Unknown ${nope}"));
            assert!(substitute(&json!("a ${did"), &vars).unwrap_err().contains("Unclosed"));
        }

        #[test]
        fn captures_design_and_labels() {
            let mut vars = Map::new();
            capture(&json!({"design":{"did":"d9","version":3}}), Some("made"), &mut vars);
            assert_eq!(vars["did"], json!("d9"));
            assert_eq!(vars["version"], json!(3));
            assert_eq!(vars["made"]["design"]["did"], json!("d9"));
            capture(&json!({"did":"d10","version":5}), None, &mut vars);
            assert_eq!(vars["did"], json!("d10"));
            assert_eq!(vars["version"], json!(5));
        }

        #[test]
        fn batch_chains_and_stops_on_failure() {
            let seen = RefCell::new(Vec::new());
            let steps = parse(
                r#"[{"tool":"execute","args":{"snippet":"x"}},
                    {"tool":"export","args":{"did":"${did}","format":"svg"}},
                    {"tool":"state","args":{"did":"${did}"}}]"#,
            )
            .unwrap();
            let mut out = Vec::new();
            let sum = block(run(
                &steps,
                |tool, args| {
                    seen.borrow_mut().push((tool.clone(), args.clone()));
                    async move {
                        match tool.as_str() {
                            "design_execute" => Ok(json!({"did":"d1","version":2})),
                            "design_export" => Ok(json!({"error":"Export needs a window"})),
                            _ => Ok(json!({})),
                        }
                    }
                },
                &Options { keep_going: false },
                &mut out,
            ))
            .unwrap();
            assert_eq!(sum, Summary { ok: 1, failed: 1, skipped: 1 });
            assert_eq!(seen.borrow()[1].1, json!({"did":"d1","format":"svg"}));
            assert_eq!(seen.borrow().len(), 2);
            let lines: Vec<Value> = String::from_utf8(out)
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            assert_eq!(lines[1]["error"], json!("Export needs a window"));
            assert_eq!(lines[2]["skipped"], json!(true));
        }

        #[test]
        fn batch_keeps_going_and_reports_transport_errors() {
            let steps = parse("{\"tool\":\"state\"}\n{\"tool\":\"state\",\"args\":{\"did\":\"${did}\"}}\n{\"tool\":\"guide\"}").unwrap();
            let mut out = Vec::new();
            let sum = block(run(
                &steps,
                |tool, _| async move {
                    if tool == "design_guide" { Err("Zeron isn't running".into()) } else { Ok(json!({})) }
                },
                &Options { keep_going: true },
                &mut out,
            ))
            .unwrap();
            // step 2 fails on the unknown ${did}, step 3 on transport: both reported, none skipped
            assert_eq!(sum, Summary { ok: 1, failed: 2, skipped: 0 });
            let text = String::from_utf8(out).unwrap();
            assert!(text.contains("Unknown ${did}"));
            assert!(text.contains("Zeron isn't running"));
        }

        #[test]
        fn names_stay_inside_the_folder() {
            assert_eq!(safe_name("Board.svg").unwrap(), PathBuf::from("Board.svg"));
            assert_eq!(safe_name("images/a.png").unwrap(), PathBuf::from("images/a.png"));
            for bad in ["", "../x", "/etc/passwd", "a/../../b", ".hidden", "a/.git/x", "c:\\x", "a\\b", "x\0y", "./"] {
                assert!(safe_name(bad).is_err(), "{bad:?}");
            }
            assert!(safe_name(&"a".repeat(256)).is_err());
        }

        #[test]
        fn decodes_text_and_base64_and_refuses_errors() {
            let e = decode(&json!({"files":[{"name":"a.svg","mime":"image/svg+xml","text":"<svg/>"},
                                            {"name":"img/p.png","base64":"iVBORw=="}],
                                   "warnings":["font fallback"],"partial":false}))
            .unwrap();
            assert_eq!(e.files[0].1, b"<svg/>");
            assert_eq!(e.files[1].1, vec![0x89, b'P', b'N', b'G']);
            assert_eq!(e.warnings, vec!["font fallback"]);
            assert!(!e.partial);
            assert_eq!(decode(&json!({"error":"Missing raster slot r1"})).err().unwrap(), "Missing raster slot r1");
            assert!(decode(&json!({"files":[]})).is_err());
            assert!(decode(&json!({"files":[{"name":"../a","text":""}]})).is_err());
            assert!(decode(&json!({"files":[{"name":"a","base64":"@@"}]})).unwrap_err().contains("bad base64"));
            assert!(decode(&json!({"files":[{"name":"a"}]})).unwrap_err().contains("no content"));
            assert!(decode(&json!({"files":[{"name":"a","text":"1"},{"name":"a","text":"2"}]})).unwrap_err().contains("twice"));
            assert!(decode(&json!({"files":[{"name":"a","text":"1"}],"partial":true})).unwrap().partial);
        }

        fn scratch(tag: &str) -> PathBuf {
            let base = std::env::var_os("DESIGN_BATCH_SCRATCH")
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::temp_dir());
            let d = base.join(format!("design-batch-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            d
        }

        #[test]
        fn writes_one_file_or_a_folder_and_never_overwrites_silently() {
            let d = scratch("write");
            let one = Export { files: vec![("Board.svg".into(), b"<svg/>".to_vec())], warnings: vec![], partial: false };
            let file = d.join("out.svg");
            assert_eq!(write(&file, &one, false).unwrap(), vec![file.clone()]);
            assert_eq!(std::fs::read(&file).unwrap(), b"<svg/>");
            assert!(write(&file, &one, false).unwrap_err().contains("--force"));
            write(&file, &one, true).unwrap();
            let many = Export {
                files: vec![(format!("a.{DESIGN_FILE_EXT}").into(), b"{}".to_vec()), ("images/i.png".into(), vec![1, 2])],
                warnings: vec![],
                partial: false,
            };
            let folder = d.join("project");
            let paths = write(&folder, &many, false).unwrap();
            assert_eq!(paths, vec![folder.join(format!("a.{DESIGN_FILE_EXT}")), folder.join("images/i.png")]);
            assert_eq!(std::fs::read(folder.join("images/i.png")).unwrap(), vec![1, 2]);
            // all-or-nothing: one existing target refuses the whole export
            std::fs::remove_file(folder.join(format!("a.{DESIGN_FILE_EXT}"))).unwrap();
            assert!(write(&folder, &many, false).is_err());
            assert!(!folder.join(format!("a.{DESIGN_FILE_EXT}")).exists());
            assert!(std::fs::read_dir(&folder).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".part")));
            std::fs::remove_dir_all(&d).unwrap();
        }

        #[test]
        fn export_args_validate() {
            assert_eq!(
                export_args("d1", "SVG", Some("p2"), &[], None, false).unwrap(),
                json!({"did":"d1","format":"svg","page":"p2"})
            );
            assert_eq!(
                export_args("d1", "png", None, &["n1".into()], Some(2.0), true).unwrap(),
                json!({"did":"d1","format":"png","ids":["n1"],"scale":2.0,"partial":true})
            );
            assert!(export_args("d1", "gif", None, &[], None, false).unwrap_err().contains("one of"));
            assert!(export_args(" ", "svg", None, &[], None, false).is_err());
            assert!(export_args("d1", "svg", Some("p"), &["n".into()], None, false).unwrap_err().contains("not both"));
            assert!(export_args("d1", "png", None, &[], Some(9.0), false).unwrap_err().contains("scale"));
        }

        #[test]
        fn shell_lines() {
            assert_eq!(shell_line("  ").unwrap(), Line::Empty);
            assert_eq!(shell_line(":quit").unwrap(), Line::Quit);
            assert_eq!(shell_line(":tools").unwrap(), Line::Tools);
            assert_eq!(shell_line("state").unwrap(), Line::Call("design_state".into(), json!({})));
            assert_eq!(
                shell_line("style {\"query\": \"warm\"}").unwrap(),
                Line::Call("design_style".into(), json!({"query":"warm"}))
            );
            assert!(shell_line("state [1]").unwrap_err().contains("object"));
            assert!(shell_line("state {").unwrap_err().contains("JSON"));
            assert!(shell_line(":rm").unwrap_err().contains("Unknown command"));
        }

        #[test]
        fn shell_session() {
            let input = b"state\nexport {\"did\":\"${did}\"}\n:tools\nbogus {\n:quit\nstate\n";
            let mut out = Vec::new();
            let sum = block(shell(
                &mut &input[..],
                &mut out,
                |tool, args| async move {
                    match tool.as_str() {
                        "design_state" => Ok(json!({"design":{"did":"d1","version":1}})),
                        _ => Ok(json!({"error": format!("no file for {}", args["did"])})),
                    }
                },
                || async { Ok(vec!["design_state".to_string(), "design_export".into()]) },
            ))
            .unwrap();
            let text = String::from_utf8(out).unwrap();
            assert_eq!(sum, Summary { ok: 1, failed: 1, skipped: 0 });
            assert!(text.contains("error: no file for \"d1\""), "{text}");
            assert!(text.contains("design_export"));
            assert!(text.contains("error: Not valid JSON"));
        }
    }
}
