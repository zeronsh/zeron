use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::{Rc, Weak},
};

use zgx::reactive::{Effect, Runtime, Signal};
use zgx_desktop::{AppMenu, AppMenuEntry, AppMenuError, MenuAccelerator, WindowFactory};
use zgx_script::{Command, DroppedShortcut, ScriptHost};

use crate::plugins::{self, preview::Preview};

pub trait Platform {
    fn set_menus(&self, menus: Vec<AppMenu>) -> Result<(), AppMenuError>;
    fn set_reserved_shortcuts(&self, keys: Vec<MenuAccelerator>) -> Result<(), AppMenuError>;
}

impl Platform for WindowFactory {
    fn set_menus(&self, menus: Vec<AppMenu>) -> Result<(), AppMenuError> {
        WindowFactory::set_menus(self, menus)
    }
    fn set_reserved_shortcuts(&self, keys: Vec<MenuAccelerator>) -> Result<(), AppMenuError> {
        WindowFactory::set_reserved_shortcuts(self, keys)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Bar,
    Sheet,
}

pub const HOST_COMMANDS: &str = "zeron.";

pub const DEFAULT_INTERFACE_KEY: &str = "cmd+alt+shift+home";

const USE_ZERON_TITLE: &str = "Use Zeron v3";

pub fn is_plugins(command: &Command) -> bool {
    command.id.contains('/')
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dropped {
    pub plugin: String,
    pub key: String,
    pub title: String,
    pub why: Why,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    Zerons(String),
    Plugins(String),
    NoKey,
    NoModifier,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    pub menus: Vec<AppMenu>,
    pub own: Vec<AppMenu>,
    pub reserved: Vec<MenuAccelerator>,
    pub dropped: Vec<Dropped>,
}

impl Bar {
    pub fn of(commands: &[Command], reserved: &[String], dropped: &[DroppedShortcut], preview: Option<&Preview>) -> Bar {
        let mut menus = Menus::new();
        for (at, command) in commands.iter().enumerate().filter(|(_, c)| !is_plugins(c)) {
            menus.add(at, command);
        }
        let own = menus.clone().finish(preview);
        for (at, command) in commands.iter().enumerate().filter(|(_, c)| is_plugins(c)) {
            menus.add(at, command);
        }
        let find = |id: &str| commands.iter().position(|c| c.id == id);
        for d in dropped.iter().filter(|d| !d.script.is_empty()) {
            let why = match d.holder.split_once('/') {
                _ if d.holder.is_empty() => Why::NoModifier,
                Some((plugin, _)) => Why::Plugins(plugin.to_string()),
                None => Why::Zerons(find(&d.holder).map_or_else(|| d.holder.clone(), |at| commands[at].title.clone())),
            };
            let at = find(&d.command).unwrap_or(usize::MAX);
            let title = commands.get(at).map(|c| c.title.clone()).unwrap_or_default();
            menus.dropped.push((at, Dropped { plugin: d.script.clone(), key: d.key.clone(), title, why }));
        }
        let mut reserved: Vec<MenuAccelerator> = reserved
            .iter()
            .filter_map(|key| accelerator(key))
            .filter(|key| menus.keys.get(&key.label()).is_some_and(|holder| !holder.contains('/')))
            .collect();
        if let Some(key) = accelerator(DEFAULT_INTERFACE_KEY)
            && !reserved.contains(&key)
        {
            reserved.push(key);
        }
        let mut dropped = std::mem::take(&mut menus.dropped);
        dropped.sort_by_key(|(at, _)| *at);
        let dropped = dropped.into_iter().map(|(_, d)| d).collect();
        Bar { menus: menus.finish(preview), own, reserved, dropped }
    }

    fn host_only(preview: Option<&Preview>) -> Vec<AppMenu> {
        Menus::new().finish(preview)
    }
}

#[derive(Clone, Default)]
struct Menus {
    menus: Vec<AppMenu>,
    ids: HashSet<String>,
    keys: HashMap<String, String>,
    dropped: Vec<(usize, Dropped)>,
}

impl Menus {
    fn new() -> Self {
        let mut menus = Menus::default();
        if let Some(key) = accelerator(DEFAULT_INTERFACE_KEY) {
            menus.keys.insert(key.label(), plugins::USE_ZERON_TEMPLATE.to_string());
        }
        menus
    }

    fn add(&mut self, at: usize, command: &Command) {
        let menu = clean(&command.menu);
        let menu = if menu.is_empty() { "File".to_string() } else { menu };
        if command.separator {
            if let Some(m) = self.menus.iter_mut().find(|m| m.label == menu)
                && m.entries.last().is_some_and(|e| *e != AppMenuEntry::Separator)
            {
                m.entries.push(AppMenuEntry::Separator);
            }
            return;
        }
        let title = clean(&command.title);
        if command.id.is_empty() || command.id.contains('\0') || title.is_empty() {
            eprintln!("zeron-zgx: menus: `{}` has no id or title a menu can show; left out", command.id);
            return;
        }
        if command.id.starts_with(HOST_COMMANDS) {
            eprintln!("zeron-zgx: menus: {} is the host's; the script's is left out", command.id);
            return;
        }
        if !self.ids.insert(command.id.clone()) {
            eprintln!("zeron-zgx: menus: {} is declared twice; shown once", command.id);
            return;
        }
        let mut item = AppMenuEntry::item(title.clone(), command.id.as_str());
        if let Some(key) = command.key.as_deref().filter(|k| !k.is_empty()) {
            match self.claim(command, key) {
                Ok(accelerator) => item = item.accelerator(accelerator),
                Err(why) => {
                    eprintln!("zeron-zgx: menus: {}'s shortcut `{key}` left off ({why:?})", command.id);
                    if let Some((plugin, _)) = command.id.split_once('/') {
                        self.dropped.push((at, Dropped { plugin: plugin.to_string(), key: key.to_string(), title, why }));
                    }
                }
            }
        }
        match self.menus.iter_mut().find(|m| m.label == menu) {
            Some(m) => m.entries.push(item),
            None => self.menus.push(AppMenu::new(menu, [item])),
        }
    }

    fn claim(&mut self, command: &Command, key: &str) -> Result<MenuAccelerator, Why> {
        let accelerator = accelerator(key).ok_or(Why::NoKey)?;
        let held = accelerator.0.modifiers;
        if is_plugins(command) && !(held.meta || held.control || held.alt) {
            return Err(Why::NoModifier);
        }
        let name = accelerator.label();
        if name.is_empty() {
            return Err(Why::NoKey);
        }
        if let Some(holder) = self.keys.get(&name) {
            return Err(match holder.split_once('/') {
                Some((plugin, _)) => Why::Plugins(plugin.to_string()),
                None => Why::Zerons(self.title_of(holder)),
            });
        }
        self.keys.insert(name, command.id.clone());
        Ok(accelerator)
    }

    fn title_of(&self, id: &str) -> String {
        if id == plugins::USE_ZERON_TEMPLATE {
            return USE_ZERON_TITLE.to_string();
        }
        for menu in &self.menus {
            for entry in &menu.entries {
                if let AppMenuEntry::Item { label, action, .. } = entry
                    && action.0 == id
                {
                    return label.clone();
                }
            }
        }
        id.to_string()
    }

    fn finish(mut self, preview: Option<&Preview>) -> Vec<AppMenu> {
        let view = match self.menus.iter().position(|m| m.label == "View") {
            Some(index) => index,
            None => {
                self.menus.push(AppMenu::new("View", []));
                self.menus.len() - 1
            }
        };
        let entries = &mut self.menus[view].entries;
        if entries.last().is_some_and(|e| *e != AppMenuEntry::Separator) {
            entries.push(AppMenuEntry::Separator);
        }
        if let Some(preview) = preview {
            entries.push(AppMenuEntry::item(format!("Keep {}…", clean(&preview.name)), plugins::KEEP_TEMPLATE));
        }
        let mut back = AppMenuEntry::item(USE_ZERON_TITLE, plugins::USE_ZERON_TEMPLATE);
        if let Some(key) = accelerator(DEFAULT_INTERFACE_KEY) {
            back = back.accelerator(key);
        }
        entries.push(back);
        self.menus.retain(|m| !m.entries.is_empty());
        self.menus
    }
}

fn clean(text: &str) -> String {
    text.replace('\0', "").trim().to_string()
}

pub fn accelerator(text: &str) -> Option<MenuAccelerator> {
    use zgx::input::{Key, Modifiers};
    let mut modifiers = Modifiers::default();
    let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
    let key = parts.pop()?.to_ascii_lowercase();
    for part in parts {
        match part.to_ascii_lowercase().as_str() {
            "cmd" | "command" if cfg!(target_os = "macos") => modifiers.meta = true,
            "cmd" | "command" => modifiers.control = true,
            "super" | "meta" => modifiers.meta = true,
            "ctrl" | "control" => modifiers.control = true,
            "alt" | "opt" | "option" => modifiers.alt = true,
            "shift" => modifiers.shift = true,
            other => {
                eprintln!("zeron-zgx: menus: unknown modifier `{other}` in `{text}`");
                return None;
            }
        }
    }
    let key = match key.as_str() {
        "arrowleft" | "left" => Key::ArrowLeft,
        "arrowright" | "right" => Key::ArrowRight,
        "arrowup" | "up" => Key::ArrowUp,
        "arrowdown" | "down" => Key::ArrowDown,
        "enter" | "return" => Key::Enter,
        "tab" => Key::Tab,
        "escape" | "esc" => Key::Escape,
        "backspace" => Key::Backspace,
        "delete" => Key::Delete,
        "space" => Key::Space,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        single if single.chars().count() == 1 => Key::Character(single.into()),
        other => {
            eprintln!("zeron-zgx: menus: unknown key `{other}` in `{text}`");
            return None;
        }
    };
    Some(MenuAccelerator::new(key, modifiers))
}

pub struct MenuBar {
    platform: Box<dyn Platform>,
    owners: RefCell<Vec<(u64, Option<Bar>)>>,
    next: Cell<u64>,
    installed: RefCell<Option<Bar>>,
}

pub struct Served {
    _follow: Option<Effect>,
    _owner: Option<Owner>,
}

struct Owner {
    bar: Weak<MenuBar>,
    id: u64,
}

impl Drop for Owner {
    fn drop(&mut self) {
        if let Some(bar) = self.bar.upgrade() {
            bar.withdraw(self.id);
        }
    }
}

thread_local! {
    static APP: RefCell<Option<Rc<MenuBar>>> = const { RefCell::new(None) };
}

pub fn of(windows: &WindowFactory) -> Rc<MenuBar> {
    APP.with(|app| app.borrow_mut().get_or_insert_with(|| MenuBar::new(windows.clone())).clone())
}

impl MenuBar {
    pub fn new(platform: impl Platform + 'static) -> Rc<Self> {
        Rc::new(MenuBar { platform: Box::new(platform), owners: RefCell::default(), next: Cell::new(0), installed: RefCell::default() })
    }

    pub fn serve(self: &Rc<Self>, runtime: &Runtime, host: &ScriptHost, preview: Signal<Option<Preview>>, role: Role) -> Served {
        if role == Role::Sheet {
            return Served { _follow: None, _owner: None };
        }
        let id = self.next.get();
        self.next.set(id + 1);
        self.owners.borrow_mut().push((id, None));
        let owner = Owner { bar: Rc::downgrade(self), id };
        let (commands, reserved, me, host) = (host.commands(), host.reserved_keys(), Rc::downgrade(self), host.clone());
        let follow = runtime.effect(move || {
            let commands = commands.get();
            let reserved = reserved.get();
            let bar = preview.with(|preview| Bar::of(&commands, &reserved, &host.dropped_shortcuts(), preview.as_ref()));
            if let Some(me) = me.upgrade() {
                me.offer(id, bar);
            }
        });
        Served { _follow: Some(follow), _owner: Some(owner) }
    }

    fn offer(&self, id: u64, bar: Bar) {
        let top = {
            let mut owners = self.owners.borrow_mut();
            let Some(at) = owners.iter().position(|(o, _)| *o == id) else { return };
            owners[at].1 = Some(bar);
            at + 1 == owners.len()
        };
        if top {
            self.install_top();
        }
    }

    fn withdraw(&self, id: u64) {
        let was_top = {
            let mut owners = self.owners.borrow_mut();
            let Some(at) = owners.iter().position(|(o, _)| *o == id) else { return };
            owners.remove(at);
            at == owners.len()
        };
        if was_top {
            self.install_top();
        }
    }

    fn install_top(&self) {
        let Some(bar) = self.owners.borrow().iter().rev().find_map(|(_, bar)| bar.clone()) else { return };
        if self.installed.borrow().as_ref() == Some(&bar) {
            return;
        }
        if let Err(error) = self.platform.set_menus(bar.menus.clone()) {
            eprintln!("zeron-zgx: MENU BAR REFUSED: {error}. Zeron's own commands alone instead; plugins' are out of the menu bar until the next change.");
            if let Err(error) = self.platform.set_menus(bar.own.clone()) {
                eprintln!("zeron-zgx: MENU BAR REFUSED AGAIN (Zeron's own): {error}. The host's items alone.");
                if let Err(error) = self.platform.set_menus(Bar::host_only(None)) {
                    eprintln!("zeron-zgx: menus: {error}");
                }
            }
        }
        if let Err(error) = self.platform.set_reserved_shortcuts(bar.reserved.clone()) {
            eprintln!("zeron-zgx: reserved shortcuts: {error}");
        }
        plugins::shortcuts_taken(bar.dropped.clone());
        *self.installed.borrow_mut() = Some(bar);
    }
}
