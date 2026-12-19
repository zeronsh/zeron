export interface TodoItem {
  readonly text: string;
  readonly done: boolean;
  readonly status?: "pending" | "inProgress" | "completed";
}

export type ToolCall =
  | { readonly _tag: "Exec"; readonly command: string; readonly background?: boolean }
  | { readonly _tag: "ReadFile"; readonly path: string }
  | { readonly _tag: "WriteFile"; readonly path: string; readonly content: string }
  | {
      readonly _tag: "EditFile";
      readonly path: string;
      readonly oldString: string;
      readonly newString: string;
      readonly replaceAll: boolean;
    }
  | {
      readonly _tag: "ApplyPatch";
      readonly changes: ReadonlyArray<{
        readonly path: string;
        readonly kind: "add" | "delete" | "update";
      }>;
    }
  | { readonly _tag: "Search"; readonly pattern: string; readonly path?: string }
  | { readonly _tag: "Glob"; readonly pattern: string; readonly path?: string }
  | { readonly _tag: "WebFetch"; readonly url: string; readonly prompt: string }
  | { readonly _tag: "WebSearch"; readonly query: string }
  | {
      readonly _tag: "Todo";
      readonly items: ReadonlyArray<TodoItem>;
    }
  | { readonly _tag: "Mcp"; readonly server?: string; readonly tool: string; readonly input: unknown }
  | { readonly _tag: "Unknown"; readonly name: string; readonly input: unknown };

export interface ToolPartDiff {
  readonly path: string;
  readonly oldText?: string;
  readonly newText: string;
}

export interface UserInputQuestion {
  readonly id: string;
  readonly header: string;
  readonly question: string;
  readonly options: ReadonlyArray<{ readonly label: string; readonly description?: string }>;
  readonly multiSelect?: boolean;
}

export interface UserInputAnswer {
  readonly questionId: string;
  readonly labels: ReadonlyArray<string>;
}

export type MessagePart =
  | { readonly kind: "image"; readonly id: string; readonly path: string; readonly name: string; readonly mimeType: string }
  | {
      readonly kind: "text";
      readonly id: string;
      readonly text: string;
    }
  | {
      readonly kind: "reasoning";
      readonly id: string;
      readonly text: string;
    }
  | {
      readonly kind: "tool";
      readonly id: string;
      readonly call: ToolCall;
      readonly isError?: boolean;
      readonly output?: string;
      readonly diff?: ToolPartDiff;
    }
  | {
      readonly kind: "input";
      readonly requestId: string;
      readonly questions: ReadonlyArray<UserInputQuestion>;
      readonly resolved?: boolean;
      readonly answers?: ReadonlyArray<UserInputAnswer>;
    }
  | {
      readonly kind: "error";
      readonly id: string;
      readonly message: string;
    };
