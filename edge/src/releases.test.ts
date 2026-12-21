import { expect, test } from "vitest";
import type { Env } from "./env";
import { releaseRoute } from "./releases";

function download(file: string, version: string | null, method = "GET") {
  const url = new URL(`https://zeron.sh/releases/${file}`);
  const env = {
    RELEASES: {
      get: async (key: string) => key === "latest.txt" && version !== null ? new Response(version) : null
    }
  } as unknown as Env;
  return releaseRoute(new Request(url, { method }), env, url);
}

test.each(["macos-arm64.dmg", "windows-x86_64-setup.exe", "windows-x86_64.zip", "linux-x86_64.tar.gz", "linux-aarch64.tar.gz"])(
  "latest %s follows the stable release pointer",
  async (file) => {
    for (const [method, version] of [["GET", "1.2.3"], ["HEAD", "1.2.4"]] as const) {
      const response = await download(`zeron-latest-${file}`, version + "\n", method);
      expect(response?.status).toBe(302);
      expect(response?.headers.get("location")).toBe(`/releases/zeron-${version}-${file}`);
      expect(response?.headers.get("cache-control")).toBe("no-store");
    }
  }
);

test.each([null, "", "1.0.0-beta.1", "../other"])("rejects an unavailable or invalid release pointer %j", async (version) => {
  expect((await download("zeron-latest-macos-arm64.dmg", version))?.status).toBe(503);
});

test.each(["zeron-1.2.3-macos-arm64.dmg", "zeron-latest-unknown.zip", "zeron-android-arm64.apk"])(
  "keeps direct object lookup for %s",
  async (file) => {
    expect((await download(file, "1.2.4"))?.status).toBe(404);
  }
);
