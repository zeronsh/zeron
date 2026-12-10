use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zgx_desktop::WindowContext;
use zgx_script::{ScriptHost, Shared, Value};

use crate::auth::text;
use crate::engine::{
    self, ActiveTarget,
    direct::{
        CredentialStore, DirectHost, HostStore, Trust, format_fingerprint,
        inspect_server_certificate, new_host_id, normalize_address, normalize_fingerprint,
        parse_and_fingerprint_pem, probe_host, validate_token,
    },
};

#[derive(Default)]
struct HostsUi {
    shared: RefCell<Vec<(u64, Shared)>>,
    next_window: Cell<u64>,
    watching: Cell<bool>,
}

thread_local! {
    static HOSTS: Rc<HostsUi> = Rc::new(HostsUi::default());
}

fn opt_text(value: Option<&Value>) -> Option<String> {
    let raw = value.map(text).unwrap_or_default();
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

impl HostsUi {
    fn snapshot(&self) -> Value {
        let engine = engine::get();
        let (active, disconnected) = match engine.active_target() {
            ActiveTarget::Local => ("local".to_owned(), false),
            ActiveTarget::Remote(id) => (id, false),
            ActiveTarget::Disconnected(id) => (id, true),
        };
        let local_connected = !engine.is_remote() && engine.current().is_some();
        let hosts = engine
            .data_dir()
            .and_then(|dir| match HostStore::in_data_dir(&dir).list() {
                Ok(list) => Some(list),
                Err(err) => {
                    eprintln!("zeron-zgx: hosts: {err}");
                    None
                }
            })
            .unwrap_or_default();

        let rows: Vec<Value> = hosts
            .into_iter()
            .map(|host| {
                let state = engine.host_state(&host.id);
                let fp_display = host
                    .tls_fingerprint
                    .as_deref()
                    .map(format_fingerprint)
                    .unwrap_or_default();
                let mut fields = vec![
                    ("id", Value::from(host.id.as_str())),
                    ("name", Value::from(host.name.as_str())),
                    ("address", Value::from(host.address.as_str())),
                    ("hasCertificate", Value::Bool(host.tls_cert_pem.is_some())),
                    ("fingerprint", Value::from(fp_display.as_str())),
                    ("status", Value::from(state.status.as_str())),
                ];
                if let Some(err) = state.error.as_deref() {
                    fields.push(("error", Value::from(err)));
                }
                if let Some(version) = state.version.as_deref() {
                    fields.push(("version", Value::from(version)));
                }
                if let Some(compatible) = state.compatible {
                    fields.push(("compatible", Value::Bool(compatible)));
                }
                if let Some(device_id) = state.device_id.as_deref().or(host.last_device_id.as_deref()) {
                    fields.push(("deviceId", Value::from(device_id)));
                }
                Value::record(fields)
            })
            .collect();

        Value::record([
            ("active", Value::from(active.as_str())),
            ("disconnected", Value::Bool(disconnected)),
            ("localConnected", Value::Bool(local_connected)),
            ("hosts", Value::List(rows.into())),
        ])
    }

    fn publish(&self) {
        let value = self.snapshot();
        for (_, shared) in self.shared.borrow().iter() {
            shared.set(value.clone());
        }
    }
}

async fn run_blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    let (tx, mut rx) = zgx::task::latest::<T>();
    std::thread::Builder::new()
        .name("zeron-direct-op".into())
        .spawn(move || {
            tx.send(work());
        })
        .map_err(|e| e.to_string())?;
    rx.recv().await.ok_or_else(|| "Operation cancelled.".into())
}

pub fn install(cx: &mut WindowContext, host: &ScriptHost) {
    let ui = HOSTS.with(Rc::clone);
    let window = ui.next_window.get();
    ui.next_window.set(window + 1);
    ui.shared.borrow_mut().push((window, host.shared("hosts", ui.snapshot())));
    let weak = Rc::downgrade(&ui);
    cx.on_closed(move || {
        if let Some(ui) = weak.upgrade() {
            ui.shared.borrow_mut().retain(|(w, _)| *w != window);
        }
    });
    if !ui.watching.replace(true) {
        let weak = Rc::downgrade(&ui);
        engine::get().on_host_change(move || {
            if let Some(ui) = weak.upgrade() {
                ui.publish();
            }
        });
    }

    let u = ui.clone();
    host.async_action("hosts.save", move |arg| {
        let u = u.clone();
        async move {
            let data_dir = engine::get().data_dir().ok_or("Local data directory is unavailable.")?;
            let store = HostStore::in_data_dir(&data_dir);
            let creds = CredentialStore::in_data_dir(&data_dir);

            let edit_id = opt_text(arg.field("id"));
            let existing = match edit_id.as_deref() {
                Some(id) => store.get(id)?,
                None => None,
            };

            let name = opt_text(arg.field("name")).ok_or("Enter a name for this host.")?;
            let address = normalize_address(&arg.field("address").map(text).unwrap_or_default())?;
            let token_input = opt_text(arg.field("token"));
            let clear_cert = arg.field("clearCertificate").is_some_and(Value::truthy);

            let (tls_cert_pem, tls_fingerprint) = if clear_cert {
                (None, None)
            } else {
                let pem = opt_text(arg.field("tlsCertPem"))
                    .or_else(|| existing.as_ref().and_then(|h| h.tls_cert_pem.clone()));
                let fp = opt_text(arg.field("tlsFingerprint"))
                    .or_else(|| existing.as_ref().and_then(|h| h.tls_fingerprint.clone()));
                match (pem, fp) {
                    (None, None) => (None, None),
                    (Some(pem), Some(fp)) => {
                        let norm = normalize_fingerprint(&fp)?;
                        let (_, actual) = parse_and_fingerprint_pem(&pem)?;
                        if actual != norm {
                            return Err("TLS certificate does not match the confirmed SHA-256 fingerprint.".into());
                        }
                        (Some(pem), Some(norm))
                    }
                    _ => return Err("Inspect and confirm the certificate SHA-256 fingerprint before saving.".into()),
                }
            };

            let id = existing.as_ref().map(|h| h.id.clone()).unwrap_or_else(new_host_id);
            let credential_ref = existing
                .as_ref()
                .map(|h| h.credential_ref.clone())
                .unwrap_or_else(|| format!("host-{id}"));

            let cred_ref_for_io = credential_ref.clone();
            let has_existing = existing.is_some();
            if let Some(raw_token) = token_input {
                let validated = validate_token(&raw_token)?;
                run_blocking(move || creds.store(&cred_ref_for_io, &validated)).await??;
            } else {
                let existing_tok = run_blocking(move || creds.load(&cred_ref_for_io)).await??;
                if !has_existing || existing_tok.is_none() {
                    return Err("Enter the access token generated on the remote Engine.".into());
                }
            }

            let address_changed = existing.as_ref().is_some_and(|h| h.address != address);
            let last_device_id = if address_changed {
                None
            } else {
                existing.and_then(|h| h.last_device_id)
            };

            let record = DirectHost {
                id: id.clone(),
                name,
                address,
                credential_ref,
                tls_cert_pem,
                tls_fingerprint,
                last_device_id,
            };
            store.upsert(record)?;
            u.publish();
            if engine::get().active_remote_host().as_deref() == Some(id.as_str()) {
                engine::get().reconnect_remote(id.clone());
            }
            Ok::<_, String>(Value::record([("id", Value::from(id.as_str()))]))
        }
    });

    let u = ui.clone();
    host.async_action("hosts.delete", move |arg| {
        let u = u.clone();
        async move {
            let id = text(&arg);
            let id = id.trim();
            if id.is_empty() {
                return Err("Missing host id.".into());
            }
            let data_dir = engine::get().data_dir().ok_or("Local data directory is unavailable.")?;
            let engine = engine::get();
            match engine.active_target() {
                ActiveTarget::Remote(active) | ActiveTarget::Disconnected(active) if active == id => {
                    engine.switch_to_local();
                }
                _ => {}
            }
            let store = HostStore::in_data_dir(&data_dir);
            let creds = CredentialStore::in_data_dir(&data_dir);
            let (removed, _) = store.remove(id)?;
            if let Some(host) = removed {
                let cred_ref = host.credential_ref;
                let _ = run_blocking(move || creds.delete(&cred_ref)).await;
            }
            engine.clear_host_state(id);
            u.publish();
            Ok::<_, String>(Value::Bool(true))
        }
    });

    host.async_action("hosts.inspect_cert", move |arg| async move {
        let raw_addr = text(&arg);
        let normalized = normalize_address(&raw_addr)?;
        let inspected = run_blocking(move || inspect_server_certificate(&normalized)).await??;
        Ok::<_, String>(Value::record([
            ("pem", Value::from(inspected.pem.as_str())),
            ("fingerprint", Value::from(inspected.fingerprint.as_str())),
            ("fingerprintDisplay", Value::from(inspected.fingerprint_display.as_str())),
        ]))
    });

    let u = ui.clone();
    host.async_action("hosts.test", move |arg| {
        let u = u.clone();
        async move {
            let data_dir = engine::get().data_dir().ok_or("Local data directory is unavailable.")?;
            let store = HostStore::in_data_dir(&data_dir);
            let creds = CredentialStore::in_data_dir(&data_dir);
            let host_id = opt_text(arg.field("id"));
            let existing = match host_id.as_deref() {
                Some(id) => store.get(id)?,
                None => None,
            };

            let address = opt_text(arg.field("address"))
                .or_else(|| existing.as_ref().map(|h| h.address.clone()))
                .ok_or("Enter a host address.")?;
            let normalized = normalize_address(&address)?;

            let token = match opt_text(arg.field("token")) {
                Some(raw) => validate_token(&raw)?,
                None => {
                    let cred_ref = existing
                        .as_ref()
                        .map(|h| h.credential_ref.clone())
                        .ok_or("Enter an access token to test the connection.")?;
                    run_blocking(move || creds.load(&cred_ref))
                        .await??
                        .ok_or("No saved access token found for this host.")?
                }
            };

            let clear_cert = arg.field("clearCertificate").is_some_and(Value::truthy);
            let trust = if clear_cert {
                Trust::WebPki
            } else {
                let pem = opt_text(arg.field("tlsCertPem"))
                    .or_else(|| existing.as_ref().and_then(|h| h.tls_cert_pem.clone()));
                let fp = opt_text(arg.field("tlsFingerprint"))
                    .or_else(|| existing.as_ref().and_then(|h| h.tls_fingerprint.clone()));
                match (pem, fp) {
                    (None, None) => Trust::WebPki,
                    (Some(pem), Some(fp)) => Trust::ConfirmedCertificate {
                        pem,
                        fingerprint: normalize_fingerprint(&fp)?,
                    },
                    _ => return Err("Inspect and confirm the certificate fingerprint first.".into()),
                }
            };

            let same_saved_address = existing
                .as_ref()
                .is_some_and(|h| h.address == normalized);
            let probe_addr = normalized.clone();
            let res = run_blocking(move || probe_host(&probe_addr, &token, &trust)).await?;
            match res {
                Ok(info) => {
                    if let Some(id) = host_id.as_deref()
                        && same_saved_address
                    {
                        let _ = store.update_device_id(id, &info.device_id);
                        let mut st = engine::get().host_state(id);
                        st.version = Some(info.version.clone());
                        st.compatible = Some(true);
                        st.device_id = Some(info.device_id.clone());
                        st.error = None;
                        engine::get().set_host_state(id, st);
                        u.publish();
                    }
                    Ok::<_, String>(Value::record([
                        ("ok", Value::Bool(true)),
                        ("version", Value::from(info.version.as_str())),
                        ("deviceId", Value::from(info.device_id.as_str())),
                        ("deviceName", Value::from(info.device_name.as_deref().unwrap_or(""))),
                        ("platform", Value::from(info.platform.as_deref().unwrap_or(""))),
                        ("compatible", Value::Bool(true)),
                    ]))
                }
                Err(err) => {
                    if let Some(id) = host_id.as_deref() {
                        let mut st = engine::get().host_state(id);
                        st.error = Some(err.clone());
                        if err.contains("direct-rpc-v1") {
                            st.compatible = Some(false);
                        }
                        engine::get().set_host_state(id, st);
                        u.publish();
                    }
                    Err(err)
                }
            }
        }
    });

    host.action("hosts.connect", move |arg| {
        let id = text(&arg);
        let id = id.trim();
        if !id.is_empty() {
            engine::get().switch_to_remote(id.to_owned());
        }
    });

    host.action("hosts.reconnect", move |arg| {
        let id = text(&arg);
        let id = id.trim();
        if !id.is_empty() {
            engine::get().reconnect_remote(id.to_owned());
        }
    });

    host.action("hosts.disconnect", move |_| {
        engine::get().disconnect_remote();
    });

    host.action("hosts.switch_local", move |_| {
        engine::get().switch_to_local();
    });
}
