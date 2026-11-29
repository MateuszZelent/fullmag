import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import {
  createTrajectoryPostprocessingClient,
  type TrajectoryPipelineSpec,
  type TrajectoryPostprocessResult,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import type {
  DerivedDataset,
  FolderBatchAnalysisSource,
  FolderBatchCompletedMember,
  FolderBatchMemberFailure,
  FolderBatchOverlayBundlePayload,
  FolderBatchOverlaySeries,
  FolderBatchProgress,
  FolderBatchRunOptions,
  FolderBatchRunResult,
  FolderBatchSweepMapPayload,
} from "./analysisContextTypes";
import {
  derivedDatasetRegistry,
  type DerivedDatasetRegistry,
} from "./derivedDatasetRegistry";

export const DEFAULT_FOLDER_BATCH_CONCURRENCY = 3;

export interface RunFolderBatchRecipeOptions extends FolderBatchRunOptions {
  /** Target DerivedDatasetRegistry (defaults to singleton `derivedDatasetRegistry`). */
  readonly registry?: DerivedDatasetRegistry;
}

export type FolderBatchRecipeSpec = Omit<TrajectoryPipelineSpec, "path"> & {
  readonly path?: string;
};

function basenameOf(filePath: string): string {
  const trimmed = filePath.replace(/[\\/]+$/, "");
  const idx = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  return idx >= 0 ? trimmed.slice(idx + 1) : trimmed;
}

function deterministicBatchCacheKey(input: string): string {
  let h1 = 0x811c9dc5;
  let h2 = 0x9e3779b9;
  let h3 = 0x517cc1b7;
  let h4 = 0x27d4eb2d;
  for (let i = 0; i < input.length; i++) {
    const ch = input.charCodeAt(i);
    h1 = Math.imul(h1 ^ ch, 0x01000193) >>> 0;
    h2 = Math.imul(h2 ^ ch, 0x85ebca6b) >>> 0;
    h3 = Math.imul(h3 ^ ch, 0xc2b2ae35) >>> 0;
    h4 = Math.imul(h4 ^ (ch + i), 0x1b873593) >>> 0;
  }
  return [h1, h2, h3, h4].map((v) => v.toString(16).padStart(8, "0")).join("");
}

function isAbortLikeError(error: unknown, signal?: AbortSignal): boolean {
  if (signal?.aborted) return true;
  if (!error || typeof error !== "object") return false;
  const name = (error as { name?: unknown }).name;
  return name === "AbortError";
}

function formatMemberError(error: unknown): { message: string; status?: number } {
  if (error instanceof ControlRoomApiError) {
    return { message: error.message, status: error.status };
  }
  if (error instanceof Error) {
    return { message: error.message || error.name };
  }
  return { message: String(error) };
}

function interpolateRowOntoAxis(
  srcFreqs: readonly number[],
  srcValues: readonly number[],
  targetFreqs: readonly number[],
): Float64Array {
  const out = new Float64Array(targetFreqs.length);
  const nSrc = Math.min(srcFreqs.length, srcValues.length);
  if (nSrc === 0 || targetFreqs.length === 0) return out;
  if (
    nSrc === targetFreqs.length &&
    srcFreqs[0] === targetFreqs[0] &&
    srcFreqs[nSrc - 1] === targetFreqs[targetFreqs.length - 1]
  ) {
    for (let i = 0; i < nSrc; i++) {
      out[i] = srcValues[i] ?? 0;
    }
    return out;
  }

  let cursor = 0;
  for (let i = 0; i < targetFreqs.length; i++) {
    const f = targetFreqs[i]!;
    if (f <= srcFreqs[0]!) {
      out[i] = srcValues[0] ?? 0;
      continue;
    }
    if (f >= srcFreqs[nSrc - 1]!) {
      out[i] = srcValues[nSrc - 1] ?? 0;
      continue;
    }
    while (cursor + 1 < nSrc - 1 && srcFreqs[cursor + 1]! < f) {
      cursor++;
    }
    const f0 = srcFreqs[cursor]!;
    const f1 = srcFreqs[cursor + 1]!;
    const span = f1 - f0;
    const t = span > 0 ? (f - f0) / span : 0;
    const v0 = srcValues[cursor] ?? 0;
    const v1 = srcValues[cursor + 1] ?? 0;
    out[i] = v0 + t * (v1 - v0);
  }
  return out;
}

function assembleSweepMap(
  completedRows: readonly FolderBatchCompletedMember[],
  sweepParamName: string,
  sweepParamUnit: string,
): FolderBatchSweepMapPayload {
  const refFreqs = completedRows[0]?.result.frequencies_hz ?? [];
  const nRows = completedRows.length;
  const nCols = refFreqs.length;
  const values = new Float64Array(nRows * nCols);
  const paramValues: Array<number | string> = [];
  const memberPaths: string[] = [];
  const peakFrequenciesHz: Array<number | null> = [];

  for (let r = 0; r < nRows; r++) {
    const row = completedRows[r]!;
    memberPaths.push(row.path);
    paramValues.push(row.paramValue ?? r);
    peakFrequenciesHz.push(row.result.peaks[0]?.frequency_hz ?? null);
    const interpolated = interpolateRowOntoAxis(
      row.result.frequencies_hz,
      row.result.psd,
      refFreqs,
    );
    values.set(interpolated, r * nCols);
  }

  return {
    kind: "folder_sweep_map",
    sweepParamName,
    sweepParamUnit,
    paramValues,
    memberPaths,
    frequenciesHz: [...refFreqs],
    values,
    shape: [nRows, nCols],
    peakFrequenciesHz,
  };
}

function assembleOverlayBundle(
  completedRows: readonly FolderBatchCompletedMember[],
  sweepParamName: string,
  sweepParamUnit: string,
): FolderBatchOverlayBundlePayload {
  const series: FolderBatchOverlaySeries[] = completedRows.map((row) => ({
    path: row.path,
    label:
      row.paramValue != null
        ? `${sweepParamName} = ${row.paramValue}${sweepParamUnit ? ` ${sweepParamUnit}` : ""}`
        : row.name,
    paramValue: row.paramValue ?? null,
    frequenciesHz: [...row.result.frequencies_hz],
    psd: [...row.result.psd],
    chiReal: [...row.result.chi_real],
    chiImag: [...row.result.chi_imag],
    cached: row.result.cached,
    cacheKey: row.result.cache_key,
  }));

  return {
    kind: "folder_overlay_bundle",
    sweepParamName,
    sweepParamUnit,
    series,
  };
}

export function generateFolderBatchPythonScript(
  source: FolderBatchAnalysisSource,
  spec: FolderBatchRecipeSpec,
  aggregationMode: FolderBatchRunOptions["aggregationMode"],
): string {
  const roiLine = spec.roi_box
    ? `ROI_BOX = (${Math.floor(spec.roi_box[0])}, ${Math.floor(spec.roi_box[1])}, ${Math.floor(spec.roi_box[2])}, ${Math.floor(spec.roi_box[3])})`
    : `ROI_BOX = None`;

  return [
    `# Fullmag Control Room — Reproducible Folder Batch Postprocessing (${aggregationMode})`,
    `import pathlib`,
    `import numpy as np`,
    `from scipy.signal import windows`,
    `import zarr`,
    ``,
    `ROOT = pathlib.Path(${JSON.stringify(source.rootPath)})`,
    `MEMBERS = ${JSON.stringify(source.memberPaths, null, 2)}`,
    `SWEEP_PARAM = ${JSON.stringify(source.sweepParameter?.name ?? "index")}`,
    `SWEEP_UNIT = ${JSON.stringify(source.sweepParameter?.unit ?? "")}`,
    `OPERATION = ${JSON.stringify(spec.operation)}`,
    `COMPONENT = ${JSON.stringify(spec.component)}`,
    `BASELINE = ${JSON.stringify(spec.baseline)}`,
    `WINDOW = ${JSON.stringify(spec.window)}`,
    `ZERO_PAD_FACTOR = ${spec.zero_pad_factor}`,
    roiLine,
    ``,
    `spectra = []`,
    `for member_path in MEMBERS:`,
    `    root = zarr.open(member_path, mode="r")`,
    `    arr = root[${JSON.stringify(spec.array_name ?? "m_t")}]`,
    `    slab = np.asarray(arr[:, ROI_BOX[0]:ROI_BOX[1], ROI_BOX[2]:ROI_BOX[3], ...]) if ROI_BOX else np.asarray(arr)`,
    `    comp_idx = {"mx": 0, "my": 1, "mz": 2}.get(COMPONENT, 2)`,
    `    trace = slab[..., comp_idx].reshape(slab.shape[0], -1).mean(axis=1)`,
    `    if BASELINE == "mean": trace = trace - trace.mean()`,
    `    elif BASELINE == "initial": trace = trace - trace[0]`,
    `    w = windows.hann(len(trace)) if WINDOW == "hann" else np.ones(len(trace))`,
    `    n_fft = int(2 ** np.ceil(np.log2(len(trace) * ZERO_PAD_FACTOR)))`,
    `    psd = np.abs(np.fft.rfft(trace * w, n=n_fft) * (2.0 / len(trace))) ** 2`,
    `    spectra.append(psd)`,
    `sweep_matrix = np.vstack(spectra) if spectra else np.empty((0, 0))`,
  ].join("\n");
}

/**
 * Bounded-concurrency (`concurrency = 3` default) Folder Batch Recipe Runner.
 *
 * - Runs `POST /v2/analysis/postprocessing/trajectories/run` (sessionless) across every
 *   member path in `source.memberPaths` with shared `AbortController`.
 * - Exploits server-side SHA-256 caching (`result.cached === true`) for instant resume.
 * - Survives per-file corruption/failures without losing completed sweep rows.
 * - Assembles dual `folder_sweep_map` `P(param, f)` & `folder_overlay_bundle` payloads
 *   and registers the resulting `DerivedDataset` in `DerivedDatasetRegistry`.
 */
export async function runFolderBatchRecipe(
  source: FolderBatchAnalysisSource,
  spec: FolderBatchRecipeSpec,
  options: RunFolderBatchRecipeOptions,
): Promise<FolderBatchRunResult> {
  const memberPaths = source.memberPaths;
  const total = memberPaths.length;
  const concurrency = Math.max(
    1,
    Math.min(8, Math.floor(options.concurrency ?? DEFAULT_FOLDER_BATCH_CONCURRENCY)),
  );
  const client =
    options.client ??
    createTrajectoryPostprocessingClient({
      sessionless: true,
      ...options.clientOptions,
    });
  const registry = options.registry ?? derivedDatasetRegistry;
  const sweepParamName = options.sweepParamName ?? source.sweepParameter?.name ?? "index";
  const sweepParamUnit = options.sweepParamUnit ?? source.sweepParameter?.unit ?? "";

  const controller = new AbortController();
  const externalSignal = options.signal;
  const onExternalAbort = () => {
    controller.abort(externalSignal?.reason);
  };
  if (externalSignal) {
    if (externalSignal.aborted) {
      controller.abort(externalSignal.reason);
    } else {
      externalSignal.addEventListener("abort", onExternalAbort, { once: true });
    }
  }

  const completedRows: FolderBatchCompletedMember[] = [];
  const failures: FolderBatchMemberFailure[] = [];
  const activeSet = new Set<string>();
  let cachedHits = 0;
  let cancelled = controller.signal.aborted;
  let nextIndex = 0;

  const emitProgress = () => {
    options.onProgress?.({
      total,
      completed: completedRows.length,
      failed: failures.length,
      cachedHits,
      activePaths: Array.from(activeSet),
      cancelled,
    });
  };

  emitProgress();

  async function worker(): Promise<void> {
    while (true) {
      if (controller.signal.aborted) {
        cancelled = true;
        return;
      }
      const index = nextIndex;
      if (index >= total) return;
      nextIndex++;

      const memberPath = memberPaths[index]!;
      const name = basenameOf(memberPath);
      const paramValue = source.sweepParameter?.values[index] ?? null;

      activeSet.add(memberPath);
      emitProgress();

      const memberSpec: TrajectoryPipelineSpec = {
        ...spec,
        path: memberPath,
      };

      try {
        const result: TrajectoryPostprocessResult = await client.runTrajectoryPipeline(
          memberSpec,
          { signal: controller.signal },
        );
        if (controller.signal.aborted) {
          cancelled = true;
          return;
        }
        if (result.cached) {
          cachedHits++;
        }
        completedRows.push({
          index,
          path: memberPath,
          name,
          paramValue,
          result,
        });
      } catch (error) {
        if (isAbortLikeError(error, controller.signal)) {
          cancelled = true;
          return;
        }
        const formatted = formatMemberError(error);
        failures.push({
          path: memberPath,
          name,
          paramValue,
          error: formatted.message,
          ...(formatted.status !== undefined ? { status: formatted.status } : {}),
        });
      } finally {
        activeSet.delete(memberPath);
        emitProgress();
      }
    }
  }

  try {
    if (!controller.signal.aborted && total > 0) {
      const workerCount = Math.min(concurrency, total);
      const workers: Promise<void>[] = [];
      for (let w = 0; w < workerCount; w++) {
        workers.push(worker());
      }
      await Promise.all(workers);
    }
  } finally {
    if (externalSignal) {
      externalSignal.removeEventListener("abort", onExternalAbort);
    }
  }

  // Restore deterministic member ordering regardless of parallel completion timing
  completedRows.sort((a, b) => a.index - b.index);

  const sweepMap = assembleSweepMap(completedRows, sweepParamName, sweepParamUnit);
  const overlayBundle = assembleOverlayBundle(completedRows, sweepParamName, sweepParamUnit);
  const datasetKind =
    options.aggregationMode === "sweep-map"
      ? "folder_sweep_map"
      : "folder_overlay_bundle";
  const primaryPayload =
    options.aggregationMode === "sweep-map" ? sweepMap : overlayBundle;

  const cacheKey = deterministicBatchCacheKey(
    JSON.stringify({
      rootPath: source.rootPath,
      aggregationMode: options.aggregationMode,
      spec,
      memberKeys: completedRows.map((row) => [row.path, row.result.cache_key]),
    }),
  );

  const canonicalSpec: TrajectoryPipelineSpec = {
    ...spec,
    path: memberPaths[0] ?? source.rootPath,
  };

  const derivedDataset: DerivedDataset = registry.register({
    cacheKey,
    label:
      options.label ??
      `${source.label} · ${options.aggregationMode === "sweep-map" ? `P(${sweepParamName}, f)` : "Overlay"} (${completedRows.length}/${total})`,
    parentSourceId: source.id,
    parentSourceKind: source.kind,
    datasetKind,
    recipe: {
      kind: "folder-batch",
      spec: canonicalSpec,
      aggregationMode: options.aggregationMode,
      sweepParamName,
      sweepParamUnit,
      memberCount: completedRows.length,
    },
    hasSpatialModeSlice: completedRows.some((r) => Boolean(r.result.mode_slice_2d)),
    payload: primaryPayload,
  });

  if (spec.persist_to_results && options.persistence) {
    await options.persistence.saveRecord(source, {
      recordId: `recipe:${cacheKey}`,
      kind: "postprocess-recipe",
      sourceId: source.id,
      moduleId: "analysis.postprocess",
      label: derivedDataset.label,
      schemaVersion: "analysis.postprocess.folder_batch.v1",
      payload: {
        aggregationMode: options.aggregationMode,
        spec: canonicalSpec,
        sweepParamName,
        sweepParamUnit,
        completedCount: completedRows.length,
        failedCount: failures.length,
        derivedDatasetId: derivedDataset.id,
      },
      updatedAtIso: new Date().toISOString(),
    });
  }

  return {
    derivedDataset,
    sweepMap,
    overlayBundle,
    completedRows,
    failures,
    cachedHits,
    total,
    cancelled,
    batchPythonScript: generateFolderBatchPythonScript(
      source,
      spec,
      options.aggregationMode,
    ),
  };
}
