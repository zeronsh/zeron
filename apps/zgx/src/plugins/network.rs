use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, RwLock};

use zeron_plugin_guard::net::Policy;
use zgx_script::{FetchPolicy, Url};

#[derive(Clone, Default)]
pub struct Network {
    plugins: Arc<RwLock<HashMap<String, Result<Policy, String>>>>,
}

impl Network {
    pub fn set(&self, plugins: impl IntoIterator<Item = (String, Vec<String>)>) {
        let rules = plugins.into_iter().map(|(id, hosts)| {
            let rules = Policy::new(&hosts);
            (id, rules)
        });
        *self.plugins.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = rules.collect();
    }

    fn asking(&self, plugin: &str, f: impl FnOnce(&Policy) -> Result<(), String>) -> Result<(), String> {
        let plugins = self.plugins.read().unwrap_or_else(|poisoned| poisoned.into_inner());
        match plugins.get(plugin) {
            Some(Ok(rules)) => f(rules),
            Some(Err(why)) => Err(why.clone()),
            None => Err(format!("{plugin} isn't on, so it can't use the network")),
        }
    }
}

fn port_of(url: &Url) -> Option<u16> {
    url.port().or(match url.scheme() {
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        _ => None,
    })
}

fn entry_for(url: &Url) -> String {
    let host = match url.host().contains(':') {
        true => format!("[{}]", url.host()),
        false => url.host().to_string(),
    };
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    }
}

impl FetchPolicy for Network {
    fn url(&self, caller: Option<&str>, url: &Url) -> Result<(), String> {
        let Some(plugin) = caller else { return Ok(()) };
        let Some(port) = port_of(url) else {
            return Err(format!("{plugin} reaches http, https, ws and wss addresses only"));
        };
        self.asking(plugin, |rules| {
            rules
                .host(url.host(), port)
                .map_err(|why| format!("{why}. To reach it, add \"{}\" to \"network\": {{ \"hosts\": [] }} in its manifest", entry_for(url)))
        })
    }

    fn address(&self, caller: Option<&str>, host: &str, address: IpAddr) -> Result<(), String> {
        let Some(plugin) = caller else { return Ok(()) };
        self.asking(plugin, |rules| rules.resolved(host, address.to_canonical()))
    }

    fn header(&self, caller: Option<&str>, host: &str, name: &str) -> Result<(), String> {
        let Some(plugin) = caller else { return Ok(()) };
        self.asking(plugin, |rules| rules.header_to(host, name))
    }
}
