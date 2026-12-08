export type VaultKeyProviderId =
  | "anthropic-key"
  | "openai-key"
  | "openrouter-key"
  | "gemini-key"
  | "xai-key"
  | "deepseek-key"
  | "ai-gateway-key"
  | "meta-key"
  | "cursor-key";

export type VaultProviderId =
  | "codex"
  | "claude"
  | "github"
  | "copilot"
  | "devin"
  | "grok"
  | "xai-oauth"
  | "nous"
  | "antigravity"
  | "muse"
  | VaultKeyProviderId;

export const VAULT_KEY_PROVIDERS: readonly VaultKeyProviderId[] = [
  "anthropic-key",
  "openai-key",
  "openrouter-key",
  "gemini-key",
  "xai-key",
  "deepseek-key",
  "ai-gateway-key",
  "meta-key",
  "cursor-key"
];

export const VAULT_PROVIDERS: readonly VaultProviderId[] = [
  "codex",
  "claude",
  "github",
  "anthropic-key",
  "openai-key",
  "openrouter-key",
  "gemini-key",
  "xai-key",
  "deepseek-key",
  "ai-gateway-key",
  "meta-key",
  "cursor-key",
  "copilot",
  "devin",
  "grok",
  "xai-oauth",
  "nous",
  "antigravity",
  "muse"
];

export const LEGACY_VAULT_PROVIDERS: readonly VaultProviderId[] = [
  "codex",
  "claude",
  "github",
  "anthropic-key",
  "openai-key"
];

export const isKeyProvider = (provider: VaultProviderId): provider is VaultKeyProviderId =>
  (VAULT_KEY_PROVIDERS as readonly string[]).includes(provider);

export interface VaultCaller {
  readonly userId: string;
  readonly orgId: string;
  readonly kind: "user" | "runner";
  readonly deviceId?: string;
}

export type VaultErrorCode =
  | "disabled"
  | "bad_request"
  | "forbidden"
  | "not_found"
  | "bad_signature"
  | "stale"
  | "slot_mismatch"
  | "device_unknown"
  | "device_revoked"
  | "not_authorized"
  | "needs_reconnect"
  | "upstream"
  | "unavailable";

export type VaultResult<T> =
  | { readonly ok: true; readonly value: T }
  | {
      readonly ok: false;
      readonly error: VaultErrorCode;
      readonly message: string;
      readonly status: number;
    };

export interface VaultProviderConnectionView {
  readonly provider: VaultProviderId;
  readonly status: "connected" | "needsReconnect";
  readonly authorizedDevices: readonly string[];
  readonly account?: string;
  readonly updatedAt: number;
  readonly accounts?: number;
  readonly hasActive?: boolean;
}

export interface VaultAccountProfile {
  readonly email?: string;
  readonly displayName?: string;
  readonly organization?: string;
  readonly plan?: string;
}

export interface VaultAccountView {
  readonly slot: string;
  readonly status: "connected" | "needsReconnect";
  readonly active: boolean;
  readonly kind: "oauth" | "setup-token" | "api-key" | "github";
  readonly account?: string;
  readonly email?: string;
  readonly displayName?: string;
  readonly organization?: string;
  readonly plan?: string;
  readonly avatarUrl?: string;
  readonly authorizedDevices: readonly string[];
  readonly createdAt: number;
  readonly updatedAt: number;
}

export interface VaultUsageView {
  readonly body: Record<string, unknown>;
  readonly fetchedAt: number;
}

export interface VaultDeviceView {
  readonly deviceId: string;
  readonly kind: "laptop" | "cloud";
  readonly enrolledAt: number;
  readonly revokedAt?: number;
  readonly parentId?: string;
}

export interface GithubRepoView {
  readonly fullName: string;
  readonly cloneUrl: string;
  readonly defaultBranch: string;
  readonly private: boolean;
  readonly description?: string;
  readonly pushedAt: number;
  readonly installationId?: number;
  readonly account?: string;
  readonly accounts?: readonly string[];
  readonly renamedFrom?: string;
}

export interface GithubInstallationView {
  readonly id: number;
  readonly target?: string;
  readonly targetType?: string;
  readonly reachedBy: readonly string[];
  readonly manageUrl?: string;
}

export interface GithubUnavailableView {
  readonly slot: string;
  readonly account?: string;
  readonly reason: "needs_reconnect" | "upstream";
}

export interface GithubListingView {
  readonly repos: readonly GithubRepoView[];
  readonly installations: readonly GithubInstallationView[];
  readonly unavailable?: readonly GithubUnavailableView[];
}

export interface VaultStatusView {
  readonly connections: readonly VaultProviderConnectionView[];
  readonly devices: readonly VaultDeviceView[];
  readonly available: true;
  readonly githubInstallUrl?: string;
}

export type VaultMaterial =
  | { readonly authJson: Record<string, unknown> }
  | { readonly claudeAiOauth: Record<string, unknown> }
  | { readonly oauthToken: string; readonly expiresAt?: number }
  | { readonly endpointKey: string; readonly baseUrl: string }
  | { readonly key: string; readonly expiresAt?: number }
  | { readonly copilotToken: string; readonly login: string }
  | { readonly devinCredentials: Record<string, unknown> }
  | { readonly grokAuth: Record<string, unknown>; readonly scope: string }
  | { readonly xaiOauth: Record<string, unknown>; readonly clientId?: string }
  | { readonly nousAuth: Record<string, unknown> }
  | { readonly antigravityToken: Record<string, unknown> }
  | { readonly museAuth: Record<string, unknown> };

export interface PutCredentialRequest {
  readonly material: VaultMaterial;
  readonly authorizedDevices: readonly string[];
  readonly profile?: VaultAccountProfile;
}

export interface EnrollDeviceRequest {
  readonly deviceId: string;
  readonly kind: "laptop" | "cloud";
  readonly publicKey: string;
  readonly parentId?: string;
}

export interface GrantRequest {
  readonly supportsClaudeBaseUrl?: boolean;
  readonly provider: VaultProviderId;
  readonly deviceId: string;
  readonly ts: number;
  readonly sig: string;
  readonly repo?: string;
  readonly inheritFrom?: string;
  readonly forceRefresh?: boolean;
  readonly slot?: string;
}

export interface Grant {
  readonly provider: VaultProviderId;
  readonly accessToken: string;
  readonly expiresAt: number;
  readonly slot?: string;
  readonly accountId?: string;
  readonly scopes?: readonly string[];
  readonly subscriptionType?: string;
  readonly idToken?: string;
  readonly account?: string;
  readonly installationId?: number;
  readonly settings?: Readonly<Record<string, string>>;
  readonly generation: number;
}

export interface GrantManyRequest {
  readonly supportsClaudeBaseUrl?: boolean;
  readonly providers: readonly VaultProviderId[];
  readonly deviceId: string;
  readonly ts: number;
  readonly sig: string;
}

export interface GrantManyReply {
  readonly grants: readonly Grant[];
  readonly missing: readonly { readonly provider: VaultProviderId; readonly error: VaultErrorCode; readonly message: string }[];
}

export interface GithubDeviceStart {
  readonly flowId: string;
  readonly userCode: string;
  readonly verificationUri: string;
  readonly intervalSecs: number;
  readonly expiresAt: number;
}

export interface GithubDevicePoll {
  readonly state: "pending" | "connected" | "failed";
  readonly account?: string;
  readonly alreadyConnected?: boolean;
  readonly error?: string;
}

export const CONNECTION_ID_RE = /^(mcp|plugin):[a-z0-9][a-z0-9._-]{0,63}$/;

export type VaultConnectionKind = "mcp" | "plugin";
export type VaultConnectionTransport = "http" | "sse";
export type VaultConnectionAuthKind = "none" | "headers" | "oauth";
export type VaultConnectionStatus = "connected" | "needs_auth" | "reauth_required" | "error";

export type VaultConnectionMaterial =
  | {
      readonly kind: "headers";
      readonly headers: Readonly<Record<string, string>>;
    }
  | {
      readonly kind: "oauth";
      readonly accessToken: string;
      readonly refreshToken?: string;
      readonly tokenType?: string;
      readonly expiresAt?: number;
      readonly tokenEndpoint: string;
      readonly clientId: string;
      readonly clientSecret?: string;
      readonly scopes?: readonly string[];
      readonly resource?: string;
    };

export interface VaultConnectionView {
  readonly id: string;
  readonly kind: VaultConnectionKind;
  readonly name: string;
  readonly preset?: string;
  readonly url: string;
  readonly transport: VaultConnectionTransport;
  readonly enabled: boolean;
  readonly authKind: VaultConnectionAuthKind;
  readonly status: VaultConnectionStatus;
  readonly headerKeys: readonly string[];
  readonly scopes: readonly string[];
  readonly accountLabel?: string;
  readonly authorizedDevices: readonly string[];
  readonly generation: number;
  readonly configRevision: number;
  readonly updatedAt: number;
  readonly expiresAt?: number;
  readonly lastError?: string;
}

export interface VaultConnectionsView {
  readonly disabled: boolean;
  readonly connections: readonly VaultConnectionView[];
}

export interface PutConnectionRequest {
  readonly name: string;
  readonly preset?: string;
  readonly url: string;
  readonly transport?: VaultConnectionTransport;
  readonly enabled?: boolean;
  readonly authKind: VaultConnectionAuthKind;
  readonly material?: VaultConnectionMaterial;
  readonly authorizedDevices?: readonly string[];
  readonly scopes?: readonly string[];
  readonly accountLabel?: string;
}

export interface UpdateConnectionRequest {
  readonly name?: string;
  readonly url?: string;
  readonly transport?: VaultConnectionTransport;
  readonly enabled?: boolean;
  readonly authorizedDevices?: readonly string[];
  readonly accountLabel?: string | null;
}

export interface ConnectionGrantRequest {
  readonly id: string;
  readonly deviceId: string;
  readonly ts: number;
  readonly sig: string;
  readonly forceRefresh?: boolean;
  readonly failedGeneration?: number;
}

export interface ConnectionGrant {
  readonly id: string;
  readonly url: string;
  readonly transport: VaultConnectionTransport;
  readonly headers: Readonly<Record<string, string>>;
  readonly expiresAt?: number;
  readonly generation: number;
  readonly configRevision: number;
}

export interface ConnectionGrantManyRequest {
  readonly ids: readonly string[];
  readonly deviceId: string;
  readonly ts: number;
  readonly sig: string;
}

export interface ConnectionGrantManyReply {
  readonly grants: readonly ConnectionGrant[];
  readonly missing: readonly { readonly id: string; readonly error: VaultErrorCode; readonly message: string }[];
}

export interface VaultRpc {
  status(caller: VaultCaller): Promise<VaultResult<VaultStatusView>>;
  putCredential(
    caller: VaultCaller,
    provider: VaultProviderId,
    request: PutCredentialRequest
  ): Promise<VaultResult<VaultStatusView>>;
  authorize(
    caller: VaultCaller,
    provider: VaultProviderId,
    authorizedDevices: readonly string[]
  ): Promise<VaultResult<VaultStatusView>>;
  disconnect(caller: VaultCaller, provider: VaultProviderId): Promise<VaultResult<VaultStatusView>>;
  enrollDevice(caller: VaultCaller, request: EnrollDeviceRequest): Promise<VaultResult<VaultStatusView>>;
  revokeDevice(caller: VaultCaller, deviceId: string): Promise<VaultResult<VaultStatusView>>;
  setDisabled(caller: VaultCaller, disabled: boolean): Promise<VaultResult<VaultStatusView>>;
  grant(caller: VaultCaller, request: GrantRequest): Promise<VaultResult<Grant>>;
  grantMany(caller: VaultCaller, request: GrantManyRequest): Promise<VaultResult<GrantManyReply>>;
  githubDeviceStart(
    caller: VaultCaller,
    authorizedDevices: readonly string[]
  ): Promise<VaultResult<GithubDeviceStart>>;
  githubDevicePoll(caller: VaultCaller, flowId: string): Promise<VaultResult<GithubDevicePoll>>;
  githubRepos(caller: VaultCaller, query?: string): Promise<VaultResult<readonly GithubRepoView[]>>;
  githubListing(caller: VaultCaller, query?: string): Promise<VaultResult<GithubListingView>>;
  githubBranches(caller: VaultCaller, repo: string): Promise<VaultResult<readonly string[]>>;
  accounts(caller: VaultCaller, provider: VaultProviderId): Promise<VaultResult<readonly VaultAccountView[]>>;
  activateAccount(
    caller: VaultCaller,
    provider: VaultProviderId,
    slot: string | null
  ): Promise<VaultResult<readonly VaultAccountView[]>>;
  /**
   * Account deletion (edge only, over the service binding): drops every
   * credential, connection, device and audit row the vault holds for
   * `userId`. GitHub tokens are revoked upstream first; `pendingRevocations`
   * counts those still retrying, after which their objects wipe themselves.
   */
  purgeUser(userId: string): Promise<VaultResult<{ readonly pendingRevocations: number }>>;

  renameAccount(
    caller: VaultCaller,
    provider: VaultProviderId,
    slot: string,
    displayName: string | null
  ): Promise<VaultResult<readonly VaultAccountView[]>>;
  forgetAccount(
    caller: VaultCaller,
    provider: VaultProviderId,
    slot: string
  ): Promise<VaultResult<readonly VaultAccountView[]>>;
  accountUsage(caller: VaultCaller, provider: VaultProviderId, slot: string): Promise<VaultResult<VaultUsageView>>;
  listConnections(caller: VaultCaller, kind?: VaultConnectionKind): Promise<VaultResult<VaultConnectionsView>>;
  putConnection(
    caller: VaultCaller,
    id: string,
    request: PutConnectionRequest
  ): Promise<VaultResult<VaultConnectionView>>;
  updateConnection(
    caller: VaultCaller,
    id: string,
    patch: UpdateConnectionRequest
  ): Promise<VaultResult<VaultConnectionView>>;
  deleteConnection(caller: VaultCaller, id: string): Promise<VaultResult<{ readonly deleted: boolean }>>;
  disconnectConnectionAuth(caller: VaultCaller, id: string): Promise<VaultResult<VaultConnectionView>>;
  grantConnection(caller: VaultCaller, request: ConnectionGrantRequest): Promise<VaultResult<ConnectionGrant>>;
  grantConnections(
    caller: VaultCaller,
    request: ConnectionGrantManyRequest
  ): Promise<VaultResult<ConnectionGrantManyReply>>;

  // ── Admin-only GitHub App helpers (used by admin.zeron.sh over the internal service binding) ──

  /** Zeron Bot GitHub App configuration & installations + repositories. */
  adminGithubAppInfo(): Promise<VaultResult<AdminGithubAppInfo>>;
  /** Mint a 1-hour Zeron Bot installation token for syncing PRs or checking out a repo in a VM. */
  adminGithubBotToken(request: AdminGithubBotTokenRequest): Promise<VaultResult<AdminGithubBotToken>>;
  /** Start a GitHub OAuth device flow using the Zeron GitHub App client ID (for admin personal GH login). */
  adminGithubDeviceStart(): Promise<VaultResult<AdminGithubDeviceStart>>;
  /** Poll a GitHub OAuth device flow once using the Zeron GitHub App client ID. */
  adminGithubDevicePoll(
    deviceCode: string,
    intervalSecs: number
  ): Promise<VaultResult<AdminGithubDevicePoll>>;
  /** Refresh an expiring GitHub App user-to-server token using the App client credentials. */
  adminGithubRefreshUserToken(refreshToken: string): Promise<VaultResult<AdminGithubUserTokens>>;
}

export interface AdminGithubAppRepo {
  readonly fullName: string;
  readonly defaultBranch: string;
  readonly private: boolean;
  readonly description?: string;
  readonly pushedAt: number;
}

export interface AdminGithubAppInstallation {
  readonly id: number;
  readonly target: string;
  readonly targetType: string;
  readonly repos: readonly AdminGithubAppRepo[];
}

export interface AdminGithubAppInfo {
  readonly configured: boolean;
  readonly slug?: string;
  readonly installUrl?: string;
  readonly installations: readonly AdminGithubAppInstallation[];
}

export interface AdminGithubBotTokenRequest {
  /** Optional `owner/name` to scope the token to a single repository. */
  readonly repo?: string;
  /** Organization or account login (defaults to repo's owner or `"zeronsh"`). */
  readonly owner?: string;
  /** `"read"` restricts to read-only contents/metadata/pull_requests. */
  readonly permissions?: "read" | "write";
  /**
   * Required when requesting a token for a repo outside first-party `zeronsh`.
   * Must be the verifying admin's GitHub user token proving ownership or write
   * access to `repo`; Vault verifies directly with GitHub and restricts the
   * minted token to that single repository.
   */
  readonly ownerProofToken?: string;
  /**
   * Immutable GitHub numeric repository ID required for external repos outside
   * first-party `zeronsh`. Vault verifies GitHub returns this exact ID and
   * scopes the minted installation token via `repository_ids`.
   */
  readonly expectedRepoId?: number;
}

export interface AdminGithubBotToken {
  readonly token: string;
  readonly expiresAt: number;
  readonly installationId: number;
  readonly owner: string;
  readonly appSlug?: string;
}

export interface AdminGithubDeviceStart {
  readonly deviceCode: string;
  readonly userCode: string;
  readonly verificationUri: string;
  readonly expiresInSecs: number;
  readonly intervalSecs: number;
}

export interface AdminGithubUserTokens {
  readonly accessToken: string;
  readonly expiresAt?: number;
  readonly refreshToken?: string;
  readonly refreshTokenExpiresAt?: number;
  readonly login?: string;
  readonly avatarUrl?: string;
}

export type AdminGithubDevicePoll =
  | { readonly state: "pending"; readonly intervalSecs?: number }
  | { readonly state: "failed"; readonly error: string }
  | { readonly state: "connected"; readonly tokens: AdminGithubUserTokens };

