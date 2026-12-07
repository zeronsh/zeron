use serde_json::{Value as Json, json};
use zgx_script::{ScriptHost, Value};

use crate::engine;

pub const DIFF_MAX_LINES: usize = 600;
pub const OUTPUT_MAX_LINES: usize = 400;
const LINE_MAX_CHARS: usize = 8 * 1024;

const OUTPUT_MAX_CHUNKS: usize = 64;

pub fn install(host: &ScriptHost) {
    host.async_action("chat.tool_output", |arg| async move {
        let doc = arg.field("chat").map(crate::auth::text).unwrap_or_default();
        let id = arg.field("id").map(crate::auth::text).unwrap_or_default();
        let execution_key = arg
            .field("execution_key")
            .map(crate::auth::text)
            .filter(|k| !k.is_empty());
        if doc.is_empty() || id.is_empty() {
            return Err("failed".into());
        }
        let mut params = json!({ "chatId": doc, "toolId": id, "offset": 0 });
        if let Some(key) = execution_key {
            params["executionKey"] = Json::String(key);
        }
        if let Some(device) = crate::chat::host_of(&doc) {
            params["targetDeviceId"] = Json::String(device);
        }
        let mut text = String::new();
        for _ in 0..OUTPUT_MAX_CHUNKS {
            let chunk = engine::get().call("ReadToolOutput", params.clone()).await.map_err(|e| output_error(&e))?;
            text.push_str(chunk["text"].as_str().unwrap_or_default());
            if chunk["done"].as_bool() == Some(true) {
                return Ok(whole_output_value(&text, &chunk));
            }
            let next = chunk["nextOffset"].as_u64().unwrap_or(0);
            if next <= params["offset"].as_u64().unwrap_or(0) {
                break;
            }
            params["offset"] = json!(next);
        }
        Err("failed".into())
    });

    host.async_action("chat.tool_blob", |arg| async move {
        let blob = arg.field("ref").map(crate::auth::text).unwrap_or_default();
        if blob.is_empty() {
            return Err("no ref".into());
        }
        let reply = engine::get().call("FetchToolBlob", json!({ "blobRef": blob })).await?;
        let text = reply["text"].as_str().unwrap_or_default();
        blob_value(&blob, text).ok_or_else(|| "Nothing to show".to_string())
    });
}

fn whole_output_value(text: &str, last: &Json) -> Value {
    let mut fields = vec![
        ("kind", Value::from("output")),
        ("text", Value::from(text)),
        ("trimmed", Value::Bool(last["trimmed"].as_bool() == Some(true))),
    ];
    if let Some(code) = last["exitCode"].as_i64() {
        fields.push(("exit_code", Value::Num(code as f64)));
    }
    Value::record(fields)
}

fn output_error(error: &str) -> String {
    let word = if engine::outcome(error) == "offline" {
        "offline"
    } else if error.to_ascii_lowercase().contains("unknown method") {
        "update"
    } else if error.contains("tool_output.unavailable") || error.contains("chat not found") {
        "unavailable"
    } else if error.contains("tool_output.not_finished") {
        "running"
    } else {
        "failed"
    };
    word.to_owned()
}

fn blob_value(blob: &str, text: &str) -> Option<Value> {
    if blob.ends_with(".diff") {
        let diff: Json = serde_json::from_str(text).ok()?;
        return diff_value(&diff);
    }
    output_value(text, OUTPUT_MAX_LINES)
}

pub fn output_value(text: &str, max: usize) -> Option<Value> {
    let mut lines: Vec<String> = text.lines().map(cut).collect();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        return None;
    }
    let more = lines.len().saturating_sub(max);
    lines.truncate(max);
    Some(Value::record([
        ("kind", Value::from("output")),
        ("lines", Value::List(lines.iter().map(|l| Value::from(l.as_str())).collect::<Vec<_>>().into())),
        ("more", Value::Num(more as f64)),
    ]))
}

fn cut(line: &str) -> String {
    match line.char_indices().nth(LINE_MAX_CHARS) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_owned(),
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Line {
    kind: &'static str,
    old: Option<usize>,
    new: Option<usize>,
    text: String,
}

pub fn diff_value(diff: &Json) -> Option<Value> {
    let path = diff["path"].as_str().unwrap_or_default();
    let old = diff["oldText"].as_str().unwrap_or("");
    let new = diff["newText"].as_str()?;
    let base = diff["startLine"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n >= 1)
        .unwrap_or(1);
    let truncated = diff["truncated"].as_bool() == Some(true);
    let (mut lines, mut added, mut removed) = diff_lines(old, new, base);
    if let Some(a) = diff["totalAdditions"].as_u64().and_then(|n| usize::try_from(n).ok()) {
        added = a;
    }
    if let Some(d) = diff["totalDeletions"].as_u64().and_then(|n| usize::try_from(n).ok()) {
        removed = d;
    }
    if truncated {
        lines.push(Line {
            kind: "hunk",
            old: None,
            new: None,
            text: "… diff truncated — later edits omitted".to_owned(),
        });
    }
    if lines.is_empty() {
        return None;
    }
    let more = lines.len().saturating_sub(DIFF_MAX_LINES);
    lines.truncate(DIFF_MAX_LINES);
    let num = |n: Option<usize>| n.map_or(Value::Nil, |n| Value::Num(n as f64));
    Some(Value::record([
        ("kind", Value::from("diff")),
        ("path", Value::from(path)),
        (
            "lines",
            Value::List(
                lines
                    .into_iter()
                    .map(|l| {
                        Value::record([
                            ("kind", Value::from(l.kind)),
                            ("old", num(l.old)),
                            ("new", num(l.new)),
                            ("text", Value::from(l.text.as_str())),
                        ])
                    })
                    .collect::<Vec<_>>()
                    .into(),
            ),
        ),
        ("added", Value::Num(added as f64)),
        ("removed", Value::Num(removed as f64)),
        ("more", Value::Num(more as f64)),
    ]))
}

fn diff_lines(old: &str, new: &str, base: usize) -> (Vec<Line>, usize, usize) {
    let diff = similar::TextDiff::from_lines(old, new);
    let mut out = Vec::new();
    let (mut added, mut removed) = (0, 0);
    for group in diff.grouped_ops(3) {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };
        let (o, n) = (first.old_range().start, first.new_range().start);
        let (ol, nl) = (last.old_range().end - o, last.new_range().end - n);
        out.push(Line { kind: "hunk", old: None, new: None, text: format!("@@ -{},{ol} +{},{nl} @@", o + base, n + base) });
        for op in &group {
            for change in diff.iter_changes(op) {
                let text = change.value().trim_end_matches(['\n', '\r']).to_string();
                let (kind, old, new) = match change.tag() {
                    similar::ChangeTag::Equal => (" ", change.old_index().map(|i| i + base), change.new_index().map(|i| i + base)),
                    similar::ChangeTag::Delete => {
                        removed += 1;
                        ("-", change.old_index().map(|i| i + base), None)
                    }
                    similar::ChangeTag::Insert => {
                        added += 1;
                        ("+", None, change.new_index().map(|i| i + base))
                    }
                };
                out.push(Line { kind, old, new, text });
            }
        }
    }
    (out, added, removed)
}

pub fn tool_fields(part: &Json) -> Vec<(&'static str, Value)> {
    let mut fields = Vec::new();
    if let Some(output) = part["output"].as_str().filter(|o| !o.trim().is_empty()) {
        fields.push(("output", Value::from(output)));
    }
    let text = |k: &str| part[k].as_str().filter(|v| !v.is_empty());
    if let Some(r) = text("outputRef") {
        fields.push(("output_ref", Value::from(r)));
    }
    if let Some(n) = part["outputBytes"].as_u64() {
        fields.push(("output_bytes", Value::Num(n as f64)));
    }
    if let Some(code) = part["exitCode"].as_i64() {
        fields.push(("exit_code", Value::Num(code as f64)));
    }
    if part["outputTruncated"].as_bool() == Some(true) {
        fields.push(("output_truncated", Value::Bool(true)));
        if let Some(n) = part["outputLines"].as_u64() {
            fields.push(("output_lines", Value::Num(n as f64)));
        }
        if let Some(doc) = text("chat") {
            fields.push(("chat", Value::from(doc)));
        }
    }
    if let Some(key) = text("executionKey") {
        fields.push(("execution_key", Value::from(key)));
    }
    if let Some(r) = text("diffRef") {
        fields.push(("diff_ref", Value::from(r)));
    }
    if let Some(stats) = part["diffStats"].as_array().filter(|s| !s.is_empty()) {
        let rows: Vec<Value> = stats
            .iter()
            .map(|s| {
                Value::record([
                    ("path", Value::from(s["path"].as_str().unwrap_or_default())),
                    ("added", Value::Num(s["additions"].as_f64().unwrap_or(0.0))),
                    ("removed", Value::Num(s["deletions"].as_f64().unwrap_or(0.0))),
                ])
            })
            .collect();
        fields.push(("stats", Value::List(rows.into())));
    }
    if part["diff"].is_object()
        && let Some(diff) = diff_value(&part["diff"])
    {
        fields.push(("diff", diff));
    }
    if let Some(pictures) = pictures_value(part) {
        fields.push(("pictures", pictures));
    }
    fields
}

const MAX_PICTURES: usize = 4;

fn pictures_value(part: &Json) -> Option<Value> {
    let data_dir = engine::data_dir();
    pictures_in(part, data_dir.as_deref())
}

fn pictures_in(part: &Json, data_dir: Option<&std::path::Path>) -> Option<Value> {
    let paths: Vec<&str> = part["previewPaths"]
        .as_array()?
        .iter()
        .filter_map(Json::as_str)
        .filter(|p| stored_tool_picture(p, data_dir))
        .take(MAX_PICTURES)
        .collect();
    if paths.is_empty() {
        return None;
    }
    let named = (paths.len() == 1)
        .then(|| part["call"]["path"].as_str().and_then(file_name))
        .flatten();
    let list: Vec<Value> = paths
        .iter()
        .map(|path| {
            let name = named.or_else(|| file_name(path)).unwrap_or_default();
            Value::record([("path", Value::from(*path)), ("name", Value::from(name))])
        })
        .collect();
    Some(Value::List(list.into()))
}

fn stored_tool_picture(path: &str, data_dir: Option<&std::path::Path>) -> bool {
    let Some(name) = file_name(path) else {
        return false;
    };
    let Some(stem) = ["png", "jpg", "webp", "gif"]
        .iter()
        .find_map(|ext| name.strip_suffix(&format!("-image.{ext}")))
    else {
        return false;
    };
    let mut parts = stem.splitn(3, '-');
    let hex = |s: Option<&str>, len: usize| {
        s.is_some_and(|s| s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    if parts.next() != Some("tool") || !hex(parts.next(), 16) || !hex(parts.next(), 64) {
        return false;
    }
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return true;
    };
    let within = || -> Option<bool> {
        let file = std::fs::canonicalize(path).ok()?;
        let data = std::fs::canonicalize(data_dir?).ok()?;
        Some(file.starts_with(data) && file.components().any(|c| c.as_os_str() == "uploads"))
    };
    meta.is_file()
        && meta.len() <= zeron_proto::IMAGE_MAX_BYTES as u64
        && within().unwrap_or(false)
}

fn file_name(path: &str) -> Option<&str> {
    path.rsplit(['/', '\\']).find(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const STORED: &str = "/home/me/.zeron/uploads/tool-0123456789abcdef-0000000000000000000000000000000000000000000000000000000000000001-image.png";

    #[test]
    fn a_result_s_stored_pictures_are_the_row_s_named_as_the_call_s_file() {
        let part = json!({
            "kind": "tool", "id": "t1", "isError": false,
            "call": { "kind": "readFile", "path": "/home/me/scratch/shot.png" },
            "previewPaths": [STORED],
        });
        let fields = tool_fields(&part);
        let (_, pictures) = fields.iter().find(|(k, _)| *k == "pictures").expect("pictures");
        let Value::List(list) = pictures else { panic!("not a list: {pictures:?}") };
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].field("path").map(crate::auth::text).as_deref(), Some(STORED));
        assert_eq!(list[0].field("name").map(crate::auth::text).as_deref(), Some("shot.png"));
        let two = STORED.replace("01-image.png", "02-image.png");
        let several = json!({
            "kind": "tool", "id": "t3",
            "call": { "kind": "readFile", "path": "/home/me/scratch/shot.png" },
            "previewPaths": [STORED, two],
        });
        let Some(Value::List(list)) = pictures_in(&several, None) else { panic!("no pictures") };
        let names: Vec<_> = list.iter().map(|p| p.field("name").map(crate::auth::text).unwrap_or_default()).collect();
        assert!(names.iter().all(|n| n.starts_with("tool-") && n.ends_with("-image.png")), "{names:?}");
        let bare = json!({ "kind": "tool", "id": "t2", "call": { "kind": "readFile", "path": "/x/a.png" } });
        assert!(!tool_fields(&bare).iter().any(|(k, _)| *k == "pictures"));
    }

    #[test]
    fn only_the_engines_stored_copies_are_pictures() {
        let data = tempfile::tempdir().unwrap();
        let uploads = data.path().join("orgs").join("o").join("uploads");
        std::fs::create_dir_all(&uploads).unwrap();
        let name = "tool-0123456789abcdef-0000000000000000000000000000000000000000000000000000000000000001-image.png";
        let inside = uploads.join(name);
        std::fs::write(&inside, b"\x89PNG\r\n\x1a\n").unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let outside = elsewhere.path().join(name);
        std::fs::write(&outside, b"\x89PNG\r\n\x1a\n").unwrap();
        let big = uploads.join(name.replace("01-image", "02-image"));
        std::fs::File::create(&big).unwrap().set_len(zeron_proto::IMAGE_MAX_BYTES as u64 + 1).unwrap();
        let dir = Some(data.path());
        let ok = |p: &std::path::Path| stored_tool_picture(p.to_str().unwrap(), dir);
        assert!(ok(&inside));
        assert!(!ok(&outside), "a copy outside the engine's data");
        assert!(!ok(&big), "larger than a picture can be");
        assert!(!stored_tool_picture(inside.to_str().unwrap(), None), "no data dir to check against");
        #[cfg(unix)]
        {
            let link = uploads.join(name.replace("01-image", "03-image"));
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(!ok(&link), "a link out of uploads");
        }
        for path in ["/dev/zero", "/etc/hosts", "/home/me/Pictures/private.png", "/x/uploads/ab12-image.png", "/x/uploads/tool-0123-01-image.png", ""] {
            assert!(!stored_tool_picture(path, dir), "{path}");
        }
        assert!(stored_tool_picture(&format!("/Users/other/.zeron/uploads/{name}"), dir));
    }

    #[test]
    fn a_diff_is_hunks_with_three_lines_of_context_numbered_from_one() {
        let old = (1..=20).map(|i| format!("line {i}\n")).collect::<String>();
        let new = old.replace("line 10\n", "line ten\nline 10.5\n");
        let (lines, added, removed) = diff_lines(&old, &new, 1);
        assert_eq!((added, removed), (2, 1));
        assert_eq!(lines[0].kind, "hunk");
        assert_eq!(lines[0].text, "@@ -7,7 +7,8 @@");
        assert_eq!(lines[1], Line { kind: " ", old: Some(7), new: Some(7), text: "line 7".into() });
        let minus = lines.iter().find(|l| l.kind == "-").unwrap();
        assert_eq!((minus.old, minus.new, minus.text.as_str()), (Some(10), None, "line 10"));
        let plus: Vec<_> = lines.iter().filter(|l| l.kind == "+").map(|l| (l.new, l.text.as_str())).collect();
        assert_eq!(plus, vec![(Some(10), "line ten"), (Some(11), "line 10.5")]);
        assert_eq!(lines.last().unwrap().text, "line 13");

        // Trimmed excerpts carry startLine so source line numbers are preserved.
        let (shifted, _, _) = diff_lines("ctx1\nctx2\nctx3\nbefore\ntail1\n", "ctx1\nctx2\nctx3\nafter\ntail1\n", 2498);
        assert_eq!(shifted[0].text, "@@ -2498,5 +2498,5 @@");
        let del = shifted.iter().find(|l| l.kind == "-").unwrap();
        assert_eq!((del.old, del.text.as_str()), (Some(2501), "before"));
        let add = shifted.iter().find(|l| l.kind == "+").unwrap();
        assert_eq!((add.new, add.text.as_str()), (Some(2501), "after"));
    }

    #[test]
    fn output_drops_trailing_blanks_and_counts_what_it_leaves_out() {
        let text = (1..=30).map(|i| format!("{i}\n")).collect::<String>() + "\n\n";
        let Some(Value::Map(fields)) = output_value(&text, 24) else { panic!() };
        let get = |k: &str| fields.iter().find(|(n, _)| &**n == k).map(|(_, v)| v.clone()).unwrap();
        let Value::List(lines) = get("lines") else { panic!() };
        assert_eq!(lines.len(), 24);
        assert!(matches!(get("more"), Value::Num(n) if n == 6.0));
        assert!(output_value("\n \n", 24).is_none());
    }

    #[test]
    fn a_part_brings_its_summary_counts_and_refs() {
        let part = json!({
            "output": "ok",
            "outputRef": "c/p1",
            "outputBytes": 12345,
            "diffRef": "c/p1.diff",
            "diffStats": [{ "path": "src/a.rs", "additions": 3, "deletions": 1 }],
        });
        let names: Vec<_> = tool_fields(&part).into_iter().map(|(k, _)| k).collect();
        assert_eq!(names, vec!["output", "output_ref", "output_bytes", "diff_ref", "stats"]);
        let old = json!({ "diff": { "path": "a.txt", "oldText": "a\n", "newText": "b\n" } });
        assert_eq!(tool_fields(&old).into_iter().map(|(k, _)| k).collect::<Vec<_>>(), vec!["diff"]);
    }

    #[test]
    fn truncated_diff_preserves_full_totals_and_surfaces_truncation_notice() {
        let diff = diff_value(&json!({
            "path": "src/big.rs",
            "oldText": "let a = 1;\n",
            "newText": "let a = 2;\n",
            "startLine": 10,
            "truncated": true,
            "totalAdditions": 5,
            "totalDeletions": 3,
        }))
        .expect("truncated diff renders");
        assert_eq!(diff.field("added"), Some(&Value::Num(5.0)));
        assert_eq!(diff.field("removed"), Some(&Value::Num(3.0)));
        let Some(Value::List(lines)) = diff.field("lines") else {
            panic!("expected lines list");
        };
        let last = lines.last().expect("truncation notice line");
        assert_eq!(last.field("kind"), Some(&Value::from("hunk")));
        assert!(
            matches!(last.field("text"), Some(Value::Str(s)) if s.contains("truncated")),
            "expected truncation notice in last line, got {last:?}"
        );
    }

    #[test]
    fn a_failed_whole_output_read_is_one_word() {
        for (error, word) in [
            ("offline", "offline"),
            ("relay: device unreachable", "offline"),
            ("unknown method: ReadToolOutput", "update"),
            ("capability error: tool_output.unavailable", "unavailable"),
            ("bad params: chat not found", "unavailable"),
            ("capability error: tool_output.not_finished", "running"),
            ("bad params: Only a command's output can be shown in full.", "failed"),
        ] {
            assert_eq!(output_error(error), word, "{error}");
        }
    }

    #[test]
    fn a_whole_output_brings_its_text_trim_and_exit_code() {
        let value = whole_output_value("a\nb", &json!({ "done": true, "trimmed": true, "exitCode": 1 }));
        assert_eq!(value.field("text"), Some(&Value::from("a\nb")));
        assert_eq!(value.field("trimmed"), Some(&Value::Bool(true)));
        assert!(matches!(value.field("exit_code"), Some(Value::Num(n)) if *n == 1.0));
    }
}
