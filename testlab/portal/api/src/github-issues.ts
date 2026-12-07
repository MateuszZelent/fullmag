import type { CertifiedAttemptResult, GitHubIssueLinkRecord, LabRunRecord } from "@testlab/contracts";
import type { TestLabStore } from "@testlab/orchestration";

import type { GitHubIssuesConfig } from "./config.js";

export interface GitHubIssuesSyncOptions {
  readonly store: TestLabStore;
  readonly config: GitHubIssuesConfig | null;
  readonly publicOrigin: string | null;
  readonly fetchImpl?: typeof fetch;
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
    `### ${heading}`,
    "",
    `- **Scenario:** \`${run.scenario_id}\` (\`${run.version_id}\`)`,
    `- **Profile:** \`${run.requested_profile}\``,
    `- **Branch / Checkout:** \`${run.target_checkout ?? "unknown"}\` (${run.target_dirty ? "DIRTY local" : "clean"})`,
    `- **Commit SHA:** \`${run.target_commit ?? "unknown"}\``,
    `- **Run ID:** \`${run.lab_run_id}\` (${reportUrl})`,
    `- **Triggered by:** \`${run.requested_by}\`${run.machine_id ? ` on \`${run.machine_id}\`` : ""}`,
    `- **Verdict:** \`${run.verdict ?? "unknown"}\``,
  ];

  if (failedAssertions.length > 0) {
    lines.push("", "#### Failed assertions", "", "| Assertion | Kind | Expected | Observed | Deviation |", "|---|---|---|---|---|");
    for (const a of failedAssertions.slice(0, 20)) {
      lines.push(
        `| \`${a.assertion_id}\` | \`${a.kind}\` | \`${JSON.stringify(a.expected)}\` | \`${JSON.stringify(a.observed)}\` | \`${JSON.stringify(a.deviation)}\` |`,
      );
    }
  } else if (result?.verification_reasons && result.verification_reasons.length > 0) {
    lines.push("", `**Verification reasons:** ${result.verification_reasons.map((r) => `\`${r}\``).join(", ")}`);
  }

  return lines.join("\n");
}

export class GitHubIssuesSync {
  private readonly store: TestLabStore;
  private readonly config: GitHubIssuesConfig | null;
  private readonly publicOrigin: string | null;
  private readonly fetchImpl: typeof fetch;

  constructor(options: GitHubIssuesSyncOptions) {
    this.store = options.store;
    this.config = options.config;
    this.publicOrigin = options.publicOrigin;
    this.fetchImpl = options.fetchImpl ?? fetch;
  }

  get enabled(): boolean {
    return Boolean(this.config);
  }

  private async ghRequest<T>(method: string, route: string, body: unknown): Promise<T> {
    if (!this.config) {
      throw new Error("GitHub Issues sync is not configured (missing FULLMAGVALID_GITHUB_ISSUES_TOKEN).");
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
    });
    if (!res.ok) {
      const txt = await res.text().catch(() => "");
      throw new Error(`GitHub API ${method} ${route} failed with HTTP ${res.status}: ${txt.slice(0, 300)}`);
    }
    return (await res.json()) as T;
  }

  async onRunCompleted(
    run: LabRunRecord,
    result: CertifiedAttemptResult | null,
  ): Promise<GitHubIssueLinkRecord | null> {
    if (!this.config) return null;
    if (run.target_dirty) return null;
    if (!matchesAutoBranch(run.target_checkout, this.config.autoBranches)) return null;

    const profile = run.attempts[run.attempts.length - 1]?.resolved_profile ?? run.requested_profile;
    const existingOpen = this.store.getOpenGitHubIssueLink(run.scenario_id, profile);

    if (run.verdict === "failed") {
      return this.createOrCommentIssue(run, result, profile, existingOpen, "Automated regression report");
    }

    if (run.verdict === "passed" && existingOpen) {
      const commentBody = formatRunReportMarkdown(
        run,
        result,
        this.publicOrigin,
        "Resolved — scenario passed on newer commit",
      );
      await this.ghRequest(
        "POST",
        `/repos/${this.config.repo}/issues/${existingOpen.issue_number}/comments`,
        { body: commentBody },
      );

      let nextState: "open" | "closed" = "open";
      if (this.config.autoCloseOnPass) {
        await this.ghRequest(
          "PATCH",
          `/repos/${this.config.repo}/issues/${existingOpen.issue_number}`,
          { state: "closed", state_reason: "completed" },
        );
        nextState = "closed";
      }

      return this.store.upsertGitHubIssueLink({
        scenario_id: run.scenario_id,
        profile,
        repo: this.config.repo,
        issue_number: existingOpen.issue_number,
        issue_url: existingOpen.issue_url,
        state: nextState,
        last_lab_run_id: run.lab_run_id,
        last_commit_sha: run.target_commit,
      });
    }

    return null;
  }

  async reportRunManually(
    run: LabRunRecord,
    result: CertifiedAttemptResult | null,
    actorLogin: string,
  ): Promise<GitHubIssueLinkRecord> {
    if (!this.config) {
      throw new Error("Brak konfiguracji FULLMAGVALID_GITHUB_ISSUES_TOKEN na serwerze.");
    }
    const profile = run.attempts[run.attempts.length - 1]?.resolved_profile ?? run.requested_profile;
    const existingOpen = this.store.getOpenGitHubIssueLink(run.scenario_id, profile);
    return this.createOrCommentIssue(
      run,
      result,
      profile,
      existingOpen,
      `Manual regression report by @${actorLogin}`,
    );
  }

  private async createOrCommentIssue(
    run: LabRunRecord,
    result: CertifiedAttemptResult | null,
    profile: string,
    existingOpen: GitHubIssueLinkRecord | null,
    heading: string,
  ): Promise<GitHubIssueLinkRecord> {
    if (!this.config) {
      throw new Error("GitHub Issues sync is not configured.");
    }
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
        last_commit_sha: run.target_commit,
      });
    }

    const title = `[FullMagValid] Failure: ${run.scenario_id} (${profile})`;
    const created = await this.ghRequest<{ number: number; html_url: string }>(
      "POST",
      `/repos/${this.config.repo}/issues`,
      {
        title,
        body,
        labels: this.config.labels,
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
      last_commit_sha: run.target_commit,
    });
  }
}
