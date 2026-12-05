import { ANDROID_APK, DESKTOP_BUILDS, FALLBACK_VERSION, RELEASES_URL, type BuildId } from "../data/releases.ts";

export interface Client {
  userAgent?: string;
  platform?: string;
  maxTouchPoints?: number;
  userAgentData?: { platform?: string; mobile?: boolean };
}

export type Target =
  | { kind: "desktop"; build: BuildId }
  | { kind: "android" }
  | { kind: "table" };

export function detectTarget(client: Client): Target {
  const ua = client.userAgent ?? "";
  const platform = client.userAgentData?.platform || client.platform || "";
  if (/Android/i.test(ua) || /Android/i.test(platform)) return { kind: "android" };
  const mobile = /iPhone|iPad|iPod/i.test(ua) || client.userAgentData?.mobile === true || (/Mac/i.test(platform) && (client.maxTouchPoints ?? 0) > 1);
  if (mobile) return { kind: "table" };
  if (/Win/i.test(platform)) return { kind: "desktop", build: "windows" };
  if (/Mac/i.test(platform)) return { kind: "desktop", build: "macos" };
  if (/Linux/i.test(platform)) return { kind: "desktop", build: /aarch64|arm64/i.test(`${platform} ${ua}`) ? "linux-arm" : "linux" };
  return { kind: "table" };
}

export function buildUrl(version: string, build: BuildId): string {
  return `${RELEASES_URL}zeron-${version}-${DESKTOP_BUILDS[build].file}`;
}

export function targetUrl(target: Target, version: string): string | null {
  if (target.kind === "desktop") return buildUrl(version, target.build);
  return target.kind === "android" ? ANDROID_APK : null;
}

export function acceptVersion(text: string, floor: string = FALLBACK_VERSION): string | null {
  const version = text.trim();
  if (!/^\d+\.\d+\.\d+$/.test(version)) return null;
  const a = version.split(".").map(Number);
  const b = floor.split(".").map(Number);
  for (let i = 0; i < 3; i++) {
    if (a[i]! !== b[i]!) return a[i]! > b[i]! ? version : null;
  }
  return version;
}
