//! Web link validation and classification (plan §7b): `validate` (no
//! credentials, whitespace, `\`, control characters or bad `%XX`; a non-empty
//! host when there is an authority), `loopback_port` (localhost, 127.0.0.1,
//! `[::1]`, 0.0.0.0, `*.localhost`), `classify` (web / mail / editor-file /
//! zeron-route / unknown). Pure, no I/O.

/// `zeron://settings/…` or `zeron://notification/…` — the prefixes
/// `apps/zgx/src/links.rs` routes inside the app, compared case-sensitively.
/// `zeron://open/chat/…` is a chat link, anything else `zeron:` unknown.
pub(crate) fn is_zeron_route(url: &str) -> bool {
    url.starts_with("zeron://settings/") || url.starts_with("zeron://notification/")
}

/// What a URL-shaped target is (plan §7b nhận diện). `Chat` is not a variant:
/// chat targets are classified by `chat::chat_id_of` before web ever runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebClass {
    /// `https?://`.
    Web,
    /// `mailto:`.
    Mail,
    /// `vscode|cursor|windsurf://file/<abs>` — the file pipeline with an
    /// editor preference.
    EditorFile,
    /// `zeron://…` / `zeron-chat:` — routed inside the app.
    ZeronRoute,
    /// Any other scheme: not a usable link (menu only copies it).
    Unknown,
}

/// Classify a URL-shaped target by scheme (case-insensitive).
pub fn classify(url: &str) -> WebClass {
    let Some(colon) = url.find(':') else {
        return WebClass::Unknown;
    };
    let scheme = &url.as_bytes()[..colon];
    let rest = &url[colon + 1..];
    if scheme.eq_ignore_ascii_case(b"http") || scheme.eq_ignore_ascii_case(b"https") {
        WebClass::Web
    } else if scheme.eq_ignore_ascii_case(b"mailto") {
        WebClass::Mail
    } else if scheme.eq_ignore_ascii_case(b"vscode")
        || scheme.eq_ignore_ascii_case(b"cursor")
        || scheme.eq_ignore_ascii_case(b"windsurf")
    {
        // `scheme://file/<abs>`: the authority is exactly `file`.
        let authority = rest
            .strip_prefix("//")
            .and_then(|r| r.split(['/', '?', '#']).next())
            .unwrap_or("");
        if authority.eq_ignore_ascii_case("file") { WebClass::EditorFile } else { WebClass::Unknown }
    } else if scheme.eq_ignore_ascii_case(b"zeron") || scheme.eq_ignore_ascii_case(b"zeron-chat") {
        if is_zeron_route(url) { WebClass::ZeronRoute } else { WebClass::Unknown }
    } else {
        WebClass::Unknown
    }
}

/// Parity with the shipping app (plan §7b): reject credentials
/// (`user:pass@`), whitespace, `\`, control characters and bad `%XX`; a
/// `scheme://` URL needs a non-empty host. A target that fails is not a link
/// at all — it must never fall through to the system opener.
pub fn validate(url: &str) -> bool {
    if url.is_empty()
        || url.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || c == '\\'
                // Cf bidi controls: a spoofed direction flip must never open.
                || matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
    {
        return false;
    }
    // Every `%` needs two hex digits.
    let b = url.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if i + 3 > b.len()
                || !b[i + 1].is_ascii_hexdigit()
                || !b[i + 2].is_ascii_hexdigit()
            {
                return false;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    // A scheme: alpha then alnum/`+`/`-`/`.`, then `:`.
    let Some(colon) = url.find(':') else {
        return false;
    };
    let scheme = &url[..colon];
    let mut chars = scheme.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return false;
    }
    let rest = &url[colon + 1..];
    // `http`/`https` are URLs with an authority, `mailto:` needs a target.
    if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
        if !rest.starts_with("//") {
            return false;
        }
    } else if scheme.eq_ignore_ascii_case("mailto") && rest.is_empty() {
        return false;
    }
    // With an authority (`://`): no credentials, a non-empty host, a numeric
    // port in range.
    if let Some(rest) = rest.strip_prefix("//") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.is_empty() || authority.contains('@') {
            return false;
        }
        let (host, port) = split_host_port(authority);
        if host.is_empty() || host.contains('%') {
            return false;
        }
        // A bracketed host must be real IPv6.
        if authority.starts_with('[') && host.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        if let Some(port) = port
            && (port.is_empty()
                || !port.bytes().all(|b| b.is_ascii_digit())
                || port.len() > 5
                || port.parse::<u32>().is_ok_and(|p| p > 65535))
        {
            return false;
        }
    }
    true
}

/// The port a loopback URL points at (plan §7b routing 3): `localhost`,
/// `127.0.0.1`, `[::1]`, `0.0.0.0`, `*.localhost`. The explicit port, else the
/// scheme default for `http`/`https`; `None` for non-loopback targets.
pub fn loopback_port(url: &str) -> Option<u16> {
    let sep = url.find("://")?;
    let scheme = &url[..sep];
    let rest = &url[sep + 3..];
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let (host, port) = split_host_port(authority);
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    let loopback = if h.contains(':') {
        h.parse::<std::net::Ipv6Addr>().is_ok_and(|a| {
            a.is_loopback()
                || a.is_unspecified()
                || a.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback() || v4.is_unspecified())
        })
    } else {
        h == "localhost" || h.ends_with(".localhost") || ipv4_loopback_or_unspecified(&h)
    };
    if !loopback {
        return None;
    }
    if let Some(port) = port {
        return port.parse().ok();
    }
    if scheme.eq_ignore_ascii_case("http") {
        Some(80)
    } else if scheme.eq_ignore_ascii_case("https") {
        Some(443)
    } else {
        None
    }
}

/// IPv4 loopback/unspecified: `127.0.0.0/8` in dotted digits only (so
/// `127.evil.com` is not loopback), shorthand like `127.1` included; `0` and
/// `0.0.0.0`.
fn ipv4_loopback_or_unspecified(h: &str) -> bool {
    h == "0"
        || h == "0.0.0.0"
        || (h.starts_with("127.") && h[4..].bytes().all(|b| b.is_ascii_digit() || b == b'.'))
}

/// `(host, port)` of an authority, brackets of `[v6]` removed. Any userinfo
/// is dropped first (`validate` rejects it anyway).
fn split_host_port(authority: &str) -> (&str, Option<&str>) {
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    if let Some(rest) = authority.strip_prefix('[')
        && let Some(end) = rest.find(']')
    {
        let host = &rest[..end];
        let port = rest[end + 1..].strip_prefix(':');
        return (host, port);
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_rejects_bad_urls() {
        for bad in [
            "",
            "https://user:pass@example.com",
            "https://ex ample.com",
            "https://example.com/a\tb",
            "https://example.com/a\nb",
            "https://example.com/a\\b",
            "https://example.com/%zz",
            "https://example.com/%",
            "https://example.com/%1",
            "https://",
            "https://:8080/",
            "http://example.com:abc/",
            "https://example.com:65536/",
            "https://example.com:/",
            "http:",
            "https:",
            "https:evil.com",
            "http:12",
            "mailto:",
            "https://ex\u{200E}ample.com",
            "https://example.com/\u{202E}x",
            "https://ex%20ample.com/",
            "http://[:::]:3/",
            "http://[1:2:3:4:5:6:7:8:9]:3/",
            "1http://example.com",
            "example.com",
        ] {
            assert!(!validate(bad), "{bad}");
        }
        for good in [
            "https://example.com",
            "https://example.com:8080/a?x=%20#f",
            "http://localhost:3000",
            "http://[::1]:3000/a",
            "mailto:a@b.c",
            "HTTPS://EXAMPLE.COM/X",
        ] {
            assert!(validate(good), "{good}");
        }
    }

    #[test]
    fn loopback_ports() {
        assert_eq!(loopback_port("http://localhost:3000"), Some(3000));
        assert_eq!(loopback_port("http://127.0.0.1:8080/x"), Some(8080));
        assert_eq!(loopback_port("http://[::1]:3000"), Some(3000));
        assert_eq!(loopback_port("http://0.0.0.0:9000"), Some(9000));
        assert_eq!(loopback_port("https://app.localhost:5173"), Some(5173));
        assert_eq!(loopback_port("https://localhost"), Some(443));
        assert_eq!(loopback_port("http://localhost/a"), Some(80));
        assert_eq!(loopback_port("http://LOCALHOST.:3000"), Some(3000), "trailing dot, case");
        assert_eq!(loopback_port("http://127.1:3000"), Some(3000));
        assert_eq!(loopback_port("http://127.0.0.2:3000"), Some(3000));
        assert_eq!(loopback_port("http://[0::1]:3000"), Some(3000));
        assert_eq!(loopback_port("http://[::ffff:127.0.0.1]:3000"), Some(3000));
        assert_eq!(loopback_port("http://[::ffff:8.8.8.8]:3000"), None);
        assert_eq!(loopback_port("http://127.evil.com:3000"), None);
        assert_eq!(loopback_port("http://0:3000"), Some(3000));
        assert_eq!(loopback_port("http://[::]:3000"), Some(3000));
        assert_eq!(loopback_port("http://[0:0:0:0:0:0:0:1]:3000"), Some(3000));
        assert_eq!(loopback_port("http://example.com:3000"), None);
        assert_eq!(loopback_port("http://localhosts:3000"), None);
        assert_eq!(loopback_port("http://128.0.0.1:3000"), None);
        assert_eq!(loopback_port("vscode://file/x"), None);
    }

    #[test]
    fn classify_schemes() {
        assert_eq!(classify("https://x"), WebClass::Web);
        assert_eq!(classify("http://x"), WebClass::Web);
        assert_eq!(classify("mailto:a@b.c"), WebClass::Mail);
        assert_eq!(classify("vscode://file/x"), WebClass::EditorFile);
        assert_eq!(classify("CURSOR://file/x"), WebClass::EditorFile);
        assert_eq!(classify("windsurf://file/x"), WebClass::EditorFile);
        assert_eq!(classify("vscode://other/x"), WebClass::Unknown);
        assert_eq!(classify("zeron://settings/x"), WebClass::ZeronRoute);
        assert_eq!(classify("zeron://notification/x"), WebClass::ZeronRoute);
        assert_eq!(classify("zeron://open/chat/abc"), WebClass::Unknown);
        assert_eq!(classify("zeron-chat:abc"), WebClass::Unknown);
        assert_eq!(classify("ZERON://settings/x"), WebClass::Unknown, "prefix is case-sensitive");
        assert_eq!(classify("slack://x"), WebClass::Unknown);
        assert_eq!(classify("tel:123"), WebClass::Unknown);
    }
}
