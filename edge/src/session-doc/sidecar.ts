import type { SessionMessageEntry } from "./messages";

export interface SessionTail {
  readonly chatId: string;
  readonly schemaVersion: number;
  readonly messages: ReadonlyArray<SessionMessageEntry>;
  readonly totalMessages: number;
  readonly updatedAt: number;
}

export interface DiffFileSummary {
  readonly path: string;
  readonly oldPath?: string;
  readonly status: "added" | "modified" | "deleted" | "renamed" | "copied" | "unmerged";
  readonly additions: number;
  readonly deletions: number;
  readonly binary: boolean;
}

export interface DiffSidecar {
  readonly chatId: string;
  readonly deviceId: string;
  readonly checkoutPath: string;
  readonly branch?: string;
  readonly headSha?: string;
  readonly patch: string;
  readonly files: ReadonlyArray<DiffFileSummary>;
  readonly additions: number;
  readonly deletions: number;
  readonly truncated: boolean;
  readonly publishedAt: number;
}

export interface DiffSummary {
  readonly fileCount: number;
  readonly additions: number;
  readonly deletions: number;
  readonly publishedAt: number;
}
