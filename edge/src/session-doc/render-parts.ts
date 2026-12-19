import type { MessagePart, TodoItem, ToolCall, ToolPartDiff } from "./control-types";

export type RenderToolCall =
  | { readonly _tag: "Exec"; readonly command: string; readonly background?: boolean }
  | { readonly _tag: "ReadFile"; readonly path: string }
  | { readonly _tag: "WriteFile"; readonly path: string }
  | { readonly _tag: "EditFile"; readonly path: string }
  | {
      readonly _tag: "ApplyPatch";
      readonly changes: ReadonlyArray<{
        readonly path: string;
        readonly kind: "add" | "delete" | "update";
      }>;
    }
  | { readonly _tag: "Search"; readonly pattern: string; readonly path?: string }
  | { readonly _tag: "Glob"; readonly pattern: string; readonly path?: string }
  | { readonly _tag: "WebFetch"; readonly url: string }
  | { readonly _tag: "WebSearch"; readonly query: string }
  | {
      readonly _tag: "Todo";
      readonly items: ReadonlyArray<TodoItem>;
    }
  | { readonly _tag: "Mcp"; readonly server?: string; readonly tool: string }
  | { readonly _tag: "Unknown"; readonly name: string };

export type SessionMessagePart =
  | Exclude<MessagePart, { kind: "tool" }>
  | {
      readonly kind: "tool";
      readonly id: string;
      readonly call: RenderToolCall;
      readonly isError?: boolean;
      readonly output?: string;
      readonly diff?: ToolPartDiff;
    };

export const sanitizeToolCall = (call: ToolCall | RenderToolCall): RenderToolCall => {
  switch (call._tag) {
    case "Exec": {
      const { command, background } = call as { command: string; background?: boolean };
      return background === undefined
        ? { _tag: "Exec", command }
        : { _tag: "Exec", command, background };
    }
    case "ReadFile":
      return { _tag: "ReadFile", path: (call as { path: string }).path };
    case "WriteFile":
      return { _tag: "WriteFile", path: (call as { path: string }).path };
    case "EditFile":
      return { _tag: "EditFile", path: (call as { path: string }).path };
    case "ApplyPatch":
      return {
        _tag: "ApplyPatch",
        changes: (call as Extract<RenderToolCall, { _tag: "ApplyPatch" }>).changes.map((c) => ({
          path: c.path,
          kind: c.kind
        }))
      };
    case "Search": {
      const { pattern, path } = call as { pattern: string; path?: string };
      return path === undefined ? { _tag: "Search", pattern } : { _tag: "Search", pattern, path };
    }
    case "Glob": {
      const { pattern, path } = call as { pattern: string; path?: string };
      return path === undefined ? { _tag: "Glob", pattern } : { _tag: "Glob", pattern, path };
    }
    case "WebFetch":
      return { _tag: "WebFetch", url: (call as { url: string }).url };
    case "WebSearch":
      return { _tag: "WebSearch", query: (call as { query: string }).query };
    case "Todo":
      return {
        _tag: "Todo",
        items: (call as Extract<RenderToolCall, { _tag: "Todo" }>).items.map((i) =>
          i.status === undefined
            ? { text: i.text, done: i.done }
            : { text: i.text, done: i.done, status: i.status }
        )
      };
    case "Mcp": {
      const { server, tool } = call as { server?: string; tool: string };
      return server === undefined ? { _tag: "Mcp", tool } : { _tag: "Mcp", server, tool };
    }
    case "Unknown":
      return { _tag: "Unknown", name: (call as { name: string }).name };
    default:
      return call as RenderToolCall;
  }
};

export const toRenderParts = (
  parts: ReadonlyArray<MessagePart | SessionMessagePart>
): ReadonlyArray<SessionMessagePart> =>
  parts.map((p) =>
    p.kind === "tool"
      ? {
          kind: "tool",
          id: p.id,
          call: sanitizeToolCall(p.call),
          ...(typeof p.isError === "boolean" ? { isError: p.isError } : {}),
          ...(typeof p.output === "string" ? { output: p.output } : {}),
          ...(p.diff !== undefined ? { diff: p.diff } : {})
        }
      : p
  );
