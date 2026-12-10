import { execFile, spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  realpathSync,
  writeFileSync,
  type Stats,
} from "node:fs";
import path from "node:path";
import { promisify } from "node:util";

import {
  isSafeRelativePath,
  type FidelityCheckRecord,
  type FidelityStatusKind,
  type ResolvedSolverSpec,
} from "@testlab/contracts";
import {
  isRealGpuUuid,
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

function findTableTxtRecursive(
  rootDir: string,
  currentDir = rootDir,
  rootReal?: string,
): string | null {
  if (!existsSync(currentDir)) return null;
  let resolvedRoot: string;
  try {
    resolvedRoot = rootReal ?? realpathSync(rootDir);
  } catch {
    return null;
  }
  const rootPrefix = resolvedRoot.endsWith(path.sep) ? resolvedRoot : `${resolvedRoot}${path.sep}`;
  for (const entry of readdirSync(currentDir)) {
    const full = path.join(currentDir, entry);
    let st: Stats;
    try {
      st = lstatSync(full);
    } catch {
      continue;
    }
    if (st.isSymbolicLink()) {
      continue;
    }
    let resolvedFull: string;
    try {
      resolvedFull = realpathSync(full);
    } catch {
      continue;
    }
    if (!resolvedFull.startsWith(rootPrefix)) {
      continue;
    }
    if (st.isFile() && entry.toLowerCase() === "table.txt") {
      return full;
    }
    if (st.isDirectory()) {
      const nested = findTableTxtRecursive(rootDir, full, resolvedRoot);
      if (nested) return nested;
    }
  }
  return null;
}

function resolveCanonicalExpectAlias(rawName: string): string | null {
  const norm = rawName.trim().toLowerCase().replace(/\s+/g, "");
  switch (norm) {
    case "m[0]":
    case "m_0":
    case "mx":
      return "mx_final";
    case "m[1]":
    case "m_1":
    case "my":
      return "my_final";
    case "m[2]":
    case "m_2":
    case "mz":
      return "mz_final";
    case "e_total":
      return "e_total_final";
    case "e_anis":
    case "e_ani":
      return "e_ani_final";
    case "e_exch":
    case "e_ex":
      return "e_ex_final";
    case "e_demag":
      return "e_demag_final";
    case "e_zeeman":
    case "e_ext":
      return "e_ext_final";
    default:
      return null;
  }
}

export function parseExpectOutputs(stdoutText: string): {
  readonly checks: FidelityCheckRecord[];
  readonly observables: Record<string, number>;
} {
  const checks: FidelityCheckRecord[] = [];
  const observables: Record<string, number> = {};
  const lines = stdoutText.split(/\r?\n/);
  let idx = 0;

  const recordObservable = (rawName: string, key: string, val: number): void => {
    if (!Number.isFinite(val)) return;
    observables[key] = val;
    const alias = resolveCanonicalExpectAlias(rawName);
    if (alias) {
      observables[alias] = val;
    }
  };

  for (const line of lines) {
    // 1. Real MuMax3 3.10 failure format (`external_solvers/3/engine/util.go:65`):
    //    `//m[0] :  have:  0.50  want:  0.59 ± 0.001`
    const failMatch = line.match(
      /^\s*\/\/\s*([^:\r\n]{1,80}?)\s*:\s*have:\s*([+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?|NaN)\s+want:\s*([+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?|NaN)\s*(?:±|\+\/-)\s*([+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?)\s*$/i,
    );
    if (failMatch) {
      idx += 1;
      const rawName = (failMatch[1] ?? `expect_${idx}`).trim();
      const key = rawName.replace(/[^a-zA-Z0-9_]+/g, "_").replace(/^_|_$/g, "") || `expect_${idx}`;
      const val = Number(failMatch[2]);
      const wantStr = failMatch[3]!.trim();
      const tolStr = failMatch[4]!.trim();
      recordObservable(rawName, key, val);
      checks.push({
        check_id: `mumax3_expect_${idx}`,
        label: `MuMax3 expect(${rawName})`,
        expected: `${wantStr} ± ${tolStr}`,
        observed: Number.isFinite(val) ? val : failMatch[2]!.trim(),
        passed: false,
        severity: "error",
      });
      continue;
    }

    // 2. Real MuMax3 3.10 pass output (`//energy_ratio_R : 3.4916e-07 OK`, `//m[0] : 0.59293 OK`,
    //    `//edge canting : 0.12 OK`) and verbose expect output (`//expect dE0/dE1 : 5.78e-7 (want 0 +/- 1e-6): OK`).
    const m =
      line.match(
        /expectv?\s+([^:\r\n]+?)\s*:\s*([+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?)\s*(?:\([^)]*\))?.*?(OK|FAIL|PASS)/i,
      ) ??
      line.match(
        /^\s*\/\/\s*([A-Za-z0-9_][A-Za-z0-9_./+\-[\] ]{0,79}?)\s*:\s*([+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?)\s*(?:\([^)]*\))?\s*:?\s*(OK|FAIL|PASS)\s*$/i,
      );
    if (m) {
      idx += 1;
      const rawName = (m[1] ?? `expect_${idx}`).trim();
      const key = rawName.replace(/[^a-zA-Z0-9_]+/g, "_").replace(/^_|_$/g, "") || `expect_${idx}`;
      const val = Number(m[2]);
      const passed = (m[3] ?? "").toUpperCase() !== "FAIL";
      recordObservable(rawName, key, val);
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

    // Resolve .mx3 file strictly from packageDir (fail-closed — NO silent fallback to reference.mx3).
    const rawRequestedScript = assignment.requested_solver_spec?.script_path;
    const hasRequestedScript =
      rawRequestedScript !== undefined &&
      rawRequestedScript !== null &&
      rawRequestedScript.trim().length > 0;
    const candidateRel = hasRequestedScript ? rawRequestedScript.trim() : "reference.mx3";
    let resolvedPkg: string;
    try {
      resolvedPkg = realpathSync(ctx.packageDir);
    } catch {
      resolvedPkg = path.resolve(ctx.packageDir);
    }
    const pkgPrefix = resolvedPkg.endsWith(path.sep) ? resolvedPkg : `${resolvedPkg}${path.sep}`;

    if (!isSafeRelativePath(candidateRel)) {
      const msg = `Nieprawidłowa ścieżka skryptu MuMax3 '${candidateRel}' (odrzucenie fail-closed bez fallbacku do reference.mx3).`;
      ctx.appendLog("readiness", `BŁĄD: ${msg}`, "stderr");
      await ctx.updateStage("readiness", "failed", { summary: msg });
      await ctx.updateStage("execution", "skipped", { summary: "Nieprawidłowy script_path." });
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

    const mx3Path = path.resolve(ctx.packageDir, candidateRel);
    let mx3Safe = false;
    if (existsSync(mx3Path)) {
      try {
        const st = lstatSync(mx3Path);
        mx3Safe =
          !st.isSymbolicLink() &&
          st.isFile() &&
          realpathSync(mx3Path).startsWith(pkgPrefix);
      } catch {
        mx3Safe = false;
      }
    }
    if (!mx3Safe) {
      const msg = `Pakiet badania nie zawiera skryptu MuMax3 '${candidateRel}' (brak cichego fallbacku).`;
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

    const allocatedGpu = assignment.allocated_gpu ?? null;
    const realGpuUuid = isRealGpuUuid(allocatedGpu?.uuid) ? allocatedGpu!.uuid.trim() : null;
    const executionNodeId = assignment.allocated_node_id ?? allocatedGpu?.node_id ?? null;

    let spawnBin: string;
    let spawnArgs: string[];
    const dockerContainerName = this.dockerImage
      ? `fmv-mumax3-${randomUUID().replace(/-/g, "").slice(0, 16)}`
      : null;
    if (this.dockerImage) {
      spawnBin = this.dockerBin;
      spawnArgs = [
        "run",
        "--rm",
        "--name",
        dockerContainerName!,
        "--gpus",
        realGpuUuid ? `device=${realGpuUuid}` : "all",
        "--network",
        "none",
        "--cap-drop=ALL",
        "--security-opt=no-new-privileges",
        "--pids-limit=256",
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
      const cacheDir = process.env.FULLMAGVALID_MUMAX3_CACHE_DIR?.trim();
      spawnArgs =
        cacheDir && existsSync(cacheDir)
          ? ["-cache", cacheDir, "-o", mumaxOutDir, runMx3Path]
          : ["-o", mumaxOutDir, runMx3Path];
    }

    const removeDockerContainerAsync = (): void => {
      if (!dockerContainerName) return;
      try {
        const rmChild = spawn(this.dockerBin, ["rm", "-f", dockerContainerName], {
          stdio: "ignore",
          detached: false,
        });
        rmChild.on("error", () => {
          // Best-effort cleanup; ignore if container is already gone.
        });
        rmChild.unref();
      } catch {
        // Best-effort cleanup.
      }
    };

    const telemetry = new ProcessTelemetryCollector({
      attemptId: assignment.attempt_id,
      targetExecutionId,
      requestedProfile: assignment.requested_profile,
      resolvedProfile: "mumax3-cuda-fp32",
      targetGpuUuid: realGpuUuid,
      samplePeriodMs: this.samplePeriodMs,
      gpuProbe: this.gpuProbe,
    });

    const startNs = process.hrtime.bigint();
    const stdoutChunks: Buffer[] = [];
    const stderrChunks: Buffer[] = [];
    let stdoutPartial = "";
    let stderrPartial = "";
    ctx.appendLog(
      "execution",
      `▶ MuMax3 Oracle${realGpuUuid ? ` [GPU ${realGpuUuid}]` : ""}: ${spawnBin} ${spawnArgs.join(" ")}`,
      "step",
    );

    const exitCode = await new Promise<number | null>((resolve, reject) => {
      const childEnv: Record<string, string> = {
        PATH: process.env.PATH ?? "/usr/local/bin:/usr/bin:/bin",
        HOME: ctx.workDir,
        TMPDIR: ctx.workDir,
      };
      for (const safeKey of [
        "LD_LIBRARY_PATH",
        "CUDA_VISIBLE_DEVICES",
        "NVIDIA_VISIBLE_DEVICES",
        "NVIDIA_DRIVER_CAPABILITIES",
      ]) {
        const val = process.env[safeKey];
        if (typeof val === "string" && val.length > 0) {
          childEnv[safeKey] = val;
        }
      }
      // Pin native MuMax3 strictly to the assigned GPU UUID, overriding inherited env.
      if (realGpuUuid) {
        childEnv.CUDA_VISIBLE_DEVICES = realGpuUuid;
        childEnv.NVIDIA_VISIBLE_DEVICES = realGpuUuid;
        childEnv.TESTLAB_ALLOCATED_GPU_UUID = realGpuUuid;
      }
      if (executionNodeId) {
        childEnv.TESTLAB_ALLOCATED_NODE_ID = executionNodeId;
      }
      const child = spawn(spawnBin, spawnArgs, {
        cwd: ctx.outputDir,
        env: childEnv,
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
        removeDockerContainerAsync();
        killProcessGroup(child.pid, "SIGTERM");
        const force = setTimeout(() => {
          removeDockerContainerAsync();
          killProcessGroup(child.pid, "SIGKILL");
        }, 2500);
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

    const cancelled = ctx.isCancelled();
    const timedOut = ctx.isTimedOut();
    if (dockerContainerName && (cancelled || timedOut || exitCode !== 0)) {
      await execFileAsync(this.dockerBin, ["rm", "-f", dockerContainerName], {
        timeout: 5000,
      }).catch(() => {
        // Container may already have been removed by --rm or earlier cleanup.
      });
    }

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

    // MuMax3 prints this banner after creating the CUDA context. With a one-device
    // grant the reported context is bound to the allocated UUID on either launch path.
    const gpuBanner = `${stdoutText}\n${stderrText}`.match(
      /^\/\/\s*(?:GPU info:\s*|Using CUDA 0:\s*)([^(\r\n]+?)(?:\s*\(|\r?$)/m,
    );
    const confirmedGpuModel = gpuBanner?.[1]?.trim() || null;
    const confirmedGpuUuid = confirmedGpuModel && exitCode === 0 ? realGpuUuid : null;

    const resolvedSpec: ResolvedSolverSpec = {
      engine: "mumax3",
      discretization: "fdm",
      device: "gpu",
      precision: "single",
      fdm_precision_policy: "mumax3_native_fp32",
      oracle_version: oracleVersion,
      gpu_name: confirmedGpuModel ?? confirmedGpuUuid ?? null,
      gpu_model: confirmedGpuModel,
      gpu_uuid: confirmedGpuUuid,
      host_node_id: executionNodeId,
      cuda_version: collectedTelemetry.summary.gpu_driver_version ?? null,
      script_sha256: scriptSha256,
    };

    const ok = exitCode === 0 && !cancelled && !timedOut;
    const hasFailedExpect = expectRes.checks.some((c) => !c.passed);
    const fidelityStatus: FidelityStatusKind = hasFailedExpect
      ? "diverged"
      : !ok
        ? "not_applicable"
        : "verified";

    const oracleExecJson = {
      target_execution_id: targetExecutionId,
      resolved_lane: "fdm_gpu",
      resolved_solver_spec: resolvedSpec,
      host_node_id: executionNodeId,
      allocated_gpu_uuid: realGpuUuid,
      confirmed_gpu_uuid: confirmedGpuUuid,
      confirmed_gpu_model: confirmedGpuModel,
      fidelity_status: fidelityStatus,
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

    await ctx.updateStage("execution", cancelled ? "cancelled" : ok ? "completed" : "failed", {
      summary: ok
        ? `MuMax3 Oracle ukończony w ${solverDurationMs} ms (${Object.keys(observables).length} obserwabli)`
        : cancelled
          ? "MuMax3 Oracle anulowany przez operatora"
          : timedOut
            ? `MuMax3 Oracle przekroczył limit czasu ${assignment.timeout_s} s`
            : `MuMax3 Oracle zakończony błędem (exit=${String(exitCode)})`,
    });

    return {
      status: cancelled ? "cancelled" : ok ? "completed" : "failed",
      verdict: cancelled ? "cancelled" : timedOut ? "timed_out" : undefined,
      verifyArtifacts: true,
      solverCompleted: ok,
      solverExitCode: exitCode,
      targetConfirmedStopped: true,
      resolvedProfile: "mumax3-cuda-fp32",
      targetSoftwareVersion: oracleVersion,
      resolvedLane: "fdm_gpu",
      resolvedSolverSpec: resolvedSpec,
      fidelityStatus,
      fidelityChecks: expectRes.checks,
      targetExecutionId,
      executionNodeId,
      confirmedGpuUuid,
      confirmedGpuModel,
      solverDurationMs,
      telemetry: collectedTelemetry.summary,
      message: ok
        ? `MuMax3 Oracle (${oracleVersion}) ukończony w ${solverDurationMs} ms.`
        : `MuMax3 Oracle zakończył się błędem (kod wyjścia ${String(exitCode)}).`,
    };
  }
}
