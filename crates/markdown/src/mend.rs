pub const PENDING_LINK_URL: &str = "zeron:pending-link";

#[derive(Default)]
struct Delims {
    list: Vec<OpenDelim>,
    by: [Vec<usize>; 3],
}

impl Delims {
    fn slot(c: char) -> usize {
        match c {
            '*' => 0,
            '_' => 1,
            _ => 2,
        }
    }

    fn push(&mut self, delim: OpenDelim) {
        self.by[Self::slot(delim.ch)].push(self.list.len());
        self.list.push(delim);
    }

    fn last_of(&self, c: char) -> Option<usize> {
        self.by[Self::slot(c)].last().copied()
    }

    fn truncate(&mut self, len: usize) {
        self.list.truncate(len);
        for by in &mut self.by {
            while by.last().is_some_and(|&i| i >= len) {
                by.pop();
            }
        }
    }

    fn clear(&mut self) {
        self.truncate(0);
    }

    fn retain_before(&mut self, pos: usize) {
        let keep = self.list.partition_point(|d| d.pos < pos);
        self.truncate(keep);
    }
}

struct OpenDelim {
    ch: char,
    len: usize,
    pos: usize,
}

pub fn close_hanging(text: &str) -> Option<String> {
    mend(text, false).0
}

pub fn close_hanging_dollar(text: &str) -> Option<String> {
    if !text.ends_with('$') {
        return None;
    }
    match mend(text, true) {
        (Some(mended), true) => Some(mended),
        _ => None,
    }
}

fn mend(text: &str, escape_dollar: bool) -> (Option<String>, bool) {
    let cs: Vec<(usize, char)> = text.char_indices().collect();
    let n = cs.len();
    let at = |i: usize| cs.get(i).map(|&(_, c)| c);

    let mut delims = Delims::default();
    let mut brackets: Vec<usize> = Vec::new();
    let mut code: Option<(usize, usize)> = None;
    let mut last_content: Option<usize> = None;
    let mut pending_url: Option<usize> = None;
    let mut math: Option<(usize, usize)> = None;
    let mut half_closer: Option<usize> = None;
    let mut latex: Option<char> = None;
    let mut inline_closed: Option<usize> = None;
    let last_dollar = cs
        .iter()
        .enumerate()
        .rposition(|(j, &(_, c))| c == '$' && j > 0 && !cs[j - 1].1.is_whitespace());
    let last_paren = cs.windows(2).rposition(|w| w[0].1 == '\\' && w[1].1 == ')');
    let last_bracket = cs.windows(2).rposition(|w| w[0].1 == '\\' && w[1].1 == ']');
    let mut tex_after = vec![false; n + 1];
    for j in (0..n).rev() {
        tex_after[j] = tex_after[j + 1] || matches!(cs[j].1, '\\' | '^' | '_' | '{' | '}' | '=');
    }
    let mut slash = false;
    let word_slash: Vec<bool> = cs
        .iter()
        .map(|&(_, c)| {
            if c.is_whitespace() {
                slash = false;
            } else if c == '/' {
                slash = true;
            }
            slash
        })
        .collect();

    let mut i = 0;
    while i < n {
        let c = cs[i].1;
        if code.is_none() && c == '\\' {
            let next = at(i + 1);
            if let Some(closer) = latex {
                if next == Some(closer) {
                    latex = None;
                }
            } else if math.is_none()
                && matches!(next, Some('(' | '['))
                && !i.checked_sub(1).is_some_and(|p| glued_to_word(cs[p].1, word_slash[p]))
                && (next == Some('(')
                    || last_bracket.is_some_and(|last| last > i)
                    || tex_after[(i + 2).min(n)])
            {
                if next == Some('[') {
                    delims.clear();
                    brackets.clear();
                }
                latex = Some(if next == Some('(') { ')' } else { ']' });
            }
            if i + 1 < n {
                last_content = Some(i + 1);
            }
            half_closer = None;
            i += 2;
            continue;
        }
        if let Some(closer) = latex {
            if c == '\n' && closer == ')' && last_paren.is_none_or(|last| last < i) {
                latex = None;
            } else if !c.is_whitespace() {
                last_content = Some(i);
            }
            i += 1;
            continue;
        }
        if let Some((open, _)) = math {
            if c == '\n' && open == 1 && last_dollar.is_none_or(|last| last < i) {
                math = None;
                i += 1;
                continue;
            }
            if c == '$' {
                let run = run_len(&cs, i);
                let glued = i > 0 && !cs[i - 1].1.is_whitespace();
                if run >= open && (open == 2 || glued) {
                    math = None;
                    if open == 1 {
                        inline_closed = Some(i);
                    }
                } else if open == 2 && run == 1 {
                    half_closer = Some(i);
                }
                last_content = Some(i + run - 1);
                i += run;
                continue;
            }
            if !c.is_whitespace() {
                half_closer = None;
                last_content = Some(i);
            }
            i += 1;
            continue;
        }
        if c == '`' {
            let run = run_len(&cs, i);
            match code {
                Some((open, _)) if run == open => code = None,
                Some(_) => last_content = Some(i + run - 1),
                None => code = Some((run, i + run)),
            }
            i += run;
            continue;
        }
        if code.is_some() {
            last_content = Some(i);
            i += 1;
            continue;
        }
        match c {
            '$' => {
                let run = run_len(&cs, i);
                let next = at(i + run);
                if run >= 2 {
                    delims.clear();
                    brackets.clear();
                    math = Some((2, i + run));
                } else if next.is_some_and(|c| !c.is_whitespace() && !c.is_ascii_digit())
                    && !shell_variable(&cs[i + 1..])
                {
                    math = Some((1, i + run));
                }
                last_content = Some(i + run - 1);
                i += run;
            }
            '*' | '_' | '~' => {
                let run = run_len(&cs, i);
                delim(&mut delims, &cs, c, run, i, &mut last_content);
                i += run;
            }
            '[' => {
                brackets.push(i);
                i += 1;
            }
            ']' => {
                if let Some(open) = brackets.pop() {
                    delims.retain_before(open);
                    if at(i + 1) == Some('(') {
                        let mut j = i + 2;
                        let mut depth = 0usize;
                        loop {
                            match at(j) {
                                Some('(') => depth += 1,
                                Some(')') if depth == 0 => break,
                                Some(')') => depth -= 1,
                                Some(_) => {}
                                None => {
                                    pending_url = Some(i);
                                    break;
                                }
                            }
                            j += 1;
                        }
                        if pending_url.is_some() {
                            break;
                        }
                        last_content = Some(j);
                        i = j + 1;
                        continue;
                    }
                }
                last_content = Some(i);
                i += 1;
            }
            c if c.is_whitespace() => i += 1,
            _ => {
                last_content = Some(i);
                i += 1;
            }
        }
    }

    if let Some(close) = pending_url {
        let byte = cs[close].0;
        return (
            Some(format!("{}]({PENDING_LINK_URL})", &text[..byte])),
            false,
        );
    }

    let mut pending: Vec<(usize, String)> = Vec::new();
    if let (Some((2, mpos)), Some(_)) = (math, half_closer) {
        pending.push((mpos, "$".into()));
    }
    if let Some((ticks, cpos)) = code
        && last_content.is_some_and(|lc| lc >= cpos)
    {
        pending.push((cpos, "`".repeat(ticks)));
    }
    for d in &delims.list {
        if last_content.is_some_and(|lc| lc >= d.pos) {
            pending.push((d.pos, d.ch.to_string().repeat(d.len)));
        }
    }
    if let Some(&open) = brackets.last()
        && last_content.is_some_and(|lc| lc > open)
    {
        pending.push((open, format!("]({PENDING_LINK_URL})")));
    }
    pending.sort_by_key(|b| std::cmp::Reverse(b.0));
    let closers: String = pending.into_iter().map(|(_, s)| s).collect();

    let trailing_dollar = n > 0
        && cs[n - 1].1 == '$'
        && (n < 2 || cs[n - 2].1 != '$')
        && cs[..n - 1]
            .iter()
            .rev()
            .take_while(|&&(_, c)| c == '\\')
            .count()
            % 2
            == 0
        && code.is_none()
        && math.is_none()
        && latex.is_none()
        && inline_closed != Some(n - 1);
    let escape = trailing_dollar && escape_dollar;
    let text: std::borrow::Cow<str> = if escape {
        let at = cs[n - 1].0;
        format!("{}\\$", &text[..at]).into()
    } else {
        text.into()
    };
    let text = text.as_ref();

    let setext = setext_partial(text);

    if closers.is_empty() && !setext {
        return (escape.then(|| text.to_owned()), trailing_dollar);
    }
    if setext {
        let nl = text.rfind('\n');
        let mended = match (nl, closers.is_empty()) {
            (Some(nl), false) => {
                format!("{}{closers}{}\u{200B}", &text[..nl], &text[nl..])
            }
            _ => format!("{text}\u{200B}"),
        };
        return (Some(mended), trailing_dollar);
    }
    let end = text.trim_end().len();
    (
        Some(format!("{}{closers}{}", &text[..end], &text[end..])),
        trailing_dollar,
    )
}

fn shell_variable(after: &[(usize, char)]) -> bool {
    let name = after
        .iter()
        .take_while(|&&(_, c)| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        .count();
    name > 0
        && !after[0].1.is_ascii_digit()
        && after.get(name).is_none_or(|&(_, c)| {
            c.is_whitespace() || matches!(c, '/' | ':' | '@' | '.' | ',' | ';' | '\'' | '"' | ')')
        })
}

fn glued_to_word(c: char, in_path: bool) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || (in_path && !c.is_whitespace())
}

fn run_len(cs: &[(usize, char)], i: usize) -> usize {
    let c = cs[i].1;
    cs[i..].iter().take_while(|&&(_, x)| x == c).count()
}

fn delim(
    delims: &mut Delims,
    cs: &[(usize, char)],
    c: char,
    run: usize,
    i: usize,
    last_content: &mut Option<usize>,
) {
    let end = i + run;
    if c == '~' && run > 2 {
        *last_content = Some(end - 1);
        return;
    }
    let prev = i.checked_sub(1).map(|p| cs[p].1);
    let next = cs.get(end).map(|&(_, c)| c);
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    if word(prev) && word(next) && (c == '_' || (c == '*' && run == 1)) {
        *last_content = Some(end - 1);
        return;
    }
    let can_close = prev.is_some_and(|c| !c.is_whitespace());
    let can_open = next.is_some_and(|c| !c.is_whitespace());
    let mut rest = run;
    if can_close && let Some(k) = delims.last_of(c) {
        let take = rest.min(delims.list[k].len);
        delims.list[k].len -= take;
        rest -= take;
        let keep = if delims.list[k].len == 0 { k } else { k + 1 };
        delims.truncate(keep);
    }
    if rest > 0 {
        if can_open && (c != '~' || rest == 2) {
            delims.push(OpenDelim {
                ch: c,
                len: rest,
                pos: end,
            });
        } else {
            *last_content = Some(end - 1);
        }
    }
}

fn setext_partial(text: &str) -> bool {
    let Some(nl) = text.rfind('\n') else {
        return false;
    };
    let last = &text[nl + 1..];
    let trimmed = last.trim_start();
    let underline =
        |c: char| !trimmed.is_empty() && trimmed.len() <= 2 && trimmed.chars().all(|x| x == c);
    (underline('-') || underline('='))
        && text[..nl]
            .lines()
            .last()
            .is_some_and(|l| !l.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn mends(input: &str, expected: &str) {
        assert_eq!(close_hanging(input).as_deref(), Some(expected), "{input:?}");
    }

    #[track_caller]
    fn stays(input: &str) {
        assert_eq!(close_hanging(input), None, "{input:?}");
    }

    #[test]
    fn balanced_text_needs_nothing() {
        stays("plain words, no markers");
        stays("a **b** and *c* and `d` and ~~e~~");
        stays("[docs](https://x.dev) done");
        stays("");
    }

    #[test]
    fn bold_and_italic_close() {
        mends("**bold", "**bold**");
        mends("some *em", "some *em*");
        mends("a __b", "a __b__");
        mends("a _b", "a _b_");
        mends("***both", "***both***");
    }

    #[test]
    fn half_streamed_closers_complete() {
        mends("**bold*", "**bold**");
        mends("__b_", "__b__");
        mends("~~gone~", "~~gone~~");
    }

    #[test]
    fn nested_closers_come_innermost_first() {
        mends("**a *b", "**a *b***");
        mends("*a **b", "*a **b***");
        mends("_a **b", "_a **b**_");
    }

    #[test]
    fn bare_openers_stay_literal_until_content() {
        stays("**");
        stays("text **");
        stays("text ** ");
        stays("*");
        stays("~~");
        stays("`");
    }

    #[test]
    fn closers_insert_before_trailing_whitespace() {
        mends("**bold ", "**bold** ");
        mends("*em\n", "*em*\n");
    }

    #[test]
    fn intraword_and_escapes_are_literal() {
        stays("2*3 equals 6");
        stays("snake_case_name");
        stays("20~25 degrees");
        stays(r"\*not emphasis");
        stays(r"a \** b");
    }

    #[test]
    fn list_markers_are_not_openers() {
        stays("* item one");
        stays("- a\n* b");
    }

    #[test]
    fn strikethrough_closes() {
        mends("~~gone", "~~gone~~");
        stays("~single~x");
    }

    #[test]
    fn inline_code_closes_and_shields_markers() {
        mends("`code", "`code`");
        mends("call `a ** b", "call `a ** b`");
        mends("``a`", "``a```");
        stays("`done` after");
    }

    #[test]
    fn math_shields_markers_and_is_never_closed() {
        stays("so $x_{1} + b");
        stays("so $$\\sum_{i} x_i^*");
        stays("so $a_1 * b_2$ done");
        stays("$$x_*$$ and $y_1$");
        mends("$a_1$ then **bo", "$a_1$ then **bo**");
        mends("\\$5 **bo", "\\$5 **bo**");
        mends("`$x` **bo", "`$x` **bo**");
    }

    #[test]
    fn math_prices_and_half_display_closers() {
        mends("costs $5 and **bo", "costs $5 and **bo**");
        mends("$$x^2$", "$$x^2$$");
        mends("$$\nx_1\n$", "$$\nx_1\n$$");
        stays("$$x$$");
    }

    #[test]
    fn shell_variables_open_no_formula() {
        mends(
            "set $HOME and [docs](https://x.dev/lo",
            "set $HOME and [docs](zeron:pending-link)",
        );
        mends("echo $PATH:$HOME/bin **bo", "echo $PATH:$HOME/bin **bo**");
        mends("'$USER@$HOST' then *em", "'$USER@$HOST' then *em*");
        stays("so $ABC_*");
        stays("so $X_1$ and $A_i *b");
    }

    #[test]
    fn unclosed_inline_math_shields_only_its_line() {
        mends("cost $x_1\n**bold", "cost $x_1\n**bold**");
        stays("so $x\n_1$ done");
        stays("so \\(x\n_1\\) done");
        mends("so \\(x_1\nthen **bo", "so \\(x_1\nthen **bo**");
        stays("$$\nx_1 *\ny");
    }

    #[test]
    fn latex_delimiters_shield_like_dollars() {
        mends("\\(x^*\\) then **bo", "\\(x^*\\) then **bo**");
        mends("\\[x_*\\] then *em", "\\[x_*\\] then *em*");
        stays("so \\(a_1 * b");
        stays("so \\[\\sum_{i} x_i^*");
        stays("**a \\[x\\] b");
        mends("f\\(x\\) **bo", "f\\(x\\) **bo**");
        mends("arr\\[0\\] *em", "arr\\[0\\] *em*");
        mends(
            "Escape \\[ in regex, **bold",
            "Escape \\[ in regex, **bold**",
        );
        mends("x=\\(*a\\) **bold", "x=\\(*a\\) **bold**");
    }

    #[test]
    fn display_math_ends_emphasis_opened_before_it() {
        stays("**a $$x$$ b");
        mends("**a $$x$$ *b", "**a $$x$$ *b*");
    }

    #[test]
    fn links_mend_to_pending_sentinel() {
        mends("[docs](https://x.dev/lo", "[docs](zeron:pending-link)");
        mends("[docs](", "[docs](zeron:pending-link)");
        mends("see [do", "see [do](zeron:pending-link)");
        mends("![alt](https://x/i.p", "![alt](zeron:pending-link)");
        stays("see [");
        stays("[x] task-like");
    }

    #[test]
    fn link_urls_allow_nested_parens() {
        stays("[a](https://x.dev/(y)) done");
        mends("[a](https://x.dev/(y", "[a](zeron:pending-link)");
    }

    #[test]
    fn emphasis_inside_link_text_closes_inside() {
        mends("[**a", "[**a**](zeron:pending-link)");
        mends("**a [b", "**a [b](zeron:pending-link)**");
    }

    #[test]
    fn emphasis_unclosed_in_completed_bracket_is_dropped() {
        stays("[**a] done");
    }

    #[test]
    fn setext_partials_get_zero_width_space() {
        mends("para\n-", "para\n-\u{200B}");
        mends("para\n--", "para\n--\u{200B}");
        mends("para\n=", "para\n=\u{200B}");
        stays("para\n---");
        stays("-");
        stays("\n-");
        mends("**b\n-", "**b**\n-\u{200B}");
    }
}
