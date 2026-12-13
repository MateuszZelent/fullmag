import { execFile, spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import {
  createWriteStream,
  existsSync,
  lstatSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  writeFileSync,
  type Stats,
} from "node:fs";
import os from "node:os";
import path from "node:path";
import { pipeline } from "node:stream/promises";
import { promisify } from "node:util";
import { createZstdCompress } from "node:zlib";

import { fileURLToPath } from "node:url";

import {
  hasEnergyRatioAssertion,
  isSafeRelativePath,
  type BuildIdentitySnapshot,
  type ExecutionLane,
  type FdmGpuExecutionReceiptV2,
  type FemGpuExecutionReceiptV1,
  type Field3dCloseAssertion,
  type FidelityCheckRecord,
  type FidelityStatusKind,
  type GpuDeviceDescriptor,
  type OracleReferenceResponse,
  type ResolvedSolverSpec,
  type StageProvenanceRecord,
  type WorkerClaimAssignment,
} from "@testlab/contracts";
import {
  detectVisibleNvidiaGpus,
  isRealGpuUuid,
  ProcessTelemetryCollector,
  WorkerProtocolClient,
  WorkerRunnerLoop,
  type AttemptExecutionContext,
  type AttemptExecutionResult,
  type GpuProbeFn,
} from "@testlab/worker-common";

import { bindGroupCancellation, drainNativeGroup } from "./process-group.js";
import {
  Mumax3OracleAdapter,
  resolveOracleOvfCachePath,
  type Mumax3OracleAdapterOptions,
} from "./mumax3-oracle.js";

const __solverDirname = path.dirname(fileURLToPath(import.meta.url));
const HARNESS_PYTHON_DIR = path.resolve(__solverDirname, "../python");

const execFileAsync = promisify(execFile);

/**
 * Stage 2 adapter interface for headless solver execution (`scenario.py`).
 * Kept decoupled from the TestLab catalog, queue, and portal UI.
 */
export interface SolverTargetAdapter {
  readonly adapterId: string;
  readonly supportsCancel: boolean;
  checkReady(): Promise<{ ready: boolean; detail: string }>;
  submitAttempt(assignment: WorkerClaimAssignment): Promise<{ targetExecutionId: string }>;
  reconcile(attemptId: string, targetExecutionId: string | null): Promise<{ state: string }>;
  executeAttempt(ctx: AttemptExecutionContext): Promise<AttemptExecutionResult>;
}

export interface ProcessSolverAdapterOptions {
  readonly pythonBin?: string;
  readonly samplePeriodMs?: number;
  readonly gpuProbe?: GpuProbeFn;
  readonly targetSoftwareVersion?: string;
  readonly hubBaseUrl?: string | null;
  readonly workerToken?: string | null;
  readonly oracleOvfCacheDir?: string | null;
  readonly baselineScratchDir?: string | null;
  readonly mumax3?: Mumax3OracleAdapterOptions;
}

const PYTHON_SUPERVISOR_WRAPPER = `
import json, os, resource, runpy, sys, traceback

_harness_dir = os.path.join(os.path.dirname(os.path.abspath(__file__)), "harness")
if os.path.isdir(_harness_dir) and _harness_dir not in sys.path:
    sys.path.insert(0, _harness_dir)

script_path = sys.argv[1]
rusage_path = sys.argv[2]
exit_code = 0
try:
    sys.argv = [script_path]
    try:
        from fullmagvalid_harness import run_script_under_supervisor
    except ImportError:
        run_script_under_supervisor = None
    out_dir = os.environ.get("TESTLAB_OUTPUT_DIR") or os.getcwd()
    if run_script_under_supervisor is not None:
        run_script_under_supervisor(script_path, out_dir)
    else:
        runpy.run_path(script_path, run_name="__main__")
    _f3d_ref_rel = os.environ.get("FULLMAGVALID_FIELD3D_REF_REL_PATH", "").strip()
    _f3d_spec_raw = os.environ.get("FULLMAGVALID_FIELD3D_SPEC_JSON", "").strip()
    _f3d_scratch = os.environ.get("TESTLAB_SCRATCH_DIR", "").strip()
    if _f3d_ref_rel and _f3d_spec_raw and _f3d_scratch:
        _f3d_ref_abs = os.path.join(os.path.dirname(os.path.abspath(__file__)), _f3d_ref_rel)
        if os.path.exists(_f3d_ref_abs):
            from fullmagvalid_field3d import run_field3d_comparison_to_dir
            run_field3d_comparison_to_dir(
                candidate_scratch=_f3d_scratch,
                reference_path=_f3d_ref_abs,
                spec=json.loads(_f3d_spec_raw),
                out_dir=out_dir,
            )
except SystemExit as exc:
    code = exc.code
    if code is None:
        exit_code = 0
    elif isinstance(code, int):
        exit_code = code
    else:
        sys.stderr.write(str(code) + "\\n")
        exit_code = 1
except BaseException:
    traceback.print_exc()
    exit_code = 1
finally:
    u_self = resource.getrusage(resource.RUSAGE_SELF)
    u_child = resource.getrusage(resource.RUSAGE_CHILDREN)
    cpu_time_s = (u_self.ru_utime + u_self.ru_stime) + (u_child.ru_utime + u_child.ru_stime)
    # On Linux ru_maxrss is in KiB.
    ram_peak_bytes = max(u_self.ru_maxrss, u_child.ru_maxrss) * 1024
    try:
        with open(rusage_path, "w", encoding="utf-8") as fh:
            json.dump({"cpu_time_s": cpu_time_s, "ram_peak_bytes": ram_peak_bytes}, fh)
    except Exception:
        pass
sys.exit(exit_code)
`.trimStart();

function walkRelativeFiles(rootDir: string, currentDir = rootDir, rootReal?: string): string[] {
  if (!existsSync(currentDir)) return [];
  let resolvedRoot: string;
  try {
    resolvedRoot = rootReal ?? realpathSync(rootDir);
  } catch {
    return [];
  }
  const rootPrefix = resolvedRoot.endsWith(path.sep) ? resolvedRoot : `${resolvedRoot}${path.sep}`;
  const files: string[] = [];
  for (const entry of readdirSync(currentDir)) {
    const fullPath = path.join(currentDir, entry);
    let st: Stats;
    try {
      st = lstatSync(fullPath);
    } catch {
      continue;
    }
    if (st.isSymbolicLink()) {
      continue;
    }
    let resolvedFull: string;
    try {
      resolvedFull = realpathSync(fullPath);
    } catch {
      continue;
    }
    if (!resolvedFull.startsWith(rootPrefix)) {
      continue;
    }
    if (st.isDirectory()) {
      files.push(...walkRelativeFiles(rootDir, fullPath, resolvedRoot));
    } else if (st.isFile()) {
      files.push(path.relative(rootDir, fullPath).replace(/\\/g, "/"));
    }
  }
  return files.sort();
}

export function isRawZarrArtifactPath(relativePath: string): boolean {
  const normalized = relativePath.replace(/\\/g, "/");
  const segments = normalized.split("/").filter((seg) => seg.length > 0);
  return segments.some((seg) => seg.toLowerCase().endsWith(".zarr"));
}

export function filterUploadableOutputFiles(files: readonly string[]): string[] {
  return files.filter((rel) => !isRawZarrArtifactPath(rel));
}

function resolveRetainRawFieldArchivePolicy(
  assignment: WorkerClaimAssignment,
): "on_failure" | "always" | "never" {
  let resolved: "on_failure" | "always" | "never" = "never";
  const assertions = assignment.manifest?.assertions ?? [];
  for (const assertion of assertions) {
    if (!assertion || typeof assertion !== "object") continue;
    const rawPolicy = (assertion as { retain_raw_field_archive?: unknown }).retain_raw_field_archive;
    if (rawPolicy === "always") {
      return "always";
    }
    if (rawPolicy === "on_failure") {
      resolved = "on_failure";
    }
  }
  return resolved;
}

function findZarrDirectoriesUnder(
  rootDir: string,
  allowedPrefix: string,
  maxDepth = 4,
): string[] {
  const found: string[] = [];
  const visit = (dir: string, depth: number): void => {
    if (depth > maxDepth || !existsSync(dir)) return;
    let entries: string[];
    try {
      entries = readdirSync(dir).sort();
    } catch {
      return;
    }
    for (const entry of entries) {
      const full = path.join(dir, entry);
      let st: Stats;
      try {
        st = lstatSync(full);
      } catch {
        continue;
      }
      if (st.isSymbolicLink() || !st.isDirectory()) continue;
      let realFull: string;
      try {
        realFull = realpathSync(full);
      } catch {
        continue;
      }
      if (!realFull.startsWith(allowedPrefix)) continue;
      if (entry.toLowerCase().endsWith(".zarr")) {
        found.push(full);
      } else {
        visit(full, depth + 1);
      }
    }
  };
  visit(rootDir, 0);
  return found;
}

function findFinalFieldArchiveTarget(
  workDir: string,
  scratchDir: string,
  outputDir: string,
): { readonly parentDir: string; readonly entries: readonly string[] } | null {
  let workReal: string;
  try {
    workReal = realpathSync(workDir);
  } catch {
    return null;
  }
  const workPrefix = workReal.endsWith(path.sep) ? workReal : `${workReal}${path.sep}`;

  // 1. Check scratchDir stages from newest stage_NNNN backwards.
  if (existsSync(scratchDir)) {
    let stageEntries: string[] = [];
    try {
      stageEntries = readdirSync(scratchDir).sort().reverse();
    } catch {
      stageEntries = [];
    }
    for (const stageName of stageEntries) {
      const stageDir = path.join(scratchDir, stageName);
      try {
        const st = lstatSync(stageDir);
        if (st.isSymbolicLink() || !st.isDirectory()) continue;
        if (!realpathSync(stageDir).startsWith(workPrefix)) continue;
      } catch {
        continue;
      }
      const zarrDirs = findZarrDirectoriesUnder(stageDir, workPrefix, 4);
      if (zarrDirs.length > 0) {
        const relEntries = zarrDirs.map((z) => path.relative(stageDir, z));
        const meshIrPath = path.join(stageDir, "fem_mesh_ir.json");
        try {
          if (existsSync(meshIrPath) && !lstatSync(meshIrPath).isSymbolicLink() && lstatSync(meshIrPath).isFile()) {
            relEntries.push("fem_mesh_ir.json");
          }
        } catch {
          // Ignore unreadable companion fem_mesh_ir.json.
        }
        return { parentDir: stageDir, entries: relEntries };
      }
    }
  }

  // 2. Fallback: check outputDir for any stray *.zarr directory excluded from per-file upload.
  const outZarrDirs = findZarrDirectoriesUnder(outputDir, workPrefix, 4);
  if (outZarrDirs.length > 0) {
    const chosen = outZarrDirs[outZarrDirs.length - 1]!;
    return { parentDir: path.dirname(chosen), entries: [path.basename(chosen)] };
  }
  return null;
}

async function createStreamingTarZstArchive(
  parentDir: string,
  entries: readonly string[],
  destArchivePath: string,
): Promise<void> {
  const tarProc = spawn("tar", ["-cf", "-", "-C", parentDir, ...entries], {
    stdio: ["ignore", "pipe", "pipe"],
  });
  const stderrChunks: Buffer[] = [];
  tarProc.stderr?.on("data", (chunk: Buffer) => {
    stderrChunks.push(chunk);
  });
  const exitPromise = new Promise<void>((resolve, reject) => {
    tarProc.on("error", reject);
    tarProc.on("close", (code) => {
      if (code === 0) {
        resolve();
      } else {
        const errText = Buffer.concat(stderrChunks).toString("utf8").trim();
        reject(new Error(`tar exited with code ${String(code)}${errText ? `: ${errText}` : ""}`));
      }
    });
  });

  if (!tarProc.stdout) {
    tarProc.kill("SIGKILL");
    throw new Error("Failed to open stdout stream from tar.");
  }
  await Promise.all([
    pipeline(tarProc.stdout, createZstdCompress(), createWriteStream(destArchivePath)),
    exitPromise,
  ]);
}

function readNativeBuildIdentity(value: unknown): BuildIdentitySnapshot | null {
  if (!value || typeof value !== "object") return null;
  const { git_commit, built_at_utc, source_snapshot_sha256, worktree_state } = value as Record<string, unknown>;
  if (typeof git_commit !== "string" || !/^[a-f0-9]{7,40}$/.test(git_commit) ||
      typeof built_at_utc !== "string" || !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$/.test(built_at_utc)) {
    return null;
  }
  return {
    git_commit, built_at_utc,
    source_snapshot_sha256: typeof source_snapshot_sha256 === "string" && /^[a-f0-9]{64}$/.test(source_snapshot_sha256)
      ? source_snapshot_sha256 : null,
    worktree_state: worktree_state === "clean" || worktree_state === "dirty" || worktree_state === "unknown"
      ? worktree_state : null,
  };
}

export class ProcessSolverTargetAdapter implements SolverTargetAdapter {
  readonly adapterId = "process-python-solver-adapter";
  readonly supportsCancel = true;

  private readonly pythonBin: string;
  private readonly samplePeriodMs: number;
  private readonly gpuProbe?: GpuProbeFn;
  private readonly mumax3Adapter: Mumax3OracleAdapter;
  private readonly oracleOvfCacheDir: string | null;
  private readonly baselineScratchDir: string | null;
  private hubBaseUrl: string | null;
  private workerToken: string | null;
  private cachedSoftwareVersion: string | null;

  constructor(options: ProcessSolverAdapterOptions = {}) {
    this.pythonBin = options.pythonBin ?? process.env.TESTLAB_PYTHON_BIN ?? "python3";
    this.samplePeriodMs = options.samplePeriodMs ?? 200;
    this.gpuProbe = options.gpuProbe;
    this.oracleOvfCacheDir =
      options.oracleOvfCacheDir !== undefined
        ? options.oracleOvfCacheDir?.trim() || null
        : options.mumax3?.oracleOvfCacheDir !== undefined
          ? options.mumax3.oracleOvfCacheDir?.trim() || null
          : process.env.FULLMAGVALID_ORACLE_OVF_CACHE_DIR?.trim() ||
            process.env.TESTLAB_ORACLE_OVF_CACHE_DIR?.trim() ||
            path.join(os.tmpdir(), "oracle-ovf-cache");
    this.baselineScratchDir =
      options.baselineScratchDir !== undefined
        ? options.baselineScratchDir?.trim() || null
        : process.env.FULLMAGVALID_BASELINE_SCRATCH_DIR?.trim() || null;
    this.hubBaseUrl = options.hubBaseUrl?.trim().replace(/\/+$/, "") || null;
    this.workerToken = options.workerToken?.trim() || null;
    this.mumax3Adapter = new Mumax3OracleAdapter({
      pythonBin: this.pythonBin,
      samplePeriodMs: this.samplePeriodMs,
      gpuProbe: options.gpuProbe,
      ...(options.mumax3 ?? {}),
    });
    this.cachedSoftwareVersion = options.targetSoftwareVersion ?? null;
  }

  bindHubConnection(baseUrl: string, workerToken?: string): void {
    if (!this.hubBaseUrl && baseUrl.trim().length > 0) {
      this.hubBaseUrl = baseUrl.trim().replace(/\/+$/, "");
    }
    if (!this.workerToken && workerToken && workerToken.trim().length > 0) {
      this.workerToken = workerToken.trim();
    }
  }

  private async resolveField3dReferencePath(
    ctx: AttemptExecutionContext,
    assertion: Field3dCloseAssertion,
    packagePrefix: string,
  ): Promise<string | null> {
    const { assignment } = ctx;
    const isSafePkgFile = (rel: string): string | null => {
      if (!isSafeRelativePath(rel)) return null;
      const full = path.resolve(ctx.packageDir, rel);
      try {
        if (!existsSync(full)) return null;
        const st = lstatSync(full);
        if (st.isSymbolicLink() || !st.isFile()) return null;
        const real = realpathSync(full);
        return real.startsWith(packagePrefix) ? real : null;
      } catch {
        return null;
      }
    };
    const isSafePkgDir = (rel: string): string | null => {
      if (!isSafeRelativePath(rel)) return null;
      const full = path.resolve(ctx.packageDir, rel);
      try {
        if (!existsSync(full)) return null;
        const st = lstatSync(full);
        if (st.isSymbolicLink() || !st.isDirectory()) return null;
        const real = realpathSync(full);
        return real.startsWith(packagePrefix) ? real : null;
      } catch {
        return null;
      }
    };

    // 1. Oracle MuMax3 OVF resolution: local oracle-ovf-cache/<script_sha256>/final_m.ovf, then Hub download
    if (assertion.baseline_source === "oracle_mumax3") {
      const mx3RelCandidates: string[] = ["reference.mx3"];
      for (const rel of walkRelativeFiles(ctx.packageDir)) {
        if (rel.toLowerCase().endsWith(".mx3") && !mx3RelCandidates.includes(rel)) {
          mx3RelCandidates.push(rel);
        }
      }
      const discoveredShas: string[] = [];
      for (const relMx3 of mx3RelCandidates) {
        const mx3Abs = isSafePkgFile(relMx3);
        if (!mx3Abs) continue;
        const sha = createHash("sha256").update(readFileSync(mx3Abs)).digest("hex");
        discoveredShas.push(sha);
        if (this.oracleOvfCacheDir) {
          const cachedPath = resolveOracleOvfCachePath(sha, this.oracleOvfCacheDir);
          try {
            if (existsSync(cachedPath)) {
              const st = lstatSync(cachedPath);
              if (!st.isSymbolicLink() && st.isFile()) {
                return cachedPath;
              }
            }
          } catch {
            // Continue to Hub download fallback.
          }
        }
      }

      if (this.hubBaseUrl) {
        try {
          const headers: Record<string, string> = { Accept: "application/json" };
          if (this.workerToken) {
            headers.Authorization = `Bearer ${this.workerToken}`;
          }
          const refUrl = `${this.hubBaseUrl}/api/studies/${encodeURIComponent(assignment.scenario_id)}/oracle-reference?version_id=${encodeURIComponent(assignment.version_id)}`;
          const refRes = await fetch(refUrl, {
            headers,
            signal: AbortSignal.timeout(15_000),
          });
          if (refRes.ok) {
            const oracleRef = (await refRes.json()) as Partial<OracleReferenceResponse>;
            if (
              oracleRef &&
              oracleRef.found === true &&
              typeof oracleRef.attempt_id === "string" &&
              oracleRef.attempt_id.trim().length > 0
            ) {
              const ovfUrl = `${this.hubBaseUrl}/api/attempts/${encodeURIComponent(oracleRef.attempt_id.trim())}/artifacts/final_m.ovf`;
              const ovfRes = await fetch(ovfUrl, {
                headers: this.workerToken ? { Authorization: `Bearer ${this.workerToken}` } : {},
                signal: AbortSignal.timeout(60_000),
              });
              if (ovfRes.ok) {
                const ovfBuf = Buffer.from(await ovfRes.arrayBuffer());
                const expectedSha = oracleRef.ovf_summary?.sha256?.trim().toLowerCase();
                if (expectedSha && /^[a-f0-9]{64}$/.test(expectedSha)) {
                  const actualSha = createHash("sha256").update(ovfBuf).digest("hex");
                  if (actualSha !== expectedSha) {
                    throw new Error(
                      `SHA-256 pobranego final_m.ovf (${actualSha}) nie zgadza się z ovf_summary (${expectedSha}).`,
                    );
                  }
                }
                const targetSha =
                  (typeof oracleRef.script_sha256 === "string" &&
                  /^[a-f0-9]{64}$/i.test(oracleRef.script_sha256.trim())
                    ? oracleRef.script_sha256.trim().toLowerCase()
                    : discoveredShas[0]) ?? null;
                if (targetSha && this.oracleOvfCacheDir) {
                  const targetCachePath = resolveOracleOvfCachePath(
                    targetSha,
                    this.oracleOvfCacheDir,
                  );
                  mkdirSync(path.dirname(targetCachePath), { recursive: true });
                  const tmpPath = `${targetCachePath}.tmp.${process.pid}.${randomUUID().replace(/-/g, "").slice(0, 12)}`;
                  try {
                    writeFileSync(tmpPath, ovfBuf);
                    renameSync(tmpPath, targetCachePath);
                    return targetCachePath;
                  } catch {
                    rmSync(tmpPath, { force: true });
                  }
                }
                const fallbackDest = path.join(ctx.workDir, `_oracle_${assertion.assertion_id}_final_m.ovf`);
                writeFileSync(fallbackDest, ovfBuf);
                return fallbackDest;
              }
            }
          }
        } catch (err) {
          const msg = err instanceof Error ? err.message : String(err);
          ctx.appendLog(
            "execution",
            `[FIELD3D] Ostrzeżenie pobierania referencji OVF z Huba: ${msg}`,
            "stderr",
          );
        }
      }
    }

    // 2. Explicit baseline scratch directory (for baseline_variant / local multi-lane comparisons)
    if (this.baselineScratchDir && existsSync(this.baselineScratchDir)) {
      try {
        const st = lstatSync(this.baselineScratchDir);
        if (!st.isSymbolicLink() && (st.isDirectory() || st.isFile())) {
          return this.baselineScratchDir;
        }
      } catch {
        // Fall through to package inspection.
      }
    }

    // 3. Scenario manifest inputs & package reference OVF / baseline scratch directories
    for (const inp of assignment.manifest?.inputs ?? []) {
      if (typeof inp?.path === "string" && inp.path.toLowerCase().endsWith(".ovf")) {
        const found = isSafePkgFile(inp.path);
        if (found) return found;
      }
    }
    for (const stdRel of [
      "references/final_m.ovf",
      "references/reference.ovf",
      "fixtures/final_m.ovf",
      "fixtures/reference.ovf",
      "final_m.ovf",
    ]) {
      const found = isSafePkgFile(stdRel);
      if (found) return found;
    }
    for (const rel of walkRelativeFiles(ctx.packageDir)) {
      if (
        rel.toLowerCase().endsWith(".ovf") &&
        (rel.startsWith("references/") || rel.startsWith("fixtures/"))
      ) {
        const found = isSafePkgFile(rel);
        if (found) return found;
      }
    }
    for (const dirRel of [
      "references/baseline_scratch",
      "references/baseline_field3d",
      "fixtures/baseline_scratch",
      "fixtures/baseline_field3d",
    ]) {
      const foundDir = isSafePkgDir(dirRel);
      if (foundDir) return foundDir;
    }

    return null;
  }

  async checkReady(): Promise<{ ready: boolean; detail: string }> {
    try {
      const { stdout, stderr } = await execFileAsync(this.pythonBin, ["--version"], {
        timeout: 5000,
      });
      const version = (stdout || stderr).trim();
      if (!this.cachedSoftwareVersion && version) {
        this.cachedSoftwareVersion = version;
      }
      return { ready: true, detail: version || this.pythonBin };
    } catch (error) {
      return {
        ready: false,
        detail: error instanceof Error ? error.message : String(error),
      };
    }
  }

  async submitAttempt(_assignment: WorkerClaimAssignment): Promise<{ targetExecutionId: string }> {
    return { targetExecutionId: `exec_${randomUUID().replace(/-/g, "").slice(0, 14)}` };
  }

  async reconcile(
    _attemptId: string,
    targetExecutionId: string | null,
  ): Promise<{ state: string }> {
    return { state: targetExecutionId ? "unknown_local_process" : "not_started" };
  }

  async executeAttempt(ctx: AttemptExecutionContext): Promise<AttemptExecutionResult> {
    const { assignment } = ctx;

    // Direct MuMax3 Oracle path (independent of Fullmag build/checkout)
    if (
      assignment.execution_adapter === "mumax3_oracle" ||
      assignment.requested_solver_spec?.engine === "mumax3"
    ) {
      return await this.mumax3Adapter.executeAttempt(ctx);
    }

    // Fast path for isolated `repo_command` unit/contract suites (evidence_tier = source_unit)
    if (assignment.execution_adapter === "repo_command" && assignment.repo_suite_key) {
      const checkoutId = assignment.target_checkout || "master";
      await ctx.updateStage("checkout_build", "running", {
        title: `Przygotowanie checkoutu (${checkoutId}) dla zestawu repo`,
        summary: `Rozwiązywanie rewizji '${checkoutId}' na provisionerze...`,
      });
      await ctx.updateStage("readiness", "skipped", {
        summary: "Tryb source_unit — bez uruchamiania serwera aplikacji.",
      });
      await ctx.updateStage("execution", "running", {
        title: `Izolowane testy repo (${assignment.repo_suite_key})`,
        summary: "Uruchamianie testów jednostkowych/kontraktowych w kontenerze --network none...",
      });
      try {
        const res = await ctx.runRepoSuite({
          checkoutId,
          repoSuiteKey: assignment.repo_suite_key,
          targetCommit: assignment.requested_commit_sha ?? null,
          nodeId: assignment.requested_node_id ?? null,
          stageKey: "execution",
        });
        const ok = res.exitCode === 0;
        const label = `${res.checkoutId}@${res.commitSha.slice(0, 8)}`;
        await ctx.updateStage("checkout_build", "completed", {
          summary: `Checkout ${label}${res.dirty ? " (DIRTY)" : ""}`,
          targetCommit: res.commitSha || null,
          targetSoftwareVersion: label,
        });
        await ctx.updateStage("execution", ok ? "completed" : "failed", {
          summary: `${res.cases.filter((c) => c.status === "passed").length}/${res.cases.length} przypadków PASSED (${res.durationMs} ms)`,
        });
        return {
          status: ok ? "completed" : "failed",
          verifyArtifacts: false,
          solverCompleted: ok,
          solverExitCode: res.exitCode,
          targetConfirmedStopped: true,
          resolvedProfile: assignment.requested_profile,
          targetSoftwareVersion: label,
          executedCommitSha: res.commitSha || null,
          executedCommitDate: res.commitDate,
          buildIdentity: {
            built_at_utc: null,
            git_commit: res.commitSha || null,
            worktree_state: res.dirty ? "dirty" : "clean",
            source_snapshot_sha256: res.sourceSnapshotSha256,
          },
          targetExecutionId: null,
          solverDurationMs: res.durationMs,
          cases: res.cases,
          message: ok
            ? `Zestaw repo '${assignment.repo_suite_key}' zakończony sukcesem (${res.cases.length} przypadków).`
            : `Zestaw repo '${assignment.repo_suite_key}' zakończony błędem (exit=${res.exitCode}).`,
        };
      } catch (err) {
        const detail = err instanceof Error ? err.message : String(err);
        ctx.appendLog("execution", `Błąd zestawu repo: ${detail}`, "stderr");
        await ctx.updateStage("execution", "failed", { summary: detail.slice(0, 240) });
        return {
          status: "failed",
          verdict: "infra_error",
          verifyArtifacts: false,
          solverCompleted: false,
          targetExecutionId: null,
          message: `Błąd wykonania zestawu repo '${assignment.repo_suite_key}': ${detail}`,
        };
      }
    }

    // Resolve optional variant override script strictly (fail-closed — NO silent fallback to scenario.py).
    const rawRequestedScript = assignment.requested_solver_spec?.script_path;
    const hasRequestedScript =
      rawRequestedScript !== undefined &&
      rawRequestedScript !== null &&
      rawRequestedScript.trim().length > 0;
    const requestedRelScript = hasRequestedScript ? rawRequestedScript.trim() : "";
    let resolvedPackageDir: string;
    try {
      resolvedPackageDir = realpathSync(ctx.packageDir);
    } catch {
      resolvedPackageDir = path.resolve(ctx.packageDir);
    }
    const packagePrefix = resolvedPackageDir.endsWith(path.sep)
      ? resolvedPackageDir
      : `${resolvedPackageDir}${path.sep}`;

    let scriptRelPath = "scenario.py";
    if (hasRequestedScript) {
      if (!isSafeRelativePath(requestedRelScript)) {
        const msg = `Nieprawidłowa ścieżka skryptu wariantu '${requestedRelScript}' (odrzucenie fail-closed bez fallbacku do scenario.py).`;
        await ctx.updateStage("checkout_build", "skipped", {
          summary: "Pominięto — nieprawidłowy script_path.",
        });
        await ctx.updateStage("readiness", "skipped", {
          summary: "Pominięto — nieprawidłowy script_path.",
        });
        await ctx.updateStage("execution", "failed", { summary: msg });
        ctx.appendLog("execution", `BŁĄD: ${msg}`, "stderr");
        await ctx.flushLogs();
        await ctx.emitEvent({
          level: "error",
          event_type: "solver.invalid_script_path",
          message: msg,
        });
        return {
          status: "failed",
          verdict: "incomplete",
          verifyArtifacts: true,
          solverCompleted: false,
          targetExecutionId: null,
          message: msg,
        };
      }
      const candidate = path.resolve(ctx.packageDir, requestedRelScript);
      let candidateSafe = false;
      if (existsSync(candidate)) {
        try {
          const st = lstatSync(candidate);
          candidateSafe =
            !st.isSymbolicLink() &&
            st.isFile() &&
            realpathSync(candidate).startsWith(packagePrefix);
        } catch {
          candidateSafe = false;
        }
      }
      if (!candidateSafe) {
        const msg = `Żądany skrypt wariantu '${requestedRelScript}' nie istnieje w pakiecie wersji (brak cichego fallbacku do scenario.py).`;
        await ctx.updateStage("checkout_build", "skipped", {
          summary: "Pominięto — brak skryptu wariantu.",
        });
        await ctx.updateStage("readiness", "skipped", {
          summary: "Pominięto — brak skryptu wariantu.",
        });
        await ctx.updateStage("execution", "failed", { summary: msg });
        ctx.appendLog("execution", `BŁĄD: ${msg}`, "stderr");
        await ctx.flushLogs();
        await ctx.emitEvent({
          level: "error",
          event_type: "solver.missing_entrypoint",
          message: msg,
        });
        return {
          status: "failed",
          verdict: "incomplete",
          verifyArtifacts: true,
          solverCompleted: false,
          targetExecutionId: null,
          message: msg,
        };
      }
      scriptRelPath = requestedRelScript;
    }
    const scriptPath = path.resolve(ctx.packageDir, scriptRelPath);
    let scriptEntrySafe = false;
    if (existsSync(scriptPath)) {
      try {
        const st = lstatSync(scriptPath);
        scriptEntrySafe =
          !st.isSymbolicLink() &&
          st.isFile() &&
          realpathSync(scriptPath).startsWith(packagePrefix);
      } catch {
        scriptEntrySafe = false;
      }
    }
    if (!scriptEntrySafe) {
      await ctx.updateStage("checkout_build", "skipped", {
        summary: `Pominięto — brak pliku ${scriptRelPath}.`,
      });
      await ctx.updateStage("readiness", "skipped", {
        summary: "Pominięto — brak pliku wykonawczego.",
      });
      await ctx.updateStage("execution", "failed", {
        summary: `Brak pliku ${scriptRelPath} w pakiecie wersji.`,
      });
      ctx.appendLog("execution", `BŁĄD: Pakiet scenariusza nie zawiera pliku ${scriptRelPath}.`, "stderr");
      await ctx.flushLogs();
      await ctx.emitEvent({
        level: "error",
        event_type: "solver.missing_entrypoint",
        message: `Pakiet scenariusza nie zawiera pliku wykonawczego ${scriptRelPath}.`,
      });
      return {
        status: "failed",
        verdict: "incomplete",
        verifyArtifacts: true,
        solverCompleted: false,
        targetExecutionId: null,
        message: `Brak pliku ${scriptRelPath} w pakiecie wersji.`,
      };
    }

    // Stage 1: Optional Fullmag checkout provisioning when targeting Fullmag Docker DEV
    let provisionedSoftwareLabel: string | null = null;
    let provisionedCheckoutId: string | null = null;
    let provisionedCommitSha: string | null = null;
    let provisionedCommitDate: string | null = null;
    let provisionedBuildIdentity: BuildIdentitySnapshot | null = null;
    let provisionedTargetUrl: string | null = null;
    let provisionedBackendApiUrl: string | null = null;
    let ephemeralBackendContainer: string | null = null;
    let ephemeralDir: string | null = null;
    let ephemeralResultsDir: string | null = null;
    let ephemeralTempDir: string | null = null;
    let attachedNetwork: string | null = null;
    let attachedContainer: string | null = null;

    const cleanupFullmagIfAllocated = async (): Promise<void> => {
      if (!provisionedCheckoutId || (!ephemeralDir && !attachedNetwork)) return;
      const targetDir = ephemeralDir;
      const targetContainer = ephemeralBackendContainer;
      const targetNetwork = attachedNetwork;
      const targetRunnerContainer = attachedContainer;
      ephemeralDir = null;
      attachedNetwork = null;
      try {
        await ctx.cleanupFullmagEphemeralDir({
          checkoutId: provisionedCheckoutId,
          backendContainer: targetContainer,
          ephemeralDir: targetDir,
          attachedNetwork: targetNetwork,
          attachedContainer: targetRunnerContainer,
          stageKey: "execution",
        });
      } catch (cleanupErr) {
        const msg = cleanupErr instanceof Error ? cleanupErr.message : String(cleanupErr);
        ctx.appendLog(
          "execution",
          `[CLEANUP] Ostrzeżenie: niepełne sprzątanie (${targetDir ?? "brak katalogu"}, sieć ${targetNetwork ?? "brak"}): ${msg}`,
          "stderr",
        );
      }
      await ctx.flushLogs();
    };

    const wantsFullmagProvision =
      Boolean(assignment.target_checkout) ||
      assignment.environment.capabilities.includes("fullmag-checkout-provision");
    if (wantsFullmagProvision) {
      const checkoutId = assignment.target_checkout || "master";
      const provMode = assignment.provision_mode === "rebuild" ? "rebuild" : "reuse_or_build";
      await ctx.updateStage("checkout_build", "running", {
        title: `Budowanie i start kontenera Fullmag (${checkoutId})`,
        summary: `Przygotowywanie grupy Docker Compose dla checkoutu '${checkoutId}'...`,
      });
      try {
        const requestedSpec = assignment.requested_solver_spec ?? null;
        const wantsGpu =
          requestedSpec?.device === "gpu" ||
          assignment.requested_profile.toLowerCase().includes("gpu") ||
          assignment.requested_lane === "fdm_gpu" ||
          assignment.requested_lane === "fem_gpu";
        const gpuAccess: "auto" | "disabled" | "required" = wantsGpu ? "required" : "auto";
        const provisioned = await ctx.provisionFullmagCheckout({
          checkoutId,
          targetCommit: assignment.requested_commit_sha ?? null,
          nodeId: assignment.requested_node_id ?? null,
          needsFrontend: false,
          mode: provMode,
          gpuAccess,
          stageKey: "checkout_build",
        });
        provisionedCheckoutId = provisioned.checkoutId;
        provisionedCommitSha = provisioned.commitSha || null;
        provisionedCommitDate = provisioned.commitDate;
        provisionedTargetUrl = provisioned.targetUrl;
        provisionedBackendApiUrl = provisioned.backendApiUrl ?? provisioned.targetUrl;
        ephemeralBackendContainer = provisioned.backendContainer;
        ephemeralDir = provisioned.ephemeralDir;
        ephemeralResultsDir = provisioned.resultsDir;
        ephemeralTempDir = provisioned.tempDir;
        attachedNetwork = provisioned.attachedNetwork;
        attachedContainer = provisioned.attachedContainer;
        provisionedSoftwareLabel = `${provisioned.checkoutId}@${provisioned.commitSha.slice(0, 8)}`;
        if (provisionedBackendApiUrl && assignment.evidence_tier !== "runtime_solver") {
          provisionedBuildIdentity = await ctx.fetchFullmagBuildIdentity(provisionedBackendApiUrl);
        }
        await ctx.updateStage("checkout_build", "completed", {
          summary: provisioned.reusedRunningGroup
            ? `Użyto aktywnej grupy ${provisioned.composeProject} (${provisionedSoftwareLabel})`
            : `Zbudowano i uruchomiono ${provisioned.composeProject} (${provisionedSoftwareLabel})`,
          targetCommit: provisioned.commitSha || null,
          targetSoftwareVersion: provisionedSoftwareLabel,
        });
      } catch (err) {
        const detail = err instanceof Error ? err.message : String(err);
        ctx.appendLog("checkout_build", `Niepowodzenie przygotowania kontenera: ${detail}`, "stderr");
        await ctx.updateStage("checkout_build", "failed", { summary: detail.slice(0, 240) });
        await ctx.updateStage("readiness", "skipped", { summary: "Pominięto po błędzie budowania." });
        await ctx.updateStage("execution", "skipped", { summary: "Pominięto po błędzie budowania." });
        await ctx.flushLogs();
        return {
          status: "failed",
          verdict: "infra_error",
          verifyArtifacts: true,
          solverCompleted: false,
          targetExecutionId: null,
          message: `Błąd przygotowania kontenera Fullmag (${checkoutId}): ${detail}`,
        };
      }
    } else {
      await ctx.updateStage("checkout_build", "skipped", {
        summary: `Środowisko neutralne (${assignment.environment.environment_id}) — bez przebudowy checkoutu`,
      });
    }

    // Stage 2: Solver runtime readiness
    await ctx.updateStage("readiness", "running", {
      summary: "Sprawdzanie interpretera Python i środowiska wykonawczego...",
    });
    const readiness = await this.checkReady();
    if (!readiness.ready) {
      ctx.appendLog("readiness", `Interpreter Pythona nie jest gotowy: ${readiness.detail}`, "stderr");
      await ctx.updateStage("readiness", "failed", { summary: readiness.detail });
      await ctx.updateStage("execution", "skipped", { summary: "Pominięto — środowisko niegotowe." });
      await cleanupFullmagIfAllocated();
      await ctx.flushLogs();
      return {
        status: "failed",
        verdict: "infra_error",
        verifyArtifacts: true,
        solverCompleted: false,
        targetExecutionId: null,
        message: `Interpreter Pythona nie jest gotowy: ${readiness.detail}`,
      };
    }
    ctx.appendLog("readiness", `Środowisko solvera gotowe: ${readiness.detail}`, "system");
    await ctx.updateStage("readiness", "completed", {
      summary: `Gotowe (${provisionedSoftwareLabel ?? readiness.detail})`,
    });

    // Stage 3: Execute solver script with live stdout/stderr streaming
    await ctx.updateStage("execution", "running", {
      summary: `Uruchamianie scenario.py (profil: ${assignment.requested_profile})...`,
    });

    const { targetExecutionId } = await this.submitAttempt(assignment);
    // Persist target_execution_id with Portal before launching process
    await ctx.setTargetExecutionId(targetExecutionId);
    await ctx.emitEvent({
      event_type: "solver.submitted",
      message: `Uruchomiono izolowany skrypt scenario.py (target_execution_id=${targetExecutionId}, profil=${assignment.requested_profile}).`,
      payload: {
        target_execution_id: targetExecutionId,
        requested_profile: assignment.requested_profile,
        adapter_id: this.adapterId,
      },
    });

    const wrapperPath = path.join(ctx.workDir, "_testlab_supervisor.py");
    const rusagePath = path.join(ctx.workDir, "_rusage.json");
    const telemetryPath = path.join(ctx.workDir, "telemetry.jsonl");
    const scratchDir = path.join(ctx.workDir, "scratch_stages");
    mkdirSync(scratchDir, { recursive: true });
    writeFileSync(wrapperPath, PYTHON_SUPERVISOR_WRAPPER, "utf8");

    // Strip all worker/portal credentials from the script environment.
    const reqSpec = assignment.requested_solver_spec ?? null;
    const allocatedGpu = assignment.allocated_gpu ?? null;
    const realGpuUuid = isRealGpuUuid(allocatedGpu?.uuid) ? allocatedGpu!.uuid.trim() : null;
    const executionNodeId = assignment.allocated_node_id ?? allocatedGpu?.node_id ?? null;
    const isExplicitCpuRun =
      reqSpec?.device === "cpu" ||
      (!allocatedGpu &&
        (assignment.requested_lane === "fdm_cpu" ||
          assignment.requested_lane === "fem_cpu" ||
          assignment.requested_profile.toLowerCase().includes("cpu")));
    const field3dAssertions = (assignment.manifest?.assertions ?? []).filter(
      (a): a is Field3dCloseAssertion =>
        Boolean(a && typeof a === "object" && a.kind === "field3d.close"),
    );
    // Native FEM, CUDA, and 3D field comparator runs require Zarr spatial outputs.
    const nativeFieldWriter = field3dAssertions.length > 0 ||
      reqSpec?.discretization === "fem" ||
      assignment.requested_lane === "fem_cpu" || assignment.requested_lane === "fem_gpu" ||
      reqSpec?.device === "gpu" || assignment.requested_lane === "fdm_gpu" ||
      (!isExplicitCpuRun && realGpuUuid !== null);
    const existingPyPath = process.env.PYTHONPATH?.trim() || "";
    const effectivePythonPath = existsSync(HARNESS_PYTHON_DIR)
      ? existingPyPath
        ? `${HARNESS_PYTHON_DIR}${path.delimiter}${existingPyPath}`
        : HARNESS_PYTHON_DIR
      : existingPyPath;

    const childEnv: NodeJS.ProcessEnv = {
      PATH: process.env.PATH ?? "/usr/local/bin:/usr/bin:/bin",
      HOME: ctx.workDir,
      TMPDIR: ctx.workDir,
      PYTHONUNBUFFERED: "1",
      FULLMAG_ARTIFACT_FIELD_STORAGE: nativeFieldWriter ? "zarr" : "json",
      ...(effectivePythonPath ? { PYTHONPATH: effectivePythonPath } : {}),
      // Pin Fullmag runtime strictly to the assigned GPU UUID (or hide GPUs for explicit CPU runs).
      ...(realGpuUuid && !isExplicitCpuRun
        ? {
            CUDA_VISIBLE_DEVICES: realGpuUuid,
            NVIDIA_VISIBLE_DEVICES: realGpuUuid,
            TESTLAB_ALLOCATED_GPU_UUID: realGpuUuid,
            ...(allocatedGpu?.model ? { TESTLAB_ALLOCATED_GPU_MODEL: allocatedGpu.model } : {}),
          }
        : isExplicitCpuRun
          ? { CUDA_VISIBLE_DEVICES: "" }
          : {}),
      ...(executionNodeId ? { TESTLAB_ALLOCATED_NODE_ID: executionNodeId } : {}),
      TESTLAB_OUTPUT_DIR: ctx.outputDir,
      TESTLAB_SCRATCH_DIR: scratchDir,
      TESTLAB_PACKAGE_DIR: ctx.packageDir,
      TESTLAB_FIXTURES_DIR: path.join(ctx.packageDir, "fixtures"),
      TESTLAB_SCENARIO_ID: assignment.scenario_id,
      ...(hasEnergyRatioAssertion(assignment.manifest.assertions) ? { FULLMAGVALID_ENERGY_RATIO: "1" } : {}),
      TESTLAB_VERSION_ID: assignment.version_id,
      TESTLAB_ATTEMPT_ID: assignment.attempt_id,
      TESTLAB_TARGET_EXECUTION_ID: targetExecutionId,
      TESTLAB_REQUESTED_PROFILE: assignment.requested_profile,
      ...(assignment.requested_lane ? { TESTLAB_REQUESTED_LANE: assignment.requested_lane } : {}),
      ...(reqSpec ? { FULLMAGVALID_SOLVER_SPEC_JSON: JSON.stringify(reqSpec) } : {}),
      ...(reqSpec?.engine ? { FULLMAGVALID_SOLVER_ENGINE: reqSpec.engine } : {}),
      ...(reqSpec?.discretization ? { FULLMAGVALID_DISCRETIZATION: reqSpec.discretization } : {}),
      ...(reqSpec?.device ? { FULLMAGVALID_DEVICE: reqSpec.device } : {}),
      ...(reqSpec?.precision ? { FULLMAGVALID_PRECISION: reqSpec.precision } : {}),
      ...(reqSpec?.execution_mode ? { FULLMAGVALID_EXECUTION_MODE: reqSpec.execution_mode } : {}),
      ...(reqSpec?.fem_demag ? { FULLMAGVALID_FEM_DEMAG: reqSpec.fem_demag } : {}),
      ...(reqSpec?.integrator ? { FULLMAGVALID_INTEGRATOR: reqSpec.integrator } : {}),
      ...(reqSpec?.relaxation ? { FULLMAGVALID_RELAXATION: reqSpec.relaxation } : {}),
      ...(reqSpec?.sweep_param_name ? { FULLMAGVALID_SWEEP_PARAM: reqSpec.sweep_param_name } : {}),
      ...(reqSpec?.sweep_param_value ? { FULLMAGVALID_SWEEP_VALUE: reqSpec.sweep_param_value } : {}),
      ...(provisionedTargetUrl ? { TESTLAB_FULLMAG_TARGET_URL: provisionedTargetUrl } : {}),
      ...(provisionedBackendApiUrl ? { TESTLAB_FULLMAG_API_URL: provisionedBackendApiUrl } : {}),
      ...(ephemeralDir ? { TESTLAB_FULLMAG_EPHEMERAL_DIR: ephemeralDir } : {}),
      ...(ephemeralResultsDir ? { TESTLAB_FULLMAG_RESULTS_DIR: ephemeralResultsDir } : {}),
      ...(ephemeralTempDir ? { TESTLAB_FULLMAG_TEMP_DIR: ephemeralTempDir } : {}),
    };

    const telemetry = new ProcessTelemetryCollector({
      attemptId: assignment.attempt_id,
      targetExecutionId,
      requestedProfile: assignment.requested_profile,
      resolvedProfile: assignment.requested_profile,
      targetGpuUuid: isExplicitCpuRun ? null : realGpuUuid,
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
      `▶ Start scenario.py (target_execution_id=${targetExecutionId}, profil=${assignment.requested_profile}${realGpuUuid && !isExplicitCpuRun ? `, GPU=${realGpuUuid}` : ""})`,
      "step",
    );

    let exitCode: number | null = null;
    let containerRusage: { cpuTimeS: number; ramPeakBytes: number } | null = null;
    let processGroup: number | undefined;
    let launchFailed = false;
    let targetConfirmedStopped = false;
    const useContainerBackendExec = Boolean(
      ephemeralBackendContainer && ephemeralDir && ctx.executeFullmagBackendPython,
    );
    try {
      if (useContainerBackendExec && ctx.executeFullmagBackendPython) {
        const scriptRelPath = path.relative(ctx.packageDir, scriptPath).replace(/\\/g, "/");
        if (!isSafeRelativePath(scriptRelPath)) {
          throw new Error(`Nieprawidłowa ścieżka skryptu względem pakietu: ${scriptRelPath}`);
        }
        const stagedFiles: Array<{ path: string; contentBase64: string }> = [
          {
            path: "_testlab_supervisor.py",
            contentBase64: Buffer.from(PYTHON_SUPERVISOR_WRAPPER, "utf8").toString("base64"),
          },
        ];
        const harnessFile = path.join(HARNESS_PYTHON_DIR, "fullmagvalid_harness.py");
        if (existsSync(harnessFile)) {
          stagedFiles.push({
            path: "harness/fullmagvalid_harness.py",
            contentBase64: readFileSync(harnessFile).toString("base64"),
          });
        }
        const field3dFile = path.join(HARNESS_PYTHON_DIR, "fullmagvalid_field3d.py");
        if (existsSync(field3dFile)) {
          stagedFiles.push({
            path: "harness/fullmagvalid_field3d.py",
            contentBase64: readFileSync(field3dFile).toString("base64"),
          });
        }
        let stagedContainerField3dRefRel: string | null = null;
        if (field3dAssertions.length > 0) {
          const resolvedContainerRef = await this.resolveField3dReferencePath(
            ctx,
            field3dAssertions[0]!,
            packagePrefix,
          );
          if (resolvedContainerRef) {
            try {
              const refSt = lstatSync(resolvedContainerRef);
              if (!refSt.isSymbolicLink() && refSt.isFile()) {
                stagedContainerField3dRefRel = "_field3d_ref/reference.ovf";
                stagedFiles.push({
                  path: stagedContainerField3dRefRel,
                  contentBase64: readFileSync(resolvedContainerRef).toString("base64"),
                });
              }
            } catch {
              stagedContainerField3dRefRel = null;
            }
          }
        }
        for (const rel of walkRelativeFiles(ctx.packageDir)) {
          const normRel = rel.replace(/\\/g, "/");
          if (!isSafeRelativePath(normRel)) continue;
          stagedFiles.push({
            path: `package/${normRel}`,
            contentBase64: readFileSync(path.join(ctx.packageDir, rel)).toString("base64"),
          });
        }

        const safeContainerEnv: Record<string, string> = {};
        for (const [k, v] of Object.entries(childEnv)) {
          if (typeof v !== "string") continue;
          if (
            k === "CUDA_VISIBLE_DEVICES" ||
            k === "NVIDIA_VISIBLE_DEVICES" ||
            k === "PYTHONUNBUFFERED" ||
            k.startsWith("FULLMAGVALID_") ||
            k.startsWith("TESTLAB_")
          ) {
            safeContainerEnv[k] = v;
          }
        }
        if (ephemeralDir) {
          safeContainerEnv.TESTLAB_SCRATCH_DIR = `${ephemeralDir}/scratch_stages`;
        }
        if (stagedContainerField3dRefRel && field3dAssertions.length > 0) {
          safeContainerEnv.FULLMAGVALID_FIELD3D_REF_REL_PATH = stagedContainerField3dRefRel;
          safeContainerEnv.FULLMAGVALID_FIELD3D_SPEC_JSON = JSON.stringify({
            assertions: field3dAssertions,
          });
        }
        if (isExplicitCpuRun) {
          safeContainerEnv.CUDA_VISIBLE_DEVICES = "";
          safeContainerEnv.NVIDIA_VISIBLE_DEVICES = "";
        }

        ctx.appendLog(
          "execution",
          `[CONTAINER] Delegowanie wykonania Python/Fullmag do kontenera ${ephemeralBackendContainer} (${scriptRelPath})...`,
          "system",
        );
        await ctx.flushLogs();

        if (realGpuUuid && !isExplicitCpuRun) {
          telemetry.start(process.pid);
        }

        const execRes = await ctx.executeFullmagBackendPython({
          checkoutId: provisionedCheckoutId || assignment.target_checkout || "master",
          nodeId: executionNodeId ?? assignment.requested_node_id ?? null,
          scriptRelPath,
          files: stagedFiles,
          env: safeContainerEnv,
          timeoutS: assignment.timeout_s,
        });
        exitCode = execRes.exitCode;
        containerRusage = execRes.rusage;
        targetConfirmedStopped = execRes.targetConfirmedStopped ?? (!ctx.isCancelled() && !ctx.isTimedOut() && exitCode !== 124);
        if (execRes.stdout) {
          stdoutChunks.push(Buffer.from(execRes.stdout, "utf8"));
        }
        if (execRes.stderr) {
          stderrChunks.push(Buffer.from(execRes.stderr, "utf8"));
        }

        const outReal = realpathSync(ctx.outputDir);
        const outPrefix = outReal.endsWith(path.sep) ? outReal : `${outReal}${path.sep}`;
        for (const outFile of execRes.outputFiles) {
          const normPath = outFile.path.replace(/\\/g, "/");
          if (!isSafeRelativePath(normPath) || isRawZarrArtifactPath(normPath)) continue;
          const destPath = path.resolve(ctx.outputDir, normPath);
          if (!destPath.startsWith(outPrefix)) continue;
          mkdirSync(path.dirname(destPath), { recursive: true });
          writeFileSync(destPath, Buffer.from(outFile.contentBase64, "base64"));
        }
      } else {
        exitCode = await new Promise<number | null>((resolve, reject) => {
          const child = spawn(this.pythonBin, [wrapperPath, scriptPath, rusagePath], {
            cwd: ctx.outputDir,
            env: childEnv,
            detached: process.platform !== "win32",
            stdio: ["ignore", "pipe", "pipe"],
          });

          processGroup = child.pid;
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

          bindGroupCancellation(child, ctx.signal);
          child.on("error", (err) => {
            if (child.pid) {
              reject(err);
              return;
            }
            launchFailed = true;
            stderrChunks.push(Buffer.from(err.message));
            ctx.appendLog("execution", err.message, "stderr");
            resolve(null);
          });
          child.on("close", resolve);
        });
        targetConfirmedStopped = launchFailed || await drainNativeGroup(
          processGroup, exitCode === 0 && !ctx.isCancelled() && !ctx.isTimedOut(),
        );
        if (!targetConfirmedStopped) {
          ctx.appendLog("execution", `Nie potwierdzono zatrzymania grupy procesów zadania ${targetExecutionId}.`, "stderr");
        }
      }
    } finally {
      await cleanupFullmagIfAllocated();
    }

    if (stdoutPartial.length > 0) ctx.appendLog("execution", stdoutPartial, "stdout");
    if (stderrPartial.length > 0) ctx.appendLog("execution", stderrPartial, "stderr");

    const solverDurationMs = Math.max(
      1,
      Math.round(Number((process.hrtime.bigint() - startNs) / 1_000_000n)),
    );
    ctx.appendLog(
      "execution",
      `${exitCode === 0 ? "✓" : "✗"} Zakończono scenario.py (exit=${String(exitCode)}, czas=${solverDurationMs} ms)`,
      exitCode === 0 ? "step" : "stderr",
    );
    await ctx.flushLogs();

    let fallbackRusage: { cpuTimeS: number; ramPeakBytes: number } | null = containerRusage;
    if (!fallbackRusage && existsSync(rusagePath)) {
      try {
        const parsed = JSON.parse(readFileSync(rusagePath, "utf8")) as {
          cpu_time_s?: number;
          ram_peak_bytes?: number;
        };
        if (
          typeof parsed.cpu_time_s === "number" &&
          Number.isFinite(parsed.cpu_time_s) &&
          typeof parsed.ram_peak_bytes === "number" &&
          Number.isFinite(parsed.ram_peak_bytes)
        ) {
          fallbackRusage = {
            cpuTimeS: parsed.cpu_time_s,
            ramPeakBytes: parsed.ram_peak_bytes,
          };
        }
      } catch {
        // Ignore malformed rusage file.
      }
    }

    // Extract real Fullmag-issued execution ID, resolved lane, resolved solver spec, confirmed GPU, and fidelity checks
    // BEFORE finalizing telemetry.jsonl so telemetry rows and summary bind to the native solver run_id.
    let effectiveTargetExecutionId: string | null = targetExecutionId;
    let resolvedLane: ExecutionLane | null = null;
    let nativeBuildIdentity: BuildIdentitySnapshot | null = null;
    let resolvedSolverSpec: ResolvedSolverSpec | null = null;
    let fidelityStatus: FidelityStatusKind | null = null;
    let fidelityChecks: FidelityCheckRecord[] = [];
    let unsupportedReason: string | null = null;
    let confirmedGpuUuid: string | null = null;
    let confirmedGpuModel: string | null = null;
    let resolvedHostNodeId: string | null = executionNodeId;
    let stagesProvenance: readonly StageProvenanceRecord[] | undefined;
    let femGpuReceipt: FemGpuExecutionReceiptV1 | null | undefined;
    let fdmGpuReceipt: FdmGpuExecutionReceiptV2 | null | undefined;
    const fullmagExecPath = path.join(ctx.outputDir, "fullmag_execution.json");
    let fullmagExecSafe = false;
    if (existsSync(fullmagExecPath)) {
      try {
        const outReal = realpathSync(ctx.outputDir);
        const outPrefix = outReal.endsWith(path.sep) ? outReal : `${outReal}${path.sep}`;
        const st = lstatSync(fullmagExecPath);
        fullmagExecSafe =
          !st.isSymbolicLink() &&
          st.isFile() &&
          realpathSync(fullmagExecPath).startsWith(outPrefix);
      } catch {
        fullmagExecSafe = false;
      }
    }
    if (fullmagExecSafe) {
      try {
        const parsedExec = JSON.parse(readFileSync(fullmagExecPath, "utf8")) as {
          run_id?: string;
          target_execution_id?: string;
          resolved_lane?: string;
          resolved_backend?: string;
          resolved_device?: string;
          resolved_solver_spec?: ResolvedSolverSpec;
          build_identity?: unknown;
          host_node_id?: string | null;
          confirmed_gpu_uuid?: string | null;
          confirmed_gpu_model?: string | null;
          fidelity_status?: FidelityStatusKind;
          fidelity_checks?: FidelityCheckRecord[];
          unsupported_reason?: string | null;
          stages_provenance?: StageProvenanceRecord[] | null;
          fem_gpu_receipt?: FemGpuExecutionReceiptV1 | null;
          fdm_gpu_receipt?: FdmGpuExecutionReceiptV2 | null;
        };
        nativeBuildIdentity = readNativeBuildIdentity(parsedExec.build_identity);
        const realId = parsedExec.run_id?.trim() || parsedExec.target_execution_id?.trim() || null;
        if (realId) {
          effectiveTargetExecutionId = realId;
        }
        const laneStr =
          parsedExec.resolved_lane?.trim() ||
          (parsedExec.resolved_backend && parsedExec.resolved_device
            ? `${parsedExec.resolved_backend}_${parsedExec.resolved_device}`.toLowerCase()
            : null);
        if (
          laneStr === "fdm_cpu" ||
          laneStr === "fdm_gpu" ||
          laneStr === "fem_cpu" ||
          laneStr === "fem_gpu"
        ) {
          resolvedLane = laneStr;
        }
        if (parsedExec.resolved_solver_spec && typeof parsedExec.resolved_solver_spec === "object") {
          resolvedSolverSpec = parsedExec.resolved_solver_spec;
        }
        if (typeof parsedExec.host_node_id === "string" && parsedExec.host_node_id.trim()) {
          resolvedHostNodeId = parsedExec.host_node_id.trim();
        } else if (
          typeof resolvedSolverSpec?.host_node_id === "string" &&
          resolvedSolverSpec.host_node_id.trim()
        ) {
          resolvedHostNodeId = resolvedSolverSpec.host_node_id.trim();
        }
        if (
          typeof parsedExec.confirmed_gpu_uuid === "string" &&
          parsedExec.confirmed_gpu_uuid.trim()
        ) {
          confirmedGpuUuid = parsedExec.confirmed_gpu_uuid.trim();
        } else if (
          typeof resolvedSolverSpec?.gpu_uuid === "string" &&
          resolvedSolverSpec.gpu_uuid.trim()
        ) {
          confirmedGpuUuid = resolvedSolverSpec.gpu_uuid.trim();
        }
        if (
          typeof parsedExec.confirmed_gpu_model === "string" &&
          parsedExec.confirmed_gpu_model.trim()
        ) {
          confirmedGpuModel = parsedExec.confirmed_gpu_model.trim();
        } else if (
          typeof resolvedSolverSpec?.gpu_model === "string" &&
          resolvedSolverSpec.gpu_model.trim()
        ) {
          confirmedGpuModel = resolvedSolverSpec.gpu_model.trim();
        } else if (
          typeof resolvedSolverSpec?.gpu_name === "string" &&
          resolvedSolverSpec.gpu_name.trim()
        ) {
          confirmedGpuModel = resolvedSolverSpec.gpu_name.trim();
        }
        if (
          parsedExec.fidelity_status === "verified" ||
          parsedExec.fidelity_status === "warning" ||
          parsedExec.fidelity_status === "diverged" ||
          parsedExec.fidelity_status === "not_applicable"
        ) {
          fidelityStatus = parsedExec.fidelity_status;
        }
        if (Array.isArray(parsedExec.fidelity_checks)) {
          fidelityChecks = parsedExec.fidelity_checks;
        }
        if (typeof parsedExec.unsupported_reason === "string" && parsedExec.unsupported_reason.trim()) {
          unsupportedReason = parsedExec.unsupported_reason.trim();
        }
        if (Array.isArray(parsedExec.stages_provenance)) {
          stagesProvenance = parsedExec.stages_provenance;
        }
        if (parsedExec.fem_gpu_receipt !== undefined) {
          femGpuReceipt =
            parsedExec.fem_gpu_receipt && typeof parsedExec.fem_gpu_receipt === "object"
              ? parsedExec.fem_gpu_receipt
              : null;
        }
        if (parsedExec.fdm_gpu_receipt !== undefined) {
          fdmGpuReceipt =
            parsedExec.fdm_gpu_receipt && typeof parsedExec.fdm_gpu_receipt === "object"
              ? parsedExec.fdm_gpu_receipt
              : null;
        }
      } catch {
        // Malformed execution manifest — strict Hub runtime_solver verifier will flag incomplete.
      }
    }

    let field3dFailureCheck: FidelityCheckRecord | null = null;
    if (
      !useContainerBackendExec &&
      field3dAssertions.length > 0 &&
      exitCode === 0 &&
      !ctx.isCancelled() &&
      !ctx.isTimedOut() &&
      !existsSync(path.join(ctx.outputDir, "field3d_comparison.json"))
    ) {
      const preparedSpecs: Array<Field3dCloseAssertion & { readonly reference_path: string }> = [];
      for (const assertion of field3dAssertions) {
        const refPath = await this.resolveField3dReferencePath(ctx, assertion, packagePrefix);
        if (refPath) {
          preparedSpecs.push({ ...assertion, reference_path: refPath });
        }
      }

      if (preparedSpecs.length > 0) {
        const primaryRef = preparedSpecs[0]!.reference_path;
        const specJson = JSON.stringify({ assertions: preparedSpecs });
        ctx.appendLog(
          "execution",
          `▶ Redukcja przestrzenna 3D fullmagvalid_field3d (${preparedSpecs.length} asercji field3d.close)...`,
          "step",
        );
        try {
          const { stdout: f3dOut, stderr: f3dErr } = await execFileAsync(
            this.pythonBin,
            [
              "-B",
              "-m",
              "fullmagvalid_field3d",
              "--candidate-scratch",
              scratchDir,
              "--reference",
              primaryRef,
              "--spec-json",
              specJson,
              "--out-dir",
              ctx.outputDir,
            ],
            {
              cwd: ctx.workDir,
              env: childEnv,
              timeout: Math.max(15_000, assignment.timeout_s * 1000),
              encoding: "utf8",
            },
          );
          if (f3dOut.trim()) {
            stdoutChunks.push(Buffer.from(f3dOut, "utf8"));
            for (const ln of f3dOut.split(/\r?\n/)) {
              if (ln.trim()) ctx.appendLog("execution", ln, "stdout");
            }
          }
          if (f3dErr.trim()) {
            stderrChunks.push(Buffer.from(f3dErr, "utf8"));
            for (const ln of f3dErr.split(/\r?\n/)) {
              if (ln.trim()) ctx.appendLog("execution", ln, "stderr");
            }
          }
        } catch (f3dError) {
          const detail = f3dError instanceof Error ? f3dError.message : String(f3dError);
          stderrChunks.push(Buffer.from(`${detail}\n`, "utf8"));
          ctx.appendLog("execution", `[FIELD3D] BŁĄD komparatora 3D: ${detail}`, "stderr");
          field3dFailureCheck = {
            check_id: "FIELD3D_COMPARATOR_FAILED",
            label: "Komparator przestrzenny 3D (OVF 2.0 <-> Zarr)",
            expected: "field3d_comparison.json + 3 przekroje PNG (< 500 KiB)",
            observed: detail.slice(0, 400),
            passed: false,
            severity: "error",
            detail,
          };
        }
      } else {
        ctx.appendLog(
          "execution",
          "[FIELD3D] Brak lokalnej lub zdalnej referencji OVF/Zarr dla asercji field3d.close — pominięto redukcję po stronie workera.",
          "stderr",
        );
      }
      await ctx.flushLogs();
    }
    if (field3dFailureCheck) {
      fidelityChecks = [...fidelityChecks, field3dFailureCheck];
      fidelityStatus = "diverged";
    }

    const collectedTelemetry = await telemetry.stop(
      solverDurationMs,
      fallbackRusage,
      telemetryPath,
      effectiveTargetExecutionId,
    );

    // Upload telemetry.jsonl, stdout.log, stderr.log, and all produced files in outputDir
    await ctx.uploadArtifact(
      "telemetry.jsonl",
      collectedTelemetry.jsonlContent,
      "application/x-ndjson; charset=utf-8",
      "observer",
    );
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

    const outputFiles = filterUploadableOutputFiles(walkRelativeFiles(ctx.outputDir));
    for (const rel of outputFiles) {
      await ctx.uploadFile(rel, path.join(ctx.outputDir, rel), undefined, "worker");
    }

    const retainPolicy = resolveRetainRawFieldArchivePolicy(assignment);
    const shouldRetainRawFieldArchive =
      retainPolicy === "always" || (retainPolicy === "on_failure" && exitCode !== 0);
    if (shouldRetainRawFieldArchive) {
      const archiveTarget = findFinalFieldArchiveTarget(ctx.workDir, scratchDir, ctx.outputDir);
      if (archiveTarget) {
        const archivePath = path.join(ctx.workDir, "final_field.zarr.tar.zst");
        try {
          await createStreamingTarZstArchive(
            archiveTarget.parentDir,
            archiveTarget.entries,
            archivePath,
          );
          await ctx.uploadFile(
            "final_field.zarr.tar.zst",
            archivePath,
            "application/zstd",
            "worker",
          );
          outputFiles.push("final_field.zarr.tar.zst");
        } catch (archErr) {
          const msg = archErr instanceof Error ? archErr.message : String(archErr);
          ctx.appendLog(
            "execution",
            `OSTRZEŻENIE archiwizacji final_field.zarr.tar.zst: ${msg}`,
            "stderr",
          );
        } finally {
          rmSync(archivePath, { force: true });
        }
      }
    }

    const ok = exitCode === 0 && targetConfirmedStopped && !ctx.isCancelled() && !ctx.isTimedOut();
    await ctx.emitEvent({
      level: ok ? "info" : "error",
      event_type: "solver.finished",
      message: `Zakończono scenario.py (exit=${String(exitCode)}, czas=${solverDurationMs} ms, plików=${outputFiles.length}).`,
      payload: {
        target_execution_id: targetExecutionId,
        exit_code: exitCode,
        target_confirmed_stopped: targetConfirmedStopped,
        solver_duration_ms: solverDurationMs,
        output_files: outputFiles,
        telemetry_complete: collectedTelemetry.summary.telemetry_complete,
        missing_required_metrics: collectedTelemetry.summary.missing_required_metrics,
      },
    });

    const failure = !targetConfirmedStopped
      ? `Nie potwierdzono zatrzymania grupy procesów zadania ${targetExecutionId}.`
      : launchFailed
        ? "Nie udało się uruchomić interpretera Pythona."
        : `Skrypt ${scriptRelPath} zakończył się błędem (kod wyjścia ${String(exitCode)}).`;
    await ctx.updateStage(
      "execution",
      ctx.isCancelled() ? "cancelled" : ok ? "completed" : "failed",
      {
        summary: ctx.isCancelled()
          ? "Anulowano przez operatora"
          : ok
            ? `Wykonano scenario.py w ${solverDurationMs} ms (${outputFiles.length} artefaktów)`
            : failure,
      },
    );

    if (ctx.isCancelled()) {
      return {
        status: "cancelled",
        verdict: "cancelled",
        verifyArtifacts: true,
        solverCompleted: false,
        solverExitCode: exitCode,
        targetConfirmedStopped,
        resolvedProfile: assignment.requested_profile,
        targetSoftwareVersion: provisionedSoftwareLabel ?? this.cachedSoftwareVersion ?? undefined,
        targetExecutionId,
        solverDurationMs,
        telemetry: collectedTelemetry.summary,
        message: "Wykonanie solvera zostało anulowane na żądanie operatora.",
      };
    }

    if (ctx.isTimedOut()) {
      return {
        status: "failed",
        verdict: "timed_out",
        verifyArtifacts: true,
        solverCompleted: false,
        solverExitCode: exitCode,
        targetConfirmedStopped,
        resolvedProfile: assignment.requested_profile,
        targetSoftwareVersion: provisionedSoftwareLabel ?? this.cachedSoftwareVersion ?? undefined,
        targetExecutionId,
        solverDurationMs,
        telemetry: collectedTelemetry.summary,
        message: `Przekroczono limit czasu ${assignment.timeout_s} s dla scenario.py.`,
      };
    }

    if (resolvedSolverSpec) {
      resolvedSolverSpec = {
        ...resolvedSolverSpec,
        ...(resolvedHostNodeId ? { host_node_id: resolvedHostNodeId } : {}),
        ...(confirmedGpuUuid && !resolvedSolverSpec.gpu_uuid ? { gpu_uuid: confirmedGpuUuid } : {}),
        ...(confirmedGpuModel ? { gpu_model: confirmedGpuModel, gpu_name: confirmedGpuModel } : {}),
      };
    }
    if (assignment.evidence_tier === "runtime_solver" && effectiveTargetExecutionId.startsWith("exec_")) {
      // Never forge an execution ID for strict runtime_solver scenarios.
      effectiveTargetExecutionId = null;
    }

    const nativeSolver = assignment.evidence_tier === "runtime_solver";
    const buildIdentity = nativeSolver ? nativeBuildIdentity : provisionedBuildIdentity;
    const targetSoftwareVersion = nativeSolver
      ? (nativeBuildIdentity?.git_commit ? `Fullmag@${nativeBuildIdentity.git_commit.slice(0, 12)}` : undefined)
      : provisionedSoftwareLabel ?? this.cachedSoftwareVersion ?? undefined;
    return {
      status: ok ? "completed" : "failed",
      verifyArtifacts: true,
      solverCompleted: ok,
      solverExitCode: exitCode,
      targetConfirmedStopped,
      verdict: launchFailed || !targetConfirmedStopped ? "infra_error" : undefined,
      resolvedProfile: assignment.requested_profile,
      targetSoftwareVersion,
      // The provisioned checkout and the binary that produced the simulation are independent witnesses.
      executedCommitSha: provisionedCommitSha ?? buildIdentity?.git_commit ?? null,
      executedCommitDate: provisionedCommitDate,
      buildIdentity,
      resolvedLane,
      resolvedSolverSpec,
      fidelityStatus,
      fidelityChecks,
      unsupportedReason,
      targetExecutionId: effectiveTargetExecutionId,
      executionNodeId: resolvedHostNodeId,
      confirmedGpuUuid,
      confirmedGpuModel,
      solverDurationMs,
      telemetry: collectedTelemetry.summary,
      ...(stagesProvenance !== undefined
        ? { stagesProvenance, stages_provenance: stagesProvenance }
        : {}),
      ...(femGpuReceipt !== undefined
        ? { femGpuReceipt, fem_gpu_receipt: femGpuReceipt }
        : {}),
      ...(fdmGpuReceipt !== undefined
        ? { fdmGpuReceipt, fdm_gpu_receipt: fdmGpuReceipt }
        : {}),
      message: ok
        ? `Wykonano ${scriptRelPath} (${effectiveTargetExecutionId ?? "brak-run-id"}) w ${solverDurationMs} ms; werdykt poświadczony przez portal.`
        : failure,
    };
  }
}

export function createSolverWorkerClient(baseUrl: string, workerToken?: string): WorkerProtocolClient {
  return new WorkerProtocolClient({ baseUrl, workerToken });
}

export function createSolverRunnerLoop(options: {
  readonly baseUrl: string;
  readonly workerId: string;
  readonly workerToken?: string;
  readonly nodeId?: string | null;
  readonly environmentIds?: readonly string[];
  readonly capabilities?: readonly string[];
  readonly gpuDevices?: readonly GpuDeviceDescriptor[];
  readonly detectGpuDevices?: () => Promise<readonly GpuDeviceDescriptor[]>;
  readonly maxConcurrency?: number;
  readonly pollIntervalMs?: number;
  readonly adapter?: SolverTargetAdapter;
}): WorkerRunnerLoop {
  const client = createSolverWorkerClient(options.baseUrl, options.workerToken);
  const adapter =
    options.adapter ??
    new ProcessSolverTargetAdapter({
      hubBaseUrl: options.baseUrl,
      workerToken: options.workerToken,
    });
  if (adapter instanceof ProcessSolverTargetAdapter) {
    adapter.bindHubConnection(options.baseUrl, options.workerToken);
  }
  const mumaxConfigured = Boolean(
    process.env.FULLMAGVALID_MUMAX3_DOCKER_IMAGE?.trim() ||
      process.env.FULLMAGVALID_MUMAX3_BIN?.trim() ||
      existsSync("/usr/bin/mumax3"),
  );
  const defaultCapabilities = [
    "python3",
    "cpu",
    "gpu",
    "cgroup-telemetry",
    "nvidia-telemetry",
    "repo-suite",
    "docker-isolated",
    "contract-v1",
    ...(mumaxConfigured ? ["mumax3"] : []),
  ];
  return new WorkerRunnerLoop({
    client,
    workerId: options.workerId,
    workerType: "runner-solver",
    nodeId: options.nodeId,
    supportedModes: ["solver_headless"],
    capabilities: options.capabilities ?? defaultCapabilities,
    environmentIds: options.environmentIds,
    gpuDevices: options.gpuDevices,
    detectGpuDevices:
      options.gpuDevices === undefined
        ? (options.detectGpuDevices ?? (() => detectVisibleNvidiaGpus()))
        : undefined,
    maxConcurrency: options.maxConcurrency,
    pollIntervalMs: options.pollIntervalMs,
    executor: (ctx) => adapter.executeAttempt(ctx),
  });
}

export {
  buildSafeFinalStateEpilogue,
  FMV_MUMAX3_EPILOGUE_VERSION,
  Mumax3OracleAdapter,
  normalizeCudaComputeCapability,
  OVF_STREAM_UPLOAD_THRESHOLD_BYTES,
  parseExpectOutputs,
  parseFmvScalarOutputs,
  parseMumax3TableTxt,
  resolveOracleOvfCachePath,
  type Mumax3OracleAdapterOptions,
  type OracleCommandRunner,
} from "./mumax3-oracle.js";
export {
  findFinalMagnetizationOvf,
  parseOvf2Buffer,
  toOvfSummaryRecord,
  type ParsedOvf2Grid,
  type ParsedOvf2Summary,
} from "./ovf-parser.js";

export const SOLVER_WORKER_DEFAULTS = {
  worker_type: "runner-solver" as const,
  supported_modes: ["solver_headless"] as const,
  entrypoint: "scenario.py" as const,
};
