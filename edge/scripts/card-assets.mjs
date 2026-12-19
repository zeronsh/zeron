import { execFileSync } from "node:child_process";
import { rm } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { copyAssets } from "../../apps/card-web/tools/build.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const into = join(here, "..", "public", "card");
await rm(into, { recursive: true, force: true });
await copyAssets(into);
console.log(`card assets in ${into}`);

if (process.env.GITHUB_ACTIONS === "true" && process.env.SKIP_ADMIN_BUILD !== "1") {
  execFileSync(process.execPath, [join(here, "admin-assets.mjs")], {
    stdio: "inherit",
  });
}

// Apply pending remote D1 migrations (ERRORS_DB) before `npx wrangler deploy`
// runs in `.github/workflows/deploy.yml` (`name: deploy`). Exits non-zero on
// failure so Worker deployment aborts if migration fails.
if (
  process.env.GITHUB_ACTIONS === "true" &&
  process.env.GITHUB_WORKFLOW === "deploy" &&
  process.env.CLOUDFLARE_API_TOKEN &&
  process.env.SKIP_D1_MIGRATIONS !== "1"
) {
  const envFlag = process.env.CLOUDFLARE_ENV ? `--env=${process.env.CLOUDFLARE_ENV}` : "--env=";
  execFileSync(
    process.platform === "win32" ? "npx.cmd" : "npx",
    ["wrangler", "d1", "migrations", "apply", "ERRORS_DB", "--remote", envFlag],
    {
      cwd: join(here, ".."),
      stdio: "inherit",
      env: { ...process.env, CI: "true" },
    }
  );
}
