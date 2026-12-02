// Builds apps/admin-web (Solid 2.0 + @ui-sdk/solid) and copies its static
// bundle into edge/public/admin so Wrangler serves it alongside public/card.
// edge/public/ is gitignored and rebuilt before every dev/build/deploy.
import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import { cp, mkdir, rm, stat } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const adminDir = join(here, "..", "..", "apps", "admin-web");
const distDir = join(adminDir, "dist");
const targetDir = join(here, "..", "public", "admin");

if (process.env.SKIP_ADMIN_BUILD !== "1") {
  if (!existsSync(join(adminDir, "node_modules"))) {
    execFileSync("npm", ["ci"], {
      cwd: adminDir,
      stdio: "inherit",
    });
  }
  execFileSync("npm", ["run", "build"], {
    cwd: adminDir,
    stdio: "inherit",
  });
}

await stat(join(distDir, "index.html"));
await rm(targetDir, { recursive: true, force: true });
await mkdir(targetDir, { recursive: true });
await cp(distDir, targetDir, { recursive: true });
console.log(`admin assets in ${targetDir}`);
