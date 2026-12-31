import { resolveSessionAuthoringDiscretization } from "@/kernel/resources/sessionDiscretization";
import {
  formatRuntimeUserSolvePhaseLabel,
  type RuntimeUserSolvePhase,
} from "@/kernel/runtime/runtimeStateDisplay";

export interface StatusBarRunReadback {
  requested_backend?: string | null;
  requested_device?: string | null;
  requested_precision?: string | null;
  resolved_backend?: string | null;
  resolved_device?: string | null;
  resolved_precision?: string | null;
  resolved_engine_id?: string | null;
  resolved_runtime_family?: string | null;
  resolved_gpu_uuid?: string | null;
  resolved_gpu_name?: string | null;
  resolved_gpu_ordinal?: number | null;
  resolved_fallback?: {
    occurred?: boolean | null;
    original_engine?: string | null;
    fallback_engine?: string | null;
    reason?: string | null;
    message?: string | null;
  } | null;
}

export interface StatusBarGpuReservationReadback {
  gpu_name?: string | null;
  gpu_uuid?: string | null;
  gpu_ordinal_hint?: number | null;
}

export interface StatusBarMethodReadback {
  capabilities?: {
    active_lane?: {
      authored?: { discretization?: string; backend?: string } | null;
      requested?: { discretization?: string; backend?: string };
      resolved?: { discretization?: string } | null;
    } | null;
  };
  domain?: { discretization?: string | null };
}

export interface StatusBarMethodModel {
  label: string;
  state: "resolved" | "pending" | "unknown";
  method: "fdm" | "fem" | null;
  title: string;
}

export function statusBarMethodModelsEqual(
  previous: StatusBarMethodModel,
  next: StatusBarMethodModel,
): boolean {
  return previous.label === next.label
    && previous.method === next.method
    && previous.state === next.state
    && previous.title === next.title;
}

export function buildStatusBarMethodModel(
  status: StatusBarMethodReadback | null | undefined,
): StatusBarMethodModel {
  const method = resolveSessionAuthoringDiscretization(status);
  const requested = status?.capabilities?.active_lane?.requested;
  const request = normalizeToken(requested?.discretization ?? requested?.backend)?.toLowerCase();
  if (method) {
    return {
      label: method.toUpperCase(),
      state: "resolved",
      method,
      title: `Model method: ${method.toUpperCase()}. Requested: ${request ?? "unavailable"}. Engine execution is shown separately.`,
    };
  }
  if (request === "fdm" || request === "fem" || request === "auto") {
    return {
      label: request === "auto" ? "Method auto" : `${request.toUpperCase()} requested`,
      state: "pending",
      method: null,
      title: "Simulation method resolution is pending. Requested selection is retained; no resolved method is assumed.",
    };
  }
  return {
    label: status ? "Method unavailable" : "No simulation",
    state: "unknown",
    method: null,
    title: status ? "No resolved simulation method is available." : "Create or open a simulation to select FEM or FDM.",
  };
}

export interface StatusBarEngineModel {
  /** True when the runtime holds a prepared model and waits for an explicit Compute. */
  awaitingCompute: boolean;
  detail: string;
  label: string;
  state: "active" | "pending" | "resolved";
  title: string;
  /** `warning` when the resolved execution does not honour the requested intent. */
  tone: "neutral" | "warning";
}

export interface StatusBarMeshModelInput {
  activeBuildStatus?: string | null;
  domainGenerationId?: string | null;
  manifestSourceSceneRevision?: number | string | null;
  meshBuildRevision: number | string | null;
  meshRevision: number | string | null;
  sceneRevision?: number | string | null;
}

export interface StatusBarMeshModel {
  label: string;
  /** Concise label shown inline on the status bar; full revisions stay in `label`, `title`, and details popover. */
  shortLabel: string;
  state: "building" | "current" | "not-built" | "stale" | "unknown";
  title: string;
}

export type StatusBarRealtimeState =
  | "idle"
  | "connecting"
  | "connected"
  | "disconnected"
  | "error";
export type StatusBarApiStatus = "idle" | "loading" | "ready" | "stale" | "error";

export interface StatusBarConnectionModel {
  ariaLabel: string;
  shortLabel: string;
  /** Inline text is shown only when degraded or offline; healthy state stays a discreet dot. */
  showLabel: boolean;
  state: "connected" | "degraded" | "error";
  title: string;
}

export interface StatusBarCompactExecutionModel {
  detail: string | null;
  label: string;
  state: "active" | "pending" | "resolved";
  title: string;
  tone: "neutral" | "warning";
}

const ACTIVE_MESH_BUILD_STATUSES = new Set([
  "active",
  "building",
  "generating",
  "pending",
  "queued",
  "running",
  "started",
]);

export function buildStatusBarMeshModel(
  input: StatusBarMeshModelInput,
): StatusBarMeshModel {
  const meshRevision = formatRevision(input.meshRevision);
  const meshBuildRevision = formatRevision(input.meshBuildRevision);
  const sceneRevision = formatRevision(input.sceneRevision);
  const sourceSceneRevision = formatRevision(input.manifestSourceSceneRevision);
  const activeStatus = normalizeToken(input.activeBuildStatus)?.toLowerCase() ?? null;
  const title = [
    `mesh_revision=${meshRevision ?? "unavailable"}`,
    `mesh_build_revision=${meshBuildRevision ?? "unavailable"}`,
    `domain_generation_id=${input.domainGenerationId ?? "unavailable"}`,
    `scene_revision=${sceneRevision ?? "unavailable"}`,
    `manifest_source_scene_revision=${sourceSceneRevision ?? "unavailable"}`,
    `active_build_status=${activeStatus ?? "none"}`,
  ].join("\n");

  if (activeStatus && ACTIVE_MESH_BUILD_STATUSES.has(activeStatus)) {
    return {
      label: `Mesh rev ${meshRevision ?? "none"} | build rev ${meshBuildRevision ?? "pending"} | building`,
      shortLabel: "Building mesh…",
      state: "building",
      title,
    };
  }

  if (meshRevision === "0" || (input.domainGenerationId === "0" && sourceSceneRevision === null)) {
    return { label: "Mesh not built", shortLabel: "No mesh", state: "not-built", title };
  }

  if (meshRevision === null) {
    return {
      label: "Mesh revision unavailable",
      shortLabel: "Mesh unavailable",
      state: "unknown",
      title,
    };
  }

  if (sceneRevision && sourceSceneRevision && sceneRevision === sourceSceneRevision) {
    return {
      label: `Mesh rev ${meshRevision} | build rev ${meshBuildRevision ?? "—"} | current`,
      shortLabel: "Mesh ready",
      state: "current",
      title,
    };
  }

  if (sceneRevision && sourceSceneRevision && sceneRevision !== sourceSceneRevision) {
    return {
      label: `Mesh rev ${meshRevision} | scene rev ${sceneRevision} | stale`,
      shortLabel: "Mesh stale",
      state: "stale",
      title,
    };
  }

  return {
    label: `Mesh rev ${meshRevision} | provenance unavailable`,
    shortLabel: `Mesh rev ${meshRevision}`,
    state: "unknown",
    title,
  };
}

export function buildStatusBarConnectionModel(input: {
  apiErrorMessage?: string | null;
  apiStatus: StatusBarApiStatus;
  realtimeDisrupted: boolean;
  realtimeStatus: StatusBarRealtimeState;
}): StatusBarConnectionModel {
  const realtimeLabel =
    input.realtimeStatus === "connecting" && input.realtimeDisrupted
      ? "reconnecting"
      : input.realtimeStatus;
  const apiLabel =
    input.apiStatus === "ready"
      ? "connected"
      : input.apiStatus === "stale"
        ? "refreshing"
        : input.apiStatus === "error"
          ? "unavailable"
          : input.apiStatus;
  const titleLines = [
    `Local API: ${apiLabel}`,
    `Realtime: ${realtimeLabel}`,
    ...(input.apiErrorMessage ? [`Error: ${input.apiErrorMessage}`] : []),
  ];

  if (input.apiStatus === "error") {
    return {
      ariaLabel: "API offline — open error details",
      shortLabel: "API offline",
      showLabel: true,
      state: "error",
      title: [...titleLines, "Click to inspect API error details."].join("\n"),
    };
  }

  if (input.realtimeStatus === "disconnected" || input.realtimeStatus === "error") {
    return {
      ariaLabel: "Realtime offline — open status details",
      shortLabel: "Realtime offline",
      showLabel: true,
      state: "error",
      title: titleLines.join("\n"),
    };
  }

  if (input.realtimeStatus === "connecting") {
    const shortLabel = input.realtimeDisrupted ? "Reconnecting…" : "Connecting…";
    return {
      ariaLabel: `Realtime ${realtimeLabel} — open status details`,
      shortLabel,
      showLabel: true,
      state: "degraded",
      title: titleLines.join("\n"),
    };
  }

  if (input.apiStatus === "loading") {
    return {
      ariaLabel: "Connecting to local API — open status details",
      shortLabel: "Connecting…",
      showLabel: true,
      state: "degraded",
      title: titleLines.join("\n"),
    };
  }

  return {
    ariaLabel: "Local API and realtime connected — open status details",
    shortLabel: "Connected",
    showLabel: false,
    state: "connected",
    title: titleLines.join("\n"),
  };
}

export function buildStatusBarCompactExecutionModel(
  engine: StatusBarEngineModel,
  method: StatusBarMethodModel,
): StatusBarCompactExecutionModel {
  const combinedTitle = [engine.title, method.title].filter(Boolean).join("\n");

  if (engine.tone === "warning") {
    return {
      detail: engine.detail,
      label: compactPrecisionTokens(engine.label),
      state: engine.state,
      title: combinedTitle,
      tone: "warning",
    };
  }

  if (engine.state === "active" || engine.state === "resolved") {
    const compactLabel = compactPrecisionTokens(engine.label);
    const labelWithMethod =
      method.method && !/\b(?:FEM|FDM)\b/i.test(compactLabel)
        ? /^Runtime\b/i.test(compactLabel)
          ? compactLabel.replace(/^Runtime\b/i, method.label)
          : `${method.label} ${compactLabel}`
        : compactLabel;
    return {
      detail: null,
      label: labelWithMethod,
      state: engine.state,
      title: combinedTitle,
      tone: "neutral",
    };
  }

  // Before an engine run starts (or while preparing / awaiting compute), show the
  // concise discretization method instead of duplicating "Engine not started" + "FEM".
  const idleEngineLabel =
    engine.label === "Engine not started" ||
    engine.label === "Preparing model" ||
    engine.awaitingCompute;

  return {
    detail: null,
    label: idleEngineLabel ? method.label : compactPrecisionTokens(engine.label),
    state: "pending",
    title: combinedTitle,
    tone: "neutral",
  };
}

function compactPrecisionTokens(label: string): string {
  return label
    .replace(/\bdouble\b/gi, "f64")
    .replace(/\bsingle\b/gi, "f32");
}

export interface StatusBarAuthoredLaneReadback {
  backend?: string | null;
  device?: string | null;
  precision?: string | null;
}

export function buildStatusBarEngineModel(
  run: StatusBarRunReadback | null | undefined,
  solverState?: string | null,
  userSolvePhase?: RuntimeUserSolvePhase | null,
  gpuReservation?: StatusBarGpuReservationReadback | null,
  authoredLane?: StatusBarAuthoredLaneReadback | null,
): StatusBarEngineModel {
  const phase = userSolvePhase ?? null;
  const awaitingCompute = phase === "awaiting_user_solve";
  const reservedGpuShort = formatShortGpuBadge(gpuReservation?.gpu_name);
  if (!run) {
    if (phase) {
      const baseDetail = awaitingCompute
        ? "explicit Compute required"
        : phase === "checking_compute" ? "Refreshing command status" : "Waiting for solver startup";
      return {
        awaitingCompute,
        detail: reservedGpuShort ? `${baseDetail} · ${reservedGpuShort} reserved` : baseDetail,
        label: formatRuntimeUserSolvePhaseLabel(phase),
        state: "pending",
        title: [
          awaitingCompute
            ? "The model is materialized and the runtime waits for an explicit Compute. Nothing is solved automatically."
            : phase === "checking_compute"
              ? "Waiting for the current command queue."
              : "The model is being prepared. Follow the request in Operations.",
          ...(gpuReservation?.gpu_uuid
            ? [`reserved_gpu=${gpuReservation.gpu_name ?? gpuReservation.gpu_uuid} (${gpuReservation.gpu_uuid})`]
            : []),
        ].join("\n"),
        tone: "neutral",
      };
    }
    const state = solverState?.trim().toLowerCase();
    if (state && !["idle", "awaiting_command", "ready", "loading"].includes(state)) {
      return {
        awaitingCompute: false,
        detail: state === "running" ? "run in progress" : "run metadata unavailable",
        label: "Engine metadata pending",
        state: "pending",
        title: `Solver state: ${state}. Engine metadata has not been received; the method selection is shown separately.`,
        tone: "neutral",
      };
    }
    return {
      awaitingCompute: false,
      detail: reservedGpuShort ? `${reservedGpuShort} reserved` : "no active run",
      label: "Engine not started",
      state: "pending",
      title: [
        "The simulation method is selected separately. No active engine run has started.",
        ...(gpuReservation?.gpu_uuid
          ? [`reserved_gpu=${gpuReservation.gpu_name ?? gpuReservation.gpu_uuid} (${gpuReservation.gpu_uuid})`]
          : []),
      ].join("\n"),
      tone: "neutral",
    };
  }

  // Before the accepted worker publishes its engine the session carries
  // preparation defaults. They do not establish that the solver fell back.
  if (phase && !run.resolved_engine_id && !run.resolved_runtime_family &&
      !run.resolved_fallback?.occurred && run.requested_device === "gpu" &&
      run.resolved_device === "cpu") {
    return buildStatusBarEngineModel(null, solverState, phase, gpuReservation);
  }

  const engineId = normalizeToken(run.resolved_engine_id);
  const resolvedBackend = normalizeToken(run.resolved_backend);
  const resolvedDevice = normalizeToken(run.resolved_device);
  const resolvedPrecision = normalizeToken(run.resolved_precision);
  const resolvedGpuName = formatShortGpuBadge(run.resolved_gpu_name);
  const resolvedGpuUuid = normalizeToken(run.resolved_gpu_uuid);
  const requestedBackend = normalizeToken(run.requested_backend);
  const requestedDevice = normalizeToken(run.requested_device);
  const requestedPrecision = normalizeToken(run.requested_precision);
  const engine = engineId ? describeEngine(engineId) : null;
  const family = normalizeToken(run.resolved_runtime_family);
  const fallback = normalizeFallback(run.resolved_fallback);
  const hasResolvedRuntime =
    Boolean(engineId) || Boolean(family) || Boolean(resolvedBackend) || Boolean(resolvedDevice);
  const isActivelyRunning = solverState?.trim().toLowerCase() === "running";
  const authoredDevice = normalizeToken(authoredLane?.device);
  const authoredBackend = normalizeToken(authoredLane?.backend);
  const authoredPrecision = normalizeToken(authoredLane?.precision);
  const authoredDeviceDiffers =
    !isActivelyRunning &&
    authoredDevice !== null &&
    !isAutoToken(authoredDevice) &&
    resolvedDevice !== null &&
    !sameToken(authoredDevice, resolvedDevice);
  const effectiveBackend = authoredDeviceDiffers
    ? (authoredBackend && !isAutoToken(authoredBackend) ? authoredBackend : resolvedBackend)
    : resolvedBackend;
  const effectiveDevice = authoredDeviceDiffers ? authoredDevice : resolvedDevice;
  const effectivePrecision = authoredDeviceDiffers
    ? (authoredPrecision ?? resolvedPrecision)
    : resolvedPrecision;
  const tokens: ExecutionIntentTokens = authoredDeviceDiffers
    ? {
        requestedBackend: effectiveBackend,
        requestedDevice: effectiveDevice,
        requestedPrecision: effectivePrecision,
        resolvedBackend: effectiveBackend,
        resolvedDevice: effectiveDevice,
        resolvedPrecision: effectivePrecision,
      }
    : {
        requestedBackend,
        requestedDevice,
        requestedPrecision,
        resolvedBackend,
        resolvedDevice,
        resolvedPrecision,
      };
  const mismatch = authoredDeviceDiffers ? null : describeExecutionMismatch(tokens);
  const label = formatRequestedResolvedLabel(tokens, hasResolvedRuntime);
  const baseExecutionDetail = authoredDeviceDiffers
    ? `Next run target (${resolvedDevice ? `previous run used ${resolvedDevice.toUpperCase()}` : "authored lane updated"})`
    : (fallback?.detail ??
      mismatch?.detail ??
      engine?.detail ??
      (family
        ? humanizeToken(family)
        : hasResolvedRuntime
          ? "runtime resolved"
          : pendingRuntimeDetail(requestedBackend, requestedDevice)));
  const gpuTag =
    effectiveDevice && sameToken(effectiveDevice, "cpu")
      ? null
      : resolvedGpuName
        ? `${resolvedGpuName}${run.resolved_gpu_ordinal != null ? ` (#${run.resolved_gpu_ordinal})` : ""}`
        : reservedGpuShort
          ? `${reservedGpuShort} reserved`
          : null;
  const executionDetail = gpuTag ? `${baseExecutionDetail} · ${gpuTag}` : baseExecutionDetail;
  const detail = phase
    ? `${formatRuntimeUserSolvePhaseLabel(phase)} · ${executionDetail}`
    : executionDetail;
  const state =
    hasResolvedRuntime && solverState?.toLowerCase() === "running"
      ? "active"
      : hasResolvedRuntime
        ? "resolved"
        : "pending";

  return {
    awaitingCompute,
    detail,
    label,
    state,
    title: [
      `requested_backend=${requestedBackend ?? "unresolved"}`,
      `requested_device=${requestedDevice ?? "unresolved"}`,
      `requested_precision=${requestedPrecision ?? "unpublished"}`,
      `resolved_backend=${resolvedBackend ?? "unresolved"}`,
      `resolved_device=${resolvedDevice ?? "unresolved"}`,
      `resolved_precision=${resolvedPrecision ?? "unpublished"}`,
      `resolved_engine_id=${engineId ?? "unresolved"}`,
      `resolved_runtime_family=${family ?? "unresolved"}`,
      ...(resolvedGpuUuid
        ? [`resolved_gpu=${run.resolved_gpu_name ?? resolvedGpuUuid} (${resolvedGpuUuid})`]
        : []),
      ...(gpuReservation?.gpu_uuid
        ? [`reserved_gpu=${gpuReservation.gpu_name ?? gpuReservation.gpu_uuid} (${gpuReservation.gpu_uuid})`]
        : []),
      `resolved_fallback=${fallback?.title ?? "none"}`,
      ...(mismatch ? [`execution_mismatch=${mismatch.title}`] : []),
      ...(phase ? [`user_solve_phase=${phase}`] : []),
    ].join("\n"),
    tone: mismatch || fallback ? "warning" : "neutral",
  };
}

function formatShortGpuBadge(name: string | null | undefined): string | null {
  const token = normalizeToken(name);
  if (!token) return null;
  return token
    .replace(/^NVIDIA\s+GeForce\s+/i, "")
    .replace(/^NVIDIA\s+/i, "")
    .trim();
}

interface ExecutionIntentTokens {
  requestedBackend: string | null;
  requestedDevice: string | null;
  requestedPrecision: string | null;
  resolvedBackend: string | null;
  resolvedDevice: string | null;
  resolvedPrecision: string | null;
}

/**
 * Requested → resolved label. The requested side stays visible whenever it
 * differs from the resolved side, including `auto` (e.g. "auto → FEM GPU"),
 * so a resolved execution never hides the user's intent. Precision is shown
 * only when the readback publishes it.
 */
function formatRequestedResolvedLabel(
  tokens: ExecutionIntentTokens,
  hasResolvedRuntime: boolean,
): string {
  const requestedLabel = formatExecutionSide(
    tokens.requestedBackend,
    tokens.requestedDevice,
    tokens.requestedPrecision,
  );
  if (!hasResolvedRuntime) return requestedLabel;
  const resolvedLabel = formatExecutionSide(
    tokens.resolvedBackend ?? concreteToken(tokens.requestedBackend),
    tokens.resolvedDevice ?? concreteToken(tokens.requestedDevice),
    tokens.resolvedPrecision,
  );
  const requestedIsAuto =
    isAutoToken(tokens.requestedBackend) || isAutoToken(tokens.requestedDevice);
  const differs =
    requestedIsAuto ||
    (tokens.resolvedBackend !== null &&
      !sameToken(tokens.requestedBackend, tokens.resolvedBackend)) ||
    (tokens.resolvedDevice !== null &&
      !sameToken(tokens.requestedDevice, tokens.resolvedDevice)) ||
    (tokens.resolvedPrecision !== null &&
      tokens.requestedPrecision !== null &&
      !sameToken(tokens.requestedPrecision, tokens.resolvedPrecision));
  if (!differs) return resolvedLabel;
  const intent =
    isAutoToken(tokens.requestedBackend) && isAutoToken(tokens.requestedDevice)
      ? "auto"
      : requestedLabel;
  return `${intent} → ${resolvedLabel}`;
}

function formatExecutionSide(
  backend: string | null,
  device: string | null,
  precision: string | null,
): string {
  const heading = formatBackendDevice(backend, device);
  return precision ? `${heading} ${precision.toLowerCase()}` : heading;
}

/**
 * A concrete requested backend/device/precision that resolved to something
 * else is a mismatch even when no `resolved_fallback` record is published.
 * Requested GPU resolved elsewhere violates forced-GPU intent; it is not a
 * neutral "resolved" state.
 */
function describeExecutionMismatch(
  tokens: ExecutionIntentTokens,
): { detail: string; title: string } | null {
  const parts: string[] = [];
  let detail: string | null = null;
  const requestedDevice = lowerConcrete(tokens.requestedDevice);
  const resolvedDevice = lowerConcrete(tokens.resolvedDevice);
  if (requestedDevice && resolvedDevice && requestedDevice !== resolvedDevice) {
    parts.push(`device ${requestedDevice}->${resolvedDevice}`);
    detail = requestedDevice === "gpu"
      ? `requested GPU not honoured (resolved ${resolvedDevice.toUpperCase()})`
      : `requested ${requestedDevice.toUpperCase()}, resolved ${resolvedDevice.toUpperCase()}`;
  }
  const requestedBackend = lowerConcrete(tokens.requestedBackend);
  const resolvedBackend = lowerConcrete(tokens.resolvedBackend);
  if (requestedBackend && resolvedBackend && requestedBackend !== resolvedBackend) {
    parts.push(`backend ${requestedBackend}->${resolvedBackend}`);
    detail ??= `requested ${requestedBackend.toUpperCase()}, resolved ${resolvedBackend.toUpperCase()}`;
  }
  const requestedPrecision = lowerConcrete(tokens.requestedPrecision);
  const resolvedPrecision = lowerConcrete(tokens.resolvedPrecision);
  if (requestedPrecision && resolvedPrecision && requestedPrecision !== resolvedPrecision) {
    parts.push(`precision ${requestedPrecision}->${resolvedPrecision}`);
    detail ??= `requested ${requestedPrecision}, resolved ${resolvedPrecision}`;
  }
  return detail ? { detail, title: parts.join("; ") } : null;
}

function concreteToken(value: string | null): string | null {
  return value && !isAutoToken(value) ? value : null;
}

function lowerConcrete(value: string | null): string | null {
  return concreteToken(value)?.toLowerCase() ?? null;
}

function sameToken(left: string | null, right: string | null): boolean {
  return (left?.toLowerCase() ?? null) === (right?.toLowerCase() ?? null);
}

export function formatRuntimeBundleVersionLabel(value: string): string {
  const token = normalizeToken(value);
  if (!token) return "runtime unavailable";
  return isIsoCalendarDate(token) ? `Backend built ${token}` : token;
}

function describeEngine(engineId: string): { detail: string } | null {
  switch (engineId) {
    case "fem_cpu_native":
      return { detail: "native MFEM/hypre" };
    case "fem_native_gpu":
      return { detail: "native MFEM/CUDA" };
    case "fem_cpu_baseline_internal":
      return { detail: "Rust FEM baseline" };
    case "fdm_cpu_reference":
      return { detail: "Rust FDM reference" };
    case "fdm_cuda":
      return { detail: "native CUDA" };
    case "fdm_multilayer_cpu_reference":
      return { detail: "Rust multilayer reference" };
    case "fdm_multilayer_cuda":
      return { detail: "native CUDA multilayer" };
    default:
      return { detail: humanizeToken(engineId) };
  }
}

function formatBackendDevice(
  backend: string | null,
  device: string | null,
): string {
  if (isAutoToken(backend) && isAutoToken(device)) return "Runtime auto";

  const backendLabel = backend && !isAutoToken(backend) ? backend.toUpperCase() : "Runtime";
  const deviceLabel = device && !isAutoToken(device) ? device.toUpperCase() : null;

  return deviceLabel
    ? `${backendLabel} ${deviceLabel}`
    : isAutoToken(device)
      ? `${backendLabel} auto`
      : backendLabel;
}

function normalizeToken(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0
    ? value.trim()
    : null;
}

function formatRevision(value: unknown): string | null {
  if (typeof value === "number" && Number.isFinite(value)) {
    return String(value);
  }
  if (typeof value === "string" && value.trim().length > 0) {
    return value.trim();
  }
  return null;
}

function humanizeToken(value: string): string {
  return value.replaceAll(/[-_]+/g, " ");
}

function pendingRuntimeDetail(
  requestedBackend: string | null,
  requestedDevice: string | null,
): string {
  return isAutoToken(requestedBackend) && isAutoToken(requestedDevice)
    ? "selection pending"
    : "resolution pending";
}

function normalizeFallback(
  fallback:
    | StatusBarRunReadback["resolved_fallback"]
    | null
    | undefined,
): { detail: string; title: string } | null {
  if (!fallback?.occurred) return null;
  const original = normalizeToken(fallback.original_engine);
  const target = normalizeToken(fallback.fallback_engine);
  const reason = normalizeToken(fallback.reason);
  const message = normalizeToken(fallback.message);
  const targetLabel = target ? describeEngine(target)?.detail ?? humanizeToken(target) : "fallback";
  const detail = `fallback to ${targetLabel}`;
  const title = [
    original ? `original_engine=${original}` : null,
    target ? `fallback_engine=${target}` : null,
    reason ? `reason=${reason}` : null,
    message ? `message=${message}` : null,
  ]
    .filter(Boolean)
    .join("; ");
  return { detail, title: title || "occurred" };
}

function isAutoToken(value: string | null): boolean {
  return value?.toLowerCase() === "auto";
}

function isIsoCalendarDate(value: string): boolean {
  return /^\d{4}-\d{2}-\d{2}$/.test(value);
}
