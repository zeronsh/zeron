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
  type GitHubPrCommitRef
} from "./admin-github";
import type { PrFileSummary } from "./pr-review-grade";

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
 * Strip line-number hunk headers (`@@ -a,b +c,d @@ ...`) and diff file metadata
 * while keeping EVERY surrounding context line (` `), added line (`+`), and
 * deleted line (`-`) verbatim.
 *
 * Keeping context lines is intentionally stricter than ignoring them: if the
 * new rebase target modified code adjacent to the PR's hunks, the context lines
 * change and the patch-ID will NOT match (triggering a real re-review).
 */
export const normalizeUnifiedPatch = (patch: string): string =>
  patch
    .replace(/\r\n/g, "\n")
    .split("\n")
    .filter(
      (line) =>
        !/^@@ -\d+(?:,\d+)? \+\d+(?:,\d+)? @@/.test(line) &&
        !line.startsWith("diff --git ") &&
        !line.startsWith("index ") &&
        !line.startsWith("--- ") &&
        !line.startsWith("+++ ")
    )
    .join("\n");

/**
 * Compute a deterministic SHA-256 canonical patch ID for a list of changed files.
 * Fails closed (`null`) if the file list is empty or if any modified file lacks
 * a text patch (binary file or GitHub API truncation).
 */
export const computeFilesPatchId = async (files: readonly PrFileSummary[]): Promise<string | null> => {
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
    if (normalized.trim().length === 0) {
      // Empty patch provides no verifiable file content diff — fail closed.
      return null;
    }
    const renameFrom = f.previousFilename ? `${f.previousFilename} -> ` : "";
    blocks.push(`FILE ${f.status} ${renameFrom}${f.filename}\n${normalized}`);
  }

  return sha256Hex(blocks.join("\n---FILE---\n"));
};

const computeCommitFingerprints = async (
  token: string,
  repo: string,
  commits: readonly GitHubPrCommitRef[]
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
        const res = await fetchCommitFiles(token, repo, c.sha);
        if (!res.ok) return { ok: false as const, reason: res.error };
        const patchId = await computeFilesPatchId(res.files);
        if (!patchId) {
          return {
            ok: false as const,
            reason: `commit ${c.sha.slice(0, 8)} has binary/omitted patch or empty diff`
          };
        }
        return {
          ok: true as const,
          index: i + offset,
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
  options?: { readonly expectedHeadSha?: string }
): Promise<PrRebaseSignature> => {
  const [commitsRes, filesRes] = await Promise.all([
    listPullRequestCommits(token, repo, prNumber, MAX_REBASE_COMMITS),
    existingFiles
      ? Promise.resolve({ ok: true as const, files: existingFiles })
      : listPullRequestFilesChecked(token, repo, prNumber)
  ]);

  const diffPatchId = filesRes.ok ? await computeFilesPatchId(filesRes.files) : null;
  if (!diffPatchId) {
    return {
      diffPatchId: null,
      commitPatchIds: [],
      incompleteReason: filesRes.ok
        ? "PR diff contains binary or truncated patches"
        : filesRes.error
    };
  }
  if (!commitsRes.ok) {
    return {
      diffPatchId,
      commitPatchIds: [],
      incompleteReason: commitsRes.error
    };
  }

  if (options?.expectedHeadSha) {
    const tipSha = commitsRes.commits[commitsRes.commits.length - 1]?.sha;
    if (!tipSha || tipSha !== options.expectedHeadSha) {
      return {
        diffPatchId: null,
        commitPatchIds: [],
        incompleteReason: "PR head SHA changed while computing rebase signature"
      };
    }
  }

  const fps = await computeCommitFingerprints(token, repo, commitsRes.commits);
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
 * recorded before `diff_patch_id` / `commit_patch_ids_json` columns existed.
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
  const diffPatchId = await computeFilesPatchId(cmp.files);
  if (!diffPatchId) {
    return {
      diffPatchId: null,
      commitPatchIds: [],
      incompleteReason: "Prior PR compare diff contains binary or truncated patches"
    };
  }
  const fps = await computeCommitFingerprints(token, repo, cmp.commits);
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
