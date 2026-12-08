import * as Docker from "@alchemy.run/docker";
import * as Hetzner from "@alchemy.run/hetzner";
import * as Rivet from "@alchemy.run/rivet";
import * as Output from "alchemy/Output";
import * as Effect from "effect/Effect";
import type * as Redacted from "effect/Redacted";
import { Cluster } from "./cluster.ts";
import { fromRoot, REPO_ROOT } from "./paths.ts";
import { Relay } from "./relay.ts";
import { CurrentTarget, HETZNER_LOCATION } from "./stage.ts";

const PORT = 8787;
const DOCKERFILE = fromRoot("actors", "front.Dockerfile");

/**
 * The relay's front: where devices connect, at `ws://<front>/<space>`, and are passed to the relay's actors through the
 * engine's gateway with its token, which never leaves the front. It is what a Worker is to Durable Objects: the public
 * service in front of the actors, which themselves take no connection from devices.
 */
export const Front = Effect.gen(function* () {
  const relay = yield* Relay;
  const env = {
    FRONT: `0.0.0.0:${PORT}`,
    RELAY_KEY: relay.key,
    RIVET_ENDPOINT: relay.actors.endpoint.as<string>(),
    RIVET_TOKEN: relay.actors.token.as<Redacted.Redacted<string>>(),
    RIVET_NAMESPACE: relay.actors.namespace.as<string>(),
    RIVET_POOL: relay.actors.pool.as<string>(),
  };

  if ((yield* CurrentTarget) === "hetzner") {
    const server = yield* Hetzner.Server("FrontServer", {
      serverType: "cx23",
      image: "ubuntu-24.04",
      location: HETZNER_LOCATION,
    });
    const service = yield* Hetzner.Service("Front", {
      server,
      context: REPO_ROOT,
      dockerfile: DOCKERFILE,
      port: PORT,
      env,
    });
    return { url: service.url.pipe(Output.map((url) => url?.replace(/^http/, "ws"))), key: relay.key };
  }

  const cluster = yield* Rivet.Cluster.pipe(Effect.provide(Cluster));
  const image = yield* Docker.Image("FrontImage", {
    build: { context: REPO_ROOT, dockerfile: DOCKERFILE },
  });
  yield* Docker.Service("Front", {
    image,
    ports: [{ external: PORT, internal: PORT }],
    networks: cluster.network?.kind === "docker" ? [{ name: cluster.network.name }] : [],
    environment: env,
  });
  return { url: `ws://localhost:${PORT}`, key: relay.key };
});
