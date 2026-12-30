import type { PublicCard } from "./user-directory";

export const CARD_TTL_SECONDS = 60;
export const MISSING_CARD_TTL_SECONDS = 30;

const CARD_CACHE = "cards";

const cacheKey = (username: string): string => `https://cards.internal/v2/${username}`;

export const cachedCard = async (username: string): Promise<PublicCard | null | undefined> => {
  const hit = await (await caches.open(CARD_CACHE)).match(cacheKey(username));
  return hit ? ((await hit.json()) as PublicCard | null) : undefined;
};

export const cacheCard = async (username: string, card: PublicCard | null): Promise<void> => {
  const ttl = card ? CARD_TTL_SECONDS : MISSING_CARD_TTL_SECONDS;
  await (await caches.open(CARD_CACHE)).put(
    cacheKey(username),
    new Response(JSON.stringify(card), { headers: { "cache-control": `public, max-age=${ttl}` } })
  );
};

export const forgetCard = async (username: string): Promise<void> => {
  await (await caches.open(CARD_CACHE)).delete(cacheKey(username));
};
