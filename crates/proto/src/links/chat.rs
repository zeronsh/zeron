
use super::parse::decode;

pub fn chat_id_of(target: &str) -> Option<(String, Option<String>)> {
    if let Some(rest) = target.strip_prefix("zeron-chat:") {
        let id = decode(rest)?;
        return valid(&id).then_some((id, None));
    }
    if let Some(rest) = target.strip_prefix("zeron://open/chat/") {
        let end = rest.find(['?', '#']).unwrap_or(rest.len());
        let id = decode(&rest[..end])?;
        if !valid(&id) {
            return None;
        }
        let mut workspace = None;
        if rest.as_bytes().get(end) == Some(&b'?') {
            let query = rest[end + 1..].split('#').next().unwrap_or("");
            for pair in query.split('&') {
                if let Some(v) = pair.strip_prefix("workspace=") {
                    match decode(v) {
                        Some(w) if !w.is_empty() => workspace = Some(w),
                        _ => return None,
                    }
                    break;
                }
            }
        }
        return Some((id, workspace));
    }
    None
}

fn valid(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mention_and_open_link() {
        assert_eq!(chat_id_of("zeron-chat:abc-123_x"), Some(("abc-123_x".into(), None)));
        assert_eq!(chat_id_of("zeron://open/chat/abc"), Some(("abc".into(), None)));
        assert_eq!(
            chat_id_of("zeron://open/chat/abc?workspace=ws1"),
            Some(("abc".into(), Some("ws1".into())))
        );
        assert_eq!(
            chat_id_of("zeron://open/chat/abc?workspace=ws%201#frag"),
            Some(("abc".into(), Some("ws 1".into())))
        );
        assert_eq!(
            chat_id_of("zeron://open/chat/abc#section"),
            Some(("abc".into(), None))
        );
        assert_eq!(
            chat_id_of("zeron://open/chat/abc?x=1&workspace=w%2Fs"),
            Some(("abc".into(), Some("w/s".into())))
        );
    }

    #[test]
    fn id_decoded_before_validation() {
        assert_eq!(chat_id_of("zeron-chat:a%2db"), Some(("a-b".into(), None)));
        assert_eq!(chat_id_of("zeron-chat:a%20b"), None);
        assert_eq!(chat_id_of("zeron-chat:a%zz"), None);
    }

    #[test]
    fn invalid_targets() {
        for t in [
            "zeron-chat:",
            "zeron-chat:a/b",
            "zeron-chat:a?b",
            "zeron://open/chat/",
            "zeron://open/chat/a b",
            "zeron://open/chat",
            "https://example.com",
            "zeron://settings/x",
        ] {
            assert_eq!(chat_id_of(t), None, "{t}");
        }
        assert_eq!(chat_id_of("zeron://open/chat/abc?workspace=%zz"), None);
        assert_eq!(chat_id_of("zeron://open/chat/abc?workspace="), None);
        assert_eq!(chat_id_of("zeron://open/chat/abc?workspace=a%20"), Some(("abc".into(), Some("a ".into()))));
        let long = format!("zeron-chat:{}", "a".repeat(129));
        assert_eq!(chat_id_of(&long), None);
        let ok = format!("zeron-chat:{}", "a".repeat(128));
        assert!(chat_id_of(&ok).is_some());
    }
}
