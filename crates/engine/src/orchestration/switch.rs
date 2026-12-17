//! The one switch every orchestration gate reads: the Orchestrators plugin
//! (`engine.plugins.is_on("orchestrators")`, account-wide, off unless the
//! person turned it on). Off, nothing of orchestration runs or is written:
//! no loops, no orchestration rows, its RPCs refused with [`off_error`],
//! no role tools or prompts in a chat's MCP, no crew or Brain-dump
//! handling on the send path; a crew or orchestrator chat is a plain chat.
//! Its rows are kept as they are. On again, it all comes back without a
//! restart.

use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::watch;
use zeron_rpc::{RpcError, methods};

/// The plugin whose switch this is.
pub const PLUGIN_ID: &str = "orchestrators";

/// What an orchestration RPC answers while the switch is off.
pub const OFF: &str = "Orchestrators is off. Turn it on in Settings → Plugins.";

pub(crate) fn off_error() -> RpcError {
    RpcError::Failed(OFF.into())
}

/// The RPC methods that are orchestration's alone: refused while it's off.
pub(crate) const METHODS: &[&str] = &[
    methods::WATCH_ORCHESTRATION,
    methods::ORCHESTRATE,
    methods::SCRATCHPAD,
    methods::WATCH_SCRATCHPAD,
    methods::WATCH_DEVICE_LOADS,
    methods::WATCH_PROGRESS,
    methods::WATCH_COMMS,
];

/// The device capabilities that tell other devices to route orchestration
/// work here: advertised only while the switch is on.
pub(crate) const CAPABILITIES: &[&str] = &[
    zeron_proto::capabilities::ORCHESTRATION_PROGRESS_V1,
    zeron_proto::capabilities::ORCHESTRATION_ROUTES_V1,
    zeron_proto::capabilities::ORCHESTRATION_PLACES_V1,
    zeron_proto::capabilities::ORCHESTRATION_PAUSE_V1,
];

/// `capabilities` with orchestration's dropped while it's off.
pub(crate) fn capabilities(mut capabilities: Vec<String>, on: bool) -> Vec<String> {
    if !on {
        capabilities.retain(|c| !CAPABILITIES.contains(&c.as_str()));
    }
    capabilities
}

/// Whether Orchestrators is on, now and on every change. Cheap to clone.
///
/// Tracks `(on, disable_gen)` when backed by [`Self::from_state_watch`] so a
/// quick `on -> off -> on` flip before readers poll still closes open streams
/// and retires the previous run. Carries a shared synchronous `gate` held during
/// plugin switch publication (`Plugins::refresh_on_watches`) and send admission
/// (`DocHost::release_queue_for_hold_gen` -> `SessionsEngine::dispatch_if`) so
/// switch publication cannot interleave between disable-epoch validation and
/// session send acceptance.
///
/// Lock order:
/// - `queue_gate -> switch.gate -> sessions.runs / registry.update_lock`
/// - `plugins.entries -> switch.gate -> watch::Sender`
#[derive(Clone, Debug)]
pub struct OrchestrationSwitch {
    rx: watch::Receiver<bool>,
    state_rx: Option<watch::Receiver<(bool, u64)>>,
    gate: Arc<Mutex<()>>,
}

impl OrchestrationSwitch {
    /// Following `rx` (the plugin's `Plugins::watch`).
    pub fn from_watch(rx: watch::Receiver<bool>) -> Self {
        Self { rx, state_rx: None, gate: Arc::new(Mutex::new(())) }
    }

    /// Following both `rx` (`Plugins::watch`) and `state_rx`
    /// (`Plugins::watch_state`, carrying a monotonic `disable_gen`).
    pub fn from_state_watch(rx: watch::Receiver<bool>, state_rx: watch::Receiver<(bool, u64)>) -> Self {
        Self::from_state_watch_gated(rx, state_rx, Arc::new(Mutex::new(())))
    }

    /// Like [`Self::from_state_watch`], sharing `gate` with the switch
    /// publisher (`Plugins::switch_gate`) so publication and send-admission
    /// checks serialize cleanly.
    pub(crate) fn from_state_watch_gated(
        rx: watch::Receiver<bool>,
        state_rx: watch::Receiver<(bool, u64)>,
        gate: Arc<Mutex<()>>,
    ) -> Self {
        Self { rx, state_rx: Some(state_rx), gate }
    }

    /// One that never changes (a bare assembly: off).
    pub fn fixed(on: bool) -> Self {
        let (_tx, rx) = watch::channel(on);
        let (_stx, state_rx) = watch::channel((on, 0));
        Self { rx, state_rx: Some(state_rx), gate: Arc::new(Mutex::new(())) }
    }

    /// Run `f` while holding the switch publication gate (never held across `.await`).
    pub(crate) fn with_gate<R>(&self, f: impl FnOnce() -> R) -> R {
        let _guard = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        f()
    }

    pub fn is_on(&self) -> bool {
        match &self.state_rx {
            Some(rx) => rx.borrow().0,
            None => *self.rx.borrow(),
        }
    }

    /// Told every time it changes.
    pub fn watch(&self) -> watch::Receiver<bool> {
        self.rx.clone()
    }

    /// `(on, disable_gen)` whenever backed by [`Self::from_state_watch`].
    pub(crate) fn watch_state(&self) -> Option<watch::Receiver<(bool, u64)>> {
        self.state_rx.clone()
    }

    /// Current `(on, disable_gen)`.
    pub(crate) fn state(&self) -> (bool, u64) {
        match &self.state_rx {
            Some(rx) => *rx.borrow(),
            None => (*self.rx.borrow(), 0),
        }
    }
}

impl Default for OrchestrationSwitch {
    fn default() -> Self {
        Self::fixed(false)
    }
}
