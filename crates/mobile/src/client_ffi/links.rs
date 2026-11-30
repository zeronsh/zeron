//! Where the files a reply names really are (plan §10 step 7 / §14 M3 of
//! docs/plans/2026-11-29-transcript-file-links.md, contract §16.1): the
//! desktop's resolver, asked of the chat's own computer.
//!
//! [`CoreClient::resolve_links`] takes what a reply holds — Markdown link
//! targets, inline code, tool-row paths — and says for each what it is and
//! where it goes, with the same steps as zgx: as written from the chat's
//! folder, a head that repeats the folder's tail, the folders the agent
//! `cd`'d into, then a search of the folder by name. A name in two places is
//! `ambiguous` (the person chooses), a name nowhere is `missing`, and a
//! folder whose index is still being built is `missing` + `pending` (no
//! verdict yet: ask again later). Only a single place is ever taken for
//! the person.
//!
//! The answers' paths go back to [`CoreClient::read_file`]:
//! `workspace_file.path` is relative to the chat's folder
//! (`outside: false`), `outside_file.path` is whole (`outside: true`).

use zeron_proto::links::Source;
use zeron_proto::links::resolve::{Candidate, How, Kind, Resolution};

use super::CoreClient;
use super::files::{FileError, on_files};

/// Where a candidate came from (§16.1): what the resolver may do with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LinkSource {
    /// The target of a Markdown link: always a link, resolved in full.
    Href,
    /// Inline code: a link only if it is a path that is found (anything
    /// else is `notLink`).
    Code,
    /// The path of a tool row (`Read`, `Edited`): exact, never searched for.
    Tool,
}

/// One thing in a reply that may be a link.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LinkCandidate {
    /// Echoed back in the answer: the app's own key (a span, a row).
    pub id: String,
    /// The target or the code, as written (`src/a.rs:12`, `[…](…)`'s href).
    pub text: String,
    pub source: LinkSource,
}

/// What a candidate turned out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LinkResolutionKind {
    /// A file in the chat's folder: `path` is relative to it.
    WorkspaceFile,
    /// A folder in the chat's folder: `path` is relative to it.
    WorkspaceDir,
    /// A file outside the chat's folder: `path` is whole.
    OutsideFile,
    /// Another chat: `chat`.
    Chat,
    /// A web page or an in-app route: `url` (and `loopbackPort` for
    /// localhost).
    Web,
    /// More than one place has it: `candidates`, for the person to choose.
    Ambiguous,
    /// Nowhere. With `pending` the chat's computer was still indexing the
    /// folder, so look again later.
    Missing,
    /// Not a link at all (draw it as it is).
    NotLink,
}

/// How a place was found (`LinkResolution.how`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LinkFound {
    /// As written, from the chat's folder.
    Literal,
    /// Written with a head that repeats the chat's folder's tail.
    Stripped,
    /// In a folder the agent `cd`'d into.
    AgentDir,
    /// By name, searching the chat's folder.
    Search,
}

/// One of an `ambiguous` answer's places.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LinkPlace {
    /// Relative to the chat's folder, or whole when `outside`.
    pub path: String,
    pub outside: bool,
    /// A folder.
    pub dir: bool,
}

/// A chat a link names.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LinkChat {
    pub id: String,
    /// The workspace the link says the chat belongs to, if it says.
    pub workspace: Option<String>,
}

/// One candidate's answer (§16.1 `Resolution`). Which fields are set depends
/// on `kind`; the position (`line`, `column`, `endLine`) is the link's own,
/// on a file.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LinkResolution {
    pub kind: LinkResolutionKind,
    pub path: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub end_line: Option<u32>,
    /// How a `workspaceFile`/`workspaceDir`/`outsideFile` was found.
    pub how: Option<LinkFound>,
    pub chat: Option<LinkChat>,
    pub url: Option<String>,
    pub loopback_port: Option<u16>,
    /// `ambiguous`: each place it might be, in step order. Empty otherwise.
    pub candidates: Vec<LinkPlace>,
    /// The chat's computer was still building its index of the folder when a
    /// name had to be searched for: not all of it was searched, so a
    /// `missing` is no verdict. Ask again.
    pub pending: bool,
}

/// A candidate and its answer.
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
            // The phone has no "this machine": one kind for both.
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
    /// What each of `candidates` (at most 64: a reply's Markdown link
    /// targets, inline code, tool-row paths) is and where it goes, on the
    /// computer hosting `chat_id`; one answer per candidate, in order.
    ///
    /// `agent_cmds` are the commands of the exec tool rows above the reply,
    /// oldest first (`cd apps/zgx && cargo test`): the folders the agent went
    /// into are where a bare `src/chat.rs` is looked for first.
    ///
    /// One call for a whole reply: it costs one metadata ask plus at most
    /// eight searches. A `workspaceFile` or `outsideFile` opens with
    /// [`CoreClient::read_file`]; an `ambiguous` is the person's to choose
    /// from `candidates`; a `missing` with `pending` is asked again later.
    ///
    /// Fails as a whole when the computer is offline or too old to answer
    /// (`Unsupported`), or with more than 64 candidates: treat the links as
    /// plain text.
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

        // The phone has no "this machine": a file on another computer is outside too.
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

        // With the agent in crates/mobile a bare `lib.rs` is still in two places
        // (a name alone is not a path from there), and the person chooses.
        let two = by("two");
        assert_eq!(two.kind, LinkResolutionKind::Ambiguous);
        assert_eq!(two.candidates.len(), 2);
        assert!(two.candidates.iter().all(|p| !p.outside && !p.dir));

        let one = by("one");
        assert_eq!(one.kind, LinkResolutionKind::WorkspaceFile);
        assert_eq!(one.path.as_deref(), Some("crates/mobile/src/layout/markdown.rs"));
        assert_eq!((one.how, one.line), (Some(LinkFound::Search), Some(12)));

        // What the answers name opens with `read_file`.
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

        // A folder still being indexed has no verdict; a computer away fails the call.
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
