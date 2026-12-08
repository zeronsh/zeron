import { DurableObject } from "cloudflare:workers";
import { isKeyProvider } from "./api";
import type {
  Grant,
  GithubDevicePoll,
  GithubRepoView,
  GithubDeviceStart,
  GithubInstallationView,
  GithubListingView,
  GithubUnavailableView,
  VaultAccountProfile,
  VaultAccountView,
  VaultProviderConnectionView,
  VaultMaterial,
  VaultProviderId,
  VaultResult,
  VaultUsageView
} from "./api";
import { keyId, loadKeyring, openJson, recordAad, seal, sealJson, VaultUnavailable, type Keyring } from "./crypto";
import type { AuditEntry } from "./devices";
import { randomId, utf8 } from "./encoding";
import type { Env } from "./env";
import { devicesStub } from "./names";
import { adapterFor } from "./providers";
import { isPurged, purgedFailure, wipe } from "./purge";
import { codexEmail } from "./providers/codex";
import { fetchGithubLogin, parseGithubToken, pollDeviceFlow, startDeviceFlow } from "./providers/github";
import {
  accountId,
  appJwt,
  findInstallation,
  installUrl,
  manageInstallationUrl,
  mintInstallationToken,
  repoAccess,
  revokeInstallationToken,
  revokeUserToken,
  type Revocation
} from "./providers/github-app";
import {
  filterRepos,
  isExactRepoQuery,
  listGithubBranches,
  listGithubRepos,
  mergeListings,
  resolveGithubRepoName,
  type FoundInstallation,
  type ListedRepo
} from "./providers/github-repos";
import { isObject, type FetchFn, type GrantMaterial, type ProviderAdapter } from "./providers/types";
import { fetchUsage, hasUsage } from "./providers/usage";
import { fail, ok, type VaultFailure } from "./result";

const SINGLE_USE_REFRESH: ReadonlySet<string> = new Set(["claude", "codex"]);
export const REFRESH_BACKOFF_MS = 60_000;
const MAX_FLOWS = 5;
const CANARY_KEEP = 60;
const CANARY_EXPIRY_WARNING_MS = 30 * 24 * 60 * 60_000;
const INSTALLATION_TOKEN_REUSE_MS = 15 * 60_000;
const MAX_ACCOUNTS = 20;
const MAX_GITHUB_LOGINS = 10;
const MAX_GITHUB_SESSIONS = 2000;
const MAX_LISTED_REPOS = 2000;
const REVOKE_RETRY_MS = 60_000;
const REVOKE_RETRY_MAX_MS = 60 * 60_000;
const REVOKE_USER_TOKEN_FOR_MS = 7 * 24 * 60 * 60_000;
const REVOKE_BATCH = 50;
const PROFILE_FIELD_MAX = 200;

type AccountKind = VaultAccountView["kind"];

type AccountRow = {
  slot: string;
  generation: number;
  status: string;
  kind: string;
  identity: string | null;
  account: string | null;
  profile: string | null;
  authorized_devices: string;
  envelope: string;
  created_at: number;
  updated_at: number;
  hard_expires_at: number | null;
  last_refresh_at: number | null;
  last_attempt_at: number | null;
  last_error: string | null;
  failures: number;
};

type GithubSessionRow = {
  device_id: string;
  repo: string;
  login: string;
  account: string | null;
  installation_id: number;
  created_at: number;
};

type RepoProbe =
  | {
      readonly kind: "reach";
      readonly login: string;
      readonly account: string | undefined;
      readonly generation: number;
      readonly material: GrantMaterial;
      readonly installation: FoundInstallation;
      readonly push: boolean;
    }
  | { readonly kind: "no_installation"; readonly accessToken: string }
  | { readonly kind: "no_repo" }
  | { readonly kind: "dead" }
  | { readonly kind: "flaky"; readonly failure: VaultFailure }
  | { readonly kind: "refused"; readonly failure: VaultFailure };

type LoginListing =
  | { readonly ok: true; readonly account: string | undefined; readonly repos: readonly ListedRepo[] }
  | { readonly ok: false; readonly failure: VaultFailure };

type FlowRow = {
  flow_id: string;
  envelope: string;
  interval_secs: number;
  expires_at: number;
  next_poll_at: number;
  authorized_devices: string;
};

type RefreshDone =
  | { readonly kind: "ok" }
  | { readonly kind: "reconnect"; readonly reason: string }
  | { readonly kind: "transient"; readonly reason: string };

export interface CanaryResult {
  readonly provider: VaultProviderId;
  readonly ok: boolean;
  readonly status: string;
  readonly at: number;
}

class RecordUnreadable extends Error {}

const parseDevices = (json: string): string[] => {
  try {
    const value: unknown = JSON.parse(json);
    return Array.isArray(value) ? value.filter((d): d is string => typeof d === "string") : [];
  } catch {
    return [];
  }
};

const parseProfile = (json: string | null): VaultAccountProfile => {
  if (!json) return {};
  try {
    const value: unknown = JSON.parse(json);
    return typeof value === "object" && value !== null ? cleanProfile(value as VaultAccountProfile) : {};
  } catch {
    return {};
  }
};

export const cleanProfile = (profile: VaultAccountProfile | undefined): VaultAccountProfile => {
  const out: Record<string, string> = {};
  for (const key of ["email", "displayName", "organization", "plan"] as const) {
    const value = profile?.[key];
    if (typeof value === "string" && value.trim() && value.length <= PROFILE_FIELD_MAX) out[key] = value.trim();
  }
  return out;
};

const KEY_NAME_MAX = 48;
const KEY_FRAGMENT = 8;
const KEY_PREFIXES = ["sk-", "sk_", "xai-", "aiza", "ghp_", "gho_", "ghu_", "ghs_", "github_pat_"];

const looksLikeAKey = (name: string): boolean =>
  name
    .split(/\s+/)
    .some(
      (word) =>
        KEY_PREFIXES.some((prefix) => word.toLowerCase().startsWith(prefix)) ||
        word.split(/[^A-Za-z0-9_-]/).some((run) => run.length >= 16)
    );

const holdsTheKey = (name: string, secret: unknown): boolean => {
  const key = isObject(secret) ? secret.key : undefined;
  if (typeof key !== "string" || key === "") return false;
  const squashed = [...name.replace(/\s+/g, "")];
  if (squashed.join("").includes(key)) return true;
  for (let i = 0; i + KEY_FRAGMENT <= squashed.length; i++) {
    if (key.includes(squashed.slice(i, i + KEY_FRAGMENT).join(""))) return true;
  }
  return false;
};

export const keyNameRefusal = (name: string | undefined, secret: unknown): string | undefined => {
  if (name === undefined) return undefined;
  if ([...name].length > KEY_NAME_MAX || /[\u0000-\u001f\u007f]/.test(name)) {
    return `a key's name is one short line, ${KEY_NAME_MAX} characters at most`;
  }
  if (looksLikeAKey(name) || holdsTheKey(name, secret)) return "that name looks like a key; give it a name instead";
  return undefined;
};

const flowAad = (userId: string, flowId: string): string => `${userId}|github|flow:${flowId}`;
const repoTokenKey = (installationId: number, repo: string, readOnly: boolean): string =>
  `${installationId}:${repo.toLowerCase()}:${readOnly ? "read" : "write"}`;
const mintedTokenAad = (userId: string, id: string): string => `${userId}|github|installation-token:${id}`;

type RevocationRow = {
  id: string;
  kind: string;
  envelope: string;
  aad: string;
  login: string | null;
  give_up_at: number;
  attempts: number;
  next_at: number;
};

const notInstalled = (owner: string, slug: string | undefined, targetId?: number): string =>
  `github_app_not_installed: The Zeron GitHub App isn't installed on ${owner}, or no GitHub account you connected can reach it` +
  (slug ? ` — install it at ${installUrl(slug, targetId)}` : "") +
  ", or connect the account that can in Settings → Cloud";

const loginKey = (row: Pick<AccountRow, "identity" | "slot">): string => row.identity ?? `slot:${row.slot}`;

const loginName = (account: string | null | undefined): string => account ?? "your GitHub account";

const needsReconnecting = (account: string | null | undefined): string =>
  `github_account_needs_reconnect: GitHub account ${loginName(account)} needs reconnecting. Reconnect it in Settings → Cloud, then send again.`;
const wasDisconnected = (account: string | null | undefined): string =>
  `github_account_disconnected: GitHub account ${loginName(account)} was disconnected, and this session uses it. Connect it again in Settings → Cloud, or start a new session.`;
const noLongerReaches = (account: string | null | undefined, repo: string): string =>
  `github_account_no_access: GitHub account ${loginName(account)} can't reach ${repo} any more, and this session uses it. Give it access on GitHub, or start a new session.`;

const hardExpired = (row: AccountRow, now: number): boolean =>
  row.hard_expires_at !== null && row.hard_expires_at <= now;

const statusOf = (row: AccountRow, now: number): "connected" | "needsReconnect" =>
  row.status === "connected" && !hardExpired(row, now) ? "connected" : "needsReconnect";

const kindOf = (provider: VaultProviderId, secret: unknown): AccountKind => {
  if (provider === "github") return "github";
  if (isKeyProvider(provider)) return "api-key";
  if (provider === "claude" && (secret as { kind?: string } | null)?.kind === "setup-token") return "setup-token";
  return "oauth";
};

const CANARY_SEVERITY = ["error", "needs_reconnect", "upstream", "expiring", "not_refreshable", "missing", "valid", "refreshed"];

export class VaultAccount extends DurableObject<Env> {
  private readonly sql: SqlStorage;
  private readonly fetchFn: FetchFn = (input, init) => fetch(input, init);
  private userId = "";
  private provider: VaultProviderId = "codex";
  private readonly refreshing = new Map<string, Promise<RefreshDone>>();
  private readonly polls = new Map<string, Promise<VaultResult<GithubDevicePoll>>>();

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.sql = ctx.storage.sql;
    this.sql.exec("CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)");
    this.sql.exec(
      `CREATE TABLE IF NOT EXISTS accounts (
        slot TEXT PRIMARY KEY,
        generation INTEGER NOT NULL,
        status TEXT NOT NULL,
        kind TEXT NOT NULL,
        identity TEXT,
        account TEXT,
        profile TEXT,
        authorized_devices TEXT NOT NULL,
        envelope TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL,
        hard_expires_at INTEGER,
        last_refresh_at INTEGER,
        last_attempt_at INTEGER,
        last_error TEXT,
        failures INTEGER NOT NULL DEFAULT 0
      )`
    );
    this.sql.exec(
      `CREATE TABLE IF NOT EXISTS github_flows (
        flow_id TEXT PRIMARY KEY,
        envelope TEXT NOT NULL,
        interval_secs INTEGER NOT NULL,
        expires_at INTEGER NOT NULL,
        next_poll_at INTEGER NOT NULL,
        authorized_devices TEXT NOT NULL,
        created_at INTEGER NOT NULL
      )`
    );
    this.sql.exec(
      "CREATE TABLE IF NOT EXISTS canary (seq INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL, ok INTEGER NOT NULL, status TEXT NOT NULL)"
    );
    this.sql.exec("DROP TABLE IF EXISTS installation_tokens");
    this.sql.exec("DROP TABLE IF EXISTS repo_tokens");
    this.sql.exec(
      `CREATE TABLE IF NOT EXISTS github_tokens (
        id TEXT PRIMARY KEY,
        key TEXT NOT NULL,
        login TEXT NOT NULL,
        installation_id INTEGER NOT NULL,
        envelope TEXT NOT NULL,
        expires_at INTEGER NOT NULL
      )`
    );
    this.sql.exec(
      `CREATE TABLE IF NOT EXISTS github_revocations (
        id TEXT PRIMARY KEY,
        kind TEXT NOT NULL,
        envelope TEXT NOT NULL,
        aad TEXT NOT NULL,
        login TEXT,
        give_up_at INTEGER NOT NULL,
        attempts INTEGER NOT NULL DEFAULT 0,
        next_at INTEGER NOT NULL
      )`
    );
    this.sql.exec(
      `CREATE TABLE IF NOT EXISTS github_installations (
        installation_id INTEGER PRIMARY KEY,
        target TEXT,
        target_type TEXT,
        seen_at INTEGER NOT NULL
      )`
    );
    this.sql.exec(
      `CREATE TABLE IF NOT EXISTS github_login_installations (
        login TEXT NOT NULL,
        account TEXT,
        installation_id INTEGER NOT NULL,
        seen_at INTEGER NOT NULL,
        PRIMARY KEY (login, installation_id)
      )`
    );
    this.sql.exec(
      `CREATE TABLE IF NOT EXISTS github_sessions (
        device_id TEXT NOT NULL,
        repo TEXT NOT NULL,
        login TEXT NOT NULL,
        account TEXT,
        installation_id INTEGER NOT NULL,
        created_at INTEGER NOT NULL,
        PRIMARY KEY (device_id, repo)
      )`
    );
    this.migrateSingleRecord();
    this.settleGithubLogins();
  }

  private settleGithubLogins(): void {
    this.sql.exec(
      "UPDATE accounts SET identity = 'login:' || lower(account) WHERE kind = 'github' AND identity IS NULL AND account IS NOT NULL"
    );
    const twins = this.sql
      .exec<{ identity: string }>(
        "SELECT identity FROM accounts WHERE kind = 'github' AND identity IS NOT NULL GROUP BY identity HAVING COUNT(*) > 1"
      )
      .toArray();
    for (const { identity } of twins) {
      const [keep, ...rest] = this.sql
        .exec<{ slot: string }>(
          "SELECT slot FROM accounts WHERE identity = ? ORDER BY status = 'connected' DESC, generation DESC",
          identity
        )
        .toArray();
      for (const { slot } of rest) {
        this.sql.exec("DELETE FROM accounts WHERE slot = ?", slot);
        if (this.getMeta("active") === slot) this.setMeta("active", keep!.slot);
      }
    }
  }

  private migrateSingleRecord(): void {
    const legacy = this.sql.exec("SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'record'").toArray();
    if (legacy.length === 0) return;
    const row = this.sql.exec<Record<string, SqlStorageValue>>("SELECT * FROM record WHERE id = 1").toArray()[0];
    if (row) {
      const slot = newSlot();
      const provider = this.getMeta("provider");
      const kind: AccountKind =
        provider === "github" ? "github" : provider === "anthropic-key" || provider === "openai-key" ? "api-key" : "oauth";
      this.sql.exec(
        `INSERT INTO accounts (slot, generation, status, kind, identity, account, profile, authorized_devices, envelope,
           created_at, updated_at, hard_expires_at, last_refresh_at, last_attempt_at, last_error, failures)
         VALUES (?, ?, ?, ?, NULL, ?, NULL, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
        slot,
        row.generation ?? 0,
        row.status ?? "connected",
        kind,
        row.account ?? null,
        row.authorized_devices ?? "[]",
        row.envelope ?? "",
        row.updated_at ?? 0,
        row.updated_at ?? 0,
        row.hard_expires_at ?? null,
        row.last_refresh_at ?? null,
        row.last_attempt_at ?? null,
        row.last_error ?? null,
        row.failures ?? 0
      );
      this.setMeta("active", slot);
    }
    this.sql.exec("DROP TABLE record");
  }

  view(userId: string, provider: VaultProviderId): VaultResult<VaultProviderConnectionView | null> {
    const owner = this.claim(userId, provider);
    if (owner) return owner;
    const rows = this.rows();
    if (rows.length === 0) return ok(null);
    const active = this.activeRow();
    const shown = active ?? rows.reduce((latest, row) => (row.updated_at > latest.updated_at ? row : latest));
    return ok({
      provider,
      status: statusOf(shown, Date.now()),
      authorizedDevices: parseDevices(shown.authorized_devices),
      ...(shown.account ? { account: shown.account } : {}),
      updatedAt: Math.max(...rows.map((row) => row.updated_at)),
      accounts: rows.length,
      hasActive: active !== undefined
    });
  }

  accounts(userId: string, provider: VaultProviderId): VaultResult<VaultAccountView[]> {
    const owner = this.claim(userId, provider);
    if (owner) return owner;
    return ok(this.accountViews());
  }

  put(
    userId: string,
    provider: VaultProviderId,
    material: VaultMaterial,
    authorizedDevices: string[],
    profile?: VaultAccountProfile
  ): Promise<VaultResult<null>> {
    const owner = this.claim(userId, provider);
    if (owner) return Promise.resolve(owner);
    return this.guard(async () => {
      const adapter = this.adapter();
      if (!adapter.parseUpload) return fail("bad_request", `${provider} cannot be uploaded; use the device flow`);
      const parsed = adapter.parseUpload(material, Date.now());
      if (!parsed.ok) return fail("bad_request", parsed.message);
      const cleaned = cleanProfile(profile);
      const refused = isKeyProvider(provider) ? keyNameRefusal(cleaned.displayName, parsed.secret) : undefined;
      if (refused) return fail("bad_request", refused);
      const stored = await this.store(parsed.secret, authorizedDevices, cleaned);
      return stored.ok ? ok(null) : stored;
    });
  }

  authorize(userId: string, provider: VaultProviderId, authorizedDevices: string[]): VaultResult<null> {
    const owner = this.claim(userId, provider);
    if (owner) return owner;
    if (this.rows().length === 0) return fail("not_found", `no ${provider} credential`);
    this.sql.exec("UPDATE accounts SET authorized_devices = ?, updated_at = ?", JSON.stringify(authorizedDevices), Date.now());
    return ok(null);
  }

  activate(userId: string, provider: VaultProviderId, slot: string | null): VaultResult<VaultAccountView[]> {
    const owner = this.claim(userId, provider);
    if (owner) return owner;
    if (slot === null) {
      this.deleteMeta("active");
    } else {
      if (!this.row(slot)) return fail("not_found", `no such ${provider} account`);
      this.setMeta("active", slot);
    }
    return ok(this.accountViews());
  }

  rename(
    userId: string,
    provider: VaultProviderId,
    slot: string,
    displayName: string | null
  ): Promise<VaultResult<VaultAccountView[]>> {
    const owner = this.claim(userId, provider);
    if (owner) return Promise.resolve(owner);
    return this.guard(async () => {
      const row = this.row(slot);
      if (!row) return fail("not_found", `no such ${provider} account`);
      if (row.kind !== "api-key") return fail("bad_request", "only an API key takes a name");
      const { displayName: _was, ...rest } = parseProfile(row.profile);
      const profile = cleanProfile(displayName === null ? rest : { ...rest, displayName });
      if (profile.displayName !== undefined) {
        const refused = keyNameRefusal(profile.displayName, await this.open(row));
        if (refused) return fail("bad_request", refused);
      }
      const written = this.sql.exec(
        "UPDATE accounts SET profile = ? WHERE slot = ? AND generation = ?",
        JSON.stringify(profile),
        slot,
        row.generation
      ).rowsWritten;
      if (written === 0) {
        return this.row(slot)
          ? fail("stale", `that ${provider} key changed while it was being renamed; try again`, 409)
          : fail("not_found", `no such ${provider} account`);
      }
      return ok(this.accountViews());
    });
  }

  async forget(
    userId: string,
    provider: VaultProviderId,
    slot: string
  ): Promise<VaultResult<{ readonly removed: boolean; readonly accounts: VaultAccountView[] }>> {
    const owner = this.claim(userId, provider);
    if (owner) return owner;
    const row = this.row(slot);
    const removed = row !== undefined;
    if (provider === "github" && row) this.queueLoginRevocations(row);
    this.sql.exec("DELETE FROM accounts WHERE slot = ?", slot);
    if (this.getMeta("active") === slot) {
      const next = provider === "github" ? this.rankedLogins()[0] : undefined;
      if (next) this.setMeta("active", next.slot);
      else this.deleteMeta("active");
    }
    if (provider === "github" && row) {
      this.sql.exec("DELETE FROM github_login_installations WHERE login = ?", loginKey(row));
      this.dropUnreachedInstallations();
      await this.revokeDue();
    }
    return ok({ removed, accounts: this.accountViews() });
  }

  async disconnect(userId: string, provider: VaultProviderId): Promise<VaultResult<{ readonly removed: boolean }>> {
    const owner = this.claim(userId, provider);
    if (owner) return owner;
    const removed = this.rows().length > 0;
    if (provider === "github") for (const row of this.rows()) this.queueLoginRevocations(row);
    this.sql.exec("DELETE FROM accounts");
    this.sql.exec("DELETE FROM github_flows");
    this.sql.exec("DELETE FROM github_login_installations");
    this.sql.exec("DELETE FROM github_installations");
    this.deleteMeta("active");
    if (provider === "github") await this.revokeDue();
    return ok({ removed });
  }

  async alarm(): Promise<void> {
    if (isPurged(this.sql)) return;
    this.userId = this.getMeta("owner") ?? "";
    this.provider = (this.getMeta("provider") as VaultProviderId | undefined) ?? this.provider;
    await this.revokeDue();
    if (this.getMeta("purging") === "1") await this.finishPurgeIfDrained();
  }

  // Account deletion. Every credential is dropped at once; GitHub tokens are
  // first queued for upstream revocation, and the object wipes itself once
  // those revocations drain (or give up), so nothing outlives the retry window.
  async purge(userId: string, provider: VaultProviderId): Promise<VaultResult<{ readonly pendingRevocations: number }>> {
    if (isPurged(this.sql)) return ok({ pendingRevocations: 0 });
    const owner = this.getMeta("owner");
    const slot = this.getMeta("provider");
    if (owner === undefined) {
      await wipe(this.ctx);
      return ok({ pendingRevocations: 0 });
    }
    if (owner !== userId || (slot !== undefined && slot !== provider)) {
      return fail("forbidden", "vault object belongs to another slot");
    }
    this.userId = userId;
    this.provider = provider;
    if (this.getMeta("purging") !== "1") {
      if (provider === "github") for (const row of this.rows()) this.queueLoginRevocations(row);
      for (const table of ["accounts", "github_flows", "github_tokens", "github_login_installations", "github_installations", "canary"]) {
        this.sql.exec(`DELETE FROM ${table}`);
      }
      this.sql.exec("DELETE FROM meta WHERE key NOT IN ('owner', 'provider')");
      this.setMeta("purging", "1");
    }
    await this.revokeDue();
    return ok({ pendingRevocations: await this.finishPurgeIfDrained() });
  }

  private async finishPurgeIfDrained(): Promise<number> {
    const pending = this.sql.exec<{ n: number }>("SELECT COUNT(*) AS n FROM github_revocations").toArray()[0]?.n ?? 0;
    if (pending === 0) {
      await wipe(this.ctx);
      this.refreshing.clear();
      this.polls.clear();
    }
    return pending;
  }

  grant(
    userId: string,
    provider: VaultProviderId,
    deviceId: string,
    parentId?: string,
    repo?: string,
    inheritFrom?: string,
    supportsClaudeBaseUrl = false,
    forceRefresh?: boolean,
    expectedSlot?: string
  ): Promise<VaultResult<Grant>> {
    const owner = this.claim(userId, provider);
    if (owner) return Promise.resolve(owner);
    return this.guard(async () => {
      const allowed = (row: AccountRow): VaultFailure | undefined => {
        const devices = parseDevices(row.authorized_devices);
        return devices.includes(deviceId) || (parentId !== undefined && devices.includes(parentId))
          ? undefined
          : fail("not_authorized", `device is not authorized for ${provider}`);
      };
      if (provider === "github") {
        if (repo === undefined) return fail("bad_request", "github grants need the repository they are for");
        return this.githubGrant(deviceId, repo, allowed, inheritFrom);
      }
      const active = this.activeRow();
      if (!active) {
        return fail("not_found", this.rows().length > 0 ? `no ${provider} account is active` : `no ${provider} credential`);
      }
      if (expectedSlot !== undefined && active.slot !== expectedSlot) {
        return fail("slot_mismatch", `active ${provider} account changed`);
      }
      const usable = await this.usableMaterial(active.slot, allowed, Boolean(forceRefresh), expectedSlot !== undefined);
      if (!usable.ok) return usable;
      if (provider === "anthropic-key" && usable.value.material.settings?.baseUrl && !supportsClaudeBaseUrl) {
        return fail("not_found", "This Claude API endpoint requires an updated runner");
      }
      return ok(this.toGrant(usable.value.generation, usable.value.material, active.slot));
    });
  }

  usage(userId: string, provider: VaultProviderId, slot: string): Promise<VaultResult<VaultUsageView>> {
    const owner = this.claim(userId, provider);
    if (owner) return Promise.resolve(owner);
    if (!hasUsage(provider)) return Promise.resolve(fail("not_found", `${provider} has no usage view`));
    return this.guard(async () => {
      const usable = await this.usableMaterial(slot, () => undefined);
      if (!usable.ok) return usable;
      const outcome = await fetchUsage(provider, usable.value.material, this.fetchFn);
      switch (outcome.kind) {
        case "ok":
          return ok({ body: outcome.body, fetchedAt: Date.now() });
        case "unsupported":
          return fail("not_found", `${provider} has no usage view`);
        case "failed":
          return fail("upstream", outcome.reason, 502);
      }
    });
  }

  async githubRepos(userId: string, query?: string): Promise<VaultResult<GithubRepoView[]>> {
    const listing = await this.githubListing(userId, query);
    return listing.ok ? ok([...listing.value.repos]) : listing;
  }

  githubListing(userId: string, query?: string): Promise<VaultResult<GithubListingView>> {
    const owner = this.claim(userId, "github");
    if (owner) return Promise.resolve(owner);
    return this.guard(async () => {
      const rows = this.rankedLogins().slice(0, MAX_GITHUB_LOGINS);
      if (rows.length === 0) return fail("not_found", "no github credential");
      const listings = await Promise.all(rows.map((row) => this.listLogin(row)));
      const answered = listings.flatMap((listing) => (listing.ok ? [listing] : []));
      const failures = listings.flatMap((listing) => (listing.ok ? [] : [listing.failure]));
      if (answered.length === 0) {
        return failures.find((failure) => failure.error === "needs_reconnect") ?? failures[0]!;
      }
      const unavailable = rows.flatMap((row, i): GithubUnavailableView[] => {
        const listing = listings[i]!;
        if (listing.ok) return [];
        return [
          {
            slot: row.slot,
            ...(row.account ? { account: row.account } : {}),
            reason: listing.failure.error === "needs_reconnect" ? "needs_reconnect" : "upstream"
          }
        ];
      });
      const merged = mergeListings(answered);
      let repos = filterRepos(merged, query);
      const exact = isExactRepoQuery(query);
      if (exact && !repos.some((repo) => repo.fullName.toLowerCase() === exact.toLowerCase())) {
        const answeredRows = rows.filter((_, i) => listings[i]!.ok);
        const resolved = await this.resolveRenamedRepo(answeredRows, exact, merged);
        if (resolved) {
          const key = resolved.fullName.toLowerCase();
          repos = [resolved, ...repos.filter((repo) => repo.fullName.toLowerCase() !== key)];
        }
      }
      return ok({
        repos: repos.slice(0, MAX_LISTED_REPOS),
        installations: this.installationViews(),
        ...(unavailable.length > 0 ? { unavailable } : {})
      });
    });
  }

  private async resolveRenamedRepo(
    rows: readonly AccountRow[],
    exact: string,
    merged: readonly GithubRepoView[]
  ): Promise<GithubRepoView | undefined> {
    const needle = exact.toLowerCase();
    for (const row of rows) {
      const usable = await this.githubUsable(row.slot, () => undefined);
      if (!usable.ok) continue;
      const resolved = await resolveGithubRepoName(usable.value.material.accessToken, exact, this.fetchFn);
      if (resolved.kind === "unauthorized") {
        this.markReconnect(row.slot, usable.value.generation, "GitHub answered 401");
        continue;
      }
      if (resolved.kind !== "ok") continue;
      const target = resolved.fullName.toLowerCase();
      if (target === needle) return undefined;
      const matched = merged.find((repo) => repo.fullName.toLowerCase() === target);
      if (matched) return { ...matched, renamedFrom: exact };
      return undefined;
    }
    return undefined;
  }

  githubBranches(userId: string, repo: string): Promise<VaultResult<string[]>> {
    const owner = this.claim(userId, "github");
    if (owner) return Promise.resolve(owner);
    return this.guard(async () => {
      const rows = this.rankedLogins();
      if (rows.length === 0) return fail("not_found", "no github credential");
      let dead: AccountRow | undefined;
      let flaky: VaultFailure | undefined;
      for (const row of rows) {
        const usable = await this.githubUsable(row.slot, () => undefined);
        if (!usable.ok) {
          if (usable.error === "needs_reconnect") dead ??= row;
          else flaky ??= usable;
          continue;
        }
        const listing = await listGithubBranches(usable.value.material.accessToken, repo, this.fetchFn);
        switch (listing.kind) {
          case "ok":
            return ok(listing.branches);
          case "unauthorized":
            this.markReconnect(row.slot, usable.value.generation, "GitHub answered 401");
            dead ??= row;
            break;
          case "failed":
            flaky ??= fail("upstream", `GitHub branch listing failed: ${listing.reason}`);
            break;
          case "not_found":
            break;
        }
      }
      if (flaky) return flaky;
      if (dead) return fail("needs_reconnect", `GitHub account ${loginName(dead.account)} needs reconnecting. Reconnect it in Settings → Cloud.`);
      return fail("not_found", `GitHub can't see ${repo} through this connection`);
    });
  }

  async canary(userId: string, provider: VaultProviderId): Promise<CanaryResult> {
    const at = Date.now();
    const finish = (okFlag: boolean, status: string): CanaryResult => {
      this.sql.exec("INSERT INTO canary (at, ok, status) VALUES (?, ?, ?)", at, okFlag ? 1 : 0, status);
      this.sql.exec("DELETE FROM canary WHERE seq <= (SELECT MAX(seq) FROM canary) - ?", CANARY_KEEP);
      return { provider, ok: okFlag, status, at };
    };
    const owner = this.claim(userId, provider);
    if (owner) return { provider, ok: false, status: "error", at };
    const rows = this.rows();
    if (rows.length === 0) return finish(false, "missing");
    const results: { ok: boolean; status: string }[] = [];
    for (const row of rows) results.push(await this.canaryOne(row, at));
    const worst = results.reduce((a, b) => (CANARY_SEVERITY.indexOf(b.status) < CANARY_SEVERITY.indexOf(a.status) ? b : a));
    return finish(results.every((r) => r.ok), worst.status);
  }

  canaryLog(userId: string, provider: VaultProviderId): VaultResult<CanaryResult[]> {
    const owner = this.claim(userId, provider);
    if (owner) return owner;
    const rows = this.sql
      .exec<{ at: number; ok: number; status: string }>("SELECT at, ok, status FROM canary ORDER BY seq DESC")
      .toArray();
    return ok(rows.map((row) => ({ provider, ok: row.ok === 1, status: row.status, at: row.at })));
  }

  githubStart(userId: string, authorizedDevices: string[]): Promise<VaultResult<GithubDeviceStart>> {
    const owner = this.claim(userId, "github");
    if (owner) return Promise.resolve(owner);
    return this.guard(async () => {
      const clientId = this.env.GITHUB_APP_CLIENT_ID;
      if (!clientId) return fail("unavailable", "GitHub App is not configured");
      const started = await startDeviceFlow(clientId, this.fetchFn);
      if (!started.ok) return fail("upstream", `GitHub device flow failed: ${started.reason}`);
      const { start } = started;
      const flowId = randomId(16);
      const envelope = await sealJson(await this.keyring(), start.deviceCode, flowAad(userId, flowId));
      const now = Date.now();
      const expiresAt = now + start.expiresInSecs * 1000;
      this.sql.exec("DELETE FROM github_flows WHERE expires_at < ?", now);
      this.sql.exec(
        `INSERT INTO github_flows (flow_id, envelope, interval_secs, expires_at, next_poll_at, authorized_devices, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)`,
        flowId,
        envelope,
        start.intervalSecs,
        expiresAt,
        now,
        JSON.stringify(authorizedDevices),
        now
      );
      this.sql.exec(
        "DELETE FROM github_flows WHERE flow_id NOT IN (SELECT flow_id FROM github_flows ORDER BY created_at DESC LIMIT ?)",
        MAX_FLOWS
      );
      return ok({
        flowId,
        userCode: start.userCode,
        verificationUri: start.verificationUri,
        intervalSecs: start.intervalSecs,
        expiresAt
      });
    });
  }

  githubPoll(userId: string, flowId: string): Promise<VaultResult<GithubDevicePoll>> {
    const owner = this.claim(userId, "github");
    if (owner) return Promise.resolve(owner);
    const inflight = this.polls.get(flowId);
    if (inflight) return inflight;
    const run = this.guard(() => this.pollOnce(userId, flowId)).finally(() => {
      if (this.polls.get(flowId) === run) this.polls.delete(flowId);
    });
    this.polls.set(flowId, run);
    return run;
  }

  private async canaryOne(row: AccountRow, at: number): Promise<{ ok: boolean; status: string }> {
    try {
      if (row.status !== "connected") return { ok: false, status: "needs_reconnect" };
      const secret = await this.open(row);
      const adapter = this.adapter();
      if (!adapter.refreshable(secret)) {
        const end = adapter.hardExpiresAt?.(secret);
        if (end === undefined) return { ok: false, status: "not_refreshable" };
        if (end <= at) {
          this.markReconnect(row.slot, row.generation, "expired");
          return { ok: false, status: "needs_reconnect" };
        }
        return end - at > CANARY_EXPIRY_WARNING_MS ? { ok: true, status: "valid" } : { ok: false, status: "expiring" };
      }
      const done = await this.refreshOnce(row, secret);
      if (done.kind === "ok") return { ok: true, status: "refreshed" };
      return { ok: false, status: done.kind === "reconnect" ? "needs_reconnect" : "upstream" };
    } catch (error) {
      console.error(JSON.stringify({ event: "vault.canary.error", provider: this.provider, message: errorMessage(error) }));
      return { ok: false, status: "error" };
    }
  }

  private async githubGrant(
    deviceId: string,
    repo: string,
    allowed: (row: AccountRow) => VaultFailure | undefined,
    inheritFrom: string | undefined
  ): Promise<VaultResult<Grant>> {
    const session = this.githubSession(deviceId, repo) ?? this.inheritGithubSession(deviceId, repo, inheritFrom);
    return session ? this.sessionGrant(session, repo, allowed) : this.firstGithubGrant(deviceId, repo, allowed);
  }

  private async sessionGrant(
    session: GithubSessionRow,
    repo: string,
    allowed: (row: AccountRow) => VaultFailure | undefined
  ): Promise<VaultResult<Grant>> {
    const row = this.rows().find((candidate) => loginKey(candidate) === session.login);
    if (!row) return fail("needs_reconnect", wasDisconnected(session.account));
    const probe = await this.probeRepo(row, repo, allowed);
    switch (probe.kind) {
      case "reach":
        if (probe.installation.id !== session.installation_id) {
          this.sql.exec(
            "UPDATE github_sessions SET installation_id = ? WHERE device_id = ? AND repo = ?",
            probe.installation.id,
            session.device_id,
            session.repo
          );
        }
        return this.mintRepoGrant(probe, repo);
      case "dead":
        return fail("needs_reconnect", needsReconnecting(row.account ?? session.account));
      case "flaky":
      case "refused":
        return probe.failure;
      case "no_repo":
        return fail("not_found", noLongerReaches(row.account ?? session.account, repo));
      case "no_installation":
        return fail("not_found", await this.notInstalledMessage(repo, probe.accessToken));
    }
  }

  private async firstGithubGrant(
    deviceId: string,
    repo: string,
    allowed: (row: AccountRow) => VaultFailure | undefined
  ): Promise<VaultResult<Grant>> {
    const rows = this.rankedLogins();
    if (rows.length === 0) return fail("not_found", "no github credential");
    let reader: (RepoProbe & { kind: "reach" }) | undefined;
    let readerRow: AccountRow | undefined;
    let flaky: VaultFailure | undefined;
    let refused: VaultFailure | undefined;
    let notInstalledToken: string | undefined;
    let noRepo = false;
    const dead: AccountRow[] = [];
    for (const row of rows) {
      const probe = await this.probeRepo(row, repo, allowed);
      switch (probe.kind) {
        case "reach":
          if (probe.push) return this.mintAndKeep(deviceId, repo, row, probe, true);
          if (!reader) {
            reader = probe;
            readerRow = row;
          }
          break;
        case "dead":
          dead.push(row);
          break;
        case "flaky":
          flaky ??= probe.failure;
          break;
        case "refused":
          refused ??= probe.failure;
          break;
        case "no_repo":
          noRepo = true;
          break;
        case "no_installation":
          notInstalledToken ??= probe.accessToken;
          break;
      }
    }
    if (reader && readerRow) return this.mintAndKeep(deviceId, repo, readerRow, reader, !flaky && dead.length === 0);
    if (flaky) return flaky;
    if (dead.length > 0) {
      return fail("needs_reconnect", needsReconnecting(dead.flatMap((row) => row.account ?? []).join(", ") || undefined));
    }
    if (noRepo) return fail("not_found", `No GitHub account you connected can reach ${repo} through the Zeron app.`);
    if (notInstalledToken !== undefined) return fail("not_found", await this.notInstalledMessage(repo, notInstalledToken));
    return refused ?? fail("not_found", "no github credential");
  }

  private async mintAndKeep(
    deviceId: string,
    repo: string,
    row: AccountRow,
    probe: RepoProbe & { kind: "reach" },
    keep: boolean
  ): Promise<VaultResult<Grant>> {
    const grant = await this.mintRepoGrant(probe, repo);
    if (grant.ok && keep) {
      this.saveGithubSession(deviceId, repo, loginKey(this.row(row.slot) ?? row), probe.account ?? null, probe.installation.id);
    }
    return grant;
  }

  private async probeRepo(
    row: AccountRow,
    repo: string,
    allowed: (row: AccountRow) => VaultFailure | undefined
  ): Promise<RepoProbe> {
    const usable = await this.githubUsable(row.slot, allowed);
    if (!usable.ok) {
      if (usable.error === "needs_reconnect") return { kind: "dead" };
      if (usable.error === "not_authorized") return { kind: "refused", failure: usable };
      return { kind: "flaky", failure: usable };
    }
    const { generation, material, account } = usable.value;
    const owner = repo.slice(0, repo.indexOf("/"));
    const found = await findInstallation(material.accessToken, owner, this.fetchFn);
    switch (found.kind) {
      case "unauthorized":
        this.markReconnect(row.slot, generation, "GitHub answered 401");
        return { kind: "dead" };
      case "failed":
        return { kind: "flaky", failure: fail("upstream", `GitHub installation lookup failed: ${found.reason}`) };
      case "none":
        return { kind: "no_installation", accessToken: material.accessToken };
      case "found":
        break;
    }
    const access = await repoAccess(material.accessToken, repo, this.fetchFn);
    switch (access.kind) {
      case "unauthorized":
        this.markReconnect(row.slot, generation, "GitHub answered 401");
        return { kind: "dead" };
      case "failed":
        return { kind: "flaky", failure: fail("upstream", `GitHub repository lookup failed: ${access.reason}`) };
      case "none":
        return { kind: "no_repo" };
      case "ok":
        break;
    }
    const login = loginKey(this.row(row.slot) ?? row);
    this.noteInstallation(login, account, found);
    return { kind: "reach", login, account, generation, material, installation: found, push: access.push };
  }

  private async mintRepoGrant(probe: RepoProbe & { kind: "reach" }, repo: string): Promise<VaultResult<Grant>> {
    const clientId = this.env.GITHUB_APP_CLIENT_ID;
    const pem = this.env.GITHUB_APP_PRIVATE_KEY;
    if (!clientId || !pem) return fail("unavailable", "GitHub App installation tokens are not configured");
    const owner = repo.slice(0, repo.indexOf("/"));
    const { generation, material, installation: found } = probe;
    const readOnly = !probe.push;
    const key = repoTokenKey(found.id, repo, readOnly);
    const account = probe.account ?? material.account;
    const grant = (token: string, expiresAt: number): VaultResult<Grant> =>
      ok({
        provider: "github",
        accessToken: token,
        expiresAt,
        generation,
        installationId: found.id,
        ...(account ? { account } : {})
      });

    const cached = await this.cachedRepoToken(key, probe.login);
    if (cached) return grant(cached.token, cached.expiresAt);

    let jwt: string;
    try {
      jwt = await appJwt(clientId, pem, Date.now());
    } catch (error) {
      console.error(JSON.stringify({ event: "vault.github.app_key", message: errorMessage(error) }));
      return fail("unavailable", "the GitHub App private key is unusable");
    }
    const name = repo.slice(repo.indexOf("/") + 1);
    const minted = await mintInstallationToken(jwt, found.id, { repository: name, readOnly }, this.fetchFn);
    switch (minted.kind) {
      case "gone":
        this.sql.exec("DELETE FROM github_tokens WHERE installation_id = ?", found.id);
        return fail("not_found", notInstalled(owner, this.env.GITHUB_APP_SLUG));
      case "rejected":
        console.error(JSON.stringify({ event: "vault.github.app_rejected", reason: minted.reason }));
        return fail("unavailable", `GitHub refused the App's credentials (${minted.reason})`);
      case "failed":
        return fail("upstream", `GitHub installation token failed: ${minted.reason}`);
      case "ok":
        break;
    }
    const id = randomId(12);
    const envelope = await sealJson(await this.keyring(), minted.token, mintedTokenAad(this.userId, id));
    this.sql.exec("DELETE FROM github_tokens WHERE expires_at <= ?", Date.now());
    this.sql.exec(
      "INSERT INTO github_tokens (id, key, login, installation_id, envelope, expires_at) VALUES (?, ?, ?, ?, ?, ?)",
      id,
      key,
      probe.login,
      found.id,
      envelope,
      minted.expiresAt
    );
    if (!this.rows().some((row) => loginKey(row) === probe.login)) {
      this.queueMintedRevocations(probe.login);
      await this.revokeDue();
      return fail("needs_reconnect", wasDisconnected(account));
    }
    await this.audit({
      event: "github_installation_token",
      provider: "github",
      detail: `installation ${found.id} · ${repo}${readOnly ? " (read-only)" : ""} · ${account ?? "unknown login"}`
    });
    return grant(minted.token, minted.expiresAt);
  }

  private async notInstalledMessage(repo: string, accessToken: string): Promise<string> {
    const owner = repo.slice(0, repo.indexOf("/"));
    const slug = this.env.GITHUB_APP_SLUG;
    return notInstalled(owner, slug, slug ? await accountId(accessToken, owner, this.fetchFn) : undefined);
  }

  private async listLogin(row: AccountRow): Promise<LoginListing> {
    const usable = await this.githubUsable(row.slot, () => undefined);
    if (!usable.ok) {
      return {
        ok: false,
        failure:
          usable.error === "needs_reconnect"
            ? fail("needs_reconnect", `GitHub account ${loginName(row.account)} needs reconnecting. Reconnect it in Settings → Cloud.`)
            : usable
      };
    }
    const { account, generation, material } = usable.value;
    const listing = await listGithubRepos(material.accessToken, this.fetchFn);
    if (listing.kind === "unauthorized") {
      this.markReconnect(row.slot, generation, "GitHub answered 401");
      return {
        ok: false,
        failure: fail("needs_reconnect", `GitHub account ${loginName(account)} needs reconnecting. Reconnect it in Settings → Cloud.`)
      };
    }
    if (listing.kind === "failed") {
      return { ok: false, failure: fail("upstream", `GitHub repository listing failed: ${listing.reason}`) };
    }
    const login = loginKey(this.row(row.slot) ?? row);
    const now = Date.now();
    for (const installation of listing.installations) this.noteInstallation(login, account, installation, now);
    this.sql.exec("DELETE FROM github_login_installations WHERE login = ? AND seen_at < ?", login, now);
    this.dropUnreachedInstallations();
    return { ok: true, account, repos: listing.repos };
  }

  private async githubUsable(
    slot: string,
    authorize: (row: AccountRow) => VaultFailure | undefined
  ): Promise<VaultResult<{ readonly generation: number; readonly material: GrantMaterial; readonly account: string | undefined }>> {
    try {
      const usable = await this.usableMaterial(slot, authorize);
      if (!usable.ok) return usable;
      return ok({ ...usable.value, account: await this.githubLoginOf(slot, usable.value.material) });
    } catch (error) {
      return this.failureOf(error);
    }
  }

  private async githubLoginOf(slot: string, material: GrantMaterial): Promise<string | undefined> {
    const row = this.row(slot);
    if (!row || row.account) return row?.account ?? material.account;
    const login = material.account ?? (await fetchGithubLogin(material.accessToken, this.fetchFn));
    if (!login) return undefined;
    const identity = `login:${login.toLowerCase()}`;
    this.sql.exec("UPDATE accounts SET account = ?, identity = ? WHERE slot = ?", login, identity, slot);
    this.sql.exec("UPDATE github_sessions SET login = ?, account = ? WHERE login = ?", identity, login, loginKey(row));
    this.sql.exec("UPDATE github_login_installations SET login = ?, account = ? WHERE login = ?", identity, login, loginKey(row));
    this.settleGithubLogins();
    return login;
  }

  private rankedLogins(): AccountRow[] {
    const active = this.getMeta("active");
    return this.rows().sort(
      (a, b) => Number(b.slot === active) - Number(a.slot === active) || b.created_at - a.created_at
    );
  }

  private githubSession(deviceId: string, repo: string): GithubSessionRow | undefined {
    return this.sql
      .exec<GithubSessionRow>("SELECT * FROM github_sessions WHERE device_id = ? AND repo = ?", deviceId, repo.toLowerCase())
      .toArray()[0];
  }

  private inheritGithubSession(deviceId: string, repo: string, parentDevice: string | undefined): GithubSessionRow | undefined {
    const parent = parentDevice === undefined ? undefined : this.githubSession(parentDevice, repo);
    if (!parent) return undefined;
    this.saveGithubSession(deviceId, repo, parent.login, parent.account, parent.installation_id);
    return this.githubSession(deviceId, repo);
  }

  private saveGithubSession(deviceId: string, repo: string, login: string, account: string | null, installationId: number): void {
    this.sql.exec(
      `INSERT INTO github_sessions (device_id, repo, login, account, installation_id, created_at) VALUES (?, ?, ?, ?, ?, ?)
       ON CONFLICT(device_id, repo) DO NOTHING`,
      deviceId,
      repo.toLowerCase(),
      login,
      account,
      installationId,
      Date.now()
    );
    this.sql.exec(
      `DELETE FROM github_sessions WHERE (device_id, repo) NOT IN
         (SELECT device_id, repo FROM github_sessions ORDER BY created_at DESC, device_id LIMIT ?)`,
      MAX_GITHUB_SESSIONS
    );
  }

  private noteInstallation(login: string, account: string | undefined, installation: FoundInstallation, now = Date.now()): void {
    this.sql.exec(
      `INSERT INTO github_installations (installation_id, target, target_type, seen_at) VALUES (?, ?, ?, ?)
       ON CONFLICT(installation_id) DO UPDATE SET target = excluded.target, target_type = excluded.target_type, seen_at = excluded.seen_at`,
      installation.id,
      installation.target ?? null,
      installation.targetType ?? null,
      now
    );
    this.sql.exec(
      `INSERT INTO github_login_installations (login, account, installation_id, seen_at) VALUES (?, ?, ?, ?)
       ON CONFLICT(login, installation_id) DO UPDATE SET account = excluded.account, seen_at = excluded.seen_at`,
      login,
      account ?? null,
      installation.id,
      now
    );
  }

  private dropUnreachedInstallations(): void {
    const reached = "(SELECT installation_id FROM github_login_installations)";
    this.sql.exec(`DELETE FROM github_installations WHERE installation_id NOT IN ${reached}`);
  }

  private queueLoginRevocations(row: AccountRow): void {
    const now = Date.now();
    this.sql.exec(
      `INSERT INTO github_revocations (id, kind, envelope, aad, login, give_up_at, attempts, next_at)
       VALUES (?, 'user', ?, ?, ?, ?, 0, ?)`,
      randomId(12),
      row.envelope,
      recordAad(this.userId, "github", row.generation),
      row.account,
      now + REVOKE_USER_TOKEN_FOR_MS,
      now
    );
    this.queueMintedRevocations(loginKey(row));
  }

  private queueMintedRevocations(login: string): void {
    const now = Date.now();
    const minted = this.sql
      .exec<{ id: string; envelope: string; expires_at: number }>(
        "SELECT id, envelope, expires_at FROM github_tokens WHERE login = ? AND expires_at > ?",
        login,
        now
      )
      .toArray();
    for (const token of minted) {
      this.sql.exec(
        `INSERT INTO github_revocations (id, kind, envelope, aad, login, give_up_at, attempts, next_at)
         VALUES (?, 'installation', ?, ?, ?, ?, 0, ?)`,
        token.id,
        token.envelope,
        mintedTokenAad(this.userId, token.id),
        login,
        token.expires_at,
        now
      );
    }
    this.sql.exec("DELETE FROM github_tokens WHERE login = ?", login);
  }

  private async revokeDue(): Promise<void> {
    const now = Date.now();
    const due = this.sql
      .exec<RevocationRow>("SELECT * FROM github_revocations WHERE next_at <= ? ORDER BY next_at LIMIT ?", now, REVOKE_BATCH)
      .toArray();
    let revoked = 0;
    let waiting = 0;
    for (const row of due) {
      if (row.give_up_at <= now) {
        this.sql.exec("DELETE FROM github_revocations WHERE id = ?", row.id);
        continue;
      }
      let outcome: Revocation;
      try {
        outcome = await this.revokeOne(row);
      } catch (error) {
        if (!(error instanceof VaultUnavailable)) {
          console.error(JSON.stringify({ event: "vault.github.revoke_unreadable", kind: row.kind }));
          this.sql.exec("DELETE FROM github_revocations WHERE id = ?", row.id);
          continue;
        }
        outcome = "retry";
      }
      if (outcome === "retry") {
        waiting++;
        const backoff = Math.min(REVOKE_RETRY_MS * 2 ** row.attempts, REVOKE_RETRY_MAX_MS);
        this.sql.exec(
          "UPDATE github_revocations SET attempts = attempts + 1, next_at = ? WHERE id = ?",
          Date.now() + backoff,
          row.id
        );
      } else {
        revoked++;
        this.sql.exec("DELETE FROM github_revocations WHERE id = ?", row.id);
      }
    }
    if (due.length > 0) {
      console.log(JSON.stringify({ event: "vault.github.revoke", revoked, waiting }));
      await this.audit({ event: "github_revoke", provider: "github", detail: `revoked ${revoked}, retrying ${waiting}` });
    }
    const next = this.sql.exec<{ at: number | null }>("SELECT MIN(next_at) AS at FROM github_revocations").toArray()[0]?.at;
    if (next !== null && next !== undefined) await this.ctx.storage.setAlarm(Math.max(next, Date.now() + 1000));
  }

  private async revokeOne(row: RevocationRow): Promise<Revocation> {
    const keyring = await this.keyring();
    if (row.kind === "installation") {
      const token = (await openJson<string>(keyring, row.envelope, row.aad)).value;
      return revokeInstallationToken(token, this.fetchFn);
    }
    const secret = (await openJson<{ accessToken?: unknown }>(keyring, row.envelope, row.aad)).value;
    const clientId = this.env.GITHUB_APP_CLIENT_ID;
    const clientSecret = this.env.GITHUB_APP_CLIENT_SECRET;
    if (typeof secret?.accessToken !== "string") return "gone";
    if (!clientId || !clientSecret) return "retry";
    return revokeUserToken(clientId, clientSecret, secret.accessToken, this.fetchFn);
  }

  private installationViews(): GithubInstallationView[] {
    const links = this.sql
      .exec<{ installation_id: number; account: string | null }>("SELECT installation_id, account FROM github_login_installations")
      .toArray();
    return this.sql
      .exec<{ installation_id: number; target: string | null; target_type: string | null }>(
        "SELECT installation_id, target, target_type FROM github_installations ORDER BY target, installation_id"
      )
      .toArray()
      .map((row) => {
        const manageUrl = manageInstallationUrl(row.installation_id, row.target ?? undefined, row.target_type ?? undefined);
        return {
          id: row.installation_id,
          ...(row.target ? { target: row.target } : {}),
          ...(row.target_type ? { targetType: row.target_type } : {}),
          reachedBy: links.flatMap((link) => (link.installation_id === row.installation_id && link.account ? [link.account] : [])),
          ...(manageUrl ? { manageUrl } : {})
        };
      });
  }

  private async cachedRepoToken(
    key: string,
    login: string
  ): Promise<{ readonly token: string; readonly expiresAt: number } | undefined> {
    const row = this.sql
      .exec<{ id: string; envelope: string; expires_at: number }>(
        "SELECT id, envelope, expires_at FROM github_tokens WHERE key = ? AND login = ? ORDER BY expires_at DESC LIMIT 1",
        key,
        login
      )
      .toArray()[0];
    if (!row || row.expires_at - Date.now() <= INSTALLATION_TOKEN_REUSE_MS) return undefined;
    try {
      const opened = await openJson<string>(await this.keyring(), row.envelope, mintedTokenAad(this.userId, row.id));
      return { token: opened.value, expiresAt: row.expires_at };
    } catch (error) {
      if (error instanceof VaultUnavailable) throw error;
      return undefined;
    }
  }

  private async usableMaterial(
    slot: string,
    authorize: (row: AccountRow) => VaultFailure | undefined,
    forceRefresh = false,
    requireActive = false
  ): Promise<VaultResult<{ readonly generation: number; readonly material: GrantMaterial }>> {
    const adapter = this.adapter();
    const { provider } = this;
    let refreshed = false;
    for (let pass = 0; pass < 4; pass++) {
      if (requireActive && this.getMeta("active") !== slot) {
        return fail("slot_mismatch", `active ${provider} account changed`);
      }
      const row = this.row(slot);
      if (!row) return fail("not_found", `no such ${provider} account`);
      if (row.status !== "connected") return fail("needs_reconnect", `${provider} must be reconnected`);
      const refused = authorize(row);
      if (refused) return refused;
      if (hardExpired(row, Date.now())) {
        this.markReconnect(slot, row.generation, "expired");
        return fail("needs_reconnect", `${provider} credential expired; reconnect it`);
      }
      const secret = await this.open(row);
      if (requireActive && this.getMeta("active") !== slot) {
        return fail("slot_mismatch", `active ${provider} account changed`);
      }
      const latest = this.row(slot);
      if (!latest) return fail("not_found", `no such ${provider} account`);
      if (latest.status !== "connected") return fail("needs_reconnect", `${provider} must be reconnected`);
      const refusedNow = authorize(latest);
      if (refusedNow) return refusedNow;
      if (hardExpired(latest, Date.now())) {
        this.markReconnect(slot, latest.generation, "expired");
        return fail("needs_reconnect", `${provider} credential expired; reconnect it`);
      }
      if (latest.generation !== row.generation) continue;

      const now = Date.now();
      const current = { generation: latest.generation, material: adapter.grant(secret, now) };
      const wantsForceRefresh =
        forceRefresh && !SINGLE_USE_REFRESH.has(provider) && adapter.refreshable(secret) && adapter.refresh !== undefined;
      if (refreshed || (!wantsForceRefresh && !adapter.refreshDue(secret, now))) return ok(current);
      const stillValid = current.material.expiresAt > now;
      if (stillValid && now - (latest.last_attempt_at ?? 0) < REFRESH_BACKOFF_MS) return ok(current);

      const done = await this.refreshOnce(latest, secret);
      if (requireActive && this.getMeta("active") !== slot) {
        return fail("slot_mismatch", `active ${provider} account changed`);
      }
      if (done.kind === "ok") {
        refreshed = true;
        continue;
      }
      if (done.kind === "reconnect") return fail("needs_reconnect", `${provider} refresh was rejected: ${done.reason}`);
      const afterRefresh = this.row(slot);
      if (!afterRefresh) return fail("not_found", `no such ${provider} account`);
      if (afterRefresh.status !== "connected") return fail("needs_reconnect", `${provider} must be reconnected`);
      const refusedAfter = authorize(afterRefresh);
      if (refusedAfter) return refusedAfter;
      if (hardExpired(afterRefresh, Date.now())) {
        this.markReconnect(slot, afterRefresh.generation, "expired");
        return fail("needs_reconnect", `${provider} credential expired; reconnect it`);
      }
      if (afterRefresh.generation !== row.generation) continue;
      if (current.material.expiresAt > Date.now()) return ok(current);
      return fail("upstream", `${provider} refresh failed: ${done.reason}`);
    }
    return fail("unavailable", "credential changed concurrently; retry");
  }

  private async pollOnce(userId: string, flowId: string): Promise<VaultResult<GithubDevicePoll>> {
    const clientId = this.env.GITHUB_APP_CLIENT_ID;
    if (!clientId) return fail("unavailable", "GitHub App is not configured");
    const flow = this.flow(flowId);
    if (!flow) return fail("not_found", "no such GitHub device flow");
    const now = Date.now();
    const finished = (state: "connected" | "failed", extra: { account?: string; alreadyConnected?: boolean; error?: string }) => {
      this.sql.exec("DELETE FROM github_flows WHERE flow_id = ?", flowId);
      return ok<GithubDevicePoll>({ state, ...extra });
    };
    if (now >= flow.expires_at) return finished("failed", { error: "expired" });
    if (now < flow.next_poll_at) return ok<GithubDevicePoll>({ state: "pending" });

    const deviceCode = await this.openFlow(userId, flow);
    const result = await pollDeviceFlow(clientId, deviceCode, flow.interval_secs, this.fetchFn);
    const later = (intervalSecs: number) => {
      this.sql.exec(
        "UPDATE github_flows SET interval_secs = ?, next_poll_at = ? WHERE flow_id = ?",
        intervalSecs,
        Date.now() + intervalSecs * 1000,
        flowId
      );
      return ok<GithubDevicePoll>({ state: "pending" });
    };
    switch (result.kind) {
      case "pending":
        return later(flow.interval_secs);
      case "slow_down":
        return later(result.intervalSecs);
      case "transient":
        console.warn(JSON.stringify({ event: "vault.github.poll", transient: result.reason }));
        return later(flow.interval_secs);
      case "expired":
        return finished("failed", { error: "expired" });
      case "denied":
        return finished("failed", { error: "access_denied" });
      case "failed":
        return finished("failed", { error: result.error });
      case "token": {
        const accessToken = typeof result.body.access_token === "string" ? result.body.access_token : "";
        const login = await fetchGithubLogin(accessToken, this.fetchFn);
        const secret = parseGithubToken(result.body, Date.now(), login);
        if (!secret) return finished("failed", { error: "unexpected token response" });
        const stored = await this.store(secret, parseDevices(flow.authorized_devices), {});
        if (!stored.ok) return finished("failed", { error: stored.message });
        return finished("connected", {
          ...(login ? { account: login } : {}),
          ...(stored.value.added ? {} : { alreadyConnected: true })
        });
      }
    }
  }

  private refreshOnce(row: AccountRow, secret: unknown): Promise<RefreshDone> {
    const inflight = this.refreshing.get(row.slot);
    if (inflight) return inflight;
    const run = this.runRefresh(row, secret).finally(() => {
      if (this.refreshing.get(row.slot) === run) this.refreshing.delete(row.slot);
    });
    this.refreshing.set(row.slot, run);
    return run;
  }

  private async runRefresh(row: AccountRow, secret: unknown): Promise<RefreshDone> {
    const adapter = this.adapter();
    const { userId, provider } = this;
    if (!adapter.refresh) return { kind: "transient", reason: "provider does not refresh" };
    const keyring = await this.keyring();
    const outcome = await adapter.refresh(secret, {
      fetch: this.fetchFn,
      now: Date.now(),
      githubClientId: this.env.GITHUB_APP_CLIENT_ID,
      githubClientSecret: this.env.GITHUB_APP_CLIENT_SECRET,
      antigravityClientId: this.env.ANTIGRAVITY_OAUTH_CLIENT_ID,
      antigravityClientSecret: this.env.ANTIGRAVITY_OAUTH_CLIENT_SECRET
    });
    let generation = row.generation;
    const done = await this.ctx.blockConcurrencyWhile(async (): Promise<RefreshDone> => {
      const current = this.row(row.slot);
      if (!current || current.generation !== row.generation) return { kind: "ok" };
      const now = Date.now();
      switch (outcome.kind) {
        case "ok": {
          generation = this.lastGeneration() + 1;
          const envelope = await sealJson(keyring, outcome.secret, recordAad(userId, provider, generation));
          this.sql.exec(
            `UPDATE accounts SET generation = ?, envelope = ?, account = ?, hard_expires_at = ?,
               last_refresh_at = ?, last_attempt_at = ?, last_error = NULL, failures = 0 WHERE slot = ?`,
            generation,
            envelope,
            parseProfile(current.profile).email ?? adapter.account(outcome.secret) ?? current.account,
            adapter.hardExpiresAt?.(outcome.secret) ?? null,
            now,
            now,
            row.slot
          );
          this.setMeta("last_generation", String(generation));
          return { kind: "ok" };
        }
        case "reconnect":
          this.sql.exec(
            `UPDATE accounts SET status = 'needs_reconnect', last_attempt_at = ?, last_error = ?,
               failures = failures + 1 WHERE slot = ?`,
            now,
            outcome.reason,
            row.slot
          );
          return outcome;
        case "transient":
          this.sql.exec(
            "UPDATE accounts SET last_attempt_at = ?, last_error = ?, failures = failures + 1 WHERE slot = ?",
            now,
            outcome.reason,
            row.slot
          );
          return outcome;
      }
    });
    const detail = done.kind === "ok" ? `generation ${generation}` : `${done.kind}: ${done.reason}`;
    console.log(JSON.stringify({ event: "vault.refresh", provider, ok: done.kind === "ok", detail }));
    await this.audit({ event: done.kind === "ok" ? "refresh" : "refresh_failed", provider, detail });
    return done;
  }

  private async store(
    secret: unknown,
    authorizedDevices: string[],
    profile: VaultAccountProfile
  ): Promise<VaultResult<{ readonly slot: string; readonly added: boolean }>> {
    const keyring = await this.keyring();
    const identity = await this.identityOf(secret, profile);
    const adapter = this.adapter();
    return this.ctx.blockConcurrencyWhile(async (): Promise<VaultResult<{ readonly slot: string; readonly added: boolean }>> => {
      const existing = identity === undefined ? undefined : this.rows().find((row) => row.identity === identity);
      const most = this.provider === "github" ? MAX_GITHUB_LOGINS : MAX_ACCOUNTS;
      if (!existing && this.rows().length >= most) {
        return fail("bad_request", `at most ${most} ${this.provider} accounts; remove one first`);
      }
      const slot = existing?.slot ?? newSlot();
      const generation = this.lastGeneration() + 1;
      const envelope = await sealJson(keyring, secret, recordAad(this.userId, this.provider, generation));
      const now = Date.now();
      this.sql.exec(
        `INSERT INTO accounts (slot, generation, status, kind, identity, account, profile, authorized_devices, envelope,
           created_at, updated_at, hard_expires_at, last_refresh_at, last_attempt_at, last_error, failures)
         VALUES (?, ?, 'connected', ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL, NULL, 0)
         ON CONFLICT(slot) DO UPDATE SET generation = excluded.generation, status = excluded.status,
           kind = excluded.kind, identity = excluded.identity, account = excluded.account,
           profile = excluded.profile, authorized_devices = excluded.authorized_devices,
           envelope = excluded.envelope, updated_at = excluded.updated_at,
           hard_expires_at = excluded.hard_expires_at, last_refresh_at = NULL,
           last_attempt_at = NULL, last_error = NULL, failures = 0`,
        slot,
        generation,
        kindOf(this.provider, secret),
        identity ?? null,
        profile.email ?? adapter.account(secret) ?? null,
        JSON.stringify(profile),
        JSON.stringify(authorizedDevices),
        envelope,
        existing?.created_at ?? now,
        now,
        adapter.hardExpiresAt?.(secret) ?? null
      );
      this.setMeta("last_generation", String(generation));
      this.setMeta("active", slot);
      return ok({ slot, added: !existing });
    });
  }

  private async identityOf(secret: unknown, profile: VaultAccountProfile): Promise<string | undefined> {
    const value = (secret ?? {}) as Record<string, unknown>;
    const adapter = this.adapter();
    if (adapter.identity) return adapter.identity(secret, profile);
    if (isKeyProvider(this.provider)) {
      if (this.provider === "anthropic-key" && typeof value.baseUrl === "string" && typeof value.key === "string") {
        return `key:${await keyId(utf8(JSON.stringify([value.baseUrl, value.key])))}`;
      }
      return typeof value.key === "string" ? `key:${await keyId(utf8(value.key))}` : undefined;
    }
    switch (this.provider) {
      case "github":
        return typeof value.login === "string" ? `login:${value.login.toLowerCase()}` : undefined;
      case "codex": {
        const email = typeof value.idToken === "string" ? codexEmail(value.idToken) : undefined;
        return email ? `chatgpt:${email.toLowerCase()}|${String(value.accountId ?? "")}` : undefined;
      }
      case "claude":
        return profile.email && value.kind === "oauth"
          ? `claude:${profile.email.toLowerCase()}|${(profile.organization ?? "").toLowerCase()}`
          : undefined;
    }
  }

  private toGrant(generation: number, material: GrantMaterial, slot: string): Grant {
    return {
      provider: this.provider,
      accessToken: material.accessToken,
      expiresAt: material.expiresAt,
      slot,
      generation,
      ...(material.accountId ? { accountId: material.accountId } : {}),
      ...(material.idToken ? { idToken: material.idToken } : {}),
      ...(material.account ? { account: material.account } : {}),
      ...(material.scopes ? { scopes: [...material.scopes] } : {}),
      ...(material.subscriptionType ? { subscriptionType: material.subscriptionType } : {}),
      ...(material.settings && Object.keys(material.settings).length > 0 ? { settings: { ...material.settings } } : {})
    };
  }

  private markReconnect(slot: string, generation: number, reason: string): void {
    this.sql.exec(
      "UPDATE accounts SET status = 'needs_reconnect', last_error = ? WHERE slot = ? AND generation = ?",
      reason,
      slot,
      generation
    );
  }

  private async open(row: AccountRow): Promise<unknown> {
    const keyring = await this.keyring();
    const aad = recordAad(this.userId, this.provider, row.generation);
    let opened: Awaited<ReturnType<typeof openJson<unknown>>>;
    try {
      opened = await openJson<unknown>(keyring, row.envelope, aad);
    } catch (error) {
      if (error instanceof VaultUnavailable) throw error;
      throw new RecordUnreadable(`${this.provider} record (generation ${row.generation}) could not be decrypted`);
    }
    if (opened.opened.rewrap) {
      const envelope = await seal(keyring, opened.opened.plaintext, aad);
      this.sql.exec(
        "UPDATE accounts SET envelope = ? WHERE slot = ? AND generation = ? AND envelope = ?",
        envelope,
        row.slot,
        row.generation,
        row.envelope
      );
      console.log(JSON.stringify({ event: "vault.rewrap", provider: this.provider, from: opened.opened.kid, to: keyring.current.kid }));
    }
    return opened.value;
  }

  private async openFlow(userId: string, flow: FlowRow): Promise<string> {
    try {
      return (await openJson<string>(await this.keyring(), flow.envelope, flowAad(userId, flow.flow_id))).value;
    } catch (error) {
      if (error instanceof VaultUnavailable) throw error;
      throw new RecordUnreadable("GitHub device flow could not be decrypted");
    }
  }

  private keyring(): Promise<Keyring> {
    return loadKeyring(this.env);
  }

  private adapter(): ProviderAdapter<unknown> {
    return adapterFor(this.provider);
  }

  private async guard<T>(run: () => Promise<VaultResult<T>>): Promise<VaultResult<T>> {
    try {
      return await run();
    } catch (error) {
      return this.failureOf(error);
    }
  }

  private failureOf(error: unknown): VaultFailure {
    if (error instanceof VaultUnavailable) return fail("unavailable", error.message, 503);
    if (error instanceof RecordUnreadable) {
      console.error(JSON.stringify({ event: "vault.unreadable", provider: this.provider, message: error.message }));
      return fail("unavailable", error.message, 500);
    }
    console.error(JSON.stringify({ event: "vault.error", provider: this.provider, message: errorMessage(error) }));
    return fail("unavailable", "internal vault error", 500);
  }

  private async audit(entry: AuditEntry): Promise<void> {
    try {
      await devicesStub(this.env, this.userId).audit(this.userId, entry);
    } catch (error) {
      console.error(JSON.stringify({ event: "vault.audit.error", message: errorMessage(error) }));
    }
  }

  private claim(userId: string, provider: VaultProviderId): VaultFailure | undefined {
    if (isPurged(this.sql) || this.getMeta("purging") === "1") return purgedFailure();
    const owner = this.getMeta("owner");
    const slot = this.getMeta("provider");
    if (owner === undefined || slot === undefined) {
      this.setMeta("owner", userId);
      this.setMeta("provider", provider);
    } else if (owner !== userId || slot !== provider) {
      return fail("forbidden", "vault object belongs to another slot");
    }
    this.userId = userId;
    this.provider = provider;
    return undefined;
  }

  private rows(): AccountRow[] {
    return this.sql.exec<AccountRow>("SELECT * FROM accounts ORDER BY created_at, slot").toArray();
  }

  private row(slot: string): AccountRow | undefined {
    return this.sql.exec<AccountRow>("SELECT * FROM accounts WHERE slot = ?", slot).toArray()[0];
  }

  private activeRow(): AccountRow | undefined {
    const slot = this.getMeta("active");
    return slot === undefined ? undefined : this.row(slot);
  }

  private accountViews(): VaultAccountView[] {
    const active = this.getMeta("active");
    const now = Date.now();
    return this.rows().map((row) => ({
      slot: row.slot,
      status: statusOf(row, now),
      active: row.slot === active,
      kind: (ACCOUNT_KINDS.includes(row.kind as AccountKind) ? row.kind : "oauth") as AccountKind,
      ...(row.account ? { account: row.account } : {}),
      ...parseProfile(row.profile),
      ...(row.kind === "github" && row.account
        ? { avatarUrl: `https://github.com/${encodeURIComponent(row.account)}.png?size=64` }
        : {}),
      authorizedDevices: parseDevices(row.authorized_devices),
      createdAt: row.created_at,
      updatedAt: row.updated_at
    }));
  }

  private flow(flowId: string): FlowRow | undefined {
    return this.sql.exec<FlowRow>("SELECT * FROM github_flows WHERE flow_id = ?", flowId).toArray()[0];
  }

  private lastGeneration(): number {
    const stored = this.sql.exec<{ g: number | null }>("SELECT MAX(generation) AS g FROM accounts").toArray()[0]?.g ?? 0;
    return Math.max(Number(this.getMeta("last_generation") ?? 0), stored);
  }

  private getMeta(key: string): string | undefined {
    return this.sql.exec<{ value: string }>("SELECT value FROM meta WHERE key = ?", key).toArray()[0]?.value;
  }

  private setMeta(key: string, value: string): void {
    this.sql.exec("INSERT INTO meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value", key, value);
  }

  private deleteMeta(key: string): void {
    this.sql.exec("DELETE FROM meta WHERE key = ?", key);
  }
}

const ACCOUNT_KINDS: readonly AccountKind[] = ["oauth", "setup-token", "api-key", "github"];

const newSlot = (): string => `a${randomId(9)}`;

const errorMessage = (error: unknown): string => (error instanceof Error ? error.message : String(error));
