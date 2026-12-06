import * as Cloudflare from "@alchemy.run/cloudflare";
import * as RivetDocker from "@alchemy.run/rivet/Docker";
import * as RivetHetzner from "@alchemy.run/rivet/Hetzner";
import { Stage } from "alchemy";
import * as Output from "alchemy/Output";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Redacted from "effect/Redacted";
import { byTarget, HETZNER_LOCATION } from "./stage.ts";

// alchemy defaults to rivetdev/engine:3.1.1. The actors speak envoy protocol v11, which needs 3.1.2.
const ENGINE_IMAGE = "rivetdev/engine:3.1.2";

// The stage whose engine keeps actor data in Cloudflare R2. Others keep it on the engine's own volume.
const R2_STAGE = "prod";

const sha256 = (text: string) =>
  Effect.promise(async () => {
    const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
    return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join("");
  });

/**
 * An R2 bucket for the durable copy of every actor's data, and S3 credentials for it alone: an account token
 * scoped to the bucket's objects, from which R2 derives the S3 keys (the token's id, and the SHA-256 of its value).
 */
const R2Storage = Effect.gen(function* () {
  const { accountId } = yield* yield* Cloudflare.CloudflareEnvironment;
  const bucket = yield* Cloudflare.R2.Bucket("RivetBucket", {
    locationHint: "weur", // beside the engines in Nuremberg
  });
  const token = yield* Cloudflare.ApiToken.AccountApiToken("RivetBucketToken", {
    accountId,
    policies: [
      bucket.bucketName.pipe(
        Output.map((bucketName) => ({
          effect: "allow" as const,
          permissionGroups: ["Workers R2 Storage Bucket Item Write"], // read, write and list its objects
          resources: { [`com.cloudflare.edge.r2.bucket.${accountId}_default_${bucketName}`]: "*" },
        })),
      ),
    ],
  });
  return {
    kind: "s3",
    bucket: bucket.bucketName,
    region: "auto",
    endpoint: `https://${accountId}.r2.cloudflarestorage.com`,
    accessKeyId: token.tokenId,
    secretAccessKey: token.value.pipe(
      Output.mapEffect((value) => sha256(Redacted.value(value)).pipe(Effect.map(Redacted.make))),
    ),
  } satisfies RivetHetzner.ObjectStorage;
});

const HetznerControlPlane = Layer.unwrap(
  Effect.gen(function* () {
    const props = { location: HETZNER_LOCATION, image: ENGINE_IMAGE };
    const runtime = (globalThis as { __ALCHEMY_RUNTIME__?: unknown }).__ALCHEMY_RUNTIME__;
    if (runtime || (yield* Stage) !== R2_STAGE) {
      return RivetHetzner.ServerControlPlane("Rivet", props);
    }
    return RivetHetzner.ServerControlPlane("Rivet", { ...props, objectStorage: yield* R2Storage });
  }),
);

export const Cluster = byTarget({
  docker: RivetDocker.SwarmControlPlane("Rivet", { image: ENGINE_IMAGE }),
  hetzner: HetznerControlPlane,
});

export const Default = byTarget({
  docker: RivetDocker.SwarmPool("Default"),
  hetzner: RivetHetzner.ServerPool("Default", { location: HETZNER_LOCATION }),
}).pipe(Layer.provide(Cluster));
