use zeron_rpc::{RpcError, methods};

pub const REMOTE_APPROVALS_SINCE: &str = "0.3.0";

pub fn too_old() -> String {
    format!(
        "That device's Zeron is too old to approve or install plugins from your other devices. \
         Update Zeron there to {REMOTE_APPROVALS_SINCE} or later, or allow it on that device."
    )
}

pub fn older_engine(target: &str, method: &str, error: RpcError) -> RpcError {
    let said = error.to_string();
    let older = match method {
        methods::REVIEW_PLUGIN => said.contains("only answered over this device's local IPC"),
        methods::DECIDE_PLUGIN => said.contains("only this device's own window can do that"),
        methods::STAGE_PLUGIN_PACKAGE => {
            matches!(error, RpcError::UnknownMethod(_)) || said.to_ascii_lowercase().contains("unknown method")
        }
        methods::INSTALL_PLUGIN => said.contains("Give a package file (`path`) or a link (`url`)"),
        _ => false,
    };
    if older {
        tracing::info!(device = target, method, "plugins: device's engine predates remote approvals: {said}");
        RpcError::Failed(too_old())
    } else {
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_device_s_refusal_says_which_version_it_needs() {
        for (method, error) in [
            (methods::REVIEW_PLUGIN, RpcError::Failed("ReviewPlugin is only answered over this device's local IPC".into())),
            (methods::DECIDE_PLUGIN, RpcError::Failed("DecidePlugin: only this device's own window can do that".into())),
            (methods::STAGE_PLUGIN_PACKAGE, RpcError::UnknownMethod("StagePluginPackage".into())),
            (methods::STAGE_PLUGIN_PACKAGE, RpcError::Failed("unknown method: StagePluginPackage".into())),
            (methods::INSTALL_PLUGIN, RpcError::Failed("Give a package file (`path`) or a link (`url`)".into())),
        ] {
            let said = older_engine("laptop", method, error).to_string();
            assert!(said.contains(REMOTE_APPROVALS_SINCE) && said.contains("Update Zeron there"), "{method}: {said}");
        }
        let away = older_engine("laptop", methods::DECIDE_PLUGIN, RpcError::Failed("transport: peer laptop: unreachable".into()));
        assert_eq!(away.to_string(), "transport: peer laptop: unreachable");
        let stale = older_engine("laptop", methods::DECIDE_PLUGIN, crate::plugins::reviews::needed("Allowing a plugin"));
        assert!(stale.to_string().starts_with("review:"), "{stale}");
    }
}
