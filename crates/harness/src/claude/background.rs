use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde_json::Value;
use zeron_proto::BackgroundTask;

use super::wire::{Frame, MessageFrame, SystemFrame};

const MAX_COMMANDS: usize = 256;

#[derive(Default)]
pub(super) struct BackgroundShells {
    commands: Vec<(String, String)>,
    spawned_by: HashMap<String, String>,
    output_files: HashMap<String, PathBuf>,
    tasks_dir: Option<PathBuf>,
    listed: Vec<Listed>,
    subagent_tasks: HashSet<String>,
    last_roster: Vec<Value>,
}

struct Listed {
    id: String,
    description: Option<String>,
    since: DateTime<Utc>,
}

impl BackgroundShells {
    pub fn observe(&mut self, frame: &Frame) -> bool {
        match frame {
            Frame::Assistant(message) => {
                self.remember_commands(message);
                false
            }
            Frame::User(message) => {
                self.remember_output_files(message);
                false
            }
            Frame::System(system) => self.system(system),
            _ => false,
        }
    }

    fn remember_commands(&mut self, message: &MessageFrame) {
        for block in message.message.blocks() {
            if block.kind != "tool_use" || !matches!(block.name.as_str(), "Bash" | "Monitor") {
                continue;
            }
            let Some(command) = block.input.get("command").and_then(Value::as_str) else {
                continue;
            };
            if self.commands.len() >= MAX_COMMANDS {
                self.commands.remove(0);
            }
            self.commands
                .push((block.id.clone(), command.trim().to_owned()));
        }
    }

    fn remember_output_files(&mut self, message: &MessageFrame) {
        let Some(blocks) = message.message.content.as_array() else {
            return;
        };
        for block in blocks {
            if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                continue;
            }
            let Some(id) = block.get("tool_use_id").and_then(Value::as_str) else {
                continue;
            };
            if !self.commands.iter().any(|(tool, _)| tool == id) {
                continue;
            }
            let Some(path) = result_text(block.get("content")).and_then(|t| output_file(&t)) else {
                continue;
            };
            if let Some(dir) = path.parent() {
                self.tasks_dir = Some(dir.to_owned());
            }
            self.output_files.insert(id.to_owned(), path);
        }
    }

    fn system(&mut self, system: &SystemFrame) -> bool {
        match system.subtype.as_str() {
            "task_started" => {
                if system.owned_by_subagent
                    && let Some(task) = system.task_id.as_deref().filter(|t| !t.is_empty())
                {
                    self.subagent_tasks.insert(task.to_owned());
                }
                if let (Some(task), Some(tool)) = (
                    system.task_id.as_deref().filter(|t| !t.is_empty()),
                    system.tool_use_id.as_deref().filter(|t| !t.is_empty()),
                ) {
                    self.spawned_by.insert(task.to_owned(), tool.to_owned());
                    return self.listed.iter().any(|l| l.id == task);
                }
                false
            }
            "background_tasks_changed" => {
                self.last_roster = system.tasks.clone().unwrap_or_default();
                let now = Utc::now();
                let roster: Vec<(String, Option<String>)> = system
                    .tasks
                    .iter()
                    .flatten()
                    .filter(|task| {
                        task.get("task_type").and_then(Value::as_str) == Some("local_bash")
                    })
                    .filter_map(|task| {
                        let id = task.get("task_id").and_then(Value::as_str)?;
                        let description = task
                            .get("description")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|d| !d.is_empty())
                            .map(str::to_owned);
                        Some((id.to_owned(), description))
                    })
                    .collect();
                let before: Vec<_> = self
                    .listed
                    .iter()
                    .map(|l| (l.id.clone(), l.description.clone()))
                    .collect();
                if before == roster {
                    return false;
                }
                let mut previous: HashMap<String, DateTime<Utc>> =
                    self.listed.drain(..).map(|l| (l.id, l.since)).collect();
                self.listed = roster
                    .into_iter()
                    .map(|(id, description)| Listed {
                        since: previous.remove(&id).unwrap_or(now),
                        id,
                        description,
                    })
                    .collect();
                true
            }
            "task_notification" => {
                if let Some(task) = system.task_id.as_deref() {
                    self.subagent_tasks.remove(task);
                    if let Some(tool) = self.spawned_by.remove(task) {
                        self.commands.retain(|(id, _)| *id != tool);
                        self.output_files.remove(&tool);
                    }
                }
                false
            }
            _ => false,
        }
    }

    pub fn awaited_agents(&self) -> Vec<zeron_proto::WaitingOn> {
        self.last_roster
            .iter()
            .filter_map(|task| {
                let id = task.get("task_id").and_then(Value::as_str)?;
                let kind = match task.get("task_type").and_then(Value::as_str) {
                    Some("local_agent") => zeron_proto::WaitingKind::Agent,
                    Some("local_bash")
                        if task.get("owned_by_subagent").and_then(Value::as_bool) == Some(true)
                            || self.subagent_tasks.contains(id) =>
                    {
                        zeron_proto::WaitingKind::Process
                    }
                    _ if task.get("owned_by_subagent").and_then(Value::as_bool) == Some(true)
                        || self.subagent_tasks.contains(id) =>
                    {
                        zeron_proto::WaitingKind::Agent
                    }
                    _ => return None,
                };
                let fallback = match kind {
                    zeron_proto::WaitingKind::Process => "Background command",
                    _ => "Background agent",
                };
                let label = task
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|d| !d.is_empty())
                    .unwrap_or(fallback);
                Some(zeron_proto::WaitingOn::runtime(id.to_owned(), kind, label.to_owned()))
            })
            .collect()
    }

    pub fn tasks(&self) -> Vec<BackgroundTask> {
        self.listed
            .iter()
            .map(|listed| {
                let command = self
                    .spawned_by
                    .get(&listed.id)
                    .and_then(|tool| self.commands.iter().find(|(id, _)| id == tool))
                    .map(|(_, command)| command.clone())
                    .filter(|c| !c.is_empty());
                BackgroundTask {
                    id: listed.id.clone(),
                    command: command
                        .clone()
                        .or_else(|| listed.description.clone())
                        .unwrap_or_else(|| "Background command".to_owned()),
                    description: listed
                        .description
                        .clone()
                        .filter(|d| command.as_ref().is_some_and(|c| c != d)),
                    started_at: listed.since,
                }
            })
            .collect()
    }

    pub fn output_files(&self) -> Vec<(String, PathBuf)> {
        self.listed
            .iter()
            .filter_map(|listed| {
                let named = self
                    .spawned_by
                    .get(&listed.id)
                    .and_then(|tool| self.output_files.get(tool))
                    .cloned();
                let path = named.or_else(|| {
                    self.tasks_dir
                        .as_ref()
                        .map(|dir| dir.join(format!("{}.output", listed.id)))
                })?;
                Some((listed.id.clone(), path))
            })
            .collect()
    }
}

fn result_text(content: Option<&Value>) -> Option<String> {
    match content? {
        Value::String(text) => Some(text.clone()),
        Value::Array(blocks) => Some(
            blocks
                .iter()
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        _ => None,
    }
}

fn output_file(text: &str) -> Option<PathBuf> {
    const MARKER: &str = "Output is being written to: ";
    let rest = &text[text.find(MARKER)? + MARKER.len()..];
    let path = rest.lines().next()?;
    let path = match path.find(".output") {
        Some(end) => &path[..end + ".output".len()],
        None => path.split_whitespace().next()?.trim_end_matches('.'),
    };
    (!path.is_empty()).then(|| PathBuf::from(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude::wire::parse_frame;

    const LIVE: &[&str] = &[
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_bg","name":"Bash","input":{"command":"for i in 1 2 3 4 5 6; do echo tick $i; sleep 2; done","description":"Run six-tick loop in background","run_in_background":true}}]}}"#,
        r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"bn8lafmo7","run_id":"0mvryljj2-ee0442c8","task_type":"local_bash","description":"Run six-tick loop in background"}]}"#,
        r#"{"type":"system","subtype":"task_started","task_id":"bn8lafmo7","tool_use_id":"toolu_bg","description":"Run six-tick loop in background","is_backgrounded":true,"task_type":"local_bash"}"#,
        r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_bg","type":"tool_result","content":"Command running in background with ID: bn8lafmo7. Output is being written to: /tmp/claude-1000/-tmp-bgprobe/6c99/tasks/bn8lafmo7.output. You will be notified when it completes. To check interim output, use Read on that file path.","is_error":false}]}}"#,
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_fg","name":"Bash","input":{"command":"sleep 4","description":"Sleep four seconds in foreground"}}]}}"#,
        r#"{"type":"system","subtype":"task_started","task_id":"blsjn92tg","tool_use_id":"toolu_fg","description":"Sleep four seconds in foreground","is_backgrounded":false,"task_type":"local_bash"}"#,
        r#"{"type":"system","subtype":"task_notification","task_id":"blsjn92tg","tool_use_id":"toolu_fg","status":"completed","output_file":"","summary":"Sleep four seconds in foreground"}"#,
    ];

    fn feed(shells: &mut BackgroundShells, frames: &[&str]) -> bool {
        let mut changed = false;
        for raw in frames {
            changed |= shells.observe(&parse_frame(raw).expect("parses"));
        }
        changed
    }

    #[test]
    fn a_background_shell_is_listed_with_its_command_and_output_file() {
        let mut shells = BackgroundShells::default();
        assert!(feed(&mut shells, LIVE));
        let tasks = shells.tasks();
        assert_eq!(tasks.len(), 1, "the foreground command is not listed");
        assert_eq!(tasks[0].id, "bn8lafmo7");
        assert_eq!(
            tasks[0].command,
            "for i in 1 2 3 4 5 6; do echo tick $i; sleep 2; done"
        );
        assert_eq!(
            tasks[0].description.as_deref(),
            Some("Run six-tick loop in background")
        );
        assert_eq!(
            shells.output_files(),
            [(
                "bn8lafmo7".to_owned(),
                PathBuf::from("/tmp/claude-1000/-tmp-bgprobe/6c99/tasks/bn8lafmo7.output")
            )]
        );

        assert!(feed(
            &mut shells,
            &[r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#]
        ));
        assert!(shells.tasks().is_empty());
    }

    #[test]
    fn a_start_after_the_roster_republishes_with_the_command() {
        let mut shells = BackgroundShells::default();
        assert!(feed(&mut shells, &LIVE[..2]));
        assert_eq!(shells.tasks()[0].command, "Run six-tick loop in background");
        assert!(
            feed(&mut shells, &LIVE[2..3]),
            "the start names its command"
        );
        assert!(shells.tasks()[0].command.starts_with("for i in"));
    }

    #[test]
    fn agents_are_not_listed_and_an_unchanged_roster_is_no_change() {
        let mut shells = BackgroundShells::default();
        let agent = r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"a1","task_type":"local_agent","description":"scout"}]}"#;
        assert!(!feed(&mut shells, &[agent]));
        assert!(feed(&mut shells, &LIVE[..2]));
        let since = shells.tasks()[0].started_at;
        assert!(!feed(&mut shells, &LIVE[1..2]));
        assert_eq!(shells.tasks()[0].started_at, since, "first sight is kept");
    }

    #[test]
    fn a_shell_backgrounded_later_finds_its_output_in_the_tasks_folder() {
        let mut shells = BackgroundShells::default();
        feed(&mut shells, LIVE);
        feed(
            &mut shells,
            &[
                r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_dev","name":"Bash","input":{"command":"npm run dev"}}]}}"#,
                r#"{"type":"system","subtype":"task_started","task_id":"bdev","tool_use_id":"toolu_dev","is_backgrounded":false,"task_type":"local_bash"}"#,
                r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"bn8lafmo7","task_type":"local_bash","description":"Run six-tick loop in background"},{"task_id":"bdev","task_type":"local_bash"}]}"#,
            ],
        );
        let tasks = shells.tasks();
        assert_eq!(tasks[1].command, "npm run dev");
        assert_eq!(tasks[1].description, None);
        assert_eq!(
            shells.output_files()[1].1,
            PathBuf::from("/tmp/claude-1000/-tmp-bgprobe/6c99/tasks/bdev.output")
        );
    }

    #[test]
    fn an_unknown_command_reads_as_its_description() {
        let mut shells = BackgroundShells::default();
        feed(
            &mut shells,
            &[
                r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"b1","task_type":"local_bash","description":"Watch the build"}]}"#,
            ],
        );
        let tasks = shells.tasks();
        assert_eq!(tasks[0].command, "Watch the build");
        assert_eq!(tasks[0].description, None);
    }

    #[test]
    fn a_description_that_repeats_the_command_is_not_kept() {
        // The runtime lists a shell started without a description under its
        // command; a long heredoc then travelled twice.
        let command = "cat > notes.txt <<'EOF'\nline\nEOF";
        let quoted = serde_json::to_string(command).unwrap();
        let frames = [
            format!(r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"toolu_h","name":"Bash","input":{{"command":{quoted},"run_in_background":true}}}}]}}}}"#),
            format!(r#"{{"type":"system","subtype":"task_started","task_id":"bh","tool_use_id":"toolu_h","description":{quoted},"is_backgrounded":true,"task_type":"local_bash"}}"#),
            format!(r#"{{"type":"system","subtype":"background_tasks_changed","tasks":[{{"task_id":"bh","task_type":"local_bash","description":{quoted}}}]}}"#),
        ];
        let mut shells = BackgroundShells::default();
        feed(&mut shells, &frames.iter().map(String::as_str).collect::<Vec<_>>());
        let tasks = shells.tasks();
        assert_eq!(tasks[0].command, command);
        assert_eq!(tasks[0].description, None);
    }

    #[test]
    fn subagent_owned_local_bash_is_awaited_and_parent_bash_is_not() {
        let mut shells = BackgroundShells::default();
        feed(
            &mut shells,
            &[
                r#"{"type":"system","subtype":"task_started","task_id":"b_sub1","owned_by_subagent":true,"task_type":"local_bash","description":"sleep 60"}"#,
                r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"b_sub1","task_type":"local_bash","description":"sleep 60"},{"task_id":"b_sub2","task_type":"local_bash","description":"sleep 60 two"},{"task_id":"b_parent","task_type":"local_bash","description":"dev server"},{"task_id":"a_1","task_type":"local_agent","description":"scout"}]}"#,
            ],
        );
        let ids: Vec<(String, zeron_proto::WaitingKind)> = shells
            .awaited_agents()
            .into_iter()
            .map(|w| (w.id, w.kind))
            .collect();
        assert_eq!(
            ids,
            vec![
                ("b_sub1".to_owned(), zeron_proto::WaitingKind::Process),
                ("a_1".to_owned(), zeron_proto::WaitingKind::Agent),
            ],
            "parent local_bash is excluded; subagent local_bash and local_agent are awaited"
        );

        // If task_started arrives AFTER background_tasks_changed, awaited_agents() picks it up too.
        feed(
            &mut shells,
            &[
                r#"{"type":"system","subtype":"task_started","task_id":"b_sub2","owned_by_subagent":true,"task_type":"local_bash","description":"sleep 60 two"}"#,
            ],
        );
        let ids: Vec<String> = shells
            .awaited_agents()
            .into_iter()
            .map(|w| w.id)
            .collect();
        assert_eq!(ids, vec!["b_sub1", "b_sub2", "a_1"]);

        // task_notification clears ownership tracking and removing from roster drops it.
        feed(
            &mut shells,
            &[
                r#"{"type":"system","subtype":"task_notification","task_id":"b_sub1","status":"completed"}"#,
                r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"b_parent","task_type":"local_bash","description":"dev server"}]}"#,
            ],
        );
        assert!(shells.awaited_agents().is_empty());
    }
}
