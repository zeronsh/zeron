import { renderPlayer, renderShare, urlsFor } from "../../apps/card-web/site/pages.mjs";
import type { Verified } from "./auth";
import { CARD_TTL_SECONDS, MISSING_CARD_TTL_SECONDS, cacheCard, cachedCard, forgetCard } from "./card-cache";
import { CARD_SCENES } from "./card";
import { cardImage } from "./card-image";
import type { Env } from "./env";
import { json, jsonError, readJsonBody } from "./http";
import { foldUsername, isReservedUsername } from "./username";
import { callUserDirectory, type PublicCard } from "./user-directory";

const MAX_CLAIM_BODY = 1024;

const PAGE_PATH = /^\/(?:@|%40|c\/)/i;
const PAGE_NAME = /^\/(?:@|%40|c\/)([^/]*)(?:\/(player|card\.png))?\/?$/i;

const X_SITE = "@zeron";

const PAGE_SOURCES = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'";
export const PAGE_CSP = `${PAGE_SOURCES}; frame-ancestors 'self'`;
export const PLAYER_CSP = `${PAGE_SOURCES}; frame-ancestors 'self' https://x.com https://*.x.com https://twitter.com https://*.twitter.com`;

const unavailable = (): Response => jsonError(503, "unavailable", "The user directory isn't set up on this server.");

const cardPage = (card: PublicCard, kind: "page" | "player", site: string): Response => {
  const urls = urlsFor(card, site);
  const html = kind === "player" ? renderPlayer(card, urls) : renderShare(card, urls, { site: X_SITE });
  return new Response(html, {
    status: 200,
    headers: {
      "content-type": "text/html; charset=utf-8",
      "cache-control": `public, max-age=${CARD_TTL_SECONDS}`,
      "content-security-policy": kind === "player" ? PLAYER_CSP : PAGE_CSP,
      "x-content-type-options": "nosniff",
      "referrer-policy": "strict-origin-when-cross-origin"
    }
  });
};

const missingPage = (): Response =>
  new Response(
    `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<meta name="robots" content="noindex" />
<title>No card here — Zeron</title>
<style>
  body { margin: 0; min-height: 100vh; display: grid; place-items: center; text-align: center;
         background: #0a0a0a; color: #ededed; font: 15px/1.6 ui-sans-serif, system-ui, sans-serif; }
  h1 { font-size: 1.05rem; font-weight: 600; margin: 0 0 0.25rem; }
  p { color: #a1a1a1; margin: 0; }
</style>
</head>
<body><main><h1>No card here</h1><p>No one has this username.</p></main></body>
</html>`,
    {
      status: 404,
      headers: {
        "content-type": "text/html; charset=utf-8",
        "cache-control": `public, max-age=${MISSING_CARD_TTL_SECONDS}`,
        "content-security-policy": "default-src 'none'; style-src 'unsafe-inline'",
        "x-content-type-options": "nosniff"
      }
    }
  );

const cardJson = (card: PublicCard | null): Response =>
  new Response(JSON.stringify(card ?? { error: "not_found", message: "No one has this username." }), {
    status: card ? 200 : 404,
    headers: {
      "content-type": "application/json",
      "cache-control": `public, max-age=${card ? CARD_TTL_SECONDS : MISSING_CARD_TTL_SECONDS}`,
      "access-control-allow-origin": "*"
    }
  });

export const handlePublicCardRoute = async (
  request: Request,
  env: Env,
  ctx: ExecutionContext,
  url: URL
): Promise<Response | undefined> => {
  const parts = url.pathname.split("/").filter(Boolean);
  const isPage = PAGE_PATH.test(url.pathname);
  if (!isPage && parts[0] !== "cards") return undefined;
  if (request.method !== "GET" && request.method !== "HEAD") return jsonError(405, "method_not_allowed", "GET only.");

  const page = isPage ? PAGE_NAME.exec(url.pathname) : null;
  if (isPage && !page) return missingPage();
  const kind = page?.[2]?.toLowerCase() === "player" ? "player" : page?.[2]?.toLowerCase() === "card.png" ? "image" : "page";
  const username = foldUsername(isPage ? page?.[1] : parts.length === 2 ? parts[1] : undefined);
  let card: PublicCard | null = null;
  if (username) {
    const cached = await cachedCard(username);
    if (cached !== undefined) {
      card = cached;
    } else {
      if (!env.USER_DIRECTORY) return unavailable();
      card = (await callUserDirectory(env, (d) => d.card(username), { safeToRetry: true })) ?? null;
      ctx.waitUntil(cacheCard(username, card));
    }
  }
  if (!isPage) return cardJson(card);
  if (!card) return kind === "page" ? missingPage() : jsonError(404, "not_found", "No one has this username.");
  if (kind === "image") return cardImage(card, env, ctx, url.origin);
  return cardPage(card, kind, url.origin);
};

export const handleUsernameRoute = async (
  request: Request,
  env: Env,
  auth: Verified,
  url: URL
): Promise<Response | undefined> => {
  const parts = url.pathname.split("/").filter(Boolean);
  if (parts[0] !== "username") return undefined;
  if (!env.USER_DIRECTORY) return unavailable();

  if (parts[1] === "check" && parts.length === 2) {
    if (request.method !== "GET") return jsonError(405, "method_not_allowed", "GET only.");
    const username = foldUsername(url.searchParams.get("username"));
    if (!username) return json({ available: false, reason: "invalid" });
    if (isReservedUsername(username)) return json({ available: false, reason: "reserved" });
    // `checkUsername` increments the per-user attempt counter before checking
    // availability, so a lost reply must not be retried automatically.
    const available = await callUserDirectory(env, (d) => d.checkUsername(auth.userId, username), {
      safeToRetry: false
    });
    if (available === undefined) return tooManyAttempts();
    return json(available ? { available } : { available, reason: "taken" });
  }

  if (parts.length !== 1) return undefined;
  if (request.method === "GET") {
    return json({ username: await callUserDirectory(env, (d) => d.username(auth.userId), { safeToRetry: true }) });
  }
  if (request.method !== "POST") return jsonError(405, "method_not_allowed", "GET or POST only.");

  const body = await readJsonBody(request, MAX_CLAIM_BODY);
  const username = foldUsername((body as { username?: unknown } | undefined)?.username);
  if (!username) {
    return jsonError(400, "invalid_username", "Use 3–20 letters, digits, _ or -, starting with a letter or digit.");
  }
  if (isReservedUsername(username)) return jsonError(403, "reserved_username", "That username is reserved.");
  const claimed = await callUserDirectory(env, (d) => d.claimUsername(auth.userId, username, CARD_SCENES), {
    safeToRetry: false
  });
  switch (claimed.error) {
    case undefined:
      await forgetCard(username);
      return json(claimed.card);
    case "rate_limited":
      return tooManyAttempts();
    case "already_claimed":
      return jsonError(409, "already_claimed", "You already have a username, and it can't be changed.");
    case "username_taken":
    case "username_retired":
      return jsonError(409, "username_taken", "That username is taken.");
    case "unknown_user":
      return jsonError(409, "not_ready", "Your account is still being set up. Try again in a moment.");
    case "deleted_user":
      return jsonError(403, "deleted_user", "This account has been deleted.");
  }
};

const tooManyAttempts = (): Response =>
  new Response(JSON.stringify({ error: "rate_limited", message: "Too many tries. Wait a minute." }), {
    status: 429,
    headers: { "content-type": "application/json", "retry-after": "60" }
  });
