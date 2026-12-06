import { describe, expect, it, vi } from "vitest";

import { API_INSTANCE_HEADER } from "@/kernel/api/apiInstancePin";
import { ControlRoomApi, ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import { resetBridgedDesktopOriginForTests } from "@/kernel/api/apiRuntimeTarget";
import {
  ANALYSIS_SESSIONLESS_PATHS,
  browseWorkspaceDirectory,
  createTrajectoryPostprocessingClient,
  evalWindowWeight,
  fetchRunScopedDatasets,
  fetchRunScopedHysteresis,
  fetchRunScopedMesh,
  fetchRunScopedVectorField,
  generateTrajectoryPythonScript,
  getAnalysisSidecar,
  inferTrajectoryFormat,
  nextPowerOfTwo,
  putAnalysisSidecar,
  radix2Fft,
  runLocalTrajectoryTransform,
  scanTrajectoryFolder,
  TRAJECTORY_POSTPROCESSING_PATHS,
  type AnalysisSidecarDocument,
  type TrajectoryApiTransport,
  type TrajectoryFolderScanResponse,
  type TrajectoryInspectResponse,
  type TrajectoryListResponse,
  type TrajectoryPipelineSpec,
  type TrajectoryPostprocessResult,
  type WorkspaceBrowseResponse,
} from "./trajectoryPostprocessingApi";

const BASE_SPEC: TrajectoryPipelineSpec = {
  path: "runs/run_014.zarr",
  array_name: "m_t",
  baseline: "mean",
  roi_crop_absorber: true,
  window: "hann",
  zero_pad_factor: 2,
  component: "mz",
  operation: "temporal_fft",
  persist_to_results: false,
};

describe("trajectoryPostprocessingApi", () => {
  it("derives canonical v2 trajectory postprocessing routes without hand-built literals", () => {
    expect(TRAJECTORY_POSTPROCESSING_PATHS.list).toBe(
      "/v2/sessions/current/analysis/postprocessing/trajectories/list",
    );
    expect(TRAJECTORY_POSTPROCESSING_PATHS.inspect).toBe(
      "/v2/sessions/current/analysis/postprocessing/trajectories/inspect",
    );
    expect(TRAJECTORY_POSTPROCESSING_PATHS.run).toBe(
      "/v2/sessions/current/analysis/postprocessing/trajectories/run",
    );
  });

  it("wraps list, inspect, and run endpoints via injected transport cleanly", async () => {
    const mockList: TrajectoryListResponse = {
      trajectories: [
        {
          path: "runs/run_014.zarr",
          name: "run_014.zarr",
          format: "zarr_v3",
          size_bytes: 1024,
          source: "session",
        },
      ],
    };
    const mockInspect: TrajectoryInspectResponse = {
      format: "zarr_v3",
      path: "runs/run_014.zarr",
      selected_array: "m_t",
      arrays: [
        {
          name: "m_t",
          shape: [256, 64, 64, 4, 3],
          chunks: [32, 32, 32, 4, 3],
          dtype: "float32",
          size_bytes: 1024,
        },
      ],
      dt_s: 2e-12,
      uniform_sampling: true,
      nyquist_hz: 250e9,
      k_max_rad_per_m: Math.PI / 4e-9,
      cell_size_m: [4e-9, 4e-9, 5e-9],
      time_s_preview: [0, 2e-12],
      mean_m_preview: [[1, 1], [0, 0.01], [0, 0.02]],
    };
    const mockRun: TrajectoryPostprocessResult = runLocalTrajectoryTransform(BASE_SPEC);

    const requestJson = vi.fn(async (path: string) => {
      if (path.endsWith("/list")) return mockList;
      if (path.endsWith("/inspect")) return mockInspect;
      return mockRun;
    });
    const transport: TrajectoryApiTransport = {
      requestJson: requestJson as TrajectoryApiTransport["requestJson"],
    };

    const client = createTrajectoryPostprocessingClient({ transport });
    const listRes = await client.listTrajectories();
    const inspectRes = await client.inspectTrajectory({ path: "runs/run_014.zarr" });
    const runRes = await client.runTrajectoryPipeline(BASE_SPEC);

    expect(listRes.trajectories).toHaveLength(1);
    expect(inspectRes.format).toBe("zarr_v3");
    expect(runRes.operation).toBe("temporal_fft");
    expect(requestJson).toHaveBeenNthCalledWith(1, TRAJECTORY_POSTPROCESSING_PATHS.list, {
      method: "GET",
      signal: undefined,
    });
    expect(requestJson).toHaveBeenNthCalledWith(2, TRAJECTORY_POSTPROCESSING_PATHS.inspect, {
      method: "POST",
      body: { path: "runs/run_014.zarr" },
      signal: undefined,
    });
    expect(requestJson).toHaveBeenNthCalledWith(3, TRAJECTORY_POSTPROCESSING_PATHS.run, {
      method: "POST",
      body: BASE_SPEC,
      signal: undefined,
    });
  });

  it("falls back seamlessly to local TS transform when fallbackToLocal is enabled and backend returns 404/501", async () => {
    const failingTransport: TrajectoryApiTransport = {
      async requestJson() {
        throw new ControlRoomApiError("Not Found", 404);
      },
    };

    const clientWithFallback = createTrajectoryPostprocessingClient({
      transport: failingTransport,
      fallbackToLocal: true,
    });
    const inspected = await clientWithFallback.inspectTrajectory({ path: "chirp_switch.h5" });
    expect(inspected.format).toBe("hdf5");
    expect(inspected.time_s_preview.length).toBeGreaterThan(10);

    const result = await clientWithFallback.runTrajectoryPipeline(BASE_SPEC);
    expect(result.frequencies_hz.length).toBeGreaterThan(32);
    expect(result.peaks.length).toBeGreaterThan(0);

    // Without fallback, propagates ControlRoomApiError faithfully
    const strictClient = createTrajectoryPostprocessingClient({
      transport: failingTransport,
      fallbackToLocal: false,
    });
    await expect(strictClient.runTrajectoryPipeline(BASE_SPEC)).rejects.toBeInstanceOf(
      ControlRoomApiError,
    );
  });

  it("implements accurate forward & inverse radix-2 FFT and window weights", () => {
    const n = 64;
    const re = new Float64Array(n);
    const im = new Float64Array(n);
    const orig = new Float64Array(n);
    const kBin = 7;
    for (let i = 0; i < n; i++) {
      const v = Math.cos((2 * Math.PI * kBin * i) / n);
      re[i] = v;
      orig[i] = v;
    }

    radix2Fft(re, im, false);
    // Pure cosine at bin 7 puts energy strictly at bins 7 and n-7 (magnitude n/2 = 32)
    expect(Math.hypot(re[kBin]!, im[kBin]!)).toBeCloseTo(n / 2, 5);
    expect(Math.hypot(re[n - kBin]!, im[n - kBin]!)).toBeCloseTo(n / 2, 5);
    expect(Math.hypot(re[0]!, im[0]!)).toBeLessThan(1e-9);

    radix2Fft(re, im, true);
    for (let i = 0; i < n; i++) {
      expect(re[i]).toBeCloseTo(orig[i]!, 6);
      expect(im[i]).toBeCloseTo(0, 6);
    }

    expect(evalWindowWeight("rect", 0, 16)).toBe(1);
    expect(evalWindowWeight("hann", 0, 17)).toBeCloseTo(0, 6);
    expect(evalWindowWeight("hann", 8, 17)).toBeCloseTo(1, 6);
    expect(evalWindowWeight("blackman_harris", 8, 17)).toBeCloseTo(1, 3);
    expect(evalWindowWeight("kaiser", 8, 17)).toBeCloseTo(1, 6);
    expect(nextPowerOfTwo(130)).toBe(256);
    expect(inferTrajectoryFormat("a.zarr.zip")).toBe("zarr_zip");
  });

  it("extracts exact tone frequency in local Temporal FFT and removes DC with baseline subtraction", () => {
    const nt = 256;
    const dt_s = 2e-12; // f_Nyq = 250 GHz
    const fToneHz = 15.625e9; // exact FFT bin!
    const time_s = new Float64Array(nt);
    const signal = new Float64Array(nt);
    for (let i = 0; i < nt; i++) {
      time_s[i] = i * dt_s;
      signal[i] = 3.5 + Math.cos(2 * Math.PI * fToneHz * time_s[i]!);
    }

    const res = runLocalTrajectoryTransform(
      { ...BASE_SPEC, baseline: "mean", window: "hann", zero_pad_factor: 2, operation: "temporal_fft" },
      { time_s, signal },
    );

    expect(res.peaks.length).toBeGreaterThan(0);
    expect(res.peaks[0]!.frequency_hz).toBeCloseTo(fToneHz, -7); // within ~10 MHz on 15.625 GHz
    // DC bin is suppressed by mean baseline subtraction
    expect(res.psd[0]!).toBeLessThan(res.peaks[0]!.power * 1e-4);
    expect(res.chi_real.length).toBe(res.frequencies_hz.length);
    expect(res.chi_imag.length).toBe(res.frequencies_hz.length);
    expect(res.mode_slice_2d?.nx).toBeGreaterThan(0);
  });

  it("runs all 5 local transforms: dispersion_1d, dispersion_3d, stft, and core_tracking", () => {
    // 1. Real 2D space-time traveling wave exp(i(kx*x - 2*pi*f*t)) for dispersion_1d
    const nt = 64;
    const nx = 32;
    const dt_s = 2e-12;
    const dx_m = 5e-9;
    const fWave = 31.25e9;
    const kWave = (2 * Math.PI * 3) / (nx * dx_m); // +3 spatial cycles across domain
    const stValues = new Float64Array(nt * nx);
    for (let t = 0; t < nt; t++) {
      for (let x = 0; x < nx; x++) {
        stValues[t * nx + x] = Math.cos(kWave * (x * dx_m) - 2 * Math.PI * fWave * (t * dt_s));
      }
    }
    const d1 = runLocalTrajectoryTransform(
      { ...BASE_SPEC, roi_crop_absorber: false, zero_pad_factor: 1, operation: "dispersion_1d" },
      { spaceTime1D: { nt, nx, dx_m, dt_s, values: stValues } },
    );
    expect(d1.heatmap_2d?.shape).toEqual([nt / 2 + 1, nx]);
    expect(d1.k_axis_rad_per_m).toHaveLength(nx);
    // Verify plane-wave sign convention: right-moving cos(+kWave*x - 2*pi*fWave*t) MUST peak at +kWave > 0!
    const fIdx = Math.round(fWave * nt * dt_s);
    let bestKIdx = 0;
    let bestPower = -1;
    for (let kIdx = 0; kIdx < nx; kIdx++) {
      const p = d1.heatmap_2d!.values[fIdx * nx + kIdx]!;
      if (p > bestPower) {
        bestPower = p;
        bestKIdx = kIdx;
      }
    }
    expect(d1.k_axis_rad_per_m[bestKIdx]!).toBeCloseTo(kWave, -5);
    expect(d1.k_axis_rad_per_m[bestKIdx]!).toBeGreaterThan(0);

    // 2. 3D dispersion S(kz, ky, f) + IFC slice
    const d3 = runLocalTrajectoryTransform({ ...BASE_SPEC, operation: "dispersion_3d" });
    expect(d3.surface_3d_freq_hz?.shape).toEqual([32, 32]);
    expect(d3.surface_3d_freq_hz?.ifc_slice_values?.length).toBe(32 * 32);
    expect(d3.heatmap_2d?.shape).toEqual([32, 32]);

    // 3. STFT spectrogram P(t, f)
    const stft = runLocalTrajectoryTransform({
      ...BASE_SPEC,
      operation: "stft",
      stft_window_samples: 32,
      stft_hop_samples: 8,
    });
    expect(stft.stft_times_s.length).toBeGreaterThan(4);
    expect(stft.heatmap_2d?.shape[1]).toBe(stft.stft_times_s.length);

    // 4. Core/Skyrmion tracking Q(t)
    const core = runLocalTrajectoryTransform({ ...BASE_SPEC, operation: "core_tracking" });
    expect(core.core_trajectory?.t_s.length).toBeGreaterThan(10);
    expect(core.core_trajectory?.topological_charge.length).toBe(core.core_trajectory?.t_s.length);
    expect(core.core_trajectory?.gyrotropic_frequency_hz).toBeGreaterThan(0);
  });

  it("generates reproducible zarr and h5py Python scripts matching pipeline spec", () => {
    const zarrPy = generateTrajectoryPythonScript({
      ...BASE_SPEC,
      path: "runs/run_014.zarr",
      window: "blackman_harris",
      zero_pad_factor: 4,
      operation: "dispersion_1d",
    });
    expect(zarrPy).toContain("import zarr");
    expect(zarrPy).toContain("windows.blackmanharris(nt)");
    expect(zarrPy).toContain("np.fft.fft(profile_txc");
    expect(zarrPy).toContain("np.fft.ifft(k_t");
    expect(zarrPy).toContain("run_014.zarr");

    const fftPy = generateTrajectoryPythonScript({
      ...BASE_SPEC,
      path: "runs/run_014.zarr",
      window: "blackman_harris",
      zero_pad_factor: 4,
      operation: "temporal_fft",
    });
    expect(fftPy).toContain("np.fft.rfft");

    const h5Py = generateTrajectoryPythonScript({
      ...BASE_SPEC,
      path: "data/chirp_switch.h5",
      array_name: "/fields/m_t",
      baseline: "initial",
      window: "kaiser",
      operation: "stft",
    });
    expect(h5Py).toContain("import h5py");
    expect(h5Py).toContain("h5py.File(\"data/chirp_switch.h5\", \"r\")");
    expect(h5Py).toContain("from scipy.signal import stft");
    expect(h5Py).toContain("dm = sig - sig[0:1]");
  });

  it("exposes sessionless routes, folder browse/scan, sidecar CRUD, and run-scoped endpoints with 1:1 wire parity", async () => {
    expect(ANALYSIS_SESSIONLESS_PATHS.workspaceBrowse).toBe("/v2/workspace/browse");
    expect(ANALYSIS_SESSIONLESS_PATHS.trajectoriesScanFolder).toBe(
      "/v2/analysis/postprocessing/trajectories/scan-folder",
    );
    expect(ANALYSIS_SESSIONLESS_PATHS.runsBase).toBe("/v2/analysis/runs");
    expect(ANALYSIS_SESSIONLESS_PATHS.sidecarPersistence).toBe(
      "/v2/analysis/persistence/sidecar",
    );

    const calls: Array<{ path: string; method: string; query?: unknown; body?: unknown }> = [];
    const browsePayload: WorkspaceBrowseResponse = {
      current_path: "/data/sweeps",
      parent_path: "/data",
      entries: [
        { name: "H_010mT.zarr", path: "/data/sweeps/H_010mT.zarr", kind: "zarr", size_bytes: 2048, readable: true },
      ],
    };
    const scanPayload: TrajectoryFolderScanResponse = {
      root_path: "/data/sweeps",
      members: [
        {
          path: "/data/sweeps/H_010mT.zarr",
          name: "H_010mT.zarr",
          kind: "trajectory",
          format: "zarr_v3",
          size_bytes: 2048,
          sweep_value: 10,
          sweep_label: "10 mT",
        },
      ],
      detected_sweep: {
        name: "H",
        unit: "mT",
        source: "filename",
        values: [10],
        labels: ["10 mT"],
      },
      warnings: [],
    };
    const sidecarDoc: AnalysisSidecarDocument = {
      schema_version: "1",
      records: [
        {
          record_id: "rec-1",
          kind: "postprocess-recipe",
          source_id: "folder-batch:1",
          module_id: "analysis.postprocess",
          label: "Sweep FFT",
          schema_version: "1",
          payload: { operation: "temporal_fft" },
          updated_at_iso: "2026-11-26T00:00:00.000Z",
        },
      ],
    };

    const transport: TrajectoryApiTransport = {
      async requestJson<TResponse, TBody = unknown>(
        path: string,
        opts: { method: "GET" | "POST" | "PUT" | "DELETE"; body?: TBody; query?: Record<string, unknown> },
      ): Promise<TResponse> {
        calls.push({ path, method: opts.method, query: opts.query, body: opts.body });
        if (path === ANALYSIS_SESSIONLESS_PATHS.workspaceBrowse) return browsePayload as TResponse;
        if (path === ANALYSIS_SESSIONLESS_PATHS.trajectoriesScanFolder) return scanPayload as TResponse;
        if (path === ANALYSIS_SESSIONLESS_PATHS.sidecarPersistence) return sidecarDoc as TResponse;
        if (path.endsWith("/datasets")) {
          return {
            items: [],
            revision: "1",
            run_id: "run-42",
            schema_version: "1",
            status: "ready",
            total_count: 0,
          } as TResponse;
        }
        return { points: [{ field_t: 0.05, m: 0.9 }] } as TResponse;
      },
      async requestBinary(path: string, opts: { method: "GET"; query?: Record<string, unknown> }) {
        calls.push({ path, method: opts.method, query: opts.query });
        return {
          buffer: new ArrayBuffer(16),
          headers: { "x-fullmag-mesh-topology-hash": "abc123" },
        };
      },
    };

    const client = createTrajectoryPostprocessingClient({ transport, sessionless: true });
    const browsed = await browseWorkspaceDirectory("/data/sweeps", client);
    expect(browsed.entries[0]?.kind).toBe("zarr");

    const scanned = await scanTrajectoryFolder({ folder_path: "/data/sweeps", recursive: true }, client);
    expect(scanned.detected_sweep?.name).toBe("H");
    expect(scanned.members[0]?.kind).toBe("trajectory");

    const gotSidecar = await getAnalysisSidecar("/data/sweeps", client);
    expect(gotSidecar.records).toHaveLength(1);
    const putSidecarRes = await putAnalysisSidecar("/data/sweeps", sidecarDoc, client);
    expect(putSidecarRes.schema_version).toBe("1");

    const ds = await fetchRunScopedDatasets("run-42", { folder_path: "/data/run42" }, client);
    expect(ds.run_id).toBe("run-42");

    const hyst = await fetchRunScopedHysteresis<{ points: unknown[] }>(
      { runId: "run-42", stageId: "hyst-1", endpoint: "points", folderPath: "/data/run42" },
      client,
    );
    expect(hyst.points).toHaveLength(1);

    const hystStep = await fetchRunScopedHysteresis<{ points: unknown[] }>(
      { runId: "run-42", stageId: "hyst-1", endpoint: "step", pointId: 7, folderPath: "/data/run42" },
      client,
    );
    expect(hystStep.points).toHaveLength(1);

    const vecRes = await fetchRunScopedVectorField(
      { runId: "run-42", quantityId: "m", folderPath: "/data/run42", stageId: "eigen", decode: false },
      client,
    );
    expect(vecRes.buffer.byteLength).toBe(16);
    expect(vecRes.headers["x-fullmag-mesh-topology-hash"]).toBe("abc123");

    const meshRes = await fetchRunScopedMesh(
      { runId: "run-42", quantityId: "m", folderPath: "/data/run42", decode: false },
      client,
    );
    expect(meshRes.buffer.byteLength).toBe(16);

    expect(calls.map((c) => `${c.method} ${c.path}`)).toEqual([
      "GET /v2/workspace/browse",
      "POST /v2/analysis/postprocessing/trajectories/scan-folder",
      "GET /v2/analysis/persistence/sidecar",
      "PUT /v2/analysis/persistence/sidecar",
      "GET /v2/analysis/runs/run-42/datasets",
      "GET /v2/analysis/runs/run-42/hysteresis/hyst-1/points",
      "GET /v2/analysis/runs/run-42/hysteresis/hyst-1/steps/7",
      "GET /v2/analysis/runs/run-42/fields/m/samples/vector",
      "GET /v2/analysis/runs/run-42/fields/m/mesh",
    ]);
  });

  it("retries sessionless trajectory route when current-session route returns 404/409", async () => {
    const visitedPaths: string[] = [];
    const expectedRun = runLocalTrajectoryTransform(BASE_SPEC);
    const transport: TrajectoryApiTransport = {
      async requestJson<TResponse>(path: string): Promise<TResponse> {
        visitedPaths.push(path);
        if (path === TRAJECTORY_POSTPROCESSING_PATHS.run) {
          throw new ControlRoomApiError("No active session", 409);
        }
        return expectedRun as TResponse;
      },
    };
    const client = createTrajectoryPostprocessingClient({ transport });
    const res = await client.runTrajectoryPipeline(BASE_SPEC);
    expect(res.cache_key).toBe(expectedRun.cache_key);
    expect(visitedPaths).toEqual([
      TRAJECTORY_POSTPROCESSING_PATHS.run,
      ANALYSIS_SESSIONLESS_PATHS.trajectoriesRun,
    ]);
  });

  it("applies roi_box spatial crop in local transforms, cache_key, and Python script export", () => {
    const nt = 32;
    const nx = 10;
    const ny = 10;
    const values = new Float64Array(nt * ny * nx);
    for (let t = 0; t < nt; t++) {
      for (let y = 0; y < ny; y++) {
        for (let x = 0; x < nx; x++) {
          values[(t * ny + y) * nx + x] = Math.cos(2 * Math.PI * 15.625e9 * (t * 2e-12));
        }
      }
    }
    const fullRes = runLocalTrajectoryTransform(
      { ...BASE_SPEC, roi_crop_absorber: false, roi_box: null },
      { spaceTime2D: { nt, nx, ny, dx_m: 4e-9, dy_m: 4e-9, dt_s: 2e-12, values } },
    );
    const croppedRes = runLocalTrajectoryTransform(
      { ...BASE_SPEC, roi_crop_absorber: false, roi_box: [2, 6, 3, 8] },
      { spaceTime2D: { nt, nx, ny, dx_m: 4e-9, dy_m: 4e-9, dt_s: 2e-12, values } },
    );

    expect(fullRes.mode_slice_2d?.nx).toBe(10);
    expect(fullRes.mode_slice_2d?.ny).toBe(10);
    expect(croppedRes.mode_slice_2d?.nx).toBe(4);
    expect(croppedRes.mode_slice_2d?.ny).toBe(5);
    expect(croppedRes.cache_key).not.toBe(fullRes.cache_key);
    expect(croppedRes.python_script).toContain("m_t[i0:i1, 2:6, 3:8, ...]");
  });

  it("handles complex circular transverse component without 2f0 rectification, valid Kaiser STFT Python, and flags synthetic fallback", async () => {
    const nt = 256;
    const dt_s = 2e-12;
    const f0 = 15.625e9;
    const time_s = new Float64Array(nt);
    const mx = new Float64Array(nt);
    const my = new Float64Array(nt);
    const mz = new Float64Array(nt);
    for (let i = 0; i < nt; i++) {
      const t = i * dt_s;
      time_s[i] = t;
      mx[i] = 0.99;
      my[i] = Math.cos(2 * Math.PI * f0 * t);
      mz[i] = Math.sin(2 * Math.PI * f0 * t);
    }
    const transRes = runLocalTrajectoryTransform(
      { ...BASE_SPEC, component: "transverse", window: "hann", zero_pad_factor: 2, operation: "temporal_fft" },
      { time_s, meanM: [mx, my, mz] },
    );
    expect(transRes.synthetic_fallback).toBe(false);
    expect(transRes.peaks[0]!.frequency_hz).toBeCloseTo(f0, -7);
    // Must NOT have a fake 2*f0 rectification peak
    expect(transRes.peaks.some((p) => Math.abs(p.frequency_hz - 2 * f0) < 0.5e9)).toBe(false);

    // Python export for transverse uses the 2-real-channel orthonormal tangent basis (e1, e2)
    // matching C++/CUDA/Rust backend parity, and valid ("kaiser", 6.0) for scipy STFT.
    const transPy = generateTrajectoryPythonScript({
      ...BASE_SPEC,
      component: "transverse",
      operation: "temporal_fft",
    });
    expect(transPy).toContain("np.cross(m0, e1)");
    expect(transPy).toContain("np.fft.rfft(");

    const kaiserStftPy = generateTrajectoryPythonScript({
      ...BASE_SPEC,
      window: "kaiser",
      operation: "stft",
    });
    expect(kaiserStftPy).toContain('window=("kaiser", 6.0)');

    // Offline fallback explicitly flags synthetic_fallback = true
    const failingTransport: TrajectoryApiTransport = {
      async requestJson() {
        throw new ControlRoomApiError("Offline", 503);
      },
    };
    const fbClient = createTrajectoryPostprocessingClient({
      transport: failingTransport,
      fallbackToLocal: true,
    });
    const fbRes = await fbClient.runTrajectoryPipeline(BASE_SPEC);
    expect(fbRes.synthetic_fallback).toBe(true);
  });

  it("matches exact NFFT=nt*pad, PSD (1/Hz), coherent amplitude, rotational transverse invariance, and live Python execution parity on HDF5", async () => {
    const { execFileSync } = await import("node:child_process");
    const { mkdtempSync, rmSync } = await import("node:fs");
    const { tmpdir } = await import("node:os");
    const path = await import("node:path");

    // 1. N=130, zero_pad_factor=2 -> exact NFFT=260 (NOT 512!)
    const nt = 130;
    const dt_s = 2e-12;
    const time_s = new Float64Array(nt);
    const sigTone = new Float64Array(nt);
    const kBin = 10;
    const fTone = kBin / (nt * dt_s);
    for (let i = 0; i < nt; i++) {
      time_s[i] = i * dt_s;
      sigTone[i] = Math.cos(2 * Math.PI * fTone * time_s[i]!);
    }

    const rectRes = runLocalTrajectoryTransform(
      { ...BASE_SPEC, baseline: "raw", window: "rect", zero_pad_factor: 2, operation: "temporal_fft" },
      { time_s, signal: sigTone },
    );
    expect(rectRes.n_fft).toBe(260);
    expect(rectRes.frequencies_hz).toHaveLength(131);
    expect(rectRes.psd_unit).toBe("1/Hz");
    expect(rectRes.spectrum_quantity).toBe("magnetization_fft_uncalibrated");
    // Bin 20 in 260-pt padded FFT equals exact kBin=10 in 130-pt signal
    expect(rectRes.amplitude_spectrum![20]).toBeCloseTo(1.0, 5);
    expect(rectRes.power_spectrum![20]).toBeCloseTo(0.25, 5); // 2x zero-padded bin shares Parseval across df/2
    const rectDf = 1 / (260 * dt_s);
    const parsevalRect = rectRes.psd.reduce((acc, v) => acc + v * rectDf, 0);
    expect(parsevalRect).toBeCloseTo(0.5, 4);

    // Hann window unit cosine: amplitude_spectrum at peak is 1.0 (coherent gain) & Parseval holds
    const hannRes = runLocalTrajectoryTransform(
      { ...BASE_SPEC, baseline: "raw", window: "hann", zero_pad_factor: 2, operation: "temporal_fft" },
      { time_s, signal: sigTone },
    );
    expect(hannRes.amplitude_spectrum![20]).toBeCloseTo(1.0, 3);
    const parsevalHann = hannRes.psd.reduce((acc, v) => acc + v * rectDf, 0);
    expect(parsevalHann).toBeCloseTo(0.5, 2);

    // 2. Transverse tangent basis rotational invariance across m0 = +x, +y, +z
    const makeEq = (axis: "x" | "y" | "z") => {
      const mx = new Float64Array(nt);
      const my = new Float64Array(nt);
      const mz = new Float64Array(nt);
      for (let i = 0; i < nt; i++) {
        const ph = 2 * Math.PI * fTone * time_s[i]!;
        const c = 0.1 * Math.cos(ph);
        const s = 0.1 * Math.sin(ph);
        if (axis === "x") {
          mx[i] = 1; my[i] = c; mz[i] = s;
        } else if (axis === "y") {
          mx[i] = s; my[i] = 1; mz[i] = c;
        } else {
          mx[i] = c; my[i] = s; mz[i] = 1;
        }
      }
      return runLocalTrajectoryTransform(
        { ...BASE_SPEC, component: "transverse", baseline: "mean", window: "hann", zero_pad_factor: 2, operation: "temporal_fft" },
        { time_s, meanM: [mx, my, mz] },
      );
    };
    const tx = makeEq("x");
    const ty = makeEq("y");
    const tz = makeEq("z");
    expect(tx.n_fft).toBe(260);
    for (let k = 0; k < tx.psd.length; k++) {
      const denom = Math.max(tx.psd[k]!, 1e-20);
      expect(Math.abs(tx.psd[k]! - ty.psd[k]!) / denom).toBeLessThan(1e-6);
      expect(Math.abs(tx.psd[k]! - tz.psd[k]!) / denom).toBeLessThan(1e-6);
    }

    // 3. Non-uniform time_s axis is rejected cleanly for FFT
    const nonUniformTime = new Float64Array(time_s);
    nonUniformTime[nt - 1] = nonUniformTime[nt - 2]! + 5 * dt_s;
    expect(() =>
      runLocalTrajectoryTransform(
        { ...BASE_SPEC, operation: "temporal_fft" },
        { time_s: nonUniformTime, signal: sigTone },
      ),
    ).toThrow(/non-uniform/i);

    // 4. Execute generated Python script on a real HDF5 file and verify exact numeric parity with TS!
    const tmpDir = mkdtempSync(path.join(tmpdir(), "fullmag-py-parity-"));
    try {
      const h5Path = path.join(tmpDir, "tone_130.h5");
      // Write HDF5 fixture with stale dt_s attr (5 ps) vs real 2 ps time_s array
      execFileSync(
        "python3",
        [
          "-c",
          `
import h5py, numpy as np
nt = 130; dt = 2e-12; f0 = 10 / (nt * dt)
t = np.arange(nt, dtype=np.float64) * dt
m = np.zeros((nt, 2, 2, 1, 3), dtype=np.float64)
m[..., 0] = 1.0
m[..., 2] = np.cos(2 * np.pi * f0 * t)[:, None, None, None]
with h5py.File(${JSON.stringify(h5Path)}, "w") as f:
    ds = f.create_dataset("/fields/m_t", data=m)
    ds.attrs["dt_s"] = 5e-12  # intentionally stale attr!
    f.create_dataset("time_s", data=t)
`,
        ],
        { encoding: "utf8" },
      );

      const pySpec: TrajectoryPipelineSpec = {
        path: h5Path,
        array_name: "/fields/m_t",
        baseline: "raw",
        roi_crop_absorber: false,
        window: "hann",
        zero_pad_factor: 2,
        component: "mz",
        operation: "temporal_fft",
        persist_to_results: false,
      };
      const script = generateTrajectoryPythonScript(pySpec, {
        format: "hdf5",
        selected_array: "/fields/m_t",
        dt_s: 5e-12,
      });
      const pyOut = execFileSync(
        "python3",
        [
          "-c",
          `${script}\nimport json\nprint(json.dumps({"n_fft": int(n_fft), "dt_s": float(dt_s), "f20": float(freqs_hz[20]), "psd20": float(psd[20]), "amp20": float(amplitude[20]), "pwr20": float(power[20]), "len": len(freqs_hz)}))`,
        ],
        { encoding: "utf8" },
      ).trim();
      const parsed = JSON.parse(pyOut) as {
        n_fft: number;
        dt_s: number;
        f20: number;
        psd20: number;
        amp20: number;
        pwr20: number;
        len: number;
      };
      expect(parsed.n_fft).toBe(260);
      expect(parsed.len).toBe(131);
      expect(parsed.dt_s).toBeCloseTo(dt_s, 18);
      expect(parsed.f20).toBeCloseTo(hannRes.frequencies_hz[20]!, -3);
      expect(Math.abs(parsed.psd20 - hannRes.psd[20]!) / hannRes.psd[20]!).toBeLessThan(1e-6);
      expect(Math.abs(parsed.amp20 - hannRes.amplitude_spectrum![20]!) / hannRes.amplitude_spectrum![20]!).toBeLessThan(1e-6);
      expect(Math.abs(parsed.pwr20 - hannRes.power_spectrum![20]!) / hannRes.power_spectrum![20]!).toBeLessThan(1e-6);
    } finally {
      rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it("attaches local bridge capability Bearer auth to bridged /v2/analysis GET, POST, and binary calls without leaking to remote origins", async () => {
    const previousWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
    const bridgeToken = "bridge-cap-analysis-token-xyz";
    const invokeMock = vi.fn(async (command: string, args?: Record<string, unknown>) => {
      if (command === "local_window_bridge_capability") {
        return args?.targetApiBase === "http://127.0.0.1:41234" ? bridgeToken : null;
      }
      return null;
    });
    Object.defineProperty(globalThis, "window", {
      configurable: true,
      writable: true,
      value: {
        location: {
          host: "127.0.0.1:41234",
          hostname: "127.0.0.1",
          origin: "http://127.0.0.1:41234",
          protocol: "http:",
        },
        __TAURI__: { core: { invoke: invokeMock } },
      },
    });

    interface RecordedCall {
      url: string;
      method: string;
      authorization: string | null;
      credentials: RequestCredentials | undefined;
      bodyText: string | null;
    }

    const createSpyFetch = (records: RecordedCall[]): typeof fetch =>
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url =
          typeof input === "string"
            ? input
            : input instanceof URL
              ? input.toString()
              : input.url;
        const headers = new Headers(
          init?.headers ?? (input instanceof Request ? input.headers : undefined),
        );
        const method = init?.method ?? (input instanceof Request ? input.method : "GET");
        let bodyText: string | null = null;
        if (init?.body instanceof ArrayBuffer) {
          bodyText = new TextDecoder().decode(init.body);
        } else if (typeof init?.body === "string") {
          bodyText = init.body;
        }
        records.push({
          url,
          method,
          authorization: headers.get("authorization"),
          credentials: init?.credentials,
          bodyText,
        });
        if (url.includes("/samples/vector")) {
          return new Response(new Uint8Array([1, 2, 3, 4]), {
            status: 200,
            headers: { "content-type": "application/octet-stream" },
          });
        }
        if (url.includes("/scan-folder")) {
          return new Response(
            JSON.stringify({ root_path: "/tmp/runs", members: [], warnings: [] }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        return new Response(
          JSON.stringify({ current_path: "/tmp", parent_path: "/", entries: [] }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }) as unknown as typeof fetch;

    try {
      resetBridgedDesktopOriginForTests();

      // 1. Bridged local ControlRoomApi -> GET, POST, and binary GET all carry exact-origin Bearer bridge token.
      const localRecords: RecordedCall[] = [];
      const localApi = new ControlRoomApi({
        allowLocalBridgeCapability: true,
        baseUrl: "http://127.0.0.1:41234",
        expectedApiInstance: null,
        fetchImpl: createSpyFetch(localRecords),
      });
      const bridgedClient = createTrajectoryPostprocessingClient({
        api: localApi,
        fetchImpl: createSpyFetch(localRecords),
        sessionless: true,
      });

      await bridgedClient.browseWorkspaceDirectory("/tmp");
      await bridgedClient.scanTrajectoryFolder({ folder_path: "/tmp/runs", recursive: true });
      const binRes = await bridgedClient.fetchRunScopedVectorField({
        runId: "run-1",
        quantityId: "m",
        decode: false,
      });
      expect(binRes.buffer.byteLength).toBe(4);
      expect(localRecords).toHaveLength(3);
      expect(localRecords[0]?.method).toBe("GET");
      expect(localRecords[0]?.authorization).toBe(`Bearer ${bridgeToken}`);
      expect(localRecords[1]?.method).toBe("POST");
      expect(localRecords[1]?.authorization).toBe(`Bearer ${bridgeToken}`);
      expect(localRecords[1]?.bodyText).toContain("/tmp/runs");
      expect(localRecords[2]?.method).toBe("GET");
      expect(localRecords[2]?.authorization).toBe(`Bearer ${bridgeToken}`);

      // 2. Standalone client (no api passed, matching local 127.0.0.1:41234 origin) also attaches bridge Bearer token.
      const standaloneRecords: RecordedCall[] = [];
      const standaloneClient = createTrajectoryPostprocessingClient({
        fetchImpl: createSpyFetch(standaloneRecords),
        sessionless: true,
      });
      await standaloneClient.browseWorkspaceDirectory("/tmp");
      await standaloneClient.scanTrajectoryFolder({ folder_path: "/tmp/runs" });
      expect(standaloneRecords).toHaveLength(2);
      expect(standaloneRecords[0]?.authorization).toBe(`Bearer ${bridgeToken}`);
      expect(standaloneRecords[1]?.authorization).toBe(`Bearer ${bridgeToken}`);

      // 3. Remote ControlRoomApi and foreign baseUrl NEVER query or leak the local bridge token.
      invokeMock.mockClear();
      const remoteCookieRecords: RecordedCall[] = [];
      const remoteCookieApi = new ControlRoomApi({
        allowLocalAuthoringPin: false,
        allowLocalBridgeCapability: false,
        baseUrl: "http://localhost:9999",
        credentialsMode: "include",
        expectedApiInstance: null,
        fetchImpl: createSpyFetch(remoteCookieRecords),
      });
      const remoteCookieClient = createTrajectoryPostprocessingClient({
        api: remoteCookieApi,
        fetchImpl: createSpyFetch(remoteCookieRecords),
        sessionless: true,
      });
      await remoteCookieClient.browseWorkspaceDirectory("/tmp");
      await remoteCookieClient.scanTrajectoryFolder({ folder_path: "/tmp/runs" });
      expect(remoteCookieRecords).toHaveLength(2);
      expect(remoteCookieRecords[0]?.authorization).toBeNull();
      expect(remoteCookieRecords[0]?.credentials).toBe("include");
      expect(remoteCookieRecords[1]?.authorization).toBeNull();
      expect(remoteCookieRecords[1]?.credentials).toBe("include");

      const remoteBearerRecords: RecordedCall[] = [];
      const remoteBearerApi = new ControlRoomApi({
        allowLocalAuthoringPin: false,
        allowLocalBridgeCapability: false,
        authToken: "remote-bearer-token-999",
        baseUrl: "https://hpc.example.org/backend_1",
        expectedApiInstance: null,
        fetchImpl: createSpyFetch(remoteBearerRecords),
      });
      const remoteBearerClient = createTrajectoryPostprocessingClient({
        api: remoteBearerApi,
        fetchImpl: createSpyFetch(remoteBearerRecords),
        sessionless: true,
      });
      await remoteBearerClient.browseWorkspaceDirectory("/tmp");
      expect(remoteBearerRecords[0]?.authorization).toBe("Bearer remote-bearer-token-999");

      const foreignStandaloneRecords: RecordedCall[] = [];
      const foreignStandaloneClient = createTrajectoryPostprocessingClient({
        baseUrl: "http://localhost:9999",
        fetchImpl: createSpyFetch(foreignStandaloneRecords),
        sessionless: true,
      });
      await foreignStandaloneClient.browseWorkspaceDirectory("/tmp");
      expect(foreignStandaloneRecords[0]?.authorization).toBeNull();
      expect(invokeMock).not.toHaveBeenCalled();
    } finally {
      resetBridgedDesktopOriginForTests();
      if (previousWindow) {
        Object.defineProperty(globalThis, "window", previousWindow);
      } else {
        Reflect.deleteProperty(globalThis, "window");
      }
    }
  });

  it("rewrites session-scoped trajectory endpoints to ControlRoomApi active session B while keeping sessionless routes separate", async () => {
    const apiInstanceId = "11111111-1111-4111-8111-111111111111";
    const calls: Array<{
      url: string;
      method: string;
      authorization: string | null;
      apiInstance: string | null;
      credentials: RequestCredentials | undefined;
    }> = [];

    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url =
        typeof input === "string"
          ? input
          : input instanceof URL
            ? input.toString()
            : input.url;
      const headers = new Headers(
        init?.headers ?? (input instanceof Request ? input.headers : undefined),
      );
      const method = init?.method ?? (input instanceof Request ? input.method : "GET");
      calls.push({
        url,
        method,
        authorization: headers.get("authorization"),
        apiInstance: headers.get(API_INSTANCE_HEADER),
        credentials: init?.credentials,
      });

      if (url.endsWith("/list")) {
        return new Response(JSON.stringify({ trajectories: [] }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }
      if (url.endsWith("/inspect")) {
        return new Response(
          JSON.stringify({
            format: "zarr_v3",
            path: "runs/b.zarr",
            selected_array: "m_t",
            arrays: [],
            dt_s: 2e-12,
            uniform_sampling: true,
            nyquist_hz: 250e9,
            k_max_rad_per_m: 1e8,
            cell_size_m: [4e-9, 4e-9, 5e-9],
            time_s_preview: [0, 2e-12],
            mean_m_preview: [[1, 1], [0, 0], [0, 0]],
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.endsWith("/run")) {
        return new Response(JSON.stringify(runLocalTrajectoryTransform(BASE_SPEC)), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }
      if (url.endsWith("/frame")) {
        return new Response(
          JSON.stringify({
            format: "zarr_v3",
            path: "runs/b.zarr",
            selected_array: "m_t",
            frame_index: 0,
            total_frames: 1,
            time_s: 0,
            dt_s: 2e-12,
            grid_shape: [1, 1, 1],
            source_grid_shape: [1, 1, 1],
            cell_size_m: [4e-9, 4e-9, 5e-9],
            mean_m: [1, 0, 0],
            vectors: [1, 0, 0],
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      return new Response(JSON.stringify({ error: "unexpected" }), { status: 404 });
    }) as unknown as typeof fetch;

    const api = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      authToken: "remote-token-b",
      baseUrl: "https://proxy.example/team/backend",
      credentialsMode: "include",
      expectedApiInstance: apiInstanceId,
      fetchImpl: mockFetch,
      sessionId: "B",
    });

    // Uses ControlRoomApi's shared fetchImpl & active session without separate fetchImpl option.
    const sessionClient = createTrajectoryPostprocessingClient({ api });
    await sessionClient.listTrajectories();
    await sessionClient.inspectTrajectory({ path: "runs/b.zarr" });
    await sessionClient.runTrajectoryPipeline(BASE_SPEC);
    await sessionClient.fetchTrajectoryFrame({ path: "runs/b.zarr", frame_index: 0 });

    expect(calls.map((c) => `${c.method} ${c.url}`)).toEqual([
      "GET https://proxy.example/team/backend/v2/sessions/B/analysis/postprocessing/trajectories/list",
      "POST https://proxy.example/team/backend/v2/sessions/B/analysis/postprocessing/trajectories/inspect",
      "POST https://proxy.example/team/backend/v2/sessions/B/analysis/postprocessing/trajectories/run",
      "POST https://proxy.example/team/backend/v2/sessions/B/analysis/postprocessing/trajectories/frame",
    ]);
    for (const call of calls) {
      expect(call.url).not.toContain("/sessions/current/");
      expect(call.authorization).toBe("Bearer remote-token-b");
      expect(call.apiInstance).toBe(apiInstanceId);
      expect(call.credentials).toBe("include");
    }

    // Dynamic session switch on the same ControlRoomApi rewrites subsequent requests immediately.
    api.setActiveSessionId("C");
    await sessionClient.listTrajectories();
    expect(calls.at(-1)?.url).toBe(
      "https://proxy.example/team/backend/v2/sessions/C/analysis/postprocessing/trajectories/list",
    );

    // Sessionless standalone mode stays on /v2/analysis/... routes cleanly.
    const beforeSessionless = calls.length;
    const standaloneClient = createTrajectoryPostprocessingClient({
      api,
      sessionless: true,
    });
    await standaloneClient.listTrajectories();
    await standaloneClient.inspectTrajectory({ path: "runs/b.zarr" });
    await standaloneClient.runTrajectoryPipeline(BASE_SPEC);
    await standaloneClient.fetchTrajectoryFrame({ path: "runs/b.zarr", frame_index: 0 });

    expect(calls.slice(beforeSessionless).map((c) => `${c.method} ${c.url}`)).toEqual([
      "GET https://proxy.example/team/backend/v2/analysis/postprocessing/trajectories/list",
      "POST https://proxy.example/team/backend/v2/analysis/postprocessing/trajectories/inspect",
      "POST https://proxy.example/team/backend/v2/analysis/postprocessing/trajectories/run",
      "POST https://proxy.example/team/backend/v2/analysis/postprocessing/trajectories/frame",
    ]);
  });

  it("compares full normalized base URL including path prefix so explicit baseUrl overrides never leak credentials across reverse-proxy prefixes", async () => {
    const teamAInstanceId = "22222222-2222-4222-8222-222222222222";
    const teamAApi = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      authToken: "team-a-secret-token",
      baseUrl: "https://proxy.example/team-a",
      credentialsMode: "include",
      expectedApiInstance: teamAInstanceId,
      sessionId: "B",
    });

    interface CapturedRequest {
      url: string;
      authorization: string | null;
      apiInstance: string | null;
      credentials: RequestCredentials | undefined;
    }

    const makeFetch = (out: CapturedRequest[]): typeof fetch =>
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url =
          typeof input === "string"
            ? input
            : input instanceof URL
              ? input.toString()
              : input.url;
        const headers = new Headers(
          init?.headers ?? (input instanceof Request ? input.headers : undefined),
        );
        out.push({
          url,
          authorization: headers.get("authorization"),
          apiInstance: headers.get(API_INSTANCE_HEADER),
          credentials: init?.credentials,
        });
        return new Response(JSON.stringify({ trajectories: [] }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }) as unknown as typeof fetch;

    // 1. Different path prefix on the SAME origin (/team-b vs /team-a) MUST NOT inherit Bearer, instance pin, credentials, or sessionId.
    const teamBCalls: CapturedRequest[] = [];
    const teamBClient = createTrajectoryPostprocessingClient({
      api: teamAApi,
      baseUrl: "https://proxy.example/team-b",
      fetchImpl: makeFetch(teamBCalls),
    });
    await teamBClient.listTrajectories();
    expect(teamBCalls).toHaveLength(1);
    expect(teamBCalls[0]?.url).toBe(
      "https://proxy.example/team-b/v2/sessions/current/analysis/postprocessing/trajectories/list",
    );
    expect(teamBCalls[0]?.authorization).toBeNull();
    expect(teamBCalls[0]?.apiInstance).toBeNull();
    expect(teamBCalls[0]?.credentials).toBe("omit");

    // 1b. Standalone explicit baseUrl override without an api reference targeting a different deployment prefix
    // ALSO sends explicit `credentials: "omit"` (never undefined / implicit `same-origin`).
    const standaloneRemoteCalls: CapturedRequest[] = [];
    const standaloneRemoteClient = createTrajectoryPostprocessingClient({
      baseUrl: "https://proxy.example/team-b",
      fetchImpl: makeFetch(standaloneRemoteCalls),
    });
    await standaloneRemoteClient.listTrajectories();
    expect(standaloneRemoteCalls).toHaveLength(1);
    expect(standaloneRemoteCalls[0]?.credentials).toBe("omit");

    // 2. Same deployment path prefix with trailing slash (/team-a/) DOES inherit credentials, instance pin, and sessionId.
    const teamASamePrefixCalls: CapturedRequest[] = [];
    const teamASamePrefixClient = createTrajectoryPostprocessingClient({
      api: teamAApi,
      baseUrl: "https://proxy.example/team-a/",
      fetchImpl: makeFetch(teamASamePrefixCalls),
    });
    await teamASamePrefixClient.listTrajectories();
    expect(teamASamePrefixCalls).toHaveLength(1);
    expect(teamASamePrefixCalls[0]?.url).toBe(
      "https://proxy.example/team-a/v2/sessions/B/analysis/postprocessing/trajectories/list",
    );
    expect(teamASamePrefixCalls[0]?.authorization).toBe("Bearer team-a-secret-token");
    expect(teamASamePrefixCalls[0]?.apiInstance).toBe(teamAInstanceId);
    expect(teamASamePrefixCalls[0]?.credentials).toBe("include");
  });

  it("propagates 404/409/412 from an explicitly targeted session without falling back to sessionless /v2/analysis, while keeping fallback for unpinned clients", async () => {
    for (const status of [404, 409, 412] as const) {
      const requestedUrls: string[] = [];
      const pinnedApi = new ControlRoomApi({
        allowLocalAuthoringPin: false,
        allowLocalBridgeCapability: false,
        authToken: "remote-token",
        baseUrl: "https://proxy.example/team/backend",
        expectedApiInstance: null,
        sessionId: "A",
        fetchImpl: async (input) => {
          const url =
            typeof input === "string"
              ? input
              : input instanceof URL
                ? input.toString()
                : input.url;
          requestedUrls.push(url);
          return new Response(
            JSON.stringify({ message: `Session A error ${status}` }),
            {
              status,
              headers: { "content-type": "application/json" },
            },
          );
        },
      });

      const pinnedClient = createTrajectoryPostprocessingClient({
        api: pinnedApi,
        sessionless: false,
        fallbackToLocal: false,
      });

      await expect(pinnedClient.listTrajectories()).rejects.toMatchObject({
        name: "ControlRoomApiError",
        status,
      });
      await expect(
        pinnedClient.inspectTrajectory({ path: "/runs/a/m.zarr" }),
      ).rejects.toMatchObject({
        name: "ControlRoomApiError",
        status,
      });
      await expect(
        pinnedClient.runTrajectoryPipeline({
          path: "/runs/a/m.zarr",
          component: "mz",
          operation: "temporal_fft",
        }),
      ).rejects.toMatchObject({
        name: "ControlRoomApiError",
        status,
      });
      await expect(
        pinnedClient.fetchTrajectoryFrame({
          path: "/runs/a/m.zarr",
          frame_index: 0,
        }),
      ).rejects.toMatchObject({
        name: "ControlRoomApiError",
        status,
      });

      // Exactly 4 session-scoped calls — ZERO fallback calls to `/v2/analysis/postprocessing/...`!
      expect(requestedUrls).toEqual([
        "https://proxy.example/team/backend/v2/sessions/A/analysis/postprocessing/trajectories/list",
        "https://proxy.example/team/backend/v2/sessions/A/analysis/postprocessing/trajectories/inspect",
        "https://proxy.example/team/backend/v2/sessions/A/analysis/postprocessing/trajectories/run",
        "https://proxy.example/team/backend/v2/sessions/A/analysis/postprocessing/trajectories/frame",
      ]);
    }

    // Unpinned client (no explicit sessionId, api has no active session) still falls back on 404/409.
    const unpinnedUrls: string[] = [];
    const unpinnedApi = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      baseUrl: "https://proxy.example/team/backend",
      expectedApiInstance: null,
      fetchImpl: async (input) => {
        const url =
          typeof input === "string"
            ? input
            : input instanceof URL
              ? input.toString()
              : input.url;
        unpinnedUrls.push(url);
        if (url.includes("/v2/sessions/current/")) {
          return new Response(JSON.stringify({ message: "No active session" }), {
            status: 404,
            headers: { "content-type": "application/json" },
          });
        }
        return new Response(JSON.stringify({ trajectories: [] }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      },
    });
    const unpinnedClient = createTrajectoryPostprocessingClient({
      api: unpinnedApi,
      sessionless: false,
      fallbackToLocal: false,
    });
    const listed = await unpinnedClient.listTrajectories();
    expect(listed.trajectories).toEqual([]);
    expect(unpinnedUrls).toEqual([
      "https://proxy.example/team/backend/v2/sessions/current/analysis/postprocessing/trajectories/list",
      "https://proxy.example/team/backend/v2/analysis/postprocessing/trajectories/list",
    ]);
  });

  it("suppresses sessionless fallback on 409 when using current alias with a confirmed sessionScopeKey (client option, per-call option, or api scope)", async () => {
    const scopeKey = "session=A&epoch=ep-1&request_scope_epoch=inst-1%3A1";

    const makeStaleFetch = (urls: string[], scopes: Array<string | null>): typeof fetch =>
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url =
          typeof input === "string"
            ? input
            : input instanceof URL
              ? input.toString()
              : input.url;
        const headers = new Headers(
          init?.headers ?? (input instanceof Request ? input.headers : undefined),
        );
        urls.push(url);
        scopes.push(headers.get("x-fullmag-session-scope"));
        return new Response(
          JSON.stringify({ code: "request_context_stale", message: "Stale session scope" }),
          { status: 409, headers: { "content-type": "application/json" } },
        );
      }) as unknown as typeof fetch;

    // 1. Client-level sessionScopeKey with `current` alias (no explicit sessionId).
    const clientOptUrls: string[] = [];
    const clientOptScopes: Array<string | null> = [];
    const clientWithScope = createTrajectoryPostprocessingClient({
      baseUrl: "https://proxy.example/team/backend",
      sessionScopeKey: scopeKey,
      fetchImpl: makeStaleFetch(clientOptUrls, clientOptScopes),
      sessionless: false,
      fallbackToLocal: false,
    });
    await expect(clientWithScope.listTrajectories()).rejects.toMatchObject({
      name: "ControlRoomApiError",
      status: 409,
    });
    expect(clientOptUrls).toEqual([
      "https://proxy.example/team/backend/v2/sessions/current/analysis/postprocessing/trajectories/list",
    ]);
    expect(clientOptScopes).toEqual([scopeKey]);

    // 2. Per-call sessionScopeKey with `current` alias (no client-level sessionScopeKey or sessionId).
    const perCallUrls: string[] = [];
    const perCallScopes: Array<string | null> = [];
    const clientWithoutScope = createTrajectoryPostprocessingClient({
      baseUrl: "https://proxy.example/team/backend",
      fetchImpl: makeStaleFetch(perCallUrls, perCallScopes),
      sessionless: false,
      fallbackToLocal: false,
    });
    await expect(
      clientWithoutScope.listTrajectories({ sessionScopeKey: scopeKey }),
    ).rejects.toMatchObject({
      name: "ControlRoomApiError",
      status: 409,
    });
    expect(perCallUrls).toEqual([
      "https://proxy.example/team/backend/v2/sessions/current/analysis/postprocessing/trajectories/list",
    ]);
    expect(perCallScopes).toEqual([scopeKey]);

    // 3. Inherited from ControlRoomApi.getSessionScopeKey() under `current` alias (sessionId: null).
    const apiUrls: string[] = [];
    const apiScopes: Array<string | null> = [];
    const currentAliasApi = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      baseUrl: "https://proxy.example/team/backend",
      expectedApiInstance: null,
      sessionId: null,
      fetchImpl: makeStaleFetch(apiUrls, apiScopes),
    });
    currentAliasApi.setSessionScopeKey(scopeKey);
    const apiClient = createTrajectoryPostprocessingClient({
      api: currentAliasApi,
      sessionless: false,
      fallbackToLocal: false,
    });
    await expect(apiClient.listTrajectories()).rejects.toMatchObject({
      name: "ControlRoomApiError",
      status: 409,
    });
    expect(apiUrls).toEqual([
      "https://proxy.example/team/backend/v2/sessions/current/analysis/postprocessing/trajectories/list",
    ]);
    expect(apiScopes).toEqual([scopeKey]);
  });
});
