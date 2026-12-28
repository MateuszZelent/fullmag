import { microLabConfig, microLabExecutor, requiresMicroLabGpu, type MicroLabConfig } from "./microlab.js";
import { execFile, spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import {
  createReadStream,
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
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";
import { promisify } from "node:util";
import {
  createGunzip,
  createZstdCompress,
  createZstdDecompress,
  deflateSync,
  inflateSync,
} from "node:zlib";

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
  readonly microLab?: MicroLabConfig | null;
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

const MAX_EXEC_PAYLOAD_DECODED_BYTES = 10 * 1024 * 1024 - 64 * 1024;
const MAX_EXEC_PAYLOAD_FILE_COUNT = 250;

const PYTHON_SUPERVISOR_WRAPPER = `
import json, os, resource, runpy, shutil, struct, subprocess, sys, tarfile, traceback, zlib

_harness_dir = os.path.join(os.path.dirname(os.path.abspath(__file__)), "harness")
if os.path.isdir(_harness_dir) and _harness_dir not in sys.path:
    sys.path.insert(0, _harness_dir)

def _unpack_fmvb1_zz(zz_bytes, dest_dir):
    raw = zlib.decompress(zz_bytes)
    if len(raw) < 10 or raw[:6] != b"FMVB1\\x00":
        raise ValueError("Invalid FMVB1 bundle header")
    (count,) = struct.unpack_from(">I", raw, 6)
    pos = 10
    os.makedirs(dest_dir, exist_ok=True)
    root = os.path.realpath(dest_dir)
    root_prefix = root if root.endswith(os.sep) else root + os.sep
    for _ in range(count):
        if pos + 8 > len(raw):
            raise ValueError("Truncated FMVB1 entry header")
        plen, dlen = struct.unpack_from(">II", raw, pos)
        pos += 8
        if pos + plen + dlen > len(raw):
            raise ValueError("Truncated FMVB1 entry payload")
        rel = raw[pos : pos + plen].decode("utf-8")
        pos += plen
        data = raw[pos : pos + dlen]
        pos += dlen
        parts = rel.split("/")
        if not rel or rel.startswith("/") or "\\\\" in rel or "\\x00" in rel or any(p in ("", ".", "..") for p in parts):
            raise ValueError(f"Unsafe FMVB1 path: {rel!r}")
        parent_abs = os.path.join(root, *parts[:-1]) if len(parts) > 1 else root
        os.makedirs(parent_abs, exist_ok=True)
        target = os.path.realpath(os.path.join(parent_abs, parts[-1]))
        if not target.startswith(root_prefix):
            raise ValueError(f"FMVB1 path escapes root: {rel!r}")
        with open(target, "wb") as fh:
            fh.write(data)

def _pack_fmvb1_zz(src_dir, max_compressed_bytes):
    root = os.path.realpath(src_dir)
    root_prefix = root if root.endswith(os.sep) else root + os.sep
    entries = []
    for cur_dir, dirnames, filenames in os.walk(root):
        dirnames[:] = sorted(d for d in dirnames if not os.path.islink(os.path.join(cur_dir, d)))
        for fn in sorted(filenames):
            full = os.path.join(cur_dir, fn)
            if os.path.islink(full) or not os.path.isfile(full):
                continue
            real_full = os.path.realpath(full)
            if not real_full.startswith(root_prefix):
                continue
            rel = os.path.relpath(real_full, root).replace("\\\\", "/")
            pbytes = rel.encode("utf-8")
            with open(real_full, "rb") as fh:
                dbytes = fh.read()
            entries.append((pbytes, dbytes))
    if not entries:
        return None
    buf = bytearray(b"FMVB1\\x00")
    buf.extend(struct.pack(">I", len(entries)))
    for pbytes, dbytes in entries:
        buf.extend(struct.pack(">II", len(pbytes), len(dbytes)))
        buf.extend(pbytes)
        buf.extend(dbytes)
    comp = zlib.compress(bytes(buf), 6)
    return comp if len(comp) <= max_compressed_bytes else None

script_path = sys.argv[1]
rusage_path = sys.argv[2]
exit_code = 0
out_dir = os.environ.get("TESTLAB_OUTPUT_DIR") or os.getcwd()
try:
    sys.argv = [script_path]
    try:
        from fullmagvalid_harness import run_script_under_supervisor
    except ImportError:
        run_script_under_supervisor = None
    if run_script_under_supervisor is not None:
        run_script_under_supervisor(script_path, out_dir)
    else:
        runpy.run_path(script_path, run_name="__main__")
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

def _find_zarr_dirs_under(root_dir, allowed_prefix, max_depth=4):
    found = []
    def _visit(cur, depth):
        if depth > max_depth or not os.path.isdir(cur):
            return
        try:
            names = sorted(os.listdir(cur))
        except Exception:
            return
        for name in names:
            full = os.path.join(cur, name)
            try:
                if os.path.islink(full) or not os.path.isdir(full):
                    continue
                real_full = os.path.realpath(full)
            except Exception:
                continue
            if not real_full.startswith(allowed_prefix):
                continue
            if name.lower().endswith(".zarr"):
                found.append(full)
            else:
                _visit(full, depth + 1)
    _visit(root_dir, 0)
    return found

def _find_final_stage_archive_target(scratch_dir, out_dir):
    companion_rels = (
        "metadata.json",
        "artifacts/metadata.json",
        "fem_mesh_ir.json",
        "artifacts/fem_mesh_ir.json",
        "run_artifact_attestation.json",
        "artifacts/run_artifact_attestation.json",
    )
    if scratch_dir and os.path.isdir(scratch_dir):
        scratch_real = os.path.realpath(scratch_dir)
        scratch_prefix = scratch_real if scratch_real.endswith(os.sep) else scratch_real + os.sep
        try:
            stage_names = sorted(os.listdir(scratch_dir), reverse=True)
        except Exception:
            stage_names = []
        for sname in stage_names:
            sdir = os.path.join(scratch_dir, sname)
            try:
                if os.path.islink(sdir) or not os.path.isdir(sdir):
                    continue
                if not os.path.realpath(sdir).startswith(scratch_prefix):
                    continue
            except Exception:
                continue
            zdirs = _find_zarr_dirs_under(sdir, scratch_prefix, 4)
            if zdirs:
                rels = [os.path.relpath(z, sdir).replace("\\\\", "/") for z in zdirs]
                for crel in companion_rels:
                    cpath = os.path.join(sdir, *crel.split("/"))
                    if os.path.isfile(cpath) and not os.path.islink(cpath) and crel not in rels:
                        rels.append(crel)
                return sdir, rels
    if out_dir and os.path.isdir(out_dir):
        out_real = os.path.realpath(out_dir)
        out_prefix = out_real if out_real.endswith(os.sep) else out_real + os.sep
        ozdirs = _find_zarr_dirs_under(out_dir, out_prefix, 4)
        if ozdirs:
            chosen = ozdirs[-1]
            pdir = os.path.dirname(chosen)
            rels = [os.path.basename(chosen)]
            for crel in ("metadata.json", "fem_mesh_ir.json"):
                cpath = os.path.join(pdir, crel)
                if os.path.isfile(cpath) and not os.path.islink(cpath) and crel not in rels:
                    rels.append(crel)
            return pdir, rels
    return None

def _field3d_thresholds_exceeded(report_doc, assertions):
    if not isinstance(report_doc, dict):
        return True
    by_aid = report_doc.get("by_assertion") if isinstance(report_doc.get("by_assertion"), dict) else {}
    pairs = (
        ("max_rel_l2_interior", "rel_l2_interior"),
        ("max_linf_interior", "linf_interior"),
        ("max_rel_l2_global", "rel_l2_global"),
        ("max_linf_global", "linf_global"),
        ("max_core_shift_nm", "core_shift_nm"),
        ("max_skyrmion_charge_err", "skyrmion_charge_err"),
        ("max_unit_norm_defect", "max_unit_norm_defect"),
    )
    for rule in assertions or []:
        if not isinstance(rule, dict):
            continue
        aid = str(rule.get("assertion_id") or "")
        obs = by_aid.get(aid) if isinstance(by_aid.get(aid), dict) else report_doc
        for lim_key, obs_key in pairs:
            lim = rule.get(lim_key)
            if isinstance(lim, (int, float)) and not isinstance(lim, bool):
                val = obs.get(obs_key)
                if not isinstance(val, (int, float)) or isinstance(val, bool) or float(val) > float(lim):
                    return True
        min_ov = rule.get("min_volume_overlap_ratio")
        if isinstance(min_ov, (int, float)) and not isinstance(min_ov, bool):
            ov_val = obs.get("volume_overlap_ratio")
            if not isinstance(ov_val, (int, float)) or isinstance(ov_val, bool) or float(ov_val) < float(min_ov):
                return True
    return False

def _pack_stage_archive_to_out_dir(scratch_dir, out_dir):
    target = _find_final_stage_archive_target(scratch_dir, out_dir)
    if not target:
        return
    parent_dir, entries = target
    tar_bin = shutil.which("tar")
    zstd_bin = shutil.which("zstd")
    if tar_bin and zstd_bin:
        dest_zst = os.path.join(out_dir, "_retained_final_field.tar.zst")
        try:
            p_tar = subprocess.Popen(
                [tar_bin, "-cf", "-", "-C", parent_dir, "--", *entries],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            assert p_tar.stdout is not None
            p_zst = subprocess.Popen(
                [zstd_bin, "-q", "-f", "-o", dest_zst],
                stdin=p_tar.stdout,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.PIPE,
            )
            p_tar.stdout.close()
            _, _ = p_zst.communicate(timeout=60)
            tar_rc = p_tar.wait(timeout=60)
            if tar_rc == 0 and p_zst.returncode == 0 and os.path.isfile(dest_zst):
                return
            if os.path.exists(dest_zst):
                os.remove(dest_zst)
        except Exception:
            if os.path.exists(dest_zst):
                try:
                    os.remove(dest_zst)
                except Exception:
                    pass
    dest_gz = os.path.join(out_dir, "_retained_final_field.tar.gz")
    with tarfile.open(dest_gz, "w:gz") as tf:
        for rel in entries:
            full = os.path.join(parent_dir, *rel.split("/"))
            if os.path.exists(full):
                tf.add(full, arcname=rel, recursive=True)

_f3d_scratch = os.environ.get("TESTLAB_SCRATCH_DIR", "").strip()
_f3d_failed = False
_exported_stage_bundle = False
if exit_code == 0:
    _f3d_root = os.path.dirname(os.path.abspath(__file__))
    _f3d_spec_rel = os.environ.get("FULLMAGVALID_FIELD3D_SPEC_REL_PATH", "").strip()
    _f3d_export_bundle = os.environ.get("FULLMAGVALID_FIELD3D_EXPORT_STAGE_BUNDLE", "").strip() == "1"
    if _f3d_spec_rel and _f3d_scratch:
        try:
            _spec_abs = os.path.join(_f3d_root, _f3d_spec_rel)
            with open(_spec_abs, "r", encoding="utf-8") as _sfh:
                _spec_doc = json.load(_sfh)
            for _sref in _spec_doc.get("staged_refs", []):
                _kind = _sref.get("kind")
                _src = os.path.join(_f3d_root, _sref["compressed_rel"])
                _dst = os.path.join(_f3d_root, _sref["target_rel"])
                with open(_src, "rb") as _zfh:
                    _zbytes = _zfh.read()
                if _kind == "file_zz":
                    os.makedirs(os.path.dirname(_dst), exist_ok=True)
                    with open(_dst, "wb") as _dfh:
                        _dfh.write(zlib.decompress(_zbytes))
                elif _kind == "dir_fmvb1_zz":
                    _unpack_fmvb1_zz(_zbytes, _dst)
            _assertions = []
            for _a in _spec_doc.get("assertions", []):
                _ac = dict(_a)
                if isinstance(_ac.get("container_ref_rel"), str) and _ac["container_ref_rel"]:
                    _ac["reference_path"] = os.path.join(_f3d_root, _ac["container_ref_rel"])
                _assertions.append(_ac)
            if _assertions:
                _primary_ref = _assertions[0]["reference_path"]
                from fullmagvalid_field3d import run_field3d_comparison_to_dir
                _rep_doc = run_field3d_comparison_to_dir(
                    candidate_scratch=_f3d_scratch,
                    reference_path=_primary_ref,
                    spec={"assertions": _assertions},
                    out_dir=out_dir,
                )
                if _field3d_thresholds_exceeded(_rep_doc, _assertions):
                    _f3d_failed = True
        except Exception as _f3d_exc:
            _f3d_failed = True
            _tb = traceback.format_exc()
            sys.stderr.write(f"[FIELD3D] BŁĄD komparatora 3D w kontenerze: {_f3d_exc}\\n{_tb}\\n")
            try:
                with open(os.path.join(out_dir, "_field3d_error.json"), "w", encoding="utf-8") as _efh:
                    json.dump({"error": str(_f3d_exc), "traceback": _tb}, _efh)
            except Exception:
                pass
    elif _f3d_export_bundle and _f3d_scratch and os.path.isdir(_f3d_scratch):
        try:
            _bbytes = _pack_fmvb1_zz(_f3d_scratch, max_compressed_bytes=1800 * 1024)
            if _bbytes is not None:
                with open(os.path.join(out_dir, "_field3d_candidate_stage.zz"), "wb") as _bfh:
                    _bfh.write(_bbytes)
                _exported_stage_bundle = True
            else:
                _f3d_failed = True
                with open(os.path.join(out_dir, "_field3d_error.json"), "w", encoding="utf-8") as _efh:
                    json.dump(
                        {
                            "error": "Referencja field3d przekracza limit 10 MiB exec_payload, a skompresowany etap Zarr kandydata przekracza limit transferu 1.8 MiB."
                        },
                        _efh,
                    )
        except Exception as _exp_exc:
            _f3d_failed = True
            try:
                with open(os.path.join(out_dir, "_field3d_error.json"), "w", encoding="utf-8") as _efh:
                    json.dump({"error": f"Nie udało się wyeksportować etapu kandydata field3d: {_exp_exc}"}, _efh)
            except Exception:
                pass

_retain_policy = os.environ.get("FULLMAGVALID_RETAIN_RAW_FIELD_ARCHIVE", "never").strip()
_force_retain_baseline = os.environ.get("FULLMAGVALID_FORCE_RETAIN_BASELINE_ARCHIVE", "0").strip() == "1"
_host_pending_f3d = os.environ.get("FULLMAGVALID_HOST_PENDING_FIELD3D", "0").strip() == "1"
if not _exported_stage_bundle and (
    _force_retain_baseline
    or _retain_policy == "always"
    or (_retain_policy == "on_failure" and (exit_code != 0 or _f3d_failed or _host_pending_f3d))
):
    try:
        _pack_stage_archive_to_out_dir(_f3d_scratch, out_dir)
    except Exception as _arch_exc:
        sys.stderr.write(f"[FIELD3D] OSTRZEŻENIE pakowania archiwum etapu w kontenerze: {_arch_exc}\\n")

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

function packDirectoryBundleZz(dirPath: string, maxRawBytes = 48 * 1024 * 1024): Buffer | null {
  const relFiles = walkRelativeFiles(dirPath);
  if (relFiles.length === 0) return null;
  const entries: Array<{ pathBuf: Buffer; dataBuf: Buffer }> = [];
  let totalRaw = 0;
  for (const rel of relFiles) {
    const normRel = rel.replace(/\\/g, "/");
    if (!isSafeRelativePath(normRel)) continue;
    const full = path.join(dirPath, rel);
    let st: Stats;
    try {
      st = lstatSync(full);
    } catch {
      continue;
    }
    if (st.isSymbolicLink() || !st.isFile()) continue;
    const dataBuf = readFileSync(full);
    totalRaw += dataBuf.byteLength;
    if (totalRaw > maxRawBytes) return null;
    entries.push({ pathBuf: Buffer.from(normRel, "utf8"), dataBuf });
  }
  if (entries.length === 0) return null;
  const header = Buffer.alloc(10);
  header.write("FMVB1\0", 0, "ascii");
  header.writeUInt32BE(entries.length, 6);
  const chunks: Buffer[] = [header];
  for (const { pathBuf, dataBuf } of entries) {
    const entryHdr = Buffer.alloc(8);
    entryHdr.writeUInt32BE(pathBuf.byteLength, 0);
    entryHdr.writeUInt32BE(dataBuf.byteLength, 4);
    chunks.push(entryHdr, pathBuf, dataBuf);
  }
  return deflateSync(Buffer.concat(chunks), { level: 6 });
}

function unpackDirectoryBundleZz(zzBuf: Buffer, destDir: string): void {
  const raw = inflateSync(zzBuf);
  if (raw.byteLength < 10 || raw.subarray(0, 6).toString("ascii") !== "FMVB1\0") {
    throw new Error("Nieprawidłowy nagłówek paczki etapu FMVB1.");
  }
  const count = raw.readUInt32BE(6);
  let pos = 10;
  mkdirSync(destDir, { recursive: true });
  const rootReal = realpathSync(destDir);
  const rootPrefix = rootReal.endsWith(path.sep) ? rootReal : `${rootReal}${path.sep}`;
  for (let i = 0; i < count; i += 1) {
    if (pos + 8 > raw.byteLength) {
      throw new Error("Uszkodzony nagłówek wpisu FMVB1.");
    }
    const plen = raw.readUInt32BE(pos);
    const dlen = raw.readUInt32BE(pos + 4);
    pos += 8;
    if (pos + plen + dlen > raw.byteLength) {
      throw new Error("Uszkodzona zawartość wpisu FMVB1.");
    }
    const rel = raw.subarray(pos, pos + plen).toString("utf8");
    pos += plen;
    const data = raw.subarray(pos, pos + dlen);
    pos += dlen;
    if (!isSafeRelativePath(rel)) {
      throw new Error(`Niebezpieczna ścieżka w paczce FMVB1: ${rel}`);
    }
    const destPath = path.resolve(rootReal, rel);
    if (!destPath.startsWith(rootPrefix)) {
      throw new Error(`Ścieżka FMVB1 wychodzi poza katalog docelowy: ${rel}`);
    }
    mkdirSync(path.dirname(destPath), { recursive: true });
    writeFileSync(destPath, data);
  }
}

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

function isCurrentAttemptBaselineForField3dAssertion(
  assignment: WorkerClaimAssignment,
  assertion: Field3dCloseAssertion,
): boolean {
  if (assertion.baseline_source !== "baseline_variant") {
    return false;
  }
  const explicitBaselineVariant =
    typeof assertion.baseline_variant_id === "string" && assertion.baseline_variant_id.trim()
      ? assertion.baseline_variant_id.trim()
      : null;
  if (explicitBaselineVariant) {
    return (assignment.requested_solver_spec?.variant_id?.trim() ?? null) === explicitBaselineVariant;
  }
  return Boolean(
    assignment.is_campaign_baseline ||
      (typeof assignment.campaign_baseline_run_id === "string" &&
        assignment.campaign_baseline_run_id.trim().length > 0 &&
        assignment.campaign_baseline_run_id.trim() === assignment.lab_run_id),
  );
}

function isCampaignBaselineForField3d(assignment: WorkerClaimAssignment): boolean {
  for (const assertion of assignment.manifest?.assertions ?? []) {
    if (!assertion || typeof assertion !== "object" || assertion.kind !== "field3d.close") {
      continue;
    }
    if (isCurrentAttemptBaselineForField3dAssertion(assignment, assertion)) {
      return true;
    }
  }
  return false;
}

function didField3dReportExceedThresholds(
  reportPath: string,
  assertions: readonly Field3dCloseAssertion[],
): boolean {
  if (assertions.length === 0 || !existsSync(reportPath)) {
    return false;
  }
  try {
    const doc = JSON.parse(readFileSync(reportPath, "utf8")) as Record<string, unknown>;
    if (!doc || typeof doc !== "object") return true;
    const byAid =
      doc.by_assertion && typeof doc.by_assertion === "object"
        ? (doc.by_assertion as Record<string, Record<string, unknown>>)
        : {};
    const pairs: ReadonlyArray<readonly [keyof Field3dCloseAssertion, string]> = [
      ["max_rel_l2_interior", "rel_l2_interior"],
      ["max_linf_interior", "linf_interior"],
      ["max_rel_l2_global", "rel_l2_global"],
      ["max_linf_global", "linf_global"],
      ["max_core_shift_nm", "core_shift_nm"],
      ["max_skyrmion_charge_err", "skyrmion_charge_err"],
      ["max_unit_norm_defect", "max_unit_norm_defect"],
    ];
    for (const rule of assertions) {
      const obs = byAid[rule.assertion_id] ?? doc;
      for (const [limKey, obsKey] of pairs) {
        const lim = rule[limKey];
        if (typeof lim === "number" && Number.isFinite(lim)) {
          const val = obs[obsKey];
          if (typeof val !== "number" || !Number.isFinite(val) || val > lim) {
            return true;
          }
        }
      }
      const minOv = rule.min_volume_overlap_ratio;
      if (typeof minOv === "number" && Number.isFinite(minOv)) {
        const ovVal = obs.volume_overlap_ratio;
        if (typeof ovVal !== "number" || !Number.isFinite(ovVal) || ovVal < minOv) {
          return true;
        }
      }
    }
    return false;
  } catch {
    return true;
  }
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
        for (const companionRel of [
          "metadata.json",
          "artifacts/metadata.json",
          "fem_mesh_ir.json",
          "artifacts/fem_mesh_ir.json",
          "run_artifact_attestation.json",
          "artifacts/run_artifact_attestation.json",
        ]) {
          const companionPath = path.join(stageDir, ...companionRel.split("/"));
          try {
            if (
              existsSync(companionPath) &&
              !lstatSync(companionPath).isSymbolicLink() &&
              lstatSync(companionPath).isFile() &&
              realpathSync(companionPath).startsWith(workPrefix) &&
              !relEntries.includes(companionRel)
            ) {
              relEntries.push(companionRel);
            }
          } catch {
            // Ignore unreadable companion metadata file.
          }
        }
        return { parentDir: stageDir, entries: relEntries };
      }
    }
  }

  // 2. Fallback: check outputDir for any stray *.zarr directory excluded from per-file upload.
  const outZarrDirs = findZarrDirectoriesUnder(outputDir, workPrefix, 4);
  if (outZarrDirs.length > 0) {
    const chosen = outZarrDirs[outZarrDirs.length - 1]!;
    const parentDir = path.dirname(chosen);
    const entries = [path.basename(chosen)];
    for (const companionRel of ["metadata.json", "fem_mesh_ir.json"]) {
      const companionPath = path.join(parentDir, companionRel);
      try {
        if (
          existsSync(companionPath) &&
          !lstatSync(companionPath).isSymbolicLink() &&
          lstatSync(companionPath).isFile() &&
          realpathSync(companionPath).startsWith(workPrefix)
        ) {
          entries.push(companionRel);
        }
      } catch {
        // Ignore unreadable companion metadata file.
      }
    }
    return { parentDir, entries };
  }
  return null;
}

function sanitizeExtractedDirectoryTree(rootDir: string): void {
  const realRoot = realpathSync(rootDir);
  const rootPrefix = realRoot.endsWith(path.sep) ? realRoot : `${realRoot}${path.sep}`;
  const visit = (dir: string): void => {
    let entries: string[];
    try {
      entries = readdirSync(dir);
    } catch {
      return;
    }
    for (const name of entries) {
      const full = path.join(dir, name);
      let st: Stats;
      try {
        st = lstatSync(full);
      } catch {
        continue;
      }
      if (st.isSymbolicLink()) {
        rmSync(full, { recursive: true, force: true });
        continue;
      }
      let realFull: string;
      try {
        realFull = realpathSync(full);
      } catch {
        rmSync(full, { recursive: true, force: true });
        continue;
      }
      if (!realFull.startsWith(rootPrefix)) {
        rmSync(full, { recursive: true, force: true });
        continue;
      }
      if (st.isDirectory()) {
        visit(full);
      }
    }
  };
  visit(realRoot);
}

async function extractTarZstBufferToDir(zstBuf: Buffer, destDir: string): Promise<void> {
  mkdirSync(destDir, { recursive: true });
  const tarProc = spawn(
    "tar",
    ["-xf", "-", "--no-same-owner", "--no-same-permissions", "-C", destDir],
    { stdio: ["pipe", "ignore", "pipe"] },
  );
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
        reject(
          new Error(`tar extraction exited with code ${String(code)}${errText ? `: ${errText}` : ""}`),
        );
      }
    });
  });
  if (!tarProc.stdin) {
    tarProc.kill("SIGKILL");
    throw new Error("Failed to open stdin stream for tar extraction.");
  }
  await Promise.all([
    pipeline(Readable.from(zstBuf), createZstdDecompress(), tarProc.stdin),
    exitPromise,
  ]);
  sanitizeExtractedDirectoryTree(destDir);
}

async function createStreamingTarZstArchive(
  parentDir: string,
  entries: readonly string[],
  destArchivePath: string,
): Promise<void> {
  const tarProc = spawn("tar", ["-cf", "-", "-C", parentDir, "--", ...entries], {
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

  private readonly microLab: MicroLabConfig | null;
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
    this.microLab = options.microLab ?? null;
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

    const findExplicitBaselineDir = (): string | null => {
      if (this.baselineScratchDir && existsSync(this.baselineScratchDir)) {
        try {
          const st = lstatSync(this.baselineScratchDir);
          if (!st.isSymbolicLink() && (st.isDirectory() || st.isFile())) {
            return this.baselineScratchDir;
          }
        } catch {
          // Ignore invalid baselineScratchDir.
        }
      }
      return null;
    };

    const findPackageOvfFile = (): string | null => {
      if (
        typeof assertion.artifact === "string" &&
        assertion.artifact.toLowerCase().endsWith(".ovf")
      ) {
        const explicitOvf = isSafePkgFile(assertion.artifact);
        if (explicitOvf) return explicitOvf;
      }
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
      return null;
    };

    const findPackageBaselineDir = (): string | null => {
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
    };

    if (assertion.baseline_source === "baseline_variant") {
      const explicitBaseline = findExplicitBaselineDir();
      if (explicitBaseline) {
        return explicitBaseline;
      }
      if (this.hubBaseUrl && (assignment.campaign_baseline_run_id || assignment.campaign_id)) {
        try {
          const jsonHeaders: Record<string, string> = { Accept: "application/json" };
          const binHeaders: Record<string, string> = {};
          if (this.workerToken) {
            jsonHeaders.Authorization = `Bearer ${this.workerToken}`;
            binHeaders.Authorization = `Bearer ${this.workerToken}`;
          }

          type HubArtifactMeta = { relative_path?: string; sha256?: string };
          type HubAttemptSummary = {
            attempt_id?: string;
            status?: string;
            verdict?: string | null;
            artifacts?: readonly HubArtifactMeta[];
            result?: { artifacts?: readonly HubArtifactMeta[] } | null;
          };
          type HubRunSummary = {
            lab_run_id?: string;
            status?: string;
            requested_solver_spec?: {
              variant_id?: string | null;
              sweep_param_value?: string | null;
              sweep_param_numeric?: number | null;
            } | null;
            attempts?: readonly HubAttemptSummary[];
          };

          let baselineRun: HubRunSummary | null = null;
          const targetVariantId =
            typeof assertion.baseline_variant_id === "string" && assertion.baseline_variant_id.trim()
              ? assertion.baseline_variant_id.trim()
              : null;
          if (targetVariantId && assignment.campaign_id) {
            const listUrl = `${this.hubBaseUrl}/api/runs?campaign_id=${encodeURIComponent(assignment.campaign_id)}&view=full&limit=100`;
            const listRes = await fetch(listUrl, {
              headers: jsonHeaders,
              signal: AbortSignal.timeout(15_000),
            });
            if (listRes.ok) {
              const page = (await listRes.json()) as { runs?: readonly HubRunSummary[] };
              const candidates = (page.runs ?? []).filter(
                (r) =>
                  r.lab_run_id !== assignment.lab_run_id &&
                  (r.requested_solver_spec?.variant_id?.trim() ?? null) === targetVariantId,
              );
              const curNum = assignment.requested_solver_spec?.sweep_param_numeric ?? null;
              const curVal = assignment.requested_solver_spec?.sweep_param_value?.trim() || null;
              baselineRun =
                candidates.find((r) => {
                  const rNum = r.requested_solver_spec?.sweep_param_numeric ?? null;
                  if (curNum !== null || rNum !== null) return curNum !== null && rNum === curNum;
                  const rVal = r.requested_solver_spec?.sweep_param_value?.trim() || null;
                  return curVal === rVal;
                }) ??
                candidates[0] ??
                null;
            }
          }

          if (
            !baselineRun &&
            assignment.campaign_baseline_run_id &&
            assignment.campaign_baseline_run_id !== assignment.lab_run_id
          ) {
            const runUrl = `${this.hubBaseUrl}/api/runs/${encodeURIComponent(assignment.campaign_baseline_run_id)}`;
            const runRes = await fetch(runUrl, {
              headers: jsonHeaders,
              signal: AbortSignal.timeout(15_000),
            });
            if (runRes.ok) {
              const body = (await runRes.json()) as { run?: HubRunSummary };
              baselineRun = body.run ?? null;
            }
          }

          const attempts = Array.isArray(baselineRun?.attempts) ? baselineRun!.attempts! : [];
          const chosenAttempt =
            [...attempts].reverse().find((a) => a.status === "completed") ??
            attempts[attempts.length - 1] ??
            null;
          const baseAttemptId =
            typeof chosenAttempt?.attempt_id === "string" && chosenAttempt.attempt_id.trim()
              ? chosenAttempt.attempt_id.trim()
              : null;

          if (baseAttemptId) {
            let artifacts: readonly HubArtifactMeta[] =
              chosenAttempt?.artifacts ?? chosenAttempt?.result?.artifacts ?? [];
            if (artifacts.length === 0) {
              const artsUrl = `${this.hubBaseUrl}/api/attempts/${encodeURIComponent(baseAttemptId)}/artifacts`;
              const artsRes = await fetch(artsUrl, {
                headers: jsonHeaders,
                signal: AbortSignal.timeout(15_000),
              });
              if (artsRes.ok) {
                const artsBody = (await artsRes.json()) as { artifacts?: readonly HubArtifactMeta[] };
                artifacts = artsBody.artifacts ?? [];
              }
            }

            const findArt = (relName: string): HubArtifactMeta | null =>
              artifacts.find(
                (a) =>
                  typeof a.relative_path === "string" &&
                  a.relative_path.replace(/\\/g, "/").toLowerCase() === relName.toLowerCase(),
              ) ?? null;

            const downloadVerifiedArtifact = async (art: HubArtifactMeta, relFallback: string): Promise<Buffer | null> => {
              const rel = (art.relative_path ?? relFallback).replace(/\\/g, "/");
              const encodedRel = rel.split("/").map(encodeURIComponent).join("/");
              const fileUrl = `${this.hubBaseUrl}/api/attempts/${encodeURIComponent(baseAttemptId)}/artifacts/${encodedRel}`;
              const fileRes = await fetch(fileUrl, {
                headers: binHeaders,
                signal: AbortSignal.timeout(60_000),
              });
              if (!fileRes.ok) return null;
              const buf = Buffer.from(await fileRes.arrayBuffer());
              const expSha = typeof art.sha256 === "string" ? art.sha256.trim().toLowerCase() : "";
              if (/^[a-f0-9]{64}$/.test(expSha)) {
                const actSha = createHash("sha256").update(buf).digest("hex");
                if (actSha !== expSha) {
                  throw new Error(
                    `Niezgodność SHA-256 artefaktu bazowego '${rel}' (${actSha} != ${expSha}).`,
                  );
                }
              }
              return buf;
            };

            const safeAttTag = baseAttemptId.replace(/[^a-zA-Z0-9._-]/g, "_");
            const zarrArchiveArt = findArt("final_field.zarr.tar.zst");
            if (zarrArchiveArt) {
              const extractRoot = path.join(ctx.workDir, "_baseline_field3d", safeAttTag);
              const readyMarker = path.join(ctx.workDir, "_baseline_field3d", `${safeAttTag}.ready`);
              if (existsSync(readyMarker) && existsSync(extractRoot)) {
                return extractRoot;
              }
              const archiveBuf = await downloadVerifiedArtifact(
                zarrArchiveArt,
                "final_field.zarr.tar.zst",
              );
              if (archiveBuf) {
                rmSync(extractRoot, { recursive: true, force: true });
                await extractTarZstBufferToDir(archiveBuf, extractRoot);
                for (const companionRel of ["fem_mesh_ir.json", "metadata.json"]) {
                  const destComp = path.join(extractRoot, companionRel);
                  if (!existsSync(destComp)) {
                    const compArt = findArt(companionRel);
                    if (compArt) {
                      const compBuf = await downloadVerifiedArtifact(compArt, companionRel);
                      if (compBuf) {
                        writeFileSync(destComp, compBuf);
                      }
                    }
                  }
                }
                writeFileSync(readyMarker, "ok\n", "utf8");
                return extractRoot;
              }
            }

            const ovfArt = findArt("final_m.ovf");
            if (ovfArt) {
              const ovfBuf = await downloadVerifiedArtifact(ovfArt, "final_m.ovf");
              if (ovfBuf) {
                const ovfDestDir = path.join(ctx.workDir, "_baseline_field3d");
                mkdirSync(ovfDestDir, { recursive: true });
                const ovfDest = path.join(ovfDestDir, `${safeAttTag}_final_m.ovf`);
                writeFileSync(ovfDest, ovfBuf);
                return ovfDest;
              }
            }
          }
        } catch (err) {
          const msg = err instanceof Error ? err.message : String(err);
          ctx.appendLog(
            "execution",
            `[FIELD3D] Ostrzeżenie pobierania bazowego pola 3D (baseline_variant) z Huba: ${msg}`,
            "stderr",
          );
        }
      }
      return findPackageBaselineDir() ?? findPackageOvfFile();
    }
    if (assertion.baseline_source === "oracle_mumax3") {
      return findPackageOvfFile() ?? findExplicitBaselineDir() ?? findPackageBaselineDir();
    }
    return findPackageOvfFile() ?? findExplicitBaselineDir() ?? findPackageBaselineDir();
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

    const remote = this.microLab;
    if (remote || assignment.requested_node_id?.startsWith("microlab-")) {
      if (!remote || assignment.requested_node_id !== remote.node ||
          !["env-fullmag-solver", "env-fullmag-solver-gpu"].includes(assignment.environment.environment_id) ||
          assignment.execution_adapter === "repo_command" || assignment.execution_adapter === "mumax3_oracle" ||
          assignment.requested_solver_spec?.engine === "mumax3" || assignment.provision_mode === "rebuild") {
        throw new Error("MicroLab requires an explicitly targeted Fullmag solver with a prebuilt runtime");
      }
    }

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
          timeoutS: assignment.timeout_s,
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
          `[CLEANUP] Nie potwierdzono zwolnienia zasobów (${targetDir ?? "brak katalogu"}, sieć ${targetNetwork ?? "brak"}). ${msg}`,
          "stderr",
        );
      }
      await ctx.flushLogs();
    };

    const wantsFullmagProvision =
      Boolean(assignment.target_checkout) ||
      assignment.environment.capabilities.includes("fullmag-checkout-provision");
    if (remote) {
      await ctx.updateStage("checkout_build", "skipped", {
        summary: "MicroLab PCSS — wersja obrazu zostanie sprawdzona w wyniku solvera.",
      });
    } else if (wantsFullmagProvision) {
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
    const allocatedGpu = remote ? null : assignment.allocated_gpu ?? null;
    const realGpuUuid = isRealGpuUuid(allocatedGpu?.uuid) ? allocatedGpu!.uuid.trim() : null;
    const executionNodeId = remote ? null : assignment.allocated_node_id ?? allocatedGpu?.node_id ?? null;
    const isExplicitCpuRun =
      reqSpec?.device === "cpu" ||
      (!allocatedGpu &&
        (assignment.requested_lane === "fdm_cpu" ||
          assignment.requested_lane === "fem_cpu" ||
          assignment.requested_profile.toLowerCase().includes("cpu")));
    const allField3dAssertions = (assignment.manifest?.assertions ?? []).filter(
      (a): a is Field3dCloseAssertion =>
        Boolean(a && typeof a === "object" && a.kind === "field3d.close"),
    );
    const field3dAssertions = allField3dAssertions.filter(
      (a) => !isCurrentAttemptBaselineForField3dAssertion(assignment, a),
    );
    const retainPolicy = resolveRetainRawFieldArchivePolicy(assignment);
    const forceRetainForBaseline = isCampaignBaselineForField3d(assignment);
    // Native FEM, CUDA, and 3D field comparator/baseline runs require Zarr spatial outputs.
    const nativeFieldWriter = allField3dAssertions.length > 0 ||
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
      gpuProbe: remote ? async () => ({ unavailableReason: "REMOTE_GPU" }) : this.gpuProbe,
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
    let solverDurationMs: number | null = null;
    let processGroup: number | undefined;
    let launchFailed = false;
    let targetConfirmedStopped = false;
    const executeBackend = remote ? microLabExecutor(remote, ctx)
      : ephemeralBackendContainer && ephemeralDir ? ctx.executeFullmagBackendPython : undefined;
    const useContainerBackendExec = Boolean(executeBackend);
    let containerPreparedField3dSpecs: Array<Field3dCloseAssertion & { readonly reference_path: string }> | null = null;
    let containerField3dErrorDetail: string | null = null;
    let unpackedContainerCandidateStage = false;
    let stagedContainerFinalArchive: { readonly path: string; readonly format: "zst" | "gz" } | null = null;
    try {
      if (executeBackend) {
        const scriptRelPath = path.relative(ctx.packageDir, scriptPath).replace(/\\/g, "/");
        if (!isSafeRelativePath(scriptRelPath)) {
          throw new Error(`Nieprawidłowa ścieżka skryptu względem pakietu: ${scriptRelPath}`);
        }
        containerPreparedField3dSpecs = [];
        const excludedPkgRelSet = new Set<string>();
        const excludedPkgDirPrefixes: string[] = [];
        for (const assertion of field3dAssertions) {
          const resolvedRef = await this.resolveField3dReferencePath(ctx, assertion, packagePrefix);
          if (resolvedRef) {
            containerPreparedField3dSpecs.push({ ...assertion, reference_path: resolvedRef });
            if (resolvedRef.startsWith(packagePrefix)) {
              const relInPkg = path.relative(resolvedPackageDir, resolvedRef).replace(/\\/g, "/");
              if (relInPkg.startsWith("references/")) {
                try {
                  const st = lstatSync(resolvedRef);
                  if (st.isDirectory()) {
                    excludedPkgDirPrefixes.push(relInPkg.endsWith("/") ? relInPkg : `${relInPkg}/`);
                  } else if (st.isFile()) {
                    excludedPkgRelSet.add(relInPkg);
                  }
                } catch {
                  // Ignore stat error.
                }
              }
            }
          }
        }

        const stagedFiles: Array<{ path: string; contentBase64: string }> = [];
        let stagedDecodedBytes = 0;
        const pushStaged = (relPath: string, rawBuf: Buffer): void => {
          stagedFiles.push({
            path: relPath,
            contentBase64: rawBuf.toString("base64"),
          });
          stagedDecodedBytes += rawBuf.byteLength;
        };

        pushStaged("_testlab_supervisor.py", Buffer.from(PYTHON_SUPERVISOR_WRAPPER, "utf8"));
        const harnessFile = path.join(HARNESS_PYTHON_DIR, "fullmagvalid_harness.py");
        if (existsSync(harnessFile)) {
          pushStaged("harness/fullmagvalid_harness.py", readFileSync(harnessFile));
        }
        const field3dFile = path.join(HARNESS_PYTHON_DIR, "fullmagvalid_field3d.py");
        if (existsSync(field3dFile)) {
          pushStaged("harness/fullmagvalid_field3d.py", readFileSync(field3dFile));
        }
        for (const rel of walkRelativeFiles(ctx.packageDir)) {
          const normRel = rel.replace(/\\/g, "/");
          if (!isSafeRelativePath(normRel)) continue;
          if (
            excludedPkgRelSet.has(normRel) ||
            excludedPkgDirPrefixes.some((pref) => normRel.startsWith(pref))
          ) {
            continue;
          }
          pushStaged(`package/${normRel}`, readFileSync(path.join(ctx.packageDir, rel)));
        }

        let stagedContainerField3dSpecRel: string | null = null;
        let exportContainerCandidateStage = false;
        if (containerPreparedField3dSpecs.length > 0) {
          const pendingRefFiles: Array<{ path: string; buf: Buffer }> = [];
          const stagedRefsMeta: Array<{
            kind: "file_zz" | "dir_fmvb1_zz";
            compressed_rel: string;
            target_rel: string;
          }> = [];
          const refTargetByHostPath = new Map<string, string>();
          let canFitAllRefsInContainer = true;
          let pendingBytes = 0;

          for (const specItem of containerPreparedField3dSpecs) {
            const hostRef = specItem.reference_path;
            if (refTargetByHostPath.has(hostRef)) continue;
            const refIdx = refTargetByHostPath.size;
            try {
              const refSt = lstatSync(hostRef);
              if (refSt.isSymbolicLink()) {
                canFitAllRefsInContainer = false;
                break;
              }
              if (refSt.isFile()) {
                const compressedBuf = deflateSync(readFileSync(hostRef), { level: 6 });
                const compRel = `_field3d_ref/ref_${refIdx}.ovf.zz`;
                const targetRel = `_field3d_ref/ref_${refIdx}.ovf`;
                pendingBytes += compressedBuf.byteLength;
                pendingRefFiles.push({ path: compRel, buf: compressedBuf });
                stagedRefsMeta.push({
                  kind: "file_zz",
                  compressed_rel: compRel,
                  target_rel: targetRel,
                });
                refTargetByHostPath.set(hostRef, targetRel);
              } else if (refSt.isDirectory()) {
                const bundleBuf = packDirectoryBundleZz(hostRef);
                if (!bundleBuf) {
                  canFitAllRefsInContainer = false;
                  break;
                }
                const compRel = `_field3d_ref/ref_${refIdx}.dir.zz`;
                const targetRel = `_field3d_ref/ref_${refIdx}_dir`;
                pendingBytes += bundleBuf.byteLength;
                pendingRefFiles.push({ path: compRel, buf: bundleBuf });
                stagedRefsMeta.push({
                  kind: "dir_fmvb1_zz",
                  compressed_rel: compRel,
                  target_rel: targetRel,
                });
                refTargetByHostPath.set(hostRef, targetRel);
              } else {
                canFitAllRefsInContainer = false;
                break;
              }
            } catch {
              canFitAllRefsInContainer = false;
              break;
            }
            if (stagedDecodedBytes + pendingBytes > MAX_EXEC_PAYLOAD_DECODED_BYTES) {
              canFitAllRefsInContainer = false;
              break;
            }
          }

          if (canFitAllRefsInContainer) {
            const containerSpecDoc = {
              staged_refs: stagedRefsMeta,
              assertions: containerPreparedField3dSpecs.map((item) => ({
                ...item,
                container_ref_rel: refTargetByHostPath.get(item.reference_path) ?? "",
              })),
            };
            const specBuf = Buffer.from(JSON.stringify(containerSpecDoc), "utf8");
            if (
              stagedDecodedBytes + pendingBytes + specBuf.byteLength <= MAX_EXEC_PAYLOAD_DECODED_BYTES &&
              stagedFiles.length + pendingRefFiles.length + 1 <= MAX_EXEC_PAYLOAD_FILE_COUNT
            ) {
              for (const rf of pendingRefFiles) {
                pushStaged(rf.path, rf.buf);
              }
              stagedContainerField3dSpecRel = "_field3d_ref/spec.json";
              pushStaged(stagedContainerField3dSpecRel, specBuf);
            } else {
              exportContainerCandidateStage = true;
            }
          } else {
            exportContainerCandidateStage = true;
          }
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
        if (remote) safeContainerEnv.FULLMAG_ARTIFACT_FIELD_STORAGE = nativeFieldWriter ? "zarr" : "json";
        if (ephemeralDir) {
          safeContainerEnv.TESTLAB_SCRATCH_DIR = `${ephemeralDir}/scratch_stages`;
        }
        safeContainerEnv.FULLMAGVALID_RETAIN_RAW_FIELD_ARCHIVE = retainPolicy;
        if (forceRetainForBaseline) {
          safeContainerEnv.FULLMAGVALID_FORCE_RETAIN_BASELINE_ARCHIVE = "1";
        }
        if (stagedContainerField3dSpecRel) {
          safeContainerEnv.FULLMAGVALID_FIELD3D_SPEC_REL_PATH = stagedContainerField3dSpecRel;
        } else {
          if (exportContainerCandidateStage) {
            safeContainerEnv.FULLMAGVALID_FIELD3D_EXPORT_STAGE_BUNDLE = "1";
          }
          if (field3dAssertions.length > 0) {
            safeContainerEnv.FULLMAGVALID_HOST_PENDING_FIELD3D = "1";
          }
        }
        if (isExplicitCpuRun) {
          safeContainerEnv.CUDA_VISIBLE_DEVICES = "";
          safeContainerEnv.NVIDIA_VISIBLE_DEVICES = "";
        }

        ctx.appendLog(
          "execution",
          remote ? `MicroLab PCSS (${scriptRelPath})` : `[CONTAINER] Delegowanie wykonania Python/Fullmag do kontenera ${ephemeralBackendContainer} (${scriptRelPath})...`,
          "system",
        );
        await ctx.flushLogs();

        if (realGpuUuid && !isExplicitCpuRun) {
          telemetry.start(process.pid);
        }

        const execRes = await executeBackend({
          checkoutId: provisionedCheckoutId || assignment.target_checkout || "master",
          nodeId: executionNodeId ?? assignment.requested_node_id ?? null,
          scriptRelPath,
          files: stagedFiles,
          env: safeContainerEnv,
          timeoutS: assignment.timeout_s,
        });
        exitCode = execRes.exitCode;
        solverDurationMs = execRes.durationMs;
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
          if (normPath === "_field3d_error.json") {
            try {
              const errDoc = JSON.parse(
                Buffer.from(outFile.contentBase64, "base64").toString("utf8"),
              ) as { error?: unknown };
              containerField3dErrorDetail =
                typeof errDoc.error === "string" && errDoc.error.trim().length > 0
                  ? errDoc.error.trim()
                  : "Błąd komparatora przestrzennego 3D w kontenerze.";
            } catch {
              containerField3dErrorDetail = "Błąd komparatora przestrzennego 3D w kontenerze.";
            }
            continue;
          }
          if (normPath === "_field3d_candidate_stage.zz") {
            try {
              unpackDirectoryBundleZz(Buffer.from(outFile.contentBase64, "base64"), scratchDir);
              unpackedContainerCandidateStage = true;
            } catch (unpackErr) {
              containerField3dErrorDetail =
                unpackErr instanceof Error ? unpackErr.message : String(unpackErr);
            }
            continue;
          }
          if (
            normPath === "_retained_final_field.tar.zst" ||
            normPath === "_retained_final_field.tar.gz" ||
            normPath === "final_field.zarr.tar.zst"
          ) {
            const isGz = normPath.endsWith(".gz");
            const stagedArchPath = path.join(
              ctx.workDir,
              isGz ? "_staged_container_final_field.tar.gz" : "_staged_container_final_field.tar.zst",
            );
            try {
              writeFileSync(stagedArchPath, Buffer.from(outFile.contentBase64, "base64"));
              stagedContainerFinalArchive = {
                path: stagedArchPath,
                format: isGz ? "gz" : "zst",
              };
            } catch {
              // Ignore write error; logged below if archive retention fails.
            }
            continue;
          }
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
      if (useContainerBackendExec) telemetry.stopSampling();
      // The provisioner times the backend process itself. For local processes
      // and older provisioners, stop the worker clock before waiting for cleanup.
      solverDurationMs ??= Math.max(1, Number((process.hrtime.bigint() - startNs) / 1_000_000n));
      await cleanupFullmagIfAllocated();
    }

    if (stdoutPartial.length > 0) ctx.appendLog("execution", stdoutPartial, "stdout");
    if (stderrPartial.length > 0) ctx.appendLog("execution", stderrPartial, "stderr");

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
    if (containerField3dErrorDetail) {
      ctx.appendLog("execution", `[FIELD3D] BŁĄD komparatora 3D: ${containerField3dErrorDetail}`, "stderr");
      field3dFailureCheck = {
        check_id: "FIELD3D_COMPARATOR_FAILED",
        label: "Komparator przestrzenny 3D (OVF 2.0 <-> Zarr)",
        expected: "field3d_comparison.json + 3 przekroje PNG (< 500 KiB)",
        observed: containerField3dErrorDetail.slice(0, 400),
        passed: false,
        severity: "error",
        detail: containerField3dErrorDetail,
      };
      await ctx.flushLogs();
    } else if (
      (!useContainerBackendExec || unpackedContainerCandidateStage) &&
      field3dAssertions.length > 0 &&
      exitCode === 0 &&
      !ctx.isCancelled() &&
      !ctx.isTimedOut() &&
      !existsSync(path.join(ctx.outputDir, "field3d_comparison.json"))
    ) {
      let preparedSpecs = containerPreparedField3dSpecs;
      if (!preparedSpecs) {
        preparedSpecs = [];
        for (const assertion of field3dAssertions) {
          const refPath = await this.resolveField3dReferencePath(ctx, assertion, packagePrefix);
          if (refPath) {
            preparedSpecs.push({ ...assertion, reference_path: refPath });
          }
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
    } else if (
      useContainerBackendExec &&
      containerPreparedField3dSpecs &&
      containerPreparedField3dSpecs.length > 0 &&
      exitCode === 0 &&
      !ctx.isCancelled() &&
      !ctx.isTimedOut() &&
      !existsSync(path.join(ctx.outputDir, "field3d_comparison.json"))
    ) {
      const detail =
        "Kontener backendu nie zwrócił field3d_comparison.json dla rozwiązanej referencji field3d.close.";
      ctx.appendLog("execution", `[FIELD3D] BŁĄD komparatora 3D: ${detail}`, "stderr");
      field3dFailureCheck = {
        check_id: "FIELD3D_COMPARATOR_FAILED",
        label: "Komparator przestrzenny 3D (OVF 2.0 <-> Zarr)",
        expected: "field3d_comparison.json + 3 przekroje PNG (< 500 KiB)",
        observed: detail,
        passed: false,
        severity: "error",
        detail,
      };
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

    const field3dThresholdFailed = didField3dReportExceedThresholds(
      path.join(ctx.outputDir, "field3d_comparison.json"),
      field3dAssertions,
    );
    const shouldRetainRawFieldArchive =
      forceRetainForBaseline ||
      retainPolicy === "always" ||
      (retainPolicy === "on_failure" &&
        (exitCode !== 0 || field3dFailureCheck !== null || field3dThresholdFailed));
    try {
      if (shouldRetainRawFieldArchive) {
        const archiveTarget = findFinalFieldArchiveTarget(ctx.workDir, scratchDir, ctx.outputDir);
        const archivePath = path.join(ctx.workDir, "final_field.zarr.tar.zst");
        if (archiveTarget) {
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
        } else if (stagedContainerFinalArchive && existsSync(stagedContainerFinalArchive.path)) {
          try {
            let uploadSourcePath = stagedContainerFinalArchive.path;
            if (stagedContainerFinalArchive.format === "gz") {
              await pipeline(
                createReadStream(stagedContainerFinalArchive.path),
                createGunzip(),
                createZstdCompress(),
                createWriteStream(archivePath),
              );
              uploadSourcePath = archivePath;
            }
            await ctx.uploadFile(
              "final_field.zarr.tar.zst",
              uploadSourcePath,
              "application/zstd",
              "worker",
            );
            outputFiles.push("final_field.zarr.tar.zst");
          } catch (archErr) {
            const msg = archErr instanceof Error ? archErr.message : String(archErr);
            ctx.appendLog(
              "execution",
              `OSTRZEŻENIE archiwizacji kontenerowego final_field.zarr.tar.zst: ${msg}`,
              "stderr",
            );
          } finally {
            rmSync(archivePath, { force: true });
          }
        }
      }
    } finally {
      if (stagedContainerFinalArchive) {
        rmSync(stagedContainerFinalArchive.path, { force: true });
      }
    }

    const wrongCommit = remote && assignment.requested_commit_sha &&
      nativeBuildIdentity?.git_commit !== assignment.requested_commit_sha;
    const wrongDevice = remote && requiresMicroLabGpu(assignment) &&
      !resolvedLane?.endsWith("_gpu");
    const remoteMismatch = wrongCommit ? "MicroLab nie potwierdził żądanej rewizji Fullmaga."
      : wrongDevice ? "MicroLab nie potwierdził wykonania GPU." : null;
    const ok = !remoteMismatch && exitCode === 0 && targetConfirmedStopped && !ctx.isCancelled() && !ctx.isTimedOut();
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

    const failure = remoteMismatch ?? (!targetConfirmedStopped
      ? `Nie potwierdzono zatrzymania grupy procesów zadania ${targetExecutionId}.`
      : launchFailed
        ? "Nie udało się uruchomić interpretera Pythona."
        : `Skrypt ${scriptRelPath} zakończył się błędem (kod wyjścia ${String(exitCode)}).`);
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

    const nativeSolver = Boolean(remote) || assignment.evidence_tier === "runtime_solver";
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
      verdict: remoteMismatch || launchFailed || !targetConfirmedStopped ? "infra_error" : undefined,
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
  const microLab = microLabConfig({ ...process.env, FULLMAGVALID_NODE_ID: options.nodeId ?? process.env.FULLMAGVALID_NODE_ID });
  if (microLab && options.environmentIds?.some(id => !["env-fullmag-solver", "env-fullmag-solver-gpu"].includes(id))) {
    throw new Error("MicroLab supports only Fullmag solver environments");
  }
  const adapter =
    options.adapter ??
    new ProcessSolverTargetAdapter({
      microLab,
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
    capabilities: microLab ? ["microlab", "python3", "cpu", "gpu"] : options.capabilities ?? defaultCapabilities,
    environmentIds: options.environmentIds ?? (microLab ? ["env-fullmag-solver", "env-fullmag-solver-gpu"] : undefined),
    gpuDevices: microLab ? undefined : options.gpuDevices,
    detectGpuDevices:
      !microLab && options.gpuDevices === undefined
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
