import { DESKTOP_BUILDS, RELEASES_URL } from "../data/releases.ts";
import { detectTarget, targetUrl } from "../lib/downloads.ts";

const target = detectTarget(navigator);
const url = targetUrl(target);
if (url) {
  const words =
    target.kind === "desktop"
      ? { os: target.build, label: DESKTOP_BUILDS[target.build].label, hint: DESKTOP_BUILDS[target.build].hint }
      : { os: "android", label: "Download for Android", hint: "arm64 APK" };
  for (const link of document.querySelectorAll<HTMLAnchorElement>("[data-download]")) {
    link.href = url;
    link.dataset.os = words.os;
    link.title = words.hint;
    link.setAttribute("aria-label", `${words.label} (${words.hint})`);
    const text = link.querySelector("[data-download-label]");
    if (text && link.dataset.download === "long") text.textContent = words.label;
  }
}

// The release lookup is informational. Downloads resolve independently at click time.
const badge = document.querySelector<HTMLElement>("[data-release-version]");
if (badge) {
  fetch(`${RELEASES_URL}latest.txt`, { credentials: "omit", cache: "no-store" })
    .then(async (response) => {
      if (!response.ok) return;
      const version = (await response.text()).trim();
      if (!/^\d+\.\d+\.\d+$/.test(version)) return;
      badge.textContent = version;
      const line = badge.closest<HTMLElement>(".version");
      if (line) line.hidden = false;
    })
    .catch(() => {});
}
