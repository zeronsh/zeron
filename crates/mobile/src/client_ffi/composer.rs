use std::sync::{Mutex, MutexGuard, PoisonError};

use zeron_client as zc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum InvocationKind {
    Command,
    Skill,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct InvocationMatch {
    pub kind: InvocationKind,
    pub token: String,
    pub detail: String,
    pub link: String,
}

impl From<zc::invocations::InvocationMatch> for InvocationMatch {
    fn from(m: zc::invocations::InvocationMatch) -> Self {
        Self {
            kind: match m.kind {
                zc::invocations::InvocationKind::Command => InvocationKind::Command,
                zc::invocations::InvocationKind::Skill => InvocationKind::Skill,
            },
            token: m.token,
            detail: m.detail,
            link: m.link,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ComposerTrigger {
    File,
    Slash,
    Dollar,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ComposerQuery {
    pub trigger: ComposerTrigger,
    pub start: u32,
    pub query: String,
}

#[uniffi::export]
pub fn composer_query(text: String, cursor: u32) -> Option<ComposerQuery> {
    zc::composer::composer_query(&text, cursor).map(|q| ComposerQuery {
        trigger: match q.trigger {
            '/' => ComposerTrigger::Slash,
            '$' => ComposerTrigger::Dollar,
            _ => ComposerTrigger::File,
        },
        start: q.start,
        query: q.query,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct TokenRange {
    pub start: u32,
    pub end: u32,
}

#[derive(Default, uniffi::Object)]
pub struct ComposerPicks(Mutex<zc::composer::ComposerPicks>);

impl ComposerPicks {
    fn picks(&self) -> MutexGuard<'_, zc::composer::ComposerPicks> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[uniffi::export]
impl ComposerPicks {
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_file(&self, path: String, is_dir: bool) -> String {
        self.picks().add_file(&path, is_dir)
    }

    pub fn add_invocation(&self, picked: InvocationMatch) -> String {
        self.picks().add_invocation(&picked.token, &picked.link);
        picked.token
    }

    pub fn encode(&self, text: String) -> String {
        self.picks().encode(&text)
    }

    pub fn load(&self, text: String) -> String {
        self.picks().load(&text)
    }

    pub fn ranges(&self, text: String) -> Vec<TokenRange> {
        self.picks()
            .ranges(&text)
            .into_iter()
            .map(|r| TokenRange {
                start: r.start,
                end: r.end,
            })
            .collect()
    }
}
