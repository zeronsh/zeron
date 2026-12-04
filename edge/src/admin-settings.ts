/**
 * Admin Settings & Connections overview API (`/api/settings`, `/api/connections`,
 * `/api/github/app/repos`) backed by D1 `admin_settings`.
 */
import { checkAdminCsrf, parseAdminAccess, resolveAdminAuth, type AdminActor } from "./admin-auth";
import { getChatGptConnectionStatus } from "./admin-chatgpt";
import {
  buildRecordVerifiedExternalRepoStmt,
  getAdminGithubConnectionStatus,
  isFirstPartyOwner,
  isFirstPartyRepo,
  isValidRepoName,
  listAdminOwnedGithubRepos,
  listVerifiedExternalRepos,
  listVerifiedExternalReposStrict,
  resolveAllAdminGithubTokens,
  verifyAdminOwnsGithubRepo,
  type AdminPersonalGithubRepo,
  type ResolvedAdminGithubToken,
  type VerifiedExternalRepo
} from "./admin-github";
import { CLOUD_MODELS } from "./cloud/models";
import type { Env } from "./env";
import type { ReviewDepth } from "./pr-review-grade";

export type BoatMachineClass = "small" | "default" | "large";
export const VALID_REASONING_EFFORTS = ["low", "medium", "high", "xhigh", "max", "ultra"] as const;
export type ReasoningEffort = (typeof VALID_REASONING_EFFORTS)[number];
export const isValidReasoningEffort = (v: unknown): v is ReasoningEffort =>
  typeof v === "string" && (VALID_REASONING_EFFORTS as readonly string[]).includes(v);

export interface AdminSettings {
  readonly syncedRepos: readonly string[];
  readonly autoSyncEnabled: boolean;
  readonly defaultModel: string;
  readonly defaultReasoningEffort: ReasoningEffort;
  readonly reviewDepth: ReviewDepth;
  readonly enableSpecialists: boolean;
  readonly enableBoatVm: boolean;
  readonly boatMachine: BoatMachineClass;
  readonly autoPostReviews: boolean;
  readonly customInstructions: string;
  readonly updatedBy: string | null;
  readonly updatedAt: number;
}

export const DEFAULT_REVIEW_MODEL = "gpt-6.2-sol";

export const DEFAULT_ADMIN_SETTINGS: AdminSettings = {
  syncedRepos: ["zeronsh/zeron"],
  autoSyncEnabled: true,
  defaultModel: DEFAULT_REVIEW_MODEL,
  defaultReasoningEffort: "high",
  reviewDepth: "full",
  enableSpecialists: true,
  enableBoatVm: true,
  boatMachine: "default",
  autoPostReviews: true,
  customInstructions: "",
  updatedBy: null,
  updatedAt: 0
};

interface SettingsRow {
  synced_repos_json: string;
  auto_sync_enabled: number;
  default_model: string;
  default_reasoning_effort: string;
  review_depth: string;
  enable_specialists: number;
  enable_boat_vm: number;
  boat_machine: string;
  auto_post_reviews: number;
  custom_instructions: string;
  updated_by: string | null;
  updated_at: number;
}

const json = (body: unknown, status = 200): Response =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" }
  });

export const isAllowedAdminOwner = (owner: string): boolean => isFirstPartyOwner(owner);

export const isAllowedAdminRepo = (repo: string): boolean => isFirstPartyRepo(repo);

export class AdminRepoVerificationError extends Error {
  readonly status: number;
  readonly code: string;
  constructor(status: number, code: string, message: string) {
    super(message);
    this.name = "AdminRepoVerificationError";
    this.status = status;
    this.code = code;
  }
}

const parseReposJson = (raw: string, verifiedExternal: ReadonlyMap<string, VerifiedExternalRepo>): string[] => {
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return [...DEFAULT_ADMIN_SETTINGS.syncedRepos];
    const clean: string[] = [];
    for (const item of parsed) {
      if (typeof item !== "string") continue;
      const trimmed = item.trim();
      if (!isValidRepoName(trimmed)) continue;
      if (isAllowedAdminRepo(trimmed)) {
        clean.push(trimmed);
      } else {
        const verified = verifiedExternal.get(trimmed.toLowerCase());
        if (verified && typeof verified.githubRepoId === "number" && verified.githubRepoId > 0) {
          clean.push(verified.fullName);
        }
      }
    }
    return clean.length > 0 ? [...new Set(clean)] : [...DEFAULT_ADMIN_SETTINGS.syncedRepos];
  } catch {
    return [...DEFAULT_ADMIN_SETTINGS.syncedRepos];
  }
};

const hydrateAdminSettings = (
  row: SettingsRow | null,
  verifiedExternal: ReadonlyMap<string, VerifiedExternalRepo>
): AdminSettings => {
  if (!row) return DEFAULT_ADMIN_SETTINGS;
  const effort: ReasoningEffort = isValidReasoningEffort(row.default_reasoning_effort)
    ? row.default_reasoning_effort
    : "high";
  const depth: ReviewDepth =
    row.review_depth === "quick" || row.review_depth === "full" || row.review_depth === "deep"
      ? row.review_depth
      : "full";
  const machine: BoatMachineClass =
    row.boat_machine === "small" || row.boat_machine === "default" || row.boat_machine === "large"
      ? row.boat_machine
      : "default";

  return {
    syncedRepos: parseReposJson(row.synced_repos_json, verifiedExternal),
    autoSyncEnabled: row.auto_sync_enabled !== 0,
    defaultModel: row.default_model || DEFAULT_ADMIN_SETTINGS.defaultModel,
    defaultReasoningEffort: effort,
    reviewDepth: depth,
    enableSpecialists: row.enable_specialists !== 0,
    enableBoatVm: row.enable_boat_vm !== 0,
    boatMachine: machine,
    autoPostReviews: row.auto_post_reviews !== 0,
    customInstructions: row.custom_instructions ?? "",
    updatedBy: row.updated_by,
    updatedAt: row.updated_at
  };
};

/**
 * Authoritative settings lookup that throws on D1 errors in either `admin_settings`
 * or `admin_verified_repos` so callers making destructive decisions (like dropping
 * pending webhook work for a removed repo) can distinguish outages from absence.
 */
export const loadAdminSettingsStrict = async (env: Env): Promise<AdminSettings> => {
  if (!env.ERRORS_DB) {
    throw new Error("ERRORS_DB binding is unavailable.");
  }
  const [row, verifiedExternal] = await Promise.all([
    env.ERRORS_DB.prepare(
      `SELECT synced_repos_json, auto_sync_enabled, default_model, default_reasoning_effort,
              review_depth, enable_specialists, enable_boat_vm, boat_machine,
              auto_post_reviews, custom_instructions, updated_by, updated_at
       FROM admin_settings WHERE id = 'default'`
    ).first<SettingsRow>(),
    listVerifiedExternalReposStrict(env)
  ]);
  return hydrateAdminSettings(row, verifiedExternal);
};

export const loadAdminSettings = async (env: Env): Promise<AdminSettings> => {
  if (!env.ERRORS_DB) return DEFAULT_ADMIN_SETTINGS;
  const [row, verifiedExternal] = await Promise.all([
    env.ERRORS_DB.prepare(
      `SELECT synced_repos_json, auto_sync_enabled, default_model, default_reasoning_effort,
              review_depth, enable_specialists, enable_boat_vm, boat_machine,
              auto_post_reviews, custom_instructions, updated_by, updated_at
       FROM admin_settings WHERE id = 'default'`
    )
      .first<SettingsRow>()
      .catch(() => null),
    listVerifiedExternalRepos(env)
  ]);
  return hydrateAdminSettings(row, verifiedExternal);
};

export interface AdminSettingsPatch {
  readonly syncedRepos?: readonly string[];
  readonly autoSyncEnabled?: boolean;
  readonly defaultModel?: string;
  readonly defaultReasoningEffort?: ReasoningEffort;
  readonly reviewDepth?: ReviewDepth;
  readonly enableSpecialists?: boolean;
  readonly enableBoatVm?: boolean;
  readonly boatMachine?: BoatMachineClass;
  readonly autoPostReviews?: boolean;
  readonly customInstructions?: string;
}

export const saveAdminSettings = async (
  env: Env,
  patch: AdminSettingsPatch,
  actor: AdminActor,
  nowMs = Date.now()
): Promise<AdminSettings> => {
  if (!env.ERRORS_DB) throw new Error("ERRORS_DB is not configured.");

  let validatedRepos: string[] | undefined;
  const newlyVerifiedRecords: VerifiedExternalRepo[] = [];
  if (Array.isArray(patch.syncedRepos)) {
    const verifiedMap = await listVerifiedExternalReposStrict(env);
    let cachedUserAccounts: readonly ResolvedAdminGithubToken[] | null = null;
    const seen = new Set<string>();
    const clean: string[] = [];

    for (const raw of patch.syncedRepos) {
      if (typeof raw !== "string") continue;
      const trimmed = raw.trim();
      if (!isValidRepoName(trimmed)) continue;
      const key = trimmed.toLowerCase();
      if (seen.has(key)) continue;

      if (isAllowedAdminRepo(trimmed)) {
        seen.add(key);
        clean.push(trimmed);
        continue;
      }

      const existingVerified = verifiedMap.get(key);
      if (
        existingVerified &&
        typeof existingVerified.githubRepoId === "number" &&
        Number.isSafeInteger(existingVerified.githubRepoId) &&
        existingVerified.githubRepoId > 0
      ) {
        seen.add(key);
        clean.push(existingVerified.fullName);
        continue;
      }

      // External repo outside zeronsh (or legacy approval missing immutable github_repo_id):
      // verify ownership via any of the calling admin's connected GitHub accounts
      if (cachedUserAccounts === null) {
        cachedUserAccounts = await resolveAllAdminGithubTokens(env, actor.userId, nowMs);
      }
      if (cachedUserAccounts.length === 0) {
        throw new AdminRepoVerificationError(
          403,
          "github_not_connected",
          `Connect your GitHub account under Settings → Connections to verify ownership of "${trimmed}" before adding repositories outside zeronsh.`
        );
      }

      const repoOwnerLower = (trimmed.split("/")[0] ?? "").toLowerCase();
      const orderedAccounts = [
        ...cachedUserAccounts.filter((a) => a.login.toLowerCase() === repoOwnerLower),
        ...cachedUserAccounts.filter((a) => a.login.toLowerCase() !== repoOwnerLower)
      ];

      let matchedAccount: ResolvedAdminGithubToken | null = null;
      let matchedFullName: string | null = null;
      let matchedRepoId: number | null = null;
      let lastError: { status: number; error: string } | null = null;

      for (const account of orderedAccounts) {
        const verified = await verifyAdminOwnsGithubRepo(account.token, account.login, trimmed);
        if (verified.ok) {
          matchedAccount = account;
          matchedFullName = verified.fullName;
          matchedRepoId = verified.repoId;
          break;
        }
        lastError = { status: verified.status, error: verified.error };
      }

      if (!matchedAccount || !matchedFullName || matchedRepoId === null) {
        const loginsList = cachedUserAccounts.map((a) => `@${a.login}`).join(", ");
        const errMsg =
          cachedUserAccounts.length > 1
            ? `None of your connected GitHub accounts (${loginsList}) own or have write access to ${trimmed}. Only repos you own or have write access to can be added outside zeronsh.`
            : lastError?.error ?? `Your connected GitHub account does not have access to ${trimmed}.`;
        throw new AdminRepoVerificationError(lastError?.status ?? 403, "repo_not_owned", errMsg);
      }

      const record: VerifiedExternalRepo = {
        repo: matchedFullName.toLowerCase(),
        fullName: matchedFullName,
        ownerUserId: actor.userId,
        ownerGithubLogin: matchedAccount.login,
        githubRepoId: matchedRepoId,
        verifiedAt: nowMs
      };
      newlyVerifiedRecords.push(record);
      verifiedMap.set(record.repo, record);
      seen.add(record.repo);
      clean.push(record.fullName);
    }

    validatedRepos = clean.slice(0, 30);
  }

  // Only update columns explicitly supplied and validated in this PATCH on conflict so concurrent
  // saves on disjoint settings (e.g. syncedRepos vs autoPostReviews) never overwrite each other.
  const hasAutoSync = typeof patch.autoSyncEnabled === "boolean";
  const hasDefaultModel =
    typeof patch.defaultModel === "string" &&
    patch.defaultModel.trim().length > 0 &&
    patch.defaultModel.trim().length <= 80;
  const hasReasoningEffort = isValidReasoningEffort(patch.defaultReasoningEffort);
  const hasReviewDepth =
    patch.reviewDepth === "quick" || patch.reviewDepth === "full" || patch.reviewDepth === "deep";
  const hasEnableSpecialists = typeof patch.enableSpecialists === "boolean";
  const hasEnableBoatVm = typeof patch.enableBoatVm === "boolean";
  const hasBoatMachine =
    patch.boatMachine === "small" || patch.boatMachine === "default" || patch.boatMachine === "large";
  const hasAutoPostReviews = typeof patch.autoPostReviews === "boolean";
  const hasCustomInstructions = typeof patch.customInstructions === "string";

  const insertVals = {
    syncedRepos: validatedRepos ?? [...DEFAULT_ADMIN_SETTINGS.syncedRepos],
    autoSyncEnabled: hasAutoSync ? patch.autoSyncEnabled! : DEFAULT_ADMIN_SETTINGS.autoSyncEnabled,
    defaultModel: hasDefaultModel ? patch.defaultModel!.trim() : DEFAULT_ADMIN_SETTINGS.defaultModel,
    defaultReasoningEffort: hasReasoningEffort
      ? patch.defaultReasoningEffort!
      : DEFAULT_ADMIN_SETTINGS.defaultReasoningEffort,
    reviewDepth: hasReviewDepth ? patch.reviewDepth! : DEFAULT_ADMIN_SETTINGS.reviewDepth,
    enableSpecialists: hasEnableSpecialists ? patch.enableSpecialists! : DEFAULT_ADMIN_SETTINGS.enableSpecialists,
    enableBoatVm: hasEnableBoatVm ? patch.enableBoatVm! : DEFAULT_ADMIN_SETTINGS.enableBoatVm,
    boatMachine: hasBoatMachine ? patch.boatMachine! : DEFAULT_ADMIN_SETTINGS.boatMachine,
    autoPostReviews: hasAutoPostReviews ? patch.autoPostReviews! : DEFAULT_ADMIN_SETTINGS.autoPostReviews,
    customInstructions: hasCustomInstructions
      ? patch.customInstructions!.slice(0, 8000)
      : DEFAULT_ADMIN_SETTINGS.customInstructions
  };

  const conflictUpdates: string[] = [];
  if (validatedRepos !== undefined) conflictUpdates.push("synced_repos_json = excluded.synced_repos_json");
  if (hasAutoSync) conflictUpdates.push("auto_sync_enabled = excluded.auto_sync_enabled");
  if (hasDefaultModel) conflictUpdates.push("default_model = excluded.default_model");
  if (hasReasoningEffort) conflictUpdates.push("default_reasoning_effort = excluded.default_reasoning_effort");
  if (hasReviewDepth) conflictUpdates.push("review_depth = excluded.review_depth");
  if (hasEnableSpecialists) conflictUpdates.push("enable_specialists = excluded.enable_specialists");
  if (hasEnableBoatVm) conflictUpdates.push("enable_boat_vm = excluded.enable_boat_vm");
  if (hasBoatMachine) conflictUpdates.push("boat_machine = excluded.boat_machine");
  if (hasAutoPostReviews) conflictUpdates.push("auto_post_reviews = excluded.auto_post_reviews");
  if (hasCustomInstructions) conflictUpdates.push("custom_instructions = excluded.custom_instructions");
  conflictUpdates.push("updated_by = excluded.updated_by");
  conflictUpdates.push("updated_at = excluded.updated_at");

  const stmts: D1PreparedStatement[] = [];
  if (validatedRepos !== undefined) {
    const keptExternalKeys = validatedRepos
      .filter((r) => !isAllowedAdminRepo(r))
      .map((r) => r.toLowerCase());
    for (const record of newlyVerifiedRecords) {
      if (keptExternalKeys.includes(record.repo)) {
        stmts.push(buildRecordVerifiedExternalRepoStmt(env.ERRORS_DB, record));
      }
    }
    if (keptExternalKeys.length === 0) {
      stmts.push(env.ERRORS_DB.prepare(`DELETE FROM admin_verified_repos`));
    } else {
      const placeholders = keptExternalKeys.map(() => "?").join(", ");
      stmts.push(
        env.ERRORS_DB.prepare(`DELETE FROM admin_verified_repos WHERE repo NOT IN (${placeholders})`).bind(
          ...keptExternalKeys
        )
      );
    }
  }

  stmts.push(
    env.ERRORS_DB.prepare(
      `INSERT INTO admin_settings
         (id, synced_repos_json, auto_sync_enabled, default_model, default_reasoning_effort,
          review_depth, enable_specialists, enable_boat_vm, boat_machine,
          auto_post_reviews, custom_instructions, updated_by, updated_at)
       VALUES ('default', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
       ON CONFLICT(id) DO UPDATE SET
         ${conflictUpdates.join(",\n       ")}`
    ).bind(
      JSON.stringify(insertVals.syncedRepos),
      insertVals.autoSyncEnabled ? 1 : 0,
      insertVals.defaultModel,
      insertVals.defaultReasoningEffort,
      insertVals.reviewDepth,
      insertVals.enableSpecialists ? 1 : 0,
      insertVals.enableBoatVm ? 1 : 0,
      insertVals.boatMachine,
      insertVals.autoPostReviews ? 1 : 0,
      insertVals.customInstructions,
      actor.email,
      nowMs
    )
  );

  await env.ERRORS_DB.batch(stmts);

  return loadAdminSettings(env);
};

export const handleAdminSettingsApi = async (
  request: Request,
  env: Env,
  url: URL,
  nowMs = Date.now()
): Promise<Response | undefined> => {
  const isSettings = url.pathname === "/api/settings";
  const isConnections = url.pathname === "/api/connections";
  const isBotRepos = url.pathname === "/api/github/app/repos";
  if (!isSettings && !isConnections && !isBotRepos) return undefined;

  const auth = await resolveAdminAuth(request, env, url, nowMs);
  if (!auth.ok) return json({ error: auth.reason }, auth.status);
  if (!checkAdminCsrf(request, url, auth.actor)) return json({ error: "csrf_failed" }, 403);

  if (isSettings && request.method === "GET") {
    const [settings, chatgpt, github] = await Promise.all([
      loadAdminSettings(env),
      getChatGptConnectionStatus(env, auth.actor.userId, url.origin, nowMs),
      getAdminGithubConnectionStatus(env, auth.actor.userId)
    ]);
    const accessEntries = parseAdminAccess(env.ADMIN_ACCESS);
    return json({
      settings,
      environment: {
        origin: url.origin,
        mcpUrl: `${url.origin}/mcp`,
        webhookUrl: `${url.origin}/webhooks/github`,
        boatConfigured: Boolean(env.BOAT_API_KEY),
        boatApiBase: env.BOAT_API_BASE ?? "https://boat.dev/api/v1",
        vaultConfigured: Boolean(env.VAULT),
        prReviewerConfigured: Boolean(env.PR_REVIEWERS),
        dbConfigured: Boolean(env.ERRORS_DB),
        authMode: env.AUTH_MODE,
        adminAccessCount: accessEntries.length,
        webhookSecretConfigured: Boolean(env.GITHUB_WEBHOOK_SECRET)
      },
      connections: {
        chatgpt,
        github
      },
      models: CLOUD_MODELS.codex.map((m) => ({
        id: m.id,
        label: m.label,
        description: m.description,
        defaultEffort: "high" as ReasoningEffort,
        efforts: m.reasoningLevels,
        reasoningLevels: m.reasoningLevels,
        ...(m.id === DEFAULT_REVIEW_MODEL ? { isDefault: true } : {})
      }))
    });
  }

  if (isSettings && (request.method === "PATCH" || request.method === "PUT")) {
    if (!env.ERRORS_DB) return json({ error: "db_not_configured" }, 503);
    const body = (await request.json().catch(() => null)) as AdminSettingsPatch | null;
    if (!body || typeof body !== "object") return json({ error: "bad_request", message: "Invalid JSON body" }, 400);
    try {
      const updated = await saveAdminSettings(env, body, auth.actor, nowMs);
      return json({ ok: true, settings: updated });
    } catch (err) {
      if (err instanceof AdminRepoVerificationError) {
        return json({ error: err.code, message: err.message }, err.status);
      }
      throw err;
    }
  }

  if (isConnections && request.method === "GET") {
    const [chatgpt, github, botInfo] = await Promise.all([
      getChatGptConnectionStatus(env, auth.actor.userId, url.origin, nowMs),
      getAdminGithubConnectionStatus(env, auth.actor.userId),
      env.VAULT ? env.VAULT.adminGithubAppInfo().catch(() => null) : Promise.resolve(null)
    ]);
    const filteredBotInfo =
      botInfo && botInfo.ok
        ? {
            ...botInfo.value,
            installations: botInfo.value.installations
              .filter((inst) => isAllowedAdminOwner(inst.target))
              .map((inst) => ({
                ...inst,
                repos: inst.repos.filter((r) => isAllowedAdminRepo(r.fullName))
              }))
          }
        : null;
    return json({
      chatgpt,
      github,
      zeronBot:
        filteredBotInfo ?? {
          configured: false,
          installations: [],
          error: botInfo && !botInfo.ok ? botInfo.message : undefined
        },
      boatVm: {
        configured: Boolean(env.BOAT_API_KEY),
        apiBase: env.BOAT_API_BASE ?? "https://boat.dev/api/v1"
      }
    });
  }

  if (isBotRepos && request.method === "GET") {
    const [botInfo, userAccounts] = await Promise.all([
      env.VAULT ? env.VAULT.adminGithubAppInfo().catch(() => null) : Promise.resolve(null),
      resolveAllAdminGithubTokens(env, auth.actor.userId, nowMs)
    ]);

    const perAccountLists = await Promise.all(
      userAccounts.map((acc) => listAdminOwnedGithubRepos(acc.token, acc.login))
    );
    const seenPersonal = new Set<string>();
    const mergedPersonal: AdminPersonalGithubRepo[] = [];
    for (const list of perAccountLists) {
      for (const r of list) {
        const key = r.fullName.toLowerCase();
        if (seenPersonal.has(key)) continue;
        seenPersonal.add(key);
        mergedPersonal.push(r);
      }
    }
    mergedPersonal.sort((a, b) => b.pushedAt - a.pushedAt);
    const personalRepos: readonly AdminPersonalGithubRepo[] = mergedPersonal;
    const githubLogins = userAccounts.map((a) => a.login);
    const githubLogin = githubLogins[0] ?? null;

    if (!env.VAULT) {
      return json({
        configured: false,
        installations: [],
        repos: [],
        personalRepos,
        githubLogin,
        githubLogins
      });
    }
    if (!botInfo || !botInfo.ok) {
      return json(
        {
          error: botInfo ? botInfo.error : "upstream",
          message: botInfo ? botInfo.message : "Failed to load Zeron Bot installations"
        },
        botInfo ? botInfo.status : 502
      );
    }
    const installations = botInfo.value.installations
      .filter((inst) => isAllowedAdminOwner(inst.target))
      .map((inst) => ({
        ...inst,
        repos: inst.repos.filter((r) => isAllowedAdminRepo(r.fullName))
      }));
    const repos = installations.flatMap((inst) =>
      inst.repos.map((r) => ({ ...r, installationId: inst.id, owner: inst.target }))
    );
    return json({
      configured: botInfo.value.configured,
      slug: botInfo.value.slug ?? null,
      installUrl: botInfo.value.installUrl ?? null,
      installations,
      repos,
      personalRepos,
      githubLogin,
      githubLogins
    });
  }

  return undefined;
};
