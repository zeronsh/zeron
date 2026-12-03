import type { Env } from "../../env";
import type { SandboxProvider } from "../sandbox-provider";
import { BoatProvider } from "./boat";
import { FakeProvider } from "./fake";

export type ProviderEnv = Pick<Env, "SANDBOX_PROVIDER" | "BOAT_API_KEY" | "BOAT_API_BASE">;

export const DEFAULT_PROVIDER = "boat";

let fake: FakeProvider | undefined;

export const activeProviderName = (env: ProviderEnv): string => env.SANDBOX_PROVIDER?.trim() || DEFAULT_PROVIDER;

export const sandboxProvider = (env: ProviderEnv, name = activeProviderName(env)): SandboxProvider | undefined => {
  switch (name) {
    case "boat":
      return env.BOAT_API_KEY ? new BoatProvider({ apiKey: env.BOAT_API_KEY, base: env.BOAT_API_BASE }) : undefined;
    case "fake":
      return activeProviderName(env) === "fake" ? (fake ??= new FakeProvider()) : undefined;
    default:
      return undefined;
  }
};

export const configuredProviders = (env: ProviderEnv): SandboxProvider[] =>
  ["boat", "fake"].flatMap((name) => sandboxProvider(env, name) ?? []);
