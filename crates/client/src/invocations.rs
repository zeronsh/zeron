use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::time::Instant;
use zeron_proto::SlashCommand;
use zeron_proto::invocation::{
    Invocation, Skill, valid_invocation_name, valid_skill_command_name, valid_skill_path,
};
use zeron_rpc::methods;

use crate::client::{Backend, Client};
use crate::error::{ClientError, Result};
use crate::lock;
use crate::rpc::capability;

const FRESH: Duration = Duration::from_secs(5 * 60);
const RETRY: Duration = Duration::from_secs(5);
const SHOWN: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvocationKind {
    Command,
    Skill,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvocationMatch {
    pub kind: InvocationKind,
    pub token: String,
    pub detail: String,
    pub link: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InvocationTarget {
    pub device_id: String,
    pub harness: String,
    pub chat_id: Option<String>,
    pub space_id: Option<String>,
}

struct Listed {
    at: Instant,
    whole: bool,
    rows: Result<Arc<Vec<InvocationMatch>>, String>,
}

type Slot = Arc<tokio::sync::Mutex<Option<Listed>>>;

#[derive(Default)]
pub(crate) struct InvocationCatalogs(Mutex<HashMap<InvocationTarget, Slot>>);

impl Client {
    pub async fn search_invocations(
        &self,
        target: InvocationTarget,
        skills_only: bool,
        query: &str,
    ) -> Result<Vec<InvocationMatch>> {
        let slot = lock(&self.inner.invocations.0)
            .entry(target.clone())
            .or_default()
            .clone();
        let mut listed = slot.lock().await;
        let current = listed
            .as_ref()
            .is_some_and(|l| l.at.elapsed() < if l.whole { FRESH } else { RETRY });
        if !current {
            let (rows, whole) = match self.list_invocations(&target).await {
                Ok((rows, whole)) => (Ok(Arc::new(rows)), whole),
                Err(err) => match listed.take() {
                    Some(Listed { rows: Ok(rows), .. }) => (Ok(rows), false),
                    _ => (Err(err.to_string()), false),
                },
            };
            *listed = Some(Listed {
                at: Instant::now(),
                whole,
                rows,
            });
        }
        match &listed.as_ref().expect("just listed").rows {
            Ok(rows) => Ok(search(rows, skills_only, query)),
            Err(err) => Err(ClientError::HostError(err.clone())),
        }
    }

    async fn list_invocations(
        &self,
        target: &InvocationTarget,
    ) -> Result<(Vec<InvocationMatch>, bool)> {
        let (commands, skills) = match self.inner.backend() {
            Backend::Demo(_) => (Ok(demo_commands()), Ok(demo_skills())),
            Backend::Live(live) => {
                let params = serde_json::json!({
                    "harness": target.harness,
                    "chatId": target.chat_id,
                    "spaceId": target.space_id,
                });
                futures::join!(
                    live.relay
                        .call(&target.device_id, methods::LIST_COMMANDS, params.clone()),
                    live.relay
                        .call(&target.device_id, methods::LIST_SKILLS, params.clone()),
                )
            }
        };
        let whole = commands.is_ok() && skills.is_ok();
        let (commands, skills) = match (commands, skills) {
            (Err(err), Err(_)) => return Err(err),
            (commands, skills) => (
                items(commands.unwrap_or_default()),
                items(skills.unwrap_or_default()),
            ),
        };
        let mut rows = merge(commands, skills);
        let reads_links = self.inner.is_demo()
            || self
                .inner
                .workspace
                .snapshot()
                .device(&target.device_id)
                .is_none_or(|d| {
                    d.capabilities
                        .iter()
                        .any(|c| c == capability::COMPOSER_REFERENCES_V1)
                });
        if !reads_links {
            rows = as_plain_text(rows);
        }
        Ok((rows, whole))
    }
}

fn items<T: serde::de::DeserializeOwned>(reply: Value) -> Vec<T> {
    match reply {
        Value::Array(items) => items
            .into_iter()
            .filter_map(|item| serde_json::from_value(item).ok())
            .collect(),
        _ => Vec::new(),
    }
}

fn merge(commands: Vec<SlashCommand>, skills: Vec<Skill>) -> Vec<InvocationMatch> {
    let skills: Vec<Skill> = skills
        .into_iter()
        .filter(|s| {
            valid_invocation_name(&s.name)
                && valid_skill_path(&s.path)
                && s.command
                    .as_ref()
                    .is_none_or(|c| valid_skill_command_name(&c.name))
        })
        .collect();
    let aliases: HashSet<&str> = skills
        .iter()
        .filter_map(|s| s.command.as_ref())
        .map(|c| c.name.as_str())
        .collect();
    let row = |kind, invocation: Invocation, detail| InvocationMatch {
        kind,
        token: format!("{}{}", invocation.prefix(), invocation.name()),
        detail,
        link: invocation.link(),
    };
    let mut rows: Vec<InvocationMatch> = commands
        .into_iter()
        .filter(|c| valid_invocation_name(&c.name) && !aliases.contains(c.name.as_str()))
        .map(|c| {
            let hint = c
                .input_hint
                .filter(|h| !h.is_empty())
                .map(|h| format!("<{h}>"));
            let parts = [Some(c.description).filter(|d| !d.is_empty()), hint];
            let detail = parts.into_iter().flatten().collect::<Vec<_>>().join(" · ");
            row(
                InvocationKind::Command,
                Invocation::Command { name: c.name },
                detail,
            )
        })
        .collect();
    rows.extend(skills.iter().filter(|s| s.enabled).map(|s| {
        row(
            InvocationKind::Skill,
            Invocation::Skill {
                name: s.name.clone(),
                path: s.path.clone(),
                command: s.command.clone(),
            },
            s.description.clone(),
        )
    }));
    rows
}

fn as_plain_text(rows: Vec<InvocationMatch>) -> Vec<InvocationMatch> {
    rows.into_iter()
        .filter(|row| row.kind == InvocationKind::Command)
        .map(|row| InvocationMatch {
            link: row.token.clone(),
            ..row
        })
        .collect()
}

fn search(rows: &[InvocationMatch], skills_only: bool, query: &str) -> Vec<InvocationMatch> {
    let query = query.to_lowercase();
    let mut found: Vec<(u8, &InvocationMatch)> = rows
        .iter()
        .filter(|row| !skills_only || row.kind == InvocationKind::Skill)
        .filter_map(|row| {
            let name = row.token[1..].to_lowercase();
            let rank = if name.starts_with(&query) {
                0
            } else if name.split([':', '-', '_']).any(|w| w.starts_with(&query)) {
                1
            } else if name.contains(&query) {
                2
            } else {
                return None;
            };
            Some((rank, row))
        })
        .collect();
    found.sort_by_key(|(rank, _)| *rank);
    found
        .into_iter()
        .take(SHOWN)
        .map(|(_, row)| row.clone())
        .collect()
}

fn demo_commands() -> Value {
    serde_json::json!([
        { "name": "compact", "description": "Summarize the conversation to free up context", "inputHint": "what to keep" },
        { "name": "review", "description": "Review the current changes" },
        { "name": "usage", "description": "Show plan usage and limits" },
        { "name": "init", "description": "Write a guide to this project for agents" },
        { "name": "security-review", "description": "Look for security problems in the current changes" },
        { "name": "context", "description": "Show what fills the context window" },
    ])
}

fn demo_skills() -> Value {
    serde_json::json!([
        { "name": "write-tests", "path": "/demo/skills/write-tests/SKILL.md", "description": "Cover a change with tests that fail without it", "enabled": true },
        { "name": "release-notes", "path": "/demo/skills/release-notes/SKILL.md", "description": "Turn merged work into release notes", "enabled": true },
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use zeron_proto::HarnessId;
    use zeron_proto::invocation::{harness_prompt, invocation_links};

    fn catalog() -> Vec<InvocationMatch> {
        merge(
            items(json!([
                { "name": "review", "description": "Review the diff", "inputHint": "branch" },
                { "name": "pstack:poteto", "description": "An alias of the skill" },
                { "name": "code-review" },
                { "name": "bad name" },
                { "future": true },
            ])),
            items(json!([
                { "name": "pstack:poteto", "path": "/p/poteto/SKILL.md", "description": "Poteto", "enabled": true,
                  "command": { "name": "pstack:poteto", "harness": "claude-code" } },
                { "name": "preview", "path": "/s/preview/SKILL.md", "description": "", "enabled": true },
                { "name": "off", "path": "/s/off/SKILL.md", "description": "", "enabled": false },
            ])),
        )
    }

    fn tokens(rows: &[InvocationMatch]) -> Vec<&str> {
        rows.iter().map(|r| r.token.as_str()).collect()
    }

    #[test]
    fn commands_then_enabled_skills_and_a_skills_alias_is_left_to_it() {
        let rows = catalog();
        assert_eq!(
            tokens(&rows),
            ["/review", "/code-review", "$pstack:poteto", "$preview"]
        );
        assert_eq!(rows[0].detail, "Review the diff · <branch>");
        assert_eq!(rows[1].detail, "");
    }

    #[test]
    fn a_pick_reaches_the_agent_as_its_command() {
        for row in catalog() {
            assert_eq!(invocation_links(&row.link).len(), 1, "{}", row.link);
        }
        let sent =
            |i: usize| harness_prompt(&format!("{} now", catalog()[i].link), HarnessId::ClaudeCode);
        assert_eq!(sent(0), "/review now");
        assert_eq!(sent(2), "/pstack:poteto now");
    }

    #[test]
    fn a_host_that_cant_read_links_gets_commands_as_text() {
        let rows = as_plain_text(catalog());
        assert_eq!(tokens(&rows), ["/review", "/code-review"]);
        assert!(rows.iter().all(|r| r.link == r.token));
    }

    #[test]
    fn the_closest_names_come_first() {
        let rows = catalog();
        assert_eq!(
            tokens(&search(&rows, false, "RE")),
            ["/review", "/code-review", "$preview"]
        );
        assert_eq!(tokens(&search(&rows, false, "pot")), ["$pstack:poteto"]);
        assert_eq!(
            tokens(&search(&rows, true, "")),
            ["$pstack:poteto", "$preview"]
        );
        assert!(search(&rows, false, "zzz").is_empty());
    }
}
