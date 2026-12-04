
use zeron_proto::links::Source;
use zeron_proto::links::resolve::{Candidate, How, Kind, Resolution};

use super::CoreClient;
use super::files::{FileError, on_files};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LinkSource {
    Href,
    Code,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LinkCandidate {
    pub id: String,
    pub text: String,
    pub source: LinkSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LinkResolutionKind {
    WorkspaceFile,
    WorkspaceDir,
    OutsideFile,
    Chat,
    Web,
    Ambiguous,
    Missing,
    NotLink,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LinkFound {
    Literal,
    Stripped,
    AgentDir,
    Search,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LinkPlace {
    pub path: String,
    pub outside: bool,
    pub dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LinkChat {
    pub id: String,
    pub workspace: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LinkResolution {
    pub kind: LinkResolutionKind,
    pub path: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub end_line: Option<u32>,
    pub how: Option<LinkFound>,
    pub chat: Option<LinkChat>,
    pub url: Option<String>,
    pub loopback_port: Option<u16>,
    pub candidates: Vec<LinkPlace>,
    pub pending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ResolvedLink {
    pub id: String,
    pub resolution: LinkResolution,
}

impl From<LinkSource> for Source {
    fn from(source: LinkSource) -> Self {
        match source {
            LinkSource::Href => Source::Href,
            LinkSource::Code => Source::Code,
            LinkSource::Tool => Source::Tool,
        }
    }
}

impl From<Resolution> for LinkResolution {
    fn from(r: Resolution) -> Self {
        let kind = match r.kind {
            Kind::WorkspaceFile => LinkResolutionKind::WorkspaceFile,
            Kind::WorkspaceDir => LinkResolutionKind::WorkspaceDir,
            Kind::OutsideFile | Kind::RemoteOutside => LinkResolutionKind::OutsideFile,
            Kind::Chat => LinkResolutionKind::Chat,
            Kind::Web => LinkResolutionKind::Web,
            Kind::Ambiguous => LinkResolutionKind::Ambiguous,
            Kind::Missing => LinkResolutionKind::Missing,
            Kind::NotLink => LinkResolutionKind::NotLink,
        };
        Self {
            kind,
            path: r.path,
            line: r.line,
            column: r.column,
            end_line: r.end_line,
            how: r.how.map(|how| match how {
                How::Literal => LinkFound::Literal,
                How::Stripped => LinkFound::Stripped,
                How::AgentDir => LinkFound::AgentDir,
                How::Search => LinkFound::Search,
            }),
            chat: r.chat.map(|(id, workspace)| LinkChat { id, workspace }),
            url: r.url,
            loopback_port: r.loopback_port,
            candidates: r
                .candidates
                .unwrap_or_default()
                .into_iter()
                .map(|p| LinkPlace {
                    path: p.path,
                    outside: p.outside,
                    dir: p.dir,
                })
                .collect(),
            pending: r.pending,
        }
    }
}

#[uniffi::export]
impl CoreClient {
    pub async fn resolve_links(
        &self,
        chat_id: String,
        candidates: Vec<LinkCandidate>,
        agent_cmds: Vec<String>,
    ) -> Result<Vec<ResolvedLink>, FileError> {
        let client = self.client.clone();
        let candidates: Vec<Candidate> = candidates
            .into_iter()
            .map(|c| Candidate {
                id: c.id,
                text: c.text,
                source: c.source.into(),
            })
            .collect();
        let answers = on_files(async move {
            client
                .resolve_links(&chat_id, &candidates, &agent_cmds)
                .await
        })
        .await?;
        Ok(answers
            .into_iter()
            .map(|(id, resolution)| ResolvedLink {
                id,
                resolution: resolution.into(),
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_ffi::{
        ClientEvent, ClientListener, CoreConfig, Credentials, DemoFixture, DemoOptions,
        StreamSpeed, TranscriptScale,
    };

    struct Quiet;
    impl ClientListener for Quiet {
        fn on_event(&self, _: ClientEvent) {}
    }

    fn demo_client(dir: &std::path::Path) -> std::sync::Arc<CoreClient> {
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

    fn candidate(id: &str, text: &str, source: LinkSource) -> LinkCandidate {
        LinkCandidate {
            id: id.into(),
            text: text.into(),
            source,
        }
    }

    #[test]
    fn resolutions_keep_the_contract_s_shape() {
        let mut found = Resolution::of(Kind::WorkspaceFile);
        found.path = Some("src/a.rs".into());
        found.line = Some(3);
        found.how = Some(How::AgentDir);
        let found = LinkResolution::from(found);
        assert_eq!(found.kind, LinkResolutionKind::WorkspaceFile);
        assert_eq!(found.path.as_deref(), Some("src/a.rs"));
        assert_eq!((found.line, found.how), (Some(3), Some(LinkFound::AgentDir)));
        assert!(found.candidates.is_empty() && !found.pending);

        let remote = LinkResolution::from(Resolution::of(Kind::RemoteOutside));
        assert_eq!(remote.kind, LinkResolutionKind::OutsideFile);

        let mut chat = Resolution::of(Kind::Chat);
        chat.chat = Some(("c1".into(), Some("ws".into())));
        let chat = LinkResolution::from(chat);
        assert_eq!(
            chat.chat,
            Some(LinkChat {
                id: "c1".into(),
                workspace: Some("ws".into())
            })
        );

        let mut pending = Resolution::of(Kind::Missing);
        pending.pending = true;
        assert!(LinkResolution::from(pending).pending);
    }

    #[tokio::test]
    async fn links_resolve_through_the_facade_against_the_demo_host() {
        let dir = tempfile::tempdir().unwrap();
        let client = demo_client(dir.path());
        let answers = client
            .resolve_links(
                "chat-veil".into(),
                vec![
                    candidate("cd", "src/lib.rs", LinkSource::Code),
                    candidate("two", "lib.rs", LinkSource::Href),
                    candidate("one", "markdown.rs:12", LinkSource::Href),
                    candidate("out", "/tmp/build.log", LinkSource::Href),
                    candidate("prose", "self.state", LinkSource::Code),
                ],
                vec!["cd crates/mobile && cargo test".into()],
            )
            .await
            .unwrap();
        let ids: Vec<&str> = answers.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["cd", "two", "one", "out", "prose"]);
        let by = |id: &str| &answers.iter().find(|a| a.id == id).unwrap().resolution;

        let cd = by("cd");
        assert_eq!(cd.kind, LinkResolutionKind::WorkspaceFile);
        assert_eq!(cd.path.as_deref(), Some("crates/mobile/src/lib.rs"));
        assert_eq!(cd.how, Some(LinkFound::AgentDir));

        let two = by("two");
        assert_eq!(two.kind, LinkResolutionKind::Ambiguous);
        assert_eq!(two.candidates.len(), 2);
        assert!(two.candidates.iter().all(|p| !p.outside && !p.dir));

        let one = by("one");
        assert_eq!(one.kind, LinkResolutionKind::WorkspaceFile);
        assert_eq!(one.path.as_deref(), Some("crates/mobile/src/layout/markdown.rs"));
        assert_eq!((one.how, one.line), (Some(LinkFound::Search), Some(12)));

        let read = client
            .read_file("chat-veil".into(), one.path.clone().unwrap(), false)
            .await
            .unwrap();
        assert!(read.text.unwrap().contains("pub fn classify"));
        let out = by("out");
        assert_eq!(out.kind, LinkResolutionKind::OutsideFile);
        let read = client
            .read_file("chat-veil".into(), out.path.clone().unwrap(), true)
            .await
            .unwrap();
        assert!(read.text.unwrap().contains("compiling"));

        assert_eq!(by("prose").kind, LinkResolutionKind::NotLink);

        let building = client
            .resolve_links(
                "chat-ios-scroll".into(),
                vec![candidate("x", "lib.rs", LinkSource::Code)],
                vec![],
            )
            .await
            .unwrap();
        assert_eq!(building[0].resolution.kind, LinkResolutionKind::Missing);
        assert!(building[0].resolution.pending);
        let away = client
            .resolve_links(
                "chat-blog".into(),
                vec![candidate("x", "a.rs", LinkSource::Href)],
                vec![],
            )
            .await;
        assert_eq!(away.unwrap_err(), FileError::Offline);
    }
}
