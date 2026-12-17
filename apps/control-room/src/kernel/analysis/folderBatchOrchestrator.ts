import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import {
  createTrajectoryPostprocessingClient,
  ZARR_PYTHON_TIME_AXIS,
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
  FolderBatchRunOptions,
  FolderBatchRunResult,
  FolderBatchSweepMapPayload,
} from "./analysisContextTypes";
import {
  compatibleModulesForDatasetKind,
  derivedDatasetRegistry,
  type DerivedDatasetRegistry,
} from "./derivedDatasetRegistry";

export const DEFAULT_FOLDER_BATCH_CONCURRENCY = 3;

export interface RunFolderBatchRecipeOptions extends FolderBatchRunOptions {
  /** Target DerivedDatasetRegistry (defaults to singleton `derivedDatasetRegistry`). */
  readonly registry?: DerivedDatasetRegistry;
  /** Optional workspace/backend owner key isolating derived datasets across workspaces. */
  readonly ownerKey?: string;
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
  out.fill(Number.NaN);
  const nSrc = Math.min(srcFreqs.length, srcValues.length);
  if (nSrc === 0 || targetFreqs.length === 0) return out;
  if (nSrc === targetFreqs.length) {
    let exactMatch = true;
    for (let i = 0; i < nSrc; i++) {
      const sf = srcFreqs[i]!;
      const tf = targetFreqs[i]!;
      if (Math.abs(sf - tf) > 1e-12 * Math.max(1, Math.abs(sf), Math.abs(tf))) {
        exactMatch = false;
        break;
      }
    }
    if (exactMatch) {
      for (let i = 0; i < nSrc; i++) {
        out[i] = srcValues[i] ?? Number.NaN;
      }
      return out;
    }
  }

  const fMin = srcFreqs[0]!;
  const fMax = srcFreqs[nSrc - 1]!;
  const epsMin = 1e-12 * Math.max(1, Math.abs(fMin));
  const epsMax = 1e-12 * Math.max(1, Math.abs(fMax));
  let cursor = 0;
  for (let i = 0; i < targetFreqs.length; i++) {
    const f = targetFreqs[i]!;
    if (!Number.isFinite(f) || f < fMin - epsMin || f > fMax + epsMax) {
      out[i] = Number.NaN;
      continue;
    }
    if (nSrc === 1) {
      out[i] = srcValues[0] ?? Number.NaN;
      continue;
    }
    if (f <= fMin) {
      out[i] = srcValues[0] ?? Number.NaN;
      continue;
    }
    if (f >= fMax) {
      out[i] = srcValues[nSrc - 1] ?? Number.NaN;
      continue;
    }
    while (cursor + 1 < nSrc - 1 && srcFreqs[cursor + 1]! < f) {
      cursor++;
    }
    const f0 = srcFreqs[cursor]!;
    const f1 = srcFreqs[cursor + 1]!;
    const span = f1 - f0;
    const t = span > 0 ? (f - f0) / span : 0;
    const v0 = srcValues[cursor] ?? Number.NaN;
    const v1 = srcValues[cursor + 1] ?? Number.NaN;
    out[i] = v0 + t * (v1 - v0);
  }
  return out;
}

function assembleSweepMap(
  completedRows: readonly FolderBatchCompletedMember[],
  sweepParamName: string,
  sweepParamUnit: string,
): FolderBatchSweepMapPayload {
  let refFreqs: readonly number[] = [];
  let bestMaxF = -Infinity;
  for (const row of completedRows) {
    const freqs = row.result.frequencies_hz;
    if (freqs.length === 0) continue;
    const rowMaxF = freqs[freqs.length - 1] ?? -Infinity;
    if (
      refFreqs.length === 0 ||
      rowMaxF > bestMaxF ||
      (rowMaxF === bestMaxF && freqs.length > refFreqs.length)
    ) {
      refFreqs = freqs;
      bestMaxF = rowMaxF;
    }
  }
  const nRows = completedRows.length;
  const nCols = refFreqs.length;
  const values = new Float64Array(nRows * nCols);
  values.fill(Number.NaN);
  const paramValues: Array<number | string> = [];
  const memberPaths: string[] = [];
  const peakFrequenciesHz: Array<number | null> = [];
  const supportBoundsHz: Array<readonly [number, number]> = [];
  let hasSynthetic = false;

  for (let r = 0; r < nRows; r++) {
    const row = completedRows[r]!;
    if (row.result.synthetic_fallback === true) {
      hasSynthetic = true;
    }
    memberPaths.push(row.path);
    paramValues.push(row.paramValue ?? r);
    peakFrequenciesHz.push(row.result.peaks[0]?.frequency_hz ?? null);
    const rf = row.result.frequencies_hz;
    supportBoundsHz.push(
      rf.length > 0 ? [rf[0]!, rf[rf.length - 1]!] : [Number.NaN, Number.NaN],
    );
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
    supportBoundsHz,
    ...(hasSynthetic ? { isSynthetic: true } : {}),
  };
}

function assembleOverlayBundle(
  completedRows: readonly FolderBatchCompletedMember[],
  sweepParamName: string,
  sweepParamUnit: string,
): FolderBatchOverlayBundlePayload {
  let hasSynthetic = false;
  const series: FolderBatchOverlaySeries[] = completedRows.map((row) => {
    const isSynthetic = row.result.synthetic_fallback === true;
    if (isSynthetic) hasSynthetic = true;
    return {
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
      ...(isSynthetic ? { isSynthetic: true } : {}),
    };
  });

  return {
    kind: "folder_overlay_bundle",
    sweepParamName,
    sweepParamUnit,
    series,
    ...(hasSynthetic ? { isSynthetic: true } : {}),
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
  const hasHdf5 = source.memberPaths.some(
    (p) => p.toLowerCase().endsWith(".h5") || p.toLowerCase().endsWith(".hdf5"),
  );
  const hasZarr = source.memberPaths.some(
    (p) => !p.toLowerCase().endsWith(".h5") && !p.toLowerCase().endsWith(".hdf5"),
  );
  const margin = spec.absorber_margin_cells ?? 8;
  const nperseg = spec.stft_window_samples ?? 64;
  const hop = spec.stft_hop_samples ?? Math.max(1, nperseg >> 2);
  const noverlap = Math.max(0, nperseg - hop);

  return [
    `# Fullmag Control Room — Reproducible Folder Batch Postprocessing (${aggregationMode})`,
    `import pathlib`,
    `import numpy as np`,
    `from scipy.signal import stft, windows`,
    ...(hasZarr ? [`import json\nfrom pathlib import Path\nimport zarr`, ZARR_PYTHON_TIME_AXIS] : []),
    ...(hasHdf5 ? [`import h5py`] : []),
    ``,
    `ROOT = pathlib.Path(${JSON.stringify(source.rootPath)})`,
    `MEMBERS = ${JSON.stringify(source.memberPaths, null, 2)}`,
    `SWEEP_PARAM = ${JSON.stringify(source.sweepParameter?.name ?? "index")}`,
    `SWEEP_UNIT = ${JSON.stringify(source.sweepParameter?.unit ?? "")}`,
    `ARRAY_NAME = ${spec.array_name ? JSON.stringify(spec.array_name) : "None"}`,
    `OPERATION = ${JSON.stringify(spec.operation)}`,
    `COMPONENT = ${JSON.stringify(spec.component)}`,
    `BASELINE = ${JSON.stringify(spec.baseline)}`,
    `WINDOW = ${JSON.stringify(spec.window)}`,
    `ZERO_PAD_FACTOR = ${spec.zero_pad_factor}`,
    `ROI_CROP_ABSORBER = ${spec.roi_crop_absorber ? "True" : "False"}`,
    `ABSORBER_MARGIN = ${margin}`,
    `T_START_S = ${spec.t_start_s != null ? spec.t_start_s.toExponential(6) : "None"}`,
    `T_END_S = ${spec.t_end_s != null ? spec.t_end_s.toExponential(6) : "None"}`,
    roiLine,
    ``,
    `def _make_window(kind, n):`,
    `    if kind == "rect": return windows.boxcar(n)`,
    `    if kind == "blackman_harris": return windows.blackmanharris(n, sym=True)`,
    `    if kind == "kaiser": return windows.kaiser(n, beta=6.0, sym=True)`,
    `    return windows.hann(n, sym=True)`,
    ``,
    `def _load_member(member_path):`,
    `    low = member_path.lower()`,
    `    if low.endswith(".h5") or low.endswith(".hdf5"):`,
    `        import h5py as _h5`,
    `        with _h5.File(member_path, "r") as f:`,
    `            key = ARRAY_NAME if ARRAY_NAME in f else ("/fields/m_t" if "/fields/m_t" in f else "m_t")`,
    `            arr = np.asarray(f[key], dtype=np.float64)`,
    `            dt_attr = float(f[key].attrs.get("dt_s", f.attrs.get("dt_s", 2.0e-12)))`,
    `            t_all = np.asarray(f["time_s"], dtype=np.float64) if "time_s" in f else np.arange(arr.shape[0], dtype=np.float64) * dt_attr`,
    `            cell = np.asarray(f[key].attrs.get("cell_size_m", f.attrs.get("cell_size_m", [4e-9, 4e-9, 4e-9])), dtype=np.float64)`,
    `            return arr, t_all, cell`,
    `    root = _open_zarr(member_path)`,
    `    array_name, arr_ds = _select_zarr_array(root, ARRAY_NAME)`,
    `    arr = np.asarray(arr_ds, dtype=np.float64)`,
    `    t_all = _zarr_time_axis(root, arr_ds, array_name, member_path)`,
    `    if arr.ndim == 2 and array_name.endswith("/fields/m") and arr.shape[1] % 3 == 0:`,
    `        fem = _stage_field_is_component_major(root, arr_ds, array_name)`,
    `        arr = arr.reshape(arr.shape[0], 3, -1).transpose(0, 2, 1) if fem else arr.reshape(arr.shape[0], -1, 3)`,
    `    cell = np.asarray(arr_ds.attrs.get("cell_size_m", root.attrs.get("cell_size_m", [4e-9, 4e-9, 4e-9])), dtype=np.float64)`,
    `    return arr, t_all, cell`,
    ``,
    `def _extract_component(slab):`,
    `    if COMPONENT == "mx": return slab[..., 0]`,
    `    if COMPONENT == "my": return slab[..., 1]`,
    `    if COMPONENT == "transverse":`,
    `        m0 = slab[0].mean(axis=tuple(range(slab[0].ndim - 1)))`,
    `        m0_norm = float(np.linalg.norm(m0))`,
    `        m0 = m0 / m0_norm if m0_norm > 1e-12 else np.array([0.0, 0.0, 1.0])`,
    `        ref = np.array([0.0, 0.0, 1.0]) if abs(m0[2]) < 0.9 else np.array([1.0, 0.0, 0.0])`,
    `        e1 = np.cross(ref, m0); e1 /= max(float(np.linalg.norm(e1)), 1e-15)`,
    `        e2 = np.cross(m0, e1); e2 /= max(float(np.linalg.norm(e2)), 1e-15)`,
    `        return np.tensordot(slab, e1, axes=([-1], [0])) + 1j * np.tensordot(slab, e2, axes=([-1], [0]))`,
    `    return slab[..., 2]`,
    ``,
    `results = []`,
    `spectra = []`,
    `freqs_list = []`,
    `for member_path in MEMBERS:`,
    `    arr, t_all, cell_size_m = _load_member(member_path)`,
    `    i0 = int(np.searchsorted(t_all, T_START_S)) if T_START_S is not None else 0`,
    `    i1 = int(np.searchsorted(t_all, T_END_S, side="right")) if T_END_S is not None else len(t_all)`,
    `    t_win = t_all[i0:i1]`,
    `    dts = np.diff(t_win)`,
    `    if len(dts) == 0 or not np.all(np.isfinite(dts)) or np.any(dts <= 0.0):`,
    `        raise ValueError(f"{member_path}: time_s axis must be strictly increasing and finite")`,
    `    dt_s = float(np.mean(dts))`,
    `    if OPERATION != "core_tracking" and float(np.max(np.abs(dts - dt_s))) > dt_s * 1e-3:`,
    `        raise ValueError(f"{member_path}: non-uniform time_s axis requires resampling before FFT")`,
    `    slab = arr[i0:i1]`,
    `    if ROI_BOX is not None and slab.ndim >= 4:`,
    `        slab = slab[:, ROI_BOX[0]:ROI_BOX[1], ROI_BOX[2]:ROI_BOX[3], ...]`,
    `    elif ROI_CROP_ABSORBER and slab.ndim >= 4:`,
    `        m = min(ABSORBER_MARGIN, max(0, min(slab.shape[1], slab.shape[2]) // 4))`,
    `        if m > 0: slab = slab[:, m:-m, m:-m, ...]`,
    `    nt = slab.shape[0]`,
    `    n_fft = nt * ZERO_PAD_FACTOR`,
    `    w = _make_window(WINDOW, nt)`,
    `    w_sum = max(float(np.sum(w)), 1e-30)`,
    `    w_sq = max(float(np.sum(w ** 2)), 1e-30)`,
    `    sig = _extract_component(slab)`,
    `    if BASELINE == "mean": dm = sig - np.mean(sig, axis=0, keepdims=True)`,
    `    elif BASELINE == "initial": dm = sig - sig[0:1]`,
    `    else: dm = sig`,
    `    is_complex = (COMPONENT == "transverse")`,
    `    n_freq = n_fft // 2 + 1`,
    `    freqs_hz = np.arange(n_freq, dtype=np.float64) / (n_fft * dt_s)`,
    `    if OPERATION == "temporal_fft":`,
    `        trace = dm.reshape(nt, -1).mean(axis=1)`,
    `        if is_complex:`,
    `            spec_c = np.fft.fft(trace * w, n=n_fft)`,
    `            p_sq = np.abs(spec_c[:n_freq]) ** 2`,
    `            interior_end = n_freq - 1 if (n_fft % 2 == 0) else n_freq`,
    `            p_sq[1:interior_end] += np.abs(spec_c[n_fft - np.arange(1, interior_end)]) ** 2`,
    `            psd = dt_s * p_sq / w_sq`,
    `            amplitude = np.sqrt(p_sq) / w_sum`,
    `        else:`,
    `            spec_c = np.fft.rfft(trace * w, n=n_fft)`,
    `            one_sided = np.full(n_freq, 2.0); one_sided[0] = 1.0`,
    `            if n_fft % 2 == 0: one_sided[-1] = 1.0`,
    `            psd = one_sided * dt_s * (np.abs(spec_c) ** 2) / w_sq`,
    `            amplitude = one_sided * np.abs(spec_c) / w_sum`,
    `        spectra.append(psd)`,
    `        freqs_list.append(freqs_hz)`,
    `        results.append({"path": member_path, "freqs_hz": freqs_hz, "psd": psd, "amplitude": amplitude, "power": psd / (n_fft * dt_s)})`,
    `    elif OPERATION == "dispersion_1d":`,
    `        profile_tx = dm.mean(axis=tuple(range(2, dm.ndim))) if dm.ndim > 2 else dm`,
    `        n_k = profile_tx.shape[1]`,
    `        k_rad_per_m = np.fft.fftshift(2.0 * np.pi * np.fft.fftfreq(n_k, d=float(cell_size_m[0])))`,
    `        if is_complex:`,
    `            spec_t = np.fft.fft(profile_tx * w[:, None], n=n_fft, axis=0)`,
    `            spec_kf = np.fft.fftshift(np.fft.ifft(spec_t, axis=1) * n_k, axes=1)`,
    `            skf = dt_s * (np.abs(spec_kf[:n_freq]) ** 2) / max(n_k * n_k * w_sq, 1e-30)`,
    `            interior_end = n_freq - 1 if (n_fft % 2 == 0) else n_freq`,
    `            spec_neg = np.fft.fftshift(np.fft.fft(spec_t[n_fft - np.arange(1, interior_end)], axis=1), axes=1)`,
    `            skf[1:interior_end] += dt_s * (np.abs(spec_neg) ** 2) / max(n_k * n_k * w_sq, 1e-30)`,
    `        else:`,
    `            spec_t = np.fft.rfft(profile_tx * w[:, None], n=n_fft, axis=0)`,
    `            spec_kf = np.fft.fftshift(np.fft.ifft(spec_t, axis=1) * n_k, axes=1)`,
    `            one_sided = np.full((n_freq, 1), 2.0); one_sided[0, 0] = 1.0`,
    `            if n_fft % 2 == 0: one_sided[-1, 0] = 1.0`,
    `            skf = one_sided * dt_s * (np.abs(spec_kf) ** 2) / max(n_k * n_k * w_sq, 1e-30)`,
    `        psd = skf.mean(axis=1)`,
    `        spectra.append(psd); freqs_list.append(freqs_hz)`,
    `        results.append({"path": member_path, "freqs_hz": freqs_hz, "k_rad_per_m": k_rad_per_m, "skf": skf, "psd": psd})`,
    `    elif OPERATION == "dispersion_3d":`,
    `        plane_txy = dm.mean(axis=3) if dm.ndim > 3 else dm`,
    `        nkx, nky = plane_txy.shape[1], plane_txy.shape[2]`,
    `        spec_t = np.fft.fft(plane_txy * w[:, None, None], n=n_fft, axis=0) if is_complex else np.fft.rfft(plane_txy * w[:, None, None], n=n_fft, axis=0)`,
    `        spec_kkf = np.fft.fftshift(np.fft.ifftn(spec_t[:n_freq], axes=(1, 2)) * (nkx * nky), axes=(1, 2))`,
    `        one_sided = np.full((n_freq, 1, 1), 1.0 if is_complex else 2.0); one_sided[0, 0, 0] = 1.0`,
    `        if not is_complex and n_fft % 2 == 0: one_sided[-1, 0, 0] = 1.0`,
    `        sk2f = one_sided * dt_s * (np.abs(spec_kkf) ** 2) / max((nkx * nky) ** 2 * w_sq, 1e-30)`,
    `        psd = sk2f.mean(axis=(1, 2))`,
    `        spectra.append(psd); freqs_list.append(freqs_hz)`,
    `        results.append({"path": member_path, "freqs_hz": freqs_hz, "sk2f": sk2f, "psd": psd})`,
    `    elif OPERATION == "stft":`,
    `        trace = dm.reshape(nt, -1).mean(axis=1)`,
    `        seg_len = min(${nperseg}, nt)`,
    `        seg_overlap = min(${noverlap}, max(0, seg_len - 1))`,
    `        seg_fft = seg_len * ZERO_PAD_FACTOR`,
    `        win_arg = "boxcar" if WINDOW == "rect" else ("blackmanharris" if WINDOW == "blackman_harris" else (("kaiser", 6.0) if WINDOW == "kaiser" else "hann"))`,
    `        f_stft, t_stft, Zxx = stft(trace, fs=1.0/dt_s, window=win_arg, nperseg=seg_len, noverlap=seg_overlap, nfft=seg_fft, detrend=False, boundary=None, padded=False, scaling="psd", return_onesided=not is_complex)`,
    `        if is_complex:`,
    `            nf_s = seg_fft // 2 + 1`,
    `            f_out = np.arange(nf_s, dtype=np.float64) / (seg_fft * dt_s)`,
    `            stft_psd = np.abs(Zxx[:nf_s]) ** 2`,
    `            ie = nf_s - 1 if (seg_fft % 2 == 0) else nf_s`,
    `            stft_psd[1:ie] += np.abs(Zxx[seg_fft - np.arange(1, ie)]) ** 2`,
    `        else:`,
    `            f_out = f_stft`,
    `            os_s = np.full((len(f_out), 1), 2.0); os_s[0, 0] = 1.0`,
    `            if seg_fft % 2 == 0: os_s[-1, 0] = 1.0`,
    `            stft_psd = os_s * (np.abs(Zxx) ** 2)`,
    `        psd = stft_psd.mean(axis=1)`,
    `        spectra.append(psd); freqs_list.append(f_out)`,
    `        results.append({"path": member_path, "freqs_hz": f_out, "stft_times_s": t_stft, "stft_power": stft_psd, "psd": psd})`,
    `    else:`,
    `        m_plane = slab[:, :, :, slab.shape[3] // 2, :] if slab.ndim == 5 else slab`,
    `        def _q(m):`,
    `            def tri(a, b, c):`,
    `                num = np.einsum("...i,...i->...", a, np.cross(b, c))`,
    `                den = 1.0 + np.einsum("...i,...i->...", a, b) + np.einsum("...i,...i->...", b, c) + np.einsum("...i,...i->...", c, a)`,
    `                return 2.0 * np.arctan2(num, den) / (4.0 * np.pi)`,
    `            return (tri(m[:-1, :-1], m[1:, :-1], m[1:, 1:]) + tri(m[:-1, :-1], m[1:, 1:], m[:-1, 1:])).sum()`,
    `        q_t = np.array([_q(frame) for frame in m_plane])`,
    `        results.append({"path": member_path, "t_s": t_win, "q_t": q_t})`,
    ``,
    `if spectra:`,
    `    ref_freqs = freqs_list[0]`,
    `    sweep_matrix = np.vstack([np.interp(ref_freqs, f, s, left=np.nan, right=np.nan) for f, s in zip(freqs_list, spectra)])`,
    `else:`,
    `    sweep_matrix = np.empty((0, 0))`,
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
        if (result.synthetic_fallback === true) {
          failures.push({
            path: memberPath,
            name,
            paramValue,
            error: "Synthetic preview fallback rejected for quantitative batch sweep.",
          });
          continue;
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

  const isSyntheticBatch = Boolean(primaryPayload.isSynthetic);
  const ownerKey = options.ownerKey;
  const hasExplicitOwner = Boolean(ownerKey && ownerKey !== "default");
  const scopedDerivedId = hasExplicitOwner ? `derived:${ownerKey}:${cacheKey}` : undefined;
  const scopedLeaseId = hasExplicitOwner ? `lease:${ownerKey}:${cacheKey}` : undefined;
  const derivedLabel =
    options.label ??
    `${source.label} · ${options.aggregationMode === "sweep-map" ? `P(${sweepParamName}, f)` : "Overlay"} (${completedRows.length}/${total})`;
  const derivedRecipe = {
    kind: "folder-batch" as const,
    spec: canonicalSpec,
    aggregationMode: options.aggregationMode,
    sweepParamName,
    sweepParamUnit,
    memberCount: completedRows.length,
  };
  const hasSpatialModeSlice = completedRows.some((r) => Boolean(r.result.mode_slice_2d));
  const compatibleModules =
    completedRows.length === 0 || isSyntheticBatch
      ? (["analysis.postprocess"] as const)
      : compatibleModulesForDatasetKind(datasetKind);

  const canCommitResult = options.shouldCommitResult ? options.shouldCommitResult() : true;
  if (!canCommitResult) {
    const uncommittedDataset: DerivedDataset = {
      id: scopedDerivedId ?? `derived:${cacheKey}`,
      ...(ownerKey ? { ownerKey } : {}),
      cacheKey,
      label: derivedLabel,
      parentSourceId: source.id,
      parentSourceKind: source.kind,
      datasetKind,
      compatibleModules: [...compatibleModules],
      recipe: derivedRecipe,
      hasSpatialModeSlice,
      ...(isSyntheticBatch ? { isSynthetic: true } : {}),
      createdAtIso: new Date().toISOString(),
      payloadLeaseId: scopedLeaseId ?? `lease:${cacheKey}`,
    };
    return {
      derivedDataset: uncommittedDataset,
      committed: false,
      sweepMap,
      overlayBundle,
      completedRows,
      failures,
      cachedHits,
      total,
      cancelled,
      batchPythonScript: generateFolderBatchPythonScript(
        source,
        canonicalSpec,
        options.aggregationMode,
      ),
    };
  }

  const derivedDataset: DerivedDataset = registry.register({
    ...(scopedDerivedId ? { id: scopedDerivedId } : {}),
    ...(scopedLeaseId ? { payloadLeaseId: scopedLeaseId } : {}),
    ...(ownerKey ? { ownerKey } : {}),
    cacheKey,
    label: derivedLabel,
    parentSourceId: source.id,
    parentSourceKind: source.kind,
    datasetKind,
    ...(completedRows.length === 0 || isSyntheticBatch
      ? { compatibleModules: ["analysis.postprocess"] as const }
      : {}),
    ...(isSyntheticBatch ? { isSynthetic: true } : {}),
    recipe: derivedRecipe,
    hasSpatialModeSlice,
    payload: primaryPayload,
  });

  if (
    !cancelled &&
    !controller.signal.aborted &&
    spec.persist_to_results &&
    options.persistence &&
    (options.shouldCommitResult ? options.shouldCommitResult() : true)
  ) {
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
    committed: true,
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
