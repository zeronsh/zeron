import {
  SegmentedControl,
  SegmentedControlIndicator,
  SegmentedControlItem,
} from "@ui-sdk/solid/segmented-control";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectItemIndicator,
  SelectTrigger,
  SelectValue,
} from "@ui-sdk/solid/select";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  onSettled,
  Show,
} from "solid-js";
import {
  cancelPrReviewRun,
  fetchAdminSettings,
  fetchPrReviewRun,
  fetchPullRequestDetail,
  fetchPullRequestFiles,
  postPrCommentApi,
  submitPrGithubReviewApi,
  triggerPrReviewApi,
} from "../api";
import { SwitchControl } from "../components/SwitchControl";
import { formatRelativeTime, formatUtcTimestamp } from "../format";
import {
  CheckCircleIcon,
  CheckIcon,
  ChevronDownIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  CopyIcon,
  CpuIcon,
  ExternalLinkIcon,
  GitHubIcon,
  MenuIcon,
  MessageSquareIcon,
  PlayIcon,
  PlusIcon,
  RefreshIcon,
  SendIcon,
  SparklesIcon,
  StopIcon,
  TerminalIcon,
} from "../icons";
import type {
  BoatMachineClass,
  PrFileSummary,
  PrReviewRun,
  PullRequestDetailResponse,
  ReviewDepth,
  ReviewFinding,
  ReviewModelOption,
} from "../types";
import { gradeToneClass } from "./PullRequestsPage";
import { FALLBACK_REVIEW_MODELS } from "./SettingsPage";

interface PullRequestDetailViewProps {
  owner: string;
  repo: string;
  prNumber: number;
  onBack: () => void;
  onOpenChatGptSettings: () => void;
  onOpenGithubSettings: () => void;
  onOpenMobileNav: () => void;
  onNotify: (kind: "default" | "success" | "error", title: string, description?: string) => void;
}

type DetailTab = "reviews" | "diff" | "conversation";

interface ParsedDiffLine {
  kind: "hunk" | "add" | "del" | "ctx";
  text: string;
  oldLine: number | null;
  newLine: number | null;
}

function parsePatchLines(patch: string | undefined): ParsedDiffLine[] {
  if (!patch) return [];
  const raw = patch.split("\n");
  const out: ParsedDiffLine[] = [];
  let oldNum = 0;
  let newNum = 0;
  for (const line of raw) {
    const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line);
    if (hunk) {
      oldNum = Number(hunk[1]);
      newNum = Number(hunk[2]);
      out.push({ kind: "hunk", text: line, oldLine: null, newLine: null });
      continue;
    }
    if (line.startsWith("+") && !line.startsWith("+++")) {
      out.push({ kind: "add", text: line, oldLine: null, newLine: newNum++ });
    } else if (line.startsWith("-") && !line.startsWith("---")) {
      out.push({ kind: "del", text: line, oldLine: oldNum++, newLine: null });
    } else {
      out.push({ kind: "ctx", text: line, oldLine: oldNum++, newLine: newNum++ });
    }
  }
  return out;
}

function formatStepDelta(ts: number, baseTs: number): string {
  const diffSec = Math.max(0, (ts - baseTs) / 1000);
  if (diffSec < 60) return `+${diffSec.toFixed(1)}s`;
  const mins = Math.floor(diffSec / 60);
  const secs = Math.floor(diffSec % 60);
  return `+${mins}m${secs.toString().padStart(2, "0")}s`;
}

const SEVERITY_ORDER: Record<string, number> = { P0: 0, P1: 1, P2: 2, style: 3 };

const BOAT_MACHINE_OPTIONS: { value: BoatMachineClass; label: string }[] = [
  { value: "small", label: "Small" },
  { value: "default", label: "Default" },
  { value: "large", label: "Large" },
];

const PUBLISH_EVENT_OPTIONS: {
  value: "COMMENT" | "REQUEST_CHANGES" | "APPROVE";
  label: string;
}[] = [
  { value: "COMMENT", label: "Comment review" },
  { value: "REQUEST_CHANGES", label: "Request changes" },
  { value: "APPROVE", label: "Approve PR" },
];

export function PullRequestDetailView(props: PullRequestDetailViewProps) {
  const [detail, setDetail] = createSignal<PullRequestDetailResponse | null>(null);
  const [loading, setLoading] = createSignal(true);
  const [syncing, setSyncing] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [tab, setTab] = createSignal<DetailTab>("reviews");

  // Lazy Diff state (fetched only when Diff tab is opened or jumped to)
  const [diffFiles, setDiffFiles] = createSignal<PrFileSummary[]>([]);
  const [filesLoaded, setFilesLoaded] = createSignal(false);
  const [filesLoading, setFilesLoading] = createSignal(false);
  const [filesError, setFilesError] = createSignal<string | null>(null);

  // Review launch controls
  const [reviewMode, setReviewMode] = createSignal<ReviewDepth>("full");
  const [modelCatalog, setModelCatalog] = createSignal<ReviewModelOption[]>([
    ...FALLBACK_REVIEW_MODELS,
  ]);
  const [selectedModel, setSelectedModel] = createSignal<string>(
    FALLBACK_REVIEW_MODELS[0]?.id ?? "gpt-6.2-sol",
  );
  const [reviewFocus, setReviewFocus] = createSignal("");
  const [useBoatVm, setUseBoatVm] = createSignal(true);
  const [boatMachine, setBoatMachine] = createSignal<BoatMachineClass>("default");
  const [launching, setLaunching] = createSignal(false);
  const [selectedReviewId, setSelectedReviewId] = createSignal<string | null>(null);
  const [showDropped, setShowDropped] = createSignal(false);
  const [showSteps, setShowSteps] = createSignal(true);

  // VM log UX state (expand/collapse + copy feedback)
  const [expandedLogs, setExpandedLogs] = createSignal<Record<number, boolean>>({});
  const [copiedLogIdx, setCopiedLogIdx] = createSignal<number | null>(null);

  onSettled(() => {
    fetchAdminSettings()
      .then((res) => {
        if (res.models && res.models.length > 0) {
          setModelCatalog(res.models);
        }
        const catalogIds = (res.models ?? FALLBACK_REVIEW_MODELS).map((m) => m.id);
        if (res.settings.defaultModel && catalogIds.includes(res.settings.defaultModel)) {
          setSelectedModel(res.settings.defaultModel);
        }
        setReviewMode(res.settings.reviewDepth);
        setUseBoatVm(res.settings.enableBoatVm);
        setBoatMachine(res.settings.boatMachine);
      })
      .catch(() => {
        // Non-fatal: defaults already initialized
      });
  });

  const modelOptions = createMemo(() =>
    modelCatalog().map((m) => ({ value: m.id, label: m.label })),
  );

  // Publish review / inline comment controls
  const [postAs, setPostAs] = createSignal<"auto" | "user" | "bot">("auto");
  const [publishEvent, setPublishEvent] = createSignal<"COMMENT" | "REQUEST_CHANGES" | "APPROVE">(
    "COMMENT",
  );
  const [publishingReview, setPublishingReview] = createSignal(false);
  const [postingFindingId, setPostingFindingId] = createSignal<string | null>(null);

  // Diff viewer + inline line composer
  const [activeFile, setActiveFile] = createSignal<string | null>(null);
  const [inlineDraft, setInlineDraft] = createSignal<{
    path: string;
    line: number;
    side: "LEFT" | "RIGHT";
    body: string;
  } | null>(null);
  const [postingInline, setPostingInline] = createSignal(false);

  // Conversation composer
  const [commentBody, setCommentBody] = createSignal("");
  const [postingComment, setPostingComment] = createSignal(false);

  const loadDiffFiles = async (force = false) => {
    if (!force && (filesLoaded() || filesLoading())) return;
    setFilesLoading(true);
    setFilesError(null);
    try {
      const files = await fetchPullRequestFiles(props.owner, props.repo, props.prNumber);
      setDiffFiles(files);
      setFilesLoaded(true);
      if (files.length > 0 && !activeFile()) {
        setActiveFile(files[0]!.filename);
      }
    } catch (err) {
      setFilesError(err instanceof Error ? err.message : String(err));
    } finally {
      setFilesLoading(false);
    }
  };

  const loadDetail = async (refresh = false) => {
    if (refresh) setSyncing(true);
    else setLoading(true);
    setError(null);
    try {
      const wantFilesNow = refresh && (tab() === "diff" || filesLoaded());
      const res = await fetchPullRequestDetail(props.owner, props.repo, props.prNumber, {
        refresh,
        files: wantFilesNow,
      });
      setDetail(res);
      if (res.reviews.length > 0 && !selectedReviewId()) {
        setSelectedReviewId(res.reviews[0]!.id);
      }
      if (wantFilesNow) {
        setDiffFiles(res.files);
        setFilesLoaded(true);
        if (res.files.length > 0 && !activeFile()) {
          setActiveFile(res.files[0]!.filename);
        }
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
      setSyncing(false);
    }
  };

  createEffect(
    () => `${props.owner}/${props.repo}#${props.prNumber}`,
    () => {
      setSelectedReviewId(null);
      setActiveFile(null);
      setInlineDraft(null);
      setDiffFiles([]);
      setFilesLoaded(false);
      setFilesError(null);
      setExpandedLogs({});
      void loadDetail(false);
    },
  );

  // Lazily fetch diff files only when the user opens the Diff tab
  createEffect(
    () => ({ t: tab(), loaded: filesLoaded(), prKey: `${props.owner}/${props.repo}#${props.prNumber}` }),
    ({ t, loaded }) => {
      if (t === "diff" && !loaded) {
        void loadDiffFiles(false);
      }
    },
  );

  const activeReview = createMemo<PrReviewRun | null>(() => {
    const d = detail();
    if (!d || d.reviews.length === 0) return null;
    const id = selectedReviewId();
    return (id ? d.reviews.find((r) => r.id === id) : null) ?? d.reviews[0] ?? null;
  });

  // Poll the Durable Object live while the active review is queued or running
  createEffect(
    () => {
      const r = activeReview();
      return r && (r.status === "queued" || r.status === "running") ? r.id : null;
    },
    (runningId) => {
      if (!runningId) return;
      let stopped = false;
      const poll = async () => {
        if (stopped) return;
        try {
          const latest = await fetchPrReviewRun(
            props.owner,
            props.repo,
            props.prNumber,
            runningId,
          );
          setDetail((prev) => {
            if (!prev) return prev;
            const idx = prev.reviews.findIndex((r) => r.id === latest.id);
            const nextReviews =
              idx >= 0
                ? prev.reviews.map((r) => (r.id === latest.id ? latest : r))
                : [latest, ...prev.reviews];
            return {
              ...prev,
              pr:
                latest.status === "completed" && latest.grade
                  ? {
                      ...prev.pr,
                      latestReviewId: latest.id,
                      latestGrade: latest.grade,
                      latestScore: latest.score,
                    }
                  : prev.pr,
              reviews: nextReviews,
            };
          });
          if (latest.status === "queued" || latest.status === "running") {
            timer = setTimeout(() => void poll(), 2500);
          } else if (latest.status === "completed") {
            props.onNotify(
              "success",
              `Review complete · ${latest.grade ?? "Done"}`,
              latest.score !== null ? `Score ${latest.score.toFixed(1)} / 5.0` : undefined,
            );
          } else if (latest.status === "failed") {
            props.onNotify("error", "PR review failed", latest.errorMessage ?? undefined);
          }
        } catch {
          if (!stopped) timer = setTimeout(() => void poll(), 4000);
        }
      };
      let timer: ReturnType<typeof setTimeout> | undefined = setTimeout(() => void poll(), 2000);
      onCleanup(() => {
        stopped = true;
        if (timer) clearTimeout(timer);
      });
    },
  );

  const sortedFindings = createMemo<ReviewFinding[]>(() => {
    const r = activeReview();
    if (!r) return [];
    return [...r.findings].sort(
      (a, b) => (SEVERITY_ORDER[a.severity] ?? 9) - (SEVERITY_ORDER[b.severity] ?? 9),
    );
  });

  const currentFileSummary = createMemo<PrFileSummary | null>(() => {
    const files = diffFiles();
    if (files.length === 0) return null;
    const target = activeFile();
    return files.find((f) => f.filename === target) ?? files[0] ?? null;
  });

  const parsedDiffLines = createMemo(() => parsePatchLines(currentFileSummary()?.patch));

  const ghConn = () => detail()?.connections?.github;
  const chatgptConn = () => detail()?.connections?.chatgpt;
  const llmReady = () =>
    Boolean(chatgptConn()?.connected || chatgptConn()?.openaiApiKey.configured);

  const effectiveIdentityLabel = () => {
    if (postAs() === "bot") return "zeronsh[bot]";
    if (ghConn()?.connected && ghConn()?.login) return `@${ghConn()!.login}`;
    return "zeronsh[bot]";
  };

  const toggleExpandLog = (idx: number) => {
    setExpandedLogs((prev) => ({ ...prev, [idx]: !prev[idx] }));
  };

  const handleCopyLog = (idx: number, text: string) => {
    if (typeof navigator !== "undefined" && navigator.clipboard) {
      void navigator.clipboard.writeText(text).then(() => {
        setCopiedLogIdx(idx);
        setTimeout(() => {
          setCopiedLogIdx((cur) => (cur === idx ? null : cur));
        }, 1600);
      });
    }
  };

  const handleLaunchReview = async () => {
    setLaunching(true);
    try {
      const run = await triggerPrReviewApi(props.owner, props.repo, props.prNumber, {
        mode: reviewMode(),
        model: selectedModel(),
        focus: reviewFocus().trim() || undefined,
        useBoatVm: useBoatVm(),
        boatMachine: boatMachine(),
      });
      setDetail((prev) => (prev ? { ...prev, reviews: [run, ...prev.reviews] } : prev));
      setSelectedReviewId(run.id);
      setExpandedLogs({});
      setTab("reviews");
      props.onNotify(
        "success",
        "AI review started",
        useBoatVm()
          ? "Durable Object agent running (Boat.dev VM available on demand)."
          : "Durable Object agent running (static repo tools only).",
      );
    } catch (err) {
      props.onNotify(
        "error",
        "Could not start review",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setLaunching(false);
    }
  };

  const handleCancelRun = async (reviewId: string) => {
    try {
      await cancelPrReviewRun(props.owner, props.repo, props.prNumber, reviewId);
      props.onNotify("default", "Cancellation requested");
      void loadDetail(false);
    } catch (err) {
      props.onNotify(
        "error",
        "Cancel failed",
        err instanceof Error ? err.message : String(err),
      );
    }
  };

  const handlePostFindingInline = async (finding: ReviewFinding) => {
    setPostingFindingId(finding.id);
    try {
      const bodyLines = [
        `**[${finding.severity}] ${finding.title}** (\`${finding.category}\`${finding.verified ? ", verified" : ""})`,
        "",
        finding.impact,
        "",
        `**Scenario:** ${finding.scenario}`,
        `**Fix:** ${finding.fix}`,
      ];
      if (finding.suggestion) {
        bodyLines.push("", "```suggestion", finding.suggestion, "```");
      }
      const res = await postPrCommentApi(props.owner, props.repo, props.prNumber, {
        body: bodyLines.join("\n"),
        path: finding.path,
        line: finding.line,
        side: "RIGHT",
        postAs: postAs(),
      });
      setDetail((prev) =>
        prev ? { ...prev, comments: [...prev.comments, res.comment] } : prev,
      );
      props.onNotify("success", `Inline comment posted as ${res.postedAs}`);
    } catch (err) {
      props.onNotify(
        "error",
        "Could not post inline comment",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setPostingFindingId(null);
    }
  };

  const handlePublishReviewToGitHub = async () => {
    const r = activeReview();
    if (!r) return;
    setPublishingReview(true);
    try {
      const res = await submitPrGithubReviewApi(props.owner, props.repo, props.prNumber, {
        event: publishEvent(),
        reviewId: r.id,
        postAs: postAs(),
      });
      props.onNotify(
        "success",
        `Review published as ${res.postedAs}`,
        res.fallbackWithoutInline
          ? "Posted as summary review (some lines were outside diff hunks)."
          : undefined,
      );
      void loadDetail(false);
    } catch (err) {
      props.onNotify(
        "error",
        "Failed to publish review",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setPublishingReview(false);
    }
  };

  const handlePostInlineDiffComment = async (e: Event) => {
    e.preventDefault();
    const draft = inlineDraft();
    if (!draft || !draft.body.trim()) return;
    setPostingInline(true);
    try {
      const res = await postPrCommentApi(props.owner, props.repo, props.prNumber, {
        body: draft.body.trim(),
        path: draft.path,
        line: draft.line,
        side: draft.side,
        postAs: postAs(),
      });
      setDetail((prev) =>
        prev ? { ...prev, comments: [...prev.comments, res.comment] } : prev,
      );
      setInlineDraft(null);
      props.onNotify("success", `Inline comment posted as ${res.postedAs}`);
    } catch (err) {
      props.onNotify(
        "error",
        "Could not post inline comment",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setPostingInline(false);
    }
  };

  const handlePostConversationComment = async (
    mode: "comment" | "APPROVE" | "REQUEST_CHANGES",
  ) => {
    const body = commentBody().trim();
    if (mode === "comment" && !body) return;
    setPostingComment(true);
    try {
      if (mode === "comment") {
        const res = await postPrCommentApi(props.owner, props.repo, props.prNumber, {
          body,
          postAs: postAs(),
        });
        setDetail((prev) =>
          prev ? { ...prev, comments: [...prev.comments, res.comment] } : prev,
        );
        setCommentBody("");
        props.onNotify("success", `Comment posted as ${res.postedAs}`);
      } else {
        const res = await submitPrGithubReviewApi(props.owner, props.repo, props.prNumber, {
          event: mode,
          body: body || undefined,
          postAs: postAs(),
        });
        setCommentBody("");
        props.onNotify(
          "success",
          `${mode === "APPROVE" ? "Approved" : "Requested changes"} as ${res.postedAs}`,
        );
        void loadDetail(true);
      }
    } catch (err) {
      props.onNotify(
        "error",
        "GitHub action failed",
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setPostingComment(false);
    }
  };

  const jumpToDiffFile = (path: string) => {
    setActiveFile(path);
    setTab("diff");
    if (!filesLoaded() && !filesLoading()) {
      void loadDiffFiles(false);
    }
  };

  return (
    <div class="page-view pr-detail-view">
      {/* Compact 52px Breadcrumb Header */}
      <header class="page-header">
        <div class="page-header-left">
          <button
            type="button"
            class="btn btn-ghost btn-icon mobile-nav-btn"
            aria-label="Open navigation"
            onClick={() => props.onOpenMobileNav()}
          >
            <MenuIcon size={15} />
          </button>

          <button type="button" class="btn btn-ghost btn-xs" onClick={() => props.onBack()}>
            <ChevronLeftIcon size={13} />
            <span>Pull Requests</span>
          </button>

          <span class="page-crumb-sep" aria-hidden="true">/</span>
          <span class="page-crumb-sub mono">
            {props.owner}/{props.repo}#{props.prNumber}
          </span>
        </div>

        <div class="page-header-right">
          <Show when={detail()?.pr.htmlUrl}>
            {(url) => (
              <a
                href={url()}
                target="_blank"
                rel="noopener noreferrer"
                class="btn btn-ghost btn-xs"
              >
                <GitHubIcon size={13} />
                <span>Open on GitHub</span>
                <ExternalLinkIcon size={11} />
              </a>
            )}
          </Show>

          <button
            type="button"
            class="btn btn-xs"
            disabled={syncing()}
            onClick={() => void loadDetail(true)}
          >
            <RefreshIcon size={12} class={syncing() ? "spin" : undefined} />
            <span>{syncing() ? "Syncing…" : "Sync"}</span>
          </button>
        </div>
      </header>

      <Show
        when={!loading() && detail()}
        fallback={
          <div class="empty-state-block">
            <Show
              when={error()}
              fallback={
                <div class="pr-loading-state">
                  <RefreshIcon size={14} class="spin" />
                  <span>Loading pull request…</span>
                </div>
              }
            >
              {(err) => <div class="inline-alert inline-alert-danger">{err()}</div>}
            </Show>
          </div>
        }
      >
        {(d) => (
          <>
            {/* Editorial PR Hero + Underline Workbench Tabs */}
            <div class="pr-hero-band">
              <div class="pr-hero-top">
                <div class="pr-hero-title-wrap">
                  <span
                    class={`pr-state-pill pr-state-pill-${d().pr.draft ? "draft" : d().pr.state}`}
                  >
                    {d().pr.draft ? "Draft" : d().pr.state}
                  </span>
                  <h2 class="pr-hero-title">{d().pr.title}</h2>
                </div>

                <Show when={d().pr.latestGrade}>
                  {(grade) => (
                    <span class={`grade-pill grade-pill-lg ${gradeToneClass(grade())}`}>
                      <strong>{grade()}</strong>
                      <Show when={d().pr.latestScore !== null}>
                        <span class="tabular">{d().pr.latestScore!.toFixed(1)} / 5</span>
                      </Show>
                    </span>
                  )}
                </Show>
              </div>

              <div class="pr-hero-meta">
                <span class="pr-meta-author">
                  <Show when={d().pr.authorAvatar}>
                    {(src) => <img src={src()} alt="" class="pr-mini-avatar" />}
                  </Show>
                  <span>@{d().pr.authorLogin}</span>
                </span>
                <span class="pr-meta-sep">·</span>
                <span class="pr-branch-chip mono">
                  {d().pr.baseRef} ← {d().pr.headRef}
                </span>
                <span class="pr-meta-sep">·</span>
                <span class="mono tabular">
                  <span class="diff-add">+{d().pr.additions}</span>{" "}
                  <span class="diff-del">-{d().pr.deletions}</span>{" "}
                  <span class="pr-meta-files">({d().pr.changedFiles} files)</span>
                </span>
                <span class="pr-meta-sep">·</span>
                <span title={formatUtcTimestamp(d().pr.updatedAt)}>
                  updated {formatRelativeTime(d().pr.updatedAt)}
                </span>
              </div>

              {/* Clean Underline Workbench Tab Bar */}
              <div class="pr-tab-strip" role="tablist" aria-label="Pull request views">
                <div class="pr-tab-list">
                  <button
                    type="button"
                    role="tab"
                    aria-selected={tab() === "reviews" ? "true" : "false"}
                    class={{ "pr-tab-btn": true, active: tab() === "reviews" }}
                    onClick={() => setTab("reviews")}
                  >
                    <span>AI Reviews</span>
                    <span class="pr-tab-count tabular">{d().reviews.length}</span>
                  </button>

                  <button
                    type="button"
                    role="tab"
                    aria-selected={tab() === "diff" ? "true" : "false"}
                    class={{ "pr-tab-btn": true, active: tab() === "diff" }}
                    onClick={() => setTab("diff")}
                  >
                    <span>Diff</span>
                    <span class="pr-tab-count tabular">
                      {filesLoaded() ? diffFiles().length : d().pr.changedFiles}
                    </span>
                  </button>

                  <button
                    type="button"
                    role="tab"
                    aria-selected={tab() === "conversation" ? "true" : "false"}
                    class={{ "pr-tab-btn": true, active: tab() === "conversation" }}
                    onClick={() => setTab("conversation")}
                  >
                    <span>Conversation</span>
                    <span class="pr-tab-count tabular">{d().comments.length}</span>
                  </button>
                </div>

                <div class="pr-identity-pill">
                  <Show
                    when={ghConn()?.connected}
                    fallback={
                      <button
                        type="button"
                        class="btn btn-ghost btn-xs"
                        onClick={() => props.onOpenGithubSettings()}
                      >
                        <GitHubIcon size={12} />
                        <span>Connect GitHub to comment as yourself</span>
                      </button>
                    }
                  >
                    <span class="identity-label">Post as</span>
                    <button
                      type="button"
                      class={{
                        "preset-pill": true,
                        active: postAs() !== "bot",
                      }}
                      onClick={() => setPostAs("user")}
                    >
                      @{ghConn()!.login}
                    </button>
                    <button
                      type="button"
                      class={{
                        "preset-pill": true,
                        active: postAs() === "bot",
                      }}
                      onClick={() => setPostAs("bot")}
                    >
                      zeronsh[bot]
                    </button>
                  </Show>
                </div>
              </div>
            </div>

            {/* TAB 1: AI REVIEWS */}
            <Show when={tab() === "reviews"}>
              <div class="pr-tab-scroll">
                <div class="pr-workbench">
                  {/* Missing ChatGPT warning */}
                  <Show when={!llmReady()}>
                    <div class="inline-alert inline-alert-warning row-between">
                      <span>
                        Connect ChatGPT (or configure an OpenAI API key fallback) in Settings to
                        trigger automated PR reviews.
                      </span>
                      <button
                        type="button"
                        class="btn btn-xs btn-primary"
                        onClick={() => props.onOpenChatGptSettings()}
                      >
                        <SparklesIcon size={12} />
                        <span>Open Connections</span>
                      </button>
                    </div>
                  </Show>

                  {/* Clean Two-Tier Review Command Bar */}
                  <section class="pr-launcher-bar" aria-label="Launch AI review">
                    <div class="pr-launcher-controls">
                      <div class="pr-launcher-left">
                        <SegmentedControl
                          class="seg-sans"
                          value={reviewMode()}
                          onValueChange={(v) => {
                            if (v) setReviewMode(v as ReviewDepth);
                          }}
                          aria-label="Review depth"
                        >
                          <SegmentedControlIndicator />
                          <SegmentedControlItem value="quick">Quick</SegmentedControlItem>
                          <SegmentedControlItem value="full">Full</SegmentedControlItem>
                          <SegmentedControlItem value="deep">Deep</SegmentedControlItem>
                        </SegmentedControl>

                        <Select
                          value={selectedModel()}
                          items={modelOptions()}
                          modal={false}
                          onValueChange={(v) => {
                            if (v) setSelectedModel(v);
                          }}
                        >
                          <SelectTrigger
                            class="facet-select-trigger has-value"
                            aria-label="Review model"
                          >
                            <SparklesIcon size={11} />
                            <SelectValue>
                              {modelCatalog().find((m) => m.id === selectedModel())?.label ??
                                selectedModel()}
                            </SelectValue>
                            <ChevronDownIcon size={11} />
                          </SelectTrigger>
                          <SelectContent>
                            <For each={modelCatalog()}>
                              {(m) => (
                                <SelectItem value={m.id}>
                                  <SelectItemIndicator>
                                    <CheckIcon size={12} />
                                  </SelectItemIndicator>
                                  <span>{m.label}</span>
                                </SelectItem>
                              )}
                            </For>
                          </SelectContent>
                        </Select>

                        <span class="pr-launcher-divider" aria-hidden="true" />

                        <div
                          class="launcher-toggle"
                          title="Allow the Durable Object agent to spin up a Boat.dev VM only when it decides live tests or typechecks are needed"
                        >
                          <SwitchControl
                            size="sm"
                            aria-label="Allow agent-decided Boat.dev VM"
                            checked={useBoatVm()}
                            onChange={(checked) => setUseBoatVm(checked)}
                          />
                          <CpuIcon size={12} />
                          <span>Boat VM</span>
                          <span class="launcher-hint">auto</span>
                        </div>

                        <Show when={useBoatVm()}>
                          <Select
                            value={boatMachine()}
                            items={BOAT_MACHINE_OPTIONS}
                            modal={false}
                            onValueChange={(v) => {
                              if (v) setBoatMachine(v as BoatMachineClass);
                            }}
                          >
                            <SelectTrigger
                              class="facet-select-trigger"
                              aria-label="Boat VM machine class"
                            >
                              <SelectValue>
                                {BOAT_MACHINE_OPTIONS.find((o) => o.value === boatMachine())
                                  ?.label ?? "Default"}
                              </SelectValue>
                              <ChevronDownIcon size={11} />
                            </SelectTrigger>
                            <SelectContent>
                              <For each={BOAT_MACHINE_OPTIONS}>
                                {(opt) => (
                                  <SelectItem value={opt.value}>
                                    <SelectItemIndicator>
                                      <CheckIcon size={12} />
                                    </SelectItemIndicator>
                                    <span>{opt.label}</span>
                                  </SelectItem>
                                )}
                              </For>
                            </SelectContent>
                          </Select>
                        </Show>
                      </div>

                      <button
                        type="button"
                        class="btn btn-primary"
                        disabled={launching() || !llmReady()}
                        onClick={() => void handleLaunchReview()}
                      >
                        <PlayIcon size={11} />
                        <span>{launching() ? "Starting…" : "Start Review"}</span>
                      </button>
                    </div>

                    <div class="pr-launcher-focus-row">
                      <input
                        type="text"
                        class="pr-focus-input"
                        placeholder="Optional review focus (e.g. auth invariants, race conditions, D1 migrations)…"
                        value={reviewFocus()}
                        onInput={(e) => setReviewFocus(e.currentTarget.value)}
                      />
                    </div>
                  </section>

                  {/* Historical Run Switcher */}
                  <Show when={d().reviews.length > 1}>
                    <div class="run-switcher">
                      <For each={d().reviews}>
                        {(run) => (
                          <button
                            type="button"
                            class={{
                              "run-pill": true,
                              active: activeReview()?.id === run.id,
                            }}
                            onClick={() => {
                              setSelectedReviewId(run.id);
                              setExpandedLogs({});
                            }}
                          >
                            <span class={`status-dot-sm status-dot-${run.status}`} />
                            <span class="mono">{run.mode}</span>
                            <Show when={run.grade}>
                              <strong>{run.grade}</strong>
                            </Show>
                            <span class="run-pill-time">{formatRelativeTime(run.createdAt)}</span>
                          </button>
                        )}
                      </For>
                    </div>
                  </Show>

                  {/* Active Review View */}
                  <Show
                    when={activeReview()}
                    fallback={
                      <div class="empty-state-block compact">
                        <SparklesIcon size={18} />
                        <div class="empty-state-title">No AI reviews yet</div>
                        <p class="empty-state-desc">
                          Launch a Durable Object agent review. It inspects the diff, reads full
                          repository files, searches callers, checks CI, and only boots an
                          ephemeral Boat.dev VM if it decides tests are needed.
                        </p>
                      </div>
                    }
                  >
                    {(run) => {
                      const baseStepTs = () => run().steps[0]?.ts ?? run().createdAt;
                      return (
                        <div class="pr-run-body">
                          {/* Live Progress Strip while Running */}
                          <Show when={run().status === "queued" || run().status === "running"}>
                            <div class="pr-live-strip">
                              <div class="pr-live-left">
                                <RefreshIcon size={13} class="spin" />
                                <span class="pr-live-stage mono">{run().stage}</span>
                                <span class="pr-live-meta">
                                  {run().model} · {run().mode}
                                  {run().boatSandboxId
                                    ? ` · Boat VM ${run().boatSandboxId}`
                                    : run().useBoatVm
                                      ? " · Boat VM on demand"
                                      : ""}
                                </span>
                              </div>
                              <button
                                type="button"
                                class="btn btn-danger btn-xs"
                                onClick={() => void handleCancelRun(run().id)}
                              >
                                <StopIcon size={11} />
                                <span>Cancel</span>
                              </button>
                            </div>
                          </Show>

                          {/* Error Banner */}
                          <Show when={run().status === "failed" && run().errorMessage}>
                            <div class="inline-alert inline-alert-danger">{run().errorMessage}</div>
                          </Show>

                          {/* Completed Editorial Verdict Band */}
                          <Show when={run().status === "completed"}>
                            <section class="pr-section pr-verdict-section">
                              <div class="pr-verdict-main">
                                <div class={`grade-badge-hero ${gradeToneClass(run().grade)}`}>
                                  <span class="grade-letter">{run().grade ?? "—"}</span>
                                  <span class="grade-score tabular">
                                    {run().score !== null ? `${run().score!.toFixed(1)} / 5` : ""}
                                  </span>
                                </div>
                                <div class="pr-verdict-copy">
                                  <div class="review-meta-pills">
                                    <span class="badge-muted mono">{run().model}</span>
                                    <Show when={run().riskTier}>
                                      <span class="badge-muted">risk: {run().riskTier}</span>
                                    </Show>
                                    <Show when={run().prImpact}>
                                      <span class="badge-muted">impact: {run().prImpact}</span>
                                    </Show>
                                    <For each={run().specialists}>
                                      {(sp) => <span class="badge-accent">{sp}</span>}
                                    </For>
                                    <Show when={run().boatLogs.length > 0}>
                                      <span class="badge-success">
                                        <CpuIcon size={11} /> Boat VM ({run().boatLogs.length} cmd
                                        {run().boatLogs.length === 1 ? "" : "s"})
                                      </span>
                                    </Show>
                                  </div>
                                  <p class="review-summary-text">
                                    {run().summary ?? "Review completed with no summary."}
                                  </p>
                                </div>
                              </div>

                              {/* Clean Inline Publish Footer */}
                              <div class="pr-verdict-footer">
                                <div class="row-gap">
                                  <Select
                                    value={publishEvent()}
                                    items={PUBLISH_EVENT_OPTIONS}
                                    modal={false}
                                    onValueChange={(v) => {
                                      if (v) {
                                        setPublishEvent(
                                          v as "COMMENT" | "REQUEST_CHANGES" | "APPROVE",
                                        );
                                      }
                                    }}
                                  >
                                    <SelectTrigger
                                      class="facet-select-trigger"
                                      aria-label="GitHub review action"
                                    >
                                      <SelectValue>
                                        {PUBLISH_EVENT_OPTIONS.find(
                                          (o) => o.value === publishEvent(),
                                        )?.label ?? "Comment review"}
                                      </SelectValue>
                                      <ChevronDownIcon size={11} />
                                    </SelectTrigger>
                                    <SelectContent>
                                      <For each={PUBLISH_EVENT_OPTIONS}>
                                        {(opt) => (
                                          <SelectItem value={opt.value}>
                                            <SelectItemIndicator>
                                              <CheckIcon size={12} />
                                            </SelectItemIndicator>
                                            <span>{opt.label}</span>
                                          </SelectItem>
                                        )}
                                      </For>
                                    </SelectContent>
                                  </Select>
                                  <button
                                    type="button"
                                    class="btn btn-primary btn-xs"
                                    disabled={publishingReview()}
                                    onClick={() => void handlePublishReviewToGitHub()}
                                  >
                                    <SendIcon size={11} />
                                    <span>
                                      {publishingReview()
                                        ? "Publishing…"
                                        : `Publish as ${effectiveIdentityLabel()}`}
                                    </span>
                                  </button>
                                </div>

                                <Show when={run().postedToGithubAt}>
                                  <span class="posted-note">
                                    <CheckCircleIcon size={12} /> Posted by {run().postedBy} ·{" "}
                                    {formatRelativeTime(run().postedToGithubAt!)}
                                  </span>
                                </Show>
                              </div>
                            </section>
                          </Show>

                          {/* Actionable Findings (Hairline Ledger) */}
                          <Show when={sortedFindings().length > 0}>
                            <section class="pr-section">
                              <div class="pr-section-head">
                                <h3 class="pr-section-title">
                                  Actionable Findings
                                  <span class="pr-section-count tabular">
                                    {sortedFindings().length}
                                  </span>
                                </h3>
                              </div>

                              <div class="pr-findings-list">
                                <For each={sortedFindings()}>
                                  {(f) => (
                                    <article
                                      class={`pr-finding-item finding-${f.severity.toLowerCase()}`}
                                    >
                                      <div class="finding-head">
                                        <div class="row-gap">
                                          <span class={`sev-pill sev-${f.severity.toLowerCase()}`}>
                                            {f.severity}
                                          </span>
                                          <span class="badge-muted mono">{f.category}</span>
                                          <Show when={f.verified}>
                                            <span class="badge-success">verified</span>
                                          </Show>
                                          <Show when={f.reproStatus === "reproduced"}>
                                            <span class="badge-danger">VM reproduced</span>
                                          </Show>
                                          <Show when={f.specialist}>
                                            <span class="badge-accent">{f.specialist}</span>
                                          </Show>
                                        </div>
                                        <div class="row-gap">
                                          <button
                                            type="button"
                                            class="pr-file-jump mono"
                                            onClick={() => jumpToDiffFile(f.path)}
                                          >
                                            {f.path}:{f.line}
                                          </button>
                                          <button
                                            type="button"
                                            class="btn btn-xs"
                                            disabled={postingFindingId() === f.id}
                                            onClick={() => void handlePostFindingInline(f)}
                                          >
                                            <MessageSquareIcon size={11} />
                                            <span>
                                              {postingFindingId() === f.id
                                                ? "Posting…"
                                                : "Post inline"}
                                            </span>
                                          </button>
                                        </div>
                                      </div>

                                      <h4 class="finding-title">{f.title}</h4>
                                      <p class="finding-body">{f.impact}</p>

                                      <dl class="finding-kv">
                                        <Show when={f.scenario}>
                                          <div class="finding-kv-row">
                                            <dt>Scenario</dt>
                                            <dd>{f.scenario}</dd>
                                          </div>
                                        </Show>
                                        <Show when={f.fix}>
                                          <div class="finding-kv-row">
                                            <dt>Fix</dt>
                                            <dd>{f.fix}</dd>
                                          </div>
                                        </Show>
                                        <Show when={f.evidence}>
                                          <div class="finding-kv-row">
                                            <dt>Evidence</dt>
                                            <dd class="mono">{f.evidence}</dd>
                                          </div>
                                        </Show>
                                      </dl>

                                      <Show when={f.suggestion}>
                                        <pre class="code-block mono">{f.suggestion}</pre>
                                      </Show>

                                      <Show when={f.reproOutput}>
                                        <div class="vm-output-mini">
                                          <div class="field-label">Boat.dev VM Output</div>
                                          <pre class="code-block mono">{f.reproOutput}</pre>
                                        </div>
                                      </Show>
                                    </article>
                                  )}
                                </For>
                              </div>
                            </section>
                          </Show>

                          {/* Boat.dev VM Execution Logs (Unbreakable Scroll with <Index>) */}
                          <Show when={run().boatLogs.length > 0}>
                            <section class="pr-section">
                              <div class="pr-section-head">
                                <div class="row-gap">
                                  <TerminalIcon size={13} />
                                  <h3 class="pr-section-title">
                                    Boat.dev VM Execution
                                    <span class="pr-section-count tabular">
                                      {run().boatLogs.length}
                                    </span>
                                  </h3>
                                </div>
                                <span class="badge-muted mono">
                                  {run().boatSandboxId ?? "ephemeral"} · {run().boatVmStatus}
                                </span>
                              </div>

                              <div class="vm-logs-stack">
                                <For
                                  each={Array.from(
                                    { length: run().boatLogs.length },
                                    (_, i) => i,
                                  )}
                                >
                                  {(idx) => {
                                    const log = () => run().boatLogs[idx];
                                    const combinedOut = () => {
                                      const l = log();
                                      if (!l) return "";
                                      return `${l.stdout ?? ""}${l.stderr ? `\n${l.stderr}` : ""}`;
                                    };
                                    const isExpanded = () => Boolean(expandedLogs()[idx]);
                                    return (
                                      <Show when={log()}>
                                        {(entry) => (
                                          <div class="vm-terminal-block">
                                            <div class="vm-terminal-bar">
                                              <code class="mono vm-log-cmd" title={entry().command}>
                                                $ {entry().command}
                                              </code>
                                              <div class="vm-terminal-actions">
                                                <span
                                                  class={`badge-${entry().exitCode === 0 ? "success" : "danger"}`}
                                                >
                                                  exit {entry().exitCode ?? "?"}
                                                </span>
                                                <span class="mono vm-log-dur tabular">
                                                  {Math.round(entry().durationMs)}ms
                                                </span>
                                                <Show when={combinedOut().length > 0}>
                                                  <button
                                                    type="button"
                                                    class="btn btn-ghost btn-xs"
                                                    onClick={() => handleCopyLog(idx, combinedOut())}
                                                  >
                                                    <CopyIcon size={11} />
                                                    <span>
                                                      {copiedLogIdx() === idx ? "Copied" : "Copy"}
                                                    </span>
                                                  </button>
                                                  <button
                                                    type="button"
                                                    class="btn btn-ghost btn-xs"
                                                    onClick={() => toggleExpandLog(idx)}
                                                  >
                                                    <span>
                                                      {isExpanded() ? "Collapse" : "Expand"}
                                                    </span>
                                                  </button>
                                                </Show>
                                              </div>
                                            </div>

                                            <Show when={entry().reason}>
                                              <div class="vm-log-reason">{entry().reason}</div>
                                            </Show>

                                            <Show when={combinedOut().length > 0}>
                                              <pre
                                                class={{
                                                  "vm-log-output": true,
                                                  mono: true,
                                                  "is-expanded": isExpanded(),
                                                }}
                                                tabindex="0"
                                              >
                                                {combinedOut()}
                                              </pre>
                                            </Show>
                                          </div>
                                        )}
                                      </Show>
                                    );
                                  }}
                                </For>
                              </div>
                            </section>
                          </Show>

                          {/* Filtered False Positives */}
                          <Show when={run().droppedFindings.length > 0}>
                            <section class="pr-section">
                              <button
                                type="button"
                                class="collapse-head-btn"
                                onClick={() => setShowDropped((v) => !v)}
                              >
                                <ChevronRightIcon
                                  size={12}
                                  class={showDropped() ? "rot-90" : undefined}
                                />
                                <span>
                                  Filtered false positives ({run().droppedFindings.length})
                                </span>
                              </button>
                              <Show when={showDropped()}>
                                <div class="pr-dropped-list">
                                  <For each={run().droppedFindings}>
                                    {(df) => (
                                      <div class="dropped-row">
                                        <div class="row-gap">
                                          <span class="badge-muted">{df.severity}</span>
                                          <span class="mono">{df.path}:{df.line}</span>
                                          <strong>{df.title}</strong>
                                        </div>
                                        <div class="dropped-reason">
                                          Disproved ({df.disproofBasis}): {df.reason}
                                        </div>
                                      </div>
                                    )}
                                  </For>
                                </div>
                              </Show>
                            </section>
                          </Show>

                          {/* Harness Trace Timeline (Clean 3-col, Flicker-Free Stable Index Keys) */}
                          <Show when={run().steps.length > 0}>
                            <section class="pr-section">
                              <button
                                type="button"
                                class="collapse-head-btn"
                                onClick={() => setShowSteps((v) => !v)}
                              >
                                <ChevronRightIcon
                                  size={12}
                                  class={showSteps() ? "rot-90" : undefined}
                                />
                                <span>Harness trace ({run().steps.length} events)</span>
                              </button>
                              <Show when={showSteps()}>
                                <div class="step-trace-list">
                                  <For
                                    each={Array.from(
                                      { length: run().steps.length },
                                      (_, i) => i,
                                    )}
                                  >
                                    {(idx) => {
                                      const st = () => run().steps[idx];
                                      return (
                                        <Show when={st()}>
                                          {(step) => (
                                            <div class="step-trace-row">
                                              <span class="step-delta mono tabular">
                                                {formatStepDelta(step().ts, baseStepTs())}
                                              </span>
                                              <span
                                                class={`step-stage-pill step-stage-${step().stage} mono`}
                                              >
                                                {step().stage}
                                              </span>
                                              <div class="step-content">
                                                <div class="step-msg">{step().message}</div>
                                                <Show when={step().detail}>
                                                  <div class="step-detail mono">{step().detail}</div>
                                                </Show>
                                              </div>
                                            </div>
                                          )}
                                        </Show>
                                      );
                                    }}
                                  </For>
                                </div>
                              </Show>
                            </section>
                          </Show>
                        </div>
                      );
                    }}
                  </Show>
                </div>
              </div>
            </Show>

            {/* TAB 2: DIFF VIEWER WITH LAZY LOADING & INLINE COMMENTING */}
            <Show when={tab() === "diff"}>
              <Show
                when={!filesLoading() || diffFiles().length > 0}
                fallback={
                  <div class="empty-state-block">
                    <div class="pr-loading-state">
                      <RefreshIcon size={14} class="spin" />
                      <span>Fetching changed files from GitHub…</span>
                    </div>
                  </div>
                }
              >
                <Show
                  when={!filesError() || diffFiles().length > 0}
                  fallback={
                    <div class="empty-state-block">
                      <div class="inline-alert inline-alert-danger">{filesError()}</div>
                      <button
                        type="button"
                        class="btn btn-xs"
                        onClick={() => void loadDiffFiles(true)}
                      >
                        <RefreshIcon size={12} />
                        <span>Retry loading diff</span>
                      </button>
                    </div>
                  }
                >
                  <div class="diff-workspace">
                    <aside class="diff-file-list" aria-label="Changed files">
                      <For each={diffFiles()}>
                        {(f) => (
                          <button
                            type="button"
                            class={{
                              "diff-file-btn": true,
                              active: currentFileSummary()?.filename === f.filename,
                            }}
                            onClick={() => {
                              setActiveFile(f.filename);
                              setInlineDraft(null);
                            }}
                          >
                            <span class="diff-file-name mono" title={f.filename}>
                              {f.filename}
                            </span>
                            <span class="diff-file-counts mono tabular">
                              <span class="diff-add">+{f.additions}</span>{" "}
                              <span class="diff-del">-{f.deletions}</span>
                            </span>
                          </button>
                        )}
                      </For>
                    </aside>

                    <div class="diff-code-pane">
                      <Show
                        when={currentFileSummary()}
                        fallback={<div class="empty-state">No changed files in this PR.</div>}
                      >
                        {(file) => (
                          <>
                            <div class="diff-file-header">
                              <span class="mono">{file().filename}</span>
                              <span class="badge-muted">{file().status}</span>
                            </div>
                            <Show
                              when={parsedDiffLines().length > 0}
                              fallback={
                                <div class="empty-state">
                                  Binary file or patch omitted by GitHub API.
                                </div>
                              }
                            >
                              <div class="diff-table">
                                <For each={parsedDiffLines()}>
                                  {(line) => {
                                    const commentableLine = () => line.newLine ?? line.oldLine;
                                    const commentSide = () =>
                                      line.kind === "del"
                                        ? ("LEFT" as const)
                                        : ("RIGHT" as const);
                                    const isDraftingHere = () => {
                                      const dr = inlineDraft();
                                      return (
                                        dr &&
                                        dr.path === file().filename &&
                                        dr.line === commentableLine() &&
                                        dr.side === commentSide()
                                      );
                                    };

                                    return (
                                      <>
                                        <div class={`diff-line diff-line-${line.kind}`}>
                                          <span class="diff-gutter-action">
                                            <Show when={line.kind !== "hunk" && commentableLine()}>
                                              <button
                                                type="button"
                                                class="diff-add-comment-btn"
                                                title="Add inline GitHub comment"
                                                onClick={() =>
                                                  setInlineDraft({
                                                    path: file().filename,
                                                    line: commentableLine()!,
                                                    side: commentSide(),
                                                    body: "",
                                                  })
                                                }
                                              >
                                                <PlusIcon size={11} />
                                              </button>
                                            </Show>
                                          </span>
                                          <span class="diff-ln mono tabular">
                                            {line.oldLine ?? ""}
                                          </span>
                                          <span class="diff-ln mono tabular">
                                            {line.newLine ?? ""}
                                          </span>
                                          <span class="diff-code mono">{line.text}</span>
                                        </div>

                                        <Show when={isDraftingHere()}>
                                          <form
                                            class="inline-comment-composer"
                                            onSubmit={(e) => void handlePostInlineDiffComment(e)}
                                          >
                                            <div class="inline-composer-head">
                                              <span class="mono">
                                                Comment on {file().filename}:{commentableLine()} as{" "}
                                                <strong>{effectiveIdentityLabel()}</strong>
                                              </span>
                                              <button
                                                type="button"
                                                class="btn btn-ghost btn-xs"
                                                onClick={() => setInlineDraft(null)}
                                              >
                                                Cancel
                                              </button>
                                            </div>
                                            <textarea
                                              class="field-textarea"
                                              rows={3}
                                              placeholder="Write an inline review comment…"
                                              value={inlineDraft()?.body ?? ""}
                                              onInput={(e) =>
                                                setInlineDraft((prev) =>
                                                  prev
                                                    ? { ...prev, body: e.currentTarget.value }
                                                    : prev,
                                                )
                                              }
                                            />
                                            <div class="row-end">
                                              <button
                                                type="submit"
                                                class="btn btn-primary btn-xs"
                                                disabled={
                                                  postingInline() || !inlineDraft()?.body.trim()
                                                }
                                              >
                                                <SendIcon size={11} />
                                                <span>
                                                  {postingInline()
                                                    ? "Posting…"
                                                    : "Post inline comment"}
                                                </span>
                                              </button>
                                            </div>
                                          </form>
                                        </Show>
                                      </>
                                    );
                                  }}
                                </For>
                              </div>
                            </Show>
                          </>
                        )}
                      </Show>
                    </div>
                  </div>
                </Show>
              </Show>
            </Show>

            {/* TAB 3: CONVERSATION & DIRECT GITHUB COMMENTING */}
            <Show when={tab() === "conversation"}>
              <div class="pr-tab-scroll">
                <div class="pr-workbench">
                  <Show when={d().pr.body.trim()}>
                    <section class="pr-section pr-thread-item">
                      <div class="comment-head">
                        <div class="row-gap">
                          <span class="comment-author">@{d().pr.authorLogin}</span>
                          <span class="badge-muted">PR description</span>
                        </div>
                      </div>
                      <pre class="pr-body-prose">{d().pr.body}</pre>
                    </section>
                  </Show>

                  <For each={d().comments}>
                    {(c) => (
                      <article class="pr-section pr-thread-item">
                        <div class="comment-head">
                          <div class="row-gap">
                            <Show when={c.authorAvatar}>
                              {(src) => <img src={src()} alt="" class="pr-mini-avatar" />}
                            </Show>
                            <span class="comment-author">@{c.authorLogin}</span>
                            <Show when={c.kind === "inline" && c.path}>
                              <button
                                type="button"
                                class="pr-file-jump mono"
                                onClick={() => jumpToDiffFile(c.path!)}
                              >
                                {c.path}
                                {c.line ? `:${c.line}` : ""}
                              </button>
                            </Show>
                            <Show when={c.reviewState}>
                              <span class="badge-accent">{c.reviewState}</span>
                            </Show>
                            <Show when={c.postedViaAdmin}>
                              <span class="badge-success">via Zeron Admin</span>
                            </Show>
                          </div>
                          <div class="row-gap">
                            <span class="comment-time tabular">
                              {formatRelativeTime(c.createdAt)}
                            </span>
                            <Show when={c.htmlUrl}>
                              {(url) => (
                                <a
                                  href={url()}
                                  target="_blank"
                                  rel="noopener noreferrer"
                                  class="btn btn-ghost btn-icon btn-xs"
                                  aria-label="Open comment on GitHub"
                                >
                                  <ExternalLinkIcon size={11} />
                                </a>
                              )}
                            </Show>
                          </div>
                        </div>
                        <pre class="pr-body-prose">{c.body}</pre>
                      </article>
                    )}
                  </For>

                  {/* Direct Comment / Review Composer */}
                  <section class="pr-section pr-composer-section">
                    <div class="pr-section-head">
                      <span class="pr-section-title">
                        Comment or review as{" "}
                        <strong class="mono">{effectiveIdentityLabel()}</strong>
                      </span>
                    </div>
                    <textarea
                      class="field-textarea"
                      rows={4}
                      placeholder="Write a PR comment or review summary (Markdown supported)…"
                      value={commentBody()}
                      onInput={(e) => setCommentBody(e.currentTarget.value)}
                    />
                    <div class="row-between">
                      <div class="row-gap">
                        <button
                          type="button"
                          class="btn btn-xs"
                          disabled={postingComment()}
                          onClick={() => void handlePostConversationComment("APPROVE")}
                        >
                          <CheckCircleIcon size={12} />
                          <span>Approve</span>
                        </button>
                        <button
                          type="button"
                          class="btn btn-danger btn-xs"
                          disabled={postingComment() || !commentBody().trim()}
                          onClick={() => void handlePostConversationComment("REQUEST_CHANGES")}
                        >
                          <span>Request changes</span>
                        </button>
                      </div>

                      <button
                        type="button"
                        class="btn btn-primary"
                        disabled={postingComment() || !commentBody().trim()}
                        onClick={() => void handlePostConversationComment("comment")}
                      >
                        <SendIcon size={12} />
                        <span>{postingComment() ? "Posting…" : "Post comment"}</span>
                      </button>
                    </div>
                  </section>
                </div>
              </div>
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}
