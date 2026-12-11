import type { VaultRpc } from "../vault/src/api";
import type { AccountPurgeParams, OrgPurgeParams } from "./account-purge";
import type { CloudAccount, LifecycleParams, ProvisionParams } from "./cloud/cloud-account";
import type { CloudIndex } from "./cloud/cloud-index";
import type { OrgRoom } from "./org-room";

export interface Env {
  SESSION_ROOMS: DurableObjectNamespace;
  DEVICE_ROOMS: DurableObjectNamespace;
  PREVIEW_ROOMS: DurableObjectNamespace;
  /** Per-user workspace registries (`reg1/{orgId}/{userId}`) — the row-table
   * replacement for the Loro workspace doc (docs/registry-sync.md). */
  REGISTRY_ROOMS: DurableObjectNamespace;
  /** chat2 session rooms (`chat2/{chatId}`) — dumb authenticated log relays
   * replacing SessionRoom's loro-aware s2 rooms (docs/chat2-sync.md). */
  CHAT_ROOMS: DurableObjectNamespace;
  /** Per-organization control plane (`org1/{orgId}`; org-room.ts). */
  ORG_ROOMS: DurableObjectNamespace<OrgRoom>;
  BLOBS: R2Bucket;
  /** Per-user limits on attachment bytes stored and not yet collected by a
   * Cloud machine (attachment-blobs.ts). Unset ⇒ 1 GiB and 500 files. */
  ATTACHMENT_QUOTA_BYTES?: string;
  ATTACHMENT_QUOTA_OBJECTS?: string;
  /** Release artifacts (headless tarballs, dmgs, latest.txt) served at
   * /releases/* for the curl-install flow. */
  RELEASES: R2Bucket;
  /** The hosted model list this deployment serves at /models/v1.json
   * (src/model-list.ts): "staging", or unset for none (404). */
  MODEL_LIST?: string;
  WORKOS_CLIENT_ID: string;
  /** "workos" (verify AuthKit JWTs) or "dev" (bearer == userId, never prod). */
  AUTH_MODE: string;
  /** "1": ChatRoom also stores its head on every push. Set this and wait out
   * one bookkeeping flush (5 min) before rolling back past the release that
   * derives the head from the rows: older code reads the stored copy, and a
   * stale one collides on `rows.seq`. */
  CHAT_ROOM_WRITE_THROUGH?: string;
  /** "1": RegistryRoom also stores its seq on every push. Set this and wait
   * out one bookkeeping flush (5 min) before rolling back past the release
   * that derives the seq from the rows: older code reads the stored copy,
   * and a stale one would stamp new rows below cursors clients already hold. */
  REGISTRY_ROOM_WRITE_THROUGH?: string;
  /** Who the chat rooms offer the relay layer to (docs/design/relay-layer.md): "1" for
   * everyone, or a comma-separated list of user ids. Empty, nothing changes at all. */
  CHAT_RELAY_LAYER?: string;
  /** Optional overrides for the WorkOS trust anchor. */
  WORKOS_ISSUER?: string;
  WORKOS_JWKS_URL?: string;
  /** WorkOS secret API key (wrangler secret) — powers the absorbed /auth/*
   * routes (code exchange, refresh, orgs). Unset ⇒ those routes answer 501,
   * matching the old apps/server dev-mode behavior. */
  WORKOS_API_KEY?: string;
  /** Signing secret of the WorkOS webhook endpoint `https://<edge>/workos/webhook`
   * (wrangler secret), subscribed to created/updated/deleted of user,
   * organization and organization_membership. Unset ⇒ that route answers 503
   * and WorkOS retries. */
  WORKOS_WEBHOOK_SECRET?: string;
  /** Every WorkOS user and organization, with members (`users1`; user-directory.ts). */
  USER_DIRECTORY?: DurableObjectNamespace<import("./user-directory").UserDirectory>;
  /** APNs auth key (contents of AuthKey_XXXX.p8, wrangler secret) and its
   * key id. Unset ⇒ session notifications are decided and logged, not sent. */
  APNS_KEY_P8?: string;
  APNS_KEY_ID?: string;
  /** Apple team id and the app's bundle id (defaults: the Zeron iOS app). */
  APNS_TEAM_ID?: string;
  APNS_TOPIC?: string;

  // ── Cloud device (docs/design/cloud-device.md). Every binding is optional:
  //    deployments without them (the dev/test wrangler configs) answer
  //    `available: false` / 503 on the Cloud routes and nothing else changes.
  /** Per-user Cloud account: projects, sessions, metering (`cloud1/{orgId}/{userId}`). */
  CLOUD_ACCOUNTS?: DurableObjectNamespace<CloudAccount>;
  /** The billing walk list (`index1`). */
  CLOUD_INDEX?: DurableObjectNamespace<CloudIndex>;
  CLOUD_PROVISION?: Workflow<ProvisionParams>;
  CLOUD_WAKE?: Workflow<LifecycleParams>;
  CLOUD_SLEEP?: Workflow<LifecycleParams>;
  CLOUD_DELETE?: Workflow<LifecycleParams>;
  ACCOUNT_PURGE?: Workflow<AccountPurgeParams>;
  ORG_PURGE?: Workflow<OrgPurgeParams>;
  /** zeron-vault's `VaultApi` entrypoint (service binding; no HTTP). */
  VAULT?: VaultRpc;
  /** Provider for NEW Cloud sandboxes (cloud/providers): "boat" (default)
   * or "fake" (in-memory, local dev only). */
  SANDBOX_PROVIDER?: string;
  /** Sandbox auto-stop, seconds; unset = none (idle sleep is ours). Needed
   * when the provider account forces auto-stop (Boat trial: ≤7200). */
  CLOUD_TTL_SECONDS?: string;
  /** Boat API key (secret). Needs sandbox.create/read/update/stop/resume/
   * delete + exec + usage read. Unset ⇒ the Boat provider is unavailable. */
  BOAT_API_KEY?: string;
  /** Default `https://boat.dev/api/v1`. */
  BOAT_API_BASE?: string;
  /** Idle minutes before an unused Cloud session sleeps (default 20). */
  CLOUD_IDLE_MINUTES?: string;
  /** Seconds before a wake reads `slow` and a stuck resume is kicked (default 45). */
  CLOUD_WAKE_SLOW_SECONDS?: string;
  /** Credits a user gets the first time they turn Cloud on (default 0). */
  CLOUD_STARTING_CREDITS?: string;
  /** Provider billable seconds per credit from `CLOUD_CREDIT_RATE_FROM` on:
   * what the provider bills for a minute of a small machine, so a credit is a
   * minute of it. Larger machines scale by the provider's multiplier. */
  CLOUD_CREDIT_SECONDS?: string;
  /** The first UTC day (`YYYY-MM-DD`) charged at `CLOUD_CREDIT_SECONDS`; every
   * day before it stays at 60. Anything else means no cutover: every day at
   * 60, whatever `CLOUD_CREDIT_SECONDS` says. */
  CLOUD_CREDIT_RATE_FROM?: string;
  /** Stripe (cloud/stripe.ts): API key, webhook signing secret and the
   * Price ids of the monthly plans and the credit pack. Billing reads as
   * unavailable until all are set. */
  STRIPE_SECRET_KEY?: string;
  STRIPE_WEBHOOK_SECRET?: string;
  STRIPE_PRICE_BASE?: string;
  STRIPE_PRICE_PRO?: string;
  STRIPE_PRICE_MAX?: string;
  STRIPE_PRICE_CREDITS?: string;
  /** The Billing Portal configuration Cloud's customers get (its plans,
   * switching, cancelling). Unset ⇒ the account's default portal. */
  STRIPE_PORTAL_CONFIGURATION?: string;
  /** Stripe API origin override (tests point it at a fake). */
  STRIPE_API_URL?: string;
  /** Origin session engines talk to; default = the creating request's
   * origin. For dev tunnels. */
  CLOUD_EDGE_URL?: string;
  /** Most sessions awake at once per user (default 5). */
  CLOUD_MAX_AWAKE?: string;
  /** Most Cloud sessions (awake or asleep, each keeping its sandbox) per user
   * (default 50). */
  CLOUD_MAX_SESSIONS?: string;
  /** Who Cloud is offered to: `everyone`, or WorkOS user/org ids separated
   * by commas or spaces. Anyone else reads Cloud as unavailable, so every
   * client hides it. Unset ⇒ nobody (everyone under AUTH_MODE=dev). A
   * secret, so it changes without a deploy. */
  CLOUD_ACCESS?: string;
  /** Named provider snapshot new session sandboxes start from (engine
   * pre-installed, no identity). Unset ⇒ a blank machine + install. */
  CLOUD_TEMPLATE?: string;
  /** Where session machines check their repository out (default
   * `/home/user`); a local stack whose machines are processes on one
   * computer points it at a scratch folder (scripts/cloud-dev.sh). */
  CLOUD_PROJECTS_ROOT?: string;
  /** Machine size for new sessions without a default of their own: small · default · large · xlarge. */
  CLOUD_MACHINE?: string;
  /** ES256 JWK (JSON) pair for runner JWTs (secrets). */
  RUNNER_JWT_PRIVATE_KEY?: string;
  RUNNER_JWT_PUBLIC_KEY?: string;
  /** Operator bearer for /admin/cloud/usage (secret). Unset ⇒ route 404s. */
  ADMIN_TOKEN?: string;
  /** Who may sign into the admin dashboard (`admin.zeron.sh`) with a WorkOS
   * account: WorkOS user ids (`user_…`), emails (`alice@zeron.sh`), domains
   * (`@zeron.sh`), or WorkOS org ids (`org_…`) separated by commas or spaces.
   * Unset ⇒ nobody (everyone under AUTH_MODE=dev). Set as a Worker secret/var
   * in Cloudflare so access changes take effect immediately without a deploy. */
  ADMIN_ACCESS?: string;
  ZERON_SUPERADMIN?: string;
  /** HMAC signing secret for `admin.zeron.sh` session cookies (wrangler secret).
   * When unset, derives a domain-separated key from WORKOS_API_KEY / ADMIN_TOKEN. */
  ADMIN_SESSION_SECRET?: string;
  /** D1 database storing error/crash issues, events, and FTS5 search index
   * (migrations/0001_errors.sql). Optional until provisioned. */
  ERRORS_DB?: D1Database;
  /** Per-review Durable Object running the custom PR review harness + on-demand Boat.dev VM. */
  PR_REVIEWERS?: DurableObjectNamespace<import("./pr-reviewer-do").PrReviewer>;
  /** Optional GitHub App webhook HMAC-SHA256 secret for POST /webhooks/github auto-sync. */
  GITHUB_WEBHOOK_SECRET?: string;
  /** Optional registered OpenAI "Sign in with ChatGPT" OAuth client ID (`oaiapp_...`) for
   * 1-click web callback on `admin.zeron.sh/connections/chatgpt/siwc/callback`. When unset,
   * Zeron Admin uses OpenAI's official `dynamic_agent_client` SIWC registration flow. */
  OPENAI_SIWC_CLIENT_ID?: string;
  /** Optional confidential client secret for a pre-registered Sign in with ChatGPT web app. */
  OPENAI_SIWC_CLIENT_SECRET?: string;
  /** Error ingest rate limit per client IP (POST /telemetry/errors). Unset ⇒ unlimited. */
  ERROR_INGEST?: RateLimit;
  /** Days to retain raw `error_events` rows in D1 (default 90). */
  ERROR_RETENTION_DAYS?: string;
  /** Public card reads per client IP (card-gate.ts). Unset ⇒ unlimited. */
  CARD_READS?: RateLimit;
  /** The cards' still pictures (card-image.ts), keyed by the public card. */
  CARD_IMAGES?: R2Bucket;
  /** Browser Run, which draws a card's picture from its player page. Unset ⇒
   * pictures not yet in CARD_IMAGES answer 404. */
  BROWSER?: Fetcher;
  /** Cloudflare Workers Static Assets binding (`public/card/*`, `public/admin/*`). */
  ASSETS?: Fetcher;
}

/** APNs settings, when push is set up for this deployment. */
export const apnsConfig = (env: Env) =>
  env.APNS_KEY_P8 && env.APNS_KEY_ID
    ? {
        keyP8: env.APNS_KEY_P8,
        keyId: env.APNS_KEY_ID,
        teamId: env.APNS_TEAM_ID ?? "5XY3M483YQ",
        topic: env.APNS_TOPIC ?? "sh.zeron.ios"
      }
    : undefined;

/** Header the Worker stamps on requests it forwards into DOs after verifying
 * the caller's JWT. DOs trust it blindly — they are only reachable through
 * the Worker (design §2: "DO never sees an unauthenticated frame"). */
export const AUTH_USER_HEADER = "x-zeron-auth-user";
/** Worker-controlled, like the user header: the caller's org, for a chat room
 * that has to ask the registry who hosts its chat. */
export const AUTH_ORG_HEADER = "x-zeron-auth-org";
/** Worker-controlled: whether the authenticated org member holds admin role.
 * Stripped on inbound forwards so only Worker routes may assert it. */
export const AUTH_ORG_ADMIN_HEADER = "x-zeron-auth-org-admin";

/** Header the Worker stamps on requests forwarded into workspace-doc rooms
 * (`ws/{orgId}`). Membership (JWT org claim == orgId) is enforced at the
 * Worker; the SessionRoom DO sees this and skips its per-chat
 * claim-on-first-join ownership discipline for the room. */
export const ROOM_KIND_HEADER = "x-zeron-room-kind";

/** Header the Worker stamps on every DO forward made with a RUNNER bearer
 * (the Cloud device): the verified device id from the runner JWT's `dev`
 * claim. Always stripped from inbound requests first, so only the Worker can
 * assert it. RegistryRoom restricts such callers to rows their device owns
 * (registry-runner.ts). */
export const RUNNER_DEVICE_HEADER = "x-zeron-runner-device";

/** Companion of RUNNER_DEVICE_HEADER: the runner's account (logical Cloud
 * device, JWT `cld`). A session runner may read its account's project
 * spaces. Same strip-then-stamp discipline. */
export const RUNNER_ACCOUNT_HEADER = "x-zeron-runner-account";

/** Companion of RUNNER_DEVICE_HEADER on a forward into another chat's or
 * device's room that the runner reaches only through its session's
 * `devices` reach: the revocation epoch the registry admitted it at
 * (runner-revocation.ts). Same strip-then-stamp discipline. */
export const RUNNER_EPOCH_HEADER = "x-zeron-runner-epoch";

/** Header the Worker stamps on a device-room client dial whose calling device
 * it verified (device-link.ts): a runner's own device, or a device that
 * proved possession of its registered plugin key. DeviceRoom puts it on every
 * frame that client relays (`fromDevice`). Same strip-then-stamp discipline. */
export const CALLER_DEVICE_HEADER = "x-zeron-caller-device";
