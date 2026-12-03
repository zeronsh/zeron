import { IMAGE, PLAYER, urlsFor } from "../../apps/card-web/site/pages.mjs";
import type { Env } from "./env";
import { stripPng } from "./png";
import type { PublicCard } from "./user-directory";

export const RENDER_VERSION = 6;
const IMAGE_TTL_SECONDS = 3600;
const MISSING_IMAGE_TTL_SECONDS = 60;

const hex = (buffer: ArrayBuffer): string => [...new Uint8Array(buffer)].map((b) => b.toString(16).padStart(2, "0")).join("");

export const imageKey = async (card: PublicCard): Promise<string> => {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`${JSON.stringify(card)}#${RENDER_VERSION}`));
  return `cards/${card.username}/${hex(digest).slice(0, 24)}.png`;
};

const png = (bytes: ArrayBuffer | Uint8Array, etag?: string): Response =>
  new Response(bytes as BodyInit, {
    status: 200,
    headers: {
      "content-type": "image/png",
      "cache-control": `public, max-age=${IMAGE_TTL_SECONDS}`,
      "x-content-type-options": "nosniff",
      ...(etag ? { etag } : {})
    }
  });

const notYet = (): Response =>
  new Response(JSON.stringify({ error: "not_found", message: "No picture of this card yet." }), {
    status: 404,
    headers: { "content-type": "application/json", "cache-control": `public, max-age=${MISSING_IMAGE_TTL_SECONDS}` }
  });

export const cardImage = async (card: PublicCard, env: Env, ctx: ExecutionContext, site: string): Promise<Response> => {
  const key = await imageKey(card);
  const bucket = env.CARD_IMAGES;
  if (bucket) {
    const kept = await bucket.get(key);
    if (kept) return png(await kept.arrayBuffer(), kept.httpEtag);
  }
  if (!env.BROWSER) return notYet();
  let bytes: Uint8Array;
  try {
    bytes = await draw(env.BROWSER, urlsFor(card, site).player);
  } catch (e) {
    console.error("cards: drawing a picture failed", String(e));
    return notYet();
  }
  if (bucket) ctx.waitUntil(bucket.put(key, bytes, { httpMetadata: { contentType: "image/png" } }));
  return png(bytes);
};

const draw = async (binding: Fetcher, playerUrl: string): Promise<Uint8Array> => {
  const { default: puppeteer } = await import("@cloudflare/puppeteer");
  const browser = await puppeteer.launch(binding as never);
  try {
    const page = await browser.newPage();
    await page.setViewport({ width: PLAYER.width, height: PLAYER.height, deviceScaleFactor: IMAGE.width / PLAYER.width });
    await page.goto(`${playerUrl}?arrive=0&still=1&theme=dark`, { waitUntil: "load", timeout: 20_000 });
    const drawn = (await page.evaluate("window.__cardReady")) as boolean;
    if (!drawn) throw new Error("the card did not draw (no WebGL?)");
    await page.evaluate("new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))");
    const shot = await page.screenshot({ type: "png" });
    return stripPng(new Uint8Array(shot as Uint8Array));
  } finally {
    await browser.close();
  }
};
