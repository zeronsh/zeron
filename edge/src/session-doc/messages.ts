import type { UserInputAnswer, UserInputQuestion } from "./control-types";
import { MSG_INLINE_MAX } from "./constants";
import type { RenderToolCall, SessionMessagePart } from "./render-parts";

export type SessionMessageRole = "user" | "assistant" | "system";

export interface DocMessagePart {
  readonly id: string;
  readonly kind: "text" | "reasoning" | "tool" | "input" | "error" | "image";
  readonly text?: string;
  readonly path?: string;
  readonly name?: string;
  readonly mimeType?: string;
  readonly reasoning?: string;
  readonly call?: RenderToolCall;
  readonly isError?: boolean;
  readonly questions?: ReadonlyArray<UserInputQuestion>;
  readonly resolved?: boolean;
  readonly answers?: ReadonlyArray<UserInputAnswer>;
  readonly message?: string;
}

export const toDocParts = (
  parts: ReadonlyArray<SessionMessagePart>
): ReadonlyArray<DocMessagePart> =>
  parts.map((p): DocMessagePart => {
    switch (p.kind) {
      case "image":
        return { id: p.id, kind: "image", path: p.path, name: p.name, mimeType: p.mimeType };
      case "text":
        return { id: p.id, kind: "text", text: p.text };
      case "reasoning":
        return { id: p.id, kind: "reasoning", reasoning: p.text };
      case "tool":
        return {
          id: p.id,
          kind: "tool",
          call: p.call,
          ...(typeof p.isError === "boolean" ? { isError: p.isError } : {})
        };
      case "input":
        return {
          id: p.requestId,
          kind: "input",
          questions: p.questions,
          ...(typeof p.resolved === "boolean" ? { resolved: p.resolved } : {}),
          ...(p.answers ? { answers: p.answers } : {})
        };
      case "error":
        return { id: p.id, kind: "error", message: p.message };
    }
  });

export const fromDocParts = (
  parts: ReadonlyArray<DocMessagePart>
): ReadonlyArray<SessionMessagePart> =>
  parts.map((p): SessionMessagePart => {
    switch (p.kind) {
      case "image":
        return typeof p.path === "string" && p.path.length > 0 && typeof p.name === "string" && p.name.length > 0 && ["image/png", "image/jpeg", "image/webp", "image/gif"].includes(p.mimeType ?? "")
          ? { kind: "image", id: p.id, path: p.path, name: p.name, mimeType: p.mimeType! }
          : { kind: "error", id: p.id, message: "Generated image unavailable" };
      case "tool":
        return p.call
          ? {
              kind: "tool",
              id: p.id,
              call: p.call as never,
              ...(typeof p.isError === "boolean" ? { isError: p.isError } : {})
            }
          : { kind: "text", id: p.id, text: "" };
      case "input":
        return {
          kind: "input",
          requestId: p.id,
          questions: (p.questions ?? []) as never,
          ...(typeof p.resolved === "boolean" ? { resolved: p.resolved } : {}),
          ...(Array.isArray(p.answers) ? { answers: p.answers } : {})
        };
      case "error":
        return { kind: "error", id: p.id, message: p.message ?? "" };
      case "reasoning":
        return { kind: "reasoning", id: p.id, text: p.reasoning ?? "" };
      default:
        return { kind: "text", id: p.id, text: p.text ?? "" };
    }
  });

export type SessionMessageStatus = "streaming" | "complete" | "aborted";

export interface SessionTokenUsage {
  readonly inputTokens: number;
  readonly outputTokens: number;
  readonly reasoningTokens?: number;
  readonly cachedInputTokens?: number;
}

export interface SessionMessageEntry {
  readonly id: string;
  readonly role: SessionMessageRole;
  readonly parts: ReadonlyArray<DocMessagePart>;
  readonly tokens?: SessionTokenUsage;
  readonly createdAt: number;
  readonly deviceId: string;
  readonly status?: SessionMessageStatus;
  readonly continuationOf?: string;
}

const encoder = new TextEncoder();
const partBytes = (part: DocMessagePart): number =>
  encoder.encode(JSON.stringify(part)).length;

export const continuationId = (rootId: string, index: number): string => `${rootId}#c${index}`;

export const splitMessageEntry = (
  entry: SessionMessageEntry,
  maxBytes: number = MSG_INLINE_MAX
): ReadonlyArray<SessionMessageEntry> => {
  const sizes = entry.parts.map(partBytes);
  const total = sizes.reduce((a, b) => a + b, 0);
  if (total <= maxBytes) return [entry];

  const atoms: DocMessagePart[] = [];
  entry.parts.forEach((part, i) => {
    const body = part.kind === "text" ? part.text : part.kind === "reasoning" ? part.reasoning : undefined;
    if ((part.kind === "text" || part.kind === "reasoning") && body !== undefined && sizes[i]! > maxBytes) {
      const chunkLen = Math.max(1, Math.floor(maxBytes / 4));
      let n = 0;
      for (let off = 0; off < body.length; off += chunkLen, n++) {
        const id = `${part.id}#t${n}`;
        const slice = body.slice(off, off + chunkLen);
        atoms.push(
          part.kind === "text" ? { kind: "text", id, text: slice } : { kind: "reasoning", id, reasoning: slice }
        );
      }
    } else {
      atoms.push(part);
    }
  });

  const groups: DocMessagePart[][] = [];
  let current: DocMessagePart[] = [];
  let currentBytes = 0;
  for (const atom of atoms) {
    const bytes = partBytes(atom);
    if (current.length > 0 && currentBytes + bytes > maxBytes) {
      groups.push(current);
      current = [];
      currentBytes = 0;
    }
    current.push(atom);
    currentBytes += bytes;
  }
  if (current.length > 0) groups.push(current);

  return groups.map((parts, i) =>
    i === 0
      ? { ...entry, parts }
      : {
          ...entry,
          id: continuationId(entry.id, i),
          parts,
          continuationOf: entry.id,
          tokens: undefined
        }
  );
};

export const joinContinuations = (
  entries: ReadonlyArray<SessionMessageEntry>
): ReadonlyArray<SessionMessageEntry> => {
  if (!entries.some((e) => e.continuationOf)) return entries;
  const rootIndex = new Map<string, number>();
  const order: SessionMessageEntry[] = [];
  for (const entry of entries) {
    if (entry.continuationOf) {
      const at = rootIndex.get(entry.continuationOf);
      if (at !== undefined) {
        const root = order[at]!;
        order[at] = { ...root, parts: [...root.parts, ...entry.parts] };
        continue;
      }
      order.push(entry);
      continue;
    }
    rootIndex.set(entry.id, order.length);
    order.push(entry);
  }
  return order;
};
