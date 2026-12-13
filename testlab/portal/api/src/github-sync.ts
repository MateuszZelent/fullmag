import { inflateRawSync } from "node:zlib";

import type {
  CiIngestRunRequest,
  CommitDiffRecord,
  LabRunRecord,
  RemoteRefRecord,
  TargetRefKind,
} from "@testlab/contracts";
import { TestLabError, ValidationError, type TestLabStore } from "@testlab/orchestration";

const COMMIT_SHA_RE = /^[0-9a-f]{40}$/i;
const MAX_ZIP_DOWNLOAD_BYTES = 10 * 1024 * 1024; // 10 MiB hard cap on CI artifact ZIP download
const MAX_ZIP_ENTRIES = 64;
const MAX_ZIP_ENTRY_BYTES = 2 * 1024 * 1024; // 2 MiB per JSON report entry
const MAX_ZIP_TOTAL_BYTES = 8 * 1024 * 1024; // 8 MiB cumulative uncompressed output

// Older provisioners silently truncated git diff --name-only at this many characters.
// At the boundary, wait for a full remote snapshot instead of trusting a partial list.
const LEGACY_GIT_DIFF_CAPTURE_CHARS = 256 * 1024;

export interface GitHubRemoteSyncConfig {
  readonly repo: string;
  readonly token: string | null;
  readonly syncIntervalS: number;
}

export interface GitHubRemoteSyncOptions {
  readonly store: TestLabStore;
  readonly config: GitHubRemoteSyncConfig;
  readonly fetchImpl?: typeof fetch;
  readonly onIngestedRun?: (run: LabRunRecord) => Promise<void> | void;
  readonly extraDiffRefName?: string;
  readonly getExtraDiffBaseShas?: () => readonly string[];
  readonly resolveTruncatedDiffViaFastRpc?: (
    baseSha: string,
    headSha: string,
  ) => Promise<readonly string[] | null>;
}

export interface ResolvedTargetRevision {
  readonly target_ref_kind: TargetRefKind;
  readonly requested_ref: string | null;
  readonly target_checkout: string | null;
  readonly target_commit: string | null;
  readonly target_dirty: boolean;
  readonly requested_node_id: string | null;
  readonly source: "github_api" | "cached_remote" | "direct_sha" | "runner_node";
}

export interface RemoteSyncSummary {
  readonly synced_at: string;
  readonly repo: string;
  readonly github_configured: boolean;
  readonly refs_synced: number;
  readonly prs_synced: number;
  readonly diffs_synced: number;
  readonly ci_reports_ingested: number;
  readonly errors: readonly string[];
}

/**
 * Minimal zero-dependency ZIP reader for GitHub Actions `fullmagvalid-report-*` artifacts.
 * Supports Store (method 0) and Deflate (method 8) entries via `node:zlib`.
 */
export function extractJsonFilesFromZip(zipBuf: Buffer): Array<{ name: string; content: string }> {
  const results: Array<{ name: string; content: string }> = [];
  // Find End of Central Directory (EOCD) signature 0x06054b50 from the end of the buffer.
  let eocdOffset = -1;
  for (let i = zipBuf.length - 22; i >= Math.max(0, zipBuf.length - 65557); i -= 1) {
    if (zipBuf.readUInt32LE(i) === 0x06054b50) {
      eocdOffset = i;
      break;
    }
  }
  if (eocdOffset < 0) {
    return results;
  }

  const cdEntries = Math.min(zipBuf.readUInt16LE(eocdOffset + 10), MAX_ZIP_ENTRIES);
  const cdOffset = zipBuf.readUInt32LE(eocdOffset + 16);
  let pos = cdOffset;
  let totalUncompressedBytes = 0;

  for (let idx = 0; idx < cdEntries && pos + 46 <= zipBuf.length; idx += 1) {
    if (zipBuf.readUInt32LE(pos) !== 0x02014b50) break;
    const method = zipBuf.readUInt16LE(pos + 10);
    const compressedSize = zipBuf.readUInt32LE(pos + 20);
    const declaredUncompressedSize = zipBuf.readUInt32LE(pos + 24);
    const fileNameLen = zipBuf.readUInt16LE(pos + 28);
    const extraLen = zipBuf.readUInt16LE(pos + 30);
    const commentLen = zipBuf.readUInt16LE(pos + 32);
    const localHeaderOffset = zipBuf.readUInt32LE(pos + 42);
    const name = zipBuf.subarray(pos + 46, pos + 46 + fileNameLen).toString("utf8");
    pos += 46 + fileNameLen + extraLen + commentLen;

    if (!name.toLowerCase().endsWith(".json") || name.endsWith("/")) continue;
    if (declaredUncompressedSize > MAX_ZIP_ENTRY_BYTES) continue;
    if (localHeaderOffset + 30 > zipBuf.length) continue;
    if (zipBuf.readUInt32LE(localHeaderOffset) !== 0x04034b50) continue;

    const lNameLen = zipBuf.readUInt16LE(localHeaderOffset + 26);
    const lExtraLen = zipBuf.readUInt16LE(localHeaderOffset + 28);
    const dataStart = localHeaderOffset + 30 + lNameLen + lExtraLen;
    const dataEnd = dataStart + compressedSize;
    if (dataEnd > zipBuf.length) continue;
    const rawSlice = zipBuf.subarray(dataStart, dataEnd);

    try {
      let decoded: Buffer | null = null;
      if (method === 0) {
        if (rawSlice.length > MAX_ZIP_ENTRY_BYTES) continue;
        decoded = rawSlice;
      } else if (method === 8) {
        decoded = inflateRawSync(rawSlice, { maxOutputLength: MAX_ZIP_ENTRY_BYTES });
      }
      if (decoded) {
        if (totalUncompressedBytes + decoded.length > MAX_ZIP_TOTAL_BYTES) {
          break;
        }
        totalUncompressedBytes += decoded.length;
        results.push({ name, content: decoded.toString("utf8") });
      }
    } catch {
      // Ignore corrupt or oversized zip entry (fail-safe against ZIP bombs)
    }
  }
  return results;
}

function isAllowedGitHubArchiveUrl(rawUrl: string, repo: string): boolean {
  try {
    const parsed = new URL(rawUrl);
    return (
      parsed.protocol === "https:" &&
      parsed.hostname === "api.github.com" &&
      parsed.pathname.startsWith(`/repos/${repo}/actions/artifacts/`)
    );
  } catch {
    return false;
  }
}

async function readBoundedResponseBuffer(res: Response, maxBytes: number): Promise<Buffer> {
  const contentLengthHeader = res.headers.get("content-length");
  if (contentLengthHeader) {
    const declared = Number(contentLengthHeader);
    if (Number.isFinite(declared) && declared > maxBytes) {
      throw new Error(`Artifact ZIP exceeds ${maxBytes} byte safety limit (Content-Length=${declared})`);
    }
  }
  if (!res.body) {
    const buf = Buffer.from(await res.arrayBuffer());
    if (buf.length > maxBytes) {
      throw new Error(`Artifact ZIP exceeds ${maxBytes} byte safety limit`);
    }
    return buf;
  }
  const reader = res.body.getReader();
  const chunks: Buffer[] = [];
  let total = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (!value) continue;
      total += value.byteLength;
      if (total > maxBytes) {
        await reader.cancel();
        throw new Error(`Artifact ZIP stream exceeded ${maxBytes} byte safety limit`);
      }
      chunks.push(Buffer.from(value));
    }
  } finally {
    reader.releaseLock();
  }
  return Buffer.concat(chunks, total);
}

export class GitHubRemoteSync {
  private readonly store: TestLabStore;
  private readonly config: GitHubRemoteSyncConfig;
  private readonly fetchImpl: typeof fetch;
  private onIngestedRunCb: ((run: LabRunRecord) => Promise<void> | void) | null;
  private readonly extraDiffRefName?: string;
  private readonly getExtraDiffBaseShas: (() => readonly string[]) | null;
  private readonly resolveTruncatedDiffViaFastRpc:
    | ((baseSha: string, headSha: string) => Promise<readonly string[] | null>)
    | null;
  private readonly processedArtifactIds = new Set<number>();
  private readonly checkedCompletedRuns = new Set<string>();
  private lastSyncSummary: RemoteSyncSummary | null = null;
  private syncInFlight: Promise<RemoteSyncSummary> | null = null;

  constructor(options: GitHubRemoteSyncOptions) {
    this.store = options.store;
    this.config = options.config;
    this.fetchImpl = options.fetchImpl ?? fetch;
    this.onIngestedRunCb = options.onIngestedRun ?? null;
    this.extraDiffRefName = options.extraDiffRefName;
    this.getExtraDiffBaseShas = options.getExtraDiffBaseShas ?? null;
    this.resolveTruncatedDiffViaFastRpc = options.resolveTruncatedDiffViaFastRpc ?? null;
  }

  setOnIngestedRun(cb: ((run: LabRunRecord) => Promise<void> | void) | null): void {
    this.onIngestedRunCb = cb;
  }

  get repo(): string {
    return this.config.repo;
  }

  get configured(): boolean {
    return Boolean(this.config.token);
  }

  get lastSummary(): RemoteSyncSummary | null {
    return this.lastSyncSummary;
  }

  private headers(): Record<string, string> {
    const out: Record<string, string> = {
      Accept: "application/vnd.github+json",
      "User-Agent": "FullMagValid-Hub",
      "X-GitHub-Api-Version": "2022-11-28",
    };
    if (this.config.token) {
      out.Authorization = `Bearer ${this.config.token}`;
    }
    return out;
  }

  private async ghGetJson<T>(route: string): Promise<T> {
    const res = await this.fetchImpl(`https://api.github.com${route}`, {
      method: "GET",
      headers: this.headers(),
      signal: AbortSignal.timeout(12_000),
    });
    if (!res.ok) {
      const txt = await res.text().catch(() => "");
      throw new Error(`GitHub GET ${route} -> HTTP ${res.status}: ${txt.slice(0, 200)}`);
    }
    return (await res.json()) as T;
  }

  async syncRemoteRefs(): Promise<{ refsSynced: number; refsChanged: number; prsSynced: number; errors: string[] }> {
    const errors: string[] = [];
    let refsSynced = 0;
    let prsSynced = 0;

    if (!this.config.token) {
      return { refsSynced: 0, refsChanged: 0, prsSynced: 0, errors };
    }

    const batch: Array<{
      readonly ref_name: string;
      readonly ref_kind: "branch" | "pr";
      readonly commit_sha: string;
      readonly commit_date?: string | null;
      readonly commit_title?: string | null;
      readonly pr_number?: number | null;
      readonly pr_title?: string | null;
      readonly pr_base_ref?: string | null;
      readonly source: "github_api";
    }> = [];

    // The Hub target can be outside the first page of branches. Resolve it
    // directly, just once for installations that track the default master.
    const tracked = new Set(["master", this.extraDiffRefName ?? "master"]);
    for (const branch of tracked) {
      try {
        const branchCommit = await this.ghGetJson<{
          sha: string;
          commit?: {
            message?: string;
            committer?: { date?: string };
            author?: { date?: string };
          };
        }>(`/repos/${this.config.repo}/commits/${encodeURIComponent(branch)}`);
        if (branchCommit?.sha && COMMIT_SHA_RE.test(branchCommit.sha)) {
          const title = (branchCommit.commit?.message ?? "").split(/\r?\n/)[0] ?? null;
          const commitDate =
            branchCommit.commit?.committer?.date ?? branchCommit.commit?.author?.date ?? null;
          batch.push({
            ref_name: branch,
            ref_kind: "branch",
            commit_sha: branchCommit.sha,
            commit_date: commitDate,
            commit_title: title,
            source: "github_api",
          });
          refsSynced += 1;
        }
      } catch (err) {
        errors.push(`${branch}: ${err instanceof Error ? err.message : String(err)}`);
      }
    }

    // 2. Fetch tracked branches
    try {
      const branches = await this.ghGetJson<
        Array<{ name: string; commit?: { sha?: string } }>
      >(`/repos/${this.config.repo}/branches?per_page=25`);
      if (Array.isArray(branches)) {
        for (const br of branches) {
          const sha = br.commit?.sha?.trim();
          if (!br.name || !sha || !COMMIT_SHA_RE.test(sha)) continue;
          if (batch.some((ref) => ref.ref_name === br.name)) continue; // already synced with commit_date/title
          batch.push({
            ref_name: br.name,
            ref_kind: "branch",
            commit_sha: sha,
            source: "github_api",
          });
          refsSynced += 1;
        }
      }
    } catch (err) {
      errors.push(`branches: ${err instanceof Error ? err.message : String(err)}`);
    }

    // 3. Fetch open pull requests
    let openPrNames: string[] | null = null;
    try {
      const pulls = await this.ghGetJson<
        Array<{
          number: number;
          title?: string;
          head?: { sha?: string; ref?: string };
          base?: { ref?: string };
          updated_at?: string;
        }>
      >(`/repos/${this.config.repo}/pulls?state=open&per_page=100`);
      if (Array.isArray(pulls)) {
        const names: string[] = [];
        for (const pr of pulls) {
          const sha = pr.head?.sha?.trim();
          if (!pr.number || !sha || !COMMIT_SHA_RE.test(sha)) continue;
          const refName = `pr/${pr.number}`;
          names.push(refName);
          batch.push({
            ref_name: refName,
            ref_kind: "pr",
            commit_sha: sha,
            commit_date: pr.updated_at ?? null,
            commit_title: pr.head?.ref ?? null,
            pr_number: pr.number,
            pr_title: pr.title ?? null,
            pr_base_ref: pr.base?.ref ?? "master",
            source: "github_api",
          });
          prsSynced += 1;
        }
        // Only prune closed PR refs when we received the complete page (avoid false pruning on >100 open PRs).
        if (pulls.length < 100) {
          openPrNames = names;
        }
      }
    } catch (err) {
      errors.push(`pulls: ${err instanceof Error ? err.message : String(err)}`);
    }

    const batchRes = this.store.upsertRemoteRefsBatch(batch, { emitEvent: false });
    if (openPrNames !== null) {
      this.store.pruneClosedRemotePrs(openPrNames);
    }

    return { refsSynced, refsChanged: batchRes.changed, prsSynced, errors };
  }

  async compareCommits(baseSha: string, headSha: string): Promise<CommitDiffRecord | null> {
    const base = baseSha.trim().toLowerCase();
    const head = headSha.trim().toLowerCase();
    if (!COMMIT_SHA_RE.test(base) || !COMMIT_SHA_RE.test(head)) return null;

    const cached = this.store.getCommitDiff(base, head);
    if (cached) return cached;
    if (!this.config.token) return null;

    try {
      const data = await this.ghGetJson<{
        status?: string;
        ahead_by?: number;
        behind_by?: number;
        files?: Array<{ filename?: string }>;
      }>(`/repos/${this.config.repo}/compare/${base}...${head}`);

      let changedFiles = Array.isArray(data.files)
        ? data.files.map((f) => String(f.filename ?? "").trim()).filter(Boolean)
        : [];
      // GitHub compare API truncates `files` at 300 entries; delegate `git_diff_files` over `fast_rpc`
      // when an outbound provisioner is online, and fail closed to "unknown" if unavailable so
      // impacted scenarios are never misclassified as `stale_unrelated`.
      let filesTruncated = changedFiles.length >= 300;
      let diffSource: CommitDiffRecord["source"] = "github_api";
      if (filesTruncated && this.resolveTruncatedDiffViaFastRpc) {
        try {
          const rpcFiles = await this.resolveTruncatedDiffViaFastRpc(base, head);
          if (Array.isArray(rpcFiles)) {
            const paths = rpcFiles.map((f) => String(f ?? "").trim()).filter(Boolean);
            const capturedChars = paths.reduce((total, file) => total + file.length + 1, 0);
            if (paths.length >= changedFiles.length && capturedChars < LEGACY_GIT_DIFF_CAPTURE_CHARS) {
              changedFiles = paths;
              filesTruncated = false;
              diffSource = "provisioner_git";
            }
          }
        } catch {
          // Fail closed to "unknown" when no provisioner is online or fast_rpc errors
        }
      }
      const status: CommitDiffRecord["status"] = filesTruncated
        ? "unknown"
        : data.status === "ahead" ||
            data.status === "behind" ||
            data.status === "diverged" ||
            data.status === "identical"
          ? data.status
          : "unknown";
      // A provisioner may have supplied the complete result while the request was in flight.
      if (status === "unknown") {
        const current = this.store.getCommitDiff(base, head);
        if (current && current.status !== "unknown") return current;
      }
      return this.store.upsertCommitDiff({
        base_sha: base,
        head_sha: head,
        status,
        ahead_by: Number(data.ahead_by ?? 0),
        behind_by: Number(data.behind_by ?? 0),
        changed_files: changedFiles,
        source: diffSource,
      });
    } catch {
      return null;
    }
  }

  async syncMissingDiffs(refName = "master", maxPairs = 15): Promise<{ diffsSynced: number; errors: string[] }> {
    const errors: string[] = [];
    let diffsSynced = 0;
    if (!this.config.token) {
      return { diffsSynced: 0, errors };
    }
    // A Hub revision can also appear far down the scenario history. Reserve its
    // position before deduplicating so the batch limit cannot starve the updater.
    const pairs = new Map<string, { base_sha: string; head_sha: string }>();
    const remoteRef = this.store.getRemoteRef(this.extraDiffRefName ?? refName);
    if (remoteRef && this.getExtraDiffBaseShas) {
      const headSha = remoteRef.commit_sha.toLowerCase();
      for (const rawBase of this.getExtraDiffBaseShas()) {
        const base = rawBase.trim().toLowerCase();
        if (!COMMIT_SHA_RE.test(base) || base === headSha) continue;
        if (!this.store.getCommitDiff(base, headSha)) {
          pairs.set(`${base}..${headSha}`, { base_sha: base, head_sha: headSha });
        }
      }
    }
    for (const pair of this.store.getMissingDiffPairs(refName)) {
      pairs.set(`${pair.base_sha}..${pair.head_sha}`, pair);
    }
    for (const pair of [...pairs.values()].slice(0, maxPairs)) {
      try {
        const diff = await this.compareCommits(pair.base_sha, pair.head_sha);
        if (diff) diffsSynced += 1;
      } catch (err) {
        errors.push(`diff ${pair.base_sha.slice(0, 7)}..${pair.head_sha.slice(0, 7)}: ${err instanceof Error ? err.message : String(err)}`);
      }
    }
    return { diffsSynced, errors };
  }

  async syncCiArtifacts(maxRuns = 8): Promise<{ ingested: number; errors: string[] }> {
    const errors: string[] = [];
    let ingested = 0;
    if (!this.config.token) {
      return { ingested: 0, errors };
    }

    try {
      const runsPayload = await this.ghGetJson<{
        workflow_runs?: Array<{
          id: number;
          run_attempt?: number;
          head_sha?: string;
          head_branch?: string;
          html_url?: string;
          status?: string;
        }>;
      }>(`/repos/${this.config.repo}/actions/runs?status=completed&per_page=${maxRuns}`);

      const runs = Array.isArray(runsPayload.workflow_runs) ? runsPayload.workflow_runs : [];
      for (const wfRun of runs) {
        const runKey = `${wfRun.id}:${wfRun.run_attempt ?? 1}`;
        if (this.checkedCompletedRuns.has(runKey)) {
          continue;
        }
        try {
          const artifactsPayload = await this.ghGetJson<{
            artifacts?: Array<{
              id: number;
              name: string;
              expired?: boolean;
              archive_download_url?: string;
            }>;
          }>(`/repos/${this.config.repo}/actions/runs/${wfRun.id}/artifacts?per_page=30`);

          const matching = (artifactsPayload.artifacts ?? []).filter(
            (a) =>
              !a.expired &&
              typeof a.name === "string" &&
              a.name.startsWith("fullmagvalid-report-") &&
              !this.processedArtifactIds.has(a.id),
          );

          let runFullyProcessed = true;
          for (const art of matching) {
            if (!art.archive_download_url) continue;
            if (!isAllowedGitHubArchiveUrl(art.archive_download_url, this.config.repo)) {
              errors.push(`artifact ${art.id} (${art.name}): rejected untrusted archive_download_url origin`);
              continue;
            }
            const zipRes = await this.fetchImpl(art.archive_download_url, {
              method: "GET",
              headers: this.headers(),
              redirect: "follow",
              signal: AbortSignal.timeout(20_000),
            });
            if (!zipRes.ok) {
              runFullyProcessed = false;
              errors.push(`artifact ${art.id} (${art.name}): HTTP ${zipRes.status}`);
              continue;
            }
            const zipBuf = await readBoundedResponseBuffer(zipRes, MAX_ZIP_DOWNLOAD_BYTES);
            const jsonFiles = extractJsonFilesFromZip(zipBuf);
            let allOk = true;
            for (const file of jsonFiles) {
              try {
                const parsed = JSON.parse(file.content) as CiIngestRunRequest | CiIngestRunRequest[];
                const reports = Array.isArray(parsed) ? parsed : [parsed];
                for (const report of reports) {
                  if (!report || typeof report.scenario_id !== "string") continue;
                  const res = this.store.ingestExternalReport({
                    ...report,
                    provider: report.provider ?? "github_actions",
                    repo: report.repo ?? this.config.repo,
                    external_run_id: report.external_run_id ?? String(wfRun.id),
                    external_run_attempt: report.external_run_attempt ?? wfRun.run_attempt ?? 1,
                    external_job_url: report.external_job_url ?? wfRun.html_url ?? null,
                    ref_name: report.ref_name ?? wfRun.head_branch ?? null,
                    commit_sha: report.commit_sha ?? wfRun.head_sha ?? "",
                  });
                  if (!res.deduplicated) {
                    ingested += 1;
                    if (this.onIngestedRunCb) {
                      try {
                        await this.onIngestedRunCb(res.run);
                      } catch {
                        // Do not abort artifact ingestion if downstream issue notification fails.
                      }
                    }
                  }
                }
              } catch (err) {
                allOk = false;
                runFullyProcessed = false;
                errors.push(
                  `artifact ${art.name}/${file.name}: ${err instanceof Error ? err.message : String(err)}`,
                );
              }
            }
            if (allOk) {
              this.processedArtifactIds.add(art.id);
              // Keep bounded memory
              if (this.processedArtifactIds.size > 2000) {
                const first = this.processedArtifactIds.values().next().value;
                if (first !== undefined) this.processedArtifactIds.delete(first);
              }
            }
          }
          if (runFullyProcessed) {
            this.checkedCompletedRuns.add(runKey);
            if (this.checkedCompletedRuns.size > 2000) {
              const first = this.checkedCompletedRuns.values().next().value;
              if (first !== undefined) this.checkedCompletedRuns.delete(first);
            }
          }
        } catch (err) {
          const message = err instanceof Error ? err.message : String(err);
          errors.push(`run ${wfRun.id} artifacts: ${message}`);
          if (/timeout|aborted/i.test(message)) {
            break;
          }
        }
      }
    } catch (err) {
      errors.push(`actions/runs: ${err instanceof Error ? err.message : String(err)}`);
    }

    return { ingested, errors };
  }

  async syncAll(): Promise<RemoteSyncSummary> {
    if (this.syncInFlight) return this.syncInFlight;
    this.syncInFlight = (async () => {
      const refsRes = await this.syncRemoteRefs();
      const diffsRes = await this.syncMissingDiffs("master");
      const ciRes = await this.syncCiArtifacts();
      if (refsRes.refsChanged > 0 || diffsRes.diffsSynced > 0 || ciRes.ingested > 0) {
        this.store.notifyRemoteUpdated({
          refs_changed: refsRes.refsChanged,
          diffs_changed: diffsRes.diffsSynced,
          ci_reports_ingested: ciRes.ingested,
          source: "github_api",
        });
      }
      const summary: RemoteSyncSummary = {
        synced_at: new Date().toISOString(),
        repo: this.config.repo,
        github_configured: this.configured,
        refs_synced: refsRes.refsSynced,
        prs_synced: refsRes.prsSynced,
        diffs_synced: diffsRes.diffsSynced,
        ci_reports_ingested: ciRes.ingested,
        errors: [...refsRes.errors, ...diffsRes.errors, ...ciRes.errors],
      };
      this.lastSyncSummary = summary;
      return summary;
    })().finally(() => {
      this.syncInFlight = null;
    });
    return this.syncInFlight;
  }

  /**
   * Resolves an operator's target selection ONCE at enqueue time so every single run,
   * suite child, and pipeline stage pins the exact immutable 40-char commit SHA.
   */
  async resolveTargetRevision(input: {
    readonly target_ref_kind?: TargetRefKind | null;
    readonly target_ref?: string | null;
    readonly target_commit?: string | null;
    readonly target_checkout?: string | null;
    readonly target_node_id?: string | null;
    readonly target_dirty?: boolean;
  }): Promise<ResolvedTargetRevision> {
    const kind = input.target_ref_kind ?? null;
    const explicitSha =
      typeof input.target_commit === "string" && COMMIT_SHA_RE.test(input.target_commit.trim())
        ? input.target_commit.trim().toLowerCase()
        : null;

    if (kind === "commit_sha") {
      if (!explicitSha) {
        throw new ValidationError("Tryb 'commit_sha' wymaga pełnego 40-znakowego skrótu SHA commita.");
      }
      return {
        target_ref_kind: "commit_sha",
        requested_ref: input.target_ref?.trim() || explicitSha.slice(0, 8),
        target_checkout: input.target_checkout?.trim() || `sha:${explicitSha.slice(0, 12)}`,
        target_commit: explicitSha,
        target_dirty: false,
        requested_node_id: input.target_node_id?.trim() || null,
        source: "direct_sha",
      };
    }

    if (kind === "worktree") {
      const nodeId = input.target_node_id?.trim() || null;
      const checkoutId = input.target_checkout?.trim() || input.target_ref?.trim() || null;
      if (!checkoutId) {
        throw new ValidationError("Tryb 'worktree' wymaga wskazania checkout_id / worktree na stacji.");
      }
      const node = nodeId
        ? this.store.getRunnerNode(nodeId)
        : this.store.listRunnerNodes().find((n) => n.checkouts.some((c) => c.checkout_id === checkoutId)) ??
          null;
      const checkout = node?.checkouts.find((c) => c.checkout_id === checkoutId) ?? null;
      const sha =
        explicitSha ??
        (checkout?.commit_sha && COMMIT_SHA_RE.test(checkout.commit_sha)
          ? checkout.commit_sha.toLowerCase()
          : null);
      return {
        target_ref_kind: "worktree",
        requested_ref: checkout?.branch ?? checkoutId,
        target_checkout: checkoutId,
        target_commit: sha,
        target_dirty: input.target_dirty ?? Boolean(checkout?.dirty),
        requested_node_id: node?.node_id ?? nodeId,
        source: "runner_node",
      };
    }

    if (kind === "latest_remote_master" || kind === "branch") {
      const refName =
        kind === "latest_remote_master"
          ? "master"
          : (input.target_ref?.trim() || input.target_checkout?.trim() || "master");
      if (explicitSha) {
        return {
          target_ref_kind: kind,
          requested_ref: refName,
          target_checkout: refName,
          target_commit: explicitSha,
          target_dirty: false,
          requested_node_id: input.target_node_id?.trim() || null,
          source: "direct_sha",
        };
      }

      // 1. Live GitHub API resolution (if configured and not a pr/<n> ref already cached)
      if (this.config.token && !refName.startsWith("pr/")) {
        try {
          const data = await this.ghGetJson<{
            sha: string;
            commit?: { message?: string; committer?: { date?: string } };
          }>(`/repos/${this.config.repo}/commits/${encodeURIComponent(refName)}`);
          if (data?.sha && COMMIT_SHA_RE.test(data.sha)) {
            this.store.upsertRemoteRef({
              ref_name: refName,
              ref_kind: "branch",
              commit_sha: data.sha,
              commit_date: data.commit?.committer?.date ?? null,
              commit_title: (data.commit?.message ?? "").split(/\r?\n/)[0] ?? null,
              source: "github_api",
            });
            return {
              target_ref_kind: kind,
              requested_ref: refName,
              target_checkout: refName,
              target_commit: data.sha.toLowerCase(),
              target_dirty: false,
              requested_node_id: input.target_node_id?.trim() || null,
              source: "github_api",
            };
          }
        } catch {
          // Fall back to cached remote_refs below
        }
      }

      // 2. Cached remote_refs (synced from GitHub API or runner_node local git ls-remote)
      const cached: RemoteRefRecord | null = this.store.getRemoteRef(refName);
      if (cached) {
        return {
          target_ref_kind: kind,
          requested_ref: refName,
          target_checkout: refName,
          target_commit: cached.commit_sha.toLowerCase(),
          target_dirty: false,
          requested_node_id: input.target_node_id?.trim() || null,
          source: "cached_remote",
        };
      }

      throw new TestLabError(
        503,
        "REMOTE_REF_UNRESOLVED",
        `Nie udało się rozwiązać rewizji '${refName}' do 40-znakowego SHA. Skonfiguruj FULLMAGVALID_GITHUB_READ_TOKEN albo odśwież połączenie ze stacją provisionera.`,
      );
    }

    // Legacy caller without explicit target_ref_kind
    return {
      target_ref_kind: explicitSha ? "commit_sha" : "worktree",
      requested_ref: input.target_ref?.trim() || input.target_checkout?.trim() || null,
      target_checkout: input.target_checkout?.trim() || null,
      target_commit: explicitSha,
      target_dirty: Boolean(input.target_dirty),
      requested_node_id: input.target_node_id?.trim() || null,
      source: explicitSha ? "direct_sha" : "runner_node",
    };
  }
}
