use std::convert::Infallible;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use futures::Stream;
use rivetkit::client::connection::ConnectionStatus;
use rivetkit::client::{Client, ClientConfig};
use rivetkit::{TypedActorConnection, TypedActorHandle, TypedClientExt};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tracing_subscriber::EnvFilter;
use zeron_actors::counter::{self, CountChanged, Counter, GetCount, Increment, Reset};

const PAGE: &str = include_str!("../../demo/index.html");
const COUNTER: &str = include_str!("../../demo/counter.html");
const INVALID_NAME: &str = "counter names are 1-64 letters, digits, dashes or underscores";

#[tokio::main]
async fn main() -> ExitCode {
	tracing_subscriber::fmt()
		.with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
		.init();

	let Ok(endpoint) = std::env::var("RIVET_ENDPOINT") else {
		tracing::error!("RIVET_ENDPOINT is not set");
		return ExitCode::FAILURE;
	};
	let client = Client::new(ClientConfig::new(endpoint));
	let port = std::env::var("PORT")
		.ok()
		.and_then(|port| port.parse().ok())
		.unwrap_or(3000u16);

	let router = Router::new()
		.route("/", get(index))
		.route("/health", get(|| async { "ok" }))
		.route("/counter", get(fragment))
		.route(
			"/api/counters/{name}",
			get(get_count)
				.post(increment)
				.delete(reset)
				.fallback(|| async { ApiError::new(StatusCode::METHOD_NOT_ALLOWED, "use GET, POST or DELETE") }),
		)
		.route("/api/counters/{name}/events", get(events))
		.fallback(|| async { (StatusCode::NOT_FOUND, "not found") })
		.with_state(client);

	let listener = match tokio::net::TcpListener::bind(("0.0.0.0", port)).await {
		Ok(listener) => listener,
		Err(error) => {
			tracing::error!("listen failed: {error}");
			return ExitCode::FAILURE;
		}
	};
	tracing::info!("listening on :{port}");
	if let Err(error) = axum::serve(listener, router).await {
		tracing::error!("serve failed: {error}");
		return ExitCode::FAILURE;
	}
	ExitCode::SUCCESS
}

async fn index() -> Html<String> {
	Html(PAGE.replacen("{{counter}}", &counter_fragment("default"), 1))
}

#[derive(Deserialize)]
struct NameQuery {
	#[serde(default)]
	name: String,
}

async fn fragment(Query(query): Query<NameQuery>) -> Result<Html<String>, ApiError> {
	let name = checked(query.name)?;
	Ok(Html(counter_fragment(&name)))
}

fn counter_fragment(name: &str) -> String {
	COUNTER.replace("{{name}}", name)
}

#[derive(Serialize)]
struct CountResponse {
	name: String,
	count: i64,
}

#[derive(Deserialize)]
struct IncrementRequest {
	#[serde(default = "one")]
	amount: i64,
}

fn one() -> i64 {
	1
}

async fn get_count(State(client): State<Client>, Path(name): Path<String>) -> Result<Json<CountResponse>, ApiError> {
	let name = checked(name)?;
	let count = handle(&client, &name)?.call(GetCount).await.map_err(|error| ApiError::rivet(&name, error))?;
	Ok(Json(CountResponse { name, count }))
}

async fn increment(
	State(client): State<Client>,
	Path(name): Path<String>,
	body: Bytes,
) -> Result<Json<CountResponse>, ApiError> {
	let name = checked(name)?;
	let request = if body.is_empty() {
		IncrementRequest { amount: 1 }
	} else {
		serde_json::from_slice(&body).map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "expected {\"amount\": number}"))?
	};
	let count = handle(&client, &name)?
		.call(Increment { amount: request.amount })
		.await
		.map_err(|error| ApiError::rivet(&name, error))?;
	Ok(Json(CountResponse { name, count }))
}

async fn reset(State(client): State<Client>, Path(name): Path<String>) -> Result<Json<CountResponse>, ApiError> {
	let name = checked(name)?;
	let count = handle(&client, &name)?.call(Reset).await.map_err(|error| ApiError::rivet(&name, error))?;
	Ok(Json(CountResponse { name, count }))
}

async fn events(
	State(client): State<Client>,
	Path(name): Path<String>,
) -> Result<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>, ApiError> {
	let name = checked(name)?;
	let conn = handle(&client, &name)?.connect();
	let (sender, receiver) = mpsc::unbounded_channel();
	let relay = Arc::new(Relay {
		sender,
		delivered: Mutex::new(false),
	});

	conn.on::<CountChanged>({
		let relay = relay.clone();
		move |changed| relay.changed(changed.count)
	})
	.await;
	conn.inner()
		.on_status_change({
			let relay = relay.clone();
			move |status| {
				if matches!(status, ConnectionStatus::Disconnected | ConnectionStatus::Idle) {
					relay.close();
				}
			}
		})
		.await;

	let subscription = Subscription { conn, receiver };
	match subscription.conn.call(GetCount).await {
		Ok(count) => relay.initial(count),
		Err(error) => return Err(ApiError::rivet(&name, error)),
	}

	let stream = futures::stream::unfold(subscription, |mut subscription| async move {
		let count = subscription.receiver.recv().await??;
		Some((Ok(SseEvent::default().event("count").data(count.to_string())), subscription))
	});
	Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

struct Relay {
	sender: mpsc::UnboundedSender<Option<i64>>,
	delivered: Mutex<bool>,
}

impl Relay {
	fn changed(&self, count: i64) {
		let mut delivered = self.delivered.lock().unwrap();
		*delivered = true;
		let _ = self.sender.send(Some(count));
	}

	fn initial(&self, count: i64) {
		let delivered = self.delivered.lock().unwrap();
		if !*delivered {
			let _ = self.sender.send(Some(count));
		}
	}

	fn close(&self) {
		let _ = self.sender.send(None);
	}
}

struct Subscription {
	conn: TypedActorConnection<Counter>,
	receiver: mpsc::UnboundedReceiver<Option<i64>>,
}

impl Drop for Subscription {
	fn drop(&mut self) {
		let conn = self.conn.inner().clone();
		tokio::spawn(async move { conn.disconnect().await });
	}
}

fn handle(client: &Client, name: &str) -> Result<TypedActorHandle<Counter>, ApiError> {
	client
		.get_or_create_typed_default::<Counter>(counter::NAME, [name])
		.map_err(|error| ApiError::rivet(name, error))
}

fn checked(name: String) -> Result<String, ApiError> {
	let valid = (1..=64).contains(&name.len())
		&& name
			.chars()
			.all(|character| character.is_ascii_alphanumeric() || character == '-' || character == '_');
	if valid {
		Ok(name)
	} else {
		Err(ApiError::new(StatusCode::BAD_REQUEST, INVALID_NAME))
	}
}

struct ApiError {
	status: StatusCode,
	message: String,
}

impl ApiError {
	fn new(status: StatusCode, message: impl Into<String>) -> Self {
		Self {
			status,
			message: message.into(),
		}
	}

	fn rivet(name: &str, error: anyhow::Error) -> Self {
		tracing::error!("counter {name}: {error:#}");
		Self::new(StatusCode::BAD_GATEWAY, format!("{error:#}"))
	}
}

impl IntoResponse for ApiError {
	fn into_response(self) -> Response {
		#[derive(Serialize)]
		struct Body {
			error: String,
		}
		(self.status, Json(Body { error: self.message })).into_response()
	}
}
