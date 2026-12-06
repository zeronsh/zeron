use std::process::ExitCode;

use rivetkit::Registry;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
	tracing_subscriber::fmt()
		.with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
		.init();

	if std::env::var_os("RIVET_ENDPOINT").is_none() {
		tracing::error!("RIVET_ENDPOINT is not set");
		return ExitCode::FAILURE;
	}

	let mut registry = Registry::new();
	zeron_actors::counter::register(&mut registry);

	match registry.start().await {
		Ok(()) => ExitCode::SUCCESS,
		Err(error) => {
			tracing::error!("rivet: {error:#}");
			ExitCode::FAILURE
		}
	}
}
