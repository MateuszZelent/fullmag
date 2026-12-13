import { execFile, spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import {
  closeSync,
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  openSync,
  readFileSync,
  readSync,
  realpathSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

import {
  hasEnergyRatioAssertion,
  isSafeRelativePath,
  type FidelityCheckRecord,
  type FidelityStatusKind,
  type OvfSummaryRecord,
  type ResolvedSolverSpec,
} from "@testlab/contracts";
import { bindGroupCancellation, drainNativeGroup } from "./process-group.js";
import {
  findDirectOutputFile,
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

export type OracleCommandRunner = (
  bin: string,
  args: readonly string[],
  options?: { readonly timeoutMs?: number; readonly env?: NodeJS.ProcessEnv },
) => Promise<{ readonly stdout: string; readonly stderr: string }>;

export interface Mumax3OracleAdapterOptions {
  readonly dockerImage?: string | null;
  readonly mumax3Bin?: string | null;
  readonly dockerBin?: string;
  readonly nvidiaSmiBin?: string;
  readonly pythonBin?: string;
  readonly samplePeriodMs?: number;
  readonly gpuProbe?: GpuProbeFn;
  readonly epilogueVersion?: string;
  readonly oracleOvfCacheDir?: string | null;
  readonly commandRunner?: OracleCommandRunner;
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
export const FMV_MUMAX3_EPILOGUE_VERSION = "fmv-epilogue-v2";
export const OVF_STREAM_UPLOAD_THRESHOLD_BYTES = 4 * 1024 * 1024;

export function resolveOracleOvfCachePath(
  scriptSha256: string,
  cacheRootDir?: string | null,
): string {
  const cleanSha = scriptSha256.trim().toLowerCase();
  if (!/^[a-f0-9]{64}$/.test(cleanSha)) {
    throw new Error(`Invalid script_sha256 for oracle OVF cache: '${scriptSha256}'`);
  }
  const root =
    cacheRootDir?.trim() ||
    process.env.FULLMAGVALID_ORACLE_OVF_CACHE_DIR?.trim() ||
    process.env.TESTLAB_ORACLE_OVF_CACHE_DIR?.trim() ||
    path.join(os.tmpdir(), "oracle-ovf-cache");
  return path.join(root, cleanSha, "final_m.ovf");
}

export function normalizeCudaComputeCapability(
  raw: string | null | undefined,
): string | null {
  if (typeof raw !== "string") return null;
  for (const rawLine of raw.split(/\r?\n/)) {
    const token = rawLine.split(",")[0]?.trim() ?? "";
    if (!token) continue;
    const smMatch = /^sm_(\d{2,3}[a-z]?)$/i.exec(token);
    if (smMatch) {
      return `sm_${smMatch[1]!.toLowerCase()}`;
    }
    const dotMatch = /^(\d+)\.(\d+[a-z]?)$/i.exec(token);
    if (dotMatch) {
      return `sm_${dotMatch[1]!}${dotMatch[2]!.toLowerCase()}`;
    }
    const plainMatch = /^(\d{2,3})$/.exec(token);
    if (plainMatch) {
      return `sm_${plainMatch[1]!}`;
    }
  }
  return null;
}

function extractMumaxVersionBanner(stdout: string, stderr: string): string | null {
  const combined = `${stdout}\n${stderr}`;
  const lines = combined
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(
      (l) =>
        l.length > 0 &&
        !/^\(c\)\s/i.test(l) &&
        !/^this is free software\b/i.test(l) &&
        !/^see license\b/i.test(l) &&
        !/^\/\/\s*(?:GPU info:|Using CUDA)/i.test(l),
    );
  if (lines.length === 0) return null;
  const mumaxLine = lines.find((l) => /mumax/i.test(l));
  const chosen = mumaxLine ? lines.slice(lines.indexOf(mumaxLine), lines.indexOf(mumaxLine) + 2).join(" ") : lines[0]!;
  return chosen.slice(0, 200);
}

function extractDockerRepoDigest(raw: string | null | undefined): string | null {
  if (typeof raw !== "string") return null;
  for (const line of raw.split(/\r?\n/)) {
    const cleaned = line.trim().replace(/^['"]|['"]$/g, "");
    if (!cleaned || cleaned === "<no value>" || cleaned === "[]") continue;
    if (/^(?:[a-z0-9._:/-]+@)?sha256:[0-9a-f]{12,64}$/i.test(cleaned)) {
      return cleaned;
    }
  }
  return null;
}

// SaveAs can use structured storage on extended MuMax3 builds. Recognize
// only the exact dataset written by our final capture, without loading its field.
function findStructuredCapture(outputDir: string, ovfFilename: string): { format: string; path: string } | null {
  const stem = path.basename(ovfFilename, ".ovf");
  const directory = path.join(outputDir, stem);
  try {
    if (!lstatSync(outputDir).isDirectory()) return null;
    const metadata = findDirectOutputFile(directory, ".zarray");
    if (metadata && lstatSync(metadata).size <= 32 * 1024) {
      const header = JSON.parse(readFileSync(metadata, "utf8"));
      if (header?.zarr_format === 2 && Array.isArray(header.shape) && header.shape.length === 5 && header.shape[4] === 3) {
        return { format: "zarr_v2", path: metadata };
      }
    }
    const hdf5 = findDirectOutputFile(directory, `${stem}.h5`);
    if (hdf5) {
      const fd = openSync(hdf5, "r");
      try {
        const signature = Buffer.alloc(8);
        if (readSync(fd, signature, 0, signature.length, 0) === signature.length
            && signature.equals(Buffer.from("894844460d0a1a0a", "hex"))) {
          return { format: "hdf5", path: hdf5 };
        }
      } finally {
        closeSync(fd);
      }
    }
  } catch {
    // An absent or unreadable format marker supplies no capture evidence.
  }
  return null;
}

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
  readonly ovfFilename: string | null;
  readonly averageMarker: string | null;
} {
  const cleaned = stripMx3CommentsForEpilogue(mx3Source);
  const hasSimulationSetup =
    /\b(?:SetGridsize|SetMesh|SetGridSizeFromFile|Run|RunWhile|Relax|Minimize|Steps|Include)\s*\(/i.test(cleaned);
  if (!hasSimulationSetup) {
    return { script: mx3Source, appendedLines: [], ovfFilename: null, averageMarker: null };
  }

  // Only an unconditional final TableSave followed by output-only statements
  // proves the row is current. Assignments, conditionals and loops can change m.
  const hasFinalTableRow = /(?:^|[;\n])\s*TableSave\s*\(\s*\)\s*;?\s*(?:(?:Save\s*\(\s*m\s*\)|SaveAs\s*\(\s*m\s*,\s*"[^"\n]*"\s*\))\s*;?\s*)*$/i.test(cleaned);
  const captureId = createHash("sha256").update(mx3Source).digest("hex").slice(0, 20);
  const stem = `__fmv_final_m_${captureId}`;
  const averageMarker = `__FMV_M_AVERAGE_${captureId}=`;
  const appendedLines: string[] = hasFinalTableRow ? [] : ["TableSave()"];
  // Set the format only after the author's output. MuMax3 also permits OVF1 and DUMP.
  appendedLines.push("OutputFormat = OVF2_BINARY", `SaveAs(m, "${stem}")`);
  appendedLines.push(
    `print("${averageMarker}", m.Comp(0).Average(), m.Comp(1).Average(), m.Comp(2).Average())`,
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
  return { script, appendedLines, ovfFilename: `${stem}.ovf`, averageMarker };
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

export function parseExpectOutputs(stdoutText: string, ratioLabel?: string | null): {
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
  if (ratioLabel !== undefined) {
    // Reserve the protocol field when requested. Preserve all raw expect:<label> values.
    delete observables.energy_ratio_R;
    const matches = ratioLabel ? checks.filter(c => c.label === "MuMax3 expect(" + ratioLabel + ")") : [];
    const value = matches[0]?.observed;
    if (matches.length === 1 && typeof value === "number" && Number.isFinite(value) && value >= 0) {
      observables.energy_ratio_R = value;
    }
  }
  return { checks, observables };
}

interface CudaDevice { uuid: string; name: string }

function nativeDeviceReport(chunks: Buffer[]): CudaDevice[] {
  try {
    const devices = JSON.parse(Buffer.concat(chunks).toString("utf8"));
    return Array.isArray(devices) && devices.every(d =>
      typeof d?.uuid === "string" && isRealGpuUuid(d.uuid) && typeof d.name === "string" && d.name.trim())
      ? devices : [];
  } catch {
    return [];
  }
}

export class Mumax3OracleAdapter {
  readonly adapterId = "mumax3-oracle-adapter";
  private readonly dockerImage: string | null;
  private readonly mumax3Bin: string | null;
  private readonly dockerBin: string;
  private readonly nvidiaSmiBin: string;
  private readonly pythonBin: string;
  private readonly samplePeriodMs: number;
  private readonly gpuProbe?: GpuProbeFn;
  private readonly epilogueVersion: string;
  private readonly oracleOvfCacheDir: string | null;
  private readonly commandRunner?: OracleCommandRunner;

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
    this.nvidiaSmiBin = options.nvidiaSmiBin ?? "nvidia-smi";
    this.pythonBin = options.pythonBin ?? process.env.TESTLAB_PYTHON_BIN ?? "python3";
    this.samplePeriodMs = options.samplePeriodMs ?? 200;
    this.gpuProbe = options.gpuProbe;
    this.epilogueVersion =
      options.epilogueVersion?.trim() ||
      process.env.FMV_MUMAX3_EPILOGUE_VERSION?.trim() ||
      FMV_MUMAX3_EPILOGUE_VERSION;
    this.oracleOvfCacheDir =
      options.oracleOvfCacheDir !== undefined
        ? options.oracleOvfCacheDir?.trim() || null
        : process.env.FULLMAGVALID_ORACLE_OVF_CACHE_DIR?.trim() ||
          process.env.TESTLAB_ORACLE_OVF_CACHE_DIR?.trim() ||
          path.join(os.tmpdir(), "oracle-ovf-cache");
    this.commandRunner = options.commandRunner;
  }

  private isMultiplexedTestStub(): boolean {
    return (
      !this.commandRunner &&
      this.gpuProbe !== undefined &&
      (this.nvidiaSmiBin === this.dockerBin ||
        this.nvidiaSmiBin === this.mumax3Bin ||
        this.nvidiaSmiBin === this.pythonBin)
    );
  }

  private async runProbeCommand(
    bin: string,
    args: readonly string[],
    timeoutMs = 5000,
    env?: NodeJS.ProcessEnv,
  ): Promise<{ readonly stdout: string; readonly stderr: string }> {
    if (this.commandRunner) {
      return this.commandRunner(bin, args, { timeoutMs, env });
    }
    const { stdout, stderr } = await execFileAsync(bin, [...args], {
      timeout: timeoutMs,
      ...(env ? { env } : {}),
      encoding: "utf8",
    });
    return { stdout, stderr };
  }

  private async observeContainerGpuUuids(
    container: string,
    env: NodeJS.ProcessEnv,
  ): Promise<string[]> {
    // The CUDA banner identifies a model. Only compute contexts belonging to
    // this process (or to its Docker container) can establish a physical UUID.
    const options = { timeout: 3000, env, encoding: "utf8" as const };
    try {
      const [processes, applications] = await Promise.all([
        execFileAsync(this.dockerBin, ["top", container, "-eo", "pid"], options),
        execFileAsync(this.nvidiaSmiBin, [
          "--query-compute-apps=pid,gpu_uuid", "--format=csv,noheader,nounits",
        ], options),
      ]);
      const pids = new Set(processes.stdout.split(/\r?\n/).map(line => line.trim())
        .filter(line => /^[1-9]\d*$/.test(line)));
      const devices = new Map<string, string>();
      for (const row of applications.stdout.split(/\r?\n/)) {
        const [owner, uuid] = row.split(",").map(value => value.trim());
        if (owner && pids.has(owner) && uuid && /^(?:GPU-|MIG-)[^\s,]+$/i.test(uuid)) {
          devices.set(uuid.toLowerCase(), uuid);
        }
      }
      return [...devices.values()];
    } catch {
      // Unavailable driver data or a process that already exited is not proof.
      return [];
    }
  }

  private async stopContainer(
    containerName: string,
    cidFile: string,
    env: NodeJS.ProcessEnv,
  ): Promise<boolean> {
    // Use the same Docker endpoint as the launch. The client can exit before
    // the daemon has created the container, so an absent name alone is unsafe.
    let id: string | null = null;
    try {
      const content = readFileSync(cidFile, "utf8").trim();
      if (/^[0-9a-f]{64}$/.test(content)) id = content;
    } catch {
      // An interrupted launch might not have reported its container ID.
    }
    const options = { timeout: 5000, env, encoding: "utf8" as const };
    try {
      const { stdout } = await execFileAsync(this.dockerBin, ["rm", "-f", id ?? containerName], options);
      if (id && stdout.trim() === id) return true;
    } catch {
      // --rm may already have removed this exact ID.
    }
    // A successful CLI exit alone cannot rule out a late daemon-side creation.
    if (!id) return false;
    try {
      const { stdout } = await execFileAsync(this.dockerBin, [
        "ps", "-a", "--no-trunc", "--filter", `id=${id}`, "--format", "{{.ID}}",
      ], options);
      return stdout.trim() === "";
    } catch {
      return false;
    }
  }

  isAvailable(): boolean {
    return Boolean(
      this.dockerImage ||
        (this.mumax3Bin && (Boolean(this.commandRunner) || existsSync(this.mumax3Bin))),
    );
  }

  async detectGpuArch(
    targetGpuUuid?: string | null,
    env?: NodeJS.ProcessEnv,
  ): Promise<string | null> {
    if (this.isMultiplexedTestStub()) {
      return null;
    }
    const candidateArgs: string[][] = [];
    if (isRealGpuUuid(targetGpuUuid)) {
      candidateArgs.push([
        "--query-gpu=compute_cap",
        "--format=csv,noheader,nounits",
        "-i",
        targetGpuUuid!.trim(),
      ]);
    }
    candidateArgs.push(["--query-gpu=compute_cap", "--format=csv,noheader,nounits"]);

    for (const args of candidateArgs) {
      try {
        const { stdout } = await this.runProbeCommand(this.nvidiaSmiBin, args, 3000, env);
        const parsed = normalizeCudaComputeCapability(stdout);
        if (parsed) return parsed;
      } catch {
        // Fall through to next probe shape or banner fallback.
      }
    }
    return null;
  }

  async detectVersion(): Promise<string> {
    if (this.dockerImage) {
      if (this.isMultiplexedTestStub()) {
        return `docker:${this.dockerImage}`;
      }
      let repoDigest: string | null = extractDockerRepoDigest(this.dockerImage);
      try {
        const { stdout } = await this.runProbeCommand(
          this.dockerBin,
          ["image", "inspect", "--format", "{{index .RepoDigests 0}}", this.dockerImage],
          4000,
        );
        repoDigest = extractDockerRepoDigest(stdout) ?? repoDigest;
      } catch {
        // Docker inspect may be unavailable offline; fall back cleanly.
      }

      let banner: string | null = null;
      try {
        const { stdout, stderr } = await this.runProbeCommand(
          this.dockerBin,
          ["run", "--rm", "--network", "none", this.dockerImage, "-v"],
          5000,
        );
        banner = extractMumaxVersionBanner(stdout, stderr);
      } catch {
        banner = null;
      }

      if (banner && repoDigest) {
        return repoDigest.includes("@sha256:")
          ? `${banner}+${repoDigest}`
          : `${banner}@${repoDigest}`;
      }
      if (repoDigest) {
        return `docker:${repoDigest}`;
      }
      if (banner) {
        return `${banner}+docker:${this.dockerImage}`;
      }
      return `docker:${this.dockerImage}`;
    }
    if (this.mumax3Bin && (this.commandRunner || existsSync(this.mumax3Bin))) {
      try {
        const { stdout, stderr } = await this.runProbeCommand(this.mumax3Bin, ["-v"], 5000);
        const banner = extractMumaxVersionBanner(stdout, stderr);
        if (banner) return banner;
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
    const cidFile = path.join(ctx.workDir, `${targetExecutionId}.cid`);
    if (this.dockerImage) {
      spawnBin = this.dockerBin;
      spawnArgs = [
        "run",
        "--rm",
        "--cidfile",
        cidFile,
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

    const nativeProbe = !dockerContainerName && Boolean(realGpuUuid);
    if (nativeProbe) {
      // The runner and the GPU driver may use different PID namespaces. Check
      // the CUDA mask before exec, in the same process, on a private descriptor.
      const launcher = fileURLToPath(new URL("../python/mumax3_device.py", import.meta.url));
      spawnArgs = ["-I", "-B", launcher, spawnBin, ...spawnArgs];
      spawnBin = this.pythonBin;
    }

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

    let gpuEvidence: Promise<string[]> | undefined;
    let processGroup: number | undefined;
    let launchFailed = false;
    const deviceReport: Buffer[] = [];
    const gpuBannerPattern = /^\/\/\s*(?:GPU info:\s*|Using CUDA 0:\s*)([^(\r\n]+?)(?:\s*\(|\r?$)/m;
    const exitCode = await new Promise<number | null>((resolve, reject) => {
      const child = spawn(spawnBin, spawnArgs, {
        cwd: ctx.outputDir,
        env: childEnv,
        detached: process.platform !== "win32",
        stdio: ["ignore", "pipe", "pipe", "pipe"],
      });

      processGroup = child.pid;
      child.stdio[3]?.on("data", (chunk: Buffer) => { if (nativeProbe) deviceReport.push(chunk); });
      if (child.pid) telemetry.start(child.pid);
      const logLine = (line: string, stream: "stdout" | "stderr") => {
        if (realGpuUuid && dockerContainerName && !gpuEvidence && gpuBannerPattern.test(line)) {
          gpuEvidence = this.observeContainerGpuUuids(dockerContainerName, childEnv);
        }
        ctx.appendLog("execution", line, stream);
      };

      child.stdout?.on("data", (chunk: Buffer) => {
        stdoutChunks.push(chunk);
        stdoutPartial += chunk.toString("utf8");
        const lines = stdoutPartial.split(/\r?\n/);
        stdoutPartial = lines.pop() ?? "";
        for (const l of lines) {
          if (l.length > 0) logLine(l, "stdout");
        }
      });
      child.stderr?.on("data", (chunk: Buffer) => {
        stderrChunks.push(chunk);
        stderrPartial += chunk.toString("utf8");
        const lines = stderrPartial.split(/\r?\n/);
        stderrPartial = lines.pop() ?? "";
        for (const l of lines) {
          if (l.length > 0) logLine(l, "stderr");
        }
      });

      bindGroupCancellation(child, ctx.signal);
      child.on("error", (err) => {
        if (child.pid) {
          reject(err);
          return;
        }
        // ENOENT or EACCES before spawn cannot have handed work to the daemon.
        launchFailed = true;
        stderrChunks.push(Buffer.from(err.message));
        ctx.appendLog("execution", err.message, "stderr");
        resolve(null);
      });
      child.on("close", resolve);
    });

    const cancelled = ctx.isCancelled();
    const timedOut = ctx.isTimedOut();
    const successful = exitCode === 0 && !cancelled && !timedOut;
    const targetConfirmedStopped = launchFailed || (dockerContainerName
      ? successful || await this.stopContainer(dockerContainerName, cidFile, childEnv)
      : await drainNativeGroup(processGroup, successful));
    const ok = successful && targetConfirmedStopped;
    if (!targetConfirmedStopped) {
      ctx.appendLog("execution",
        `Nie potwierdzono zatrzymania zadania ${dockerContainerName ?? targetExecutionId}. Rezerwacja GPU wymaga uzgodnienia.`,
        "stderr");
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
    const tablePath = findDirectOutputFile(mumaxOutDir, "table.txt");
    let parsedSeries: ParsedMumaxTable | null = null;
    if (tablePath && existsSync(tablePath)) {
      const tableText = readFileSync(tablePath, "utf8");
      parsedSeries = parseMumax3TableTxt(tableText, rawMx3Text);
      if (parsedSeries) {
        // The series parser tolerates incomplete interior rows for plotting. A
        // previous row must never stand in for an unreadable terminal sample.
        const lines = tableText.trim().split(/\r?\n/);
        const lastRow = lines.findLast((line) => line.trim() && !line.trimStart().startsWith("#"));
        const terminal = lastRow && parseMumax3TableTxt(`${lines[0]}\n${lastRow}`, rawMx3Text);
        const finalChannels: ParsedMumaxTable["channels"] = terminal ? terminal.channels : {};
        for (const [k, ch] of Object.entries(finalChannels)) {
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
    let cachedOvfPath: string | null = null;
    const ovfPath = epilogue.ovfFilename && findFinalMagnetizationOvf(mumaxOutDir, epilogue.ovfFilename);
    if (ovfPath && existsSync(ovfPath)) {
      try {
        const ovfBuf = readFileSync(ovfPath);
        const parsedOvf = parseOvf2Buffer(ovfBuf);
        if (ok && this.oracleOvfCacheDir) {
          const targetCachePath = resolveOracleOvfCachePath(scriptSha256, this.oracleOvfCacheDir);
          const cacheParent = path.dirname(targetCachePath);
          mkdirSync(cacheParent, { recursive: true });
          const tmpCachePath = `${targetCachePath}.tmp.${process.pid}.${randomUUID().replace(/-/g, "").slice(0, 12)}`;
          try {
            copyFileSync(ovfPath, tmpCachePath);
            renameSync(tmpCachePath, targetCachePath);
            cachedOvfPath = targetCachePath;
          } catch (cacheErr) {
            rmSync(tmpCachePath, { force: true });
            const cacheMsg = cacheErr instanceof Error ? cacheErr.message : String(cacheErr);
            ctx.appendLog(
              "execution",
              `OSTRZEŻENIE cache OVF (${targetCachePath}): ${cacheMsg}`,
              "stderr",
            );
          }
        }
        ovfSummaryRecord = toOvfSummaryRecord(parsedOvf, {
          file: "final_m.ovf",
          sourcePath: path.relative(ctx.outputDir, ovfPath).replace(/\\/g, "/"),
          ovfUploaded: true,
          ovfUploadSkippedReason: null,
        });
        ovfFileToUpload = cachedOvfPath ?? ovfPath;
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

        // A nonzero reduced spin identifies an occupied cell, but does not
        // encode MuMax3's fractional geometry weight when EdgeSmooth is used.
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

    const axes = ["mx", "my", "mz"] as const;
    let averageSource = "unavailable";
    if (axes.every((key) => Object.hasOwn(observables, `${key}_final`))) {
      averageSource = "mumax3_table";
      for (const key of [...axes, "m_norm"]) {
        observables[`table_${key}_final`] = observables[`${key}_final`]!;
      }
    } else if (epilogue.averageMarker) {
      // All three geometry-weighted components must come from the same
      // epilogue print. A partial print never borrows a component from OVF.
      const number = `(${MUMAX_NUMBER})`;
      const printed = new RegExp(`^\\s*(?://\\s*)?${epilogue.averageMarker}\\s*${number}\\s+${number}\\s+${number}\\s*$`, "m").exec(stdoutText);
      if (printed) {
        const components = printed.slice(1).map(Number);
        if (components.every(Number.isFinite)) {
          averageSource = "mumax3_component_average";
          axes.forEach((key, index) => {
            observables[`${key}_final`] = observables[key] = components[index]!;
          });
          observables.m_norm_final = observables.m_norm = Math.hypot(...components);
        }
      }
      if (ok && averageSource === "unavailable") {
        fidelityChecks.push({
          check_id: "mumax3_m_average", label: "MuMax3 m.Average()",
          expected: "terminal magnetization averaged over the geometry", observed: "missing",
          passed: false, severity: "warning",
        });
      }
    }

    const combinedOutput = `${stdoutText}\n${stderrText}`;
    const fmvScalars = parseFmvScalarOutputs(combinedOutput, rawMx3Text);
    for (const [k, v] of Object.entries(fmvScalars)) {
      if (!Object.hasOwn(observables, k)) observables[k] = v;
    }

    const ratio = assignment.energy_ratio_expect;
    const ratioLabel = hasEnergyRatioAssertion(assignment.manifest?.assertions ?? [])
      ? ratio?.script_sha256 === scriptSha256 ? ratio.label : null
      : undefined;
    const expectRes = parseExpectOutputs(combinedOutput, ratioLabel);
    fidelityChecks.push(...expectRes.checks);
    for (const [k, v] of Object.entries(expectRes.observables)) {
      if (!Object.hasOwn(observables, k)) observables[k] = v;
    }

    writeFileSync(
      path.join(ctx.outputDir, "observables.json"),
      JSON.stringify(observables, null, 2) + "\n",
      "utf8",
    );

    const confirmedGpuModel = combinedOutput.match(gpuBannerPattern)?.[1]?.trim() || null;
    const visible = nativeDeviceReport(deviceReport);
    const observedGpuUuids = nativeProbe ? visible.map(d => d.uuid) : (await gpuEvidence) ?? [];
    const bannerMatches = !nativeProbe || visible[0]?.name.trim() === confirmedGpuModel;
    const confirmedGpuUuid = observedGpuUuids.length === 1 && bannerMatches ? observedGpuUuids[0]! : null;
    const probeFailed = nativeProbe && exitCode === 78 && !confirmedGpuModel;
    const gpuMismatch = Boolean(realGpuUuid && confirmedGpuUuid &&
      confirmedGpuUuid.toLowerCase() !== realGpuUuid.toLowerCase());
    const gpuUnverified = Boolean(realGpuUuid && !confirmedGpuUuid);
    if (ok && realGpuUuid) {
      fidelityChecks.push({
        check_id: "mumax3_compute_gpu", label: "MuMax3 CUDA GPU UUID",
        detail: nativeProbe ? "cuda_single_device_and_banner" : "container_compute_pid",
        expected: realGpuUuid, observed: confirmedGpuUuid ?? observedGpuUuids,
        passed: !gpuMismatch && !gpuUnverified, severity: gpuMismatch ? "error" : "warning",
      });
    }

    let detectedGpuArch = await this.detectGpuArch(confirmedGpuUuid ?? realGpuUuid, childEnv);
    if (!detectedGpuArch) {
      const ccBannerMatch = /\bcc\s*=\s*(\d+\.\d+[a-z]?)\b/i.exec(combinedOutput);
      if (ccBannerMatch) {
        detectedGpuArch = normalizeCudaComputeCapability(ccBannerMatch[1]);
      }
    }

    const resolvedSpec: ResolvedSolverSpec = {
      engine: "mumax3",
      discretization: "fdm",
      device: "gpu",
      precision: "single",
      fdm_precision_policy: "mumax3_native_fp32",
      oracle_version: oracleVersion,
      gpu_arch: detectedGpuArch,
      epilogue_version: this.epilogueVersion,
      gpu_name: confirmedGpuModel ?? confirmedGpuUuid ?? null,
      gpu_model: confirmedGpuModel,
      gpu_uuid: confirmedGpuUuid,
      host_node_id: executionNodeId,
      cuda_version: collectedTelemetry.summary.gpu_driver_version ?? null,
      script_sha256: scriptSha256,
    };

    const hasFailedExpect = expectRes.checks.some((c) => !c.passed);
    const fidelityStatus: FidelityStatusKind = hasFailedExpect || gpuMismatch
      ? "diverged"
      : !ok
        ? "not_applicable"
        : fidelityChecks.some((check) => !check.passed)
          ? "warning"
          : "verified";

    const structured = epilogue.ovfFilename && !ovfPath ? findStructuredCapture(mumaxOutDir, epilogue.ovfFilename) : null;
    const capturePath = ovfPath ?? structured?.path;
    const ovfStatus = ovfSummaryRecord ? "parsed" : ovfPath ? "unreadable" : epilogue.ovfFilename ? "missing" : "not_requested";
    const oracleExecJson = {
      target_execution_id: targetExecutionId,
      target_confirmed_stopped: targetConfirmedStopped,
      docker_container_name: dockerContainerName,
      observed_gpu_uuids: observedGpuUuids,
      gpu_evidence_source: !realGpuUuid ? null : nativeProbe ? "cuda_single_device_and_banner" : "container_compute_pid",
      cuda_visible_devices: visible,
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
      oracle_version: oracleVersion,
      gpu_arch: detectedGpuArch,
      epilogue_version: this.epilogueVersion,
      oracle_capture_version: MUMAX_ORACLE_CAPTURE_VERSION,
      auto_capture_epilogue: epilogue.appendedLines,
      final_m_capture: {
        ovf_status: ovfStatus,
        format: ovfSummaryRecord ? "ovf2" : structured?.format ?? ovfStatus,
        source_path: capturePath ? path.relative(ctx.outputDir, capturePath).split(path.sep).join("/") : null,
      },
      magnetization_average_source: averageSource,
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
      verdict: cancelled ? "cancelled"
        : timedOut ? "timed_out"
        : launchFailed || !targetConfirmedStopped || gpuMismatch || (probeFailed && visible.length > 0) ? "infra_error"
        : probeFailed || (ok && gpuUnverified) ? "incomplete"
        : undefined,
      verifyArtifacts: true,
      solverCompleted: ok,
      solverExitCode: exitCode,
      targetConfirmedStopped,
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
