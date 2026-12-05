import type { VaultAccount } from "./account";
import type { VaultConnections } from "./connections";
import type { VaultDevices } from "./devices";

export interface Env {
  readonly VAULT_DEVICES: DurableObjectNamespace<VaultDevices>;
  readonly VAULT_ACCOUNTS: DurableObjectNamespace<VaultAccount>;
  readonly VAULT_CONNECTIONS: DurableObjectNamespace<VaultConnections>;

  readonly VAULT_DISABLED?: string;

  readonly VAULT_KEK?: string;
  readonly VAULT_KEK_PREVIOUS?: string;

  readonly GITHUB_APP_CLIENT_ID?: string;
  readonly GITHUB_APP_CLIENT_SECRET?: string;
  readonly GITHUB_APP_PRIVATE_KEY?: string;
  readonly GITHUB_APP_SLUG?: string;

  readonly ANTIGRAVITY_OAUTH_CLIENT_ID?: string;
  readonly ANTIGRAVITY_OAUTH_CLIENT_SECRET?: string;

  readonly CANARY_USER_ID?: string;
}

export const ID_RE = /^[\x21-\x7e]{1,128}$/;
