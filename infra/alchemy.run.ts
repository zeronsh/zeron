import * as Cloudflare from "@alchemy.run/cloudflare";
import * as Docker from "@alchemy.run/docker";
import * as Hetzner from "@alchemy.run/hetzner";
import * as Rivet from "@alchemy.run/rivet";
import * as Alchemy from "alchemy";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { Actors } from "./src/actors.ts";

export default Alchemy.Stack(
  "Zeron",
  {
    providers: Layer.mergeAll(
      Cloudflare.providers(),
      Docker.providers(),
      Hetzner.providers(),
      Rivet.providers(),
    ),
    state: Alchemy.localState(),
  },
  Effect.gen(function* () {
    const actors = yield* Actors;
    return { actors: actors.endpoint };
  }),
);
