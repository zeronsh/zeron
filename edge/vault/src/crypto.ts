import { fromBase64, fromBase64Url, fromUtf8, toBase64Url, toHex, utf8 } from "./encoding";
import type { Env } from "./env";

const ENVELOPE_VERSION = "v2";
const KID_RE = /^[0-9a-f]{16}$/;

export class VaultUnavailable extends Error {}

export class UnknownKeyError extends VaultUnavailable {
  constructor(readonly kid: string) {
    super(`record sealed under key ${kid}, which is no longer configured`);
  }
}

export interface Kek {
  readonly kid: string;
  readonly key: CryptoKey;
}

export interface Keyring {
  readonly current: Kek;
  readonly previous?: Kek;
}

export interface Opened {
  readonly plaintext: string;
  readonly kid: string;
  readonly rewrap: boolean;
}

export const recordAad = (userId: string, provider: string, generation: number): string =>
  `${userId}|${provider}|${generation}`;

export const keyId = async (raw: Uint8Array<ArrayBuffer>): Promise<string> =>
  toHex(await crypto.subtle.digest("SHA-256", raw)).slice(0, 16);

const imported = new Map<string, CryptoKey>();

export const clearKeyCache = (): void => imported.clear();

const loadKek = async (name: string, secret: string): Promise<Kek> => {
  let raw: Uint8Array<ArrayBuffer>;
  try {
    raw = fromBase64(secret);
  } catch {
    throw new VaultUnavailable(`${name} is not valid base64`);
  }
  try {
    if (raw.length !== 32) throw new VaultUnavailable(`${name} must be 32 bytes, got ${raw.length}`);
    const kid = await keyId(raw);
    let key = imported.get(kid);
    if (!key) {
      key = await crypto.subtle.importKey("raw", raw, { name: "AES-GCM" }, false, ["encrypt", "decrypt"]);
      imported.set(kid, key);
    }
    return { kid, key };
  } finally {
    raw.fill(0);
  }
};

export const loadKeyring = async (env: Pick<Env, "VAULT_KEK" | "VAULT_KEK_PREVIOUS">): Promise<Keyring> => {
  if (!env.VAULT_KEK) throw new VaultUnavailable("VAULT_KEK is not set");
  const current = await loadKek("VAULT_KEK", env.VAULT_KEK);
  if (!env.VAULT_KEK_PREVIOUS) return { current };
  const previous = await loadKek("VAULT_KEK_PREVIOUS", env.VAULT_KEK_PREVIOUS);
  return previous.kid === current.kid ? { current } : { current, previous };
};

export const seal = async (keyring: Keyring, plaintext: string, aad: string): Promise<string> => {
  const { kid, key } = keyring.current;
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const ciphertext = await crypto.subtle.encrypt(
    { name: "AES-GCM", iv, additionalData: utf8(aad), tagLength: 128 },
    key,
    utf8(plaintext)
  );
  return `${ENVELOPE_VERSION}.${kid}.${toBase64Url(iv)}.${toBase64Url(new Uint8Array(ciphertext))}`;
};

export const open = async (keyring: Keyring, envelope: string, aad: string): Promise<Opened> => {
  const [version, kid, iv, ciphertext, extra] = envelope.split(".");
  if (version !== ENVELOPE_VERSION || !kid || !KID_RE.test(kid) || !iv || !ciphertext || extra !== undefined) {
    throw new Error("unrecognized envelope");
  }
  const kek =
    kid === keyring.current.kid ? keyring.current : kid === keyring.previous?.kid ? keyring.previous : undefined;
  if (!kek) throw new UnknownKeyError(kid);
  const plaintext = await crypto.subtle.decrypt(
    { name: "AES-GCM", iv: fromBase64Url(iv), additionalData: utf8(aad), tagLength: 128 },
    kek.key,
    fromBase64Url(ciphertext)
  );
  return { plaintext: fromUtf8(new Uint8Array(plaintext)), kid, rewrap: kek !== keyring.current };
};

export const sealJson = (keyring: Keyring, value: unknown, aad: string): Promise<string> =>
  seal(keyring, JSON.stringify(value), aad);

export const openJson = async <T>(
  keyring: Keyring,
  envelope: string,
  aad: string
): Promise<{ readonly value: T; readonly opened: Opened }> => {
  const opened = await open(keyring, envelope, aad);
  return { value: JSON.parse(opened.plaintext) as T, opened };
};

export const envelopeKid = (envelope: string): string | undefined => {
  const kid = envelope.split(".")[1];
  return kid && KID_RE.test(kid) ? kid : undefined;
};
