import { SignJWT, decodeJwt, importJWK, jwtVerify, type JWK } from "jose";
import type { Env } from "./env";

export const RUNNER_ISSUER = "zeron-edge";
export const RUNNER_TOKEN_TTL_MS = 60 * 60 * 1000;

export interface RunnerIdentity {
  readonly userId: string;
  readonly orgId: string;
  readonly deviceId: string;
  readonly accountDeviceId?: string;
}

export interface RunnerToken {
  readonly accessToken: string;
  readonly expiresAt: number;
}

const DEV_BEARER_RE = /^runner:([^@:\s]+)@([^@:\s]+):([^@:\s]+)(?::([^@:\s]+))?$/;

export const devRunnerBearer = (id: RunnerIdentity): string =>
  `runner:${id.userId}@${id.orgId}:${id.deviceId}${id.accountDeviceId ? `:${id.accountDeviceId}` : ""}`;

export const parseDevRunnerBearer = (token: string): RunnerIdentity | undefined => {
  const m = DEV_BEARER_RE.exec(token);
  if (!m) return undefined;
  return { userId: m[1]!, orgId: m[2]!, deviceId: m[3]!, ...(m[4] ? { accountDeviceId: m[4] } : {}) };
};

const keyCache = new Map<string, Promise<{ key: CryptoKey | Uint8Array; kid?: string }>>();

const importKey = (jwkJson: string) => {
  let cached = keyCache.get(jwkJson);
  if (!cached) {
    cached = (async () => {
      const jwk = JSON.parse(jwkJson) as JWK;
      return { key: await importJWK(jwk, "ES256"), kid: jwk.kid };
    })();
    cached.catch(() => keyCache.delete(jwkJson));
    keyCache.set(jwkJson, cached);
  }
  return cached;
};

export const mintRunnerToken = async (
  env: Pick<Env, "RUNNER_JWT_PRIVATE_KEY" | "AUTH_MODE">,
  id: RunnerIdentity,
  now = Date.now()
): Promise<RunnerToken | undefined> => {
  const expiresAt = now + RUNNER_TOKEN_TTL_MS;
  if (!env.RUNNER_JWT_PRIVATE_KEY) {
    return env.AUTH_MODE === "dev" ? { accessToken: devRunnerBearer(id), expiresAt } : undefined;
  }
  const { key, kid } = await importKey(env.RUNNER_JWT_PRIVATE_KEY);
  const claims = { org_id: id.orgId, dev: id.deviceId, ...(id.accountDeviceId ? { cld: id.accountDeviceId } : {}), kind: "runner" };
  const accessToken = await new SignJWT(claims)
    .setProtectedHeader(kid ? { alg: "ES256", kid } : { alg: "ES256" })
    .setIssuer(RUNNER_ISSUER)
    .setSubject(id.userId)
    .setIssuedAt(Math.floor(now / 1000))
    .setExpirationTime(Math.floor(expiresAt / 1000))
    .sign(key);
  return { accessToken, expiresAt };
};

export const claimsRunnerIssuer = (token: string): boolean => {
  try {
    return decodeJwt(token).iss === RUNNER_ISSUER;
  } catch {
    return false;
  }
};

export const verifyRunnerJwt = async (
  publicKeyJwk: string,
  token: string
): Promise<RunnerIdentity | undefined> => {
  try {
    const { key } = await importKey(publicKeyJwk);
    const { payload } = await jwtVerify(token, key, {
      issuer: RUNNER_ISSUER,
      algorithms: ["ES256"]
    });
    const { sub, org_id: orgId, dev: deviceId, cld, kind } = payload;
    if (kind !== "runner") return undefined;
    if (typeof sub !== "string" || typeof orgId !== "string" || typeof deviceId !== "string") {
      return undefined;
    }
    if (!sub || !orgId || !deviceId) return undefined;
    return { userId: sub, orgId, deviceId, ...(typeof cld === "string" && cld ? { accountDeviceId: cld } : {}) };
  } catch {
    return undefined;
  }
};
