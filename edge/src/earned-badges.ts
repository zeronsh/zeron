export const V3_BETA = {
  id: "v3-beta",
  name: "V3 BETA",
  description: "Claimed a card before 2026-11-05 01:00 PST.",
  icon: null
} as const;

export const V3_BETA_CUTOFF_MS = Date.UTC(2026, 10, 5, 9, 0, 0);

export const earnsV3Beta = (firstClaimedAt: number | null): boolean =>
  firstClaimedAt !== null && firstClaimedAt < V3_BETA_CUTOFF_MS;

export const EARNED_BADGES: readonly { readonly id: string; readonly name: string; readonly description: string; readonly icon: null }[] = [V3_BETA];

export const isEarnedBadge = (id: string): boolean => EARNED_BADGES.some((b) => b.id === id);
