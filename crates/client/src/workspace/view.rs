use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use zeron_doc::WorkspaceState;
use zeron_proto::view::{attention_rank, display_status, project_key, representative_space};
use zeron_proto::{
    ChangeRequestState, ChangeRequestSummary, Chat, ChatIndicator, CheckoutChangeRequestStatus,
    Device, Session, SidebarPreferences, SleepState, Space, WaitingKind,
};

use crate::catalog;
use crate::connectivity::{PRESENCE_FRESH_MS, SendState};

pub const PROJECT_COLOR_COUNT: u32 = 8;

pub fn project_color_index(space_path: &str) -> u32 {
    let hash = space_path.bytes().fold(2_166_136_261u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(16_777_619)
    });
    hash % PROJECT_COLOR_COUNT
}

pub fn relative_time_label(at_ms: i64, now_ms: i64) -> String {
    let secs = (now_ms - at_ms).max(0) / 1000;
    match secs {
        0..60 => "now".to_owned(),
        60..3_600 => format!("{}m", secs / 60),
        3_600..86_400 => format!("{}h", secs / 3_600),
        _ => format!("{}d", secs / 86_400),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProjectRef {
    pub id: String,
    pub name: String,
    pub color_index: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionRow {
    pub id: String,
    pub revision: u64,
    pub title: String,
    pub has_title: bool,
    pub preview: Option<String>,
    pub project: Option<ProjectRef>,
    pub device_id: String,
    pub device_name: Option<String>,
    pub device_online: bool,
    pub is_cloud: bool,
    pub harness: Option<String>,
    pub harness_label: Option<String>,
    pub model: Option<String>,
    pub model_label: Option<String>,
    pub reasoning: Option<String>,
    pub branch: Option<String>,
    pub cwd: Option<String>,
    pub indicator: ChatIndicator,
    pub host_indicator: ChatIndicator,
    pub working_since_ms: Option<i64>,
    pub last_activity_ms: i64,
    pub time_label: String,
    pub created_at_ms: i64,
    pub unseen: bool,
    pub archived: bool,
    pub pinned: bool,
    pub section_id: Option<String>,
    pub pull_request: Option<ChangeRequestSummary>,
    pub send_state: Option<SendState>,
    pub parent_chat_id: Option<String>,
    pub delegated: bool,
    pub waiting_on: Vec<String>,
    pub waiting_since_ms: Option<i64>,
    pub child_asks: bool,
    pub room_gen: u32,
    pub sleep_until_ms: Option<i64>,
    pub woke_at_ms: Option<i64>,
    pub waits_on_process: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SectionView {
    pub id: String,
    pub name: String,
    pub collapsed: bool,
    pub sessions: Vec<Arc<SessionRow>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrontPage {
    pub pinned: Vec<Arc<SessionRow>>,
    pub sections: Vec<SectionView>,
    pub recent: Vec<Arc<SessionRow>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectView {
    pub id: String,
    pub name: String,
    pub path: String,
    pub color_index: u32,
    pub device_id: String,
    pub device_name: Option<String>,
    pub device_online: bool,
    pub is_cloud: bool,
    pub github_repo: Option<String>,
    pub git_detected: bool,
    pub created_at_ms: i64,
    pub group_key: String,
    pub group_name: String,
    pub indicator: ChatIndicator,
    pub unseen_count: u32,
    pub sessions: Vec<Arc<SessionRow>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PullRequestGroups {
    pub open: Vec<Arc<SessionRow>>,
    pub merged: Vec<Arc<SessionRow>>,
    pub closed: Vec<Arc<SessionRow>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceView {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub online: bool,
    pub last_seen_ms: Option<i64>,
    pub version: Option<String>,
    pub capabilities: Vec<String>,
    pub is_execution_host: bool,
    pub is_self: bool,
    pub session_count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchField {
    Title,
    Project,
    Branch,
    Preview,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub session: Arc<SessionRow>,
    pub score: u32,
    pub field: SearchField,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorkspaceSnapshot {
    pub revision: u64,
    pub computed_at_ms: i64,
    pub pins_ready: bool,
    pub synced: bool,
    pub front: FrontPage,
    pub projects: Vec<ProjectView>,
    pub projectless: Vec<Arc<SessionRow>>,
    pub pull_requests: PullRequestGroups,
    pub archived: Vec<Arc<SessionRow>>,
    pub devices: Vec<DeviceView>,
    cloud_machines: Vec<DeviceView>,
    pub sessions: HashMap<String, Arc<SessionRow>>,
    children: HashMap<String, Vec<Arc<SessionRow>>>,
    content_hash: u64,
}

impl WorkspaceSnapshot {
    pub fn session(&self, chat_id: &str) -> Option<&Arc<SessionRow>> {
        self.sessions.get(chat_id)
    }

    pub fn project(&self, space_id: &str) -> Option<&ProjectView> {
        self.projects.iter().find(|p| p.id == space_id)
    }

    pub fn device(&self, device_id: &str) -> Option<&DeviceView> {
        self.devices
            .iter()
            .chain(&self.cloud_machines)
            .find(|d| d.id == device_id)
    }

    pub fn execution_devices(&self) -> Vec<DeviceView> {
        self.devices
            .iter()
            .filter(|d| d.is_execution_host)
            .cloned()
            .collect()
    }

    pub fn children(&self, parent_id: &str) -> &[Arc<SessionRow>] {
        self.children.get(parent_id).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn content_hash(&self) -> u64 {
        self.content_hash
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        let terms: Vec<String> = query.split_whitespace().map(|t| t.to_lowercase()).collect();
        if terms.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<SearchHit> = self
            .sessions
            .values()
            .filter(|row| row.parent_chat_id.is_none())
            .filter_map(|row| score_row(row, &terms).map(|(score, field)| (row, score, field)))
            .map(|(row, score, field)| SearchHit {
                session: row.clone(),
                score: if row.archived { score / 2 } else { score },
                field,
            })
            .collect();
        hits.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then(b.session.last_activity_ms.cmp(&a.session.last_activity_ms))
                .then(a.session.id.cmp(&b.session.id))
        });
        hits.truncate(limit);
        hits
    }
}

fn score_row(row: &SessionRow, terms: &[String]) -> Option<(u32, SearchField)> {
    let title = row.title.to_lowercase();
    let project = row
        .project
        .as_ref()
        .map(|p| p.name.to_lowercase())
        .unwrap_or_default();
    let branch = row.branch.as_deref().unwrap_or("").to_lowercase();
    let preview = row.preview.as_deref().unwrap_or("").to_lowercase();
    let mut total = 0u32;
    let mut best: Option<(u32, SearchField)> = None;
    for term in terms {
        let candidates = [
            (&title, SearchField::Title, 100u32),
            (&project, SearchField::Project, 40),
            (&branch, SearchField::Branch, 30),
            (&preview, SearchField::Preview, 20),
        ];
        let mut term_best: Option<(u32, SearchField)> = None;
        for (haystack, field, weight) in candidates {
            if let Some(at) = haystack.find(term.as_str()) {
                let prefix_bonus =
                    if at == 0 || !haystack.as_bytes()[at - 1].is_ascii_alphanumeric() {
                        weight / 2
                    } else {
                        0
                    };
                let score = weight + prefix_bonus;
                if term_best.is_none_or(|(s, _)| score > s) {
                    term_best = Some((score, field));
                }
            }
        }
        let (score, field) = term_best?;
        total += score;
        if best.is_none_or(|(s, _)| score > s) {
            best = Some((score, field));
        }
    }
    best.map(|(_, field)| (total, field))
}

pub(crate) struct DeriveContext<'a> {
    pub self_device_id: &'a str,
    pub now: DateTime<Utc>,
    pub presence: &'a HashMap<String, i64>,
    pub change_requests: &'a [CheckoutChangeRequestStatus],
    pub send_states: &'a HashMap<String, SendState>,
    pub synced: bool,
    pub previous: Option<&'a WorkspaceSnapshot>,
}

pub(crate) fn device_display_name(device: &Device) -> Option<String> {
    let name = device.name.trim();
    (!name.is_empty() && name != "unknown-device").then(|| name.to_owned())
}

const CLOUD_NAME: &str = "Cloud";

pub(crate) fn is_cloud_device(device_id: &str) -> bool {
    device_id.starts_with(zeron_proto::CLOUD_DEVICE_PREFIX)
}

fn is_execution_host(device: &Device) -> bool {
    !matches!(device.platform.as_str(), "ios" | "android" | "ipados")
}

pub(crate) fn device_online(
    device_id: &str,
    presence: &HashMap<String, i64>,
    self_device_id: &str,
    now_ms: i64,
) -> bool {
    device_id == self_device_id
        || presence
            .get(device_id)
            .is_some_and(|at| now_ms - at < PRESENCE_FRESH_MS)
}

fn sort_key(chat: &Chat) -> DateTime<Utc> {
    chat.last_message_at.unwrap_or(chat.created_at)
}

fn sort_recency(rows: &mut [&Chat]) {
    rows.sort_by(|a, b| sort_key(b).cmp(&sort_key(a)).then_with(|| a.id.cmp(&b.id)));
}

pub(crate) fn change_request_for_chat<'a>(
    chat: &Chat,
    statuses: &'a [CheckoutChangeRequestStatus],
) -> Option<&'a ChangeRequestSummary> {
    let source = chat.source_context.as_ref()?;
    let branch = source.branch.trim();
    if branch.is_empty() {
        return None;
    }
    statuses
        .iter()
        .find(|status| {
            status.device_id == chat.device_id
                && status.cwd == source.repo_root
                && status.branch == branch
                && !status.checkout_id.is_empty()
                && status.checkout_id == source.checkout_id
        })
        .and_then(|status| status.change_request.as_ref())
}

fn hash_row(row: &SessionRow) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    row.id.hash(&mut h);
    row.title.hash(&mut h);
    row.has_title.hash(&mut h);
    row.preview.hash(&mut h);
    row.project.hash(&mut h);
    row.device_id.hash(&mut h);
    row.device_name.hash(&mut h);
    row.device_online.hash(&mut h);
    row.is_cloud.hash(&mut h);
    row.harness.hash(&mut h);
    row.model.hash(&mut h);
    row.reasoning.hash(&mut h);
    row.branch.hash(&mut h);
    row.cwd.hash(&mut h);
    attention_rank(row.indicator).hash(&mut h);
    attention_rank(row.host_indicator).hash(&mut h);
    row.working_since_ms.hash(&mut h);
    row.last_activity_ms.hash(&mut h);
    row.time_label.hash(&mut h);
    row.created_at_ms.hash(&mut h);
    row.unseen.hash(&mut h);
    row.archived.hash(&mut h);
    row.pinned.hash(&mut h);
    row.section_id.hash(&mut h);
    if let Some(pr) = &row.pull_request {
        pr.number.hash(&mut h);
        pr.url.hash(&mut h);
        pr.title.hash(&mut h);
        (pr.state as u8).hash(&mut h);
    }
    row.send_state.hash(&mut h);
    row.parent_chat_id.hash(&mut h);
    row.room_gen.hash(&mut h);
    row.sleep_until_ms.hash(&mut h);
    row.woke_at_ms.hash(&mut h);
    row.waits_on_process.hash(&mut h);
    row.delegated.hash(&mut h);
    row.waiting_on.hash(&mut h);
    row.waiting_since_ms.hash(&mut h);
    row.child_asks.hash(&mut h);
    h.finish()
}

struct RowContext<'a> {
    all_spaces: &'a [Space],
    spaces: HashMap<&'a str, &'a Space>,
    devices: HashMap<&'a str, &'a Device>,
    sessions: HashMap<&'a str, &'a Session>,
    pinned: HashSet<&'a str>,
    section_of: HashMap<&'a str, &'a str>,
    asking_under: HashSet<&'a str>,
}

fn waiting_line(on: &zeron_proto::WaitingOn, chat: &Chat, rc: &RowContext<'_>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if on.kind == WaitingKind::SubagentChat {
        parts.extend(on.harness.map(|h| catalog::harness_label(h.as_str())));
        parts.extend(
            on.device_id
                .as_deref()
                .filter(|device| *device != chat.device_id)
                .and_then(|device| rc.devices.get(device))
                .and_then(|device| device_display_name(device)),
        );
    }
    parts.push(zeron_proto::view::single_line(&on.label));
    parts.join(" · ")
}

fn build_row(chat: &Chat, rc: &RowContext<'_>, cx: &DeriveContext<'_>) -> Arc<SessionRow> {
    let now_ms = cx.now.timestamp_millis();
    let session = rc.sessions.get(chat.id.as_str()).copied();
    let send_state = cx.send_states.get(&chat.id).copied();
    let host_indicator = zeron_proto::view::native_display_status(chat, session, cx.now);
    let child_asks = rc.asking_under.contains(chat.id.as_str());
    let own = display_status(chat, session, cx.now);
    let indicator = match own {
        ChatIndicator::Waiting | ChatIndicator::Completed | ChatIndicator::Idle if child_asks => {
            ChatIndicator::AwaitingInput
        }
        own => own,
    };
    let (sleep_until_ms, woke_at_ms) = match chat.sleep_state(cx.now) {
        SleepState::Awake => (None, None),
        SleepState::Asleep { until } => (Some(until.timestamp_millis()), None),
        SleepState::Woke { at } => (None, Some(at.timestamp_millis())),
    };
    let waits_on_process = indicator == ChatIndicator::Waiting
        && zeron_proto::view::waiting(session, cx.now)
            .is_some_and(|w| w.on.iter().any(|on| on.kind == WaitingKind::Process));
    let waiting = session.filter(|_| own == ChatIndicator::Waiting);
    let waiting_on = waiting
        .and_then(|s| zeron_proto::view::waiting(Some(s), cx.now))
        .map(|w| w.on.iter().map(|on| waiting_line(on, chat, rc)).collect())
        .unwrap_or_default();
    let waiting_since_ms = waiting
        .and_then(|s| s.waiting.as_ref().map(|w| w.since).or(s.started_at))
        .map(|since| since.timestamp_millis());
    let working_since_ms = match host_indicator {
        ChatIndicator::Working | ChatIndicator::AwaitingInput => session
            .and_then(|s| s.started_at)
            .map(|t| t.timestamp_millis()),
        _ => None,
    };
    let project = chat
        .space_id
        .as_deref()
        .and_then(|id| rc.spaces.get(id))
        .map(|space| ProjectRef {
            id: space.id.clone(),
            name: space.display_name().to_owned(),
            color_index: project_color_index(&representative_space(rc.all_spaces, space).path),
        });
    let device = rc.devices.get(chat.device_id.as_str());
    let config = chat.config.as_ref();
    let harness = config.and_then(|c| {
        serde_json::to_value(c.harness)
            .ok()?
            .as_str()
            .map(str::to_owned)
    });
    let model = config.and_then(|c| c.model.clone());
    let reasoning = config.and_then(|c| c.reasoning_wire());
    let title = chat
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let mut row = SessionRow {
        id: chat.id.clone(),
        revision: 0,
        title: title.unwrap_or("New session").to_owned(),
        has_title: title.is_some(),
        preview: chat
            .last_message_preview
            .as_deref()
            .map(zeron_proto::view::single_line)
            .filter(|p| !p.is_empty()),
        project,
        device_id: chat.device_id.clone(),
        device_name: if is_cloud_device(&chat.device_id) {
            Some(CLOUD_NAME.to_owned())
        } else {
            device.and_then(|d| device_display_name(d))
        },
        device_online: is_cloud_device(&chat.device_id)
            || device_online(&chat.device_id, cx.presence, cx.self_device_id, now_ms),
        is_cloud: is_cloud_device(&chat.device_id),
        harness_label: harness.as_deref().map(catalog::harness_label),
        model_label: match (harness.as_deref(), model.as_deref()) {
            (Some(h), Some(m)) => Some(catalog::model_label(h, m)),
            (None, Some(m)) => Some(m.to_owned()),
            _ => None,
        },
        harness,
        model,
        reasoning,
        branch: chat
            .source_context
            .as_ref()
            .map(|s| s.branch.clone())
            .or_else(|| chat.branch.clone())
            .filter(|b| !b.trim().is_empty()),
        cwd: chat.cwd.clone(),
        indicator,
        host_indicator,
        working_since_ms,
        last_activity_ms: sort_key(chat).timestamp_millis(),
        time_label: relative_time_label(sort_key(chat).timestamp_millis(), now_ms),
        created_at_ms: chat.created_at.timestamp_millis(),
        unseen: zeron_proto::view::has_unseen_activity(chat, session),
        archived: chat.archived,
        pinned: rc.pinned.contains(chat.id.as_str()),
        section_id: rc.section_of.get(chat.id.as_str()).map(|s| (*s).to_owned()),
        pull_request: change_request_for_chat(chat, cx.change_requests).cloned(),
        send_state,
        parent_chat_id: chat.parent_chat_id.clone(),
        delegated: chat.child_kind == Some(zeron_proto::ChildKind::Subagent),
        waiting_on,
        waiting_since_ms,
        child_asks,
        room_gen: chat.room_gen.unwrap_or(1),
        sleep_until_ms,
        woke_at_ms,
        waits_on_process,
    };
    row.revision = hash_row(&row);
    if let Some(previous) = cx.previous.and_then(|p| p.sessions.get(&chat.id))
        && previous.revision == row.revision
        && **previous == row
    {
        return previous.clone();
    }
    Arc::new(row)
}

pub(crate) fn derive(
    state: &WorkspaceState,
    prefs: Option<&SidebarPreferences>,
    cx: &DeriveContext<'_>,
) -> WorkspaceSnapshot {
    let now_ms = cx.now.timestamp_millis();
    let pinned_order: &[String] = prefs.map_or(&[], |p| p.pinned_session_ids.as_slice());
    let sections: &[zeron_proto::SidebarSection] = prefs.map_or(&[], |p| p.sections.as_slice());
    let mut section_of: HashMap<&str, &str> = HashMap::new();
    for section in sections {
        for id in &section.session_ids {
            section_of.entry(id.as_str()).or_insert(section.id.as_str());
        }
    }
    let rc = RowContext {
        all_spaces: &state.spaces,
        spaces: state.spaces.iter().map(|s| (s.id.as_str(), s)).collect(),
        devices: state.devices.iter().map(|d| (d.id.as_str(), d)).collect(),
        sessions: state
            .sessions
            .iter()
            .map(|s| (s.chat_id.as_str(), s))
            .collect(),
        pinned: pinned_order.iter().map(String::as_str).collect(),
        section_of,
        asking_under: HashSet::new(),
    };
    let rc = RowContext {
        asking_under: state
            .chats
            .iter()
            .filter(|c| c.child_kind == Some(zeron_proto::ChildKind::Subagent) && !c.archived)
            .filter(|c| {
                let session = rc.sessions.get(c.id.as_str()).copied();
                zeron_proto::view::native_display_status(c, session, cx.now) == ChatIndicator::AwaitingInput
            })
            .filter_map(|c| c.parent_chat_id.as_deref())
            .collect(),
        ..rc
    };

    let rows: HashMap<String, Arc<SessionRow>> = state
        .chats
        .iter()
        .map(|chat| (chat.id.clone(), build_row(chat, &rc, cx)))
        .collect();

    let mut active: Vec<&Chat> = state
        .chats
        .iter()
        .filter(|c| !c.archived && c.is_top_level())
        .filter(|c| {
            c.space_id
                .as_deref()
                .is_none_or(|id| rc.spaces.contains_key(id))
        })
        .collect();
    sort_recency(&mut active);
    let row = |chat: &Chat| rows[&chat.id].clone();

    let active_ids: HashSet<&str> = active.iter().map(|c| c.id.as_str()).collect();
    let mut seen: HashSet<&str> = HashSet::new();
    let pinned: Vec<Arc<SessionRow>> = pinned_order
        .iter()
        .filter(|id| active_ids.contains(id.as_str()) && seen.insert(id.as_str()))
        .map(|id| rows[id].clone())
        .collect();
    let section_views: Vec<SectionView> = sections
        .iter()
        .map(|section| SectionView {
            id: section.id.clone(),
            name: section.name.clone(),
            collapsed: section.collapsed,
            sessions: section
                .session_ids
                .iter()
                .filter(|id| active_ids.contains(id.as_str()) && !rc.pinned.contains(id.as_str()))
                .filter(|id| rc.section_of.get(id.as_str()) == Some(&section.id.as_str()))
                .filter(|id| seen.insert(id.as_str()))
                .map(|id| rows[id].clone())
                .collect(),
        })
        .collect();
    let recent: Vec<Arc<SessionRow>> = active
        .iter()
        .filter(|c| {
            !rc.pinned.contains(c.id.as_str()) && !rc.section_of.contains_key(c.id.as_str())
        })
        .map(|c| row(c))
        .collect();

    let mut spaces: Vec<&Space> = state.spaces.iter().collect();
    spaces.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    let projects: Vec<ProjectView> = spaces
        .iter()
        .map(|space| {
            let sessions: Vec<Arc<SessionRow>> = active
                .iter()
                .filter(|c| c.space_id.as_deref() == Some(space.id.as_str()))
                .map(|c| row(c))
                .collect();
            let indicator = sessions
                .iter()
                .map(|r| r.indicator)
                .min_by_key(|i| attention_rank(*i))
                .unwrap_or(ChatIndicator::Idle);
            let representative = representative_space(&state.spaces, space);
            ProjectView {
                id: space.id.clone(),
                name: space.display_name().to_owned(),
                path: space.path.clone(),
                color_index: project_color_index(&representative.path),
                device_id: space.device_id.clone(),
                device_name: if is_cloud_device(&space.device_id) {
                    Some(CLOUD_NAME.to_owned())
                } else {
                    rc.devices
                        .get(space.device_id.as_str())
                        .and_then(|d| device_display_name(d))
                },
                device_online: is_cloud_device(&space.device_id)
                    || device_online(&space.device_id, cx.presence, cx.self_device_id, now_ms),
                is_cloud: is_cloud_device(&space.device_id),
                github_repo: space.github_repo.clone(),
                git_detected: space.git_detected,
                created_at_ms: space.created_at.timestamp_millis(),
                group_key: project_key(space),
                group_name: representative.display_name().to_owned(),
                indicator,
                unseen_count: sessions.iter().filter(|r| r.unseen).count() as u32,
                sessions,
            }
        })
        .collect();
    let projectless: Vec<Arc<SessionRow>> = active
        .iter()
        .filter(|c| c.space_id.is_none())
        .map(|c| row(c))
        .collect();

    let mut pull_requests = PullRequestGroups::default();
    for chat in &active {
        let row = row(chat);
        match row.pull_request.as_ref().map(|pr| pr.state) {
            Some(ChangeRequestState::Open) => pull_requests.open.push(row),
            Some(ChangeRequestState::Merged) => pull_requests.merged.push(row),
            Some(ChangeRequestState::Closed) => pull_requests.closed.push(row),
            None => {}
        }
    }

    let mut archived_chats: Vec<&Chat> = state
        .chats
        .iter()
        .filter(|c| c.archived && c.is_top_level())
        .collect();
    sort_recency(&mut archived_chats);
    let archived: Vec<Arc<SessionRow>> = archived_chats.iter().map(|c| row(c)).collect();

    let mut children: HashMap<String, Vec<Arc<SessionRow>>> = HashMap::new();
    let mut child_chats: Vec<&Chat> = state
        .chats
        .iter()
        .filter(|c| c.parent_chat_id.is_some())
        .collect();
    sort_recency(&mut child_chats);
    for chat in child_chats {
        if let Some(parent) = &chat.parent_chat_id {
            children.entry(parent.clone()).or_default().push(row(chat));
        }
    }

    let (cloud_machines, mut devices): (Vec<DeviceView>, Vec<DeviceView>) = state
        .devices
        .iter()
        .map(|device| DeviceView {
            id: device.id.clone(),
            name: device_display_name(device).unwrap_or_else(|| "Unknown device".to_owned()),
            platform: device.platform.clone(),
            online: device_online(&device.id, cx.presence, cx.self_device_id, now_ms),
            last_seen_ms: cx
                .presence
                .get(&device.id)
                .copied()
                .or_else(|| device.last_seen_at.map(|t| t.timestamp_millis())),
            version: device.version.clone(),
            capabilities: device.capabilities.clone(),
            is_execution_host: is_execution_host(device),
            is_self: device.id == cx.self_device_id,
            session_count: active.iter().filter(|c| c.device_id == device.id).count() as u32,
        })
        .partition(|device| {
            device
                .capabilities
                .iter()
                .any(|c| c == zeron_proto::CLOUD_SESSION_CAPABILITY)
        });
    devices.sort_by(|a, b| {
        b.is_execution_host
            .cmp(&a.is_execution_host)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut snapshot = WorkspaceSnapshot {
        revision: 0,
        computed_at_ms: now_ms,
        pins_ready: prefs.is_some(),
        synced: cx.synced,
        front: FrontPage {
            pinned,
            sections: section_views,
            recent,
        },
        projects,
        projectless,
        pull_requests,
        archived,
        devices,
        cloud_machines,
        sessions: rows,
        children,
        content_hash: 0,
    };
    snapshot.content_hash = snapshot_hash(&snapshot);
    snapshot
}

fn snapshot_hash(s: &WorkspaceSnapshot) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let ids = |h: &mut std::collections::hash_map::DefaultHasher, rows: &[Arc<SessionRow>]| {
        rows.len().hash(h);
        for row in rows {
            row.revision.hash(h);
        }
    };
    s.pins_ready.hash(&mut h);
    s.synced.hash(&mut h);
    ids(&mut h, &s.front.pinned);
    for section in &s.front.sections {
        section.id.hash(&mut h);
        section.name.hash(&mut h);
        section.collapsed.hash(&mut h);
        ids(&mut h, &section.sessions);
    }
    ids(&mut h, &s.front.recent);
    for project in &s.projects {
        project.id.hash(&mut h);
        project.name.hash(&mut h);
        project.path.hash(&mut h);
        project.color_index.hash(&mut h);
        project.group_key.hash(&mut h);
        project.group_name.hash(&mut h);
        project.device_name.hash(&mut h);
        project.device_online.hash(&mut h);
        project.is_cloud.hash(&mut h);
        project.github_repo.hash(&mut h);
        project.git_detected.hash(&mut h);
        ids(&mut h, &project.sessions);
    }
    ids(&mut h, &s.projectless);
    ids(&mut h, &s.archived);
    for device in s.devices.iter().chain(&s.cloud_machines) {
        device.hash(&mut h);
    }
    let mut all: Vec<(&String, u64)> = s.sessions.iter().map(|(k, v)| (k, v.revision)).collect();
    all.sort();
    all.hash(&mut h);
    h.finish()
}

impl Hash for DeviceView {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.id.hash(h);
        self.name.hash(h);
        self.platform.hash(h);
        self.online.hash(h);
        self.version.hash(h);
        self.capabilities.hash(h);
        self.is_execution_host.hash(h);
        self.session_count.hash(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_labels() {
        let now = 10 * 86_400_000;
        assert_eq!(relative_time_label(now - 59_000, now), "now");
        assert_eq!(relative_time_label(now + 5_000, now), "now");
        assert_eq!(relative_time_label(now - 34 * 60_000, now), "34m");
        assert_eq!(relative_time_label(now - 4 * 3_600_000 - 1, now), "4h");
        assert_eq!(relative_time_label(now - 2 * 86_400_000, now), "2d");
    }

    #[test]
    fn cloud_projects_and_sessions_read_as_cloud_and_its_machines_arent_devices() {
        let state: WorkspaceState = serde_json::from_value(serde_json::json!({
            "devices": [
                {"id": "mac", "name": "Studio", "platform": "macos", "lastSeenAt": null},
                {"id": "cloud-s1", "name": "Cloud session", "platform": "linux",
                 "lastSeenAt": null, "capabilities": ["cloud-session"]}
            ],
            "spaces": [
                {"id": "web", "deviceId": "cloud-acct", "path": "/home/user/web",
                 "githubRepo": "acme/web", "gitDetected": true,
                 "createdAt": "2026-10-19T12:00:00Z"}
            ],
            "chats": [
                {"id": "c", "deviceId": "cloud-s1", "spaceId": "web", "archived": false,
                 "createdAt": "2026-10-19T12:00:00Z"}
            ],
            "sessions": []
        }))
        .unwrap();
        let presence = HashMap::new();
        let snapshot = derive(
            &state,
            None,
            &DeriveContext {
                self_device_id: "phone",
                now: Utc::now(),
                presence: &presence,
                change_requests: &[],
                send_states: &HashMap::new(),
                synced: true,
                previous: None,
            },
        );
        let project = &snapshot.projects[0];
        assert!(project.is_cloud && project.device_online);
        assert_eq!(project.device_name.as_deref(), Some("Cloud"));
        let row = &project.sessions[0];
        assert!(
            row.is_cloud && row.device_online,
            "a send wakes the machine"
        );
        assert_eq!(row.device_name.as_deref(), Some("Cloud"));
        let devices: Vec<&str> = snapshot.devices.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(devices, ["mac"]);
        let machine = snapshot.device("cloud-s1").expect("a Cloud machine is still found by id");
        assert_eq!(machine.capabilities, ["cloud-session"]);
    }

    #[test]
    fn rows_show_the_chats_own_model_and_level_even_ones_this_build_does_not_know() {
        let now = chrono::Utc::now();
        let chat = |id: &str, reasoning: &str| -> zeron_proto::Chat {
            serde_json::from_value(serde_json::json!({
                "id": id, "deviceId": "mac", "title": id, "archived": false, "createdAt": now,
                "config": { "harness": "codex", "model": "gpt-6.3-astra", "reasoning": reasoning, "sandbox": "workspace-write" },
            }))
            .unwrap()
        };
        let state = WorkspaceState {
            chats: vec![
                chat("persistent", "persistent"),
                chat("future", "hyperfocus"),
            ],
            devices: Vec::new(),
            sessions: Vec::new(),
            spaces: Vec::new(),
        };
        let snapshot = super::derive(
            &state,
            None,
            &DeriveContext {
                self_device_id: "phone",
                now,
                presence: &HashMap::new(),
                change_requests: &[],
                send_states: &HashMap::new(),
                synced: true,
                previous: None,
            },
        );
        for (id, level) in [("persistent", "persistent"), ("future", "hyperfocus")] {
            let row = snapshot.session(id).unwrap();
            assert_eq!(row.harness.as_deref(), Some("codex"), "{id}");
            assert_eq!(row.model.as_deref(), Some("gpt-6.3-astra"), "{id}");
            assert_eq!(row.reasoning.as_deref(), Some(level), "{id}");
        }
        assert_eq!(crate::catalog::reasoning_label("hyperfocus"), "Hyperfocus");

        let nova: zeron_proto::Chat = serde_json::from_value(serde_json::json!({
            "id": "nova", "deviceId": "mac", "title": "nova", "archived": false, "createdAt": now,
            "config": { "harness": "nova-code", "model": "nova-2", "reasoning": "high", "sandbox": "network-jail" },
        }))
        .unwrap();
        let state = WorkspaceState {
            chats: vec![nova],
            devices: Vec::new(),
            sessions: Vec::new(),
            spaces: Vec::new(),
        };
        let snapshot = super::derive(
            &state,
            None,
            &DeriveContext {
                self_device_id: "phone",
                now,
                presence: &HashMap::new(),
                change_requests: &[],
                send_states: &HashMap::new(),
                synced: true,
                previous: None,
            },
        );
        let row = snapshot.session("nova").unwrap();
        assert_eq!(row.harness.as_deref(), Some("nova-code"));
        assert_eq!(row.harness_label.as_deref(), Some("nova-code"));
        assert_eq!(row.model.as_deref(), Some("nova-2"));
        assert_eq!(row.reasoning.as_deref(), Some("high"));
    }

    #[test]
    fn delegated_chats_join_the_spawns_with_where_and_what_they_run_on() {
        use crate::subagents::{SubagentOrigin, SubagentState, all_subagents};
        use zeron_proto::{ChildKind, Session, SessionStatus, SessionWaiting, WaitingKind, WaitingOn};
        let now = chrono::Utc::now();
        let chat = |id: &str, device: &str, parent: Option<&str>, kind: Option<ChildKind>| -> zeron_proto::Chat {
            serde_json::from_value(serde_json::json!({
                "id": id, "deviceId": device, "title": id, "archived": false,
                "parentChatId": parent, "childKind": kind, "createdAt": now,
                "config": { "harness": "codex", "model": "gpt-5", "reasoning": null, "sandbox": "workspace-write" },
            }))
            .unwrap()
        };
        let session = |id: &str, device: &str, status: SessionStatus, waiting| Session {
            last_turn_outcome: None,
            terminal_activity: None,
            last_completed_turn: None,
            chat_id: id.into(),
            device_id: device.into(),
            status,
            started_at: Some(now),
            updated_at: now,
            running_subagents: 0,
            background_tasks: Vec::new(),
            waiting,
            blocked_on_wait: false,
            live: Default::default(),
        };
        let device = |id: &str, name: &str| -> zeron_proto::Device {
            serde_json::from_value(serde_json::json!({ "id": id, "name": name, "platform": "macos" })).unwrap()
        };
        let mut waits_on = WaitingOn::runtime("t1", WaitingKind::SubagentChat, "Fix the parser");
        waits_on.device_id = Some("mini".into());
        waits_on.harness = Some(zeron_proto::HarnessId::Codex);
        let state = WorkspaceState {
            chats: vec![
                chat("parent", "mac", None, None),
                chat("work", "mini", Some("parent"), Some(ChildKind::Subagent)),
                chat("side", "mac", Some("parent"), Some(ChildKind::Side)),
            ],
            devices: vec![device("mac", "MacBook"), device("mini", "Mac mini")],
            sessions: vec![
                session(
                    "parent",
                    "mac",
                    SessionStatus::Idle,
                    Some(SessionWaiting { since: now, on: vec![waits_on] }),
                ),
                session("work", "mini", SessionStatus::Working, None),
            ],
            spaces: Vec::new(),
        };
        let derive = |state: &WorkspaceState| {
            super::derive(
                state,
                None,
                &DeriveContext {
                    self_device_id: "phone",
                    now,
                    presence: &HashMap::new(),
                    change_requests: &[],
                    send_states: &HashMap::new(),
                    synced: true,
                    previous: None,
                },
            )
        };
        let snapshot = derive(&state);
        let row = snapshot.session("parent").unwrap();
        assert_eq!(row.indicator, ChatIndicator::Waiting);
        assert_eq!(row.waiting_on, ["Codex · Mac mini · Fix the parser"]);
        let listed = all_subagents(&[], "parent", &snapshot);
        assert_eq!(listed.len(), 1, "the person's side chat isn't one");
        assert_eq!(listed[0].state, SubagentState::Running);
        assert_eq!(
            listed[0].origin,
            SubagentOrigin::Delegated {
                chat_id: "work".into(),
                device_id: "mini".into(),
                device_name: Some("Mac mini".into()),
                harness: Some("codex".into()),
                asks: false,
            }
        );
        let mut state = state;
        state.sessions[1].status = SessionStatus::AwaitingInput;
        let snapshot = derive(&state);
        assert_eq!(snapshot.session("parent").unwrap().indicator, ChatIndicator::AwaitingInput);
        state.sessions[0].status = SessionStatus::Working;
        state.sessions[0].waiting = None;
        let snapshot = derive(&state);
        assert_eq!(snapshot.session("parent").unwrap().indicator, ChatIndicator::Working);
        state.sessions[0].blocked_on_wait = true;
        state.sessions[1].status = SessionStatus::Working;
        let snapshot = derive(&state);
        let row = snapshot.session("parent").unwrap();
        assert_eq!(row.indicator, ChatIndicator::Waiting);
        assert!(row.waiting_on.is_empty() && row.waiting_since_ms.is_some());
    }
}
