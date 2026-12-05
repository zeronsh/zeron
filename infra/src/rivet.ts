import * as RivetDocker from "@alchemy.run/rivet/Docker";
import * as RivetHetzner from "@alchemy.run/rivet/Hetzner";
import * as Layer from "effect/Layer";
import { byTarget, HETZNER_LOCATION } from "./stage.ts";

export const Cluster = byTarget({
  docker: RivetDocker.SwarmControlPlane("Rivet"),
  hetzner: RivetHetzner.ServerControlPlane("Rivet", { location: HETZNER_LOCATION }),
});

export const Default = byTarget({
  docker: RivetDocker.SwarmPool("Default"),
  hetzner: RivetHetzner.ServerPool("Default", { location: HETZNER_LOCATION }),
}).pipe(Layer.provide(Cluster));
