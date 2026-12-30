import { createRemoteJWKSet, jwtVerify } from "jose";
import type { Env } from "./env";
import { claimsRunnerIssuer, parseDevRunnerBearer, verifyRunnerJwt } from "./runner-token";

export interface Verified {
  readonly userId: string;
  readonly sessionId?: string;
  readonly orgId?: string;
  readonly kind: "user" | "runner";
  readonly deviceId?: string;
  readonly accountDeviceId?: string;
}

const jwksCache = new Map<string, ReturnType<typeof createRemoteJWKSet>>();

const getJwks = (url: string) => {
  let jwks = jwksCache.get(url);
  if (!jwks) {
    jwks = createRemoteJWKSet(new URL(url));
    jwksCache.set(url, jwks);
  }
  return jwks;
};

export const bearerFromRequest = (request: Request): string | undefined => {
  const header = request.headers.get("authorization");
  if (header?.toLowerCase().startsWith("bearer ")) return header.slice(7).trim();
  const url = new URL(request.url);
  return url.searchParams.get("token") ?? undefined;
};

export const verifyToken = async (env: Env, token: string): Promise<Verified | undefined> => {
  if (!token) return undefined;
  if (env.RUNNER_JWT_PUBLIC_KEY && claimsRunnerIssuer(token)) {
    const runner = await verifyRunnerJwt(env.RUNNER_JWT_PUBLIC_KEY, token);
    return runner && { ...runner, kind: "runner" };
  }
  if (env.AUTH_MODE === "dev") {
    if (token.startsWith("runner:")) {
      const runner = parseDevRunnerBearer(token);
      return runner && { ...runner, kind: "runner" };
    }
    const at = token.indexOf("@");
    if (at > 0) return { userId: token.slice(0, at), orgId: token.slice(at + 1), kind: "user" };
    return { userId: token, kind: "user" };
  }
  const issuer =
    env.WORKOS_ISSUER ?? `https://api.workos.com/user_management/${env.WORKOS_CLIENT_ID}`;
  const jwksUrl = env.WORKOS_JWKS_URL ?? `https://api.workos.com/sso/jwks/${env.WORKOS_CLIENT_ID}`;
  try {
    const { payload } = await jwtVerify(token, getJwks(jwksUrl), { issuer });
    if (typeof payload.sub !== "string" || payload.sub.length === 0) return undefined;
    return {
      userId: payload.sub,
      sessionId: typeof payload.sid === "string" ? payload.sid : undefined,
      orgId: typeof payload.org_id === "string" ? payload.org_id : undefined,
      kind: "user"
    };
  } catch {
    return undefined;
  }
};

export const authenticate = async (env: Env, request: Request): Promise<Verified | undefined> => {
  const token = bearerFromRequest(request);
  if (!token) return undefined;
  return verifyToken(env, token);
};
