use std::path::{Path, PathBuf};

use crate::{Channel, InstallKind, Offer, app_version, bundle_engine_version, channel, fetch_latest, offer};

pub async fn current_offer(edge_url: &str, install: &InstallKind) -> anyhow::Result<(Offer, crate::Manifest)> {
    let manifest = fetch_latest(edge_url).await?;
    let running_engine = match install {
        InstallKind::MacApp { bundle } => bundle_engine_version(bundle),
        _ => None,
    };
    let offer = offer(
        &manifest,
        app_version(),
        manifest.channel,
        running_engine.as_deref(),
        channel::macos_version(),
    );
    Ok((offer, manifest))
}

pub async fn stage_offer(
    edge_url: &str,
    data_dir: &Path,
    install: &InstallKind,
) -> anyhow::Result<(String, PathBuf)> {
    let (offer, manifest) = current_offer(edge_url, install).await?;
    match offer {
        Offer::Newer | Offer::Switch => {}
        Offer::Held(why) => anyhow::bail!(why),
        Offer::Current => anyhow::bail!("the release feed no longer offers a newer version"),
    }
    let staged = install.stage_desktop(edge_url, &manifest, data_dir).await?;
    Ok((manifest.version, staged))
}

pub fn choose_channel(data_dir: &Path, beta: bool) -> Result<Channel, String> {
    if beta && let Some(why) = channel::beta_unavailable() {
        return Err(why);
    }
    let chosen = if beta { Channel::Beta } else { Channel::Stable };
    channel::select(data_dir, chosen).map_err(|err| format!("Couldn't save the choice: {err}"))?;
    tracing::info!(channel = chosen.as_str(), "update channel chosen");
    Ok(chosen)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaving_beta_is_always_allowed() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(choose_channel(dir.path(), false), Ok(Channel::Stable));
        assert_eq!(channel::read(dir.path()).channel, Channel::Stable);
    }

    #[test]
    fn beta_needs_an_app_install() {
        let dir = tempfile::tempdir().unwrap();
        let refused = choose_channel(dir.path(), true).unwrap_err();
        assert!(refused.contains("Zeron app"), "{refused}");
        assert_eq!(channel::read(dir.path()).channel, Channel::Stable);
    }
}
