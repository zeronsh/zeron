import * as RivetDocker from "@alchemy.run/rivet/Docker";
import * as RivetHetzner from "@alchemy.run/rivet/Hetzner";
import * as Layer from "effect/Layer";
import { byTarget, HETZNER_LOCATION } from "./stage.ts";

// alchemy defaults to rivetdev/engine:3.1.1. The actors speak envoy protocol v11, which needs 3.1.2.
const ENGINE_IMAGE = "rivetdev/engine:3.1.2";

export const Cluster = byTarget({
  docker: RivetDocker.SwarmControlPlane("Rivet", { image: ENGINE_IMAGE }),
  hetzner: RivetHetzner.ServerControlPlane("Rivet", { location: HETZNER_LOCATION, image: ENGINE_IMAGE }),
});

export const Default = byTarget({
  docker: RivetDocker.SwarmPool("Default"),
  hetzner: RivetHetzner.ServerPool("Default", { location: HETZNER_LOCATION }),
}).pipe(Layer.provide(Cluster));
