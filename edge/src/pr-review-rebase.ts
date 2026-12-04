/**
 * Commit-level and diff-level canonical patch-ID fingerprinting for safely
 * carrying PR reviews across patch-identical rebases (`git patch-id --stable`
 * semantics over the GitHub REST API, fail-closed on any missing/truncated patch).
 */
import {
  compareRepoCommits,
  fetchCommitFiles,
  listPullRequestCommits,
  listPullRequestFilesChecked,
  resolveGitTreeFileModes,
  type GitHubPrCommitRef
} from "./admin-github";
import type { PrFileSummary, ReviewFinding } from "./pr-review-grade";

export interface CommitPatchFingerprint {
  readonly sha: string;
  readonly patchId: string;
  readonly subject: string;
  readonly fileCount: number;
}

export interface PrRebaseSignature {
  readonly diffPatchId: string | null;
  readonly commitPatchIds: readonly CommitPatchFingerprint[];
  readonly incompleteReason?: string;
}

export type RebaseVerificationResult =
  | {
      readonly identical: true;
      readonly matchedCommits: number;
      readonly diffPatchId: string;
    }
  | {
      readonly identical: false;
      readonly reason: string;
    };

const MAX_REBASE_COMMITS = 30;
const MAX_PR_FILES_FOR_PATCH_ID = 299;

const sha256Hex = async (text: string): Promise<string> => {
  const bytes = new TextEncoder().encode(text);
  const digest = await crypto.subtle.digest("SHA-256", bytes);
  return Array.from(new Uint8Array(digest))
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
};

/**
 * Strip file-header preamble metadata ONLY outside unified diff hunks and normalize
 * `@@ -a,b +c,d @@` line-number headers to `@@`, while keeping EVERY hunk line
 * (context ` `, added `+`, deleted `-`, no-newline `\`) verbatim — including added or
 * deleted content lines that happen to start with `--- ` or `+++ `.
 *
 * Keeping context lines is intentionally stricter than ignoring them: if the
 * new rebase target modified code adjacent to the PR's hunks, the context lines
 * change and the patch-ID will NOT match (triggering a real re-review).
 */
export const normalizeUnifiedPatch = (patch: string): string => {
  const lines = patch.replace(/\r\n/g, "\n").split("\n");
  const out: string[] = [];
  let inHunk = false;
  for (const line of lines) {
    if (/^@@ -\d+(?:,\d+)? \+\d+(?:,\d+)? @@/.test(line)) {
      inHunk = true;
      out.push("@@");
      continue;
    }
    if (!inHunk) {
      if (
        line.startsWith("diff --git ") ||
        line.startsWith("index ") ||
        line.startsWith("--- ") ||
        line.startsWith("+++ ")
      ) {
        continue;
      }
      out.push(line);
      continue;
    }
    out.push(line);
  }
  return out.join("\n");
};

const hasVerifiableHunkContent = (normalizedPatch: string): boolean =>
  normalizedPatch
    .split("\n")
    .some((line) => line.startsWith("+") || line.startsWith("-") || line.startsWith(" "));

/**
 * Compute a deterministic SHA-256 canonical patch ID (`v2:<hex>`) for a list of changed files.
 * Fails closed (`null`) if the file list is empty, if any file lacks verifiable hunk content
 * (binary file, mode-only diff, or GitHub API truncation), or (when `requireModes` is true)
 * if verified Git tree file modes are unavailable.
 */
export const computeFilesPatchId = async (
  files: readonly PrFileSummary[],
  options?: { readonly requireModes?: boolean }
): Promise<string | null> => {
  if (files.length === 0 || files.length > MAX_PR_FILES_FOR_PATCH_ID) return null;

  const sorted = [...files].sort(
    (a, b) =>
      a.filename.localeCompare(b.filename) ||
      (a.previousFilename ?? "").localeCompare(b.previousFilename ?? "") ||
      a.status.localeCompare(b.status)
  );

  const blocks: string[] = [];
  for (const f of sorted) {
    if (typeof f.patch !== "string") {
      // Binary file, mode-only change, or huge patch omitted by GitHub API — fail closed.
      return null;
    }
    const normalized = normalizeUnifiedPatch(f.patch);
    if (!hasVerifiableHunkContent(normalized)) {
      // Empty patch provides no verifiable file content diff — fail closed.
      return null;
    }
    const includeMode = options?.requireModes || f.oldMode !== undefined || f.newMode !== undefined;
    if (options?.requireModes) {
      const status = f.status.toLowerCase();
      if (status === "added") {
        if (!f.newMode) return null;
      } else if (status === "removed") {
        if (!f.oldMode) return null;
      } else {
        if (!f.oldMode || !f.newMode) return null;
      }
    }
    const modeLine = includeMode ? `\nMODE ${f.oldMode ?? "none"} -> ${f.newMode ?? "none"}` : "";
    const renameFrom = f.previousFilename ? `${f.previousFilename} -> ` : "";
    blocks.push(`FILE ${f.status} ${renameFrom}${f.filename}${modeLine}\n${normalized}`);
  }

  return `v2:${await sha256Hex(blocks.join("\n---FILE---\n"))}`;
};

const attachFileModesForDiff = async (
  token: string,
  repo: string,
  oldRefSha: string,
  newRefSha: string,
  files: readonly PrFileSummary[]
): Promise<
  | { readonly ok: true; readonly files: readonly PrFileSummary[] }
  | { readonly ok: false; readonly error: string }
> => {
  if (!oldRefSha || !newRefSha) {
    return { ok: false, error: "Missing base or head SHA for file mode verification" };
  }
  const oldPaths: string[] = [];
  const newPaths: string[] = [];
  for (const f of files) {
    const status = f.status.toLowerCase();
    if (status !== "added") {
      oldPaths.push(f.previousFilename ?? f.filename);
    }
    if (status !== "removed") {
      newPaths.push(f.filename);
    }
  }
  const [oldModesRes, newModesRes] = await Promise.all([
    resolveGitTreeFileModes(token, repo, oldRefSha, oldPaths),
    resolveGitTreeFileModes(token, repo, newRefSha, newPaths)
  ]);
  if (!oldModesRes.ok) return oldModesRes;
  if (!newModesRes.ok) return newModesRes;

  const enriched: PrFileSummary[] = files.map((f) => {
    const status = f.status.toLowerCase();
    const oldPath = (f.previousFilename ?? f.filename).replace(/^\/+/, "");
    const newPath = f.filename.replace(/^\/+/, "");
    const oldMode = status === "added" ? null : (oldModesRes.modes.get(oldPath) ?? null);
    const newMode = status === "removed" ? null : (newModesRes.modes.get(newPath) ?? null);
    return { ...f, oldMode, newMode };
  });
  return { ok: true, files: enriched };
};

const computeCommitFingerprints = async (
  token: string,
  repo: string,
  commits: readonly GitHubPrCommitRef[],
  baseSha?: string
): Promise<
  | { readonly ok: true; readonly fingerprints: readonly CommitPatchFingerprint[] }
  | { readonly ok: false; readonly reason: string }
> => {
  if (commits.length === 0) {
    return { ok: false, reason: "no_commits" };
  }
  if (commits.length > MAX_REBASE_COMMITS) {
    return { ok: false, reason: `too_many_commits (${commits.length} > ${MAX_REBASE_COMMITS})` };
  }

  const fingerprints: CommitPatchFingerprint[] = new Array(commits.length);
  const batchSize = 5;

  for (let i = 0; i < commits.length; i += batchSize) {
    const slice = commits.slice(i, i + batchSize);
    const results = await Promise.all(
      slice.map(async (c, offset) => {
        const idx = i + offset;
        const res = await fetchCommitFiles(token, repo, c.sha);
        if (!res.ok) return { ok: false as const, reason: res.error };
        if (res.parentShas.length > 1) {
          return {
            ok: false as const,
            reason: `commit ${c.sha.slice(0, 8)} is a merge commit; rebase carry requires linear commits`
          };
        }
        const parentSha = res.parentShas[0] ?? (idx === 0 ? baseSha : commits[idx - 1]?.sha) ?? "";
        if (!parentSha) {
          return {
            ok: false as const,
            reason: `commit ${c.sha.slice(0, 8)} is missing parent SHA for mode verification`
          };
        }
        const withModes = await attachFileModesForDiff(token, repo, parentSha, c.sha, res.files);
        if (!withModes.ok) {
          return {
            ok: false as const,
            reason: `commit ${c.sha.slice(0, 8)} mode verification unavailable: ${withModes.error}`
          };
        }
        const patchId = await computeFilesPatchId(withModes.files, { requireModes: true });
        if (!patchId) {
          return {
            ok: false as const,
            reason: `commit ${c.sha.slice(0, 8)} has binary/omitted patch, missing mode, or empty diff`
          };
        }
        return {
          ok: true as const,
          index: idx,
          fp: {
            sha: c.sha,
            patchId,
            subject: c.subject || res.subject,
            fileCount: res.files.length
          }
        };
      })
    );
    for (const r of results) {
      if (!r.ok) return { ok: false, reason: r.reason };
      fingerprints[r.index] = r.fp;
    }
  }

  return { ok: true, fingerprints };
};

export const computePrRebaseSignature = async (
  token: string,
  repo: string,
  prNumber: number,
  existingFiles?: readonly PrFileSummary[],
  options?: {
    readonly expectedHeadSha?: string;
    readonly baseSha?: string;
    readonly expectedFileCount?: number;
  }
): Promise<PrRebaseSignature> => {
  if (
    existingFiles &&
    typeof options?.expectedFileCount === "number" &&
    existingFiles.length !== options.expectedFileCount
  ) {
    return {
      diffPatchId: null,
      commitPatchIds: [],
      incompleteReason: `Incomplete PR file list (${existingFiles.length} of ${options.expectedFileCount})`
    };
  }

  const [commitsRes, filesRes] = await Promise.all([
    listPullRequestCommits(token, repo, prNumber, MAX_REBASE_COMMITS),
    existingFiles
      ? Promise.resolve({ ok: true as const, files: existingFiles })
      : listPullRequestFilesChecked(token, repo, prNumber, 10, options?.expectedFileCount)
  ]);

  if (!filesRes.ok) {
    return {
      diffPatchId: null,
      commitPatchIds: [],
      incompleteReason: filesRes.error
    };
  }
  if (!commitsRes.ok) {
    return {
      diffPatchId: null,
      commitPatchIds: [],
      incompleteReason: commitsRes.error
    };
  }

  const tipSha = commitsRes.commits[commitsRes.commits.length - 1]?.sha ?? "";
  if (options?.expectedHeadSha && (!tipSha || tipSha !== options.expectedHeadSha)) {
    return {
      diffPatchId: null,
      commitPatchIds: [],
      incompleteReason: "PR head SHA changed while computing rebase signature"
    };
  }

  const headShaForModes = options?.expectedHeadSha || tipSha;
  const baseShaForModes = options?.baseSha || "";
  const withModes = await attachFileModesForDiff(token, repo, baseShaForModes, headShaForModes, filesRes.files);
  if (!withModes.ok) {
    return {
      diffPatchId: null,
      commitPatchIds: [],
      incompleteReason: `PR file mode metadata unavailable: ${withModes.error}`
    };
  }

  const diffPatchId = await computeFilesPatchId(withModes.files, { requireModes: true });
  if (!diffPatchId) {
    return {
      diffPatchId: null,
      commitPatchIds: [],
      incompleteReason: "PR diff contains binary, mode-incomplete, or truncated patches"
    };
  }

  const fps = await computeCommitFingerprints(token, repo, commitsRes.commits, baseShaForModes);
  if (!fps.ok) {
    return {
      diffPatchId,
      commitPatchIds: [],
      incompleteReason: fps.reason
    };
  }

  return {
    diffPatchId,
    commitPatchIds: fps.fingerprints
  };
};

/**
 * Fallback signature builder using GitHub Compare API for prior reviews
 * recorded before `diff_patch_id` / `commit_patch_ids_json` columns (or v2 mode hashes) existed.
 */
export const computeCompareRebaseSignature = async (
  token: string,
  repo: string,
  baseSha: string,
  headSha: string
): Promise<PrRebaseSignature> => {
  if (!baseSha || !headSha) {
    return { diffPatchId: null, commitPatchIds: [], incompleteReason: "missing_base_or_head_sha" };
  }
  const cmp = await compareRepoCommits(token, repo, baseSha, headSha, MAX_REBASE_COMMITS);
  if (!cmp.ok) {
    return { diffPatchId: null, commitPatchIds: [], incompleteReason: cmp.error };
  }
  const withModes = await attachFileModesForDiff(token, repo, baseSha, headSha, cmp.files);
  if (!withModes.ok) {
    return {
      diffPatchId: null,
      commitPatchIds: [],
      incompleteReason: `Prior PR file mode metadata unavailable: ${withModes.error}`
    };
  }
  const diffPatchId = await computeFilesPatchId(withModes.files, { requireModes: true });
  if (!diffPatchId) {
    return {
      diffPatchId: null,
      commitPatchIds: [],
      incompleteReason: "Prior PR compare diff contains binary, mode-incomplete, or truncated patches"
    };
  }
  const fps = await computeCommitFingerprints(token, repo, cmp.commits, baseSha);
  if (!fps.ok) {
    return { diffPatchId, commitPatchIds: [], incompleteReason: fps.reason };
  }
  return {
    diffPatchId,
    commitPatchIds: fps.fingerprints
  };
};

/**
 * Verify that every commit in `current` has the exact same canonical patch-ID
 * in the exact same order as `prior`, AND that the aggregate PR diff patch-ID
 * is also identical.
 */
export const verifyPatchIdenticalRebase = (
  prior: PrRebaseSignature,
  current: PrRebaseSignature
): RebaseVerificationResult => {
  if (!prior.diffPatchId || !current.diffPatchId) {
    return {
      identical: false,
      reason: prior.incompleteReason ?? current.incompleteReason ?? "Missing canonical diff patch-ID"
    };
  }
  if (prior.diffPatchId !== current.diffPatchId) {
    return { identical: false, reason: "Aggregate PR diff patch changed after rebase" };
  }
  if (prior.commitPatchIds.length === 0 || current.commitPatchIds.length === 0) {
    return {
      identical: false,
      reason: prior.incompleteReason ?? current.incompleteReason ?? "Missing per-commit patch-IDs"
    };
  }
  if (prior.commitPatchIds.length !== current.commitPatchIds.length) {
    return {
      identical: false,
      reason: `Commit count changed (${prior.commitPatchIds.length} → ${current.commitPatchIds.length})`
    };
  }
  for (let i = 0; i < prior.commitPatchIds.length; i++) {
    const a = prior.commitPatchIds[i]!;
    const b = current.commitPatchIds[i]!;
    if (a.patchId !== b.patchId) {
      return {
        identical: false,
        reason: `Commit #${i + 1} patch changed (${a.sha.slice(0, 8)} → ${b.sha.slice(0, 8)})`
      };
    }
  }
  return {
    identical: true,
    matchedCommits: current.commitPatchIds.length,
    diffPatchId: current.diffPatchId
  };
};

interface ParsedPatchHunk {
  readonly oldStart: number;
  readonly oldCount: number;
  readonly newStart: number;
  readonly newCount: number;
  readonly normalizedBody: string;
}

const parseUnifiedPatchHunks = (patch: string): ParsedPatchHunk[] => {
  const lines = patch.replace(/\r\n/g, "\n").split("\n");
  const hunks: ParsedPatchHunk[] = [];
  let cur: { oldStart: number; oldCount: number; newStart: number; newCount: number; body: string[] } | null = null;
  for (const line of lines) {
    const m = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/.exec(line);
    if (m) {
      if (cur) {
        hunks.push({
          oldStart: cur.oldStart,
          oldCount: cur.oldCount,
          newStart: cur.newStart,
          newCount: cur.newCount,
          normalizedBody: cur.body.join("\n")
        });
      }
      cur = {
        oldStart: Number(m[1]),
        oldCount: m[2] !== undefined ? Number(m[2]) : 1,
        newStart: Number(m[3]),
        newCount: m[4] !== undefined ? Number(m[4]) : 1,
        body: []
      };
      continue;
    }
    if (cur) {
      cur.body.push(line);
    }
  }
  if (cur) {
    hunks.push({
      oldStart: cur.oldStart,
      oldCount: cur.oldCount,
      newStart: cur.newStart,
      newCount: cur.newCount,
      normalizedBody: cur.body.join("\n")
    });
  }
  return hunks;
};

/**
 * Remap carried finding line numbers from the prior PR diff's hunks onto the rebased PR diff's
 * corresponding hunks. Fails closed (`ok: false`) whenever a finding's location cannot be mapped
 * unambiguously (e.g. an off-diff finding in a file whose hunk coordinates shifted, or missing patches),
 * so a carried review never attaches stale line numbers to the new head SHA.
 */
export const remapCarriedFindingsForRebase = (
  priorFindings: readonly ReviewFinding[],
  priorFiles: readonly PrFileSummary[],
  currentFiles: readonly PrFileSummary[]
):
  | { readonly ok: true; readonly findings: readonly ReviewFinding[] }
  | { readonly ok: false; readonly reason: string } => {
  if (priorFindings.length === 0) {
    return { ok: true, findings: [] };
  }

  const priorByPath = new Map<string, PrFileSummary>();
  for (const f of priorFiles) priorByPath.set(f.filename, f);
  const currentByPath = new Map<string, PrFileSummary>();
  for (const f of currentFiles) currentByPath.set(f.filename, f);

  const hunksCache = new Map<string, { prior: ParsedPatchHunk[]; current: ParsedPatchHunk[] }>();
  const getMatchedHunks = (
    path: string
  ): { ok: true; prior: ParsedPatchHunk[]; current: ParsedPatchHunk[] } | { ok: false; reason: string } => {
    const cached = hunksCache.get(path);
    if (cached) return { ok: true, ...cached };
    const pf = priorByPath.get(path);
    const cf = currentByPath.get(path);
    if (!pf || !cf || typeof pf.patch !== "string" || typeof cf.patch !== "string") {
      return { ok: false, reason: `Cannot map finding location in '${path}' across rebase (missing diff patch).` };
    }
    const pHunks = parseUnifiedPatchHunks(pf.patch);
    const cHunks = parseUnifiedPatchHunks(cf.patch);
    if (pHunks.length === 0 || pHunks.length !== cHunks.length) {
      return { ok: false, reason: `Cannot map finding location in '${path}' across rebase (hunk structure mismatch).` };
    }
    for (let i = 0; i < pHunks.length; i++) {
      if (
        pHunks[i]!.normalizedBody !== cHunks[i]!.normalizedBody ||
        pHunks[i]!.newCount !== cHunks[i]!.newCount
      ) {
        return { ok: false, reason: `Cannot map finding location in '${path}' across rebase (hunk content changed).` };
      }
    }
    hunksCache.set(path, { prior: pHunks, current: cHunks });
    return { ok: true, prior: pHunks, current: cHunks };
  };

  const remapLocation = (
    path: string,
    line: number
  ): { readonly ok: true; readonly line: number } | { readonly ok: false; readonly reason: string } => {
    const matched = getMatchedHunks(path);
    if (!matched.ok) return matched;
    const { prior: pHunks, current: cHunks } = matched;

    for (let i = 0; i < pHunks.length; i++) {
      const ph = pHunks[i]!;
      const ch = cHunks[i]!;
      const phEnd = ph.newStart + Math.max(1, ph.newCount) - 1;
      if (line >= ph.newStart && line <= phEnd) {
        return { ok: true, line: ch.newStart + (line - ph.newStart) };
      }
    }

    // Off-diff line in a changed file: only safe to keep unchanged if ZERO hunk coordinates shifted in this file.
    const zeroShift = pHunks.every(
      (ph, idx) =>
        ph.oldStart === cHunks[idx]!.oldStart &&
        ph.oldCount === cHunks[idx]!.oldCount &&
        ph.newStart === cHunks[idx]!.newStart &&
        ph.newCount === cHunks[idx]!.newCount
    );
    if (!zeroShift) {
      return {
        ok: false,
        reason: `Finding at ${path}:${line} lies outside shifted hunks and cannot be remapped unambiguously across rebase.`
      };
    }
    return { ok: true, line };
  };

  const remapped: ReviewFinding[] = [];
  for (const finding of priorFindings) {
    const primary = remapLocation(finding.path, finding.line);
    if (!primary.ok) return primary;

    let remappedAlsoAt = finding.alsoAt;
    if (finding.alsoAt && finding.alsoAt.length > 0) {
      const nextAlsoAt: { readonly path: string; readonly line: number }[] = [];
      let alsoChanged = false;
      for (const loc of finding.alsoAt) {
        const mappedLoc = remapLocation(loc.path, loc.line);
        if (!mappedLoc.ok) return mappedLoc;
        if (mappedLoc.line !== loc.line) alsoChanged = true;
        nextAlsoAt.push(mappedLoc.line === loc.line ? loc : { path: loc.path, line: mappedLoc.line });
      }
      if (alsoChanged) remappedAlsoAt = nextAlsoAt;
    }

    if (primary.line === finding.line && remappedAlsoAt === finding.alsoAt) {
      remapped.push(finding);
    } else {
      remapped.push({
        ...finding,
        line: primary.line,
        ...(remappedAlsoAt ? { alsoAt: remappedAlsoAt } : {})
      });
    }
  }

  return { ok: true, findings: remapped };
};
