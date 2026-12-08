import { Stage } from "alchemy";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";

export type Target = "docker" | "hetzner";

const HETZNER_STAGES: ReadonlySet<string> = new Set(["dev", "prod"]);

export const targetOf = (stage: string): Target =>
  HETZNER_STAGES.has(stage) ? "hetzner" : "docker";

export const CurrentTarget = Stage.useSync(targetOf);

export const byTarget = <A, E1, R1, E2, R2>(layers: {
  readonly docker: Layer.Layer<A, E1, R1>;
  readonly hetzner: Layer.Layer<A, E2, R2>;
}): Layer.Layer<A, E1 | E2, R1 | R2 | Stage> =>
  Layer.unwrap(
    Effect.map(CurrentTarget, (target): Layer.Layer<A, E1 | E2, R1 | R2> => layers[target]),
  );

export const HETZNER_LOCATION = "hil";

export const HETZNER_SERVER_TYPE = "cpx21";

export const HETZNER_PROXY_SERVER_TYPE = "cpx11";
