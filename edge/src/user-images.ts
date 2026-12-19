import type { Env } from "./env";

const LEGACY_SCAN_PAGES = 20;

const untrackedImages = async (env: Pick<Env, "BLOBS">, userId: string): Promise<string[]> => {
  const found: string[] = [];
  let cursor: string | undefined;
  for (let page = 0; page < LEGACY_SCAN_PAGES; page++) {
    const listed = await env.BLOBS.list({ prefix: "avatars/", cursor, include: ["customMetadata"] });
    for (const object of listed.objects) {
      if (object.customMetadata?.owner === userId && object.customMetadata?.kind === "image") found.push(object.key);
    }
    if (!listed.truncated) break;
    cursor = listed.cursor;
  }
  return found;
};

export const deleteUserBlobs = async (
  env: Pick<Env, "BLOBS">,
  userId: string,
  photoKey: string | null,
  imageKeys: readonly string[]
): Promise<void> => {
  try {
    const keys = new Set([...(photoKey ? [photoKey] : []), ...imageKeys].map((key) => `avatars/${key}`));
    for (const key of await untrackedImages(env, userId)) keys.add(key);
    const all = [...keys];
    for (let i = 0; i < all.length; i += 1000) await env.BLOBS.delete(all.slice(i, i + 1000));
  } catch (e) {
    console.warn("account deletion: removing images failed", e instanceof Error ? e.name : "error");
  }
};
