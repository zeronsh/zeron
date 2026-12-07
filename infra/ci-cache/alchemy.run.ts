import alchemy from "alchemy";
import { R2Bucket, Worker } from "alchemy/cloudflare";
import { execFileSync } from "node:child_process";

const ACCOUNT_ID = process.env.CLOUDFLARE_ACCOUNT_ID || "b57dde68ee5964dccc025437b5478a5b";

if (!process.env.CLOUDFLARE_API_TOKEN && !process.env.CLOUDFLARE_OAUTH_TOKEN) {
  const raw = execFileSync("wrangler", ["auth", "token", "--json"], { encoding: "utf8" });
  const parsed = JSON.parse(raw) as { token?: string; type?: string };
  if (!parsed.token) {
    throw new Error("Could not acquire Cloudflare token from wrangler");
  }
  process.env.CLOUDFLARE_API_TOKEN = parsed.token;
}
process.env.CLOUDFLARE_ACCOUNT_ID = ACCOUNT_ID;

const writeToken = process.env.CI_CACHE_WRITE_TOKEN;
if (!writeToken && !process.argv.includes("--destroy")) {
  throw new Error("CI_CACHE_WRITE_TOKEN env var is required to deploy zeron-ci-cache");
}

const app = await alchemy("zeron-ci-cache", {
  stage: process.env.ALCHEMY_STAGE || "prod",
  password: process.env.ALCHEMY_PASSWORD || "zeron-ci-cache-local",
});

const bucket = await R2Bucket("sccache-bucket", {
  name: "zeron-ci-sccache",
  adopt: true,
});

const worker = await Worker("ci-cache-worker", {
  name: "zeron-ci-cache",
  adopt: true,
  entrypoint: "./src/worker.ts",
  compatibilityDate: "2026-07-01",
  domains: ["ci-cache.zeron.sh"],
  url: true,
  observability: {
    enabled: true,
  },
  bindings: {
    BUCKET: bucket,
    WRITE_TOKEN: alchemy.secret(writeToken || ""),
  },
});

console.log(`Deployed zeron-ci-cache -> https://ci-cache.zeron.sh (${worker.url ?? "custom domain"})`);

await app.finalize();
