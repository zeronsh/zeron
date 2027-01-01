use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use zgx::reactive::Signal;
use zgx_desktop::{WindowFactory, WindowHandle};

pub(crate) trait IntroWindows {
    fn intro_active(&self) -> bool;
    fn setup_active(&self) -> bool;
    fn setup_exists(&self) -> bool;
    fn focus_intro(&self);
    fn show_setup(&self);
    fn focus_setup(&self);
    fn close_setup(&self);
    fn open_setup(&self);
    fn close_intro(&self);
}

pub(crate) struct Handoff<W: IntroWindows> {
    windows: W,
    handed_over: Cell<bool>,
}

impl<W: IntroWindows> Handoff<W> {
    pub(crate) fn new(windows: W) -> Self {
        Self { windows, handed_over: Cell::new(false) }
    }

    pub(crate) fn interactive(&self) {
        self.take_keys();
    }

    pub(crate) fn prepared(&self) {
        self.take_keys();
    }

    fn take_keys(&self) {
        if self.windows.intro_active() {
            self.windows.focus_intro();
        }
    }

    pub(crate) fn reveal(&self) {
        if self.windows.setup_exists() {
            self.windows.show_setup();
        }
    }

    pub(crate) fn done(&self) {
        self.handed_over.set(true);
        if self.windows.setup_exists() {
            let in_front = self.windows.intro_active() || self.windows.setup_active();
            self.windows.show_setup();
            if in_front {
                self.windows.focus_setup();
            }
        } else {
            self.windows.open_setup();
        }
        self.windows.close_intro();
    }

    pub(crate) fn intro_closed(&self) {
        if !self.handed_over.replace(true) && self.windows.setup_exists() {
            self.windows.close_setup();
        }
    }
}

pub(crate) struct HostWindows {
    pub(crate) intro: WindowHandle,
    pub(crate) intro_active: Signal<bool>,
    pub(crate) setup: Rc<RefCell<Option<WindowHandle>>>,
    pub(crate) setup_active: Rc<RefCell<Option<Signal<bool>>>>,
    pub(crate) windows: WindowFactory,
    pub(crate) open_setup: Box<dyn Fn(&WindowFactory)>,
}

impl IntroWindows for HostWindows {
    fn intro_active(&self) -> bool {
        self.intro_active.with_untracked(|active| *active)
    }
    fn setup_active(&self) -> bool {
        self.setup_active.borrow().as_ref().is_some_and(|active| active.with_untracked(|active| *active))
    }
    fn setup_exists(&self) -> bool {
        self.setup.borrow().is_some()
    }
    fn focus_intro(&self) {
        self.intro.request_focus();
    }
    fn show_setup(&self) {
        if let Some(setup) = &*self.setup.borrow() {
            #[cfg(target_os = "macos")]
            crate::reopen_target(setup);
            setup.set_visible(true);
        }
    }
    fn focus_setup(&self) {
        if let Some(setup) = &*self.setup.borrow() {
            setup.request_focus();
        }
    }
    fn close_setup(&self) {
        if let Some(setup) = &*self.setup.borrow() {
            setup.close();
        }
    }
    fn open_setup(&self) {
        (self.open_setup)(&self.windows);
    }
    fn close_intro(&self) {
        self.intro.close();
    }
}

#[cfg(test)]
mod tests {
    use super::{Handoff, IntroWindows};
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    struct Windows {
        intro_away: Cell<bool>,
        setup_away: Cell<bool>,
        setup: Cell<bool>,
        asked: RefCell<Vec<&'static str>>,
    }

    impl Windows {
        fn ask(&self, what: &'static str) {
            self.asked.borrow_mut().push(what);
        }
    }

    impl IntroWindows for &Windows {
        fn intro_active(&self) -> bool {
            !self.intro_away.get()
        }
        fn setup_active(&self) -> bool {
            !self.setup_away.get()
        }
        fn setup_exists(&self) -> bool {
            self.setup.get()
        }
        fn focus_intro(&self) {
            self.ask("focus intro");
        }
        fn show_setup(&self) {
            self.ask("show setup");
        }
        fn focus_setup(&self) {
            self.ask("focus setup");
        }
        fn close_setup(&self) {
            self.ask("close setup");
            self.setup.set(false);
        }
        fn open_setup(&self) {
            self.ask("open setup");
        }
        fn close_intro(&self) {
            self.ask("close intro");
        }
    }

    fn launched(windows: &Windows) -> Handoff<&Windows> {
        let handoff = Handoff::new(windows);
        windows.setup.set(true);
        handoff.prepared();
        windows.asked.borrow_mut().clear();
        handoff
    }

    fn asked(windows: &Windows) -> Vec<&'static str> {
        windows.asked.borrow().clone()
    }

    #[test]
    fn the_way_in_takes_the_keys_of_an_intro_still_in_front() {
        let windows = Windows::default();
        let handoff = launched(&windows);
        handoff.interactive();
        assert_eq!(asked(&windows), ["focus intro"]);
    }

    #[test]
    fn the_way_in_leaves_an_intro_switched_away_from_at_the_back() {
        let windows = Windows::default();
        let handoff = launched(&windows);
        windows.intro_away.set(true);
        handoff.interactive();
        assert_eq!(asked(&windows), Vec::<&str>::new(), "the intro took focus back from the app switched to");
    }

    #[test]
    fn the_way_in_takes_the_keys_once_switched_back_to() {
        let windows = Windows::default();
        let handoff = launched(&windows);
        windows.intro_away.set(true);
        windows.intro_away.set(false);
        handoff.interactive();
        assert_eq!(asked(&windows), ["focus intro"]);
    }

    #[test]
    fn done_hands_over_to_setup_s_window() {
        let windows = Windows::default();
        let handoff = launched(&windows);
        handoff.interactive();
        handoff.reveal();
        handoff.done();
        handoff.intro_closed();
        assert_eq!(asked(&windows), ["focus intro", "show setup", "show setup", "focus setup", "close intro"]);
    }

    #[test]
    fn done_leaves_setup_s_window_at_the_back_when_switched_away_from() {
        let windows = Windows::default();
        let handoff = launched(&windows);
        handoff.reveal();
        windows.intro_away.set(true);
        windows.setup_away.set(true);
        windows.asked.borrow_mut().clear();
        handoff.done();
        assert_eq!(asked(&windows), ["show setup", "close intro"]);
    }

    #[test]
    fn closing_the_intro_closes_setup_s_hidden_window() {
        let windows = Windows::default();
        let handoff = launched(&windows);
        handoff.interactive();
        windows.asked.borrow_mut().clear();
        handoff.intro_closed();
        assert_eq!(asked(&windows), ["close setup"], "setup's hidden window outlived the intro: the process runs on, nothing shown");
    }

    #[test]
    fn closing_the_intro_before_setup_s_window_closes_nothing_else() {
        let windows = Windows::default();
        let handoff = Handoff::new(&windows);
        handoff.intro_closed();
        assert_eq!(asked(&windows), Vec::<&str>::new());
    }
}
