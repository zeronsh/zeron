import * as Docker from "@alchemy.run/docker";
import * as Hetzner from "@alchemy.run/hetzner";
import * as Rivet from "@alchemy.run/rivet";
import * as Effect from "effect/Effect";
import type * as Redacted from "effect/Redacted";
import { Actors } from "./actors.ts";
import { fromRoot, REPO_ROOT } from "./paths.ts";
import { Cluster } from "./rivet.ts";
import { CurrentTarget, HETZNER_LOCATION } from "./stage.ts";

const PORT = 3000;
const DOCKERFILE = fromRoot("apps", "demo", "Dockerfile");

export const Demo = Effect.gen(function* () {
  const actors = yield* Actors;
  const environment = {
    PORT: String(PORT),
    RIVET_ENDPOINT: actors.endpoint.as<string>(),
    RIVET_TOKEN: actors.token.as<Redacted.Redacted<string>>(),
    RIVET_NAMESPACE: actors.namespace.as<string>(),
    RIVET_POOL: actors.pool.as<string>(),
  };

  if ((yield* CurrentTarget) === "hetzner") {
    const server = yield* Hetzner.Server("DemoServer", {
      serverType: "cx23",
      image: "ubuntu-24.04",
      location: HETZNER_LOCATION,
    });
    const service = yield* Hetzner.Service("Demo", {
      server,
      context: REPO_ROOT,
      dockerfile: DOCKERFILE,
      port: PORT,
      env: environment,
    });
    return { url: service.url };
  }

  const cluster = yield* Rivet.Cluster.pipe(Effect.provide(Cluster));
  const image = yield* Docker.Image("DemoImage", {
    build: { context: REPO_ROOT, dockerfile: DOCKERFILE },
  });
  yield* Docker.Service("Demo", {
    image,
    ports: [{ external: PORT, internal: PORT }],
    networks: cluster.network?.kind === "docker" ? [{ name: cluster.network.name }] : [],
    environment,
  });
  return { url: `http://localhost:${PORT}` };
});
