import { b64urlEncode } from "./cloud/crypto";

export const STEP_UP_TTL_MS = 10 * 60_000;
export const MAX_LIVE_STEP_UPS = 5;

const TOKEN_RE = /^[A-Za-z0-9_-]{43}$/;

export const newStepUpToken = (): string => b64urlEncode(crypto.getRandomValues(new Uint8Array(32)));

export const stepUpHash = async (token: unknown): Promise<string | undefined> => {
  if (typeof token !== "string" || !TOKEN_RE.test(token)) return undefined;
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(token));
  return [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, "0")).join("");
};

export const stepUpRequired = (): Response =>
  new Response(
    JSON.stringify({
      error: "step_up_required",
      message: "Sign in again to do this. A fresh sign-in is needed, not just this device's session."
    }),
    { status: 403, headers: { "content-type": "application/json" } }
  );
