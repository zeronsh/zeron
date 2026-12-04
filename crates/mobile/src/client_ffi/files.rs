
use std::future::Future;

use zeron_client as zc;

use super::CoreClient;
use crate::layout::display::ColorRole;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PathKind {
    File,
    Directory,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PathMeta {
    pub kind: PathKind,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FileContent {
    pub text: Option<String>,
    pub binary: bool,
    pub truncated: bool,
    pub language: Option<String>,
}

#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FileBytes {
    pub bytes: Vec<u8>,
    pub mime: String,
    pub name: String,
    pub size: u64,
    pub is_image: bool,
}

impl std::fmt::Debug for FileBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileBytes")
            .field("bytes", &format_args!("{} bytes", self.bytes.len()))
            .field("mime", &self.mime)
            .field("name", &self.name)
            .field("size", &self.size)
            .field("is_image", &self.is_image)
            .finish()
    }
}

impl From<zc::FileBytes> for FileBytes {
    fn from(file: zc::FileBytes) -> Self {
        Self {
            is_image: file.is_image(),
            bytes: file.bytes,
            mime: file.mime,
            name: file.name,
            size: file.size,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FileError {
    #[error("no such file")]
    NotFound,
    #[error("the file is too large to preview")]
    TooLarge,
    #[error("the host does not serve this file")]
    Blocked,
    #[error("network paths are not opened")]
    NetworkPath,
    #[error("the chat's computer is offline")]
    Offline,
    #[error("not a regular file")]
    NotAFile,
    #[error("the chat's computer needs a newer Zeron to read this")]
    Unsupported,
    #[error("{message}")]
    Other { message: String },
}

impl From<zc::FileError> for FileError {
    fn from(error: zc::FileError) -> Self {
        use zc::FileError as E;
        match error {
            E::NotFound => Self::NotFound,
            E::TooLarge => Self::TooLarge,
            E::Blocked => Self::Blocked,
            E::NetworkPath => Self::NetworkPath,
            E::Offline => Self::Offline,
            E::NotAFile => Self::NotAFile,
            E::Unsupported => Self::Unsupported,
            E::Other(message) => Self::Other { message },
        }
    }
}

impl From<zc::PathMeta> for PathMeta {
    fn from(meta: zc::PathMeta) -> Self {
        Self {
            kind: match meta.kind {
                zc::PathKind::File => PathKind::File,
                zc::PathKind::Directory => PathKind::Directory,
                zc::PathKind::Other => PathKind::Other,
            },
            size: meta.size,
        }
    }
}

fn content(read: zc::FileRead, path: &str) -> FileContent {
    let language = read
        .text
        .as_deref()
        .and_then(|text| language_of(path, text));
    FileContent {
        text: read.text,
        binary: read.binary,
        truncated: read.truncated,
        language: language.map(str::to_owned),
    }
}

pub(super) async fn on_files<T, F>(fut: F) -> Result<T, FileError>
where
    F: Future<Output = Result<T, zc::FileError>> + Send + 'static,
    T: Send + 'static,
{
    match zc::runtime::run(async move { Ok(fut.await) }).await {
        Ok(result) => result.map_err(Into::into),
        Err(error) => Err(FileError::Other {
            message: error.to_string(),
        }),
    }
}

#[uniffi::export]
impl CoreClient {
    pub async fn paths_metadata(
        &self,
        chat_id: String,
        paths: Vec<String>,
    ) -> Result<Vec<Option<PathMeta>>, FileError> {
        let client = self.client.clone();
        let found = on_files(async move { client.paths_metadata(&chat_id, &paths).await }).await?;
        Ok(found.into_iter().map(|meta| meta.map(Into::into)).collect())
    }

    pub async fn read_file(
        &self,
        chat_id: String,
        path: String,
        outside: bool,
    ) -> Result<FileContent, FileError> {
        let client = self.client.clone();
        let written = path.clone();
        let read =
            on_files(async move { client.read_file(&chat_id, &path, outside).await }).await?;
        Ok(content(read, &written))
    }

    pub async fn read_file_bytes(
        &self,
        chat_id: String,
        path: String,
        outside: bool,
    ) -> Result<FileBytes, FileError> {
        let client = self.client.clone();
        let file =
            on_files(async move { client.read_file_bytes(&chat_id, &path, outside).await }).await?;
        Ok(file.into())
    }
}


#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CodeSpan {
    pub start: u32,
    pub end: u32,
    pub role: ColorRole,
}

#[uniffi::export]
pub fn highlight_code(text: String, language: Option<String>) -> Vec<Vec<CodeSpan>> {
    let Some(document) = zeron_syntax::highlight(zeron_syntax::HighlightRequest {
        source: &text,
        path: None,
        fence_tag: language.as_deref(),
    })
    .ok() else {
        return Vec::new();
    };
    text.split('\n')
        .zip(&document.lines)
        .map(|(line, spans)| {
            let at = Utf16Offsets::new(line);
            spans
                .iter()
                .filter_map(|span| {
                    let role = crate::layout::markdown::syntax_color(span.kind);
                    (role != ColorRole::CodeText).then(|| CodeSpan {
                        start: at.of(span.range.start),
                        end: at.of(span.range.end),
                        role,
                    })
                })
                .collect()
        })
        .collect()
}

struct Utf16Offsets(Option<Vec<u32>>);

impl Utf16Offsets {
    fn new(line: &str) -> Self {
        if line.is_ascii() {
            return Self(None);
        }
        let mut table = vec![0u32; line.len() + 1];
        let mut units = 0u32;
        for (at, ch) in line.char_indices() {
            for inner in 0..ch.len_utf8() {
                table[at + inner] = units;
            }
            units += ch.len_utf16() as u32;
        }
        table[line.len()] = units;
        Self(Some(table))
    }

    fn of(&self, byte: usize) -> u32 {
        match &self.0 {
            None => byte as u32,
            Some(table) => table[byte.min(table.len() - 1)],
        }
    }
}

fn language_of(path: &str, text: &str) -> Option<&'static str> {
    zeron_syntax::detect_language(Some(path), None, text.lines().next()).map(language_name)
}

fn language_name(id: zeron_syntax::LanguageId) -> &'static str {
    use zeron_syntax::LanguageId as L;
    match id {
        L::Rust => "rust",
        L::JavaScript => "javascript",
        L::Jsx => "jsx",
        L::TypeScript => "typescript",
        L::Tsx => "tsx",
        L::Python => "python",
        L::Go => "go",
        L::Json => "json",
        L::Jsonc => "jsonc",
        L::Bash => "bash",
        L::Toml => "toml",
        L::Markdown => "markdown",
        L::Html => "html",
        L::Css => "css",
        L::Yaml => "yaml",
        L::C => "c",
        L::Cpp => "cpp",
        L::CSharp => "csharp",
        L::Java => "java",
        L::Kotlin => "kotlin",
        L::Swift => "swift",
        L::Ruby => "ruby",
        L::Php => "php",
        L::Sql => "sql",
        L::Lua => "lua",
        L::Luau => "luau",
        L::Dockerfile => "dockerfile",
        L::Nix => "nix",
        L::Make => "make",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_comes_from_the_path_then_the_shebang() {
        assert_eq!(language_of("crates/a/src/lib.rs", ""), Some("rust"));
        assert_eq!(language_of("/etc/Makefile", "all:\n"), Some("make"));
        assert_eq!(language_of("Cargo.lock", "# lock\n"), Some("toml"));
        assert_eq!(
            language_of("scripts/build", "#!/bin/bash\nset -e\n"),
            Some("bash")
        );
        assert_eq!(language_of("notes.txt", "hello\n"), None);
        assert_eq!(language_of("README", "# Zeron\n"), None);
    }

    #[test]
    fn every_language_name_is_one_the_highlighter_takes_back() {
        use zeron_syntax::LanguageId as L;
        for id in [
            L::Rust,
            L::JavaScript,
            L::Jsx,
            L::TypeScript,
            L::Tsx,
            L::Python,
            L::Go,
            L::Json,
            L::Jsonc,
            L::Bash,
            L::Toml,
            L::Markdown,
            L::Html,
            L::Css,
            L::Yaml,
            L::C,
            L::Cpp,
            L::CSharp,
            L::Java,
            L::Kotlin,
            L::Swift,
            L::Ruby,
            L::Php,
            L::Sql,
            L::Lua,
            L::Luau,
            L::Dockerfile,
            L::Nix,
            L::Make,
        ] {
            assert_eq!(
                zeron_syntax::language_for_alias(language_name(id)),
                Some(id),
                "{id:?}"
            );
        }
    }

    #[test]
    fn a_read_file_carries_its_language() {
        let read = zc::FileRead {
            text: Some("fn main() {}\n".into()),
            binary: false,
            truncated: false,
        };
        let file = content(read, "src/main.rs");
        assert_eq!(file.language.as_deref(), Some("rust"));
        let binary = zc::FileRead {
            text: None,
            binary: true,
            truncated: false,
        };
        let file = content(binary, "assets/logo.png");
        assert!(file.binary && file.text.is_none() && file.language.is_none());
    }

    fn kinds(spans: &[CodeSpan]) -> Vec<(u32, u32, ColorRole)> {
        spans.iter().map(|s| (s.start, s.end, s.role)).collect()
    }

    #[test]
    fn highlight_gives_spans_per_line() {
        let lines = highlight_code(
            "fn main() {\n    let s = \"hi\";\n}\n".into(),
            Some("rust".into()),
        );
        assert_eq!(lines.len(), 3, "one list per line, no phantom last line");
        assert_eq!(kinds(&lines[0])[0], (0, 2, ColorRole::SyntaxKeyword));
        let string = lines[1]
            .iter()
            .find(|s| s.role == ColorRole::SyntaxString)
            .unwrap();
        assert_eq!((string.start, string.end), (12, 16));
        assert!(
            lines
                .iter()
                .flatten()
                .all(|s| s.role != ColorRole::CodeText)
        );
    }

    #[test]
    fn highlight_offsets_are_utf16_units() {
        let lines = highlight_code("let s = \"é😀\"; let n = 42;\n".into(), Some("rust".into()));
        let string = lines[0]
            .iter()
            .find(|s| s.role == ColorRole::SyntaxString)
            .unwrap();
        assert_eq!((string.start, string.end), (8, 13), "\"é😀\" is 5 units");
        let number = lines[0]
            .iter()
            .find(|s| s.role == ColorRole::SyntaxNumber)
            .unwrap();
        assert_eq!((number.start, number.end), (23, 25));
    }

    #[test]
    fn highlight_is_empty_when_there_is_nothing_to_colour() {
        assert!(highlight_code("plain\n".into(), None).is_empty());
        assert!(highlight_code("plain\n".into(), Some("not-a-language".into())).is_empty());
        let huge = "a".repeat(zeron_syntax::DEFAULT_MAX_SOURCE_BYTES + 1);
        assert!(highlight_code(huge, Some("rust".into())).is_empty());
    }


    struct Quiet;
    impl super::super::ClientListener for Quiet {
        fn on_event(&self, _: super::super::ClientEvent) {}
    }

    fn demo_client(dir: &std::path::Path) -> std::sync::Arc<CoreClient> {
        use super::super::{
            CoreConfig, Credentials, DemoFixture, DemoOptions, StreamSpeed, TranscriptScale,
        };
        CoreClient::new(
            CoreConfig {
                edge_url: "https://edge.invalid".into(),
                data_dir: dir.to_string_lossy().into_owned(),
                device_id: "ios-test".into(),
                device_name: "Test iPhone".into(),
                platform: "ios".into(),
                app_version: "0".into(),
                relay_layer: false,
            },
            Credentials::Demo {
                options: DemoOptions {
                    fixture: DemoFixture::Standard,
                    transcript_scale: TranscriptScale::Normal,
                    stream_speed: StreamSpeed::Fast,
                    long_reply: false,
                },
            },
            std::sync::Arc::new(Quiet),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn files_read_through_the_facade() {
        let dir = tempfile::tempdir().unwrap();
        let client = demo_client(dir.path());
        let chat = || "chat-veil".to_owned();

        let rs = client
            .read_file(chat(), "crates/mobile/src/layout/markdown.rs".into(), false)
            .await
            .unwrap();
        assert_eq!(rs.language.as_deref(), Some("rust"));
        let text = rs.text.unwrap();
        assert!(!rs.binary && !rs.truncated && text.contains("pub fn classify"));
        let lines = highlight_code(text, rs.language);
        assert_eq!(lines[0][0].role, ColorRole::SyntaxComment, "{:?}", lines[0]);

        let todo = client
            .read_file(chat(), "~/notes/todo.md".into(), true)
            .await
            .unwrap();
        assert_eq!(
            (todo.language.as_deref(), todo.binary),
            (Some("markdown"), false)
        );
        let log = client
            .read_file(chat(), "/tmp/build.log".into(), true)
            .await
            .unwrap();
        assert_eq!(log.language, None);

        let shot = client
            .read_file_bytes(chat(), "assets/screenshot.png".into(), false)
            .await
            .unwrap();
        assert!(shot.is_image && shot.mime == "image/png" && shot.name == "screenshot.png");
        assert_eq!(shot.size, shot.bytes.len() as u64);
        assert_eq!(&shot.bytes[1..4], b"PNG");
        let same = client
            .read_file_bytes(
                chat(),
                "/Users/dev/zeron/assets/screenshot.png".into(),
                true,
            )
            .await
            .unwrap();
        assert_eq!(same, shot);
        let logo = client
            .read_file_bytes(chat(), "assets/logo.png".into(), false)
            .await
            .unwrap();
        assert!(!logo.is_image && logo.mime == "application/octet-stream");
        assert_eq!(logo.bytes.len(), 4096);
        for (path, outside, error) in [
            ("nope.png", false, FileError::NotFound),
            ("target/debug/zeron", false, FileError::TooLarge),
            ("crates", false, FileError::NotAFile),
            ("~/.zeron/cloud/credentials.json", true, FileError::Blocked),
            ("//server/share/a.png", true, FileError::NetworkPath),
        ] {
            let got = client
                .read_file_bytes(chat(), path.into(), outside)
                .await
                .unwrap_err();
            assert_eq!(got, error, "{path}");
        }
        let away = client
            .read_file_bytes("chat-blog".into(), "draft.md".into(), false)
            .await;
        assert_eq!(away.unwrap_err(), FileError::Offline);

        let png = client
            .read_file(chat(), "assets/logo.png".into(), false)
            .await
            .unwrap();
        assert!(png.binary && png.text.is_none() && png.language.is_none());
        let fail = |path: &'static str, outside| {
            let client = client.clone();
            async move {
                client
                    .read_file("chat-veil".into(), path.into(), outside)
                    .await
                    .unwrap_err()
            }
        };
        assert_eq!(fail("nope.rs", false).await, FileError::NotFound);
        assert_eq!(fail("target/debug/zeron", false).await, FileError::TooLarge);
        assert_eq!(fail("crates", false).await, FileError::NotAFile);
        assert_eq!(
            fail("~/.zeron/cloud/credentials.json", true).await,
            FileError::Blocked
        );
        assert_eq!(fail("//server/share/a", true).await, FileError::NetworkPath);
        let away = client
            .read_file("chat-blog".into(), "draft.md".into(), false)
            .await;
        assert_eq!(away.unwrap_err(), FileError::Offline);

        let paths = [
            "README.md",
            "nope.rs",
            "crates",
            "/tmp/build.log",
            "assets/logo.png",
        ]
        .map(str::to_owned)
        .to_vec();
        let found = client.paths_metadata(chat(), paths).await.unwrap();
        let kind = |meta: &Option<PathMeta>| meta.as_ref().map(|m| (m.kind, m.size));
        assert_eq!(found.len(), 5);
        assert_eq!(kind(&found[0]).map(|(k, _)| k), Some(PathKind::File));
        assert!(found[0].as_ref().unwrap().size.is_some_and(|size| size > 0));
        assert_eq!(found[1], None);
        assert_eq!(kind(&found[2]), Some((PathKind::Directory, None)));
        assert_eq!(kind(&found[3]).map(|(k, _)| k), Some(PathKind::File));
        assert_eq!(kind(&found[4]), Some((PathKind::File, Some(4096))));
        assert_eq!(
            client
                .paths_metadata("chat-blog".into(), vec!["a".into()])
                .await,
            Err(FileError::Offline)
        );
    }
}
