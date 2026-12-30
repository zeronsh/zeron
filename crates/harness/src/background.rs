use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};

use tokio::sync::{Notify, watch};
use zeron_proto::{BackgroundTask, BackgroundTaskOutput, WaitingKind, WaitingOn};

pub const OUTPUT_TAIL_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputSource {
    File(PathBuf),
    Buffer { text: String, truncated: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkRefused {
    NoWake,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MarkOutcome {
    pub matched: Vec<String>,
    pub unmatched: Vec<String>,
}

#[derive(Default)]
struct Waits {
    wakes: bool,
    agents: Vec<WaitingOn>,
    marked: HashSet<String>,
}

pub(crate) struct BackgroundWork {
    tasks: watch::Sender<Vec<BackgroundTask>>,
    outputs: Mutex<HashMap<String, OutputSource>>,
    stops: Mutex<VecDeque<String>>,
    stop_requested: Notify,
    waits: Mutex<Waits>,
    waiting: watch::Sender<Vec<WaitingOn>>,
    woke: Notify,
    wake_seq: watch::Sender<u64>,
    wake_pending: AtomicU8,
}

impl Default for BackgroundWork {
    fn default() -> Self {
        Self {
            tasks: watch::Sender::new(Vec::new()),
            outputs: Mutex::default(),
            stops: Mutex::default(),
            stop_requested: Notify::new(),
            waits: Mutex::default(),
            waiting: watch::Sender::new(Vec::new()),
            woke: Notify::new(),
            wake_seq: watch::Sender::new(0),
            wake_pending: AtomicU8::new(0),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl BackgroundWork {
    pub fn set(&self, tasks: Vec<BackgroundTask>) {
        {
            let current = self.tasks.borrow();
            let mut outputs = lock(&self.outputs);
            for gone in current
                .iter()
                .filter(|t| !tasks.iter().any(|n| n.id == t.id))
            {
                outputs.remove(&gone.id);
            }
        }
        self.tasks.send_if_modified(|current| {
            if *current == tasks {
                return false;
            }
            *current = tasks;
            true
        });
        {
            let listed = self.tasks.borrow();
            lock(&self.waits)
                .marked
                .retain(|id| listed.iter().any(|t| &t.id == id));
        }
        self.publish_waiting();
    }

    pub fn watch(&self) -> watch::Receiver<Vec<BackgroundTask>> {
        self.tasks.subscribe()
    }

    pub fn set_wakes(&self, wakes: bool) {
        lock(&self.waits).wakes = wakes;
        self.publish_waiting();
    }

    pub fn set_agents(&self, agents: Vec<WaitingOn>) {
        lock(&self.waits).agents = agents;
        self.publish_waiting();
    }

    pub fn mark(&self, ids: &[String], waiting: bool) -> Result<MarkOutcome, MarkRefused> {
        let mut outcome = MarkOutcome::default();
        {
            let listed = self.tasks.borrow();
            let mut waits = lock(&self.waits);
            if !waits.wakes {
                return Err(MarkRefused::NoWake);
            }
            for id in ids {
                let id = id.trim();
                if id.is_empty() || outcome.matched.iter().chain(&outcome.unmatched).any(|seen| seen == id) {
                    continue;
                }
                if listed.iter().any(|t| t.id == id) {
                    if waiting {
                        waits.marked.insert(id.to_owned());
                    } else {
                        waits.marked.remove(id);
                    }
                    outcome.matched.push(id.to_owned());
                } else {
                    outcome.unmatched.push(id.to_owned());
                }
            }
        }
        self.publish_waiting();
        Ok(outcome)
    }

    pub fn clear_marks(&self) {
        lock(&self.waits).marked.clear();
        self.publish_waiting();
    }

    pub fn watch_waiting(&self) -> watch::Receiver<Vec<WaitingOn>> {
        self.waiting.subscribe()
    }

    pub fn note_wake(&self) {
        self.wake_seq.send_modify(|n| *n = n.saturating_add(1));
        self.woke.notify_one();
    }

    pub async fn woke(&self) {
        self.woke.notified().await;
    }

    pub fn watch_wakes(&self) -> watch::Receiver<u64> {
        self.wake_seq.subscribe()
    }

    pub fn set_wake_pending(&self, pending: Option<bool>) {
        let code = match pending {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        };
        self.wake_pending.store(code, Ordering::Release);
    }

    pub fn take_wake_pending(&self) -> Option<bool> {
        match self.wake_pending.swap(0, Ordering::AcqRel) {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        }
    }

    fn publish_waiting(&self) {
        let now: Vec<WaitingOn> = {
            let listed = self.tasks.borrow();
            let waits = lock(&self.waits);
            if !waits.wakes {
                Vec::new()
            } else {
                waits
                    .agents
                    .iter()
                    .cloned()
                    .chain(
                        listed
                            .iter()
                            .filter(|t| waits.marked.contains(&t.id))
                            .map(|t| {
                                let label = t
                                    .description
                                    .clone()
                                    .filter(|d| !d.trim().is_empty())
                                    .unwrap_or_else(|| t.command.clone());
                                WaitingOn::runtime(t.id.clone(), WaitingKind::Process, label)
                            }),
                    )
                    .collect()
            }
        };
        self.waiting.send_if_modified(|current| {
            if *current == now {
                return false;
            }
            *current = now;
            true
        });
    }

    pub fn set_output(&self, id: &str, source: OutputSource) {
        lock(&self.outputs).insert(id.to_owned(), source);
    }

    pub fn clear_output(&self, id: &str) {
        lock(&self.outputs).remove(id);
    }

    pub fn append_output(&self, id: &str, chunk: &str) {
        let mut outputs = lock(&self.outputs);
        let source = outputs
            .entry(id.to_owned())
            .or_insert_with(|| OutputSource::Buffer {
                text: String::new(),
                truncated: false,
            });
        if let OutputSource::Buffer { text, truncated } = source {
            text.push_str(chunk);
            if text.len() > OUTPUT_TAIL_BYTES {
                let cut = ceil_char_boundary(text, text.len() - OUTPUT_TAIL_BYTES);
                text.drain(..cut);
                *truncated = true;
            }
        }
    }

    pub fn output(&self, id: &str) -> Option<BackgroundTaskOutput> {
        if !self.tasks.borrow().iter().any(|t| t.id == id) {
            return None;
        }
        let source = lock(&self.outputs).get(id).cloned();
        Some(match source {
            None => BackgroundTaskOutput::default(),
            Some(OutputSource::Buffer { text, truncated }) => BackgroundTaskOutput {
                text: plain_text(&text),
                truncated,
            },
            Some(OutputSource::File(path)) => {
                let (text, truncated) = read_tail(&path, OUTPUT_TAIL_BYTES).unwrap_or_default();
                BackgroundTaskOutput {
                    text: plain_text(&text),
                    truncated,
                }
            }
        })
    }

    pub fn request_stop(&self, id: &str) -> bool {
        if !self.tasks.borrow().iter().any(|t| t.id == id) {
            return false;
        }
        lock(&self.stops).push_back(id.to_owned());
        self.stop_requested.notify_one();
        true
    }

    pub async fn stop_requested(&self) -> String {
        loop {
            let notified = self.stop_requested.notified();
            if let Some(id) = lock(&self.stops).pop_front() {
                return id;
            }
            notified.await;
        }
    }
}

fn ceil_char_boundary(text: &str, mut at: usize) -> usize {
    while at < text.len() && !text.is_char_boundary(at) {
        at += 1;
    }
    at
}

fn read_tail(path: &std::path::Path, max: usize) -> std::io::Result<(String, bool)> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(max as u64);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::with_capacity((len - start) as usize);
    file.take(max as u64).read_to_end(&mut bytes)?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if start > 0
        && let Some(newline) = text.find('\n')
    {
        text.drain(..=newline);
    }
    Ok((text, start > 0))
}

pub fn plain_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut line = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' => line.clear(),
            '\n' => {
                out.push_str(&line);
                out.push('\n');
                line.clear();
            }
            '\t' => line.push_str("    "),
            c if c.is_control() => {}
            c => line.push(c),
        }
    }
    out.push_str(&line);
    out.truncate(out.trim_end().len());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str) -> BackgroundTask {
        BackgroundTask {
            id: id.into(),
            command: format!("run {id}"),
            description: None,
            started_at: chrono::Utc::now(),
        }
    }

    #[test]
    fn plain_text_drops_escapes_and_collapses_rewrites() {
        assert_eq!(
            plain_text(
                "\u{1b}[32mok\u{1b}[0m\r\nbuild 10%\rbuild 100%\n\u{1b}]0;title\u{7}done\n\n"
            ),
            "ok\nbuild 100%\ndone"
        );
    }

    #[test]
    fn buffered_output_keeps_its_tail() {
        let work = BackgroundWork::default();
        work.set(vec![task("a")]);
        work.append_output("a", &"x".repeat(OUTPUT_TAIL_BYTES));
        work.append_output("a", "\nlast line");
        let output = work.output("a").unwrap();
        assert!(output.truncated);
        assert!(output.text.ends_with("last line"));
        assert!(output.text.len() <= OUTPUT_TAIL_BYTES);
    }

    #[test]
    fn file_output_starts_at_a_whole_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.output");
        let mut body = String::new();
        for i in 0..4000 {
            body.push_str(&format!("line {i}\n"));
        }
        std::fs::write(&path, &body).unwrap();
        let work = BackgroundWork::default();
        work.set(vec![task("a")]);
        work.set_output("a", OutputSource::File(path));
        let output = work.output("a").unwrap();
        assert!(output.truncated);
        assert!(output.text.starts_with("line "), "{}", &output.text[..20]);
        assert!(output.text.ends_with("line 3999"));
    }

    #[test]
    fn only_listed_processes_answer_and_stop() {
        let work = BackgroundWork::default();
        work.set(vec![task("a")]);
        work.append_output("a", "hello");
        assert!(work.output("b").is_none());
        assert!(!work.request_stop("b"));
        assert!(work.request_stop("a"));
        work.set(Vec::new());
        assert!(work.output("a").is_none(), "gone with the process");
    }

    fn agent(id: &str) -> WaitingOn {
        WaitingOn::runtime(id, WaitingKind::Agent, format!("agent {id}"))
    }

    #[test]
    fn nothing_is_waited_on_where_the_runtime_never_wakes_its_agent() {
        let work = BackgroundWork::default();
        work.set(vec![task("a")]);
        work.set_agents(vec![agent("x")]);
        assert_eq!(work.mark(&["a".into()], true), Err(MarkRefused::NoWake));
        assert!(work.watch_waiting().borrow().is_empty());
    }

    #[test]
    fn agents_always_count_and_processes_only_once_marked() {
        let work = BackgroundWork::default();
        work.set_wakes(true);
        work.set(vec![task("dev"), task("tests")]);
        let waiting = work.watch_waiting();
        assert!(waiting.borrow().is_empty(), "a process left running is no wait");
        work.set_agents(vec![agent("x")]);
        let outcome = work.mark(&["tests".into(), "gone".into(), "tests".into()], true).unwrap();
        assert_eq!(outcome, MarkOutcome { matched: vec!["tests".into()], unmatched: vec!["gone".into()] });
        let ids: Vec<String> = waiting.borrow().iter().map(|w| w.id.clone()).collect();
        assert_eq!(ids, ["x", "tests"]);
        assert_eq!(waiting.borrow()[1].label, "run tests");
        work.set(vec![task("dev")]);
        work.set(vec![task("dev"), task("tests")]);
        let ids: Vec<String> = waiting.borrow().iter().map(|w| w.id.clone()).collect();
        assert_eq!(ids, ["x"]);
        work.mark(&["dev".into()], true).unwrap();
        work.mark(&["dev".into()], false).unwrap();
        work.mark(&["tests".into()], true).unwrap();
        work.clear_marks();
        let ids: Vec<String> = waiting.borrow().iter().map(|w| w.id.clone()).collect();
        assert_eq!(ids, ["x"]);
        work.set_agents(Vec::new());
        assert!(waiting.borrow().is_empty());
    }

    #[tokio::test]
    async fn a_wake_reaches_the_host() {
        let work = std::sync::Arc::new(BackgroundWork::default());
        let host = work.clone();
        let waiter = tokio::spawn(async move { host.woke().await });
        tokio::task::yield_now().await;
        work.note_wake();
        waiter.await.unwrap();
    }

    #[tokio::test]
    async fn a_stop_request_reaches_the_driver() {
        let work = std::sync::Arc::new(BackgroundWork::default());
        work.set(vec![task("a")]);
        let driver = work.clone();
        let waiter = tokio::spawn(async move { driver.stop_requested().await });
        tokio::task::yield_now().await;
        assert!(work.request_stop("a"));
        assert_eq!(waiter.await.unwrap(), "a");
    }
}
