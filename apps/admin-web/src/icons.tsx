import type { JSX } from "@solidjs/web";

interface IconProps {
  size?: number;
  class?: string;
}

function Svg(props: IconProps & { children: JSX.Element; viewBox?: string }) {
  return (
    <svg
      width={props.size ?? 14}
      height={props.size ?? 14}
      viewBox={props.viewBox ?? "0 0 16 16"}
      fill="none"
      stroke="currentColor"
      stroke-width="1.5"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
      class={props.class}
      style={{ display: "block", flex: "none" }}
    >
      {props.children}
    </svg>
  );
}

const ZERON_MARK_CELLS: readonly [number, number][] = [
  [0, 0], [1, 0], [2, 0], [4, 0],
  [0, 1], [1, 1], [3, 1], [4, 1],
  [0, 2], [2, 2], [3, 2], [4, 2],
];

export function ZeronMark(props: { height?: number; class?: string }) {
  const h = () => props.height ?? 13;
  const w = () => Math.round((h() * 49) / 29 * 10) / 10;
  return (
    <svg
      width={w()}
      height={h()}
      viewBox="0 0 49 29"
      fill="currentColor"
      aria-hidden="true"
      class={props.class}
      style={{ flex: "none", display: "block" }}
    >
      {ZERON_MARK_CELLS.map(([x, y]) => (
        <rect x={x * 10} y={y * 10} width="9" height="9" rx="2.7" />
      ))}
    </svg>
  );
}

export function SearchIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <circle cx="7.25" cy="7.25" r="4.75" />
      <path d="M10.75 10.75 13.75 13.75" />
    </Svg>
  );
}

export function RefreshIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M13 8a5 5 0 1 1-1.46-3.54L13 5.75" />
      <path d="M13 2.75v3h-3" />
    </Svg>
  );
}

export function CheckIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="m3.25 8.5 3 3 6.5-7" />
    </Svg>
  );
}

export function CloseIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="m4 4 8 8" />
      <path d="m12 4-8 8" />
    </Svg>
  );
}

export function ChevronDownIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="m4.5 6.25 3.5 3.5 3.5-3.5" />
    </Svg>
  );
}

export function ChevronLeftIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="m9.75 4.25-3.75 3.75 3.75 3.75" />
    </Svg>
  );
}

export function ChevronRightIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="m6.25 4.25 3.75 3.75-3.75 3.75" />
    </Svg>
  );
}

export function ChevronsUpDownIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="m5.25 6 2.75-2.75L10.75 6" />
      <path d="m5.25 10 2.75 2.75L10.75 10" />
    </Svg>
  );
}

export function CopyIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <rect x="5.5" y="5.5" width="8" height="8" rx="1.5" />
      <path d="M3.5 10.5H3a1.5 1.5 0 0 1-1.5-1.5V3A1.5 1.5 0 0 1 3 1.5h6A1.5 1.5 0 0 1 10.5 3v.5" />
    </Svg>
  );
}

export function MoreIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <circle cx="3.5" cy="8" r="1" fill="currentColor" stroke="none" />
      <circle cx="8" cy="8" r="1" fill="currentColor" stroke="none" />
      <circle cx="12.5" cy="8" r="1" fill="currentColor" stroke="none" />
    </Svg>
  );
}

export function TrashIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M2.5 4.5h11" />
      <path d="M6 4.5V3.25a.75.75 0 0 1 .75-.75h2.5a.75.75 0 0 1 .75.75V4.5" stroke-linecap="butt" />
      <path d="M4.25 4.5 4.9 12.5a1.25 1.25 0 0 0 1.25 1.15h3.7a1.25 1.25 0 0 0 1.25-1.15l.65-8" stroke-linecap="butt" />
    </Svg>
  );
}

export function LinkIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M6.67 8.67a3.33 3.33 0 0 0 5.03.36l2-2a3.33 3.33 0 0 0-4.71-4.71l-1.15 1.14" />
      <path d="M9.33 7.33a3.33 3.33 0 0 0-5.03-.36l-2 2a3.33 3.33 0 0 0 4.71 4.71l1.14-1.14" />
    </Svg>
  );
}

export function SlashCircleIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <circle cx="8" cy="8" r="5.5" />
      <path d="m4.25 4.25 7.5 7.5" stroke-linecap="butt" />
    </Svg>
  );
}

export function RotateCcwIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M3 8a5 5 0 1 0 1.46-3.54L3 5.75" />
      <path d="M3 2.75v3h3" />
    </Svg>
  );
}

export function FilterIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M2.5 3.75h11" />
      <path d="M4.5 8h7" />
      <path d="M6.5 12.25h3" />
    </Svg>
  );
}

export function LogOutIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M6.25 13.25h-2a1.5 1.5 0 0 1-1.5-1.5v-7.5a1.5 1.5 0 0 1 1.5-1.5h2" />
      <path d="M10.5 10.75 13.25 8 10.5 5.25" />
      <path d="M13 8H6.25" />
    </Svg>
  );
}

export function TerminalIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="m3.5 5.25 3 2.75-3 2.75" />
      <path d="M8.25 11h4.25" />
    </Svg>
  );
}

export function UserXIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <circle cx="6.5" cy="5.25" r="2.5" />
      <path d="M2 13.25c0-2.35 2-4 4.5-4 1.1 0 2.1.3 2.85.85" />
      <path d="M11 10l3 3M14 10l-3 3" />
    </Svg>
  );
}

export function AlertCircleIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <circle cx="8" cy="8" r="5.75" />
      <path d="M8 5v3.25" />
      <circle cx="8" cy="11" r="0.85" fill="currentColor" stroke="none" />
    </Svg>
  );
}

export function PanelLeftIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <rect x="2" y="2.5" width="12" height="11" rx="2" />
      <line x1="6" y1="2.5" x2="6" y2="13.5" stroke-linecap="butt" />
    </Svg>
  );
}

export function KeyboardIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <rect x="1.75" y="3.75" width="12.5" height="8.5" rx="1.75" />
      <path d="M4.5 6.5h.5M7.75 6.5h.5M11 6.5h.5M5.25 9.5h5.5" />
    </Svg>
  );
}

export function MenuIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M2.5 4.5h11" />
      <path d="M2.5 8h11" />
      <path d="M2.5 11.5h11" />
    </Svg>
  );
}

export function CheckCircleIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <circle cx="8" cy="8" r="5.75" />
      <path d="m5.5 8.15 1.75 1.75 3.35-3.65" />
    </Svg>
  );
}

export function FileTextIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M9.5 2H4.25A1.25 1.25 0 0 0 3 3.25v9.5A1.25 1.25 0 0 0 4.25 14h7.5A1.25 1.25 0 0 0 13 12.75V5.5L9.5 2Z" />
      <path d="M9.5 2v3.5H13" />
      <path d="M5.75 8.5h4.5M5.75 11h3" />
    </Svg>
  );
}

export function GlobeIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <circle cx="8" cy="8" r="5.75" />
      <path d="M2.5 8h11" />
      <path d="M8 2.25c1.6 1.55 2.4 3.55 2.4 5.75s-.8 4.2-2.4 5.75c-1.6-1.55-2.4-3.55-2.4-5.75S6.4 3.8 8 2.25Z" />
    </Svg>
  );
}

export function LockIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <rect x="3.25" y="7.25" width="9.5" height="6.5" rx="1.5" />
      <path d="M5.5 7.25V5.25a2.5 2.5 0 0 1 5 0v2" />
    </Svg>
  );
}

export function HistoryIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M2.75 8a5.25 5.25 0 1 0 1.4-3.55L2.75 5.75" />
      <path d="M2.75 2.75v3h3" />
      <path d="M8 5.25V8l2 1.25" />
    </Svg>
  );
}

export function ExternalLinkIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M9.5 2.75h3.75V6.5" />
      <path d="M13.25 2.75 7.5 8.5" />
      <path d="M11.75 9.25v2.75a1.25 1.25 0 0 1-1.25 1.25H4a1.25 1.25 0 0 1-1.25-1.25V5.5A1.25 1.25 0 0 1 4 4.25h2.75" />
    </Svg>
  );
}

export function MaximizeIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M9.75 2.75h3.5v3.5M6.25 13.25h-3.5v-3.5M13.25 2.75 9.25 6.75M2.75 13.25l4-4" />
    </Svg>
  );
}

export function MinimizeIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M9.25 6.75V3.25m0 3.5h3.5M6.75 9.25v3.5m0-3.5h-3.5M9.25 6.75l4-4M6.75 9.25l-4 4" />
    </Svg>
  );
}

export function UserIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <circle cx="8" cy="5.5" r="2.5" />
      <path d="M3.25 13.25a4.75 4.75 0 0 1 9.5 0" />
    </Svg>
  );
}

export function SunIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <circle cx="8" cy="8" r="2.75" />
      <path d="M8 2v1.25M8 12.75V14M2 8h1.25M12.75 8H14M3.76 3.76l.88.88M11.36 11.36l.88.88M12.24 3.76l-.88.88M4.64 11.36l-.88.88" />
    </Svg>
  );
}

export function MoonIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M12.75 9.85A5.25 5.25 0 0 1 6.15 3.25a5.25 5.25 0 1 0 6.6 6.6Z" />
    </Svg>
  );
}

export function GitPullRequestIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <circle cx="4.5" cy="3.75" r="1.75" />
      <circle cx="4.5" cy="12.25" r="1.75" />
      <circle cx="11.5" cy="12.25" r="1.75" />
      <path d="M4.5 5.5v5" />
      <path d="M8.5 3.75h1.5a1.5 1.5 0 0 1 1.5 1.5v5.25" />
      <path d="m9.5 2.25-1.5 1.5 1.5 1.5" />
    </Svg>
  );
}

export function SettingsIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <circle cx="8" cy="8" r="2.25" />
      <path d="M8 2.25v1.3M8 12.45v1.3M2.25 8h1.3M12.45 8h1.3M3.93 3.93l.92.92M11.15 11.15l.92.92M12.07 3.93l-.92.92M4.85 11.15l-.92.92" />
    </Svg>
  );
}

export function SparklesIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M8 2.25 9.35 6.65 13.75 8 9.35 9.35 8 13.75 6.65 9.35 2.25 8 6.65 6.65 8 2.25Z" />
    </Svg>
  );
}

export function GitHubIcon(props: IconProps) {
  return (
    <svg
      width={props.size ?? 14}
      height={props.size ?? 14}
      viewBox="0 0 16 16"
      fill="currentColor"
      aria-hidden="true"
      class={props.class}
      style={{ display: "block", flex: "none" }}
    >
      <path
        fill-rule="evenodd"
        clip-rule="evenodd"
        d="M8 1.5a6.5 6.5 0 0 0-2.05 12.67c.32.06.44-.14.44-.31v-1.1c-1.81.39-2.19-.87-2.19-.87-.3-.75-.72-.95-.72-.95-.59-.4.04-.4.04-.4.65.05 1 .67 1 .67.58 1 1.53.71 1.9.54.06-.42.23-.71.41-.87-1.45-.16-2.97-.72-2.97-3.22 0-.71.26-1.29.67-1.75-.07-.16-.29-.83.06-1.72 0 0 .55-.18 1.8.67a6.25 6.25 0 0 1 3.26 0c1.25-.85 1.8-.67 1.8-.67.35.89.13 1.56.06 1.72.42.46.67 1.04.67 1.75 0 2.5-1.52 3.06-2.98 3.22.24.2.44.6.44 1.21v1.8c0 .17.12.37.45.31A6.5 6.5 0 0 0 8 1.5Z"
      />
    </svg>
  );
}

export function CpuIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <rect x="4.25" y="4.25" width="7.5" height="7.5" rx="1.25" />
      <rect x="6.5" y="6.5" width="3" height="3" rx="0.5" />
      <path d="M6.25 2v2.25M9.75 2v2.25M6.25 11.75V14M9.75 11.75V14M2 6.25h2.25M2 9.75h2.25M11.75 6.25H14M11.75 9.75H14" />
    </Svg>
  );
}

export function MessageSquareIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M13.25 9.75a1.5 1.5 0 0 1-1.5 1.5H5.75L3 13.75V4.25a1.5 1.5 0 0 1 1.5-1.5h7.25a1.5 1.5 0 0 1 1.5 1.5v5.5Z" />
    </Svg>
  );
}

export function PlayIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M4.75 3.25 12.25 8l-7.5 4.75V3.25Z" />
    </Svg>
  );
}

export function StopIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <rect x="4" y="4" width="8" height="8" rx="1.25" />
    </Svg>
  );
}

export function ShieldIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M8 2.25 12.75 4.2v3.55c0 2.95-2 5.05-4.75 6-2.75-.95-4.75-3.05-4.75-6V4.2L8 2.25Z" />
    </Svg>
  );
}

export function SendIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M13.5 2.5 7.25 8.75" />
      <path d="M13.5 2.5 9.75 13.5 7.25 8.75 2.5 6.25 13.5 2.5Z" />
    </Svg>
  );
}

export function PlusIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M8 3.25v9.5M3.25 8h9.5" />
    </Svg>
  );
}

export function UploadIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M8 10.5V3.25" />
      <path d="m5 6 3-3 3 3" />
      <path d="M2.75 11.25v1a1.25 1.25 0 0 0 1.25 1.25h8a1.25 1.25 0 0 0 1.25-1.25v-1" />
    </Svg>
  );
}

export function KeyIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <circle cx="5.5" cy="8.5" r="2.75" />
      <path d="M8.25 8.5h5.25M11.25 8.5v2M13.5 8.5v1.5" />
    </Svg>
  );
}

export function UsersIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <circle cx="6.25" cy="5.5" r="2.25" />
      <path d="M2.25 13a4 4 0 0 1 8 0" />
      <circle cx="11.25" cy="6.25" r="1.75" />
      <path d="M10.75 13h3a3 3 0 0 0-2.5-2.95" />
    </Svg>
  );
}

export function TrophyIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M5 2.75h6v3.75a3 3 0 0 1-6 0V2.75Z" />
      <path d="M5 4H3a1.75 1.75 0 0 0 1.75 2.75H5M11 4h2a1.75 1.75 0 0 1-1.75 2.75H11" />
      <path d="M8 9.5v3.25M5.5 13.25h5" />
    </Svg>
  );
}

export function FlameIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="M8.25 2.25c.75 2.15-.6 3.55-.6 3.55s1.15.2 1.8 1.25c1.1 1.75.4 4.2-1.45 5.2-2.05 1.1-4.55-.3-4.65-2.75-.08-1.95 1.2-3.4 2.2-4.45.85-.9 1.9-1.7 2.7-2.8Z" />
      <path d="M7.8 9.5c-.6.45-.9 1.25-.45 1.85.55.7 1.8.45 2.05-.45.25-.85-.4-1.55-.9-2.1-.15.35-.45.55-.7.7Z" />
    </Svg>
  );
}

export function StarIcon(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class}>
      <path d="m8 2.25 1.75 3.6 3.95.55-2.85 2.8.65 3.95L8 11.25l-3.5 1.9.65-3.95L2.3 6.4l3.95-.55L8 2.25Z" />
    </Svg>
  );
}


