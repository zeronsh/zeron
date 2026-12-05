use std::collections::HashMap;
use std::time::Duration;

pub const MIN_TOKENS: u64 = 200_000;

pub const LEAD: Duration = Duration::from_secs(2 * 60);

pub const MIN_TTL_WORTH_COMPACTING_SECS: u64 = 60 * 60;

pub const COMPACT_PROMPT: &str = "/compact";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Overrides {
    pub after: Option<Duration>,
    pub min_tokens: Option<u64>,
}

impl Overrides {
    pub fn from_env() -> Self {
        let num = |name: &str| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.trim().parse::<u64>().ok())
        };
        Self {
            after: num("ZERON_IDLE_COMPACT_AFTER_MS").map(Duration::from_millis),
            min_tokens: num("ZERON_IDLE_COMPACT_MIN_TOKENS"),
        }
    }

    pub fn min_tokens(self) -> u64 {
        self.min_tokens.unwrap_or(MIN_TOKENS)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheClock {
    request_started: Option<i64>,
    ttl_secs: Option<u64>,
    expires_at: Option<i64>,
}

impl CacheClock {
    pub fn request_started(&mut self, at_ms: i64) {
        self.request_started = Some(at_ms);
    }

    pub fn usage(&mut self, ttl_secs: Option<u64>) {
        if ttl_secs.is_some() {
            self.ttl_secs = ttl_secs;
        }
        if let (Some(start), Some(ttl)) = (self.request_started, self.ttl_secs) {
            self.expires_at = Some(start + (ttl as i64) * 1000);
        }
    }

    pub fn expires_at(&self) -> Option<i64> {
        self.expires_at
    }

    pub fn ttl_secs(&self) -> Option<u64> {
        self.ttl_secs
    }

    pub fn request_started_at(&self) -> Option<i64> {
        self.request_started
    }
}

pub fn fire_at(clock: &CacheClock, overrides: Overrides) -> Option<i64> {
    if let Some(after) = overrides.after {
        return Some(clock.request_started_at()? + after.as_millis() as i64);
    }
    if clock.ttl_secs()? < MIN_TTL_WORTH_COMPACTING_SECS {
        return None;
    }
    Some(clock.expires_at()? - LEAD.as_millis() as i64)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    pub setting_on: bool,
    pub chat_choice: Option<bool>,
    pub claude: bool,
    pub tokens: Option<u64>,
    pub min_tokens: u64,
    pub child: bool,
    pub archived: bool,
    pub awaiting_input: bool,
    pub background: bool,
    pub queued: bool,
    pub turn_running: bool,
    pub cache_expired: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    Off,
    NotClaude,
    Small,
    Child,
    Archived,
    Question,
    Background,
    Queued,
    Running,
    Expired,
}

pub fn eligible(facts: &Facts) -> Result<(), Skip> {
    if !facts.chat_choice.unwrap_or(facts.setting_on) {
        return Err(Skip::Off);
    }
    if !facts.claude {
        return Err(Skip::NotClaude);
    }
    if facts.child {
        return Err(Skip::Child);
    }
    if facts.archived {
        return Err(Skip::Archived);
    }
    if facts.tokens.is_none_or(|t| t < facts.min_tokens) {
        return Err(Skip::Small);
    }
    if facts.turn_running {
        return Err(Skip::Running);
    }
    if facts.awaiting_input {
        return Err(Skip::Question);
    }
    if facts.background {
        return Err(Skip::Background);
    }
    if facts.queued {
        return Err(Skip::Queued);
    }
    if facts.cache_expired {
        return Err(Skip::Expired);
    }
    Ok(())
}

#[derive(Default)]
pub struct IdleCompactions {
    clocks: HashMap<String, CacheClock>,
    armed: HashMap<String, Armed>,
    generation: u64,
}

struct Armed {
    generation: u64,
    at_ms: i64,
    task: tokio::task::AbortHandle,
}

impl IdleCompactions {
    pub fn clock(&mut self, chat_id: &str) -> &mut CacheClock {
        self.clocks.entry(chat_id.to_owned()).or_default()
    }

    pub fn peek(&self, chat_id: &str) -> Option<CacheClock> {
        self.clocks.get(chat_id).copied()
    }

    pub fn next_generation(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    pub fn arm(
        &mut self,
        chat_id: &str,
        generation: u64,
        at_ms: i64,
        task: tokio::task::AbortHandle,
    ) {
        if let Some(old) = self.armed.insert(
            chat_id.to_owned(),
            Armed {
                generation,
                at_ms,
                task,
            },
        ) {
            old.task.abort();
        }
    }

    pub fn armed_at(&self, chat_id: &str) -> Option<i64> {
        self.armed.get(chat_id).map(|a| a.at_ms)
    }

    pub fn take_fired(&mut self, chat_id: &str, generation: u64) -> bool {
        match self.armed.get(chat_id) {
            Some(armed) if armed.generation == generation => {
                self.armed.remove(chat_id);
                true
            }
            _ => false,
        }
    }

    pub fn disarm(&mut self, chat_id: &str) {
        if let Some(armed) = self.armed.remove(chat_id) {
            armed.task.abort();
        }
    }

    pub fn disarm_all(&mut self) {
        for (_, armed) in self.armed.drain() {
            armed.task.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60 * 1000;

    fn eligible_facts() -> Facts {
        Facts {
            setting_on: true,
            chat_choice: None,
            claude: true,
            tokens: Some(240_000),
            min_tokens: MIN_TOKENS,
            ..Facts::default()
        }
    }

    #[test]
    fn the_cache_expires_an_hour_after_the_request_started_not_after_its_reply() {
        let mut clock = CacheClock::default();
        clock.request_started(1_000_000);
        clock.usage(Some(MIN_TTL_WORTH_COMPACTING_SECS));
        assert_eq!(clock.expires_at(), Some(1_000_000 + 60 * MIN));
        assert_eq!(
            fire_at(&clock, Overrides::default()),
            Some(1_000_000 + 58 * MIN)
        );
    }

    #[test]
    fn a_cache_read_carries_the_lifetime_before_it_and_refreshes_it() {
        let mut clock = CacheClock::default();
        clock.request_started(0);
        clock.usage(Some(MIN_TTL_WORTH_COMPACTING_SECS));
        clock.request_started(30 * MIN);
        clock.usage(None);
        assert_eq!(clock.ttl_secs(), Some(MIN_TTL_WORTH_COMPACTING_SECS));
        assert_eq!(clock.expires_at(), Some(90 * MIN));
        assert_eq!(fire_at(&clock, Overrides::default()), Some(88 * MIN));
    }

    #[test]
    fn a_five_minute_cache_or_none_known_arms_nothing() {
        let mut clock = CacheClock::default();
        clock.request_started(0);
        clock.usage(Some(5 * 60));
        assert_eq!(clock.expires_at(), Some(5 * MIN));
        assert_eq!(fire_at(&clock, Overrides::default()), None);
        let mut unknown = CacheClock::default();
        unknown.request_started(0);
        unknown.usage(None);
        assert_eq!(unknown.expires_at(), None);
        assert_eq!(fire_at(&unknown, Overrides::default()), None);
        let mut clock = CacheClock::default();
        clock.request_started(0);
        clock.usage(Some(MIN_TTL_WORTH_COMPACTING_SECS));
        clock.request_started(MIN);
        clock.usage(Some(5 * 60));
        assert_eq!(fire_at(&clock, Overrides::default()), None);
    }

    #[test]
    fn the_override_fires_after_the_request_whatever_the_cache() {
        let mut clock = CacheClock::default();
        clock.request_started(10_000);
        clock.usage(Some(5 * 60));
        let overrides = Overrides {
            after: Some(Duration::from_secs(20)),
            min_tokens: Some(1_000),
        };
        assert_eq!(fire_at(&clock, overrides), Some(30_000));
        assert_eq!(overrides.min_tokens(), 1_000);
        assert_eq!(Overrides::default().min_tokens(), MIN_TOKENS);
    }

    #[test]
    fn eligibility_needs_every_rule() {
        assert_eq!(eligible(&eligible_facts()), Ok(()));
        let cases: Vec<(Facts, Skip)> = vec![
            (
                Facts {
                    setting_on: false,
                    ..eligible_facts()
                },
                Skip::Off,
            ),
            (
                Facts {
                    chat_choice: Some(false),
                    ..eligible_facts()
                },
                Skip::Off,
            ),
            (
                Facts {
                    claude: false,
                    ..eligible_facts()
                },
                Skip::NotClaude,
            ),
            (
                Facts {
                    tokens: Some(199_999),
                    ..eligible_facts()
                },
                Skip::Small,
            ),
            (
                Facts {
                    tokens: None,
                    ..eligible_facts()
                },
                Skip::Small,
            ),
            (
                Facts {
                    child: true,
                    ..eligible_facts()
                },
                Skip::Child,
            ),
            (
                Facts {
                    archived: true,
                    ..eligible_facts()
                },
                Skip::Archived,
            ),
            (
                Facts {
                    awaiting_input: true,
                    ..eligible_facts()
                },
                Skip::Question,
            ),
            (
                Facts {
                    background: true,
                    ..eligible_facts()
                },
                Skip::Background,
            ),
            (
                Facts {
                    queued: true,
                    ..eligible_facts()
                },
                Skip::Queued,
            ),
            (
                Facts {
                    turn_running: true,
                    ..eligible_facts()
                },
                Skip::Running,
            ),
            (
                Facts {
                    cache_expired: true,
                    ..eligible_facts()
                },
                Skip::Expired,
            ),
        ];
        for (facts, skip) in cases {
            assert_eq!(eligible(&facts), Err(skip), "{facts:?}");
        }
        assert_eq!(
            eligible(&Facts {
                tokens: Some(MIN_TOKENS),
                ..eligible_facts()
            }),
            Ok(())
        );
    }

    #[test]
    fn the_chats_own_choice_overrides_the_setting() {
        let on_here = Facts {
            setting_on: false,
            chat_choice: Some(true),
            ..eligible_facts()
        };
        assert_eq!(eligible(&on_here), Ok(()));
        let off_here = Facts {
            setting_on: true,
            chat_choice: Some(false),
            ..eligible_facts()
        };
        assert_eq!(eligible(&off_here), Err(Skip::Off));
    }

    #[tokio::test]
    async fn a_timer_fires_once_and_a_newer_one_replaces_it() {
        let mut timers = IdleCompactions::default();
        let task = || tokio::spawn(std::future::pending::<()>()).abort_handle();
        let first = timers.next_generation();
        let first_task = task();
        timers.arm("c", first, 100, first_task.clone());
        assert_eq!(timers.armed_at("c"), Some(100));
        let second = timers.next_generation();
        timers.arm("c", second, 200, task());
        tokio::task::yield_now().await;
        assert!(first_task.is_finished());
        assert!(!timers.take_fired("c", first));
        assert!(timers.take_fired("c", second));
        assert!(!timers.take_fired("c", second));
        assert_eq!(timers.armed_at("c"), None);
    }
}
