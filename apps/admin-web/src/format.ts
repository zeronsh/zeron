const compactFmt = new Intl.NumberFormat("en-US");

export function formatCount(n: number): string {
  if (!Number.isFinite(n)) return "0";
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 10_000) return `${(n / 1_000).toFixed(1)}k`;
  return compactFmt.format(n);
}

export function formatExactCount(n: number): string {
  if (!Number.isFinite(n)) return "0";
  return compactFmt.format(n);
}

export function formatRelativeTime(ms: number | null | undefined, nowMs = Date.now()): string {
  if (!ms || !Number.isFinite(ms)) return "—";
  const diff = Math.max(0, nowMs - ms);
  const sec = Math.floor(diff / 1000);
  if (sec < 45) return `${sec}s`;
  const min = Math.floor(sec / 60);
  if (min < 60) return `${min}m`;
  const hr = Math.floor(min / 60);
  if (hr < 24) return `${hr}h`;
  const day = Math.floor(hr / 24);
  if (day < 30) return `${day}d`;
  const mo = Math.floor(day / 30);
  if (mo < 12) return `${mo}mo`;
  return `${Math.floor(day / 365)}y`;
}

export function formatUtcTimestamp(ms: number | null | undefined): string {
  if (!ms || !Number.isFinite(ms)) return "—";
  const d = new Date(ms);
  const pad = (v: number) => String(v).padStart(2, "0");
  return `${d.getUTCFullYear()}-${pad(d.getUTCMonth() + 1)}-${pad(d.getUTCDate())} ${pad(d.getUTCHours())}:${pad(d.getUTCMinutes())}:${pad(d.getUTCSeconds())} UTC`;
}

export function formatShortTimestamp(ms: number | null | undefined): string {
  if (!ms || !Number.isFinite(ms)) return "—";
  const d = new Date(ms);
  return d.toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  });
}

export function formatBucketLabel(ms: number, bucketMs: number): string {
  const d = new Date(ms);
  if (bucketMs < 24 * 60 * 60 * 1000) {
    return d.toLocaleString(undefined, {
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
      hour12: false,
    });
  }
  return d.toLocaleDateString(undefined, {
    month: "short",
    day: "numeric",
    year: "numeric",
  });
}

export interface StackFrame {
  index: number;
  raw: string;
  symbol: string | null;
  location: string | null;
  isApp: boolean;
}

const APP_PATTERNS = [
  /\bapps\/(zgx|zeron|admin-web|landing|card-web)\b/i,
  /\b(zgx|zeron|comet)[_:\/\\]/i,
  /\bui\/[^\s:]+\.luau\b/i,
  /\.luau(:\d+)?/i,
  /\bsrc\/(errors|crash|engine_commands|background|auth|main|lib|session|sync|chat)\b/i,
];

const RUNTIME_PATTERNS = [
  /^\s*\d*:\s*(std|core|alloc|tokio|futures|rustc|backtrace|__rust|__pthread|_pthread|libsystem|dyld|ntdll|kernel32|ucrtbase|gpui::|winit::|objc2|core_foundation|appkit)/i,
  /\b\/rustc\/[0-9a-f]+\//i,
  /\b\.cargo\/registry\/src\//i,
  /\bnode_modules\//i,
  /\b<unknown>\b/i,
];

function classifyFrame(text: string): boolean {
  if (APP_PATTERNS.some((re) => re.test(text))) return true;
  if (RUNTIME_PATTERNS.some((re) => re.test(text))) return false;
  return false;
}

/**
 * Parse Rust backtraces, Luau stack traces, and JS/generic stack traces into
 * structured frames so operators can toggle between app frames and full trace.
 */
export function parseStackTrace(stack: string | null | undefined): StackFrame[] {
  if (!stack) return [];
  const rawLines = stack.replace(/\r\n/g, "\n").split("\n");
  const frames: StackFrame[] = [];

  for (let i = 0; i < rawLines.length; i++) {
    const line = rawLines[i] ?? "";
    const trimmed = line.trim();
    if (!trimmed) continue;

    // Rust backtrace pair:
    //   "  12: zeron::crash::install::h81f2a..."
    //   "             at ./apps/zeron/src/crash.rs:42:9"
    const rustNum = /^(\d+):\s+(.+)$/.exec(trimmed);
    if (rustNum) {
      const symbol = rustNum[2]!.trim();
      let location: string | null = null;
      const nextTrimmed = (rawLines[i + 1] ?? "").trim();
      const atMatch = /^at\s+(.+)$/.exec(nextTrimmed);
      if (atMatch) {
        location = atMatch[1]!.trim();
        i++;
      }
      const combined = location ? `${symbol} at ${location}` : symbol;
      frames.push({
        index: frames.length,
        raw: location ? `${trimmed}\n    at ${location}` : trimmed,
        symbol,
        location,
        isApp: classifyFrame(combined),
      });
      continue;
    }

    // JS / Luau style: "at fnName (path/file.ts:12:4)" or "ui/foo.luau:42 function bar"
    const jsAt = /^at\s+(.+?)\s+\((.+)\)$/.exec(trimmed);
    if (jsAt) {
      const symbol = jsAt[1]!.trim();
      const location = jsAt[2]!.trim();
      frames.push({
        index: frames.length,
        raw: trimmed,
        symbol,
        location,
        isApp: classifyFrame(`${symbol} ${location}`),
      });
      continue;
    }

    const luauMatch = /^([^\s:]+\.luau:\d+)(?:\s+(?:function\s+)?(.+))?$/.exec(trimmed);
    if (luauMatch) {
      const location = luauMatch[1]!.trim();
      const symbol = luauMatch[2]?.trim() || "<anonymous>";
      frames.push({
        index: frames.length,
        raw: trimmed,
        symbol,
        location,
        isApp: true,
      });
      continue;
    }

    frames.push({
      index: frames.length,
      raw: trimmed,
      symbol: null,
      location: null,
      isApp: classifyFrame(trimmed),
    });
  }

  return frames;
}

export function copyText(text: string): Promise<boolean> {
  if (navigator.clipboard?.writeText) {
    return navigator.clipboard
      .writeText(text)
      .then(() => true)
      .catch(() => false);
  }
  return Promise.resolve(false);
}

export function isStagingOrLocalHost(): string | null {
  const host = window.location.hostname.toLowerCase();
  if (host.includes("staging")) return "staging";
  if (host === "localhost" || host.endsWith(".localhost") || host === "127.0.0.1") {
    return "local";
  }
  return null;
}

export function formatPlatformLabel(platform: string | null | undefined): string {
  if (!platform) return "unknown";
  switch (platform.toLowerCase()) {
    case "macos":
    case "darwin":
      return "macOS";
    case "windows":
    case "win32":
      return "Windows";
    case "linux":
      return "Linux";
    case "ios":
      return "iOS";
    case "android":
      return "Android";
    case "web":
      return "Web";
    default:
      return platform;
  }
}

export function formatSeverityLabel(severity: string): string {
  switch (severity.toLowerCase()) {
    case "fatal":
      return "Fatal";
    case "error":
      return "Error";
    case "warning":
      return "Warning";
    default:
      return severity;
  }
}

export function formatSourceLabel(source: string): string {
  switch (source.toLowerCase()) {
    case "desktop":
      return "Desktop";
    case "engine":
      return "Engine";
    case "cloud":
      return "Cloud";
    case "edge":
      return "Edge";
    case "cli":
      return "CLI";
    case "ios":
      return "iOS";
    case "android":
      return "Android";
    case "web":
      return "Web";
    case "other":
      return "Other";
    default:
      return source;
  }
}

export function formatKindLabel(kind: string): string {
  switch (kind.toLowerCase()) {
    case "panic":
      return "Panic";
    case "native_crash":
      return "Native crash";
    case "luau_error":
      return "Luau error";
    case "ui_error":
      return "UI error";
    case "engine_error":
      return "Engine error";
    case "mobile_crash":
      return "Mobile crash";
    case "worker_error":
      return "Worker error";
    case "unhandled_rejection":
      return "Unhandled rejection";
    case "http_error":
      return "HTTP error";
    case "other":
      return "Other";
    default:
      return kind.replace(/_/g, " ");
  }
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function formatAuthorName(author: { name: string | null; email: string }): string {
  if (author.name && author.name.trim()) return author.name.trim();
  const at = author.email.indexOf("@");
  return at > 0 ? author.email.slice(0, at) : author.email;
}

export function formatTokens(n: number | null | undefined): string {
  if (n === null || n === undefined || !Number.isFinite(n) || n <= 0) return "0";
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
  if (n >= 10_000) return `${(n / 1_000).toFixed(1)}k`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}k`;
  return compactFmt.format(Math.round(n));
}

export function formatUsd(usd: number | null | undefined): string {
  if (usd === null || usd === undefined || !Number.isFinite(usd) || usd <= 0) return "$0.00";
  if (usd < 0.005) return "<$0.01";
  if (usd < 100) return `$${usd.toFixed(2)}`;
  return `$${usd.toFixed(0)}`;
}

