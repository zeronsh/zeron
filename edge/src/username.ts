const USERNAME_RE = /^[A-Za-z0-9][A-Za-z0-9_-]{2,19}$/;

export const foldUsername = (raw: unknown): string | undefined =>
  typeof raw === "string" && USERNAME_RE.test(raw) ? raw.toLowerCase() : undefined;

const RESERVED = new Set([
  "about", "account", "accounts", "admin", "administrator", "api", "app", "apps", "assets", "auth", "billing", "blob",
  "blog", "card", "cards", "careers", "chat", "chat2", "chats", "cli", "cloud", "comet", "community", "contact",
  "dashboard", "dev", "device", "devices", "diff", "docs", "download", "downloads", "edge", "email", "enterprise",
  "faq", "feedback", "health", "help", "home", "hello", "info", "install", "jobs", "legal", "login", "logout", "mail",
  "me", "members", "mod", "moderator", "news", "null", "official", "org", "orgs", "owner", "preview", "pricing",
  "privacy", "profile", "registry", "release", "releases", "root", "runner", "sales", "security", "session",
  "sessions", "settings", "signin", "signout", "signup", "snapshot", "staff", "staging", "stats", "status", "stripe",
  "support", "sysadmin", "system", "tail", "team", "terms", "test", "undefined", "user", "username", "usernames",
  "users", "vault", "webhook", "workos", "workspace", "www",
  "wing", "winglee", "wingleeio", "abuse", "postmaster", "hostmaster", "webmaster", "noreply", "trust", "safety",
  "verified", "plugins", "plugin", "templates", "template", "marketplace", "store", "bot", "bots",
  "aws", "meta", "amazon", "netflix", "nvidia", "slack", "discord", "linear", "notion", "vercel", "npm", "docker",
  "homebrew", "brew", "mozilla", "firefox", "chrome", "safari", "windows", "linux", "ubuntu", "android", "ios", "macos",
  "xcode", "vscode", "jetbrains", "cursor", "codex", "gemini", "copilot", "chatgpt", "gpt", "grok", "xai", "mistral",
  "ollama", "huggingface", "twitter", "x", "posthog", "sentry", "railway", "supabase", "paypal", "visa", "mastercard"
]);

const RESERVED_ANYWHERE = ["zeron", "anthropic", "openai", "github", "gitlab", "microsoft", "claude", "cloudflare"];

const RESERVED_PREFIX = ["google", "apple", "anthropic", "workos", "stripe", "admin", "official", "moderator", "verified", "sysadmin", "wingl"];

const RESERVED_PART = new Set(["admin", "support", "security", "staff", "official", "verified", "moderator", "team", "help", "zeron"]);

const RESERVED_SUFFIX = ["admin", "support", "official", "staff", "security", "verified"];

export const skeleton = (name: string): string =>
  name
    .toLowerCase()
    .replace(/[-_.\s]/g, "")
    .replace(/0/g, "o")
    .replace(/[1|!]/g, "l")
    .replace(/3/g, "e")
    .replace(/4/g, "a")
    .replace(/5/g, "s")
    .replace(/7/g, "t")
    .replace(/8/g, "b")
    .replace(/9/g, "g")
    .replace(/vv/g, "w")
    .replace(/rn/g, "m");

const readings = (name: string): string[] => {
  const s = skeleton(name);
  return [...new Set([s, s.replace(/l/g, "i"), s.replace(/m/g, "rn"), s.replace(/l/g, "i").replace(/m/g, "rn")])];
};

export const impersonatedWord = (name: string): string | undefined => {
  for (const r of readings(name)) {
    for (const word of RESERVED_ANYWHERE) if (r.includes(word)) return word;
  }
  return undefined;
};

export const isReservedUsername = (username: string): boolean =>
  readings(username).some(
    (r) =>
      RESERVED.has(r) ||
      RESERVED_ANYWHERE.some((w) => r.includes(w)) ||
      RESERVED_PREFIX.some((w) => r.startsWith(w)) ||
      RESERVED_SUFFIX.some((w) => r.length > w.length && r.endsWith(w))
  ) ||
  RESERVED.has(username.replace(/[-_]/g, "")) ||
  (/[-_]/.test(username) && username.split(/[-_]+/).some((part) => RESERVED_PART.has(skeleton(part))));
