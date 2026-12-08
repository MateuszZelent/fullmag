import { execFile, spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { promisify } from "node:util";

import { isSafeRelativePath, type FidelityCheckRecord, type ResolvedSolverSpec } from "@testlab/contracts";
import {
  ProcessTelemetryCollector,
  type AttemptExecutionContext,
  type AttemptExecutionResult,
  type GpuProbeFn,
} from "@testlab/worker-common";

const execFileAsync = promisify(execFile);

export interface Mumax3OracleAdapterOptions {
  readonly dockerImage?: string | null;
  readonly mumax3Bin?: string | null;
  readonly dockerBin?: string;
  readonly samplePeriodMs?: number;
  readonly gpuProbe?: GpuProbeFn;
}

export interface ParsedMumaxTable {
  readonly xLabel: string;
  readonly xUnit: string;
  readonly x: readonly number[];
  readonly channels: Record<string, { readonly unit: string; readonly values: readonly number[] }>;
}

const COLUMN_ALIAS: Record<string, { key: string; unit: string }> = {
  t: { key: "time_s", unit: "s" },
  mx: { key: "mx", unit: "1" },
  my: { key: "my", unit: "1" },
  mz: { key: "mz", unit: "1" },
  e_total: { key: "e_total", unit: "J" },
  e_exch: { key: "e_ex", unit: "J" },
  e_demag: { key: "e_demag", unit: "J" },
  e_zeeman: { key: "e_ext", unit: "J" },
  e_anis: { key: "e_anis", unit: "J" },
  e_dmi: { key: "e_dmi", unit: "J" },
};

export function parseMumax3TableTxt(raw: string): ParsedMumaxTable | null {
  const lines = raw
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l.length > 0);
  if (lines.length < 2) return null;
  const headerLine = lines[0]!;
  if (!headerLine.startsWith("#")) return null;
  const headers = headerLine
    .slice(1)
    .trim()
    .split(/\t+/)
    .map((h) => h.trim())
    .filter(Boolean);
  if (headers.length < 2) return null;

  const colDefs = headers.map((rawH) => {
    const m = rawH.match(/^(.+?)\s*\(([^)]*)\)\s*$/);
    const base = (m?.[1] ?? rawH).trim();
    const unit = (m?.[2] ?? "").trim();
    const norm = base.toLowerCase().replace(/[^a-z0-9_]+/g, "_").replace(/^_|_$/g, "");
    const mapped = COLUMN_ALIAS[norm];
    return {
      key: mapped?.key ?? (norm || "col"),
      unit: unit || mapped?.unit || "1",
    };
  });

  const cols: Record<string, number[]> = {};
  const units: Record<string, string> = {};
  for (const def of colDefs) {
    if (!cols[def.key]) {
      cols[def.key] = [];
      units[def.key] = def.unit;
    }
  }

  for (let i = 1; i < lines.length; i += 1) {
    const line = lines[i]!;
    if (line.startsWith("#")) continue;
    const parts = line.split(/\s+/);
    if (parts.length < colDefs.length) continue;
    const rowNums: number[] = [];
    let ok = true;
    for (let c = 0; c < colDefs.length; c += 1) {
      const n = Number(parts[c]);
      if (!Number.isFinite(n)) {
        ok = false;
        break;
      }
      rowNums.push(n);
    }
    if (!ok) continue;
    for (let c = 0; c < colDefs.length; c += 1) {
      cols[colDefs[c]!.key]!.push(rowNums[c]!);
    }
  }

  const xKey = cols.time_s && cols.time_s.length > 0 ? "time_s" : colDefs[0]!.key;
  const x = cols[xKey] ?? [];
  if (x.length === 0) return null;

  if (cols.mx && cols.my && cols.mz && !cols.m_norm) {
    cols.m_norm = cols.mx.map((mx, idx) => Math.hypot(mx, cols.my![idx]!, cols.mz![idx]!));
    units.m_norm = "1";
  }

  const channels: Record<string, { readonly unit: string; readonly values: readonly number[] }> = {};
  for (const [k, vals] of Object.entries(cols)) {
    if (k === xKey) continue;
    channels[k] = { unit: units[k] ?? "1", values: vals };
  }

  return {
    xLabel: xKey === "time_s" ? "t" : xKey,
    xUnit: units[xKey] ?? "s",
    x,
    channels,
  };
}

function findTableTxtRecursive(rootDir: string): string | null {
  if (!existsSync(rootDir)) return null;
  for (const entry of readdirSync(rootDir)) {
    const full = path.join(rootDir, entry);
    const st = statSync(full);
    if (st.isFile() && entry.toLowerCase() === "table.txt") {
      return full;
    }
    if (st.isDirectory()) {
      const nested = findTableTxtRecursive(full);
      if (nested) return nested;
    }
  }
  return null;
}

function parseExpectOutputs(stdoutText: string): {
  readonly checks: FidelityCheckRecord[];
  readonly observables: Record<string, number>;
} {
  const checks: FidelityCheckRecord[] = [];
  const observables: Record<string, number> = {};
  const lines = stdoutText.split(/\r?\n/);
  let idx = 0;
  for (const line of lines) {
    // Matches MuMax3 expect output e.g.: `//expect dE0/dE1 : 5.78e-7 (want 0 +/- 1e-6): OK`
    const m = line.match(
      /expect\s+([^:]+):\s*([+-]?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)\s*(?:\([^)]*\))?.*?(OK|FAIL|PASS)/i,
    );
    if (m) {
      idx += 1;
      const rawName = (m[1] ?? `expect_${idx}`).trim();
      const key = rawName.replace(/[^a-zA-Z0-9_]+/g, "_").replace(/^_|_$/g, "") || `expect_${idx}`;
      const val = Number(m[2]);
      const passed = (m[3] ?? "").toUpperCase() !== "FAIL";
      if (Number.isFinite(val)) {
        observables[key] = val;
      }
      checks.push({
        check_id: `mumax3_expect_${idx}`,
        label: `MuMax3 expect(${rawName})`,
        expected: "within MuMax3 expect tolerance",
        observed: Number.isFinite(val) ? val : m[2],
        passed,
        severity: "error",
      });
    }
  }
  return { checks, observables };
}

function killProcessGroup(pid: number | undefined, signal: NodeJS.Signals): void {
  if (!pid) return;
  try {
    process.kill(-pid, signal);
  } catch {
    try {
      process.kill(pid, signal);
    } catch {
      // Already exited.
    }
  }
}

export class Mumax3OracleAdapter {
  readonly adapterId = "mumax3-oracle-adapter";
  private readonly dockerImage: string | null;
  private readonly mumax3Bin: string | null;
  private readonly dockerBin: string;
  private readonly samplePeriodMs: number;
  private readonly gpuProbe?: GpuProbeFn;

  constructor(options: Mumax3OracleAdapterOptions = {}) {
    this.dockerImage =
      options.dockerImage !== undefined
        ? options.dockerImage?.trim() || null
        : process.env.FULLMAGVALID_MUMAX3_DOCKER_IMAGE?.trim() || null;
    const envBin = process.env.FULLMAGVALID_MUMAX3_BIN?.trim() || null;
    const defaultBin = existsSync("/usr/bin/mumax3") ? "/usr/bin/mumax3" : null;
    this.mumax3Bin =
      options.mumax3Bin !== undefined ? options.mumax3Bin?.trim() || null : envBin ?? defaultBin;
    this.dockerBin = options.dockerBin ?? "docker";
    this.samplePeriodMs = options.samplePeriodMs ?? 200;
    this.gpuProbe = options.gpuProbe;
  }

  isAvailable(): boolean {
    return Boolean(this.dockerImage || (this.mumax3Bin && existsSync(this.mumax3Bin)));
  }

  async detectVersion(): Promise<string> {
    if (this.dockerImage) {
      return `docker:${this.dockerImage}`;
    }
    if (this.mumax3Bin && existsSync(this.mumax3Bin)) {
      try {
        const { stdout, stderr } = await execFileAsync(this.mumax3Bin, ["-v"], { timeout: 5000 });
        const line = (stdout || stderr).split(/\r?\n/).find((l) => l.trim().length > 0);
        if (line) return line.trim().slice(0, 120);
      } catch {
        // Fallback to binary basename if -v is unsupported.
      }
      return path.basename(this.mumax3Bin);
    }
    return "unavailable";
  }

  async executeAttempt(ctx: AttemptExecutionContext): Promise<AttemptExecutionResult> {
    const { assignment } = ctx;
    await ctx.updateStage("checkout_build", "skipped", {
      summary: "MuMax3 Oracle — niezależny od checkoutu Fullmaga (hash .mx3).",
    });

    await ctx.updateStage("readiness", "running", {
      summary: "Weryfikacja dostępności środowiska MuMax3 Oracle (Docker GPU / binarka)...",
    });

    if (!this.isAvailable()) {
      const reason =
        "Brak skonfigurowanego środowiska MuMax3 Oracle (ustaw FULLMAGVALID_MUMAX3_DOCKER_IMAGE lub FULLMAGVALID_MUMAX3_BIN / /usr/bin/mumax3).";
      ctx.appendLog("readiness", `BŁĄD: ${reason}`, "stderr");
      await ctx.updateStage("readiness", "failed", { summary: "missing_oracle_capability" });
      await ctx.updateStage("execution", "skipped", { summary: "Pominięto — brak MuMax3 Oracle." });
      await ctx.flushLogs();
      return {
        status: "failed",
        verdict: "incomplete",
        verifyArtifacts: true,
        solverCompleted: false,
        targetExecutionId: null,
        unsupportedReason: "missing_oracle_capability",
        message: reason,
      };
    }

    // Resolve .mx3 file safely from packageDir
    const requestedScript = assignment.requested_solver_spec?.script_path?.trim() || "reference.mx3";
    const candidateRel = isSafeRelativePath(requestedScript) ? requestedScript : "reference.mx3";
    const mx3Path = path.resolve(ctx.packageDir, candidateRel);
    const resolvedPkg = path.resolve(ctx.packageDir);
    if (!mx3Path.startsWith(`${resolvedPkg}${path.sep}`) || !existsSync(mx3Path)) {
      const msg = `Pakiet badania nie zawiera skryptu MuMax3 '${candidateRel}'.`;
      ctx.appendLog("readiness", `BŁĄD: ${msg}`, "stderr");
      await ctx.updateStage("readiness", "failed", { summary: msg });
      await ctx.updateStage("execution", "skipped", { summary: "Brak pliku .mx3." });
      await ctx.flushLogs();
      return {
        status: "failed",
        verdict: "incomplete",
        verifyArtifacts: true,
        solverCompleted: false,
        targetExecutionId: null,
        message: msg,
      };
    }

    const mx3Bytes = readFileSync(mx3Path);
    const scriptSha256 = createHash("sha256").update(mx3Bytes).digest("hex");
    const oracleVersion = await this.detectVersion();
    const targetExecutionId = `mumax3_${randomUUID().replace(/-/g, "").slice(0, 14)}`;
    await ctx.setTargetExecutionId(targetExecutionId);

    await ctx.updateStage("readiness", "completed", {
      summary: `MuMax3 Oracle gotowy (${oracleVersion})`,
      targetSoftwareVersion: oracleVersion,
    });

    await ctx.updateStage("execution", "running", {
      summary: `Uruchamianie MuMax3 Oracle (${candidateRel})...`,
    });

    // Copy .mx3 into outputDir so MuMax3 writes *.out/ cleanly inside outputDir
    const runMx3Name = "study_oracle.mx3";
    const runMx3Path = path.join(ctx.outputDir, runMx3Name);
    const mumaxOutDir = path.join(ctx.outputDir, "study_oracle.out");
    mkdirSync(ctx.outputDir, { recursive: true });
    writeFileSync(runMx3Path, mx3Bytes);

    let spawnBin: string;
    let spawnArgs: string[];
    if (this.dockerImage) {
      spawnBin = this.dockerBin;
      spawnArgs = [
        "run",
        "--rm",
        "--gpus",
        "all",
        "--network",
        "none",
        "-v",
        `${ctx.outputDir}:/work`,
        "-w",
        "/work",
        this.dockerImage,
        "-o",
        "/work/study_oracle.out",
        `/work/${runMx3Name}`,
      ];
    } else {
      spawnBin = this.mumax3Bin!;
      spawnArgs = ["-o", mumaxOutDir, runMx3Path];
    }

    const telemetry = new ProcessTelemetryCollector({
      attemptId: assignment.attempt_id,
      targetExecutionId,
      requestedProfile: assignment.requested_profile,
      resolvedProfile: "mumax3-cuda-fp32",
      samplePeriodMs: this.samplePeriodMs,
      gpuProbe: this.gpuProbe,
    });

    const startNs = process.hrtime.bigint();
    const stdoutChunks: Buffer[] = [];
    const stderrChunks: Buffer[] = [];
    let stdoutPartial = "";
    let stderrPartial = "";
    ctx.appendLog("execution", `▶ MuMax3 Oracle: ${spawnBin} ${spawnArgs.join(" ")}`, "step");

    const exitCode = await new Promise<number | null>((resolve, reject) => {
      const child = spawn(spawnBin, spawnArgs, {
        cwd: ctx.outputDir,
        env: {
          PATH: process.env.PATH ?? "/usr/local/bin:/usr/bin:/bin",
          HOME: ctx.workDir,
          TMPDIR: ctx.workDir,
        },
        detached: process.platform !== "win32",
        stdio: ["ignore", "pipe", "pipe"],
      });

      if (child.pid) telemetry.start(child.pid);

      child.stdout?.on("data", (chunk: Buffer) => {
        stdoutChunks.push(chunk);
        stdoutPartial += chunk.toString("utf8");
        const lines = stdoutPartial.split(/\r?\n/);
        stdoutPartial = lines.pop() ?? "";
        for (const l of lines) {
          if (l.length > 0) ctx.appendLog("execution", l, "stdout");
        }
      });
      child.stderr?.on("data", (chunk: Buffer) => {
        stderrChunks.push(chunk);
        stderrPartial += chunk.toString("utf8");
        const lines = stderrPartial.split(/\r?\n/);
        stderrPartial = lines.pop() ?? "";
        for (const l of lines) {
          if (l.length > 0) ctx.appendLog("execution", l, "stderr");
        }
      });

      const onAbort = () => {
        killProcessGroup(child.pid, "SIGTERM");
        const force = setTimeout(() => killProcessGroup(child.pid, "SIGKILL"), 2500);
        force.unref();
      };
      if (ctx.signal.aborted) onAbort();
      else ctx.signal.addEventListener("abort", onAbort, { once: true });

      child.on("error", (err) => {
        ctx.signal.removeEventListener("abort", onAbort);
        reject(err);
      });
      child.on("close", (code) => {
        ctx.signal.removeEventListener("abort", onAbort);
        resolve(code);
      });
    });

    if (stdoutPartial.length > 0) ctx.appendLog("execution", stdoutPartial, "stdout");
    if (stderrPartial.length > 0) ctx.appendLog("execution", stderrPartial, "stderr");
    await ctx.flushLogs();

    const solverDurationMs = Math.max(
      1,
      Math.round(Number((process.hrtime.bigint() - startNs) / 1_000_000n)),
    );
    const telemetryPath = path.join(ctx.workDir, "telemetry.jsonl");
    const collectedTelemetry = await telemetry.stop(
      solverDurationMs,
      {
        cpuTimeS: Number((solverDurationMs / 1000).toFixed(4)),
        ramPeakBytes: Math.max(1024 * 1024, process.memoryUsage().rss),
      },
      telemetryPath,
    );

    const stdoutText = Buffer.concat(stdoutChunks).toString("utf8");
    const stderrText = Buffer.concat(stderrChunks).toString("utf8");

    // Parse table.txt and expect() outputs into canonical series.json + observables.json
    const observables: Record<string, number> = {};
    const tablePath = findTableTxtRecursive(ctx.outputDir);
    let parsedSeries: ParsedMumaxTable | null = null;
    if (tablePath && existsSync(tablePath)) {
      const tableText = readFileSync(tablePath, "utf8");
      parsedSeries = parseMumax3TableTxt(tableText);
      if (parsedSeries) {
        for (const [k, ch] of Object.entries(parsedSeries.channels)) {
          const last = ch.values[ch.values.length - 1];
          if (typeof last === "number" && Number.isFinite(last)) {
            observables[`${k}_final`] = last;
            if (!(k in observables)) observables[k] = last;
          }
        }
        writeFileSync(
          path.join(ctx.outputDir, "series.json"),
          JSON.stringify(parsedSeries, null, 2) + "\n",
          "utf8",
        );
      }
      await ctx.uploadArtifact("table.txt", Buffer.from(tableText, "utf8"), "text/plain; charset=utf-8", "worker");
    }

    const expectRes = parseExpectOutputs(`${stdoutText}\n${stderrText}`);
    for (const [k, v] of Object.entries(expectRes.observables)) {
      observables[k] = v;
    }

    writeFileSync(
      path.join(ctx.outputDir, "observables.json"),
      JSON.stringify(observables, null, 2) + "\n",
      "utf8",
    );

    const resolvedSpec: ResolvedSolverSpec = {
      engine: "mumax3",
      discretization: "fdm",
      device: "gpu",
      precision: "single",
      fdm_precision_policy: "mumax3_native_fp32",
      oracle_version: oracleVersion,
      gpu_name: collectedTelemetry.summary.gpu_device_id ?? null,
      cuda_version: collectedTelemetry.summary.gpu_driver_version ?? null,
      script_sha256: scriptSha256,
    };

    const oracleExecJson = {
      target_execution_id: targetExecutionId,
      resolved_lane: "fdm_gpu",
      resolved_solver_spec: resolvedSpec,
      fidelity_status: expectRes.checks.some((c) => !c.passed) ? "diverged" : "verified",
      fidelity_checks: expectRes.checks,
      script_sha256: scriptSha256,
    };
    writeFileSync(
      path.join(ctx.outputDir, "oracle_execution.json"),
      JSON.stringify(oracleExecJson, null, 2) + "\n",
      "utf8",
    );

    await ctx.uploadArtifact(
      "telemetry.jsonl",
      collectedTelemetry.jsonlContent,
      "application/x-ndjson; charset=utf-8",
      "observer",
    );
    await ctx.uploadArtifact("stdout.log", Buffer.from(stdoutText, "utf8"), "text/plain; charset=utf-8", "worker");
    await ctx.uploadArtifact("stderr.log", Buffer.from(stderrText, "utf8"), "text/plain; charset=utf-8", "worker");
    await ctx.uploadFile("observables.json", path.join(ctx.outputDir, "observables.json"), "application/json; charset=utf-8", "worker");
    await ctx.uploadFile("oracle_execution.json", path.join(ctx.outputDir, "oracle_execution.json"), "application/json; charset=utf-8", "worker");
    if (parsedSeries) {
      await ctx.uploadFile("series.json", path.join(ctx.outputDir, "series.json"), "application/json; charset=utf-8", "worker");
    }

    const ok = exitCode === 0;
    await ctx.updateStage("execution", ctx.isCancelled() ? "cancelled" : ok ? "completed" : "failed", {
      summary: ok
        ? `MuMax3 Oracle ukończony w ${solverDurationMs} ms (${Object.keys(observables).length} obserwabli)`
        : `MuMax3 Oracle zakończony błędem (exit=${String(exitCode)})`,
    });

    return {
      status: ctx.isCancelled() ? "cancelled" : ok ? "completed" : "failed",
      verdict: ctx.isCancelled() ? "cancelled" : ctx.isTimedOut() ? "timed_out" : undefined,
      verifyArtifacts: true,
      solverCompleted: ok,
      solverExitCode: exitCode,
      targetConfirmedStopped: true,
      resolvedProfile: "mumax3-cuda-fp32",
      targetSoftwareVersion: oracleVersion,
      resolvedLane: "fdm_gpu",
      resolvedSolverSpec: resolvedSpec,
      fidelityStatus: expectRes.checks.some((c) => !c.passed) ? "diverged" : "verified",
      fidelityChecks: expectRes.checks,
      targetExecutionId,
      solverDurationMs,
      telemetry: collectedTelemetry.summary,
      message: ok
        ? `MuMax3 Oracle (${oracleVersion}) ukończony w ${solverDurationMs} ms.`
        : `MuMax3 Oracle zakończył się błędem (kod wyjścia ${String(exitCode)}).`,
    };
  }
}
