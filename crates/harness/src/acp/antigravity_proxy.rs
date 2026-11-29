//! Antigravity's CLI reads proxy environment variables. A Dock-launched engine
//! may have none even when a manual web proxy is enabled in Network settings.

use std::ffi::{OsStr, OsString};
use std::process::Command;

use system_configuration::{
    core_foundation::{
        array::CFArray,
        base::{CFType, TCFType},
        dictionary::CFDictionary,
        number::CFNumber,
        string::CFString,
    },
    dynamic_store::SCDynamicStoreBuilder,
};

type Settings = CFDictionary<CFString, CFType>;
const ROUTES: &[&str] = &[
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "grpc_proxy",
];

pub(super) fn apply(cmd: &mut crate::process::Command) {
    configure(
        cmd.as_std_mut(),
        |key| std::env::var_os(key),
        || SCDynamicStoreBuilder::new("Zeron").build()?.get_proxies(),
    );
}

fn configure(
    cmd: &mut Command,
    inherited: impl Fn(&str) -> Option<OsString>,
    settings: impl FnOnce() -> Option<Settings>,
) {
    // A single explicit route (including an empty value or env_remove on this
    // command) owns routing. Mixing proxies from two sources changes precedence.
    if ROUTES.iter().any(|key| inherited(key).is_some())
        || cmd.get_envs().any(|(name, value)| {
            ROUTES.iter().any(|key| name == OsStr::new(key))
                || (value.is_none() && (name == "no_proxy" || name == "NO_PROXY"))
        })
    {
        return;
    }
    let Some(settings) = settings() else { return };
    if number(&settings, "ProxyAutoConfigEnable") == Some(1)
        || number(&settings, "ProxyAutoDiscoveryEnable") == Some(1)
    {
        return; // PAC and auto-discovery choose a route for each destination.
    }
    let http = endpoint(&settings, "HTTP");
    let https = endpoint(&settings, "HTTPS");
    if http.is_none() && https.is_none() {
        return;
    }
    let existing = |key: &str| {
        cmd.get_envs()
            .find(|(name, _)| *name == key)
            .and_then(|(_, value)| value.map(OsStr::to_owned))
            .or_else(|| inherited(key))
    };
    let lower = existing("no_proxy");
    let upper = existing("NO_PROXY");
    let bypass = bypass_list(&settings);
    for (key, prior) in [
        ("no_proxy", lower.as_ref().or(upper.as_ref())),
        ("NO_PROXY", upper.as_ref().or(lower.as_ref())),
    ] {
        let mut value = OsString::from(&bypass);
        if let Some(prior) = prior.filter(|v| !v.is_empty()) {
            value.push(",");
            value.push(prior);
        }
        cmd.env(key, value);
    }
    if let Some(proxy) = http {
        cmd.env("HTTP_PROXY", &proxy).env("http_proxy", proxy);
    }
    if let Some(proxy) = https {
        cmd.env("HTTPS_PROXY", &proxy).env("https_proxy", proxy);
    }
}

fn number(settings: &Settings, key: &str) -> Option<i32> {
    settings
        .find(CFString::new(key))?
        .downcast::<CFNumber>()?
        .to_i32()
}

fn endpoint(settings: &Settings, protocol: &str) -> Option<String> {
    if number(settings, &format!("{protocol}Enable")) != Some(1) {
        return None;
    }
    let host = settings
        .find(CFString::new(&format!("{protocol}Proxy")))?
        .downcast::<CFString>()?
        .to_string();
    let port = u16::try_from(number(settings, &format!("{protocol}Port"))?)
        .ok()
        .filter(|p| *p != 0)?;
    let host = host.trim();
    let host = if host.contains(':') {
        let address = host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(host);
        format!("[{}]", address.parse::<std::net::Ipv6Addr>().ok()?)
    } else {
        if host.is_empty()
            || host.contains(['/', '\\', '[', ']', '@', '?', '#', '%', ','])
            || host.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return None;
        }
        host.to_owned()
    };
    // The HTTPS setting names an HTTP CONNECT proxy for HTTPS destinations.
    Some(format!("http://{host}:{port}"))
}

fn bypass_list(settings: &Settings) -> String {
    let mut bypass = vec![
        "localhost".to_owned(),
        "127.0.0.1".to_owned(),
        "::1".to_owned(),
    ];
    if let Some(entries) = settings
        .find(CFString::new("ExceptionsList"))
        .and_then(|v| v.downcast::<CFArray>())
    {
        for ptr in entries.iter() {
            // SAFETY: SystemConfiguration returns an array of CF objects. Check
            // the type before interpreting an entry as a hostname or network.
            let value = unsafe { CFType::wrap_under_get_rule(*ptr) };
            if let Some(entry) = value.downcast::<CFString>() {
                let entry = entry.to_string();
                let entry = entry.trim();
                let pattern = if entry.starts_with("*.") {
                    &entry[1..]
                } else {
                    entry
                };
                // NO_PROXY can express DNS suffixes, IPs, CIDRs and the global
                // wildcard. It has no equivalent for <local> or arbitrary globs.
                if !pattern.is_empty()
                    && !pattern.contains([',', '<', '>'])
                    && (pattern == "*" || !pattern.contains('*'))
                    && !bypass.iter().any(|v| v == pattern)
                {
                    bypass.push(pattern.to_owned());
                }
            }
        }
    }
    bypass.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(extra: &[(&str, CFType)]) -> Settings {
        let exceptions =
            CFArray::from_CFTypes(&["*.local", "10.0.0.0/8", "<local>", "*"].map(CFString::new));
        let mut pairs = vec![
            ("HTTPSEnable", CFNumber::from(1).as_CFType()),
            ("HTTPSProxy", CFString::new("::1").as_CFType()),
            ("HTTPSPort", CFNumber::from(8080).as_CFType()),
            ("ExceptionsList", exceptions.as_CFType()),
        ];
        pairs.extend_from_slice(extra);
        Settings::from_CFType_pairs(
            &pairs
                .into_iter()
                .map(|(name, value)| (CFString::new(name), value))
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn an_unconfigured_child_gets_the_enabled_route_and_bypass_rules() {
        let mut cmd = Command::new("antigravity");
        configure(
            &mut cmd,
            |key| (key == "NO_PROXY").then(|| "corp.example:8443".into()),
            || Some(settings(&[])),
        );
        let env: std::collections::BTreeMap<_, _> = cmd.get_envs().collect();
        for key in ["HTTPS_PROXY", "https_proxy"] {
            assert_eq!(env[OsStr::new(key)], Some(OsStr::new("http://[::1]:8080")));
        }
        for key in ["NO_PROXY", "no_proxy"] {
            assert_eq!(
                env[OsStr::new(key)],
                Some(OsStr::new(
                    "localhost,127.0.0.1,::1,.local,10.0.0.0/8,*,corp.example:8443"
                ))
            );
        }
        assert!(!env.contains_key(OsStr::new("HTTP_PROXY")));
    }

    #[test]
    fn explicit_route_or_removal_avoids_system_lookup() {
        let mut cmd = Command::new("antigravity");
        configure(
            &mut cmd,
            |key| (key == "all_proxy").then(OsString::new),
            || panic!("explicit route"),
        );
        for key in ["https_proxy", "NO_PROXY"] {
            let mut cmd = Command::new("antigravity");
            cmd.env_remove(key);
            configure(&mut cmd, |_| None, || panic!("explicit removal of {key}"));
        }
        let mut cmd = Command::new("antigravity");
        cmd.env("HTTPS_PROXY", "http://other.example:8000");
        configure(&mut cmd, |_| None, || panic!("per-command proxy"));
    }

    #[test]
    fn automatic_configuration_is_not_replaced_with_a_static_route() {
        for key in ["ProxyAutoConfigEnable", "ProxyAutoDiscoveryEnable"] {
            let mut cmd = Command::new("antigravity");
            configure(
                &mut cmd,
                |_| None,
                || Some(settings(&[(key, CFNumber::from(1).as_CFType())])),
            );
            assert_eq!(cmd.get_envs().count(), 0);
        }
    }
}
