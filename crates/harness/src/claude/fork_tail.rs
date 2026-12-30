use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use tokio::time::Instant;

use crate::jsonl_tail::TailReader;

const POLL: Duration = Duration::from_millis(250);
const LOCATE_FOR: Duration = Duration::from_secs(10);

pub(super) struct ForkTail {
    pub chip: String,
    projects: PathBuf,
    file: PathBuf,
    reader: Option<TailReader>,
    give_up: Instant,
    next: Instant,
}

impl ForkTail {
    pub fn new(claude_root: &Path, (chip, session, task): (&str, &str, &str)) -> Self {
        let now = Instant::now();
        Self {
            chip: chip.to_owned(),
            projects: claude_root.join("projects"),
            file: Path::new(session)
                .join("subagents")
                .join(format!("agent-{task}.jsonl")),
            reader: None,
            give_up: now + LOCATE_FOR,
            next: now,
        }
    }

    pub fn next_read(&self) -> Option<Instant> {
        (self.reader.is_some() || self.next <= self.give_up).then_some(self.next)
    }

    pub fn read(&mut self) -> Vec<Value> {
        self.next = Instant::now() + POLL;
        if self.reader.is_none() {
            self.reader = self.locate().map(TailReader::new);
            if self.reader.is_none() && self.next > self.give_up {
                tracing::info!(
                    target: "zeron_harness::claude",
                    chip = %self.chip,
                    "no transcript on disk for the typed fork: its tab fills when it ends"
                );
            }
        }
        self.reader
            .as_mut()
            .map_or_else(Vec::new, TailReader::read_new)
    }

    fn locate(&self) -> Option<PathBuf> {
        std::fs::read_dir(&self.projects)
            .ok()?
            .flatten()
            .map(|project| project.path().join(&self.file))
            .find(|path| path.is_file())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_forks_transcript_is_found_under_any_project_until_the_deadline() {
        let root = tempfile::tempdir().unwrap();
        let mut tail = ForkTail::new(root.path(), ("chip", "s-1", "t1"));
        assert!(tail.read().is_empty(), "no history yet");
        let project = root.path().join("projects/work");
        std::fs::create_dir_all(project.join("s-1/subagents")).unwrap();
        std::fs::write(project.join("s-1/subagents/agent-t1.jsonl"), "{\"n\":1}\n").unwrap();
        tokio::time::advance(POLL).await;
        assert_eq!(tail.next_read(), Some(Instant::now()));
        assert_eq!(tail.read(), [serde_json::json!({"n": 1})]);
        tokio::time::advance(LOCATE_FOR).await;
        assert!(tail.next_read().is_some());

        let mut other = ForkTail::new(root.path(), ("chip", "s-1", "t2"));
        let start = Instant::now();
        for _ in 0..100 {
            let Some(at) = other.next_read() else { break };
            tokio::time::advance(at - Instant::now()).await;
            assert!(other.read().is_empty());
        }
        assert_eq!(other.next_read(), None, "still looking");
        let looked = Instant::now() - start;
        assert!(
            looked > LOCATE_FOR - POLL && looked <= LOCATE_FOR,
            "{looked:?}"
        );
    }
}
