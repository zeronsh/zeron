//! `cd` operands of exec tool commands (plan §5.5), ported from t3code
//! `workspaceBasenameLookup.ts` `cdOperands` @ `7fe33cc483`: skip operands
//! with `$`, backticks or globs, support `sh -c "…"` (shells
//! `sh|bash|zsh|dash|ksh|mksh|ash` with `-c`/`-lc`/`-c --`; without `-c` the
//! script argument is a file, not a command), stop at heredocs, drop network
//! paths. `agent_dirs` builds the lookup list: relative operands join the
//! directory the previous `cd` landed in, starting from `root`; unique, newest
//! first, at most 8.

/// The operands of the `cd` commands in `script`, in order, through
/// `sh -c "<script>"`. Operands keep their quotes; callers unquote.
pub fn cd_operands(script: &str) -> Vec<String> {
    let mut operands = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut word_open = false;
    for tok in tokens(script) {
        let first = tok.as_bytes()[0];
        // A here-document's body is data, and where it ends is the shell's to
        // say.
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

/// The directories exec commands (oldest first) changed into, newest first,
/// unique, at most 8 (plan §5.5). A relative operand joins the directory the
/// previous `cd` landed in, starting from `root`. After a `cd` the shell
/// expands (`$`, backticks, globs, `~`), a network path, a bare `cd` (home) or
/// `cd -`, the cwd is unknown until the next absolute `cd` — relative operands
/// in between are skipped. A subshell `( … )` never moves the outer cwd.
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

/// Walk one script, chaining `cd` operands onto `current`; returns the final
/// cwd. A subshell `( … )` and an `sh -c "…"` child chain on a copy — neither
/// moves the outer cwd.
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
            // `&&` is a logical and; a single trailing `&` runs the command
            // in a background subshell — like `( … )`, it never moves the
            // outer cwd (its directories still count). An `&` of a redirect
            // (`2>&1`, `>&2`, `&>/dev/null`) is neither.
            let redirect = (word_open
                && words.last().is_some_and(|w| w.ends_with('>') || w.ends_with('<')))
                || toks.peek().is_some_and(|t| t.starts_with('>') || t.starts_with('<'));
            let background = first == b'&' && !redirect && toks.peek().is_none_or(|t| t != "&");
            if first == b'&' && !background && !redirect {
                toks.next(); // the second `&`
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

/// One command finished: apply a `cd` to the cwd, or walk an `sh -c "…"`
/// body as a child shell.
fn end_command_walk(words: &mut Vec<String>, cur: &mut Option<String>, seq: &mut Vec<String>) {
    if !words.is_empty() {
        let name = &words[0];
        let rest = &words[1..];
        if name == "cd" {
            match rest.iter().find(|w| !cd_option(w)) {
                // A bare `cd` (home) or `cd -` (old pwd): cwd unknown.
                None => *cur = None,
                Some(op) => {
                    let path = unquote(op);
                    // POSIX: `\` is never a separator; `\\host` and `//host`
                    // are network paths.
                    if path.is_empty()
                        || expandable(path)
                        || path.contains('\\')
                        || path.starts_with('~')
                        || path.starts_with("//")
                    {
                        // The shell knows where it went; we don't.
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
                    // A relative `cd` onto an unknown cwd stays unknown.
                }
            }
        } else if shell_name(name) {
            // A child shell chains locally; the outer cwd never moves.
            if let Some(inner) = shell_inner(rest) {
                walk(&inner, cur.clone(), seq);
            }
        }
    }
    words.clear();
}

/// The shell would expand these, and only it knows to what.
fn expandable(path: &str) -> bool {
    path
        .bytes()
        .any(|b| matches!(b, b'$' | b'`' | b'*' | b'?' | b'[' | b']' | b'{' | b'}' | b'"' | b'\''))
}

/// The unquoted body of `sh -c "…"` (`-c`/`-lc`/`-c --`), or `None` when the
/// shell runs a script file.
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

/// One command finished: harvest a `cd` operand or recurse into `sh -c "…"`.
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

/// `-` followed by only `L`/`P`/`e`/`@` (a lone `-` included), or `--`.
fn cd_option(w: &str) -> bool {
    w == "--" || (w.starts_with('-') && w[1..].bytes().all(|b| matches!(b, b'L' | b'P' | b'e' | b'@')))
}

/// `-c`, `-lc`, …: `-`, ASCII letters, ending in `c`.
fn c_flag(w: &str) -> bool {
    let b = w.as_bytes();
    b.len() >= 2
        && b[0] == b'-'
        && b[b.len() - 1] == b'c'
        && b[1..b.len() - 1].iter().all(|b| b.is_ascii_alphabetic())
}

/// `sh`, `bash`, `zsh`, `dash`, `ksh`, `mksh`, `ash`, with a path or not.
fn shell_name(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name);
    matches!(base, "sh" | "bash" | "zsh" | "dash" | "ksh" | "mksh" | "ash")
}

/// One surrounding quote pair removed, when present.
fn unquote(op: &str) -> &str {
    let b = op.as_bytes();
    if op.len() >= 2 && matches!(b[0], b'"' | b'\'') && b[op.len() - 1] == b[0] {
        &op[1..op.len() - 1]
    } else {
        op
    }
}

/// Normalize `.`/`..` segments of an absolute path (POSIX, no symlink
/// resolution; `..` above `/` clamps).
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

/// Shell tokens, as t3code's `SHELL_TOKEN`: a comment (`#` at a word
/// boundary) or quoted string is one token, so a `cd` inside either is not
/// read as a command; separators and whitespace are tokens of their own.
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
                i += 1; // the closing quote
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
        // Delimiters are ASCII; a run of word bytes ends at one, so slices
        // never split a multibyte character.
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
        // Options are not operands; a bare `cd` (home) has none.
        assert_eq!(ops("cd -L /a"), ["/a"]);
        assert_eq!(ops("cd -- /a"), ["/a"]);
        assert_eq!(ops("cd -"), Vec::<String>::new());
        assert_eq!(ops("cd"), Vec::<String>::new());
        // A `cd` in a comment or a string is not a command.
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
        // Without `-c` the argument is a script file, not a command.
        assert_eq!(ops("sh \"cd /w\""), Vec::<String>::new());
        assert_eq!(ops("bash script.sh"), Vec::<String>::new());
        // Not a shell.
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
        // An absolute cd resets the chain.
        let cmds = vec!["cd apps".to_string(), "cd /abs".to_string(), "cd x".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/abs/x", "/abs", "/r/apps"]);
        // Unique, newest first.
        let cmds = vec!["cd /a".to_string(), "cd /b".to_string(), "cd /a".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/a", "/b"]);
        // `.`/`..` normalize.
        let cmds = vec!["cd a/./b/../c".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/r/a/c"]);
    }

    #[test]
    fn agent_dirs_skip_expansions_and_network() {
        // Expansion/network operands are skipped AND leave the cwd unknown:
        // the relative `cd rel` after them must not join a stale directory.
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
        // A bare `cd` goes home; `cd -` the old pwd: both unknown.
        let cmds = vec!["cd /a".to_string(), "cd".to_string(), "cd rel".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/a"]);
        let cmds = vec!["cd /a".to_string(), "cd -".to_string(), "cd rel".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/a"]);
        // The next absolute cd re-anchors the chain.
        let cmds = vec!["cd $X".to_string(), "cd rel".to_string(), "cd /abs".to_string(), "cd x".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/abs/x", "/abs"]);
        // At most 8.
        let cmds: Vec<String> = (0..12).map(|i| format!("cd /d{i}")).collect();
        assert_eq!(agent_dirs(&cmds, "/r").len(), 8);
        assert_eq!(agent_dirs(&cmds, "/r")[0], "/d11");
    }

    #[test]
    fn subshell_and_child_shell_never_move_the_outer_cwd() {
        // `( cd … )` resolves against the outer cwd but does not move it.
        let cmds = vec!["cd /a && (cd /b)".to_string(), "cd c".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/a/c", "/b", "/a"]);
        // Inside the subshell the chain is local.
        let cmds = vec!["(cd /a; cd b)".to_string(), "cd c".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/r/c", "/a/b", "/a"]);
        // `sh -c` chains from the outer cwd, locally.
        let cmds = vec!["cd /a".to_string(), "bash -c \"cd x && cd y\"".to_string(), "cd z".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/a/z", "/a/x/y", "/a/x", "/a"]);
        // `cmd &` runs in a background subshell: the cwd it lands in counts,
        // but the outer cwd never moves.
        let cmds = vec!["cd /a & cd b".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/r/b", "/a"]);
        let cmds = vec!["cd /a &".to_string(), "cd b".to_string()];
        assert_eq!(agent_dirs(&cmds, "/r"), ["/r/b", "/a"]);
        // `&` in a redirect is not background.
        for script in ["cd /a 2>&1 && cd b", "cd /a >/dev/null 2>&1; cd b", "cd /a &>/dev/null && cd b"] {
            assert_eq!(agent_dirs(&[script.to_string()], "/r"), ["/a/b", "/a"], "{script}");
        }
    }
}
