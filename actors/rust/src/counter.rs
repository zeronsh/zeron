use std::sync::Arc;

use anyhow::{Context, Result};
use async_trait::async_trait;
use rivetkit::{Action, Actor, ActorConfig, BindParam, ColumnValue, Ctx, Event, Handler, Registry};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

pub const NAME: &str = "counter";

#[derive(Default)]
pub struct Counter {
	writes: Mutex<()>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Increment {
	pub amount: i64,
}

impl Action for Increment {
	type Output = i64;
	const NAME: &'static str = "increment";
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GetCount;

impl Action for GetCount {
	type Output = i64;
	const NAME: &'static str = "getCount";
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Reset;

impl Action for Reset {
	type Output = i64;
	const NAME: &'static str = "reset";
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CountChanged {
	pub count: i64,
}

impl Event for CountChanged {
	const NAME: &'static str = "countChanged";
}

pub fn register(registry: &mut Registry) {
	registry.register_actor_with::<Counter>(
		NAME,
		ActorConfig {
			name: Some("Counter".to_owned()),
			icon: Some("calculator".to_owned()),
			..ActorConfig::default()
		},
	);
}

#[async_trait]
impl Actor for Counter {
	type Input = ();
	type Actions = (Increment, GetCount, Reset);
	type Events = (CountChanged,);
	type ConnParams = ();
	type Action = ();

	async fn create(ctx: &Ctx<Self>) -> Result<Self> {
		ctx.sql()
			.exec("CREATE TABLE IF NOT EXISTS counter (id INTEGER PRIMARY KEY CHECK (id = 1), count INTEGER NOT NULL)")
			.await?;
		ctx.sql()
			.run("INSERT OR IGNORE INTO counter (id, count) VALUES (1, 0)", None)
			.await?;
		Ok(Self::default())
	}
}

impl Handler<Increment> for Counter {
	async fn handle(self: Arc<Self>, ctx: Ctx<Self>, action: Increment) -> Result<i64> {
		self.set_count(
			&ctx,
			"UPDATE counter SET count = count + ? WHERE id = 1 RETURNING count",
			vec![BindParam::Integer(action.amount)],
		)
		.await
	}
}

impl Handler<GetCount> for Counter {
	async fn handle(self: Arc<Self>, ctx: Ctx<Self>, _: GetCount) -> Result<i64> {
		query_count(&ctx, "SELECT count FROM counter WHERE id = 1", Vec::new()).await
	}
}

impl Handler<Reset> for Counter {
	async fn handle(self: Arc<Self>, ctx: Ctx<Self>, _: Reset) -> Result<i64> {
		self.set_count(&ctx, "UPDATE counter SET count = 0 WHERE id = 1 RETURNING count", Vec::new())
			.await
	}
}

impl Counter {
	async fn set_count(&self, ctx: &Ctx<Self>, sql: &str, params: Vec<BindParam>) -> Result<i64> {
		let _write = self.writes.lock().await;
		let count = query_count(ctx, sql, params).await?;
		ctx.emit(CountChanged { count })?;
		Ok(count)
	}
}

async fn query_count(ctx: &Ctx<Counter>, sql: &str, params: Vec<BindParam>) -> Result<i64> {
	let result = ctx.sql().query(sql, Some(params)).await?;
	match result.rows.first().and_then(|row| row.first()) {
		Some(ColumnValue::Integer(count)) => Ok(*count),
		other => Err(anyhow::anyhow!("expected an integer count, got {other:?}")).context(sql.to_owned()),
	}
}
