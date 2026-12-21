import { skeleton } from "./username";

export type NameProblem = "characters" | "link" | "mixed_scripts" | "impersonation";

const BAD_CHARACTERS = /[\p{Cc}\p{Cf}\p{Co}\p{Cs}\p{Cn}\p{Zl}\p{Zp}]/u;
const LINK = /:\/\/|www\.|[@/\\<>]|[\p{L}\p{N}-][.。｡．][\p{L}]{2,}/iu;

const LOOKALIKE_SCRIPTS = ["Latin", "Cyrillic", "Greek", "Armenian", "Cherokee", "Coptic", "Georgian"] as const;
const SCRIPT_RES = LOOKALIKE_SCRIPTS.map((s) => new RegExp(`\\p{Script=${s}}`, "u"));

const CONFUSABLE: Record<string, string> = {
  а: "a", в: "b", е: "e", ё: "e", к: "k", м: "m", н: "h", о: "o", р: "p", с: "c", т: "t", у: "y", х: "x", ѕ: "s",
  і: "i", ї: "i", ј: "j", ԁ: "d", ԛ: "q", ԝ: "w", һ: "h", ɡ: "g", ո: "n", ս: "u", α: "a", β: "b", ε: "e", η: "n",
  ι: "i", κ: "k", ν: "v", ο: "o", ρ: "p", τ: "t", υ: "u", χ: "x", ω: "w", ζ: "z", "ı": "i"
};

const ORG_BRANDS = ["zeron", "anthropic", "openai", "github", "microsoft", "workos", "google", "apple"];
const WHOLE_WORD = new Set(["google", "apple"]);

const latin = (name: string): string =>
  [...name.normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase()].map((c) => CONFUSABLE[c] ?? c).join("");

export const nameProblem = (name: string): NameProblem | undefined => {
  const n = name.normalize("NFKC");
  if (BAD_CHARACTERS.test(n.replace(/[\t ]/g, " "))) return "characters";
  if (LINK.test(n)) return "link";
  return undefined;
};

const il = (s: string): string => s.replace(/i/g, "l");

export const orgNameProblem = (name: string): NameProblem | undefined => {
  const n = name.normalize("NFKC");
  if (BAD_CHARACTERS.test(n)) return "characters";
  const first = nameProblem(name);
  if (first) return first;
  if (SCRIPT_RES.filter((re) => re.test(n)).length > 1) return "mixed_scripts";
  const words = latin(n)
    .split(/[^\p{L}\p{N}]+/u)
    .filter(Boolean)
    .map((w) => il(skeleton(w)));
  const joined = il(skeleton(latin(n).replace(/[^\p{L}\p{N}]/gu, "")));
  for (const brand of ORG_BRANDS) {
    if (WHOLE_WORD.has(brand) ? words.includes(il(brand)) : joined.includes(il(brand))) return "impersonation";
  }
  return undefined;
};
