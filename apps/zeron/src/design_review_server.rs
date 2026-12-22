// The loopback review server's HTTP core (std only). Included by
// apps/zeron/src/plugin_cli.rs for `zeron plugin design-review`, which
// forwards each accepted request to the Design Lab service (`review_http`).
// All authorization is in the plugin; this layer only refuses what must
// never reach it: other hosts (DNS rebinding), cross-origin writes, oversize
// or malformed requests, cookies, and response headers outside a short list.
// Test alone: rustc --edition 2021 --test apps/zeron/src/design_review_server.rs
#[allow(dead_code)]
mod review_server {
    pub const HEAD_MAX: usize = 16 * 1024;
    pub const BODY_MAX: usize = 2 * 1024 * 1024;
    pub const READ_TIMEOUT_SECS: u64 = 10;

    #[derive(Debug, PartialEq)]
    pub struct Head {
        pub method: String,
        pub path: String,
        pub query: String,
        pub auth: Option<String>,
        pub content_type: Option<String>,
        pub content_length: usize,
    }

    #[derive(Debug, PartialEq)]
    pub struct Reject {
        pub status: u16,
        pub message: &'static str,
    }

    fn reject(status: u16, message: &'static str) -> Reject {
        Reject { status, message }
    }

    /// Where the head ends (after the blank line), if it has.
    pub fn head_len(buf: &[u8]) -> Option<usize> {
        buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
    }

    pub fn origin(port: u16) -> String {
        format!("http://127.0.0.1:{port}")
    }

    fn same_host(value: &str, port: u16) -> bool {
        let v = value.trim().to_ascii_lowercase();
        v == format!("127.0.0.1:{port}") || v == format!("localhost:{port}")
    }

    fn same_origin(value: &str, port: u16) -> bool {
        let v = value.trim().to_ascii_lowercase();
        v == format!("http://127.0.0.1:{port}") || v == format!("http://localhost:{port}")
    }

    fn safe_target(t: &str) -> bool {
        t.starts_with('/')
            && t.len() <= 2048
            && !t.contains("..")
            && !t.contains('#')
            && t.bytes().all(|b| b > 0x20 && b < 0x7f && b != b'\\')
    }

    /// Parse and check a request head (including its final blank line).
    pub fn parse(head: &[u8], port: u16) -> Result<Head, Reject> {
        if head.len() > HEAD_MAX {
            return Err(reject(431, "Request head too large"));
        }
        let text = std::str::from_utf8(head).map_err(|_| reject(400, "Bad request"))?;
        let mut lines = text.split("\r\n");
        let first = lines.next().unwrap_or("");
        let mut parts = first.split(' ');
        let (method, target, version) = match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some(m), Some(t), Some(v), None) => (m, t, v),
            _ => return Err(reject(400, "Bad request line")),
        };
        if version != "HTTP/1.1" && version != "HTTP/1.0" {
            return Err(reject(505, "HTTP/1.1 only"));
        }
        if !matches!(method, "GET" | "HEAD" | "POST") {
            return Err(reject(405, "Method not allowed"));
        }
        if !safe_target(target) {
            return Err(reject(400, "Bad path"));
        }
        let (path, query) = match target.split_once('?') {
            Some((p, q)) => (p, q),
            None => (target, ""),
        };
        let mut host = None;
        let mut origin_h = None;
        let mut auth = None;
        let mut content_type = None;
        let mut content_length: Option<usize> = None;
        for line in lines {
            if line.is_empty() {
                continue;
            }
            let (name, value) = line.split_once(':').ok_or(reject(400, "Bad header"))?;
            if name.is_empty() || name.bytes().any(|b| b <= 0x20 || b >= 0x7f) {
                return Err(reject(400, "Bad header"));
            }
            let value = value.trim();
            match name.to_ascii_lowercase().as_str() {
                "host" => {
                    if host.replace(value.to_string()).is_some() {
                        return Err(reject(400, "Duplicate Host"));
                    }
                }
                "origin" => origin_h = Some(value.to_string()),
                "authorization" => {
                    let token = value.strip_prefix("Bearer ").unwrap_or("");
                    if !token.is_empty() && token.len() <= 64 && token.bytes().all(|b| b.is_ascii_hexdigit()) {
                        auth = Some(token.to_ascii_lowercase());
                    }
                }
                "content-type" => content_type = Some(value.chars().take(128).collect()),
                "content-length" => {
                    let n: usize = value.parse().map_err(|_| reject(400, "Bad Content-Length"))?;
                    if content_length.replace(n).is_some() {
                        return Err(reject(400, "Duplicate Content-Length"));
                    }
                }
                "transfer-encoding" => return Err(reject(501, "Chunked bodies are not accepted")),
                _ => {}
            }
        }
        match host {
            Some(h) if same_host(&h, port) => {}
            _ => return Err(reject(421, "Wrong host")),
        }
        let content_length = content_length.unwrap_or(0);
        if method == "POST" {
            match origin_h {
                Some(o) if same_origin(&o, port) => {}
                _ => return Err(reject(403, "Cross-origin request refused")),
            }
        } else if content_length > 0 {
            return Err(reject(400, "Unexpected body"));
        }
        if content_length > BODY_MAX {
            return Err(reject(413, "Request too large"));
        }
        Ok(Head {
            method: method.to_string(),
            path: path.to_string(),
            query: query.to_string(),
            auth,
            content_type,
            content_length,
        })
    }

    pub fn reason(status: u16) -> &'static str {
        match status {
            200 => "OK",
            303 => "See Other",
            400 => "Bad Request",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            408 => "Request Timeout",
            409 => "Conflict",
            410 => "Gone",
            413 => "Payload Too Large",
            421 => "Misdirected Request",
            428 => "Precondition Required",
            429 => "Too Many Requests",
            431 => "Request Header Fields Too Large",
            500 => "Internal Server Error",
            501 => "Not Implemented",
            502 => "Bad Gateway",
            503 => "Service Unavailable",
            505 => "HTTP Version Not Supported",
            _ => "Response",
        }
    }

    const ALLOWED: [&str; 4] = ["content-type", "location", "content-disposition", "content-security-policy"];

    /// A complete response. Plugin headers outside ALLOWED (cookies, cache
    /// headers included) and values with control characters are dropped.
    /// Nothing is cacheable: every answer stands behind a session that a
    /// downgrade or revocation ends, so none may outlive it in a cache.
    pub fn render(status: u16, headers: &[(String, String)], body: &[u8], head_only: bool) -> Vec<u8> {
        let status = if (100..600).contains(&status) { status } else { 502 };
        let mut out = format!("HTTP/1.1 {status} {}\r\n", reason(status));
        let mut csp = false;
        for (name, value) in headers {
            let n = name.to_ascii_lowercase();
            if !ALLOWED.contains(&n.as_str()) || value.bytes().any(|b| b < 0x20 || b == 0x7f) || value.len() > 4096 {
                continue;
            }
            csp |= n == "content-security-policy";
            out.push_str(&format!("{n}: {value}\r\n"));
        }
        out.push_str("cache-control: no-store\r\n");
        // Only the plugin's own page sets a policy; everything else (JSON,
        // pictures, downloads, errors) can never run script or load anything.
        if !csp {
            out.push_str("content-security-policy: default-src 'none'; sandbox\r\n");
        }
        out.push_str("x-content-type-options: nosniff\r\n");
        out.push_str("referrer-policy: no-referrer\r\n");
        out.push_str("x-frame-options: DENY\r\n");
        out.push_str("cross-origin-opener-policy: same-origin\r\n");
        out.push_str("cross-origin-resource-policy: same-origin\r\n");
        out.push_str(&format!("content-length: {}\r\nconnection: close\r\n\r\n", body.len()));
        let mut bytes = out.into_bytes();
        if !head_only {
            bytes.extend_from_slice(body);
        }
        bytes
    }

    pub fn plain(status: u16, message: &str) -> Vec<u8> {
        render(
            status,
            &[("content-type".into(), "text/plain; charset=utf-8".into())],
            message.as_bytes(),
            false,
        )
    }

    pub fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// 32 bytes from the OS for the plugin's token minting.
    pub fn entropy() -> std::io::Result<String> {
        use std::io::Read;
        let mut buf = [0u8; 32];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut buf)?;
        Ok(hex(&buf))
    }

    /// What is logged: never the query, headers or body.
    pub fn log_line(method: &str, path: &str, status: u16) -> String {
        let p: String = path.chars().take(120).collect();
        format!("{method} {p} {status}")
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        const P: u16 = 47011;

        fn req(s: &str) -> Result<Head, Reject> {
            parse(s.as_bytes(), P)
        }

        #[test]
        fn accepts_a_get_and_splits_the_query() {
            let h = req("GET /r/ab12/api/state?rev=2 HTTP/1.1\r\nHost: 127.0.0.1:47011\r\nAuthorization: Bearer ABCDEF0123\r\n\r\n").unwrap();
            assert_eq!(h.path, "/r/ab12/api/state");
            assert_eq!(h.query, "rev=2");
            assert_eq!(h.auth.as_deref(), Some("abcdef0123"));
            assert_eq!(h.content_length, 0);
            let h = req("GET / HTTP/1.1\r\nhost: LOCALHOST:47011\r\n\r\n").unwrap();
            assert_eq!(h.path, "/");
        }

        #[test]
        fn refuses_other_hosts() {
            for host in ["evil.test:47011", "127.0.0.1:1", "127.0.0.1", "0.0.0.0:47011"] {
                let r = req(&format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n"));
                assert_eq!(r.unwrap_err().status, 421, "{host}");
            }
            assert_eq!(req("GET / HTTP/1.1\r\n\r\n").unwrap_err().status, 421);
            assert_eq!(
                req("GET / HTTP/1.1\r\nHost: 127.0.0.1:47011\r\nHost: evil.test\r\n\r\n").unwrap_err().status,
                400
            );
        }

        #[test]
        fn post_needs_the_same_origin() {
            let base = "POST /r/ab/api/exchange HTTP/1.1\r\nHost: 127.0.0.1:47011\r\nContent-Length: 2\r\n";
            assert_eq!(req(&format!("{base}\r\n")).unwrap_err().status, 403);
            assert_eq!(req(&format!("{base}Origin: http://127.0.0.1:9\r\n\r\n")).unwrap_err().status, 403);
            assert_eq!(req(&format!("{base}Origin: null\r\n\r\n")).unwrap_err().status, 403);
            let ok = req(&format!("{base}Origin: http://127.0.0.1:47011\r\nContent-Type: application/json\r\n\r\n")).unwrap();
            assert_eq!(ok.content_length, 2);
            assert_eq!(ok.content_type.as_deref(), Some("application/json"));
        }

        #[test]
        fn refuses_malformed_and_oversize() {
            let h = "Host: 127.0.0.1:47011\r\n";
            assert_eq!(req(&format!("PUT / HTTP/1.1\r\n{h}\r\n")).unwrap_err().status, 405);
            assert_eq!(req(&format!("GET /../etc HTTP/1.1\r\n{h}\r\n")).unwrap_err().status, 400);
            assert_eq!(req(&format!("GET http://x/ HTTP/1.1\r\n{h}\r\n")).unwrap_err().status, 400);
            assert_eq!(req(&format!("GET / HTTP/2\r\n{h}\r\n")).unwrap_err().status, 505);
            assert_eq!(req(&format!("GET / HTTP/1.1 x\r\n{h}\r\n")).unwrap_err().status, 400);
            assert_eq!(
                req(&format!("POST / HTTP/1.1\r\n{h}Origin: http://127.0.0.1:47011\r\nTransfer-Encoding: chunked\r\n\r\n")).unwrap_err().status,
                501
            );
            assert_eq!(
                req(&format!("POST / HTTP/1.1\r\n{h}Origin: http://127.0.0.1:47011\r\nContent-Length: 99999999\r\n\r\n")).unwrap_err().status,
                413
            );
            assert_eq!(
                req(&format!("GET / HTTP/1.1\r\n{h}Content-Length: 1\r\nContent-Length: 2\r\n\r\n")).unwrap_err().status,
                400
            );
            let big = format!("GET / HTTP/1.1\r\n{h}X: {}\r\n\r\n", "a".repeat(HEAD_MAX));
            assert_eq!(req(&big).unwrap_err().status, 431);
            assert_eq!(parse(b"GET / HTTP/1.1\r\nHost: 127.0.0.1:47011\r\nX: \xff\r\n\r\n", P).unwrap_err().status, 400);
        }

        #[test]
        fn ignores_non_bearer_or_odd_tokens() {
            let h = "Host: 127.0.0.1:47011\r\n";
            assert_eq!(req(&format!("GET / HTTP/1.1\r\n{h}Authorization: Basic YWJj\r\n\r\n")).unwrap().auth, None);
            assert_eq!(req(&format!("GET / HTTP/1.1\r\n{h}Authorization: Bearer zz\r\n\r\n")).unwrap().auth, None);
            assert_eq!(
                req(&format!("GET / HTTP/1.1\r\n{h}Authorization: Bearer {}\r\n\r\n", "a".repeat(65))).unwrap().auth,
                None
            );
        }

        #[test]
        fn renders_with_security_headers_and_drops_cookies() {
            let out = render(
                200,
                &[
                    ("Content-Type".into(), "text/html".into()),
                    ("Set-Cookie".into(), "zr=1".into()),
                    ("Location".into(), "/x\r\nSet-Cookie: a=b".into()),
                    ("X-Powered-By".into(), "lab".into()),
                ],
                b"hi",
                false,
            );
            let s = String::from_utf8(out).unwrap();
            assert!(s.starts_with("HTTP/1.1 200 OK\r\n"));
            assert!(s.contains("content-type: text/html\r\n"));
            assert!(!s.to_ascii_lowercase().contains("set-cookie"));
            assert!(!s.contains("location"));
            assert!(!s.contains("x-powered-by"));
            assert!(s.contains("cache-control: no-store\r\n"));
            assert!(s.contains("x-frame-options: DENY\r\n"));
            assert!(s.contains("referrer-policy: no-referrer\r\n"));
            assert!(s.ends_with("connection: close\r\n\r\nhi"));
            assert!(s.contains("content-security-policy: default-src 'none'; sandbox\r\n"));
            let page = String::from_utf8(render(
                200,
                &[("content-security-policy".into(), "default-src 'self'".into())],
                b"",
                false,
            ))
            .unwrap();
            assert!(page.contains("content-security-policy: default-src 'self'\r\n") && !page.contains("sandbox"));
            let cached = [("cache-control".into(), "private, max-age=3600".into()), ("etag".into(), "\"v1\"".into())];
            let head = render(204, &cached, b"body", true);
            let s = String::from_utf8(head).unwrap();
            assert!(!s.contains("private") && !s.contains("etag") && s.ends_with("\r\n\r\n"));
            assert_eq!(s.matches("cache-control: no-store\r\n").count(), 1);
            assert!(String::from_utf8(render(999, &[], b"", false)).unwrap().starts_with("HTTP/1.1 502"));
        }

        #[test]
        fn entropy_head_len_and_logging() {
            let a = entropy().unwrap();
            let b = entropy().unwrap();
            assert_eq!(a.len(), 64);
            assert_ne!(a, b);
            assert_eq!(head_len(b"GET / HTTP/1.1\r\n\r\nrest"), Some(18));
            assert_eq!(head_len(b"GET / HTTP/1.1\r\n"), None);
            assert_eq!(log_line("GET", "/r/ab/api/state", 200), "GET /r/ab/api/state 200");
            assert_eq!(origin(5), "http://127.0.0.1:5");
        }
    }
}
