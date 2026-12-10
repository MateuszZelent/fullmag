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
  type OvfSummaryRecord,
  type ResolvedSolverSpec,
} from "@testlab/contracts";
import {
  findFinalMagnetizationOvf,
  parseOvf2Buffer,
  toOvfSummaryRecord,
} from "./ovf-parser.js";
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
  e_exch: { key: "e_exch", unit: "J" },
  e_demag: { key: "e_demag", unit: "J" },
  e_zeeman: { key: "e_ext", unit: "J" },
  e_anis: { key: "e_anis", unit: "J" },
  e_dmi: { key: "e_dmi", unit: "J" },
};

export function parseMumax3TableTxt(raw: string, mx3Source?: string): ParsedMumaxTable | null {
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

  // Keep the original table fields. In MuMax3 E_exch includes DMI as well as exchange.
  if (channels.e_anis?.unit === "J" && !channels.e_ani) {
    channels.e_ani = channels.e_anis;
  }
  if (channels.e_exch?.unit === "J" && !channels.e_ex && mx3Source !== undefined) {
    const source = mx3Source.replace(/^\s*(?:Dind|Dbulk)\s*=\s*[+-]?0(?:\.0*)?(?:e[+-]?\d+)?\s*;?\s*(?:\/\/[^\n]*)?$/gim, "");
    if (!/\b(?:(?:ext_(?:Inter|Scale))?D(?:ind|bulk)|Include|TableAddAs|TableAddVar)\b/i.test(source)) {
      channels.e_ex = channels.e_exch;
    }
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

// Go's float formatting includes NaN and signed Inf. Match the fixed suffix so
// a free-form MuMax3 label can itself contain colons, brackets or Unicode.
const MUMAX_NUMBER = "[+-]?(?:(?:\\d+(?:\\.\\d*)?|\\.\\d+)(?:[eE][+-]?\\d+)?|Inf(?:inity)?|NaN)";
const EXPECT_FAILURE = new RegExp(
  "^\\s*//\\s*(.*?)\\s*:\\s*have:\\s*(" + MUMAX_NUMBER + ")\\s+want:\\s*(" + MUMAX_NUMBER
    + ")\\s*(?:±|\\+/-)\\s*(" + MUMAX_NUMBER + ")\\s*$", "i",
);
const EXPECT_RESULT = new RegExp(
  "^\\s*//\\s*(.*?)\\s*:\\s*(" + MUMAX_NUMBER + ")\\s+(OK|FAIL|PASS)\\s*$", "i",
);
const EXPECT_VERBOSE = new RegExp(
  "^\\s*(?://\\s*)?expectv?\\s+(.*?)\\s*:\\s*(" + MUMAX_NUMBER
    + ")\\s*\\(want\\s+[^)]*\\)\\s*:?\\s*(OK|FAIL|PASS)\\s*$", "i",
);
const PHYSICAL_CHANNEL = /^(?:m[xyz]|m_norm|time_s|e_(?:total|anis?|ex(?:ch)?|demag|dmi|zeeman|ext))$/i;

const MUMAX_ORACLE_CAPTURE_VERSION = "ovf_epilogue_v2";
const MAX_OVF_UPLOAD_BYTES = 16 * 1024 * 1024;

function isMx3SourceWithoutActiveDmi(mx3Source: string | undefined): boolean {
  if (mx3Source === undefined) return false;
  const source = mx3Source.replace(
    /^\s*(?:Dind|Dbulk)\s*=\s*[+-]?0(?:\.0*)?(?:e[+-]?\d+)?\s*;?\s*(?:\/\/[^\n]*)?$/gim,
    "",
  );
  return !/\b(?:(?:ext_(?:Inter|Scale))?D(?:ind|bulk)|Include|TableAddAs|TableAddVar)\b/i.test(
    source,
  );
}

function stripMx3CommentsForEpilogue(mx3Source: string): string {
  // Remove /* ... */ block comments and // line comments while preserving newlines.
  const withoutBlocks = mx3Source.replace(/\/\*[\s\S]*?\*\//g, (m) => m.replace(/[^\n]/g, " "));
  return withoutBlocks.replace(/\/\/[^\n]*/g, "");
}

export function buildSafeFinalStateEpilogue(mx3Source: string): {
  readonly script: string;
  readonly appendedLines: readonly string[];
} {
  const cleaned = stripMx3CommentsForEpilogue(mx3Source);
  const hasSimulationSetup =
    /\b(?:SetGridsize|SetMesh|Run|Relax|Minimize|Steps)\s*\(/i.test(cleaned);
  if (!hasSimulationSetup) {
    return { script: mx3Source, appendedLines: [] };
  }

  const evolutionRe = /\b(?:Run|Relax|Minimize|Steps)\s*\(/gi;
  let lastEvolutionEnd = 0;
  let m: RegExpExecArray | null;
  while ((m = evolutionRe.exec(cleaned)) !== null) {
    lastEvolutionEnd = m.index + m[0].length;
  }

  const tail = cleaned.slice(lastEvolutionEnd);
  const hasFinalTableSave = /\bTableSave\s*\(/i.test(tail);
  const hasFinalMSave =
    /\bSave\s*\(\s*m\s*\)/i.test(tail) || /\bSaveAs\s*\(\s*m\s*,/i.test(tail);

  const appendedLines: string[] = [];
  if (!hasFinalTableSave) {
    appendedLines.push("TableSave()");
  }
  if (!hasFinalMSave) {
    appendedLines.push('SaveAs(m, "__fmv_final_m")');
  }
  appendedLines.push(
    'print("__FMV_SCALAR__:e_total=", E_total.Get())',
    'print("__FMV_SCALAR__:e_exch=", E_exch.Get())',
    'print("__FMV_SCALAR__:e_demag=", E_demag.Get())',
    'print("__FMV_SCALAR__:e_anis=", E_anis.Get())',
    'print("__FMV_SCALAR__:e_ext=", E_Zeeman.Get())',
  );

  const base = mx3Source.endsWith("\n") ? mx3Source : `${mx3Source}\n`;
  const script = [
    base,
    "// --- FullMagValid non-destructive final-state capture epilogue ---",
    ...appendedLines,
    "",
  ].join("\n");
  return { script, appendedLines };
}

const FMV_SCALAR_LINE_RE = new RegExp(
  "^\\s*(?://\\s*)?__FMV_SCALAR__:([a-z0-9_]+)\\s*=\\s*(" + MUMAX_NUMBER + ")\\s*$",
  "i",
);

export function parseFmvScalarOutputs(
  stdoutText: string,
  mx3Source?: string,
): Record<string, number> {
  const out: Record<string, number> = Object.create(null);
  const allowPureExchangeAlias = isMx3SourceWithoutActiveDmi(mx3Source);
  for (const line of stdoutText.split(/\r?\n/)) {
    const match = FMV_SCALAR_LINE_RE.exec(line);
    if (!match) continue;
    const key = match[1]!.toLowerCase();
    const val = Number(match[2]);
    if (!Number.isFinite(val)) continue;
    switch (key) {
      case "e_total":
        out.e_total_final = val;
        out.e_total = val;
        break;
      case "e_exch":
        out.e_exch_final = val;
        out.e_exch = val;
        if (allowPureExchangeAlias) {
          out.e_ex_final = val;
          out.e_ex = val;
        }
        break;
      case "e_demag":
        out.e_demag_final = val;
        out.e_demag = val;
        break;
      case "e_anis":
        out.e_ani_final = val;
        out.e_ani = val;
        out.e_anis_final = val;
        out.e_anis = val;
        break;
      case "e_ext":
        out.e_ext_final = val;
        out.e_ext = val;
        break;
      default:
        break;
    }
  }
  return out;
}

export function parseExpectOutputs(stdoutText: string): {
  readonly checks: FidelityCheckRecord[];
  readonly observables: Record<string, number>;
} {
  const checks: FidelityCheckRecord[] = [];
  const observables: Record<string, number> = Object.create(null);
  for (const line of stdoutText.split(/\r?\n/)) {
    const failure = EXPECT_FAILURE.exec(line);
    const match = failure ?? EXPECT_VERBOSE.exec(line) ?? EXPECT_RESULT.exec(line);
    if (!match) continue;
    const idx = checks.length + 1;
    const name = match[1]!.trim() || "expect_" + idx;
    const value = Number(match[2]);
    if (Number.isFinite(value)) {
      observables["expect:" + name] = value;
      // Preserve existing manually authored criteria, while reserving table channels.
      const legacy = name.replace(/[^a-zA-Z0-9_]+/g, "_").replace(/^_+|_+$/g, "");
      if (legacy && !/_final$/i.test(legacy) && !PHYSICAL_CHANNEL.test(legacy)) {
        observables[legacy] = value;
      }
    }
    checks.push({
      check_id: "mumax3_expect_" + idx,
      label: "MuMax3 expect(" + name + ")",
      expected: failure ? failure[3] + " ± " + failure[4] : "within MuMax3 expect tolerance",
      observed: Number.isFinite(value) ? value : match[2]!,
      passed: !failure && match[3]!.toUpperCase() !== "FAIL" && Number.isFinite(value),
      severity: "error",
    });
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

    // Copy .mx3 into outputDir (with safe non-destructive final-state capture epilogue on working copy only)
    const runMx3Name = "study_oracle.mx3";
    const runMx3Path = path.join(ctx.outputDir, runMx3Name);
    const mumaxOutDir = path.join(ctx.outputDir, "study_oracle.out");
    mkdirSync(ctx.outputDir, { recursive: true });
    const rawMx3Text = mx3Bytes.toString("utf8");
    const epilogue = buildSafeFinalStateEpilogue(rawMx3Text);
    const executedBytes = Buffer.from(epilogue.script, "utf8");
    const executedScriptSha256 = createHash("sha256").update(executedBytes).digest("hex");
    writeFileSync(runMx3Path, executedBytes);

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

    // Parse table.txt, final magnetization .ovf, __FMV_SCALAR__ energies, and expect() outputs
    const observables: Record<string, number> = {};
    const tablePath = findTableTxtRecursive(ctx.outputDir);
    let parsedSeries: ParsedMumaxTable | null = null;
    if (tablePath && existsSync(tablePath)) {
      const tableText = readFileSync(tablePath, "utf8");
      parsedSeries = parseMumax3TableTxt(tableText, rawMx3Text);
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

    const fidelityChecks: FidelityCheckRecord[] = [];
    let ovfSummaryRecord: OvfSummaryRecord | null = null;
    let ovfFileToUpload: string | null = null;
    const ovfPath = findFinalMagnetizationOvf(ctx.outputDir);
    if (ovfPath && existsSync(ovfPath)) {
      try {
        const ovfBuf = readFileSync(ovfPath);
        const parsedOvf = parseOvf2Buffer(ovfBuf);
        const canUploadOvf = ovfBuf.length <= MAX_OVF_UPLOAD_BYTES;
        ovfSummaryRecord = toOvfSummaryRecord(parsedOvf, {
          file: canUploadOvf ? "final_m.ovf" : path.basename(ovfPath),
          sourcePath: path.relative(ctx.outputDir, ovfPath).replace(/\\/g, "/"),
          ovfUploaded: canUploadOvf,
          ovfUploadSkippedReason: canUploadOvf
            ? null
            : `OVF size ${ovfBuf.length} bytes exceeds ${MAX_OVF_UPLOAD_BYTES} byte upload cap`,
        });
        if (canUploadOvf) {
          ovfFileToUpload = ovfPath;
        }
        observables.ovf_mx_final = parsedOvf.ovf_mx_final;
        observables.ovf_my_final = parsedOvf.ovf_my_final;
        observables.ovf_mz_final = parsedOvf.ovf_mz_final;
        observables.ovf_m_norm_final = parsedOvf.ovf_m_norm_final;
        observables.ovf_grid_mx_final = parsedOvf.ovf_grid_mx_final;
        observables.ovf_grid_my_final = parsedOvf.ovf_grid_my_final;
        observables.ovf_grid_mz_final = parsedOvf.ovf_grid_mz_final;
        observables.ovf_active_cells = parsedOvf.active_cells;
        observables.ovf_total_cells = parsedOvf.total_cells;
        observables.ovf_active_fraction = parsedOvf.active_fraction;
        observables.ovf_m_rms_x = parsedOvf.ovf_m_rms_x;
        observables.ovf_m_rms_y = parsedOvf.ovf_m_rms_y;
        observables.ovf_m_rms_z = parsedOvf.ovf_m_rms_z;
        observables.ovf_m_norm_max_err = parsedOvf.ovf_m_norm_max_err;

        if (parsedOvf.ovf_masked_geometry) {
          // Preserve MuMax3 full-grid table.txt averages separately and align canonical mx_final/my_final/mz_final
          // with active magnetic cells so masked SetGeom comparisons match Fullmag magnetic-domain averages.
          if (typeof observables.mx_final === "number") observables.table_mx_final = observables.mx_final;
          if (typeof observables.my_final === "number") observables.table_my_final = observables.my_final;
          if (typeof observables.mz_final === "number") observables.table_mz_final = observables.mz_final;
          if (typeof observables.m_norm_final === "number") {
            observables.table_m_norm_final = observables.m_norm_final;
          }
          observables.mx_final = parsedOvf.ovf_mx_final;
          observables.my_final = parsedOvf.ovf_my_final;
          observables.mz_final = parsedOvf.ovf_mz_final;
          observables.m_norm_final = parsedOvf.ovf_m_norm_final;
          observables.mx = parsedOvf.ovf_mx_final;
          observables.my = parsedOvf.ovf_my_final;
          observables.mz = parsedOvf.ovf_mz_final;
          observables.m_norm = parsedOvf.ovf_m_norm_final;
        } else {
          if (!Object.hasOwn(observables, "mx_final")) {
            observables.mx_final = parsedOvf.ovf_mx_final;
            observables.mx = parsedOvf.ovf_mx_final;
          }
          if (!Object.hasOwn(observables, "my_final")) {
            observables.my_final = parsedOvf.ovf_my_final;
            observables.my = parsedOvf.ovf_my_final;
          }
          if (!Object.hasOwn(observables, "mz_final")) {
            observables.mz_final = parsedOvf.ovf_mz_final;
            observables.mz = parsedOvf.ovf_mz_final;
          }
          if (!Object.hasOwn(observables, "m_norm_final")) {
            observables.m_norm_final = parsedOvf.ovf_m_norm_final;
            observables.m_norm = parsedOvf.ovf_m_norm_final;
          }
        }
        writeFileSync(
          path.join(ctx.outputDir, "ovf_summary.json"),
          JSON.stringify(ovfSummaryRecord, null, 2) + "\n",
          "utf8",
        );
      } catch (ovfErr) {
        const msg = ovfErr instanceof Error ? ovfErr.message : String(ovfErr);
        ctx.appendLog("execution", `OSTRZEŻENIE OVF (${path.basename(ovfPath)}): ${msg}`, "stderr");
        fidelityChecks.push({
          check_id: "mumax3_ovf_parse",
          label: `Odczyt OVF (${path.basename(ovfPath)})`,
          expected: "valid OVF 2.0 magnetization file",
          observed: msg,
          passed: false,
          severity: "warning",
        });
      }
    }

    const combinedOutput = `${stdoutText}\n${stderrText}`;
    const fmvScalars = parseFmvScalarOutputs(combinedOutput, rawMx3Text);
    for (const [k, v] of Object.entries(fmvScalars)) {
      if (!Object.hasOwn(observables, k)) observables[k] = v;
    }

    const expectRes = parseExpectOutputs(combinedOutput);
    fidelityChecks.push(...expectRes.checks);
    for (const [k, v] of Object.entries(expectRes.observables)) {
      if (!Object.hasOwn(observables, k)) observables[k] = v;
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
      fidelity_checks: fidelityChecks,
      script_sha256: scriptSha256,
      executed_script_sha256: executedScriptSha256,
      oracle_capture_version: MUMAX_ORACLE_CAPTURE_VERSION,
      auto_capture_epilogue: epilogue.appendedLines,
      ovf_summary: ovfSummaryRecord,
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
    if (ovfSummaryRecord) {
      await ctx.uploadFile(
        "ovf_summary.json",
        path.join(ctx.outputDir, "ovf_summary.json"),
        "application/json; charset=utf-8",
        "worker",
      );
    }
    if (ovfFileToUpload) {
      await ctx.uploadFile(
        "final_m.ovf",
        ovfFileToUpload,
        "application/octet-stream",
        "worker",
      );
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
      fidelityChecks,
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
