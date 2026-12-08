import * as Cloudflare from "@alchemy.run/cloudflare";
import * as Docker from "@alchemy.run/docker";
import * as Hetzner from "@alchemy.run/hetzner";
import * as Rivet from "@alchemy.run/rivet";
import * as Alchemy from "alchemy";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { Front } from "./src/front.ts";

export default Alchemy.Stack(
  "Zeron",
  {
    providers: Layer.mergeAll(
      Cloudflare.providers(),
      Docker.providers(),
      Hetzner.providers(),
      Rivet.providers(),
    ),
    // Kept in the account, so that every machine that deploys sees the same stack.
    state: Cloudflare.state(),
  },
  Effect.gen(function* () {
    const front = yield* Front;
    // What a space is joined with: the relay's address and its key, which devices pin.
    return { relay: front.url, key: front.key };
  }),
);
