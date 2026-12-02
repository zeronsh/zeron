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
import { createEffect, createMemo, createSignal, For, onCleanup, onSettled, Show } from "solid-js";
import {
  cancelPrReviewRun,
  fetchAdminSettings,
  fetchPrReviewRun,
  fetchPullRequestDetail,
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

const SEVERITY_ORDER: Record<string, number> = { P0: 0, P1: 1, P2: 2, style: 3 };

const BOAT_MACHINE_OPTIONS: { value: BoatMachineClass; label: string }[] = [
  { value: "small", label: "Small VM" },
  { value: "default", label: "Default VM" },
  { value: "large", label: "Large VM" },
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

  const loadDetail = async (refresh = false) => {
    if (refresh) setSyncing(true);
    else setLoading(true);
    setError(null);
    try {
      const res = await fetchPullRequestDetail(props.owner, props.repo, props.prNumber, {
        refresh,
        files: true,
      });
      setDetail(res);
      if (res.reviews.length > 0 && !selectedReviewId()) {
        setSelectedReviewId(res.reviews[0]!.id);
      }
      if (res.files.length > 0 && !activeFile()) {
        setActiveFile(res.files[0]!.filename);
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
      void loadDetail(false);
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
    const d = detail();
    if (!d || d.files.length === 0) return null;
    const target = activeFile();
    return d.files.find((f) => f.filename === target) ?? d.files[0] ?? null;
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
      setTab("reviews");
      props.onNotify(
        "success",
        "AI review started",
        useBoatVm()
          ? "Durable Object harness running (Boat.dev VM on demand)."
          : "Durable Object harness running.",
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
  };

  return (
    <div class="page-view pr-detail-view">
      {/* Header */}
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
                <span>GitHub</span>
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

          <button
            type="button"
            class="btn btn-primary btn-xs"
            disabled={launching() || !llmReady()}
            onClick={() => void handleLaunchReview()}
          >
            <PlayIcon size={11} />
            <span>{launching() ? "Starting…" : "Run AI Review"}</span>
          </button>
        </div>
      </header>

      <Show
        when={!loading() && detail()}
        fallback={
          <div class="empty-state-block">
            <Show when={error()} fallback={<div>Loading pull request…</div>}>
              {(err) => <div class="inline-alert inline-alert-danger">{err()}</div>}
            </Show>
          </div>
        }
      >
        {(d) => (
          <>
            {/* PR Summary Banner */}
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
                <span class="mono">
                  {d().pr.baseRef} ← {d().pr.headRef}
                </span>
                <span class="pr-meta-sep">·</span>
                <span class="mono tabular">
                  <span class="diff-add">+{d().pr.additions}</span>{" "}
                  <span class="diff-del">-{d().pr.deletions}</span> ({d().pr.changedFiles} files)
                </span>
                <span class="pr-meta-sep">·</span>
                <span title={formatUtcTimestamp(d().pr.updatedAt)}>
                  updated {formatRelativeTime(d().pr.updatedAt)}
                </span>
              </div>

              {/* Workbench Tabs */}
              <div class="pr-tabs-row">
                <SegmentedControl
                  class="seg-sans"
                  value={tab()}
                  onValueChange={(v) => {
                    if (v) setTab(v as DetailTab);
                  }}
                >
                  <SegmentedControlIndicator />
                  <SegmentedControlItem value="reviews">
                    AI Reviews ({d().reviews.length})
                  </SegmentedControlItem>
                  <SegmentedControlItem value="diff">
                    Diff ({d().files.length})
                  </SegmentedControlItem>
                  <SegmentedControlItem value="conversation">
                    Conversation ({d().comments.length})
                  </SegmentedControlItem>
                </SegmentedControl>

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
                <div class="pr-tab-inner">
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

                  {/* Review Harness Launch Panel */}
                  <section class="review-launcher">
                    <div class="review-launcher-row">
                      <div class="launcher-group">
                        <span class="launcher-label">Depth</span>
                        <SegmentedControl
                          class="seg-sans"
                          value={reviewMode()}
                          onValueChange={(v) => {
                            if (v) setReviewMode(v as ReviewDepth);
                          }}
                        >
                          <SegmentedControlIndicator />
                          <SegmentedControlItem value="quick">Quick</SegmentedControlItem>
                          <SegmentedControlItem value="full">Full</SegmentedControlItem>
                          <SegmentedControlItem value="deep">Deep</SegmentedControlItem>
                        </SegmentedControl>
                      </div>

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

                      <div class="launcher-toggle">
                        <SwitchControl
                          size="sm"
                          aria-label="Boat.dev VM on demand"
                          checked={useBoatVm()}
                          onChange={(checked) => setUseBoatVm(checked)}
                        />
                        <CpuIcon size={12} />
                        <span>Boat VM</span>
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
                              {BOAT_MACHINE_OPTIONS.find((o) => o.value === boatMachine())?.label ??
                                "Default VM"}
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

                      <input
                        type="text"
                        class="field-input launcher-focus"
                        placeholder="Optional focus (e.g. auth, race conditions, migrations)…"
                        value={reviewFocus()}
                        onInput={(e) => setReviewFocus(e.currentTarget.value)}
                      />

                      <button
                        type="button"
                        class="btn btn-primary"
                        disabled={launching() || !llmReady()}
                        onClick={() => void handleLaunchReview()}
                      >
                        <PlayIcon size={12} />
                        <span>{launching() ? "Launching…" : "Start Review"}</span>
                      </button>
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
                            onClick={() => setSelectedReviewId(run.id)}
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
                          Launch a Durable Object review run to analyze this diff, run domain
                          specialists, verify findings, and optionally test in an ephemeral
                          Boat.dev VM.
                        </p>
                      </div>
                    }
                  >
                    {(run) => (
                      <div class="stack-md">
                        {/* Live Progress Banner while Running */}
                        <Show when={run().status === "queued" || run().status === "running"}>
                          <div class="review-live-card">
                            <div class="row-between">
                              <div class="row-gap">
                                <RefreshIcon size={14} class="spin" />
                                <div>
                                  <div class="live-title">
                                    Review in progress · stage{" "}
                                    <code class="mono">{run().stage}</code>
                                  </div>
                                  <div class="live-sub">
                                    Model {run().model}
                                    {run().useBoatVm ? " · Boat.dev VM enabled" : ""}
                                    {run().boatSandboxId
                                      ? ` · sandbox ${run().boatSandboxId}`
                                      : ""}
                                  </div>
                                </div>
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
                          </div>
                        </Show>

                        {/* Error Banner */}
                        <Show when={run().status === "failed" && run().errorMessage}>
                          <div class="inline-alert inline-alert-danger">{run().errorMessage}</div>
                        </Show>

                        {/* Completed Grade & Summary Card */}
                        <Show when={run().status === "completed"}>
                          <section class="review-grade-card">
                            <div class="review-grade-left">
                              <div class={`grade-badge-hero ${gradeToneClass(run().grade)}`}>
                                <span class="grade-letter">{run().grade ?? "—"}</span>
                                <span class="grade-score tabular">
                                  {run().score !== null ? `${run().score!.toFixed(1)} / 5` : ""}
                                </span>
                              </div>
                              <div class="review-grade-summary">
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
                                  <Show when={run().boatSandboxId}>
                                    <span class="badge-success">
                                      <CpuIcon size={11} /> Boat VM ({run().boatVmStatus})
                                    </span>
                                  </Show>
                                </div>
                                <p class="review-summary-text">
                                  {run().summary ?? "Review completed with no summary."}
                                </p>
                              </div>
                            </div>

                            {/* Publish to GitHub Bar */}
                            <div class="review-publish-bar">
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
                                      {PUBLISH_EVENT_OPTIONS.find((o) => o.value === publishEvent())
                                        ?.label ?? "Comment review"}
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

                        {/* Findings List */}
                        <Show when={sortedFindings().length > 0}>
                          <section class="stack-sm">
                            <h3 class="sub-heading">
                              Actionable Findings ({sortedFindings().length})
                            </h3>
                            <For each={sortedFindings()}>
                              {(f) => (
                                <article class={`finding-card finding-${f.severity.toLowerCase()}`}>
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
                                        class="btn btn-ghost btn-xs mono"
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

                                  <div class="finding-details">
                                    <div>
                                      <span class="finding-key">Scenario:</span> {f.scenario}
                                    </div>
                                    <div>
                                      <span class="finding-key">Fix:</span> {f.fix}
                                    </div>
                                    <Show when={f.evidence}>
                                      <div>
                                        <span class="finding-key">Evidence:</span>{" "}
                                        <span class="mono">{f.evidence}</span>
                                      </div>
                                    </Show>
                                  </div>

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
                          </section>
                        </Show>

                        {/* Boat.dev VM Execution Logs */}
                        <Show when={run().boatLogs.length > 0}>
                          <section class="settings-card stack-sm">
                            <div class="card-head-row">
                              <div class="row-gap">
                                <TerminalIcon size={14} />
                                <h3 class="card-title">
                                  Boat.dev VM Execution Logs ({run().boatLogs.length})
                                </h3>
                              </div>
                              <span class="badge-muted mono">
                                {run().boatSandboxId ?? "ephemeral"} · {run().boatVmStatus}
                              </span>
                            </div>

                            <div class="stack-sm">
                              <For each={run().boatLogs}>
                                {(log) => (
                                  <div class="vm-log-entry">
                                    <div class="vm-log-head">
                                      <code class="mono vm-log-cmd">$ {log.command}</code>
                                      <div class="row-gap">
                                        <span
                                          class={`badge-${log.exitCode === 0 ? "success" : "danger"}`}
                                        >
                                          exit {log.exitCode ?? "?"}
                                        </span>
                                        <span class="mono vm-log-dur">
                                          {Math.round(log.durationMs)}ms
                                        </span>
                                      </div>
                                    </div>
                                    <Show when={log.reason}>
                                      <div class="vm-log-reason">{log.reason}</div>
                                    </Show>
                                    <Show when={log.stdout || log.stderr}>
                                      <pre class="vm-log-output mono">
                                        {log.stdout}
                                        {log.stderr ? `\n${log.stderr}` : ""}
                                      </pre>
                                    </Show>
                                  </div>
                                )}
                              </For>
                            </div>
                          </section>
                        </Show>

                        {/* Filtered False Positives */}
                        <Show when={run().droppedFindings.length > 0}>
                          <section class="settings-card">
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
                              <div class="stack-sm mt-10">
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

                        {/* Harness Step Trace */}
                        <Show when={run().steps.length > 0}>
                          <section class="settings-card">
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
                              <div class="step-trace-list mt-10">
                                <For each={run().steps}>
                                  {(st) => (
                                    <div class="step-trace-row">
                                      <span class="step-stage mono">{st.stage}</span>
                                      <span class="step-msg">{st.message}</span>
                                      <Show when={st.detail}>
                                        <span class="step-detail mono">{st.detail}</span>
                                      </Show>
                                    </div>
                                  )}
                                </For>
                              </div>
                            </Show>
                          </section>
                        </Show>
                      </div>
                    )}
                  </Show>
                </div>
              </div>
            </Show>

            {/* TAB 2: DIFF VIEWER WITH INLINE COMMENTING */}
            <Show when={tab() === "diff"}>
              <div class="diff-workspace">
                <aside class="diff-file-list" aria-label="Changed files">
                  <For each={d().files}>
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
                    fallback={<div class="empty-state">No changed files loaded.</div>}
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
                                  line.kind === "del" ? ("LEFT" as const) : ("RIGHT" as const);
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
                                              {postingInline() ? "Posting…" : "Post inline comment"}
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

            {/* TAB 3: CONVERSATION & DIRECT GITHUB COMMENTING */}
            <Show when={tab() === "conversation"}>
              <div class="pr-tab-scroll">
                <div class="pr-tab-inner stack-md">
                  <Show when={d().pr.body.trim()}>
                    <section class="settings-card">
                      <div class="comment-head">
                        <span class="comment-author">@{d().pr.authorLogin}</span>
                        <span class="badge-muted">PR description</span>
                      </div>
                      <pre class="pr-body-prose">{d().pr.body}</pre>
                    </section>
                  </Show>

                  <For each={d().comments}>
                    {(c) => (
                      <article class="settings-card comment-card">
                        <div class="comment-head">
                          <div class="row-gap">
                            <Show when={c.authorAvatar}>
                              {(src) => <img src={src()} alt="" class="pr-mini-avatar" />}
                            </Show>
                            <span class="comment-author">@{c.authorLogin}</span>
                            <Show when={c.kind === "inline" && c.path}>
                              <button
                                type="button"
                                class="badge-muted mono"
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
                  <section class="settings-card stack-sm">
                    <div class="card-head-row">
                      <span class="card-title">
                        Add a comment or review as{" "}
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
