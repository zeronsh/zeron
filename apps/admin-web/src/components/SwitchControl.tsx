interface SwitchControlProps {
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
  "aria-label"?: string;
  id?: string;
  size?: "sm" | "md";
}

export function SwitchControl(props: SwitchControlProps) {
  return (
    <button
      id={props.id}
      type="button"
      role="switch"
      aria-checked={props.checked ? "true" : "false"}
      aria-label={props["aria-label"]}
      disabled={props.disabled}
      class={{
        "switch-btn": true,
        "switch-btn-sm": props.size === "sm",
        "is-checked": props.checked,
      }}
      onClick={() => props.onChange(!props.checked)}
    >
      <span class="switch-thumb" aria-hidden="true" />
    </button>
  );
}
