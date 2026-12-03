import { LoroDoc } from "loro-crdt";
import { SESSION_SCHEMA_VERSION, TAIL_MESSAGE_COUNT } from "./constants";
import { joinContinuations, type SessionMessageEntry } from "./messages";
import type { SessionTail } from "./sidecar";

export const readMessageEntries = (doc: LoroDoc): ReadonlyArray<SessionMessageEntry> => {
  const json = doc.toJSON() as { messages?: SessionMessageEntry[] };
  return json.messages ?? [];
};

export const materializeTail = (
  doc: LoroDoc,
  now: number,
  tailCount: number = TAIL_MESSAGE_COUNT
): SessionTail => {
  const json = doc.toJSON() as {
    meta?: { chatId?: string; schemaVersion?: number };
    messages?: SessionMessageEntry[];
  };
  const all = joinContinuations(json.messages ?? []);
  return {
    chatId: json.meta?.chatId ?? "",
    schemaVersion: json.meta?.schemaVersion ?? SESSION_SCHEMA_VERSION,
    messages: all.slice(-tailCount),
    totalMessages: all.length,
    updatedAt: now
  };
};
