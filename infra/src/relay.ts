import { createPrivateKey, createPublicKey } from "node:crypto";
import * as Rivet from "@alchemy.run/rivet";
import * as Alchemy from "alchemy";
import * as Output from "alchemy/Output";
import * as Effect from "effect/Effect";
import * as Redacted from "effect/Redacted";
import { Default } from "./cluster.ts";
import { fromRoot, REPO_ROOT } from "./paths.ts";

// An X25519 private key's PKCS #8 encoding, less its 32 bytes.
const X25519_PKCS8 = Buffer.from("302e020100300506032b656e04220420", "hex");

/** The public key of a relay's secret: what devices pin, and the front answers `GET /` with. */
const publicKey = (secret: Redacted.Redacted<string>) => {
  const der = Buffer.concat([X25519_PKCS8, Buffer.from(Redacted.value(secret), "hex")]);
  const spki = createPublicKey(createPrivateKey({ key: der, format: "der", type: "pkcs8" })).export({
    format: "der",
    type: "spki",
  });
  return spki.subarray(-32).toString("hex");
};

/**
 * The ZSP relay's actors, one for each space, on the default pool. Their secret is made once and kept in the stack's
 * state, as a password is: devices pin its public key, so a new one would part every space from its devices.
 */
export const Relay = Effect.gen(function* () {
  const secret = yield* Alchemy.makeRandom("RelaySecret");
  const actors = yield* Rivet.DurableObject("Relay", {
    context: REPO_ROOT,
    dockerfile: fromRoot("actors", "node.Dockerfile"),
    env: { RELAY_SECRET: secret },
  }).pipe(Effect.provide(Default));
  return { actors, key: secret.pipe(Output.map(publicKey)) };
});
