import type { VaultRpc } from "../vault/src/api";
import type { AccountPurgeParams } from "./account-purge";
import type { CloudAccount, LifecycleParams, ProvisionParams } from "./cloud/cloud-account";
import type { CloudIndex } from "./cloud/cloud-index";

export interface Env {
  SESSION_ROOMS: DurableObjectNamespace;
  DEVICE_ROOMS: DurableObjectNamespace;
  PREVIEW_ROOMS: DurableObjectNamespace;
  REGISTRY_ROOMS: DurableObjectNamespace;
  CHAT_ROOMS: DurableObjectNamespace;
  BLOBS: R2Bucket;
  ATTACHMENT_QUOTA_BYTES?: string;
  ATTACHMENT_QUOTA_OBJECTS?: string;
  RELEASES: R2Bucket;
  MODEL_LIST?: string;
  WORKOS_CLIENT_ID: string;
  AUTH_MODE: string;
  CHAT_ROOM_WRITE_THROUGH?: string;
  REGISTRY_ROOM_WRITE_THROUGH?: string;
  CHAT_RELAY_LAYER?: string;
  WORKOS_ISSUER?: string;
  WORKOS_JWKS_URL?: string;
  WORKOS_API_KEY?: string;
  WORKOS_WEBHOOK_SECRET?: string;
  USER_DIRECTORY?: DurableObjectNamespace<import("./user-directory").UserDirectory>;
  APNS_KEY_P8?: string;
  APNS_KEY_ID?: string;
  APNS_TEAM_ID?: string;
  APNS_TOPIC?: string;

  CLOUD_ACCOUNTS?: DurableObjectNamespace<CloudAccount>;
  CLOUD_INDEX?: DurableObjectNamespace<CloudIndex>;
  CLOUD_PROVISION?: Workflow<ProvisionParams>;
  CLOUD_WAKE?: Workflow<LifecycleParams>;
  CLOUD_SLEEP?: Workflow<LifecycleParams>;
  CLOUD_DELETE?: Workflow<LifecycleParams>;
  ACCOUNT_PURGE?: Workflow<AccountPurgeParams>;
  VAULT?: VaultRpc;
  SANDBOX_PROVIDER?: string;
  CLOUD_TTL_SECONDS?: string;
  BOAT_API_KEY?: string;
  BOAT_API_BASE?: string;
  CLOUD_IDLE_MINUTES?: string;
  CLOUD_WAKE_SLOW_SECONDS?: string;
  CLOUD_STARTING_CREDITS?: string;
  CLOUD_CREDIT_SECONDS?: string;
  CLOUD_CREDIT_RATE_FROM?: string;
  STRIPE_SECRET_KEY?: string;
  STRIPE_WEBHOOK_SECRET?: string;
  STRIPE_PRICE_BASE?: string;
  STRIPE_PRICE_PRO?: string;
  STRIPE_PRICE_MAX?: string;
  STRIPE_PRICE_CREDITS?: string;
  STRIPE_PORTAL_CONFIGURATION?: string;
  STRIPE_API_URL?: string;
  CLOUD_EDGE_URL?: string;
  CLOUD_MAX_AWAKE?: string;
  CLOUD_MAX_SESSIONS?: string;
  CLOUD_ACCESS?: string;
  CLOUD_TEMPLATE?: string;
  CLOUD_PROJECTS_ROOT?: string;
  CLOUD_MACHINE?: string;
  RUNNER_JWT_PRIVATE_KEY?: string;
  RUNNER_JWT_PUBLIC_KEY?: string;
  ADMIN_TOKEN?: string;
  ADMIN_ACCESS?: string;
  ZERON_SUPERADMIN?: string;
  ADMIN_SESSION_SECRET?: string;
  ERRORS_DB?: D1Database;
  ERROR_INGEST?: RateLimit;
  ERROR_RETENTION_DAYS?: string;
  CARD_READS?: RateLimit;
  CARD_IMAGES?: R2Bucket;
  BROWSER?: Fetcher;
  ASSETS?: Fetcher;
}

export const apnsConfig = (env: Env) =>
  env.APNS_KEY_P8 && env.APNS_KEY_ID
    ? {
        keyP8: env.APNS_KEY_P8,
        keyId: env.APNS_KEY_ID,
        teamId: env.APNS_TEAM_ID ?? "5XY3M483YQ",
        topic: env.APNS_TOPIC ?? "sh.zeron.ios"
      }
    : undefined;

export const AUTH_USER_HEADER = "x-zeron-auth-user";
export const AUTH_ORG_HEADER = "x-zeron-auth-org";

export const ROOM_KIND_HEADER = "x-zeron-room-kind";

export const RUNNER_DEVICE_HEADER = "x-zeron-runner-device";

export const RUNNER_ACCOUNT_HEADER = "x-zeron-runner-account";

export const RUNNER_EPOCH_HEADER = "x-zeron-runner-epoch";

export const CALLER_DEVICE_HEADER = "x-zeron-caller-device";
