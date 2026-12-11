/// <reference types="@cloudflare/vitest-pool-workers" />

declare module "cloudflare:test" {
  interface ProvidedEnv {
    DEVICE_ROOMS: DurableObjectNamespace;
    TEST_LOG: DurableObjectNamespace;
    CHAT_ROOMS: DurableObjectNamespace;
    PREVIEW_ROOMS: DurableObjectNamespace;
    REGISTRY_ROOMS: DurableObjectNamespace;
    CLOUD_ACCOUNTS: DurableObjectNamespace<import("../../src/cloud/cloud-account").CloudAccount>;
    CLOUD_INDEX: DurableObjectNamespace<import("../../src/cloud/cloud-index").CloudIndex>;
    USER_DIRECTORY?: DurableObjectNamespace<import("../../src/user-directory").UserDirectory>;
    ORG_ROOMS: DurableObjectNamespace<import("../../src/org-room").OrgRoom>;
    CLOUD_PROVISION: Workflow;
    CLOUD_WAKE: Workflow;
    CLOUD_SLEEP: Workflow;
    CLOUD_DELETE: Workflow;
    ACCOUNT_PURGE: Workflow;
    ORG_PURGE: Workflow;
    VAULT: { calls(): Promise<{ method: string; args: unknown[] }[]> };
    BLOBS: R2Bucket;
    RELEASES: R2Bucket;
    ERRORS_DB: D1Database;
    AUTH_MODE: string;
    ADMIN_TOKEN: string;
    ADMIN_ACCESS?: string;
    ZERON_SUPERADMIN?: string;
    ADMIN_SESSION_SECRET?: string;
    WORKOS_API_KEY?: string;
    RUNNER_JWT_PUBLIC_KEY: string;
    RUNNER_JWT_PRIVATE_KEY: string;
  }
}
