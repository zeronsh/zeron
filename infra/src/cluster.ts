import * as Cloudflare from "@alchemy.run/cloudflare";
import * as RivetDocker from "@alchemy.run/rivet/Docker";
import * as RivetHetzner from "@alchemy.run/rivet/Hetzner";
import { Stage } from "alchemy";
import * as Output from "alchemy/Output";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Redacted from "effect/Redacted";
import { byTarget, HETZNER_LOCATION, HETZNER_PROXY_SERVER_TYPE, HETZNER_SERVER_TYPE } from "./stage.ts";

const ENGINE_IMAGE = "rivetdev/engine:3.1.2";

const R2_STAGE = "prod";

const sha256 = (text: string) =>
  Effect.promise(async () => {
    const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
    return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join("");
  });

const R2Storage = Effect.gen(function* () {
  const { accountId } = yield* Cloudflare.CloudflareEnvironment.current;
  const bucket = yield* Cloudflare.R2.Bucket("RivetBucket", {
    locationHint: "wnam",
  });
  const token = yield* Cloudflare.ApiToken.AccountApiToken("RivetBucketToken", {
    accountId,
    policies: [
      bucket.bucketName.pipe(
        Output.map((bucketName) => ({
          effect: "allow" as const,
          permissionGroups: ["Workers R2 Storage Bucket Item Write"],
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
    const props = {
      location: HETZNER_LOCATION,
      serverType: HETZNER_SERVER_TYPE,
      edgeServerType: HETZNER_PROXY_SERVER_TYPE,
      image: ENGINE_IMAGE,
    };
    if ((yield* Stage) !== R2_STAGE) {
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
  hetzner: RivetHetzner.ServerPool("Default", { location: HETZNER_LOCATION, serverType: HETZNER_SERVER_TYPE }),
}).pipe(Layer.provide(Cluster));
