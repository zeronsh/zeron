import { ANDROID_APK, DESKTOP_BUILDS, RELEASES_URL, type BuildId } from "../data/releases.ts";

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

export function buildUrl(build: BuildId): string {
  return `${RELEASES_URL}zeron-latest-${DESKTOP_BUILDS[build].file}`;
}

export function targetUrl(target: Target): string | null {
  if (target.kind === "desktop") return buildUrl(target.build);
  return target.kind === "android" ? ANDROID_APK : null;
}
