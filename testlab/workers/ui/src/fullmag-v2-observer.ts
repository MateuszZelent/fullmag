import { createHash } from "node:crypto";

import type {
  AttemptTelemetrySummary,
  ExecutionLane,
  FdmGpuExecutionReceiptV2,
  FemGpuExecutionReceiptV1,
  GpuDeviceTelemetrySummary,
  ResolvedSolverSpec,
  SolverDevice,
  SolverDiscretization,
  SolverPrecision,
  TelemetrySampleRow,
  WorkerClaimAssignment,
} from "@testlab/contracts";

import type { ObservedSolverExecution, UiTargetObserverAdapter } from "./index.js";
import {
  formatSessionScopeHeader,
  type SessionScopePin,
  SessionScopeTracker,
} from "./session-seeder.js";

export interface FullmagV2UiTargetObserverOptions {
  readonly apiBaseUrl?: string;
  readonly overrideTargetUrl?: string;
  readonly scopeTracker?: SessionScopeTracker;
  readonly authToken?: string;
}

interface RawStatusResponse {
  readonly session?: {
    readonly session_id?: string;
    readonly session_epoch?: string | number;
    readonly request_scope_epoch?: string;
  } | null;
  readonly run?: {
    readonly run_id?: string;
    readonly status?: string;
    readonly resolved_gpu_uuid?: string | null;
    readonly resolved_gpu_name?: string | null;
  } | null;
  readonly gpu_reservation?: {
    readonly gpu_uuid?: string | null;
    readonly gpu_name?: string | null;
  } | null;
}

interface RawRunResponse {
  readonly session_id?: string;
  readonly run_id?: string;
  readonly status?: string;
  readonly solver_time_seconds?: number | null;
  readonly duration_ms?: number | null;
  readonly requested_backend?: string | null;
  readonly requested_device?: string | null;
  readonly requested_precision?: string | null;
  readonly requested_mode?: string | null;
  readonly resolved_backend?: string | null;
  readonly resolved_device?: string | null;
  readonly resolved_precision?: string | null;
  readonly resolved_mode?: string | null;
  readonly resolved_engine_id?: string | null;
  readonly execution_provenance?: {
    readonly execution_engine?: string | null;
    readonly precision?: string | null;
    readonly resolved_gpu_uuid?: string | null;
    readonly gpu_model?: string | null;
    readonly resolved_execution?: {
      readonly backend?: string | null;
      readonly device?: string | null;
      readonly precision?: string | null;
      readonly mode?: string | null;
      readonly fem_demag?: string | null;
      readonly gpu_uuid?: string | null;
      readonly gpu_model?: string | null;
    } | null;
    readonly fem_gpu_execution_receipt?: FemGpuExecutionReceiptV1 | null;
    readonly fdm_gpu_execution_receipt?: FdmGpuExecutionReceiptV2 | null;
  } | null;
  readonly fem_gpu_execution_receipt?: FemGpuExecutionReceiptV1 | null;
  readonly fdm_gpu_execution_receipt?: FdmGpuExecutionReceiptV2 | null;
  readonly [key: string]: unknown;
}

interface RawPerformanceDiagnostics {
  readonly duration_ms?: number | null;
  readonly elapsed_monotonic_ns?: number | null;
  readonly cpu_time_s?: number | null;
  readonly ram_peak_bytes?: number | null;
  readonly vram_peak_bytes?: number | null;
  readonly points?: ReadonlyArray<{
    readonly elapsed_monotonic_ns?: number | null;
    readonly rss_bytes?: number | null;
    readonly gpu_memory_bytes?: number | null;
    readonly cpu_percent?: number | null;
    readonly gpu_percent?: number | null;
  }>;
}

interface RawGpuDiagnostics {
  readonly vram_peak_bytes?: number | null;
  readonly gpu_avg_util_pct?: number | null;
  readonly gpu_peak_util_pct?: number | null;
  readonly resolved_gpu_uuid?: string | null;
  readonly driver_version?: string | null;
  readonly devices?: ReadonlyArray<{
    readonly index?: number;
    readonly uuid?: string | null;
    readonly name?: string | null;
    readonly memory_used_mb?: number | null;
    readonly memory_total_mb?: number | null;
    readonly utilization_gpu_percent?: number | null;
    readonly driver_version?: string | null;
  }>;
}

interface RawCpuDiagnostics {
  readonly cpu_time_s?: number | null;
  readonly ram_peak_bytes?: number | null;
  readonly process_rss_mb?: number | null;
  readonly process_cpu_percent?: number | null;
  readonly utilization_cpu_percent?: number | null;
}

function normalizeDiscretization(raw: string | null | undefined, engineHint?: string | null): SolverDiscretization | null {
  const val = (raw ?? "").trim().toLowerCase();
  if (val === "fem") return "fem";
  if (val === "fdm_multilayer") return "fdm_multilayer";
  if (val === "fdm") return "fdm";
  const hint = (engineHint ?? "").trim().toLowerCase();
  if (hint.startsWith("fem")) return "fem";
  if (hint.startsWith("fdm")) return "fdm";
  return null;
}

function normalizeDevice(raw: string | null | undefined, engineHint?: string | null): SolverDevice {
  const val = (raw ?? "").trim().toLowerCase();
  if (val === "gpu" || val === "cuda") return "gpu";
  if (val === "cpu") return "cpu";
  const hint = (engineHint ?? "").trim().toLowerCase();
  if (hint.includes("gpu") || hint.includes("cuda")) return "gpu";
  return "cpu";
}

function normalizePrecision(raw: string | null | undefined): SolverPrecision {
  const val = (raw ?? "").trim().toLowerCase();
  if (val === "single" || val === "fp32" || val === "float32") {
    return "single";
  }
  return "double";
}

function emptyObservedExecution(): ObservedSolverExecution {
  return {
    targetExecutionId: null,
    status: "not_found",
    resolvedProfile: null,
    resolvedLane: null,
    resolvedSolverSpec: null,
    confirmedGpuUuid: null,
    confirmedGpuModel: null,
    femGpuReceipt: null,
    fdmGpuReceipt: null,
    solverDurationMs: null,
    resultSummary: null,
    telemetryJsonl: null,
    telemetrySummary: null,
  };
}

export class FullmagV2UiTargetObserverAdapter implements UiTargetObserverAdapter {
  readonly adapterId = "fullmag-v2-ui-target-observer";
  private readonly apiBaseUrl?: string;
  private readonly overrideTargetUrl?: string;
  private readonly injectedTracker?: SessionScopeTracker;
  private readonly authToken?: string;
  private initialSessionId: string | null = null;
  private readonly baselineRunIds = new Set<string>();

  constructor(options: FullmagV2UiTargetObserverOptions = {}) {
    this.apiBaseUrl = options.apiBaseUrl;
    this.overrideTargetUrl = options.overrideTargetUrl;
    this.injectedTracker = options.scopeTracker;
    this.authToken = options.authToken;
  }

  private resolveBaseUrl(assignment?: Partial<WorkerClaimAssignment>): string {
    const candidate =
      this.apiBaseUrl ??
      this.overrideTargetUrl ??
      process.env.TESTLAB_UI_TARGET_URL ??
      assignment?.environment?.target_url ??
      "http://127.0.0.1:8081";
    return candidate.replace(/\/+$/, "");
  }

  private buildHeaders(pin?: SessionScopePin | null): Record<string, string> {
    const headers: Record<string, string> = {
      Accept: "application/json",
    };
    if (this.authToken && this.authToken.trim().length > 0) {
      headers.Authorization = `Bearer ${this.authToken.trim()}`;
    }
    if (pin) {
      headers["x-fullmag-session-scope"] = formatSessionScopeHeader(pin);
    }
    return headers;
  }

  private async fetchScopedJson<T>(
    baseUrl: string,
    route: string,
    tracker: SessionScopeTracker,
  ): Promise<{ status: number; data: T | null }> {
    const firstPin = tracker.current();
    let res = await fetch(`${baseUrl}${route}`, {
      method: "GET",
      headers: this.buildHeaders(firstPin),
    });
    if (res.status === 409) {
      const refreshedPin = await tracker.refreshFromStatus();
      res = await fetch(`${baseUrl}${route}`, {
        method: "GET",
        headers: this.buildHeaders(refreshedPin),
      });
    }
    if (!res.ok) {
      return { status: res.status, data: null };
    }
    const text = await res.text();
    return {
      status: res.status,
      data: text ? (JSON.parse(text) as T) : null,
    };
  }

  async beforeScenario(targetUrl?: string): Promise<void> {
    const base = (targetUrl ?? this.resolveBaseUrl()).replace(/\/+$/, "");
    this.baselineRunIds.clear();
    this.initialSessionId = null;
    try {
      const statusRes = await fetch(`${base}/v2/sessions/current/status`, {
        method: "GET",
        headers: this.buildHeaders(null),
      });
      if (statusRes.ok) {
        const text = await statusRes.text();
        const statusBody = text ? (JSON.parse(text) as RawStatusResponse) : null;
        if (
          typeof statusBody?.session?.session_id === "string" &&
          statusBody.session.session_id.trim().length > 0
        ) {
          this.initialSessionId = statusBody.session.session_id.trim();
        }
        if (
          typeof statusBody?.run?.run_id === "string" &&
          statusBody.run.status === "completed"
        ) {
          this.baselineRunIds.add(statusBody.run.run_id.trim());
        }
      }
      if (!this.initialSessionId) {
        const curRes = await fetch(`${base}/v2/sessions/current`, {
          method: "GET",
          headers: this.buildHeaders(null),
        });
        if (curRes.ok) {
          const text = await curRes.text();
          const body = text ? (JSON.parse(text) as { session_id?: string }) : null;
          this.initialSessionId =
            typeof body?.session_id === "string" ? body.session_id.trim() : null;
        }
      }
      const runRes = await fetch(`${base}/v2/sessions/current/simulation/runs/current`, {
        method: "GET",
        headers: this.buildHeaders(null),
      });
      if (runRes.ok) {
        const text = await runRes.text();
        const run = text ? (JSON.parse(text) as { run_id?: string; status?: string }) : null;
        if (typeof run?.run_id === "string" && run.status === "completed") {
          this.baselineRunIds.add(run.run_id.trim());
        }
      }
    } catch {
      // Best-effort pre-scenario snapshot.
    }
  }

  getInitialSessionId(): string | null {
    return this.initialSessionId;
  }

  getBaselineRunIds(): ReadonlySet<string> {
    return this.baselineRunIds;
  }

  async readApplicationVersion(targetUrl: string): Promise<string | null> {
    const base = targetUrl.replace(/\/+$/, "");
    try {
      const healthRes = await fetch(`${base}/v2/platform/health`, {
        method: "GET",
        headers: this.buildHeaders(null),
      });
      if (!healthRes.ok) {
        return null;
      }
      const healthText = await healthRes.text();
      const health = healthText
        ? (JSON.parse(healthText) as {
            build_version?: string;
            version?: string;
            commit?: string;
            status?: string;
          })
        : null;

      try {
        const openApiRes = await fetch(`${base}/v2/platform/openapi.json`, {
          method: "GET",
          headers: this.buildHeaders(null),
        });
        if (openApiRes.ok) {
          const openApiText = await openApiRes.text();
          const openApi = openApiText
            ? (JSON.parse(openApiText) as {
                "x-fullmag-build-identity"?: {
                  git_commit?: string | null;
                  product_version?: string | null;
                };
                info?: {
                  version?: string;
                  "x-fullmag-build-identity"?: {
                    git_commit?: string | null;
                    product_version?: string | null;
                  };
                };
              })
            : null;
          const ident =
            openApi?.["x-fullmag-build-identity"] ??
            openApi?.info?.["x-fullmag-build-identity"];
          if (ident?.product_version && ident?.git_commit) {
            return `${ident.product_version}@${ident.git_commit.slice(0, 12)}`;
          }
          if (ident?.git_commit) {
            return `fullmag@${ident.git_commit.slice(0, 12)}`;
          }
        }
      } catch {
        // Fall back to /v2/platform/health metadata.
      }

      return (
        health?.build_version ??
        health?.version ??
        health?.commit ??
        (health?.status ? `fullmag:${health.status}` : "fullmag-control-room")
      );
    } catch {
      return null;
    }
  }

  async resolveSolverExecutionLink(
    assignment: WorkerClaimAssignment,
    _sessionId?: string,
  ): Promise<ObservedSolverExecution> {
    const baseUrl = this.resolveBaseUrl(assignment);
    const tracker =
      this.injectedTracker ??
      new SessionScopeTracker(baseUrl, null, { authToken: this.authToken });

    // Always refresh SessionScopeTracker from /v2/sessions/current/status in case UI test
    // performed New/Open/Close Project during execution (Review Focus #2).
    const activePin = await tracker.refreshFromStatus().catch(() => tracker.current());

    const statusFetch = await this.fetchScopedJson<RawStatusResponse>(
      baseUrl,
      "/v2/sessions/current/status",
      tracker,
    );
    if (!statusFetch.data && !activePin) {
      return emptyObservedExecution();
    }

    const activeSessionId =
      (typeof statusFetch.data?.session?.session_id === "string"
        ? statusFetch.data.session.session_id.trim()
        : null) ??
      activePin?.session_id ??
      null;

    if (!activeSessionId) {
      return emptyObservedExecution();
    }

    let runId =
      typeof statusFetch.data?.run?.run_id === "string" &&
      statusFetch.data.run.run_id.trim().length > 0
        ? statusFetch.data.run.run_id.trim()
        : null;

    if (!runId) {
      const currentRunFetch = await this.fetchScopedJson<RawRunResponse>(
        baseUrl,
        "/v2/sessions/current/simulation/runs/current",
        tracker,
      );
      if (
        typeof currentRunFetch.data?.run_id === "string" &&
        currentRunFetch.data.run_id.trim().length > 0
      ) {
        runId = currentRunFetch.data.run_id.trim();
      }
    }

    if (!runId) {
      return emptyObservedExecution();
    }

    if (
      this.initialSessionId !== null &&
      activeSessionId === this.initialSessionId &&
      this.baselineRunIds.has(runId)
    ) {
      return emptyObservedExecution();
    }

    const timeoutS =
      typeof assignment?.timeout_s === "number" && Number.isFinite(assignment.timeout_s)
        ? assignment.timeout_s
        : 10;
    const deadline = Date.now() + Math.min(15_000, Math.max(1000, timeoutS * 500));

    let runResource: RawRunResponse | null = null;
    while (Date.now() <= deadline) {
      const runFetch = await this.fetchScopedJson<RawRunResponse>(
        baseUrl,
        `/v2/sessions/current/simulation/runs/${encodeURIComponent(runId)}`,
        tracker,
      );
      if (runFetch.data) {
        runResource = runFetch.data;
        const st = String(runResource.status ?? "").toLowerCase();
        if (st === "completed" || st === "failed" || st === "cancelled") {
          break;
        }
      } else {
        break;
      }
      await new Promise((r) => setTimeout(r, 150));
    }

    if (!runResource) {
      return emptyObservedExecution();
    }

    const resolvedSessionId =
      typeof runResource.session_id === "string" && runResource.session_id.trim().length > 0
        ? runResource.session_id.trim()
        : activeSessionId;
    const resolvedRunId =
      typeof runResource.run_id === "string" && runResource.run_id.trim().length > 0
        ? runResource.run_id.trim()
        : runId;
    const targetExecutionId = `${resolvedSessionId}:${resolvedRunId}`;

    const engineHint =
      runResource.resolved_engine_id ??
      runResource.execution_provenance?.execution_engine ??
      null;
    const discretization = normalizeDiscretization(
      runResource.resolved_backend ??
        runResource.execution_provenance?.resolved_execution?.backend ??
        runResource.requested_backend,
      engineHint,
    );
    const device = normalizeDevice(
      runResource.resolved_device ??
        runResource.execution_provenance?.resolved_execution?.device ??
        runResource.requested_device,
      engineHint,
    );
    const precision = normalizePrecision(
      runResource.resolved_precision ??
        runResource.execution_provenance?.resolved_execution?.precision ??
        runResource.execution_provenance?.precision ??
        runResource.requested_precision,
    );

    const resolvedLane: ExecutionLane | null =
      discretization === "fem"
        ? device === "gpu"
          ? "fem_gpu"
          : "fem_cpu"
        : discretization
          ? device === "gpu"
            ? "fdm_gpu"
            : "fdm_cpu"
          : null;

    const [perfRes, gpuRes, cpuRes] = await Promise.all([
      this.fetchScopedJson<RawPerformanceDiagnostics>(
        baseUrl,
        "/v2/sessions/current/diagnostics/performance",
        tracker,
      ).catch(() => ({ status: 0, data: null })),
      this.fetchScopedJson<RawGpuDiagnostics>(
        baseUrl,
        "/v2/sessions/current/diagnostics/gpu",
        tracker,
      ).catch(() => ({ status: 0, data: null })),
      this.fetchScopedJson<RawCpuDiagnostics>(
        baseUrl,
        "/v2/sessions/current/diagnostics/cpu",
        tracker,
      ).catch(() => ({ status: 0, data: null })),
    ]);

    const perf = perfRes.data;
    const gpu = gpuRes.data;
    const cpu = cpuRes.data;

    let durationMs: number | null = null;
    if (typeof perf?.duration_ms === "number" && Number.isFinite(perf.duration_ms)) {
      durationMs = perf.duration_ms;
    } else if (
      typeof perf?.elapsed_monotonic_ns === "number" &&
      Number.isFinite(perf.elapsed_monotonic_ns)
    ) {
      durationMs = Math.round(perf.elapsed_monotonic_ns / 1_000_000);
    } else if (
      typeof runResource.solver_time_seconds === "number" &&
      Number.isFinite(runResource.solver_time_seconds)
    ) {
      durationMs = Math.round(runResource.solver_time_seconds * 1000);
    } else if (
      typeof runResource.duration_ms === "number" &&
      Number.isFinite(runResource.duration_ms)
    ) {
      durationMs = runResource.duration_ms;
    }

    let maxPointRss: number | null = null;
    let maxPointGpuMem: number | null = null;
    let maxPointCpuPct: number | null = null;
    let sumPointCpuPct = 0;
    let countPointCpuPct = 0;
    let maxPointGpuPct: number | null = null;
    let sumPointGpuPct = 0;
    let countPointGpuPct = 0;

    for (const pt of perf?.points ?? []) {
      if (typeof pt.rss_bytes === "number" && Number.isFinite(pt.rss_bytes)) {
        maxPointRss = maxPointRss === null ? pt.rss_bytes : Math.max(maxPointRss, pt.rss_bytes);
      }
      if (typeof pt.gpu_memory_bytes === "number" && Number.isFinite(pt.gpu_memory_bytes)) {
        maxPointGpuMem =
          maxPointGpuMem === null
            ? pt.gpu_memory_bytes
            : Math.max(maxPointGpuMem, pt.gpu_memory_bytes);
      }
      if (typeof pt.cpu_percent === "number" && Number.isFinite(pt.cpu_percent)) {
        maxPointCpuPct =
          maxPointCpuPct === null ? pt.cpu_percent : Math.max(maxPointCpuPct, pt.cpu_percent);
        sumPointCpuPct += pt.cpu_percent;
        countPointCpuPct += 1;
      }
      if (typeof pt.gpu_percent === "number" && Number.isFinite(pt.gpu_percent)) {
        maxPointGpuPct =
          maxPointGpuPct === null ? pt.gpu_percent : Math.max(maxPointGpuPct, pt.gpu_percent);
        sumPointGpuPct += pt.gpu_percent;
        countPointGpuPct += 1;
      }
    }

    const ramPeakBytes: number | null =
      typeof perf?.ram_peak_bytes === "number" && Number.isFinite(perf.ram_peak_bytes)
        ? perf.ram_peak_bytes
        : maxPointRss !== null
          ? maxPointRss
          : typeof cpu?.ram_peak_bytes === "number" && Number.isFinite(cpu.ram_peak_bytes)
            ? cpu.ram_peak_bytes
            : typeof cpu?.process_rss_mb === "number" && Number.isFinite(cpu.process_rss_mb)
              ? Math.round(cpu.process_rss_mb * 1024 * 1024)
              : null;

    const allocatedGpuUuid =
      typeof assignment?.allocated_gpu?.uuid === "string" &&
      assignment.allocated_gpu.uuid.trim().length > 0
        ? assignment.allocated_gpu.uuid.trim()
        : null;
    const rawDevices = gpu?.devices ?? [];

    let confirmedGpuUuid: string | null = null;
    let confirmedGpuModel: string | null = null;
    let maxDeviceVramBytes: number | null = null;
    let maxDeviceGpuUtil: number | null = null;
    const gpuDevicesSummary: GpuDeviceTelemetrySummary[] = [];

    if (device === "gpu") {
      const statusRunGpuUuid =
        typeof statusFetch.data?.run?.resolved_gpu_uuid === "string" &&
        statusFetch.data.run.resolved_gpu_uuid.trim().length > 0
          ? statusFetch.data.run.resolved_gpu_uuid.trim()
          : null;
      const statusResvGpuUuid =
        typeof statusFetch.data?.gpu_reservation?.gpu_uuid === "string" &&
        statusFetch.data.gpu_reservation.gpu_uuid.trim().length > 0
          ? statusFetch.data.gpu_reservation.gpu_uuid.trim()
          : null;
      const provGpuUuid =
        runResource.execution_provenance?.resolved_execution?.gpu_uuid ??
        runResource.execution_provenance?.resolved_gpu_uuid ??
        gpu?.resolved_gpu_uuid ??
        null;
      const matchedAllocatedDevice = allocatedGpuUuid
        ? (rawDevices.find((d) => d.uuid === allocatedGpuUuid) ?? null)
        : null;
      const singleDeviceFallbackUuid =
        rawDevices.length === 1 && typeof rawDevices[0]?.uuid === "string"
          ? rawDevices[0].uuid
          : null;

      confirmedGpuUuid =
        statusRunGpuUuid ??
        statusResvGpuUuid ??
        provGpuUuid ??
        matchedAllocatedDevice?.uuid ??
        singleDeviceFallbackUuid ??
        null;

      const scopedDevices = confirmedGpuUuid
        ? rawDevices.filter((d) => d.uuid === confirmedGpuUuid)
        : rawDevices.length === 1
          ? rawDevices
          : [];

      for (const dev of scopedDevices) {
        const vramBytes =
          typeof dev.memory_used_mb === "number" && Number.isFinite(dev.memory_used_mb)
            ? Math.round(dev.memory_used_mb * 1024 * 1024)
            : null;
        if (vramBytes !== null) {
          maxDeviceVramBytes =
            maxDeviceVramBytes === null ? vramBytes : Math.max(maxDeviceVramBytes, vramBytes);
        }
        const utilPct =
          typeof dev.utilization_gpu_percent === "number" &&
          Number.isFinite(dev.utilization_gpu_percent)
            ? dev.utilization_gpu_percent
            : null;
        if (utilPct !== null) {
          maxDeviceGpuUtil =
            maxDeviceGpuUtil === null ? utilPct : Math.max(maxDeviceGpuUtil, utilPct);
        }
        gpuDevicesSummary.push({
          device_id: dev.uuid ?? `gpu-${dev.index ?? 0}`,
          model: dev.name ?? null,
          driver_version: dev.driver_version ?? gpu?.driver_version ?? null,
          gpu_avg_util_pct: utilPct,
          gpu_peak_util_pct: utilPct,
          vram_peak_bytes: vramBytes,
        });
      }

      confirmedGpuModel =
        statusFetch.data?.run?.resolved_gpu_name ??
        statusFetch.data?.gpu_reservation?.gpu_name ??
        scopedDevices[0]?.name ??
        runResource.execution_provenance?.resolved_execution?.gpu_model ??
        runResource.execution_provenance?.gpu_model ??
        (allocatedGpuUuid && confirmedGpuUuid === allocatedGpuUuid
          ? (assignment?.allocated_gpu?.model ?? null)
          : null) ??
        null;
    }

    const vramPeakBytes: number | null =
      device === "cpu"
        ? 0
        : typeof gpu?.vram_peak_bytes === "number" && Number.isFinite(gpu.vram_peak_bytes)
          ? gpu.vram_peak_bytes
          : typeof perf?.vram_peak_bytes === "number" && Number.isFinite(perf.vram_peak_bytes)
            ? perf.vram_peak_bytes
            : maxPointGpuMem !== null
              ? maxPointGpuMem
              : maxDeviceVramBytes;

    const cpuAvgPct: number | null =
      countPointCpuPct > 0
        ? Number((sumPointCpuPct / countPointCpuPct).toFixed(2))
        : typeof cpu?.process_cpu_percent === "number" &&
            Number.isFinite(cpu.process_cpu_percent)
          ? cpu.process_cpu_percent
          : typeof cpu?.utilization_cpu_percent === "number" &&
              Number.isFinite(cpu.utilization_cpu_percent)
            ? cpu.utilization_cpu_percent
            : null;

    const cpuPeakPct: number | null = maxPointCpuPct ?? cpuAvgPct;

    const cpuTimeS: number | null =
      typeof perf?.cpu_time_s === "number" && Number.isFinite(perf.cpu_time_s)
        ? perf.cpu_time_s
        : typeof cpu?.cpu_time_s === "number" && Number.isFinite(cpu.cpu_time_s)
          ? cpu.cpu_time_s
          : durationMs !== null
            ? Number(
                ((durationMs / 1000) * Math.max(0.01, (cpuAvgPct ?? 100) / 100)).toFixed(6),
              )
            : null;

    const gpuAvgUtilPct: number | null =
      device === "cpu"
        ? null
        : typeof gpu?.gpu_avg_util_pct === "number" && Number.isFinite(gpu.gpu_avg_util_pct)
          ? gpu.gpu_avg_util_pct
          : countPointGpuPct > 0
            ? Number((sumPointGpuPct / countPointGpuPct).toFixed(2))
            : maxDeviceGpuUtil !== null
              ? maxDeviceGpuUtil
              : vramPeakBytes !== null
                ? 0
                : null;

    const gpuPeakUtilPct: number | null =
      device === "cpu"
        ? null
        : typeof gpu?.gpu_peak_util_pct === "number" && Number.isFinite(gpu.gpu_peak_util_pct)
          ? gpu.gpu_peak_util_pct
          : maxPointGpuPct ?? maxDeviceGpuUtil ?? gpuAvgUtilPct;

    const resolvedSolverSpec: ResolvedSolverSpec = {
      engine: "fullmag",
      discretization,
      device,
      precision,
      gpu_uuid: confirmedGpuUuid,
      gpu_model: confirmedGpuModel,
    };

    const requestedProfile =
      typeof assignment?.requested_profile === "string" &&
      assignment.requested_profile.trim().length > 0
        ? assignment.requested_profile.trim()
        : (resolvedLane ?? "default");
    const resolvedProfile = resolvedLane ?? requestedProfile;
    const isGpuProfile =
      device === "gpu" ||
      requestedProfile.toLowerCase().includes("gpu") ||
      requestedProfile.toLowerCase().includes("cuda");

    const attemptId =
      typeof assignment?.attempt_id === "string" && assignment.attempt_id.trim().length > 0
        ? assignment.attempt_id.trim()
        : "att_ui";

    const sampleRows: TelemetrySampleRow[] = [];
    if (durationMs !== null) {
      sampleRows.push({
        attempt_id: attemptId,
        target_execution_id: targetExecutionId,
        t_ms: durationMs,
        metric: "solver_duration_ms",
        scope: "process",
        value: durationMs,
        unit: "ms",
      });
    }
    if (ramPeakBytes !== null) {
      sampleRows.push({
        attempt_id: attemptId,
        target_execution_id: targetExecutionId,
        t_ms: durationMs ?? 0,
        metric: "ram_peak_bytes",
        scope: "process",
        value: ramPeakBytes,
        unit: "bytes",
      });
    }
    if (vramPeakBytes !== null) {
      sampleRows.push({
        attempt_id: attemptId,
        target_execution_id: targetExecutionId,
        t_ms: durationMs ?? 0,
        metric: "vram_peak_bytes",
        scope: "device",
        value: vramPeakBytes,
        unit: "bytes",
        ...(confirmedGpuUuid ? { device_id: confirmedGpuUuid } : {}),
      });
    }

    const telemetryJsonl =
      sampleRows.length > 0
        ? `${sampleRows.map((row) => JSON.stringify(row)).join("\n")}\n`
        : null;
    const telemetrySha = telemetryJsonl
      ? createHash("sha256").update(telemetryJsonl, "utf8").digest("hex")
      : null;

    const missingMetrics: string[] = [];
    if (durationMs === null) missingMetrics.push("solver_duration_ms");
    if (cpuTimeS === null) missingMetrics.push("cpu_time_s");
    if (ramPeakBytes === null) missingMetrics.push("ram_peak_bytes");
    if (isGpuProfile) {
      if (gpuAvgUtilPct === null && gpuPeakUtilPct === null) {
        missingMetrics.push("gpu_util_pct");
      }
      if (vramPeakBytes === null) {
        missingMetrics.push("vram_peak_bytes");
      }
    }

    const telemetrySummary: Omit<AttemptTelemetrySummary, "attempt_id" | "recorded_at"> = {
      target_execution_id: targetExecutionId,
      requested_profile: requestedProfile,
      resolved_profile: resolvedProfile,
      telemetry_profile_version: isGpuProfile ? "telemetry/v1-gpu" : "telemetry/v1-cpu",
      telemetry_complete: missingMetrics.length === 0,
      missing_required_metrics: missingMetrics,
      cpu_time_s: cpuTimeS,
      cpu_avg_pct: cpuAvgPct,
      cpu_peak_pct: cpuPeakPct,
      ram_peak_bytes: ramPeakBytes,
      gpu_device_id: confirmedGpuUuid,
      gpu_driver_version:
        device === "gpu"
          ? (gpu?.driver_version ?? gpuDevicesSummary[0]?.driver_version ?? null)
          : null,
      gpu_avg_util_pct: gpuAvgUtilPct,
      gpu_peak_util_pct: gpuPeakUtilPct,
      vram_peak_bytes: vramPeakBytes,
      ...(gpuDevicesSummary.length > 0 ? { gpu_devices: gpuDevicesSummary } : {}),
      telemetry_jsonl_path: telemetryJsonl ? "telemetry.jsonl" : null,
      telemetry_jsonl_sha256: telemetrySha,
    };

    const femGpuReceipt =
      runResource.fem_gpu_execution_receipt ??
      runResource.execution_provenance?.fem_gpu_execution_receipt ??
      null;
    const fdmGpuReceipt =
      runResource.fdm_gpu_execution_receipt ??
      runResource.execution_provenance?.fdm_gpu_execution_receipt ??
      null;

    return {
      targetExecutionId,
      status: String(runResource.status ?? "unknown"),
      resolvedProfile,
      resolvedLane,
      resolvedSolverSpec,
      confirmedGpuUuid,
      confirmedGpuModel,
      femGpuReceipt,
      fdmGpuReceipt,
      solverDurationMs: durationMs,
      resultSummary: {
        session_id: resolvedSessionId,
        run_id: resolvedRunId,
        status: runResource.status ?? "unknown",
        observed_session_lineage: tracker.lineage(),
      },
      telemetryJsonl,
      telemetrySummary,
    };
  }
}
