import * as Rivet from "@alchemy.run/rivet";
import * as Effect from "effect/Effect";
import { fromRoot, REPO_ROOT } from "./paths.ts";
import { Default } from "./rivet.ts";

export const Actors = Rivet.DurableObject("Actors", {
  context: REPO_ROOT,
  dockerfile: fromRoot("actors", "Dockerfile"),
}).pipe(Effect.provide(Default));
