import type {
  CertifiedAttemptResult,
  CommitDiffRecord,
  GitHubIssueLinkRecord,
  LabRunRecord,
} from "@testlab/contracts";
import { TestLabError, type TestLabStore } from "@testlab/orchestration";

import type { GitHubIssuesConfig } from "./config.js";

const COMMIT_SHA_RE = /^[0-9a-f]{40}$/i;

const MAX_MARKDOWN_CELL_LEN = 200;
const MAX_ISSUE_BODY_LEN = 60_000;

function sanitizeInline(value: unknown, maxLen = MAX_MARKDOWN_CELL_LEN): string {
  const raw =
    typeof value === "string"
      ? value
      : value === null || value === undefined
        ? "null"
        : JSON.stringify(value);
  const cleaned = raw
    .replace(/[\r\n]+/g, " ")
    .replace(/\|/g, "\\|")
    .replace(/`/g, "'");
  return cleaned.length > maxLen ? `${cleaned.slice(0, maxLen - 3)}...` : cleaned;
}

export interface GitHubIssuesSyncOptions {
  readonly store: TestLabStore;
  readonly config: GitHubIssuesConfig | null;
  readonly publicOrigin: string | null;
  readonly fetchImpl?: typeof fetch;
  readonly compareCommits?: (baseSha: string, headSha: string) => Promise<CommitDiffRecord | null>;
}

export function matchesAutoBranch(
  branch: string | null | undefined,
  patterns: readonly string[],
): boolean {
  const b = (branch ?? "").trim();
  if (!b) return false;
  for (const pat of patterns) {
    const p = pat.trim();
    if (!p) continue;
    if (p.endsWith("*")) {
      if (b.startsWith(p.slice(0, -1))) return true;
    } else if (b === p) {
      return true;
    }
  }
  return false;
}

function formatRunReportMarkdown(
  run: LabRunRecord,
  result: CertifiedAttemptResult | null,
  publicOrigin: string | null,
  heading: string,
): string {
  const reportUrl = publicOrigin ? `${publicOrigin}/?run=${encodeURIComponent(run.lab_run_id)}` : run.lab_run_id;
  const failedAssertions = (result?.assertions ?? []).filter((a) => !a.passed);
  const lines: string[] = [
    `### ${sanitizeInline(heading, 160)}`,
    "",
    `- **Scenario:** \`${sanitizeInline(run.scenario_id)}\` (\`${sanitizeInline(run.version_id)}\`)`,
    `- **Profile:** \`${sanitizeInline(run.requested_profile)}\``,
    `- **Branch / Checkout:** \`${sanitizeInline(run.target_checkout ?? "unknown")}\` (${run.target_dirty ? "DIRTY local" : "clean"})`,
    `- **Commit SHA:** \`${sanitizeInline(run.target_commit ?? "unknown")}\``,
    `- **Run ID:** \`${sanitizeInline(run.lab_run_id)}\` (${reportUrl})`,
    `- **Triggered by:** \`${sanitizeInline(run.requested_by)}\`${run.machine_id ? ` on \`${sanitizeInline(run.machine_id)}\`` : ""}`,
    `- **Verdict:** \`${sanitizeInline(run.verdict ?? "unknown")}\``,
  ];

  if (failedAssertions.length > 0) {
    lines.push("", "#### Failed assertions", "", "| Assertion | Kind | Expected | Observed | Deviation |", "|---|---|---|---|---|");
    for (const a of failedAssertions.slice(0, 20)) {
      lines.push(
        `| \`${sanitizeInline(a.assertion_id, 80)}\` | \`${sanitizeInline(a.kind, 40)}\` | \`${sanitizeInline(a.expected)}\` | \`${sanitizeInline(a.observed)}\` | \`${sanitizeInline(a.deviation)}\` |`,
      );
    }
  } else if (result?.verification_reasons && result.verification_reasons.length > 0) {
    lines.push("", `**Verification reasons:** ${result.verification_reasons.map((r) => `\`${sanitizeInline(r, 120)}\``).join(", ")}`);
  }

  const full = lines.join("\n");
  return full.length > MAX_ISSUE_BODY_LEN
    ? `${full.slice(0, MAX_ISSUE_BODY_LEN - 40)}\n\n_(truncated to GitHub body limit)_`
    : full;
}

export class GitHubIssuesSync {
  private readonly store: TestLabStore;
  private readonly config: GitHubIssuesConfig | null;
  private readonly publicOrigin: string | null;
  private readonly fetchImpl: typeof fetch;
  private readonly compareCommitsFn:
    | ((baseSha: string, headSha: string) => Promise<CommitDiffRecord | null>)
    | null;
  private readonly pendingLocks = new Map<string, Promise<unknown>>();

  constructor(options: GitHubIssuesSyncOptions) {
    this.store = options.store;
    this.config = options.config;
    this.publicOrigin = options.publicOrigin;
    this.fetchImpl = options.fetchImpl ?? fetch;
    this.compareCommitsFn = options.compareCommits ?? null;
  }

  get enabled(): boolean {
    return Boolean(this.config);
  }

  private async withIssueLock<T>(key: string, task: () => Promise<T>): Promise<T> {
    const prev = this.pendingLocks.get(key) ?? Promise.resolve();
    let release!: () => void;
    const next = new Promise<void>((resolve) => {
      release = resolve;
    });
    const chained = prev.catch(() => undefined).then(() => next);
    this.pendingLocks.set(key, chained);
    await prev.catch(() => undefined);
    try {
      return await task();
    } finally {
      release();
      if (this.pendingLocks.get(key) === chained) {
        this.pendingLocks.delete(key);
      }
    }
  }

  private async ghRequest<T>(method: string, route: string, body: unknown): Promise<T> {
    if (!this.config) {
      throw new TestLabError(
        503,
        "GITHUB_ISSUES_NOT_CONFIGURED",
        "Brak konfiguracji FULLMAGVALID_GITHUB_ISSUES_TOKEN na serwerze.",
      );
    }
    const res = await this.fetchImpl(`https://api.github.com${route}`, {
      method,
      headers: {
        Authorization: `Bearer ${this.config.token}`,
        Accept: "application/vnd.github+json",
        "Content-Type": "application/json",
        "User-Agent": "FullMagValid-Hub",
        "X-GitHub-Api-Version": "2022-11-28",
      },
      body: JSON.stringify(body),
      signal: AbortSignal.timeout(10_000),
    });
    if (!res.ok) {
      const txt = await res.text().catch(() => "");
      throw new TestLabError(
        502,
        "GITHUB_API_ERROR",
        `GitHub API ${method} ${route} failed with HTTP ${res.status}: ${txt.slice(0, 300)}`,
      );
    }
    return (await res.json()) as T;
  }

  async onRunCompleted(
    run: LabRunRecord,
    result: CertifiedAttemptResult | null,
  ): Promise<GitHubIssueLinkRecord | null> {
    if (!this.config) return null;
    if (run.target_dirty || run.commit_mismatch) return null;
    const branchRef = run.requested_ref ?? run.target_checkout;
    if (!matchesAutoBranch(branchRef, this.config.autoBranches)) return null;

    const profile = run.attempts[run.attempts.length - 1]?.resolved_profile ?? run.requested_profile;
    const effectiveSha = run.executed_commit_sha ?? run.target_commit ?? null;
    return this.withIssueLock(`${run.scenario_id}::${profile}`, async () => {
      const existingOpen = this.store.getOpenGitHubIssueLink(run.scenario_id, profile);

      if (run.verdict === "failed") {
        // Distinguish real regressions (prior comparable PASS exists) from initial failures.
        const regSummary = this.store.getScenarioRegressionSummary(run.scenario_id, {
          branch: branchRef,
          environment_id: run.environment_id,
          lane: run.resolved_lane ?? run.requested_lane ?? null,
        });
        const isTrueRegression = regSummary.last_comparable_pass !== null;
        const heading = isTrueRegression
          ? `Automated regression report (last PASS: ${regSummary.last_comparable_pass?.executed_commit_sha?.slice(0, 8) ?? "unknown"})`
          : "Initial failure report (no prior comparable PASS)";
        const labels = isTrueRegression
          ? this.config!.labels
          : Array.from(
              new Set([
                ...this.config!.labels.filter((l) => l.toLowerCase() !== "regression"),
                "initial-failure",
              ]),
            );
        return this.createOrCommentIssue(run, result, profile, existingOpen, heading, labels);
      }

      if (run.verdict === "passed" && existingOpen) {
        const lastLinkedRun = existingOpen.last_lab_run_id
          ? this.store.getRun(existingOpen.last_lab_run_id)
          : null;
        if (lastLinkedRun?.verdict === "passed") {
          return existingOpen;
        }
        if (lastLinkedRun && run.created_at < lastLinkedRun.created_at) {
          return null;
        }

        // Git-ancestry verification: never auto-close an open issue when an older/diverged SHA passes!
        const failedSha = existingOpen.last_commit_sha?.trim().toLowerCase() ?? null;
        const passedSha = effectiveSha?.trim().toLowerCase() ?? null;
        if (failedSha && passedSha && COMMIT_SHA_RE.test(failedSha) && COMMIT_SHA_RE.test(passedSha)) {
          if (failedSha === passedSha) {
            return null;
          }
          const diff =
            this.store.getCommitDiff(failedSha, passedSha) ??
            (this.compareCommitsFn ? await this.compareCommitsFn(failedSha, passedSha) : null);
          // Fail closed: require confirmed `ahead` ancestry before auto-closing an open regression issue.
          if (!diff || diff.status !== "ahead") {
            return null;
          }
        }

        const commentBody = formatRunReportMarkdown(
          run,
          result,
          this.publicOrigin,
          "Resolved — scenario passed on newer commit",
        );
        await this.ghRequest(
          "POST",
          `/repos/${this.config!.repo}/issues/${existingOpen.issue_number}/comments`,
          { body: commentBody },
        );

        let nextState: "open" | "closed" = "open";
        if (this.config!.autoCloseOnPass) {
          await this.ghRequest(
            "PATCH",
            `/repos/${this.config!.repo}/issues/${existingOpen.issue_number}`,
            { state: "closed", state_reason: "completed" },
          );
          nextState = "closed";
        }

        return this.store.upsertGitHubIssueLink({
          scenario_id: run.scenario_id,
          profile,
          repo: this.config!.repo,
          issue_number: existingOpen.issue_number,
          issue_url: existingOpen.issue_url,
          state: nextState,
          last_lab_run_id: run.lab_run_id,
          last_commit_sha: effectiveSha,
        });
      }

      return null;
    });
  }

  async reportRunManually(
    run: LabRunRecord,
    result: CertifiedAttemptResult | null,
    actorLogin: string,
  ): Promise<GitHubIssueLinkRecord> {
    if (!this.config) {
      throw new TestLabError(
        503,
        "GITHUB_ISSUES_NOT_CONFIGURED",
        "Brak konfiguracji FULLMAGVALID_GITHUB_ISSUES_TOKEN na serwerze.",
      );
    }
    const profile = run.attempts[run.attempts.length - 1]?.resolved_profile ?? run.requested_profile;
    return this.withIssueLock(`${run.scenario_id}::${profile}`, async () => {
      const existingOpen = this.store.getOpenGitHubIssueLink(run.scenario_id, profile);
      return this.createOrCommentIssue(
        run,
        result,
        profile,
        existingOpen,
        `Manual regression report by @${actorLogin}`,
      );
    });
  }

  private async createOrCommentIssue(
    run: LabRunRecord,
    result: CertifiedAttemptResult | null,
    profile: string,
    existingOpen: GitHubIssueLinkRecord | null,
    heading: string,
    labelsOverride?: readonly string[],
  ): Promise<GitHubIssueLinkRecord> {
    if (!this.config) {
      throw new Error("GitHub Issues sync is not configured.");
    }
    const effectiveSha = run.executed_commit_sha ?? run.target_commit ?? null;
    const body = formatRunReportMarkdown(run, result, this.publicOrigin, heading);

    if (existingOpen) {
      await this.ghRequest(
        "POST",
        `/repos/${this.config.repo}/issues/${existingOpen.issue_number}/comments`,
        { body },
      );
      return this.store.upsertGitHubIssueLink({
        scenario_id: run.scenario_id,
        profile,
        repo: this.config.repo,
        issue_number: existingOpen.issue_number,
        issue_url: existingOpen.issue_url,
        state: "open",
        last_lab_run_id: run.lab_run_id,
        last_commit_sha: effectiveSha,
      });
    }

    const title = `[FullMagValid] Failure: ${run.scenario_id} (${profile})`;
    const created = await this.ghRequest<{ number: number; html_url: string }>(
      "POST",
      `/repos/${this.config.repo}/issues`,
      {
        title,
        body,
        labels: labelsOverride ?? this.config.labels,
      },
    );

    return this.store.upsertGitHubIssueLink({
      scenario_id: run.scenario_id,
      profile,
      repo: this.config.repo,
      issue_number: created.number,
      issue_url: created.html_url,
      state: "open",
      last_lab_run_id: run.lab_run_id,
      last_commit_sha: effectiveSha,
    });
  }
}
