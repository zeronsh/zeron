import type { VaultKeyProviderId } from "../api";
import { HOUR_MS, isObject, type ParseResult, type ProviderAdapter } from "./types";

export interface KeySecret {
  readonly key: string;
  readonly baseUrl?: string;
  readonly expiresAt?: number;
}

const KEY_RE = /^[\x21-\x7e]{8,512}$/;

export const keyLabel = (key: string): string => `…${key.slice(-4)}`;

const plausibleExpiry = (value: unknown, now: number): value is number =>
  typeof value === "number" && Number.isSafeInteger(value) && value > Date.UTC(2020, 0, 1) && value < now + 3650 * 24 * HOUR_MS;

export const keyAdapter = (id: VaultKeyProviderId): ProviderAdapter<KeySecret> => ({
  id,
  parseUpload: (upload, now): ParseResult<KeySecret> => {
    const material: unknown = upload;
    if (isObject(material) && ("baseUrl" in material || "endpointKey" in material)) {
      if (id !== "anthropic-key" || typeof material.endpointKey !== "string" ||
          !KEY_RE.test(material.endpointKey.trim()) || typeof material.baseUrl !== "string") {
        return { ok: false, message: "Expected a Claude API key and a base URL" };
      }
      const url = URL.canParse(material.baseUrl) ? new URL(material.baseUrl) : undefined;
      if (!url || !url.hostname || url.username || url.password || url.search || url.hash ||
          !(url.protocol === "https:" || (url.protocol === "http:" && ["localhost", "127.0.0.1", "[::1]"].includes(url.hostname)))) {
        return { ok: false, message: "Invalid Claude API base URL" };
      }
      return { ok: true, secret: { key: material.endpointKey.trim(), baseUrl: url.href.replace(/\/+$/, "") } };
    }
    if (!isObject(material) || typeof material.key !== "string") {
      return { ok: false, message: `${id} material must be {key}` };
    }
    const key = material.key.trim();
    if (!KEY_RE.test(key)) return { ok: false, message: `${id} key is malformed` };
    const expiresAt = material.expiresAt;
    if (expiresAt === undefined) return { ok: true, secret: { key } };
    if (id !== "cursor-key") return { ok: false, message: `${id} keys don't expire` };
    if (!plausibleExpiry(expiresAt, now)) return { ok: false, message: `${id} expiresAt is not a plausible Unix ms time` };
    if (expiresAt <= now) return { ok: false, message: `${id} key has already expired` };
    return { ok: true, secret: { key, expiresAt } };
  },
  account: (secret) => keyLabel(secret.key),
  refreshable: () => false,
  refreshDue: () => false,
  hardExpiresAt: (secret) => secret.expiresAt,
  grant: (secret, now) => ({
    accessToken: secret.key,
    expiresAt: Math.min(now + HOUR_MS, secret.expiresAt ?? Number.MAX_SAFE_INTEGER),
    ...(secret.baseUrl ? { settings: { baseUrl: secret.baseUrl } } : {}),
    account: keyLabel(secret.key)
  })
});

export const anthropicKeyAdapter = keyAdapter("anthropic-key");
export const openaiKeyAdapter = keyAdapter("openai-key");
