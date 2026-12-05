import * as path from "node:path";

export const REPO_ROOT = path.resolve(import.meta.dirname, "../..");

export const fromRoot = (...segments: ReadonlyArray<string>) => path.join(REPO_ROOT, ...segments);
