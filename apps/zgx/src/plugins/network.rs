//! Who may reach the internet: the app's own scripts always, a plugin only
//! when it was allowed the internet ("internet" in its manifest; the older
//! "network" stands for it). One allowed reaches any address, as the app does.
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use zgx_script::ScriptHost;

#[derive(Clone, Default)]
pub struct Network {
    /// Each plugin loaded, and whether it may reach the internet. A script
    /// not here is the app's own.
    plugins: Rc<RefCell<HashMap<String, bool>>>,
}

impl Network {
    pub fn set(&self, plugins: impl IntoIterator<Item = (String, bool)>) {
        *self.plugins.borrow_mut() = plugins.into_iter().collect();
    }

    pub fn allows(&self, script: Option<&str>) -> Result<(), String> {
        let Some(script) = script else { return Ok(()) };
        match self.plugins.borrow().get(script) {
            Some(false) => Err(format!(
                "{script} can't reach the internet. To reach it, add \"internet\" to \"permissions\" in its manifest"
            )),
            _ => Ok(()),
        }
    }

    /// `ui.fetch` and remote pictures through zgx-run's transport, for those
    /// this allows.
    pub fn install(&self, host: &ScriptHost) {
        let network = self.clone();
        host.streaming_fetcher(move |request, body| {
            let fetching = network.allows(body.script()).map(|()| zgx_run::fetch(request, body));
            async move { fetching?.await }
        });
    }
}
