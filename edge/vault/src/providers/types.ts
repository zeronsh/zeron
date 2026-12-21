import type { VaultAccountProfile, VaultMaterial, VaultProviderId } from "../api";

export type FetchFn = (input: string, init?: RequestInit) => Promise<Response>;

export const UPSTREAM_TIMEOUT_MS = 10_000;

export const HOUR_MS = 60 * 60_000;
export const DAY_MS = 24 * HOUR_MS;

export interface RefreshContext {
  readonly fetch: FetchFn;
  readonly now: number;
  readonly githubClientId?: string;
  readonly githubClientSecret?: string;
  readonly antigravityClientId?: string;
  readonly antigravityClientSecret?: string;
}

export type RefreshOutcome<S> =
  | { readonly kind: "ok"; readonly secret: S }
  | { readonly kind: "reconnect"; readonly reason: string }
  | { readonly kind: "transient"; readonly reason: string };

export type ParseResult<S> = { readonly ok: true; readonly secret: S } | { readonly ok: false; readonly message: string };

export interface GrantMaterial {
  readonly accessToken: string;
  readonly expiresAt: number;
  readonly accountId?: string;
  readonly idToken?: string;
  readonly account?: string;
  readonly scopes?: readonly string[];
  readonly subscriptionType?: string;
  readonly settings?: Readonly<Record<string, string>>;
}

export interface ProviderAdapter<S> {
  readonly id: VaultProviderId;
  parseUpload?(material: VaultMaterial, now: number): ParseResult<S>;
  account(secret: S): string | undefined;
  identity?(secret: S, profile: VaultAccountProfile): Promise<string | undefined>;
  refreshable(secret: S): boolean;
  refreshDue(secret: S, now: number): boolean;
  refresh?(secret: S, context: RefreshContext): Promise<RefreshOutcome<S>>;
  hardExpiresAt?(secret: S): number | undefined;
  grant(secret: S, now: number): GrantMaterial;
}

export const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

export const nonEmptyString = (value: unknown): value is string => typeof value === "string" && value.length > 0;

export const readJsonObject = async (response: Response): Promise<Record<string, unknown> | undefined> => {
  try {
    const value: unknown = JSON.parse(await response.text());
    return isObject(value) ? value : undefined;
  } catch {
    return undefined;
  }
};

export const upstream = async (fetchFn: FetchFn, url: string, init: RequestInit): Promise<Response | undefined> => {
  try {
    return await fetchFn(url, { ...init, signal: AbortSignal.timeout(UPSTREAM_TIMEOUT_MS) });
  } catch {
    return undefined;
  }
};
