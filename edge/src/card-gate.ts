import type { Env } from "./env";

export const isPublicCardPath = (pathname: string): boolean => /^\/(?:@|%40|c\/|cards(?:\/|$))/i.test(pathname);

const plain = (status: number, error: string, extra: Record<string, string> = {}): Response =>
  new Response(JSON.stringify({ error }), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store", ...extra }
  });

export const publicCardGate = async (
  request: Request,
  env: Pick<Env, "CARD_READS">,
  url: URL,
  serve: () => Promise<Response | undefined>
): Promise<Response | undefined> => {
  if (!isPublicCardPath(url.pathname)) return undefined;
  const ip = request.headers.get("cf-connecting-ip");
  if (ip && env.CARD_READS && !(await env.CARD_READS.limit({ key: ip })).success) {
    return plain(429, "rate_limited", { "retry-after": "60" });
  }
  try {
    return (await serve()) ?? plain(404, "not_found");
  } catch (e) {
    console.error("cards: a public read failed", String(e));
    return plain(503, "unavailable");
  }
};
