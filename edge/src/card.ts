export const CARD_SCENES = 26;

export const HOLOS = ["aurora", "reverse", "secret", "starlight", "glyph"] as const;

export type Holo = (typeof HOLOS)[number];

export interface CardFace {
  readonly scene: number;
  readonly holo: Holo;
  readonly sky: number;
}

export const cardHash = (s: string): number => {
  let h = 0x811c9dc5;
  for (const byte of new TextEncoder().encode(s)) h = Math.imul(h ^ byte, 0x01000193);
  h ^= h >>> 16;
  h = Math.imul(h, 0x85ebca6b);
  h ^= h >>> 13;
  h = Math.imul(h, 0xc2b2ae35);
  h ^= h >>> 16;
  return h >>> 0;
};

export const MAX_CARD_FIRST_NAME = 32;

export const cardFirstName = (firstName: string | null, username: string): string => {
  const word = (firstName ?? "")
    .normalize("NFC")
    .replace(/[\p{C}]/gu, " ")
    .trim()
    .split(/\s+/u)[0];
  return word ? [...word].slice(0, MAX_CARD_FIRST_NAME).join("") : username;
};

export const deriveCard = (seed: string, scenes: number): CardFace => ({
  scene: cardHash(`${seed}:scene`) % scenes,
  holo: HOLOS[cardHash(`${seed}:holo`) % HOLOS.length]!,
  sky: cardHash(`${seed}:sky`)
});
