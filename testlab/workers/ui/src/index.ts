import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  readdirSync,
  readFileSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import type {
  AttemptEvidenceRecord,
  AttemptTelemetrySummary,
  TelemetrySampleRow,
  WorkerClaimAssignment,
} from "@testlab/contracts";
import {
  WorkerProtocolClient,
  WorkerRunnerLoop,
  type AttemptExecutionContext,
  type AttemptExecutionResult,
} from "@testlab/worker-common";

export interface ObservedSolverExecution {
  readonly targetExecutionId: string | null;
  readonly status: string;
  readonly resolvedProfile: string | null;
  readonly solverDurationMs: number | null;
  readonly resultSummary: Record<string, unknown> | null;
  readonly telemetryJsonl: string | null;
  readonly telemetrySummary: Omit<AttemptTelemetrySummary, "attempt_id" | "recorded_at"> | null;
}

/**
 * Stage 2 adapter interface for Playwright UI execution (`scenario.spec.ts`)
 * and independent solver-evidence observation in `interface_and_solver` scope.
 */
export interface UiTargetObserverAdapter {
  readonly adapterId: string;
  readApplicationVersion(targetUrl: string): Promise<string | null>;
  resolveSolverExecutionLink(
    assignment: WorkerClaimAssignment,
    sessionId?: string,
  ): Promise<ObservedSolverExecution>;
}

export class HttpUiTargetObserverAdapter implements UiTargetObserverAdapter {
  readonly adapterId = "http-ui-target-observer";
  private readonly overrideTargetUrl?: string;

  constructor(options: { overrideTargetUrl?: string } = {}) {
    this.overrideTargetUrl = options.overrideTargetUrl;
  }

  private resolveTargetUrl(assignment: WorkerClaimAssignment): string {
    return (
      this.overrideTargetUrl ??
      process.env.TESTLAB_UI_TARGET_URL ??
      assignment.environment.target_url ??
      "http://target-app.internal:8080"
    ).replace(/\/+$/, "");
  }

  async readApplicationVersion(targetUrl: string): Promise<string | null> {
    try {
      const res = await fetch(`${targetUrl.replace(/\/+$/, "")}/api/health`, {
        headers: { Accept: "application/json" },
      });
      if (!res.ok) return null;
      const body = (await res.json()) as { version?: string; software_version?: string };
      return body.software_version ?? body.version ?? null;
    } catch {
      return null;
    }
  }

  async resolveSolverExecutionLink(
    assignment: WorkerClaimAssignment,
    sessionId?: string,
  ): Promise<ObservedSolverExecution> {
    const baseUrl = this.resolveTargetUrl(assignment);
    const sid = sessionId ?? assignment.attempt_id;
    const deadline = Date.now() + Math.min(15_000, assignment.timeout_s * 500);
    const url = `${baseUrl}/api/testlab/executions/latest?session=${encodeURIComponent(sid)}`;

    let lastSeen: Record<string, unknown> | null = null;
    while (Date.now() < deadline) {
      try {
        const res = await fetch(url, { headers: { Accept: "application/json" } });
        if (res.ok) {
          const body = (await res.json()) as { execution?: Record<string, unknown> | null };
          if (body.execution && typeof body.execution.target_execution_id === "string") {
            lastSeen = body.execution;
            const status = String(body.execution.status ?? "");
            if (status === "completed" || status === "failed") {
              break;
            }
          } else {
            // No execution registered for this browser session; stop quickly after brief grace period.
            break;
          }
        }
      } catch {
        break;
      }
      await new Promise((r) => setTimeout(r, 200));
    }

    if (!lastSeen || typeof lastSeen.target_execution_id !== "string") {
      return {
        targetExecutionId: null,
        status: "not_found",
        resolvedProfile: null,
        solverDurationMs: null,
        resultSummary: null,
        telemetryJsonl: null,
        telemetrySummary: null,
      };
    }

    const targetExecutionId = lastSeen.target_execution_id;
    const rawTelemetryRows = Array.isArray(lastSeen.telemetry_rows)
      ? (lastSeen.telemetry_rows as Array<Record<string, unknown>>)
      : [];
    let telemetryJsonl: string | null = null;
    let telemetrySha: string | null = null;
    if (rawTelemetryRows.length > 0) {
      const boundRows: TelemetrySampleRow[] = rawTelemetryRows.map((row) => ({
        attempt_id: assignment.attempt_id,
        target_execution_id: targetExecutionId,
        t_ms: Number(row.t_ms ?? 0),
        metric: String(row.metric ?? "unknown"),
        scope: (row.scope as TelemetrySampleRow["scope"]) ?? "process",
        value: typeof row.value === "number" ? row.value : null,
        unit: String(row.unit ?? ""),
        ...(typeof row.device_id === "string" ? { device_id: row.device_id } : {}),
        ...(typeof row.unavailable_reason === "string"
          ? { unavailable_reason: row.unavailable_reason }
          : {}),
      }));
      telemetryJsonl = `${boundRows.map((r) => JSON.stringify(r)).join("\n")}\n`;
      telemetrySha = createHash("sha256").update(telemetryJsonl, "utf8").digest("hex");
    }

    const rawSummary =
      lastSeen.telemetry_summary && typeof lastSeen.telemetry_summary === "object"
        ? (lastSeen.telemetry_summary as Omit<AttemptTelemetrySummary, "attempt_id" | "recorded_at">)
        : null;

    const telemetrySummary: Omit<AttemptTelemetrySummary, "attempt_id" | "recorded_at"> | null =
      rawSummary
        ? {
            ...rawSummary,
            target_execution_id: targetExecutionId,
            telemetry_jsonl_path: telemetryJsonl ? "telemetry.jsonl" : rawSummary.telemetry_jsonl_path,
            telemetry_jsonl_sha256: telemetrySha ?? rawSummary.telemetry_jsonl_sha256,
          }
        : null;

    return {
      targetExecutionId,
      status: String(lastSeen.status ?? "unknown"),
      resolvedProfile:
        typeof lastSeen.resolved_profile === "string" ? lastSeen.resolved_profile : null,
      solverDurationMs:
        typeof lastSeen.solver_duration_ms === "number" ? lastSeen.solver_duration_ms : null,
      resultSummary:
        lastSeen.result_summary && typeof lastSeen.result_summary === "object"
          ? (lastSeen.result_summary as Record<string, unknown>)
          : null,
      telemetryJsonl,
      telemetrySummary,
    };
  }
}

function findWorkspaceNodeModules(): string {
  let cursor = path.dirname(fileURLToPath(import.meta.url));
  for (let i = 0; i < 8; i += 1) {
    const candidate = path.join(cursor, "node_modules");
    if (existsSync(path.join(candidate, "@playwright", "test"))) {
      return candidate;
    }
    const parent = path.dirname(cursor);
    if (parent === cursor) break;
    cursor = parent;
  }
  throw new Error("Unable to locate node_modules containing @playwright/test.");
}

function walkFiles(dir: string): string[] {
  if (!existsSync(dir)) return [];
  const results: string[] = [];
  for (const entry of readdirSync(dir)) {
    const full = path.join(dir, entry);
    const st = statSync(full);
    if (st.isDirectory()) {
      results.push(...walkFiles(full));
    } else if (st.isFile()) {
      results.push(full);
    }
  }
  return results.sort();
}

function killProcessGroup(pid: number | undefined, signal: NodeJS.Signals): void {
  if (!pid) return;
  try {
    process.kill(-pid, signal);
  } catch {
    try {
      process.kill(pid, signal);
    } catch {
      // Already terminated.
    }
  }
}

export interface PlaywrightUiExecutorOptions {
  readonly observer?: UiTargetObserverAdapter;
  readonly overrideTargetUrl?: string;
}

export class PlaywrightUiExecutor {
  private readonly observer: UiTargetObserverAdapter;
  private readonly overrideTargetUrl?: string;

  constructor(options: PlaywrightUiExecutorOptions = {}) {
    this.observer =
      options.observer ??
      new HttpUiTargetObserverAdapter({ overrideTargetUrl: options.overrideTargetUrl });
    this.overrideTargetUrl = options.overrideTargetUrl;
  }

  async executeAttempt(ctx: AttemptExecutionContext): Promise<AttemptExecutionResult> {
    const { assignment } = ctx;
    const specPath = path.join(ctx.packageDir, "scenario.spec.ts");
    if (!existsSync(specPath)) {
      await ctx.emitEvent({
        level: "error",
        event_type: "ui.missing_entrypoint",
        message: "Pakiet scenariusza UI nie zawiera pliku scenario.spec.ts.",
      });
      return {
        status: "failed",
        verdict: "incomplete",
        verifyArtifacts: true,
        message: "Brak pliku scenario.spec.ts w pakiecie wersji.",
      };
    }

    const targetUrl = (
      this.overrideTargetUrl ??
      process.env.TESTLAB_UI_TARGET_URL ??
      assignment.environment.target_url ??
      "http://target-app.internal:8080"
    ).replace(/\/+$/, "");

    const appVersion = await this.observer.readApplicationVersion(targetUrl);
    const nodeModulesDir = findWorkspaceNodeModules();
    const playwrightCli = path.join(nodeModulesDir, "@playwright", "test", "cli.js");

    // Link immutable node_modules inside attempt workDir so `@testlab/playwright` resolves naturally.
    const localModulesLink = path.join(ctx.workDir, "node_modules");
    if (!existsSync(localModulesLink)) {
      symlinkSync(nodeModulesDir, localModulesLink, "dir");
    }

    const manifestJsonPath = path.join(ctx.workDir, "manifest.pinned.json");
    const observerLogPath = path.join(ctx.workDir, "observer_log.jsonl");
    const pwOutputDir = path.join(ctx.workDir, "pw-results");
    const pwReportPath = path.join(ctx.workDir, "pw-report.json");
    const pwConfigPath = path.join(ctx.workDir, "playwright.config.mjs");

    writeFileSync(manifestJsonPath, JSON.stringify(assignment.manifest, null, 2), "utf8");
    writeFileSync(observerLogPath, "", "utf8");

    const configSource = `
export default {
  testDir: ${JSON.stringify(ctx.packageDir)},
  testMatch: ["scenario.spec.ts"],
  retries: 0,
  workers: 1,
  timeout: ${Math.max(5000, assignment.timeout_s * 1000)},
  outputDir: ${JSON.stringify(pwOutputDir)},
  reporter: [
    ["json", { outputFile: ${JSON.stringify(pwReportPath)} }],
    ["list"]
  ],
  use: {
    baseURL: ${JSON.stringify(targetUrl)},
    headless: true,
    trace: "on",
    screenshot: "only-on-failure",
    viewport: { width: 1440, height: 900 }
  },
  projects: [
    {
      name: "chromium",
      use: { browserName: "chromium" }
    }
  ]
};
`.trimStart();
    writeFileSync(pwConfigPath, configSource, "utf8");

    const sessionId = assignment.attempt_id;
    await ctx.emitEvent({
      event_type: "ui.playwright_started",
      message: `Uruchomiono Playwright Chromium dla ${assignment.version_id} przeciwko ${targetUrl} (zakres=${assignment.ui_scope}).`,
      payload: {
        target_url: targetUrl,
        ui_scope: assignment.ui_scope,
        session_id: sessionId,
        target_software_version: appVersion,
      },
    });

    // Stripped environment: never expose TESTLAB_WORKER_TOKEN or portal credentials to spec code.
    const childEnv: NodeJS.ProcessEnv = {
      PATH: process.env.PATH ?? "/usr/local/bin:/usr/bin:/bin",
      HOME: ctx.workDir,
      TMPDIR: ctx.workDir,
      NODE_PATH: nodeModulesDir,
      PLAYWRIGHT_BROWSERS_PATH: process.env.PLAYWRIGHT_BROWSERS_PATH ?? "/ms-playwright",
      TESTLAB_MANIFEST_JSON_PATH: manifestJsonPath,
      TESTLAB_OBSERVER_LOG_PATH: observerLogPath,
      TESTLAB_BROWSER_SESSION_ID: sessionId,
      TESTLAB_TARGET_OBSERVER_URL: targetUrl,
      TESTLAB_ASSERTION_TIMEOUT_MS: String(Math.min(10_000, assignment.timeout_s * 500)),
    };

    const stdoutChunks: Buffer[] = [];
    const stderrChunks: Buffer[] = [];

    const exitCode = await new Promise<number | null>((resolve, reject) => {
      const child = spawn(
        process.execPath,
        [playwrightCli, "test", "--config", pwConfigPath],
        {
          cwd: ctx.workDir,
          env: childEnv,
          detached: process.platform !== "win32",
          stdio: ["ignore", "pipe", "pipe"],
        },
      );

      child.stdout?.on("data", (chunk: Buffer) => stdoutChunks.push(chunk));
      child.stderr?.on("data", (chunk: Buffer) => stderrChunks.push(chunk));

      const onAbort = () => {
        killProcessGroup(child.pid, "SIGTERM");
        const forceKill = setTimeout(() => killProcessGroup(child.pid, "SIGKILL"), 2500);
        forceKill.unref();
      };

      if (ctx.signal.aborted) {
        onAbort();
      } else {
        ctx.signal.addEventListener("abort", onAbort, { once: true });
      }

      child.on("error", (err) => {
        ctx.signal.removeEventListener("abort", onAbort);
        reject(err);
      });

      child.on("close", (code) => {
        ctx.signal.removeEventListener("abort", onAbort);
        resolve(code);
      });
    });

    await ctx.uploadArtifact(
      "stdout.log",
      Buffer.concat(stdoutChunks),
      "text/plain; charset=utf-8",
      "worker",
    );
    await ctx.uploadArtifact(
      "stderr.log",
      Buffer.concat(stderrChunks),
      "text/plain; charset=utf-8",
      "worker",
    );

    if (existsSync(pwReportPath)) {
      await ctx.uploadFile("playwright-report.json", pwReportPath, "application/json; charset=utf-8", "observer");
    }

    // Collect trace.zip and screenshots produced by Playwright
    let traceArtifactPath: string | null = null;
    let traceArtifactSha: string | null = null;
    const pwFiles = walkFiles(pwOutputDir);
    let screenshotIdx = 0;
    for (const fullFile of pwFiles) {
      const base = path.basename(fullFile).toLowerCase();
      if (base === "trace.zip") {
        const uploaded = await ctx.uploadFile("trace.zip", fullFile, "application/zip", "observer");
        traceArtifactPath = uploaded.relative_path;
        traceArtifactSha = uploaded.sha256;
      } else if (base.endsWith(".png")) {
        screenshotIdx += 1;
        await ctx.uploadFile(
          `screenshots/failure-${screenshotIdx}.png`,
          fullFile,
          "image/png",
          "observer",
        );
      }
    }

    // Parse trusted observer log produced by @testlab/playwright `lab.check(...)`
    const observerRaw = existsSync(observerLogPath) ? readFileSync(observerLogPath, "utf8") : "";
    await ctx.uploadArtifact(
      "observer_log.jsonl",
      observerRaw,
      "application/x-ndjson; charset=utf-8",
      "observer",
    );

    const evidence: Omit<AttemptEvidenceRecord, "evidence_id" | "attempt_id">[] = [];
    for (const line of observerRaw.split(/\r?\n/)) {
      const trimmed = line.trim();
      if (!trimmed) continue;
      try {
        const parsed = JSON.parse(trimmed) as Omit<
          AttemptEvidenceRecord,
          "evidence_id" | "attempt_id"
        >;
        evidence.push({
          ...parsed,
          artifact_path: parsed.artifact_path ?? traceArtifactPath,
          artifact_sha256: parsed.artifact_sha256 ?? traceArtifactSha,
        });
      } catch {
        // Ignore corrupted observer line.
      }
    }

    // For `interface_and_solver`, independently read solver execution proof & telemetry from target observer.
    let targetExecutionId: string | null = null;
    let solverCompleted = false;
    let solverDurationMs: number | null = null;
    let resolvedProfile: string = assignment.requested_profile;
    let telemetrySummary: Omit<AttemptTelemetrySummary, "attempt_id" | "recorded_at"> | null = null;

    if (assignment.ui_scope === "interface_and_solver") {
      const linked = await this.observer.resolveSolverExecutionLink(assignment, sessionId);
      targetExecutionId = linked.targetExecutionId;
      solverCompleted = linked.status === "completed" && Boolean(targetExecutionId);
      solverDurationMs = linked.solverDurationMs;
      if (linked.resolvedProfile) {
        resolvedProfile = linked.resolvedProfile;
      }
      if (targetExecutionId) {
        await ctx.setTargetExecutionId(targetExecutionId);
      }
      if (linked.resultSummary) {
        await ctx.uploadArtifact(
          "result_summary.json",
          JSON.stringify(linked.resultSummary, null, 2),
          "application/json; charset=utf-8",
          "observer",
        );
      }
      if (linked.telemetryJsonl) {
        await ctx.uploadArtifact(
          "telemetry.jsonl",
          linked.telemetryJsonl,
          "application/x-ndjson; charset=utf-8",
          "observer",
        );
      }
      telemetrySummary = linked.telemetrySummary;
    }

    await ctx.emitEvent({
      level: exitCode === 0 ? "info" : "warn",
      event_type: "ui.playwright_finished",
      message: `Zakończono Playwright Chromium (exit=${String(exitCode)}, zaobserwowanych asercji=${evidence.length}, trace=${traceArtifactPath ? "tak" : "nie"}, target_execution_id=${targetExecutionId ?? "brak"}).`,
      payload: {
        exit_code: exitCode,
        observed_assertions: evidence.map((e) => ({ id: e.assertion_id, passed: e.passed })),
        trace_artifact: traceArtifactPath,
        target_execution_id: targetExecutionId,
      },
    });

    if (ctx.isCancelled()) {
      return {
        status: "cancelled",
        verdict: "cancelled",
        verifyArtifacts: true,
        targetSoftwareVersion: appVersion ?? undefined,
        targetExecutionId,
        evidence,
        telemetry: telemetrySummary,
        message: "Wykonanie UI zostało anulowane przez operatora.",
      };
    }

    if (ctx.isTimedOut()) {
      return {
        status: "failed",
        verdict: "timed_out",
        verifyArtifacts: true,
        targetConfirmedStopped: true,
        targetSoftwareVersion: appVersion ?? undefined,
        targetExecutionId,
        evidence,
        telemetry: telemetrySummary,
        message: `Przekroczono limit czasu ${assignment.timeout_s} s dla scenario.spec.ts.`,
      };
    }

    const ok = exitCode === 0;
    return {
      status: ok ? "completed" : "failed",
      verifyArtifacts: true,
      solverCompleted,
      resolvedProfile,
      targetSoftwareVersion: appVersion ?? undefined,
      targetExecutionId,
      solverDurationMs,
      evidence,
      telemetry: telemetrySummary,
      message: ok
        ? `Zakończono test UI (${assignment.ui_scope}); ślad trace.zip i obserwacje przekazano do weryfikatora portalu.`
        : `Test Playwright zakończył się błędem (kod wyjścia ${String(exitCode)}).`,
    };
  }
}

export function createUiWorkerClient(baseUrl: string, workerToken?: string): WorkerProtocolClient {
  return new WorkerProtocolClient({ baseUrl, workerToken });
}

export function createUiRunnerLoop(options: {
  readonly baseUrl: string;
  readonly workerId: string;
  readonly workerToken?: string;
  readonly environmentIds?: readonly string[];
  readonly pollIntervalMs?: number;
  readonly overrideTargetUrl?: string;
  readonly observer?: UiTargetObserverAdapter;
}): WorkerRunnerLoop {
  const client = createUiWorkerClient(options.baseUrl, options.workerToken);
  const executor = new PlaywrightUiExecutor({
    observer: options.observer,
    overrideTargetUrl: options.overrideTargetUrl,
  });
  return new WorkerRunnerLoop({
    client,
    workerId: options.workerId,
    workerType: "runner-ui",
    supportedModes: ["ui"],
    capabilities: ["chromium", "playwright", "trace-zip", "solver-evidence-read", "contract-v1"],
    environmentIds: options.environmentIds,
    pollIntervalMs: options.pollIntervalMs,
    executor: (ctx) => executor.executeAttempt(ctx),
  });
}

export const UI_WORKER_DEFAULTS = {
  worker_type: "runner-ui" as const,
  supported_modes: ["ui"] as const,
  entrypoint: "scenario.spec.ts" as const,
};
