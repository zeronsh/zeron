import {
  Dialog,
  DialogBackdrop,
  DialogClose,
  DialogContent,
  DialogTitle,
} from "@ui-sdk/solid/dialog";
import { For } from "solid-js";
import { CloseIcon } from "../icons";

interface ShortcutsDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

interface ShortcutRow {
  label: string;
  keys: string[];
}

const GROUPS: { title: string; items: ShortcutRow[] }[] = [
  {
    title: "Navigation",
    items: [
      { label: "Open command menu", keys: ["⌘", "K"] },
      { label: "Focus search", keys: ["/"] },
      { label: "Refresh data", keys: ["r"] },
      { label: "Show keyboard shortcuts", keys: ["?"] },
      { label: "Close inspector or dialog", keys: ["esc"] },
    ],
  },
  {
    title: "Issue triage",
    items: [
      { label: "Next issue", keys: ["j"] },
      { label: "Previous issue", keys: ["k"] },
      { label: "Resolve or reopen selected", keys: ["e"] },
      { label: "Ignore or unignore selected", keys: ["i"] },
      { label: "Save operator notes", keys: ["⌘", "↵"] },
    ],
  },
];

export function ShortcutsDialog(props: ShortcutsDialogProps) {
  return (
    <Dialog open={props.open} onOpenChange={(next) => props.onOpenChange(next)}>
      <DialogBackdrop />
      <DialogContent class="shortcuts-dialog">
        <div class="shortcuts-header">
          <DialogTitle class="shortcuts-title">Keyboard shortcuts</DialogTitle>
          <DialogClose class="btn btn-icon btn-ghost" aria-label="Close">
            <CloseIcon size={14} />
          </DialogClose>
        </div>

        <div class="shortcuts-body">
          <For each={GROUPS}>
            {(group) => (
              <div class="shortcuts-group">
                <div class="shortcuts-group-title">{group.title}</div>
                <div class="shortcuts-list">
                  <For each={group.items}>
                    {(item) => (
                      <div class="shortcuts-row">
                        <span class="shortcuts-label">{item.label}</span>
                        <span class="shortcuts-keys">
                          <For each={item.keys}>
                            {(k) => <span class="kbd">{k}</span>}
                          </For>
                        </span>
                      </div>
                    )}
                  </For>
                </div>
              </div>
            )}
          </For>
        </div>
      </DialogContent>
    </Dialog>
  );
}
