import { keyId } from "../crypto";
import { utf8 } from "../encoding";
import { postTokenForm } from "./oauth";
import { isObject, nonEmptyString, type ParseResult, type ProviderAdapter, type RefreshContext, type RefreshOutcome } from "./types";

export const GOOGLE_TOKEN_URL = "https://oauth2.googleapis.com/token";
const REFRESH_BEFORE_EXPIRY_MS = 50 * 60_000;
const CLIENT_RE = /^[A-Za-z0-9._-]{1,200}\.apps\.googleusercontent\.com$/;

export interface AntigravitySecret {
  readonly refreshToken: string;
  readonly clientId?: string;
  readonly clientSecret?: string;
  readonly scopes: readonly string[];
  readonly projectId?: string;
  readonly accessToken?: string;
  readonly expiresAt: number;
}

export const parseAntigravityUpload = (material: unknown): ParseResult<AntigravitySecret> => {
  const token = isObject(material) ? material.antigravityToken : undefined;
  if (!isObject(token)) return { ok: false, message: "antigravity material must be {antigravityToken}" };

  const nested = isObject(token.token) ? token.token : undefined;
  if (nested && nonEmptyString(nested.refresh_token)) {
    const accessToken = nonEmptyString(nested.access_token) ? nested.access_token : undefined;
    const parsedExpiry = typeof nested.expiry === "string" ? Date.parse(nested.expiry) : Number.NaN;
    const expiresAt = accessToken && Number.isFinite(parsedExpiry) ? parsedExpiry : 0;
    return {
      ok: true,
      secret: {
        refreshToken: nested.refresh_token,
        scopes: [],
        ...(accessToken ? { accessToken } : {}),
        expiresAt
      }
    };
  }

  if (!nonEmptyString(token.refresh_token) || !nonEmptyString(token.client_id) || typeof token.client_secret !== "string") {
    return { ok: false, message: "antigravity token needs refresh_token, client_id and client_secret" };
  }
  if (!CLIENT_RE.test(token.client_id)) return { ok: false, message: "antigravity client_id is not a Google OAuth client" };
  const scopes = Array.isArray(token.scopes) ? token.scopes.filter((s): s is string => typeof s === "string" && s.length <= 200) : [];
  const projectId = typeof token.project_id === "string" && token.project_id.length <= 200 ? token.project_id : undefined;
  return {
    ok: true,
    secret: {
      refreshToken: token.refresh_token,
      clientId: token.client_id,
      clientSecret: token.client_secret,
      scopes: scopes.slice(0, 32),
      ...(projectId ? { projectId } : {}),
      expiresAt: 0
    }
  };
};

export const refreshAntigravity = async (
  secret: AntigravitySecret,
  context: RefreshContext
): Promise<RefreshOutcome<AntigravitySecret>> => {
  const clientId = secret.clientId || context.antigravityClientId;
  const clientSecret = secret.clientSecret || context.antigravityClientSecret;
  if (!clientId || !clientSecret) {
    return { kind: "transient", reason: "antigravity OAuth client is not configured" };
  }
  if (!CLIENT_RE.test(clientId)) {
    return { kind: "transient", reason: "antigravity OAuth client_id is invalid" };
  }
  const done = await postTokenForm(context.fetch, GOOGLE_TOKEN_URL, {
    grant_type: "refresh_token",
    client_id: clientId,
    client_secret: clientSecret,
    refresh_token: secret.refreshToken
  });
  if (done.kind !== "ok") return done;
  return {
    kind: "ok",
    secret: {
      ...secret,
      accessToken: done.reply.accessToken,
      refreshToken: done.reply.refreshToken ?? secret.refreshToken,
      expiresAt: context.now + (done.reply.expiresIn ?? 3600) * 1000
    }
  };
};

export const antigravityAdapter: ProviderAdapter<AntigravitySecret> = {
  id: "antigravity",
  parseUpload: (material) => parseAntigravityUpload(material),
  account: () => "Google account",
  identity: async (secret, profile) =>
    profile.email ? `google:${profile.email.toLowerCase()}` : `google:key:${await keyId(utf8(secret.refreshToken))}`,
  refreshable: () => true,
  refreshDue: (secret, now) => !secret.accessToken || secret.expiresAt - now < REFRESH_BEFORE_EXPIRY_MS,
  refresh: refreshAntigravity,
  grant: (secret) => ({
    accessToken: secret.accessToken ?? "",
    expiresAt: secret.expiresAt,
    settings: {
      ...(secret.clientId ? { client_id: secret.clientId } : {}),
      scopes: secret.scopes.join(" "),
      ...(secret.projectId ? { project_id: secret.projectId } : {})
    }
  })
};
