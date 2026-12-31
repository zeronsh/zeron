use std::collections::BTreeMap;
use std::ops::Range;

use zeron_proto::file_mentions::{file_mention_links, local_file_link};
use zeron_proto::invocation::invocation_links;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerQuery {
    pub trigger: char,
    pub start: u32,
    pub query: String,
}

fn utf16(text: &str) -> u32 {
    text.encode_utf16().count() as u32
}

fn byte_offset(text: &str, utf16_offset: u32) -> Option<usize> {
    let mut at = 0;
    for (byte, c) in text.char_indices() {
        if at >= utf16_offset {
            return (at == utf16_offset).then_some(byte);
        }
        at += c.len_utf16() as u32;
    }
    (at == utf16_offset).then_some(text.len())
}

pub fn composer_query(text: &str, cursor: u32) -> Option<ComposerQuery> {
    let head = &text[..byte_offset(text, cursor)?];
    let start = head.rfind([' ', '\n']).map_or(0, |i| i + 1);
    let word = &head[start..];
    let trigger = word
        .chars()
        .next()
        .filter(|c| matches!(c, '@' | '/' | '$'))?;
    let query = &word[1..];
    let named = query
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'));
    let amount = trigger == '$' && query.starts_with(|c: char| c.is_ascii_digit());
    (trigger == '@' || named && !amount).then(|| ComposerQuery {
        trigger,
        start: utf16(&head[..start]),
        query: query.to_owned(),
    })
}

#[derive(Debug, Default)]
pub struct ComposerPicks {
    links: BTreeMap<String, String>,
}

impl ComposerPicks {
    pub fn add_file(&mut self, path: &str, is_dir: bool) -> String {
        let link = local_file_link(path, is_dir);
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        let mut token = format!("@{}", parts.last().unwrap_or(&path));
        if parts.len() > 1 && self.links.get(&token).is_some_and(|had| *had != link) {
            token = format!("@{}", parts[parts.len() - 2..].join("/"));
        }
        self.links.insert(token.clone(), link);
        token
    }

    pub fn add_invocation(&mut self, token: &str, link: &str) {
        self.links.insert(token.to_owned(), link.to_owned());
    }

    fn matches(&self, text: &str) -> Vec<(Range<usize>, &str)> {
        let mut tokens: Vec<(&String, &String)> = self.links.iter().collect();
        tokens.sort_by_key(|(token, _)| std::cmp::Reverse(token.len()));
        let mut found: Vec<(Range<usize>, &str)> = Vec::new();
        for (at, _) in text.match_indices(['@', '/', '$']) {
            if found.last().is_some_and(|(last, _)| at < last.end) {
                continue;
            }
            let hit = tokens.iter().find(|(token, _)| {
                text[at..].starts_with(token.as_str())
                    && (token.starts_with('@')
                        || stands_alone(&text[..at], &text[at + token.len()..]))
            });
            if let Some((token, link)) = hit {
                found.push((at..at + token.len(), link));
            }
        }
        found
    }

    pub fn ranges(&self, text: &str) -> Vec<Range<u32>> {
        self.matches(text)
            .into_iter()
            .map(|(range, _)| utf16(&text[..range.start])..utf16(&text[..range.end]))
            .collect()
    }

    pub fn encode(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        for (range, link) in self.matches(text) {
            out.push_str(&text[at..range.start]);
            out.push_str(link);
            at = range.end;
        }
        out.push_str(&text[at..]);
        out
    }

    pub fn load(&mut self, text: &str) -> String {
        self.links.clear();
        let mut links: Vec<(Range<usize>, String)> = Vec::new();
        for file in file_mention_links(text) {
            let token = self.add_file(&file.path, file.is_dir);
            links.push((file.range, token));
        }
        for (range, invocation) in invocation_links(text) {
            let token = format!("{}{}", invocation.prefix(), invocation.name());
            self.add_invocation(&token, &invocation.link());
            links.push((range, token));
        }
        links.sort_by_key(|(range, _)| range.start);
        let mut shown = String::with_capacity(text.len());
        let mut at = 0;
        for (range, token) in links {
            shown.push_str(&text[at..range.start]);
            shown.push_str(&token);
            at = range.end;
        }
        shown.push_str(&text[at..]);
        if self.encode(&shown) != text {
            self.links.clear();
            return text.to_owned();
        }
        shown
    }
}

fn stands_alone(before: &str, after: &str) -> bool {
    let opens = before
        .chars()
        .next_back()
        .is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '{' | '>'));
    let continues = after
        .trim_start_matches(['.', ':'])
        .starts_with(|c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '/'));
    opens && !continues && !after.starts_with("](")
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeron_proto::invocation::Invocation;

    fn query(text: &str) -> Option<(char, u32, String)> {
        composer_query(text, utf16(text)).map(|q| (q.trigger, q.start, q.query))
    }

    fn command(name: &str) -> (String, String) {
        let link = Invocation::Command { name: name.into() }.link();
        (format!("/{name}"), link)
    }

    fn skill(name: &str) -> (String, String) {
        let link = Invocation::Skill {
            name: name.into(),
            path: format!("/s/{name}/SKILL.md"),
            command: None,
        }
        .link();
        (format!("${name}"), link)
    }

    fn picks(picked: &[&(String, String)]) -> ComposerPicks {
        let mut picks = ComposerPicks::default();
        for (token, link) in picked {
            picks.add_invocation(token, link);
        }
        picks
    }

    #[test]
    fn a_trigger_opens_a_query_at_the_start_of_a_word() {
        assert_eq!(query("/"), Some(('/', 0, "".into())));
        assert_eq!(query("fix it\n/comp"), Some(('/', 7, "comp".into())));
        assert_eq!(query("use $pstack:po"), Some(('$', 4, "pstack:po".into())));
        assert_eq!(query("see @src/li"), Some(('@', 4, "src/li".into())));
        assert_eq!(
            query("👋 /re"),
            Some(('/', 3, "re".into())),
            "UTF-16 offsets"
        );
        assert_eq!(composer_query("/review now", 4).unwrap().query, "rev");
        for text in ["", "a/b", "me@x", "/usr/local", "$5", "$20.50", "/review "] {
            assert_eq!(query(text), None, "{text:?}");
        }
        assert_eq!(composer_query("👋", 1), None, "inside a surrogate pair");
        assert_eq!(composer_query("/a", 9), None);
    }

    #[test]
    fn only_whole_names_become_links() {
        let review = command("review");
        let picks = picks(&[&review]);
        let link = &review.1;
        for (text, sent) in [
            ("/review", link.clone()),
            ("/review the diff", format!("{link} the diff")),
            ("run (/review).", format!("run ({link}).")),
            ("run /review: all", format!("run {link}: all")),
        ] {
            assert_eq!(picks.encode(text), sent);
        }
        for text in [
            "src/review/x.rs",
            "/reviewer",
            "/review/x",
            "/review.rs",
            "x.com/review",
            "/review:deep",
        ] {
            assert_eq!(picks.encode(text), text);
        }
        assert_eq!(picks.encode(link), *link, "a link isn't linked again");
    }

    #[test]
    fn a_pick_never_rewrites_the_link_of_another() {
        let mut picks = picks(&[&command("review"), &skill("review")]);
        let token = picks.add_file("src/review/mod.rs", false);
        assert_eq!(token, "@mod.rs");
        let sent = picks.encode("$review @mod.rs then /review");
        assert_eq!(
            sent,
            format!(
                "{} {} then {}",
                skill("review").1,
                local_file_link("src/review/mod.rs", false),
                command("review").1
            )
        );
        assert_eq!(picks.ranges("👋 /review").first(), Some(&(3..10)));
    }

    #[test]
    fn files_with_one_name_keep_their_own_paths() {
        let mut picks = ComposerPicks::default();
        assert_eq!(picks.add_file("a/mod.rs", false), "@mod.rs");
        assert_eq!(picks.add_file("b/mod.rs", false), "@b/mod.rs");
        assert_eq!(
            picks.encode("@mod.rs and @b/mod.rs"),
            format!(
                "{} and {}",
                local_file_link("a/mod.rs", false),
                local_file_link("b/mod.rs", false)
            )
        );
    }

    #[test]
    fn a_saved_message_opens_as_typed_and_sends_the_same() {
        let sent = format!(
            "{} look at {} and {} with {}",
            command("review").1,
            local_file_link("a/mod.rs", false),
            local_file_link("b/mod.rs", false),
            skill("tidy").1
        );
        let mut picks = ComposerPicks::default();
        assert_eq!(
            picks.load(&sent),
            "/review look at @mod.rs and @b/mod.rs with $tidy"
        );
        assert_eq!(
            picks.encode("/review look at @mod.rs and @b/mod.rs with $tidy"),
            sent
        );
        for plain in ["", "just /review text", "`[x](zeron-invoke:00)`"] {
            assert_eq!(picks.load(plain), plain);
            assert_eq!(picks.encode(plain), plain);
        }
        let glued = format!("x{}", command("review").1);
        assert_eq!(
            picks.load(&glued),
            glued,
            "what can't be put back stays as it is"
        );
    }
}
