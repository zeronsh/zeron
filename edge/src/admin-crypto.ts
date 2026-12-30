/**
 * AES-256-GCM envelope encryption for `admin_connections` rows stored in D1.
 * Derives a domain-separated 256-bit key from the Worker's `signingSecret(env)`
 * via SHA-256, binding every ciphertext to its `(scope, owner, provider)` AAD.
 */
import { b64urlDecode, b64urlEncode, signingSecret } from "./admin-auth";
import type { Env } from "./env";

const DOMAIN_SEP = "zeron-admin-connections-aes256gcm-v1:";
const IV_BYTES = 12;

const deriveAesKey = async (env: Env): Promise<CryptoKey> => {
  const base = signingSecret(env);
  if (!base) {
    throw new Error("Admin encryption key unavailable (configure ADMIN_SESSION_SECRET or WORKOS_API_KEY).");
  }
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`${DOMAIN_SEP}${base}`));
  return crypto.subtle.importKey("raw", digest, { name: "AES-GCM" }, false, ["encrypt", "decrypt"]);
};

export const sealAdminSecret = async (env: Env, aad: string, payload: unknown): Promise<string> => {
  const key = await deriveAesKey(env);
  const iv = new Uint8Array(IV_BYTES);
  crypto.getRandomValues(iv);
  const plaintext = new TextEncoder().encode(JSON.stringify(payload));
  const encrypted = await crypto.subtle.encrypt(
    { name: "AES-GCM", iv, additionalData: new TextEncoder().encode(aad) },
    key,
    plaintext
  );
  const out = new Uint8Array(IV_BYTES + encrypted.byteLength);
  out.set(iv, 0);
  out.set(new Uint8Array(encrypted), IV_BYTES);
  return `v1.${b64urlEncode(out)}`;
};

export const openAdminSecret = async <T>(env: Env, aad: string, sealed: string): Promise<T | undefined> => {
  if (!sealed.startsWith("v1.")) return undefined;
  const raw = b64urlDecode(sealed.slice(3));
  if (!raw || raw.byteLength <= IV_BYTES + 16) return undefined;
  try {
    const key = await deriveAesKey(env);
    const iv = raw.subarray(0, IV_BYTES);
    const ciphertext = raw.subarray(IV_BYTES);
    const decrypted = await crypto.subtle.decrypt(
      { name: "AES-GCM", iv, additionalData: new TextEncoder().encode(aad) },
      key,
      ciphertext
    );
    return JSON.parse(new TextDecoder().decode(decrypted)) as T;
  } catch {
    return undefined;
  }
};

export const sha256Base64Url = async (input: string): Promise<string> => {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(input));
  return b64urlEncode(new Uint8Array(digest));
};
