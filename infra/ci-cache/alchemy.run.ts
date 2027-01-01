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

const stage = process.env.ALCHEMY_STAGE || "prod";
const isProd = stage === "prod";

const alchemyPassword = process.env.ALCHEMY_PASSWORD;
if (!alchemyPassword && isProd && !process.argv.includes("--destroy")) {
  throw new Error("ALCHEMY_PASSWORD env var is required to deploy zeron-ci-cache to prod");
}

const app = await alchemy("zeron-ci-cache", {
  stage,
  password: alchemyPassword || `zeron-ci-cache-${stage}`,
});

const bucket = await R2Bucket("sccache-bucket", {
  name: isProd ? "zeron-ci-sccache" : `zeron-ci-sccache-${stage}`,
  adopt: isProd,
});

const worker = await Worker("ci-cache-worker", {
  name: isProd ? "zeron-ci-cache" : `zeron-ci-cache-${stage}`,
  adopt: isProd,
  entrypoint: "./src/worker.ts",
  compatibilityDate: "2026-07-01",
  ...(isProd ? { domains: ["ci-cache.zeron.sh"] } : {}),
  url: !isProd,
  observability: {
    enabled: true,
  },
  bindings: {
    BUCKET: bucket,
    WRITE_TOKEN: alchemy.secret(writeToken || ""),
  },
});

console.log(`Deployed ${worker.name} (${stage}) -> ${isProd ? "https://ci-cache.zeron.sh" : (worker.url ?? "workers.dev")}`);

await app.finalize();
