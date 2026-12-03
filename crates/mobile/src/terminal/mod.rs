mod color;
mod keys;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

pub use keys::{KeyModifiers, TerminalKey};
use zeron_client as zc;
use zeron_term::emulator::{CellColor, CellSnapshot, CursorShape, Emulator, SelectionType, Side};
use zeron_term::predict::Predictor;

use crate::client_ffi::{CoreClient, CoreError, CoreResult};

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TerminalRef {
    pub id: String,
    pub device_id: String,
    pub cwd: String,
    pub shell: String,
    pub host_replies: bool,
}

impl From<zc::TerminalInfo> for TerminalRef {
    fn from(i: zc::TerminalInfo) -> Self {
        Self {
            id: i.id,
            device_id: i.device_id,
            cwd: i.cwd,
            shell: i.shell,
            host_replies: i.host_replies,
        }
    }
}

impl From<TerminalRef> for zc::TerminalInfo {
    fn from(r: TerminalRef) -> Self {
        Self {
            id: r.id,
            device_id: r.device_id,
            cwd: r.cwd,
            shell: r.shell,
            host_replies: r.host_replies,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum TerminalPhase {
    Connecting,
    Live,
    Reconnecting {
        retry_in_ms: u64,
    },
    Exited {
        code: i32,
        signal: Option<String>,
    },
    Gone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TerminalCursorShape {
    Block,
    Beam,
    Underline,
    HollowBlock,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TerminalCursor {
    pub row: u16,
    pub col: u16,
    pub shape: TerminalCursorShape,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TerminalRun {
    pub col: u16,
    pub cells: u16,
    pub text: String,
    pub fg: u32,
    pub bg: u32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub wide: bool,
    pub selected: bool,
    pub predicted: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TerminalLine {
    pub runs: Vec<TerminalRun>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TerminalFrame {
    pub revision: u64,
    pub cols: u16,
    pub rows: u16,
    pub lines: Vec<TerminalLine>,
    pub above: Option<TerminalLine>,
    pub scroll_frac: f32,
    pub cursor: Option<TerminalCursor>,
    pub cursor_blinks: bool,
    pub display_offset: u32,
    pub history: u32,
    pub title: Option<String>,
    pub alt_screen: bool,
    pub mouse: bool,
    pub phase: TerminalPhase,
    pub direct: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TerminalSelection {
    pub text: String,
    pub start_row: u16,
    pub start_col: u16,
    pub end_row: u16,
    pub end_col: u16,
}

#[uniffi::export(with_foreign)]
pub trait TerminalListener: Send + Sync {
    fn changed(&self);
    fn bell(&self);
}

struct State {
    emu: Emulator,
    predictor: Predictor,
    phase: TerminalPhase,
    direct: bool,
    scroll_frac: f32,
    wheel_remainder: f32,
    expiry: u64,
}

impl State {
    fn predicting(&self) -> bool {
        !self.emu.alt_screen() && self.emu.display_offset() == 0 && self.emu.cursor().is_some()
    }
}

#[derive(uniffi::Object)]
pub struct TerminalSession {
    info: TerminalRef,
    state: Arc<Mutex<State>>,
    link: Mutex<Option<zc::TerminalLink>>,
    listener: Arc<dyn TerminalListener>,
    revision: Arc<AtomicU64>,
    dark: AtomicBool,
}

struct Sink {
    state: Weak<Mutex<State>>,
    listener: Arc<dyn TerminalListener>,
    revision: Arc<AtomicU64>,
    replies: Mutex<Option<zc::TerminalReplies>>,
}

fn lock(state: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl zc::TerminalSink for Sink {
    fn update(&self, update: zc::TerminalUpdate) {
        let Some(state) = self.state.upgrade() else {
            return;
        };
        let mut bell = false;
        let mut sync_deadline = None;
        {
            let mut s = lock(&state);
            match update {
                zc::TerminalUpdate::Connected => s.phase = TerminalPhase::Live,
                zc::TerminalUpdate::Path(path) => s.direct = path == zc::TerminalPath::Direct,
                zc::TerminalUpdate::Output(bytes) => {
                    let answers = s.emu.feed(&bytes);
                    let State { emu, predictor, .. } = &mut *s;
                    predictor.output(emu, Instant::now());
                    bell = s.emu.take_bell();
                    sync_deadline = s.emu.sync_deadline();
                    s.phase = TerminalPhase::Live;
                    if !answers.is_empty()
                        && let Some(replies) = self
                            .replies
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .as_ref()
                    {
                        replies.write(answers);
                    }
                }
                zc::TerminalUpdate::Exited { code, signal } => {
                    s.predictor.reset();
                    s.phase = TerminalPhase::Exited { code, signal };
                }
                zc::TerminalUpdate::Reconnecting { retry_in_ms } => {
                    s.phase = TerminalPhase::Reconnecting { retry_in_ms }
                }
                zc::TerminalUpdate::Gone => s.phase = TerminalPhase::Gone,
            }
        }
        if bell {
            self.listener.bell();
        }
        if let Some(deadline) = sync_deadline {
            let (state, listener, revision) = (
                self.state.clone(),
                self.listener.clone(),
                self.revision.clone(),
            );
            zc::runtime::shared().spawn(async move {
                tokio::time::sleep_until(deadline.into()).await;
                let Some(state) = state.upgrade() else { return };
                let mut s = lock(&state);
                if s.emu.sync_deadline().is_some_and(|d| d <= Instant::now()) {
                    let _ = s.emu.finish_sync();
                    drop(s);
                    revision.fetch_add(1, Ordering::AcqRel);
                    listener.changed();
                }
            });
        }
        self.revision.fetch_add(1, Ordering::AcqRel);
        self.listener.changed();
    }
}

fn resolve_fg(cell: &CellSnapshot, fg: CellColor, bg: CellColor, dark: bool) -> u32 {
    let alpha = if cell.dim { 0xa0 } else { 0xff };
    let back = color::rgb(bg, dark).unwrap_or(if dark {
        color::BG_DARK
    } else {
        color::BG_LIGHT
    });
    match color::rgb(fg, dark) {
        None if !cell.dim && fg == CellColor::Foreground => 0,
        None => {
            let base = match fg {
                CellColor::Background => back,
                _ if dark => color::FG_DARK,
                _ => color::FG_LIGHT,
            };
            color::rgba(base, alpha)
        }
        Some(rgb) => color::rgba(
            color::ensure_contrast(rgb, back, color::MIN_CONTRAST),
            alpha,
        ),
    }
}

fn runs(cells: &[CellSnapshot], dark: bool) -> TerminalLine {
    let mut out: Vec<TerminalRun> = Vec::new();
    for (col, cell) in cells.iter().enumerate() {
        if cell.wide_spacer {
            continue;
        }
        let (fg, bg) = cell.display_colors();
        let run = TerminalRun {
            col: col as u16,
            cells: if cell.wide { 2 } else { 1 },
            text: if cell.ch == '\0' {
                " ".into()
            } else {
                cell.ch.to_string()
            },
            fg: resolve_fg(cell, fg, bg, dark),
            bg: color::rgb(bg, dark).map_or(0, |rgb| color::rgba(rgb, 0xff)),
            bold: cell.bold,
            italic: cell.italic,
            underline: cell.underline,
            wide: cell.wide,
            selected: cell.selected,
            predicted: cell.predicted,
        };
        if let Some(last) = out.last_mut()
            && !run.wide
            && !last.wide
            && last.col + last.cells == run.col
            && (
                last.fg,
                last.bg,
                last.bold,
                last.italic,
                last.underline,
                last.selected,
                last.predicted,
            ) == (
                run.fg,
                run.bg,
                run.bold,
                run.italic,
                run.underline,
                run.selected,
                run.predicted,
            )
        {
            last.text.push_str(&run.text);
            last.cells += 1;
            continue;
        }
        out.push(run);
    }
    while out
        .last()
        .is_some_and(|r| r.bg == 0 && !r.selected && !r.underline && r.text.trim().is_empty())
    {
        out.pop();
    }
    TerminalLine { runs: out }
}

impl TerminalSession {
    fn start(
        client: &zc::Client,
        info: zc::TerminalInfo,
        cols: u16,
        rows: u16,
        listener: Arc<dyn TerminalListener>,
    ) -> Arc<Self> {
        let state = Arc::new(Mutex::new(State {
            emu: Emulator::new(cols, rows),
            predictor: Predictor::default(),
            phase: TerminalPhase::Connecting,
            direct: false,
            scroll_frac: 0.0,
            wheel_remainder: 0.0,
            expiry: 0,
        }));
        let revision = Arc::new(AtomicU64::new(1));
        let sink = Arc::new(Sink {
            state: Arc::downgrade(&state),
            listener: listener.clone(),
            revision: revision.clone(),
            replies: Mutex::new(None),
        });
        let host_replies = info.host_replies;
        let link = client.attach_terminal(info.clone(), 0, sink.clone());
        if !host_replies {
            *sink
                .replies
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(link.replies());
        }
        Arc::new(Self {
            info: info.into(),
            state,
            link: Mutex::new(Some(link)),
            listener,
            revision,
            dark: AtomicBool::new(true),
        })
    }

    fn write(&self, bytes: Vec<u8>) {
        if let Some(link) = self
            .link
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            link.write(bytes);
        }
    }

    fn changed(&self) {
        self.revision.fetch_add(1, Ordering::AcqRel);
        self.listener.changed();
    }

    fn follow(s: &mut State) -> bool {
        let moved = s.emu.display_offset() > 0 || s.scroll_frac > 0.0;
        if moved {
            s.emu.scroll_to_bottom();
            s.scroll_frac = 0.0;
        }
        moved
    }

    fn schedule_expiry(&self, s: &mut State) {
        let Some(deadline) = s.predictor.next_deadline() else {
            return;
        };
        s.expiry += 1;
        let ticket = s.expiry;
        let (state, listener, revision) = (
            Arc::downgrade(&self.state),
            self.listener.clone(),
            self.revision.clone(),
        );
        zc::runtime::shared().spawn(async move {
            tokio::time::sleep_until(deadline.into()).await;
            let Some(state) = state.upgrade() else { return };
            let mut s = lock(&state);
            if s.expiry == ticket && s.predictor.expire(Instant::now()) {
                drop(s);
                revision.fetch_add(1, Ordering::AcqRel);
                listener.changed();
            }
        });
    }

    fn send(&self, bytes: Vec<u8>, s: &mut State) {
        s.predictor.sent(Instant::now());
        self.write(bytes);
    }
}

#[uniffi::export]
impl TerminalSession {
    pub fn info(&self) -> TerminalRef {
        self.info.clone()
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn set_dark(&self, dark: bool) {
        if self.dark.swap(dark, Ordering::AcqRel) != dark {
            self.changed();
        }
    }

    pub fn frame(&self) -> TerminalFrame {
        let dark = self.dark.load(Ordering::Acquire);
        let s = lock(&self.state);
        let mut lines = s.emu.lines();
        let mut cursor = s.emu.cursor();
        if s.emu.display_offset() == 0 {
            let (predicted, predicted_cursor) = s.predictor.overlay();
            for (row, col, ch) in predicted {
                if let Some(cell) = lines.get_mut(row).and_then(|line| line.get_mut(col)) {
                    cell.ch = ch;
                    cell.predicted = true;
                }
            }
            if predicted_cursor.is_some() && cursor.is_some() {
                cursor = predicted_cursor;
            }
        }
        let scroll_frac = if s.emu.alt_screen() || s.emu.display_offset() >= s.emu.history_lines() {
            0.0
        } else {
            s.scroll_frac.clamp(0.0, 1.0)
        };
        let (shape, blinks) = s.emu.cursor_style();
        TerminalFrame {
            revision: self.revision.load(Ordering::Acquire),
            cols: s.emu.cols() as u16,
            rows: s.emu.rows() as u16,
            lines: lines.iter().map(|cells| runs(cells, dark)).collect(),
            above: (scroll_frac > 0.0)
                .then(|| s.emu.line_above())
                .flatten()
                .map(|cells| runs(&cells, dark)),
            scroll_frac,
            cursor: cursor.map(|c| TerminalCursor {
                row: c.row as u16,
                col: c.col as u16,
                shape: match shape {
                    CursorShape::Block => TerminalCursorShape::Block,
                    CursorShape::Beam => TerminalCursorShape::Beam,
                    CursorShape::Underline => TerminalCursorShape::Underline,
                    CursorShape::HollowBlock => TerminalCursorShape::HollowBlock,
                },
            }),
            cursor_blinks: blinks,
            display_offset: s.emu.display_offset() as u32,
            history: s.emu.history_lines() as u32,
            title: s.emu.title().map(str::to_owned),
            alt_screen: s.emu.alt_screen(),
            mouse: s.emu.mouse_tracking().is_some(),
            phase: s.phase.clone(),
            direct: s.direct,
        }
    }

    pub fn title(&self) -> Option<String> {
        lock(&self.state).emu.title().map(str::to_owned)
    }

    pub fn is_direct(&self) -> bool {
        lock(&self.state).direct
    }

    pub fn phase(&self) -> TerminalPhase {
        lock(&self.state).phase.clone()
    }

    pub fn type_text(&self, text: String, modifiers: KeyModifiers) {
        let mut s = lock(&self.state);
        Self::follow(&mut s);
        let plain = !modifiers.ctrl && !modifiers.alt && !text.contains(['\n', '\r']);
        if plain && s.predicting() {
            let cursor = s.emu.live_cursor();
            let cols = s.emu.cols();
            s.predictor.typed(&text, cursor, cols, Instant::now());
        } else {
            s.predictor.interrupt();
        }
        self.send(keys::text_bytes(&text, modifiers), &mut s);
        self.schedule_expiry(&mut s);
        drop(s);
        self.changed();
    }

    pub fn press(&self, key: TerminalKey, modifiers: KeyModifiers) {
        let mut s = lock(&self.state);
        Self::follow(&mut s);
        if key == TerminalKey::Backspace && modifiers == KeyModifiers::default() {
            s.predictor.backspace();
        } else {
            s.predictor.interrupt();
        }
        let bytes = keys::key_bytes(key, modifiers, s.emu.app_cursor_mode());
        self.send(bytes, &mut s);
        drop(s);
        self.changed();
    }

    pub fn paste(&self, text: String) {
        let mut s = lock(&self.state);
        Self::follow(&mut s);
        s.predictor.interrupt();
        let bytes = keys::paste_bytes(&text, s.emu.bracketed_paste_mode());
        self.send(bytes, &mut s);
        drop(s);
        self.changed();
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        {
            let mut s = lock(&self.state);
            if s.emu.cols() == cols as usize && s.emu.rows() == rows as usize {
                return;
            }
            s.emu.resize(cols, rows);
            s.predictor.reset();
        }
        if let Some(link) = self
            .link
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            link.resize(cols, rows);
        }
        self.changed();
    }

    pub fn scroll_to_position(&self, back: f32) {
        let mut s = lock(&self.state);
        if s.emu.alt_screen() {
            return;
        }
        let target = back.clamp(0.0, s.emu.history_lines() as f32);
        let whole = target.floor();
        let frac = target - whole;
        if s.emu.display_offset() == whole as usize && (s.scroll_frac - frac).abs() < 0.001 {
            return;
        }
        s.emu.scroll_to_offset(whole as usize);
        s.scroll_frac = frac;
        drop(s);
        self.changed();
    }

    pub fn wheel(&self, rows: f32, row: u16, col: u16) -> bool {
        let mut s = lock(&self.state);
        let reporting = s.emu.mouse_tracking().is_some();
        let arrows = s.emu.alt_screen() && s.emu.alternate_scroll();
        if !(reporting || arrows) {
            return false;
        }
        s.wheel_remainder += rows;
        let step = s.wheel_remainder.trunc() as i32;
        s.wheel_remainder -= step as f32;
        if step == 0 {
            return true;
        }
        let bytes = if reporting {
            let button = if step > 0 {
                keys::MOUSE_WHEEL_UP
            } else {
                keys::MOUSE_WHEEL_DOWN
            };
            let sgr = s.emu.sgr_mouse();
            (0..step.unsigned_abs().min(20))
                .filter_map(|_| keys::mouse_report(button, col as usize, row as usize, false, sgr))
                .flatten()
                .collect()
        } else {
            keys::wheel_arrows(step.clamp(-20, 20), s.emu.app_cursor_mode())
        };
        self.write(bytes);
        true
    }

    pub fn click(&self, row: u16, col: u16) -> bool {
        let s = lock(&self.state);
        if s.emu.mouse_tracking().is_none() {
            return false;
        }
        let sgr = s.emu.sgr_mouse();
        let mut bytes =
            keys::mouse_report(keys::MOUSE_LEFT, col as usize, row as usize, false, sgr)
                .unwrap_or_default();
        bytes.extend(
            keys::mouse_report(keys::MOUSE_LEFT, col as usize, row as usize, true, sgr)
                .unwrap_or_default(),
        );
        drop(s);
        self.write(bytes);
        true
    }

    pub fn set_focused(&self, focused: bool) {
        let s = lock(&self.state);
        if s.emu.focus_reporting() {
            drop(s);
            self.write(keys::focus_report(focused).to_vec());
        }
    }

    pub fn select(&self, row: u16, col: u16, word: bool) {
        let mut s = lock(&self.state);
        let point = s.emu.grid_point(row as usize, col as usize);
        let ty = if word {
            SelectionType::Semantic
        } else {
            SelectionType::Simple
        };
        s.emu.start_selection(ty, point, Side::Left);
        drop(s);
        self.changed();
    }

    pub fn extend_selection(&self, row: u16, col: u16) {
        let mut s = lock(&self.state);
        let point = s.emu.grid_point(row as usize, col as usize);
        s.emu.update_selection(point, Side::Right);
        drop(s);
        self.changed();
    }

    pub fn clear_selection(&self) {
        lock(&self.state).emu.clear_selection();
        self.changed();
    }

    pub fn selection(&self) -> Option<TerminalSelection> {
        let s = lock(&self.state);
        let text = s.emu.selection_text()?;
        let ((sr, sc), (er, ec)) = s.emu.selection_bounds()?;
        Some(TerminalSelection {
            text,
            start_row: sr as u16,
            start_col: sc as u16,
            end_row: er as u16,
            end_col: ec as u16,
        })
    }

    pub fn text(&self, all: bool) -> String {
        lock(&self.state).emu.text(all)
    }

    pub fn close(&self) {
        if let Some(link) = self
            .link
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            link.close();
        }
    }

    pub fn detach(&self) {
        self.link
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }
}

#[uniffi::export]
impl CoreClient {
    pub async fn open_terminal(
        &self,
        chat_id: String,
        cols: u16,
        rows: u16,
        listener: Arc<dyn TerminalListener>,
    ) -> CoreResult<Arc<TerminalSession>> {
        let client = self.client.clone();
        let opener = client.clone();
        let info =
            zc::runtime::run(async move { opener.open_terminal(&chat_id, cols, rows).await })
                .await
                .map_err(CoreError::from)?;
        Ok(TerminalSession::start(&client, info, cols, rows, listener))
    }

    pub fn attach_terminal(
        &self,
        terminal: TerminalRef,
        cols: u16,
        rows: u16,
        listener: Arc<dyn TerminalListener>,
    ) -> Arc<TerminalSession> {
        TerminalSession::start(&self.client, terminal.into(), cols, rows, listener)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_become_styled_runs() {
        let mut e = Emulator::new(40, 3);
        e.feed(b"\x1b[31mred\x1b[0m plain \x1b[1;44mbold\x1b[0m   ");
        let line = runs(&e.lines()[0], true);
        let texts: Vec<&str> = line.runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["red", " plain ", "bold"], "trailing blanks dropped");
        assert_eq!(line.runs[0].fg, 0xf87171ff);
        assert_eq!(line.runs[1].fg, 0, "default foreground is the platform's");
        assert!(line.runs[2].bold && line.runs[2].bg == 0x60a5faff && line.runs[2].col == 10);
    }

    #[test]
    fn wide_chars_and_predictions_split_runs() {
        let mut e = Emulator::new(10, 2);
        e.feed("a宽b".as_bytes());
        let mut cells = e.lines()[0].clone();
        cells[3].predicted = true;
        let line = runs(&cells, true);
        assert_eq!(line.runs[1].text, "宽");
        assert!(line.runs[1].wide && line.runs[1].cells == 2);
        assert!(line.runs[2].predicted && line.runs[2].col == 3);
    }
}
