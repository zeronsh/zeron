import type { Verified } from "./auth";
import type { Env } from "./env";
import { json, jsonError, readJsonBody } from "./http";
import { callUserDirectory } from "./user-directory";

export const PAGE_ID_RE = /^[a-z0-9][a-z0-9-]{0,63}$/;
export const MAX_PAGES_PER_REQUEST = 50;
const MAX_BODY = 8 * 1024;

const invalid = (): Response => json({ error: "invalid" }, 400);

export const handleOnboardingRoute = async (
  request: Request,
  env: Env,
  auth: Verified,
  url: URL
): Promise<Response | undefined> => {
  if (url.pathname !== "/onboarding") return undefined;
  if (!env.USER_DIRECTORY) return jsonError(503, "unavailable", "The user directory isn't set up on this server.");
  if (request.method === "GET") {
    return json({ done: await callUserDirectory(env, (d) => d.onboarding(auth.userId), { safeToRetry: true }) });
  }
  if (request.method !== "POST") return jsonError(405, "method_not_allowed", "GET or POST only.");
  const done = ((await readJsonBody(request, MAX_BODY)) as { done?: unknown } | undefined)?.done;
  if (
    !Array.isArray(done) ||
    done.length > MAX_PAGES_PER_REQUEST ||
    !done.every((id) => typeof id === "string" && PAGE_ID_RE.test(id))
  ) {
    return invalid();
  }
  const recorded = await callUserDirectory(env, (d) => d.markOnboarding(auth.userId, done as string[]), {
    safeToRetry: false
  });
  return recorded ? json({ done: recorded }) : invalid();
};
