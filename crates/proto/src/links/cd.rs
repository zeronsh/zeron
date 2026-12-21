
pub fn cd_operands(script: &str) -> Vec<String> {
    let mut operands = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut word_open = false;
    for tok in tokens(script) {
        let first = tok.as_bytes()[0];
        if !matches!(first, b'"' | b'\'' | b'#') && tok.contains("<<") {
            break;
        }
        if matches!(first, b';' | b'&' | b'|' | b'(' | b')' | b'\n') {
            end_command(&mut words, &mut operands);
            word_open = false;
        } else if matches!(first, b' ' | b'\t' | b'\r') || (!word_open && first == b'#') {
            word_open = false;
        } else if word_open {
            words.last_mut().unwrap().push_str(&tok);
        } else {
            words.push(tok);
            word_open = true;
        }
    }
    end_command(&mut words, &mut operands);
    operands
}

pub fn agent_dirs<S: AsRef<str>>(cmds: &[S], root: &str) -> Vec<String> {
    let mut seq: Vec<String> = Vec::new();
    let mut current = Some(root.trim_end_matches('/').to_string());
    for cmd in cmds {
        current = walk(cmd.as_ref(), current, &mut seq);
    }
    let mut out: Vec<String> = Vec::new();
    for d in seq.iter().rev() {
        if !out.contains(d) {
            out.push(d.clone());
        }
        if out.len() == 8 {
            break;
        }
    }
    out
}

fn walk(script: &str, current: Option<String>, seq: &mut Vec<String>) -> Option<String> {
    let mut stack = vec![current];
    let mut words: Vec<String> = Vec::new();
    let mut word_open = false;
    let mut toks = tokens(script).into_iter().peekable();
    while let Some(tok) = toks.next() {
        let first = tok.as_bytes()[0];
        if !matches!(first, b'"' | b'\'' | b'#') && tok.contains("<<") {
            break;
        }
        if matches!(first, b';' | b'&' | b'|' | b'(' | b')' | b'\n') {
            let redirect = (word_open
                && words.last().is_some_and(|w| w.ends_with('>') || w.ends_with('<')))
                || toks.peek().is_some_and(|t| t.starts_with('>') || t.starts_with('<'));
            let background = first == b'&' && !redirect && toks.peek().is_none_or(|t| t != "&");
            if first == b'&' && !background && !redirect {
                toks.next();
            }
            if background {
                let mut scratch = stack.last().unwrap().clone();
                end_command_walk(&mut words, &mut scratch, seq);
            } else {
                end_command_walk(&mut words, stack.last_mut().unwrap(), seq);
            }
            word_open = false;
            if first == b'(' {
                stack.push(stack.last().unwrap().clone());
            } else if first == b')' && stack.len() > 1 {
                stack.pop();
            }
        } else if matches!(first, b' ' | b'\t' | b'\r') || (!word_open && first == b'#') {
            word_open = false;
        } else if word_open {
            words.last_mut().unwrap().push_str(&tok);
        } else {
            words.push(tok);
            word_open = true;
        }
    }
    end_command_walk(&mut words, stack.last_mut().unwrap(), seq);
    stack.into_iter().next().unwrap()
}

fn end_command_walk(words: &mut Vec<String>, cur: &mut Option<String>, seq: &mut Vec<String>) {
    if !words.is_empty() {
        let name = &words[0];
        let rest = &words[1..];
        if name == "cd" {
            match rest.iter().find(|w| !cd_option(w)) {
                None => *cur = None,
                Some(op) => {
                    let path = unquote(op);
                    if path.is_empty()
                        || expandable(path)
                        || path.contains('\\')
                        || path.starts_with('~')
                        || path.starts_with("//")
                    {
                        *cur = None;
                    } else if path.starts_with('/') {
                        let abs = normalize(path);
                        *cur = Some(abs.clone());
                        seq.push(abs);
                    } else if let Some(c) = cur.clone() {
                        let abs = normalize(&format!("{c}/{path}"));
                        *cur = Some(abs.clone());
                        seq.push(abs);
                    }
                }
            }
        } else if shell_name(name) {
            if let Some(inner) = shell_inner(rest) {
                walk(&inner, cur.clone(), seq);
            }
        }
    }
    words.clear();
}

fn expandable(path: &str) -> bool {
    path
        .bytes()
        .any(|b| matches!(b, b'$' | b'`' | b'*' | b'?' | b'[' | b']' | b'{' | b'}' | b'"' | b'\''))
}

fn shell_inner(rest: &[String]) -> Option<String> {
    let flag = rest.iter().position(|w| c_flag(w))?;
    let idx = if rest.get(flag + 1).is_some_and(|w| w == "--") { flag + 2 } else { flag + 1 };
    let inner = rest.get(idx)?;
    let b = inner.as_bytes();
    if inner.len() >= 2 && matches!(b[0], b'"' | b'\'') && b[inner.len() - 1] == b[0] {
        Some(inner[1..inner.len() - 1].to_string())
    } else {
        None
    }
}

fn end_command(words: &mut Vec<String>, operands: &mut Vec<String>) {
    if !words.is_empty() {
        let name = &words[0];
        let rest = &words[1..];
        if name == "cd" {
            if let Some(op) = rest.iter().find(|w| !cd_option(w)) {
                operands.push(op.clone());
            }
        } else if shell_name(name) && let Some(inner) = shell_inner(rest) {
            operands.extend(cd_operands(&inner));
        }
    }
    words.clear();
}

fn cd_option(w: &str) -> bool {
    w == "--" || (w.starts_with('-') && w[1..].bytes().all(|b| matches!(b, b'L' | b'P' | b'e' | b'@')))
}

fn c_flag(w: &str) -> bool {
    let b = w.as_bytes();
    b.len() >= 2
        && b[0] == b'-'
        && b[b.len() - 1] == b'c'
        && b[1..b.len() - 1].iter().all(|b| b.is_ascii_alphabetic())
}

fn shell_name(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name);
    matches!(base, "sh" | "bash" | "zsh" | "dash" | "ksh" | "mksh" | "ash")
}

fn unquote(op: &str) -> &str {
    let b = op.as_bytes();
    if op.len() >= 2 && matches!(b[0], b'"' | b'\'') && b[op.len() - 1] == b[0] {
        &op[1..op.len() - 1]
    } else {
        op
    }
}

fn normalize(path: &str) -> String {
    let mut stack: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            p => stack.push(p),
        }
    }
    format!("/{}", stack.join("/"))
}

fn tokens(script: &str) -> Vec<String> {
    let b = script.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let start = i;
        if c == b' ' || c == b'\t' || c == b'\r' {
            while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\r') {
                i += 1;
            }
        } else if matches!(c, b';' | b'&' | b'|' | b'(' | b')' | b'\n') {
            i += 1;
        } else if c == b'"' || c == b'\'' {
            i += 1;
            while i < b.len() && b[i] != c {
                i += 1;
            }
            if i < b.len() {
                i += 1;
            }
        } else if c == b'#'
            && (start == 0
                || matches!(b[start - 1], b' ' | b'\t' | b'\n' | b'\r' | b';' | b'&' | b'|' | b'(' | b')'))
        {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else {
            while i < b.len()
                && !matches!(b[i], b' ' | b'\t' | b'\r' | b';' | b'&' | b'|' | b'(' | b')' | b'\n' | b'"' | b'\'')
            {
                i += 1;
            }
        }
        out.push(script[start..i].to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ops(script: &str) -> Vec<String> {
        cd_operands(script)
    }

    #[test]
    fn plain_cd() {
        assert_eq!(ops("cd /a/b"), ["/a/b"]);
        assert_eq!(ops("cd /a && cd b"), ["/a", "b"]);
        assert_eq!(ops("cd /a; cd /b"), ["/a", "/b"]);
        assert_eq!(ops("cd '/a b'"), ["'/a b'"]);
        assert_eq!(ops("cd \"/a b\""), ["\"/a b\""]);
        assert_eq!(ops("cd -L /a"), ["/a"]);
        assert_eq!(ops("cd -- /a"), ["/a"]);
        assert_eq!(ops("cd -"), Vec::<String>::new());
        assert_eq!(ops("cd"), Vec::<String>::new());
        assert_eq!(ops("echo x # cd /no"), Vec::<String>::new());
        assert_eq!(ops("echo 'cd /no'"), Vec::<String>::new());
    }

    #[test]
    fn shell_dash_c() {
        assert_eq!(ops("sh -c \"cd /work/x\""), ["/work/x"]);
        assert_eq!(ops("bash -lc \"cd /y\""), ["/y"]);
        assert_eq!(ops("bash -lc -- \"cd /z\""), ["/z"]);
        assert_eq!(ops("/bin/zsh -c 'cd /q && cd r'"), ["/q", "r"]);
        assert_eq!(ops("ksh -c \"cd /k\""), ["/k"]);
        assert_eq!(ops("mksh -c \"cd /m\""), ["/m"]);
        assert_eq!(ops("sh \"cd /w\""), Vec::<String>::new());
        assert_eq!(ops("bash script.sh"), Vec::<String>::new());
        assert_eq!(ops("fish -c \"cd /f\""), Vec::<String>::new());
    }

    #[test]
    fn heredoc_stops_scanning() {
        assert_eq!(ops("cat <<EOF\ncd /no\nEOF"), Vec::<String>::new());
        assert_eq!(ops("cd /yes && cat <<EOF\ncd /no"), ["/yes"]);
    }

    #[test]
    fn agent_dirs_join_and_order() {
        let cmds = vec!["cd apps/zgx".to_string(), "cd src".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/r/apps/zgx/src", "/r/apps/zgx"]);
        let cmds = vec!["cd apps".to_string(), "cd /abs".to_string(), "cd x".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/abs/x", "/abs", "/r/apps"]);
        let cmds = vec!["cd /a".to_string(), "cd /b".to_string(), "cd /a".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/a", "/b"]);
        let cmds = vec!["cd a/./b/../c".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/r/a/c"]);
    }

    #[test]
    fn agent_dirs_skip_expansions_and_network() {
        let cmds = vec![
            "cd $HOME/x".to_string(),
            "cd `pwd`/x".to_string(),
            "cd /a/*".to_string(),
            "cd //host/x".to_string(),
            "cd ~/x".to_string(),
            "cd /real".to_string(),
        ];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/real"]);
        let cmds = vec!["cd /a".to_string(), "cd $X".to_string(), "cd rel".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/a"]);
        let cmds = vec!["cd /a".to_string(), "cd ~/x".to_string(), "cd rel".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/a"]);
        let cmds = vec!["cd /a".to_string(), "cd".to_string(), "cd rel".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/a"]);
        let cmds = vec!["cd /a".to_string(), "cd -".to_string(), "cd rel".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/a"]);
        let cmds = vec!["cd $X".to_string(), "cd rel".to_string(), "cd /abs".to_string(), "cd x".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/abs/x", "/abs"]);
        let cmds: Vec<String> = (0..12).map(|i| format!("cd /d{i}")).collect();
        assert_eq!(agent_dirs(&cmds, "/r").len(), 8);
        assert_eq!(agent_dirs(&cmds, "/r")[0], "/d11");
    }

    #[test]
    fn subshell_and_child_shell_never_move_the_outer_cwd() {
        let cmds = vec!["cd /a && (cd /b)".to_string(), "cd c".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/a/c", "/b", "/a"]);
        let cmds = vec!["(cd /a; cd b)".to_string(), "cd c".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/r/c", "/a/b", "/a"]);
        let cmds = vec!["cd /a".to_string(), "bash -c \"cd x && cd y\"".to_string(), "cd z".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/a/z", "/a/x/y", "/a/x", "/a"]);
        let cmds = vec!["cd /a & cd b".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/r/b", "/a"]);
        let cmds = vec!["cd /a &".to_string(), "cd b".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/r/b", "/a"]);
        for script in ["cd /a 2>&1 && cd b", "cd /a >/dev/null 2>&1; cd b", "cd /a &>/dev/null && cd b"] {
            assert_eq!(agent_dirs(&[script.to_string()], "/r"), ["/a/b", "/a"], "{script}");
        }
    }
}
