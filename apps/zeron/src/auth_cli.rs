use std::io::IsTerminal;

use zeron_engine::{AuthState, Engine, EngineConfig, InstanceLock, WorkspaceScope};

#[derive(Debug, PartialEq, Eq)]
struct AccountStatus {
    mode: &'static str,
    auth: String,
    healthy: bool,
}

fn account_status(scope: WorkspaceScope, auth: &AuthState) -> AccountStatus {
    match scope {
        WorkspaceScope::Local => match auth {
            AuthState::SignedOut => AccountStatus {
                mode: "local only",
                auth: "signed out (optional in local-only mode)".into(),
                healthy: true,
            },
            AuthState::NeedsOrganization { user } => AccountStatus {
                mode: "local only",
                auth: format!(
                    "signed in as {}; finish workspace setup to enable sync",
                    user.email
                ),
                healthy: true,
            },
            AuthState::SignedIn { user, .. } => AccountStatus {
                mode: "local only",
                auth: format!("signed in as {}; sync is ready after restart", user.email),
                healthy: true,
            },
        },
        WorkspaceScope::Development => AccountStatus {
            mode: "development",
            auth: "dev mode (bearer = user id)".into(),
            healthy: true,
        },
        WorkspaceScope::Synced => match auth {
            AuthState::SignedIn { user, org_id } => AccountStatus {
                mode: "synced",
                auth: format!(
                    "signed in as {}{}",
                    user.email,
                    org_id
                        .as_ref()
                        .map(|org| format!(" (workspace {org})"))
                        .unwrap_or_default()
                ),
                healthy: true,
            },
            AuthState::NeedsOrganization { user } => AccountStatus {
                mode: "synced",
                auth: format!(
                    "signed in as {} but no workspace selected — run `zeron login`",
                    user.email
                ),
                healthy: false,
            },
            AuthState::SignedOut => AccountStatus {
                mode: "synced",
                auth: "saved session is no longer valid — run `zeron login`".into(),
                healthy: false,
            },
        },
    }
}

pub async fn login(config: EngineConfig) -> anyhow::Result<()> {
    std::fs::create_dir_all(&config.data_dir)?;
    let _lock = engine_lock(&config, "sign in")?;
    let auth = Engine::build_auth(&config).await;
    if let Some(runner) = auth.runner_identity() {
        println!(
            "This is a Cloud device ({}) — it authenticates with its enrolled key; there is nothing to sign in to.",
            runner.device_id()
        );
        return Ok(());
    }
    if !auth.workos_enabled() {
        println!("Auth is in dev mode (no WorkOS client id) — there is nothing to sign in to.");
        return Ok(());
    }
    if let AuthState::SignedIn { user, org_id } = auth.state() {
        println!(
            "Already signed in as {}{}.",
            user.email,
            org_id
                .map(|org| format!(" (workspace {org})"))
                .unwrap_or_default()
        );
        println!("Run `zeron logout` first to switch accounts.");
        println!("The next engine start will use the synced workspace.");
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        anyhow::bail!("zeron login needs an interactive terminal");
    }
    zeron_engine::terminal_sign_in(&auth).await?;
    match auth.state() {
        AuthState::SignedIn { user, org_id } => {
            println!(
                "\nSigned in as {}{}.",
                user.email,
                org_id
                    .map(|org| format!(" (workspace {org})"))
                    .unwrap_or_default()
            );
            println!(
                "Sync is ready. Start or restart Zeron to open the synced workspace; existing local sessions will stay local."
            );
        }
        _ => println!("Sign-in did not complete."),
    }
    Ok(())
}

pub async fn logout(config: EngineConfig) -> anyhow::Result<()> {
    std::fs::create_dir_all(&config.data_dir)?;
    let _lock = engine_lock(&config, "sign out")?;
    let auth = Engine::build_auth(&config).await;
    if let Some(runner) = auth.runner_identity() {
        println!(
            "This is a Cloud device ({}) — it has no session to sign out of. Delete it from Settings → Cloud on another device instead.",
            runner.device_id()
        );
        return Ok(());
    }
    if !auth.workos_enabled() {
        auth.sign_out();
        println!("Auth is in dev mode — cleared any stale saved session.");
        println!("The next engine start will remain in development mode.");
        return Ok(());
    }
    match auth.state() {
        AuthState::SignedOut => {
            auth.sign_out();
            println!("No valid saved session; cleared any stale session file.");
        }
        state => {
            let email = state
                .user()
                .map(|u| u.email.clone())
                .unwrap_or_else(|| "<unknown>".into());
            auth.sign_out();
            println!(
                "Signed out {email} — removed {}.",
                config.data_dir.join("session.json").display()
            );
        }
    }
    println!("The next engine start will use the local-only workspace.");
    Ok(())
}

pub async fn status(config: EngineConfig) -> anyhow::Result<()> {
    let auth = Engine::build_auth(&config).await;
    let next_scope = Engine::initial_workspace_scope(&auth);
    let active = zeron_cli::list_active_descriptors(&config.data_dir);
    let target_org = config
        .org_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let target_desc = target_org
        .and_then(|org| zeron_cli::find_org_descriptor(&config.data_dir, org))
        .or_else(|| {
            target_org.is_none().then(|| {
                active
                    .iter()
                    .find(|d| d.port == config.ipc_port)
                    .or_else(|| (active.len() == 1).then(|| &active[0]))
                    .cloned()
            })?
        });
    let scope = if target_org.is_none() || target_desc.is_some() {
        live_engine_scope(config.ipc_port, &config.data_dir)
            .await
            .unwrap_or(next_scope)
    } else {
        next_scope
    };
    let account = account_status(scope, &auth.state());
    println!("Data dir: {}", config.data_dir.display());
    println!("Edge:     {}", config.edge_url);
    if let Some(runner) = auth.runner_identity() {
        println!(
            "Runner:   Cloud device {} (org {}, user {})",
            runner.device_id(),
            runner.org_id(),
            runner.user_id()
        );
    }
    println!("Mode:     {}", account.mode);
    println!("Auth:     {}", account.auth);
    let pid = target_desc
        .as_ref()
        .map(|d| d.pid.to_string())
        .or_else(|| target_org.is_none().then(|| InstanceLock::holder(&config.data_dir)).flatten());
    match pid {
        Some(pid) => println!("Engine:   running (pid {pid})"),
        None => println!("Engine:   not running"),
    }
    if target_org.is_some() && target_desc.is_none() {
        println!("IPC:      not listening (no active daemon for org {})", target_org.unwrap());
    } else {
        let port = target_desc.as_ref().map(|d| d.port).unwrap_or(config.ipc_port);
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        let ipc = std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(500));
        println!(
            "IPC:      {} 127.0.0.1:{}",
            if ipc.is_ok() {
                "listening on"
            } else {
                "not listening on"
            },
            port
        );
    }
    if !active.is_empty() {
        println!("Daemons:  {} active", active.len());
        for desc in &active {
            let org = desc.org_id.as_deref().unwrap_or("-");
            println!(
                "  - {} (org: {org}, pid: {}, port: {})",
                desc.scope, desc.pid, desc.port
            );
        }
    }
    if !account.healthy {
        std::process::exit(1);
    }
    Ok(())
}

async fn live_engine_scope(ipc_port: u16, data_dir: &std::path::Path) -> Option<WorkspaceScope> {
    let client = crate::connect_configured_ipc(ipc_port, data_dir)
        .await
        .ok()?;
    let value = client
        .call(zeron_rpc::methods::ENGINE_INFO, serde_json::json!({}))
        .await
        .ok()?;
    serde_json::from_value::<zeron_engine::EngineInfo>(value)
        .ok()
        .map(|info| info.workspace_scope)
}

fn engine_lock(config: &EngineConfig, verb: &str) -> anyhow::Result<InstanceLock> {
    let active = zeron_cli::list_active_descriptors(&config.data_dir);
    if !active.is_empty() {
        let summary = active
            .iter()
            .map(|d| match d.org_id.as_deref() {
                Some(org) => format!("pid {} (org {org})", d.pid),
                None => format!("pid {} ({})", d.pid, d.scope),
            })
            .collect::<Vec<_>>()
            .join(", ");
        anyhow::bail!(
            "Active engine(s): {summary}\nCannot {verb} while an engine is running — stop it first \
             (`zeron daemon stop`, or quit the Zeron app), or use the running UI instead."
        );
    }
    if let Some(held) = zeron_cli::any_profile_held(&config.data_dir) {
        anyhow::bail!(
            "A profile engine lock is held at {}\nCannot {verb} while an engine is running — stop it first \
             (`zeron daemon stop`, or quit the Zeron app), or use the running UI instead.",
            held.display()
        );
    }
    InstanceLock::acquire(&config.data_dir).map_err(|err| {
        anyhow::anyhow!(
            "{err}\nCannot {verb} while an engine is running — stop it first \
             (`zeron daemon stop`, or quit the Zeron app), or use the running UI instead."
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeron_engine::{AuthUser, HarnessId};

    fn config(data_dir: &std::path::Path) -> EngineConfig {
        EngineConfig {
            data_dir: data_dir.to_path_buf(),
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            ipc_port: 0,
            default_harness: HarnessId::Mock,
            org_id: None,
            workos_client_id: Some("client_test".into()),
            idle_exit_secs: None,
        }
    }

    #[test]
    fn signed_out_local_status_is_healthy() {
        let status = account_status(WorkspaceScope::Local, &AuthState::SignedOut);
        assert_eq!(status.mode, "local only");
        assert_eq!(status.auth, "signed out (optional in local-only mode)");
        assert!(status.healthy);
    }

    #[test]
    fn synced_status_still_requires_a_complete_account() {
        let user = AuthUser {
            id: "user-1".into(),
            email: "user@example.com".into(),
            name: None,
        };
        assert!(
            !account_status(
                WorkspaceScope::Synced,
                &AuthState::NeedsOrganization { user: user.clone() },
            )
            .healthy
        );
        assert!(
            account_status(
                WorkspaceScope::Synced,
                &AuthState::SignedIn {
                    user,
                    org_id: Some("org-1".into()),
                },
            )
            .healthy
        );
    }

    #[cfg(unix)]
    #[test]
    fn login_and_logout_lock_out_a_running_engine() {
        let dir = tempfile::tempdir().unwrap();
        let config = config(dir.path());
        let _engine = InstanceLock::acquire(dir.path()).unwrap();

        for verb in ["sign in", "sign out"] {
            let error = engine_lock(&config, verb).unwrap_err().to_string();
            assert!(error.contains("while an engine is running"));
            assert!(error.contains("stop it first"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn login_and_logout_lock_out_a_held_synced_org_profile() {
        let dir = tempfile::tempdir().unwrap();
        let config = config(dir.path());
        let profile = zeron_engine::EngineProfile::synced(dir.path(), "org_a", "user_1");
        std::fs::create_dir_all(profile.store_root()).unwrap();
        let _org_lock = InstanceLock::acquire(profile.store_root()).unwrap();

        for verb in ["sign in", "sign out"] {
            let error = engine_lock(&config, verb).unwrap_err().to_string();
            assert!(error.contains("while an engine is running"), "{error}");
        }

        let desc = zeron_cli::EngineDescriptor {
            pid: std::process::id(),
            port: 49901,
            build_id: None,
            org_id: Some("org_a".into()),
            user_id: Some("user_1".into()),
            scope: "synced".into(),
            ipc_token_file: profile.store_root().join("ipc-token"),
            started_at_ms: 1,
        };
        std::fs::write(
            profile.store_root().join("engine.json"),
            serde_json::to_vec(&desc).unwrap(),
        )
        .unwrap();
        let error = engine_lock(&config, "sign in").unwrap_err().to_string();
        assert!(error.contains("org_a"), "{error}");
    }

    #[tokio::test]
    async fn logout_makes_the_next_engine_start_local() {
        let dir = tempfile::tempdir().unwrap();
        let config = config(dir.path());
        let session = dir.path().join("session.json");
        std::fs::write(
            &session,
            r#"{"refreshToken":"refresh-1","user":{"id":"user-1","email":"user@example.com"},"orgId":"org-1"}"#,
        )
        .unwrap();
        let before = Engine::build_auth(&config).await;
        assert_eq!(
            Engine::initial_workspace_scope(&before),
            WorkspaceScope::Synced
        );

        logout(config.clone()).await.unwrap();

        assert!(!session.exists());
        let after = Engine::build_auth(&config).await;
        assert_eq!(
            Engine::initial_workspace_scope(&after),
            WorkspaceScope::Local
        );
    }
}
