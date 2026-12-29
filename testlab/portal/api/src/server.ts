import { createHash, timingSafeEqual } from "node:crypto";
import {
  closeSync,
  createReadStream,
  createWriteStream,
  existsSync,
  fstatSync,
  openSync,
  readFileSync,
  rmSync,
  statSync,
} from "node:fs";
import http, { type IncomingMessage, type ServerResponse } from "node:http";
import path from "node:path";
import { PassThrough, Transform } from "node:stream";
import { pipeline } from "node:stream/promises";

import {
  MAX_SCENARIO_TIMEOUT_S,
  isSafeRelativePath,
  isTargetRefKind,
  type ActorRole,
  type AuthoringClientId,
  type BatchRunRequest,
  type CiIngestRunRequest,
  type CreateCampaignInput,
  type DeclarativeCatalogEntry,
  type DraftCriteriaEvalRequest,
  type ExecutionLane,
  type Mx3ValidBridgeOutput,
  type NodeBuildInventorySnapshot,
  type PortalStreamMessage,
  type ProvisionerCheckoutInfo,
  type ProvisionJobLane,
  type ProvisionJobRecord,
  type ProvisionSlotRecord,
  type ProvisionSlotState,
  type RbacRole,
  type ReconcileAttemptInput,
  type ReferenceArtifactInput,
  type RenderVariantsRequest,
  type ScenarioAssertion,
  type ScenarioDraftInput,
  type ScheduleInput,
  type ScientificReviewKind,
  type StudyVariantConfigRecord,
  type TargetRefKind,
  type TestPipelineInput,
  type TestSuiteInput,
  type UiGuardianPolicy,
  type UiRecorderBackgroundTracking,
  type UiRecorderSealModifier,
  type UiRecorderSessionMode,
  type UiSeedSpec,
  type UiStageSpec,
  type WebGlProfile,
  type WorkerArtifactUploadRequest,
  type WorkerClaimRequest,
  type WorkerCompleteAttemptRequest,
  type WorkerCredentialBinding,
  type WorkerEventBatchRequest,
  type WorkerHeartbeatRequest,
  type WorkerLiveFrameRequest,
  type WorkerLogBatchRequest,
  type WorkerRegisterInput,
  type WorkerStageUpdateRequest,
  resolveCampaignSweep,
} from "@testlab/contracts";
import {
  analyzeMx3Source,
  bridgeOutputToTranslateResponse,
  ConflictError,
  evaluateReleaseQualification,
  ForbiddenError,
  getPlannerCapabilityMatrix,
  isCatalogTier,
  NotFoundError,
  renderVariantPlan,
  resolveStreamArtifactMaxBytes,
  signReleaseQualificationReceipt,
  TestLabError,
  TestLabStore,
  translateMx3WithAstBridge,
  ValidationError,
  type EnqueueRunInput,
} from "@testlab/orchestration";

import {
  AuthController,
  toSecurityAuditContext,
  type AuthenticatedPrincipal,
} from "./auth.js";
import type {
  GitHubIssuesConfig,
  GitHubOAuthConfig,
  GitHubRemoteConfig,
  PortalAuthMode,
} from "./config.js";
import {
  buildReleaseQualificationDossierZip,
  buildScenarioGitExportBundle,
} from "./git-export-bundle.js";
import { GitHubIssuesSync } from "./github-issues.js";
import { GitHubRemoteSync } from "./github-sync.js";
import { HubUpdaterController } from "./hub-updater.js";
import {
  extractClientIp,
  SseConnectionLimiter,
  TokenBucketRateLimiter,
  type PortalRateLimitOptions,
} from "./rate-limit.js";
import {
  buildGpuQuarantinedAlert,
  WebhookAlertDispatcher,
} from "./reconcile-supervisor.js";
import {
  buildSecurityHeaders,
  isAllowedStreamOrigin,
  isFetchMetadataAllowed,
  isRequestHttps,
} from "./security.js";
import {
  compileUiStagesToPlaywrightSpec,
  extractCustomSpecBlocks,
} from "@testlab/playwright/compiler";
import {
  acceptWebSocketUpgrade,
  DEFAULT_MAX_WS_PAYLOAD_BYTES,
  DEFAULT_WORKER_TUNNEL_MAX_WS_PAYLOAD_BYTES,
  rejectWebSocketUpgrade,
  UiRecorderRelayHub,
} from "./ui-recorder-relay.js";

export interface PortalServerOptions {
  readonly store: TestLabStore;
  readonly webDistDir?: string | null;
  readonly workerCredentials?: readonly WorkerCredentialBinding[];
  readonly serverStartedAt?: string;
  readonly provisionerUrl?: string | null;
  readonly provisionerToken?: string | null;
  readonly releaseSigningSecret?: string | null;
  readonly alertWebhookUrl?: string | null;
  readonly alertDispatchImpl?: (payload: unknown) => Promise<void>;
  readonly alertDispatcher?: WebhookAlertDispatcher | null;
  readonly catalogFilePath?: string | null;
  readonly authMode?: PortalAuthMode;
  readonly publicOrigin?: string | null;
  readonly trustProxy?: boolean;
  readonly rateLimits?: PortalRateLimitOptions;
  readonly githubOAuth?: GitHubOAuthConfig | null;
  readonly githubIssues?: GitHubIssuesConfig | null;
  readonly githubRemote?: GitHubRemoteConfig | null;
  readonly githubRemoteSync?: GitHubRemoteSync;
  readonly hubUpdater?: HubUpdaterController;
  readonly catalogEntries?: readonly DeclarativeCatalogEntry[];
  readonly fetchImpl?: typeof fetch;
}

export type FastRpcKind = "translate_mx3" | "git_diff_files";

export interface DispatchFastRpcOptions {
  readonly nodeId?: string | null;
  readonly rpcKind: FastRpcKind;
  readonly payload: Record<string, unknown>;
  readonly timeoutMs?: number;
  readonly priority?: number;
}

const ALL_PROVISION_JOB_LANES: readonly ProvisionJobLane[] = [
  "fast_rpc",
  "cleanup",
  "reconcile",
  "build_up",
];

function isClientDisconnected(req: IncomingMessage, res: ServerResponse): boolean {
  return Boolean(
    (req.destroyed && !req.complete) ||
      req.socket?.destroyed ||
      res.socket?.destroyed ||
      res.destroyed ||
      res.writableEnded ||
      (req as IncomingMessage & { aborted?: boolean }).aborted,
  );
}
const VALID_PROVISION_JOB_LANE_SET: ReadonlySet<string> = new Set(ALL_PROVISION_JOB_LANES);
const VALID_PROVISION_SLOT_STATE_SET: ReadonlySet<string> = new Set<ProvisionSlotState>([
  "empty",
  "preparing",
  "warm_idle",
  "promoting_frontend",
  "leased",
  "resetting",
  "evicting",
  "quarantined_blocked",
]);
const LEGACY_PROVISION_PAYLOAD_KEYS = [
  "worker_id",
  "checkout_id",
  "target_commit",
  "needs_frontend",
  "mode",
  "gpu_access",
  "repo_suite_key",
  "repo_suite_command",
  "repo_suite_image",
  "repo_suite_env",
  "repo_suite_timeout_s",
  "exec_payload",
  "ephemeral_dir",
  "backend_container",
  "attached_network",
  "attached_container",
] as const;

function extractLegacyProvisionPayloadOverlay(payload: Record<string, unknown>): Record<string, unknown> {
  const overlay: Record<string, unknown> = {};
  for (const key of LEGACY_PROVISION_PAYLOAD_KEYS) {
    if (key in payload) {
      overlay[key] = payload[key];
    }
  }
  return overlay;
}

function formatProvisionerJobResponse(record: ProvisionJobRecord): Record<string, unknown> {
  return {
    ...extractLegacyProvisionPayloadOverlay(record.payload),
    ...record,
  };
}

function formatWorkerProvisionJobResponse(record: ProvisionJobRecord): Record<string, unknown> {
  const legacyStatus: "pending" | "running" | "ready" | "failed" =
    record.status === "queued"
      ? "pending"
      : record.status === "claimed"
        ? "running"
        : record.status === "completed"
          ? "ready"
          : "failed";
  return {
    ...extractLegacyProvisionPayloadOverlay(record.payload),
    job_id: record.job_id,
    attempt_id: record.attempt_id,
    node_id: record.node_id,
    lane: record.lane,
    priority: record.priority,
    slot_id: record.slot_id,
    requested_commit_sha: record.requested_commit_sha,
    status: legacyStatus,
    v4_status: record.status,
    result: record.result,
    error: record.error_detail ?? record.error_code ?? null,
    error_code: record.error_code,
    error_detail: record.error_detail,
    created_at: record.created_at,
    updated_at: record.updated_at,
    finished_at: record.finished_at,
  };
}

export async function dispatchFastRpcToProvisioner(
  store: TestLabStore,
  options: DispatchFastRpcOptions,
): Promise<Record<string, unknown>> {
  if (options.rpcKind !== "translate_mx3" && options.rpcKind !== "git_diff_files") {
    throw new ValidationError(`Nieobsługiwany typ fast_rpc: '${String(options.rpcKind)}'.`);
  }
  if (!isPlainRecord(options.payload)) {
    throw new ValidationError("Pole payload dla fast_rpc musi być obiektem JSON.");
  }
  const explicitNodeId =
    typeof options.nodeId === "string" && options.nodeId.trim().length > 0 ? options.nodeId.trim() : null;
  const targetNodeId =
    explicitNodeId ??
    store.listRunnerNodes().find((n) => n.status === "online" && n.capabilities.includes("fast-rpc"))?.node_id ??
    null;
  if (!targetNodeId) {
    throw new TestLabError(
      503,
      "PROVISIONER_OFFLINE",
      "Żadna z połączonych stacji nie zgłasza obsługi fast RPC.",
    );
  }

  let timeoutMs = 15_000;
  if (options.timeoutMs !== undefined) {
    if (typeof options.timeoutMs !== "number" || !Number.isFinite(options.timeoutMs) || options.timeoutMs <= 0) {
      throw new ValidationError("Pole timeoutMs dla fast_rpc musi być dodatnią liczbą milisekund.");
    }
    timeoutMs = Math.min(60_000, Math.max(1, Math.trunc(options.timeoutMs)));
  }

  return new Promise<Record<string, unknown>>((resolve, reject) => {
    let settled = false;
    let jobId: string | null = null;
    let timer: ReturnType<typeof setTimeout> | null = null;

    const cleanup = () => {
      if (timer !== null) {
        clearTimeout(timer);
        timer = null;
      }
      unsubscribe();
    };

    const inspectJob = (candidate?: ProvisionJobRecord | null) => {
      if (settled) return;
      const current = candidate ?? (jobId ? store.getProvisionJob(jobId) : null);
      if (!current) return;
      if (current.status === "completed") {
        settled = true;
        cleanup();
        resolve(current.result ?? {});
      } else if (current.status === "failed" || current.status === "cancelled") {
        settled = true;
        cleanup();
        reject(
          new TestLabError(
            502,
            current.error_code ?? "FAST_RPC_FAILED",
            current.error_detail ?? `Zadanie fast_rpc '${options.rpcKind}' zakończyło się błędem.`,
          ),
        );
      }
    };

    const unsubscribe = store.subscribe((msg: PortalStreamMessage) => {
      if (settled || msg.type !== "worker.updated" || !isPlainRecord(msg.payload)) return;
      if (msg.payload.kind !== "provision_job.updated") return;
      const evtJob = msg.payload.job as ProvisionJobRecord | undefined;
      if (jobId && evtJob && evtJob.job_id !== jobId) return;
      inspectJob(evtJob);
    });

    try {
      const enqueued = store.enqueueProvisionJob({
        node_id: targetNodeId,
        lane: "fast_rpc",
        priority: options.priority ?? 200,
        payload: {
          ...options.payload,
          rpc_kind: options.rpcKind,
        },
      });
      jobId = enqueued.job_id;
    } catch (err) {
      settled = true;
      unsubscribe();
      reject(err);
      return;
    }

    inspectJob();
    if (settled) return;

    timer = setTimeout(() => {
      if (settled) return;
      settled = true;
      unsubscribe();
      const timeoutMsg = `Przekroczono limit czasu (${timeoutMs} ms) oczekiwania na fast_rpc '${options.rpcKind}' na węźle '${targetNodeId}'.`;
      if (jobId) {
        store.cancelProvisionJob(jobId, "FAST_RPC_TIMEOUT", timeoutMsg);
      }
      reject(new TestLabError(504, "FAST_RPC_TIMEOUT", timeoutMsg));
    }, timeoutMs);
    timer.unref?.();
  });
}

const MAX_BODY_BYTES = 2 * 1024 * 1024;
const MAX_ARTIFACT_BODY_BYTES = 128 * 1024 * 1024;

const MIME_TYPES: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "application/javascript; charset=utf-8",
  ".mjs": "application/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".ico": "image/x-icon",
  ".woff2": "font/woff2",
  ".woff": "font/woff",
  ".ttf": "font/ttf",
  ".txt": "text/plain; charset=utf-8",
  ".yaml": "application/yaml; charset=utf-8",
};

const SAFE_INLINE_ARTIFACT_TYPES = new Set<string>([
  "image/png",
  "image/jpeg",
  "image/webp",
  "image/gif",
  "video/webm",
  "video/mp4",
  "text/plain",
  "application/json",
  "application/x-ndjson",
  "text/csv",
  "text/tab-separated-values",
  "application/yaml",
  "text/yaml",
]);

export type ParsedByteRange =
  | { readonly kind: "ignore" }
  | { readonly kind: "unsatisfiable" }
  | { readonly kind: "range"; readonly start: number; readonly end: number };

export function parseSingleByteRange(rangeHeader: string, totalSize: number): ParsedByteRange {
  const trimmed = rangeHeader.trim();
  if (!/^bytes=/i.test(trimmed)) {
    return { kind: "ignore" };
  }
  const spec = trimmed.slice("bytes=".length).trim();
  // RFC 9110: multi-range requests may be answered with a full 200 OK representation.
  if (!spec || spec.includes(",")) {
    return spec.includes(",") ? { kind: "ignore" } : { kind: "unsatisfiable" };
  }
  if (!Number.isInteger(totalSize) || totalSize <= 0) {
    return { kind: "unsatisfiable" };
  }
  const match = /^(\d*)-(\d*)$/.exec(spec);
  if (!match) {
    return { kind: "unsatisfiable" };
  }
  const startStr = match[1] ?? "";
  const endStr = match[2] ?? "";
  if (!startStr && !endStr) {
    return { kind: "unsatisfiable" };
  }
  if (!startStr) {
    // Suffix byte range: bytes=-N (RFC 9110: suffix longer than totalSize serves entire file)
    let suffixBig: bigint;
    try {
      suffixBig = BigInt(endStr);
    } catch {
      return { kind: "unsatisfiable" };
    }
    if (suffixBig <= 0n) {
      return { kind: "unsatisfiable" };
    }
    const totalBig = BigInt(totalSize);
    const start = suffixBig >= totalBig ? 0 : Number(totalBig - suffixBig);
    return { kind: "range", start, end: totalSize - 1 };
  }
  let startBig: bigint;
  try {
    startBig = BigInt(startStr);
  } catch {
    return { kind: "unsatisfiable" };
  }
  const totalBig = BigInt(totalSize);
  if (startBig < 0n || startBig >= totalBig) {
    return { kind: "unsatisfiable" };
  }
  const start = Number(startBig);
  if (!endStr) {
    return { kind: "range", start, end: totalSize - 1 };
  }
  let rawEndBig: bigint;
  try {
    rawEndBig = BigInt(endStr);
  } catch {
    return { kind: "unsatisfiable" };
  }
  if (rawEndBig < startBig) {
    return { kind: "unsatisfiable" };
  }
  const clampedEnd = rawEndBig >= totalBig ? totalSize - 1 : Number(rawEndBig);
  return { kind: "range", start, end: clampedEnd };
}

function safeSecretEquals(a: string, b: string): boolean {
  const bufA = Buffer.from(a, "utf8");
  const bufB = Buffer.from(b, "utf8");
  if (bufA.length !== bufB.length) return false;
  return timingSafeEqual(bufA, bufB);
}

function sanitizeDownloadFilename(relativePath: string): string {
  const base = path.basename(relativePath).replace(/[^a-zA-Z0-9._-]/g, "_");
  return base || "artifact.bin";
}

function drainUnreadRequestBounded(req: IncomingMessage, forceImmediateDestroy = false): Record<string, string> | undefined {
  if (req.complete || req.destroyed) {
    return undefined;
  }
  if (forceImmediateDestroy) {
    return { Connection: "close" };
  }
  const clRaw = req.headers["content-length"];
  const declaredLen = typeof clRaw === "string" ? Number(clRaw) : 0;
  if (Number.isFinite(declaredLen) && declaredLen <= MAX_BODY_BYTES) {
    let drained = 0;
    const onChunk = (chunk: Buffer | string) => {
      drained += Buffer.isBuffer(chunk) ? chunk.length : Buffer.byteLength(chunk);
      if (drained > MAX_BODY_BYTES) {
        req.off("data", onChunk);
        if (!req.destroyed) {
          req.destroy();
        }
      }
    };
    req.on("data", onChunk);
    req.once("end", () => req.off("data", onChunk));
    req.once("close", () => req.off("data", onChunk));
    req.resume();
  }
  return { Connection: "close" };
}

function writeJsonResponse(
  res: ServerResponse,
  statusCode: number,
  body: unknown,
  options: { readonly isHttps?: boolean; readonly extraHeaders?: Record<string, string | string[]> } = {},
): void {
  const payload = JSON.stringify(body);
  res.writeHead(statusCode, {
    ...buildSecurityHeaders({ isHttps: Boolean(options.isHttps) }),
    "Content-Type": "application/json; charset=utf-8",
    "Content-Length": Buffer.byteLength(payload),
    "Cache-Control": "no-store",
    ...(options.extraHeaders ?? {}),
  });
  res.end(payload);
}

function writeNoContentResponse(res: ServerResponse, isHttps = false): void {
  res.writeHead(204, {
    ...buildSecurityHeaders({ isHttps }),
    "Cache-Control": "no-store",
  });
  res.end();
}

async function readJsonBody<T>(req: IncomingMessage, maxBytes = MAX_BODY_BYTES): Promise<T> {
  const chunks: Buffer[] = [];
  let totalBytes = 0;

  for await (const chunk of req) {
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
    totalBytes += buf.length;
    if (totalBytes > maxBytes) {
      throw new TestLabError(
        413,
        "PAYLOAD_TOO_LARGE",
        `Rozmiar żądania przekracza limit ${Math.round(maxBytes / (1024 * 1024))} MiB.`,
      );
    }
    chunks.push(buf);
  }

  const raw = Buffer.concat(chunks).toString("utf8").trim();
  if (!raw) {
    return {} as T;
  }

  try {
    const parsed = JSON.parse(raw) as unknown;
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
      throw new ValidationError("Treść żądania musi być obiektem JSON.", [
        { field: "body", code: "INVALID_JSON_OBJECT", message: "Oczekiwano obiektu JSON." },
      ]);
    }
    return parsed as T;
  } catch (err) {
    if (err instanceof TestLabError) throw err;
    throw new ValidationError("Nieprawidłowy JSON w treści żądania.");
  }
}

function readHeaderString(req: IncomingMessage, name: string): string | null {
  const value = req.headers[name.toLowerCase()];
  if (typeof value === "string" && value.trim().length > 0) {
    return value.trim();
  }
  return null;
}

const VALID_SOLVER_ENGINES = new Set(["fullmag", "mumax3"]);
const VALID_SOLVER_DEVICES = new Set(["cpu", "gpu"]);
const VALID_SOLVER_PRECISIONS = new Set(["single", "double"]);
const VALID_SOLVER_DISCRETIZATIONS = new Set(["fdm", "fdm_multilayer", "fem"]);
const VALID_BASELINE_MODES = new Set(["oracle_mumax3", "baseline_variant", "analytical"]);
const VALID_ASSERTION_KINDS = new Set([
  "ui.visible",
  "ui.text",
  "ui.value",
  "solver.completed",
  "numeric.close",
  "parity.close",
]);

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function validateStudyVariantsPayload(
  rawVariants: unknown,
  options: { readonly required: boolean },
): readonly StudyVariantConfigRecord[] | undefined {
  if (rawVariants === undefined) {
    if (options.required) {
      throw new ValidationError("Pole variants jest wymagane i musi być tablicą wariantów solvera.", [
        { field: "variants", code: "INVALID_VARIANTS", message: "Wymagana tablica variants." },
      ]);
    }
    return undefined;
  }
  if (!Array.isArray(rawVariants)) {
    throw new ValidationError("Pole variants musi być tablicą wariantów solvera.", [
      { field: "variants", code: "INVALID_VARIANTS", message: "Oczekiwano tablicy variants." },
    ]);
  }
  for (let i = 0; i < rawVariants.length; i += 1) {
    const item = rawVariants[i];
    if (!isPlainRecord(item)) {
      throw new ValidationError(`Wariant variants[${i}] musi być obiektem JSON.`, [
        { field: `variants[${i}]`, code: "INVALID_VARIANT", message: "Oczekiwano obiektu wariantu." },
      ]);
    }
    if (typeof item.variant_id !== "string" || item.variant_id.trim().length === 0) {
      throw new ValidationError(`Wariant variants[${i}].variant_id musi być niepustym tekstem.`, [
        { field: `variants[${i}].variant_id`, code: "INVALID_VARIANT_ID", message: "Wymagany niepusty variant_id." },
      ]);
    }
    if (typeof item.label !== "string" || item.label.trim().length === 0) {
      throw new ValidationError(`Wariant variants[${i}].label musi być niepustym tekstem.`, [
        { field: `variants[${i}].label`, code: "INVALID_VARIANT_LABEL", message: "Wymagany niepusty label." },
      ]);
    }
    if (typeof item.enabled !== "boolean") {
      throw new ValidationError(`Wariant variants[${i}].enabled musi być wartością logiczną (boolean).`, [
        { field: `variants[${i}].enabled`, code: "INVALID_VARIANT_ENABLED", message: "Wymagany boolean enabled." },
      ]);
    }
    if (!isPlainRecord(item.spec)) {
      throw new ValidationError(`Wariant variants[${i}].spec musi być obiektem konfiguracji solvera.`, [
        { field: `variants[${i}].spec`, code: "INVALID_VARIANT_SPEC", message: "Wymagany obiekt spec." },
      ]);
    }
    if (typeof item.spec.engine !== "string" || !VALID_SOLVER_ENGINES.has(item.spec.engine)) {
      throw new ValidationError(`Wariant variants[${i}].spec.engine musi mieć wartość 'fullmag' lub 'mumax3'.`, [
        { field: `variants[${i}].spec.engine`, code: "INVALID_SOLVER_ENGINE", message: "Nieobsługiwany silnik solvera." },
      ]);
    }
    if (typeof item.spec.device !== "string" || !VALID_SOLVER_DEVICES.has(item.spec.device)) {
      throw new ValidationError(`Wariant variants[${i}].spec.device musi mieć wartość 'cpu' lub 'gpu'.`, [
        { field: `variants[${i}].spec.device`, code: "INVALID_SOLVER_DEVICE", message: "Nieprawidłowe urządzenie." },
      ]);
    }
    if (typeof item.spec.precision !== "string" || !VALID_SOLVER_PRECISIONS.has(item.spec.precision)) {
      throw new ValidationError(`Wariant variants[${i}].spec.precision musi mieć wartość 'single' lub 'double'.`, [
        { field: `variants[${i}].spec.precision`, code: "INVALID_SOLVER_PRECISION", message: "Nieprawidłowa precyzja." },
      ]);
    }
    if (
      item.spec.discretization !== undefined &&
      item.spec.discretization !== null &&
      (typeof item.spec.discretization !== "string" ||
        !VALID_SOLVER_DISCRETIZATIONS.has(item.spec.discretization))
    ) {
      throw new ValidationError(`Wariant variants[${i}].spec.discretization ma nieprawidłową wartość.`, [
        { field: `variants[${i}].spec.discretization`, code: "INVALID_DISCRETIZATION", message: "Dozwolone: fdm, fdm_multilayer, fem." },
      ]);
    }
    if (
      item.override_script !== undefined &&
      item.override_script !== null &&
      typeof item.override_script !== "string"
    ) {
      throw new ValidationError(`Wariant variants[${i}].override_script musi być tekstem.`, [
        { field: `variants[${i}].override_script`, code: "INVALID_OVERRIDE_SCRIPT", message: "Oczekiwano tekstu override_script." },
      ]);
    }
  }
  return rawVariants as readonly StudyVariantConfigRecord[];
}

function validateSweepPointsPayload(
  rawPoints: unknown,
): readonly { readonly label: string; readonly value: number }[] | undefined {
  if (rawPoints === undefined || rawPoints === null) {
    return undefined;
  }
  if (!Array.isArray(rawPoints)) {
    throw new ValidationError("Pole sweep_points musi być tablicą punktów sweep.", [
      { field: "sweep_points", code: "INVALID_SWEEP_POINTS", message: "Oczekiwano tablicy sweep_points." },
    ]);
  }
  for (let i = 0; i < rawPoints.length; i += 1) {
    const pt = rawPoints[i];
    if (
      !isPlainRecord(pt) ||
      typeof pt.label !== "string" ||
      pt.label.trim().length === 0 ||
      typeof pt.value !== "number" ||
      !Number.isFinite(pt.value)
    ) {
      throw new ValidationError(
        `Punkt sweep_points[${i}] musi mieć niepusty tekst label oraz skończoną liczbę value.`,
        [
          {
            field: `sweep_points[${i}]`,
            code: "INVALID_SWEEP_POINT",
            message: "Wymagane pola label (string) i value (skończona liczba).",
          },
        ],
      );
    }
  }
  return rawPoints as readonly { readonly label: string; readonly value: number }[];
}

function validateDraftCriteriaPayload(raw: unknown): DraftCriteriaEvalRequest {
  if (!isPlainRecord(raw)) {
    throw new ValidationError("Treść żądania musi być obiektem JSON.");
  }
  if (typeof raw.lab_run_id !== "string" || raw.lab_run_id.trim().length === 0) {
    throw new ValidationError("Pole lab_run_id jest wymagane i musi być niepustym tekstem.", [
      { field: "lab_run_id", code: "INVALID_LAB_RUN_ID", message: "Podaj identyfikator uruchomienia lab_run_id." },
    ]);
  }
  if (!Array.isArray(raw.assertions)) {
    throw new ValidationError("Pole assertions musi być tablicą asercji.", [
      { field: "assertions", code: "INVALID_ASSERTIONS", message: "Wymagana tablica assertions." },
    ]);
  }
  for (let i = 0; i < raw.assertions.length; i += 1) {
    const a = raw.assertions[i];
    if (!isPlainRecord(a)) {
      throw new ValidationError(`Asercja assertions[${i}] musi być obiektem JSON.`, [
        { field: `assertions[${i}]`, code: "INVALID_ASSERTION", message: "Oczekiwano obiektu asercji." },
      ]);
    }
    if (typeof a.assertion_id !== "string" || a.assertion_id.trim().length === 0) {
      throw new ValidationError(`Asercja assertions[${i}].assertion_id musi być niepustym tekstem.`, [
        { field: `assertions[${i}].assertion_id`, code: "INVALID_ASSERTION_ID", message: "Wymagany assertion_id." },
      ]);
    }
    if (typeof a.kind !== "string" || !VALID_ASSERTION_KINDS.has(a.kind)) {
      throw new ValidationError(`Asercja assertions[${i}].kind ma nieprawidłową wartość.`, [
        { field: `assertions[${i}].kind`, code: "INVALID_ASSERTION_KIND", message: "Nieznany typ asercji." },
      ]);
    }
    if (a.kind === "numeric.close") {
      if (
        !isPlainRecord(a.actual) ||
        typeof a.actual.field !== "string" ||
        a.actual.field.trim().length === 0
      ) {
        throw new ValidationError(`Asercja assertions[${i}].actual.field jest wymagana.`, [
          { field: `assertions[${i}].actual.field`, code: "INVALID_ACTUAL_FIELD", message: "Wymagane pole actual.field." },
        ]);
      }
      if (
        !isPlainRecord(a.reference) ||
        typeof a.reference.field !== "string" ||
        a.reference.field.trim().length === 0
      ) {
        throw new ValidationError(`Asercja assertions[${i}].reference.field jest wymagana.`, [
          { field: `assertions[${i}].reference.field`, code: "INVALID_REFERENCE_FIELD", message: "Wymagane pole reference.field." },
        ]);
      }
      if (
        typeof a.atol !== "number" ||
        !Number.isFinite(a.atol) ||
        a.atol < 0 ||
        typeof a.rtol !== "number" ||
        !Number.isFinite(a.rtol) ||
        a.rtol < 0
      ) {
        throw new ValidationError(`Asercja assertions[${i}] wymaga skończonych nieujemnych tolerancji atol i rtol.`, [
          { field: `assertions[${i}].atol`, code: "INVALID_TOLERANCE", message: "Nieprawidłowe atol lub rtol." },
        ]);
      }
      if (typeof a.unit !== "string" || a.unit.trim().length === 0) {
        throw new ValidationError(`Asercja assertions[${i}].unit musi być niepustym tekstem.`, [
          { field: `assertions[${i}].unit`, code: "INVALID_UNIT", message: "Wymagana jednostka SI." },
        ]);
      }
    } else if (a.kind === "parity.close") {
      if (
        !isPlainRecord(a.actual) ||
        typeof a.actual.field !== "string" ||
        a.actual.field.trim().length === 0
      ) {
        throw new ValidationError(`Asercja assertions[${i}].actual.field jest wymagana.`, [
          { field: `assertions[${i}].actual.field`, code: "INVALID_ACTUAL_FIELD", message: "Wymagane pole actual.field." },
        ]);
      }
      if (
        !isPlainRecord(a.baseline) ||
        typeof a.baseline.field !== "string" ||
        a.baseline.field.trim().length === 0 ||
        typeof a.baseline.source !== "string" ||
        !VALID_BASELINE_MODES.has(a.baseline.source)
      ) {
        throw new ValidationError(`Asercja assertions[${i}].baseline wymaga poprawnego pola source i field.`, [
          { field: `assertions[${i}].baseline`, code: "INVALID_BASELINE", message: "Wymagane baseline.source i baseline.field." },
        ]);
      }
      if (
        typeof a.atol !== "number" ||
        !Number.isFinite(a.atol) ||
        a.atol < 0 ||
        typeof a.rtol !== "number" ||
        !Number.isFinite(a.rtol) ||
        a.rtol < 0
      ) {
        throw new ValidationError(`Asercja assertions[${i}] wymaga skończonych nieujemnych tolerancji atol i rtol.`, [
          { field: `assertions[${i}].atol`, code: "INVALID_TOLERANCE", message: "Nieprawidłowe atol lub rtol." },
        ]);
      }
      if (typeof a.unit !== "string" || a.unit.trim().length === 0) {
        throw new ValidationError(`Asercja assertions[${i}].unit musi być niepustym tekstem.`, [
          { field: `assertions[${i}].unit`, code: "INVALID_UNIT", message: "Wymagana jednostka SI." },
        ]);
      }
    }
  }
  if (
    raw.inline_references !== undefined &&
    raw.inline_references !== null &&
    !Array.isArray(raw.inline_references)
  ) {
    throw new ValidationError("Pole inline_references musi być tablicą.", [
      { field: "inline_references", code: "INVALID_INLINE_REFERENCES", message: "Oczekiwano tablicy inline_references." },
    ]);
  }
  return {
    lab_run_id: raw.lab_run_id.trim(),
    assertions: raw.assertions as readonly ScenarioAssertion[],
    ...(Array.isArray(raw.inline_references)
      ? { inline_references: raw.inline_references as DraftCriteriaEvalRequest["inline_references"] }
      : {}),
  };
}

function serveStaticFile(
  res: ServerResponse,
  webRoot: string,
  pathname: string,
  isHttps = false,
): boolean {
  const resolvedRoot = path.resolve(webRoot);
  if (!existsSync(resolvedRoot)) {
    return false;
  }

  const normalized = pathname === "/" ? "/index.html" : pathname;
  let candidate = path.resolve(resolvedRoot, `.${normalized}`);

  if (candidate !== resolvedRoot && !candidate.startsWith(`${resolvedRoot}${path.sep}`)) {
    return false;
  }

  if (!existsSync(candidate) || statSync(candidate).isDirectory()) {
    // SPA fallback for client-side routes without file extension.
    if (!path.extname(normalized)) {
      candidate = path.join(resolvedRoot, "index.html");
    } else {
      return false;
    }
  }

  if (!existsSync(candidate)) {
    return false;
  }

  const ext = path.extname(candidate).toLowerCase();
  const contentType = MIME_TYPES[ext] ?? "application/octet-stream";
  const content = readFileSync(candidate);
  const cacheControl =
    normalized.startsWith("/assets/") || normalized.startsWith("/fonts/")
      ? "public, max-age=31536000, immutable"
      : "no-cache";

  res.writeHead(200, {
    ...buildSecurityHeaders({ isHttps, isHtml: ext === ".html" }),
    "Content-Type": contentType,
    "Content-Length": content.length,
    "Cache-Control": cacheControl,
  });
  res.end(content);
  return true;
}

export function createPortalServer(options: PortalServerOptions): http.Server {
  const { store, webDistDir = null } = options;
  const serverStartedAt = options.serverStartedAt ?? new Date().toISOString();
  const publicOrigin = options.publicOrigin ?? null;
  const trustProxy = Boolean(options.trustProxy);
  const authMode: PortalAuthMode = options.authMode ?? "disabled";
  // Never fall back to the public default dev provisioner token in production github_oauth mode.
  const provisionerToken =
    options.provisionerToken?.trim() ||
    (authMode === "disabled" ? "testlab-local-provisioner-token-v1" : null);
  const releaseSigningSecret = options.releaseSigningSecret?.trim() || null;
  const alertDispatcher =
    options.alertDispatcher ??
    new WebhookAlertDispatcher({
      webhookUrl: options.alertWebhookUrl ?? null,
      dispatchImpl: options.alertDispatchImpl
        ? async (payload) => {
            await options.alertDispatchImpl!(payload);
          }
        : null,
      fetchImpl: options.fetchImpl,
    });
  const authStartLimiter = new TokenBucketRateLimiter({
    burst: options.rateLimits?.authStartBurst ?? 20,
    refillPerSec: options.rateLimits?.authStartRefillPerSec ?? 0.5,
  });
  const remoteSyncLimiter = new TokenBucketRateLimiter({
    burst: options.rateLimits?.remoteSyncBurst ?? 10,
    refillPerSec: options.rateLimits?.remoteSyncRefillPerSec ?? 0.2,
  });
  const campaignLimiter = new TokenBucketRateLimiter({
    burst: options.rateLimits?.campaignBurst ?? 30,
    refillPerSec: options.rateLimits?.campaignRefillPerSec ?? 1,
  });
  const sseLimiter = new SseConnectionLimiter(options.rateLimits?.maxSsePerPrincipal ?? 16);
  const resolvePrincipalRateKey = (
    principal: AuthenticatedPrincipal | null,
    req: IncomingMessage,
  ): string => {
    if (principal?.kind === "user" && principal.user) {
      return `user:${principal.user.user_id}`;
    }
    if (principal?.kind === "api_token" && principal.apiToken) {
      return `token:${principal.apiToken.token_id}`;
    }
    return `ip:${extractClientIp(req, trustProxy)}`;
  };
  const resolveAuthenticatedAuthorId = (
    principal: AuthenticatedPrincipal | null,
  ): string | null => {
    if (authMode !== "github_oauth" || !principal) return null;
    return (
      principal.user?.user_id ??
      principal.apiToken?.owner_user_id ??
      principal.actorLogin
    );
  };
  const auth = new AuthController({
    store,
    authMode,
    publicOrigin,
    trustProxy,
    githubOAuth: options.githubOAuth ?? null,
    githubIssuesToken: options.githubIssues?.token ?? null,
    fetchImpl: options.fetchImpl,
    authStartRateLimiter: authStartLimiter,
  });
  const githubRemoteSync =
    options.githubRemoteSync ??
    new GitHubRemoteSync({
      store,
      config: options.githubRemote ?? {
        repo: options.githubIssues?.repo ?? options.githubOAuth?.repo ?? "MateuszZelent/fullmag",
        token: options.githubIssues?.token ?? null,
        syncIntervalS: 60,
      },
      fetchImpl: options.fetchImpl,
      resolveTruncatedDiffViaFastRpc: async (baseSha, headSha) => {
        const rpcRes = await dispatchFastRpcToProvisioner(store, {
          rpcKind: "git_diff_files",
          payload: { base_sha: baseSha, head_sha: headSha },
        });
        const rawFiles = Array.isArray(rpcRes.changed_files)
          ? rpcRes.changed_files
          : Array.isArray(rpcRes.files)
            ? rpcRes.files
            : null;
        return rawFiles ? rawFiles.map((f) => String(f ?? "").trim()).filter(Boolean) : null;
      },
    });
  const githubIssuesSync = new GitHubIssuesSync({
    store,
    config: options.githubIssues ?? null,
    publicOrigin,
    fetchImpl: options.fetchImpl,
    compareCommits: (baseSha, headSha) => githubRemoteSync.compareCommits(baseSha, headSha),
  });
  const hubUpdater =
    options.hubUpdater ??
    new HubUpdaterController({
      store,
      repo: githubRemoteSync.repo,
      serverStartedAt,
      config: {
        enabled: false,
        taskName: null,
        dataRoot: null,
        appDir: null,
        targetBranch: "master",
        buildFilePath: path.resolve(process.cwd(), ".hub-build.json"),
        statusFilePath: path.resolve(process.cwd(), "update-status.json"),
        settingsFilePath: path.resolve(process.cwd(), "update-settings.json"),
        logFilePath: path.resolve(process.cwd(), "updater.log"),
      },
    });
  // Health describes the process that started this server, even if a deployment
  // moves a different build stamp into the same path while it is still running.
  const runningBuild = hubUpdater.readInstalledBuild();
  githubRemoteSync.setOnIngestedRun(async (run) => {
    if (githubIssuesSync.enabled) {
      await githubIssuesSync.onRunCompleted(run, null);
    }
  });
  const catalogByRepoSuiteKey = new Map<string, DeclarativeCatalogEntry>();
  for (const entry of options.catalogEntries ?? []) {
    if (entry.repo_suite_key) {
      catalogByRepoSuiteKey.set(entry.repo_suite_key, entry);
    }
  }

  // Outbound-pull host Provisioner hub (SQLite-persisted 4-lane provision_jobs & provision_slots)
  interface ProvisionExecFile {
    readonly path: string;
    readonly content_base64: string;
  }
  interface ProvisionExecPayload {
    readonly script_rel_path: string;
    readonly files: readonly ProvisionExecFile[];
    readonly env: Readonly<Record<string, string>>;
    readonly timeout_s: number;
  }
  const EXEC_SOLVER_SAFE_ENV_RE =
    /^(?:FULLMAGVALID_[A-Z0-9_]+|TESTLAB_[A-Z0-9_]+|CUDA_VISIBLE_DEVICES|NVIDIA_VISIBLE_DEVICES|PYTHONUNBUFFERED)$/;
  const REPO_SUITE_SAFE_ENV_RE = /^[A-Z_][A-Z0-9_]*$/;
  const isSafeExecRelPath = (rel: string): boolean => {
    if (!rel || rel.length > 260 || rel.includes("\0") || rel.includes("\\") || rel.startsWith("/")) {
      return false;
    }
    const parts = rel.split("/");
    return parts.every((seg) => seg.length > 0 && seg !== "." && seg !== "..");
  };

  const authenticateProvisioner = (req: IncomingMessage): void => {
    const authHeader = readHeaderString(req, "authorization");
    if (authHeader?.startsWith("Bearer ")) {
      const raw = authHeader.slice("Bearer ".length).trim();
      if (provisionerToken && safeSecretEquals(raw, provisionerToken)) {
        return;
      }
      if (auth.hasProvisionerApiToken(raw)) {
        return;
      }
    }
    throw new TestLabError(
      401,
      "PROVISIONER_UNAUTHORIZED",
      "Wymagane poświadczenie hostowego provisionera Fullmaga.",
    );
  };

  const openSseStream = (
    req: IncomingMessage,
    res: ServerResponse,
    filterRunId: string | null,
    isHttps: boolean,
    onClose?: () => void,
    includeSnapshot = true,
  ): void => {
    res.writeHead(200, {
      ...buildSecurityHeaders({ isHttps }),
      "Content-Type": "text/event-stream; charset=utf-8",
      "Cache-Control": "no-cache, no-transform",
      Connection: "keep-alive",
      "X-Accel-Buffering": "no",
    });

    const writeEvent = (eventName: string, data: unknown) => {
      if (res.writableEnded || res.destroyed) return;
      res.write(`event: ${eventName}\ndata: ${JSON.stringify(data)}\n\n`);
    };

    // Initial snapshot so the UI never misses state that changed before EventSource connected.
    if (filterRunId) {
      const run = store.getRun(filterRunId);
      const latestAttempt = run?.attempts[run.attempts.length - 1] ?? null;
      const logs = latestAttempt ? store.listAttemptLogs(latestAttempt.attempt_id, { limit: 1500 }) : [];
      const liveFrame = latestAttempt ? store.getLiveFrame(latestAttempt.attempt_id)?.meta ?? null : null;
      writeEvent("snapshot", {
        type: "snapshot",
        lab_run_id: filterRunId,
        payload: { run, logs, live_frame: liveFrame },
        emitted_at: new Date().toISOString(),
      });
    } else if (includeSnapshot) {
      writeEvent("snapshot", {
        type: "snapshot",
        payload: {
          status: store.getStatusSnapshot(serverStartedAt),
          runs: store.listRunsPage({ limit: 50, view: "summary" }).runs,
          workers: store.listWorkers(),
          nodes: store.listRunnerNodes(),
          remote_master: store.getRemoteRef("master"),
        },
        emitted_at: new Date().toISOString(),
      });
    } else {
      // The portal fetches its own bounded views. Flush headers for EventSource
      // without querying all the runs and their attempt histories again.
      res.write(": connected\n\n");
    }

    const unsubscribe = store.subscribe((msg: PortalStreamMessage) => {
      if (
        msg.type === "worker.updated" &&
        isPlainRecord(msg.payload) &&
        (msg.payload.kind === "provision_job.updated" || msg.payload.kind === "provision_slot.updated")
      ) {
        return;
      }
      if (filterRunId && msg.lab_run_id !== filterRunId) return;
      writeEvent(msg.type, msg);
    });

    const heartbeat = setInterval(() => {
      if (res.writableEnded || res.destroyed) return;
      res.write(": ping\n\n");
    }, 15_000);
    heartbeat.unref();

    let closed = false;
    const cleanup = () => {
      if (closed) return;
      closed = true;
      clearInterval(heartbeat);
      unsubscribe();
      onClose?.();
    };
    req.once("close", cleanup);
    res.once("close", cleanup);
  };

  // Map every configured bearer token to its portal-bound worker identity, type, and allowed environments.
  const credentialByToken = new Map<string, WorkerCredentialBinding>();
  for (const cred of options.workerCredentials ?? []) {
    const token = typeof cred.token === "string" ? cred.token.trim() : "";
    if (!token) continue;
    credentialByToken.set(token, cred);
  }

  const uiRecorderRelayHub = new UiRecorderRelayHub({
    onIdleExpire: (expiredSessionId) => {
      try {
        store.closeUiRecorderSession(expiredSessionId, "closed", {
          actor_kind: "system",
          actor_id: "idle_timeout_reaper",
        });
      } catch {
        // Ignore already-closed or deleted recorder sessions
      }
    },
    onClientActivity: (activeSessionId) => {
      try {
        store.touchUiRecorderSessionLease(activeSessionId);
      } catch {
        // Ignore already-closed or deleted recorder sessions
      }
    },
  });

  const requireUiRecorderPrincipal = (
    req: IncomingMessage,
  ): { readonly principal: AuthenticatedPrincipal; readonly ownerUserId: string } => {
    const principal = auth.resolveOptionalPrincipal(req);
    if (!principal) {
      throw new TestLabError(
        401,
        "AUTH_REQUIRED",
        "Wymagane zalogowanie przez GitHub lub token z zakresem 'ui:recorder'.",
      );
    }
    if (principal.kind === "user") {
      if (principal.rbacRole === "viewer") {
        throw new ForbiddenError("Rola 'viewer' nie posiada uprawnień do nagrywania testów UI.");
      }
      const userId = principal.user?.user_id ?? principal.actorLogin;
      return { principal, ownerUserId: userId };
    }
    if (principal.kind === "api_token" && principal.apiToken) {
      const hasRecorderScope =
        principal.apiToken.scopes.includes("ui:recorder") ||
        principal.apiToken.scopes.includes("operator");
      if (!hasRecorderScope) {
        throw new ForbiddenError(
          "Token API wymaga zakresu 'ui:recorder' lub 'operator' do obsługi sesji rejestratora.",
        );
      }
      const ownerUser = store.getUser(principal.apiToken.owner_user_id);
      if (ownerUser?.rbac_role === "viewer") {
        throw new ForbiddenError("Właściciel tokenu posiada wyłącznie rolę 'viewer'.");
      }
      return { principal, ownerUserId: principal.apiToken.owner_user_id };
    }
    return { principal, ownerUserId: "local-operator" };
  };

  const authenticateWorker = (req: IncomingMessage): WorkerCredentialBinding => {
    const authHeader = readHeaderString(req, "authorization");
    if (!authHeader || !authHeader.startsWith("Bearer ")) {
      throw new TestLabError(
        401,
        "WORKER_UNAUTHORIZED",
        "Wymagane poświadczenie wykonawcy (Authorization: Bearer <token>).",
      );
    }
    const token = authHeader.slice("Bearer ".length).trim();
    const binding = credentialByToken.get(token) ?? auth.resolveDbWorkerCredential(token);
    if (!binding) {
      throw new TestLabError(
        401,
        "WORKER_UNAUTHORIZED",
        "Nieprawidłowe lub nieznane poświadczenie wykonawcy.",
      );
    }
    return binding;
  };

  const assertBoundWorkerIdentity = (
    binding: WorkerCredentialBinding,
    bodyWorkerId: unknown,
    bodyWorkerType?: unknown,
    bodyEnvironmentIds?: readonly string[],
  ): { environment_ids: readonly string[] | undefined } => {
    if (typeof bodyWorkerId !== "string" || bodyWorkerId.trim() !== binding.worker_id) {
      throw new ForbiddenError(
        `Poświadczenie należy do wykonawcy '${binding.worker_id}', nie '${String(bodyWorkerId ?? "")}'.`,
      );
    }
    if (bodyWorkerType !== undefined && bodyWorkerType !== binding.worker_type) {
      throw new ForbiddenError(
        `Poświadczenie '${binding.worker_id}' jest powiązane wyłącznie z typem '${binding.worker_type}'.`,
      );
    }
    const allowedEnvs = binding.allowed_environment_ids ?? [];
    if (allowedEnvs.length > 0) {
      if (Array.isArray(bodyEnvironmentIds) && bodyEnvironmentIds.length > 0) {
        const forbiddenEnv = bodyEnvironmentIds.find((envId) => !allowedEnvs.includes(envId));
        if (forbiddenEnv) {
          throw new ForbiddenError(
            `Wykonawca '${binding.worker_id}' nie ma uprawnień do środowiska '${forbiddenEnv}'.`,
          );
        }
        return { environment_ids: bodyEnvironmentIds };
      }
      return { environment_ids: allowedEnvs };
    }
    return { environment_ids: bodyEnvironmentIds };
  };

  const server = http.createServer((req, res) => {
    void (async () => {
      const isHttps = isRequestHttps(req, trustProxy, publicOrigin);
      const replyJson = (
        statusCode: number,
        body: unknown,
        extraHeaders?: Record<string, string | string[]>,
      ) => writeJsonResponse(res, statusCode, body, { isHttps, extraHeaders });
      const sendJson = (r: ServerResponse, statusCode: number, body: unknown) =>
        writeJsonResponse(r, statusCode, body, { isHttps });
      const sendNoContent = (r: ServerResponse) => writeNoContentResponse(r, isHttps);
      try {
        const method = (req.method ?? "GET").toUpperCase();
        const url = new URL(req.url ?? "/", "http://localhost");
        let pathname: string;
        try {
          pathname = decodeURIComponent(url.pathname);
        } catch {
          replyJson(400, { error: "Nieprawidłowe kodowanie ścieżki URL.", code: "INVALID_URL" });
          return;
        }

        // Enforce Fetch Metadata resource isolation BEFORE authentication (Modern Web Guidance §3.7).
        if (!isFetchMetadataAllowed(req, res, method, pathname)) {
          replyJson(403, {
            error: "Odrzucono nieautoryzowane żądanie cross-site (Fetch Metadata).",
            code: "FETCH_METADATA_FORBIDDEN",
          });
          return;
        }

        // API routes
        if (pathname.startsWith("/api/")) {
          if (method === "GET" && pathname === "/api/health") {
            replyJson(200, {
              status: "ok",
              service: "fullmagvalid-portal",
              schema_version: "testlab/v1",
              auth_mode: authMode,
              github_issues_enabled: githubIssuesSync.enabled,
              started_at: serverStartedAt,
              hub_commit_sha: runningBuild.commit_sha,
              hub_built_at: runningBuild.built_at,
            });
            return;
          }

          if (
            await auth.handleAuthRoute(
              req,
              res,
              method,
              pathname,
              url,
              <T>() => readJsonBody<T>(req),
              replyJson,
            )
          ) {
            return;
          }

          // Strict browser-session admin-only endpoints (never accessible via API tokens).
          if (pathname.startsWith("/api/admin/")) {
            const adminPrincipal = auth.requireAdminSession(req);
            if (pathname.startsWith("/api/admin/hub-update")) {
              if (method === "GET" && pathname === "/api/admin/hub-update/status") {
                replyJson(200, { update: hubUpdater.getStatus() });
                return;
              }
              if (method === "PATCH" && pathname === "/api/admin/hub-update/settings") {
                const body = await readJsonBody<{
                  auto_update_enabled?: unknown;
                  auto_update_only_when_idle?: unknown;
                }>(req);
                const update = hubUpdater.updateSettings({
                  auto_update_enabled:
                    typeof body.auto_update_enabled === "boolean"
                      ? body.auto_update_enabled
                      : undefined,
                  auto_update_only_when_idle:
                    typeof body.auto_update_only_when_idle === "boolean"
                      ? body.auto_update_only_when_idle
                      : undefined,
                });
                replyJson(200, { update });
                return;
              }
              if (method === "POST" && pathname === "/api/admin/hub-update") {
                const update = await hubUpdater.triggerUpdate(adminPrincipal.actorLogin);
                replyJson(202, { update });
                return;
              }
              replyJson(404, { error: "Nieznany endpoint administracyjny Hubu.", code: "NOT_FOUND" });
              return;
            }

            if (method === "GET" && pathname === "/api/admin/users") {
              replyJson(200, { users: store.listUsers() });
              return;
            }

            const adminRolePatchMatch = pathname.match(/^\/api\/admin\/users\/([^/]+)\/role$/);
            if (method === "PATCH" && adminRolePatchMatch) {
              const targetUserId = adminRolePatchMatch[1]!;
              const body = await readJsonBody<{ rbac_role?: unknown; role?: unknown }>(req);
              const rawRole = body.rbac_role ?? body.role;
              if (
                rawRole !== "viewer" &&
                rawRole !== "member" &&
                rawRole !== "scientific_reviewer" &&
                rawRole !== "admin"
              ) {
                throw new ValidationError(
                  "Pole rbac_role musi mieć wartość 'viewer', 'member', 'scientific_reviewer' albo 'admin'.",
                );
              }
              const user = store.setUserRbacRole(
                targetUserId,
                rawRole as RbacRole,
                toSecurityAuditContext(adminPrincipal, req, trustProxy),
              );
              replyJson(200, { user });
              return;
            }

            if (method === "GET" && pathname === "/api/admin/audit-log") {
              const limitRaw = url.searchParams.get("limit");
              const limitParsed =
                limitRaw !== null && limitRaw.trim() !== "" ? Number(limitRaw) : undefined;
              if (limitParsed !== undefined && (!Number.isFinite(limitParsed) || limitParsed < 1)) {
                throw new ValidationError("Parametr limit musi być dodatnią liczbą całkowitą.");
              }
              const entries = store.listSecurityAuditLog({ limit: limitParsed });
              replyJson(200, { entries });
              return;
            }

            if (method === "POST" && pathname === "/api/admin/maintenance/reset-history") {
              const body = await readJsonBody<{ confirm?: unknown }>(req);
              if (body.confirm !== "RESET_EXECUTION_HISTORY") {
                throw new ValidationError(
                  "Wymagane jawne potwierdzenie: { confirm: 'RESET_EXECUTION_HISTORY' }.",
                );
              }
              const report = store.resetExecutionHistory();
              const auditCtx = toSecurityAuditContext(adminPrincipal, req, trustProxy);
              store.appendSecurityAuditLog({
                actor_kind: auditCtx.actor_kind ?? "user",
                actor_id: auditCtx.actor_id ?? adminPrincipal.actorLogin,
                action: "admin.maintenance.reset_history",
                target_type: "database",
                target_id: "execution_history",
                ip_address: auditCtx.ip_address ?? null,
                metadata: {
                  db_size_before_bytes: report.db_size_before_bytes,
                  db_size_after_bytes: report.db_size_after_bytes,
                  removed_artifact_entries: report.removed_artifact_entries,
                  deleted_counts: report.deleted_counts,
                },
              });
              replyJson(200, { ok: true, report });
              return;
            }

            replyJson(404, { error: "Nieznany endpoint administracyjny Hubu.", code: "NOT_FOUND" });
            return;
          }

          if (method === "GET" && pathname === "/api/stream") {
            if (!isAllowedStreamOrigin(req, publicOrigin, trustProxy)) {
              replyJson(403, { error: "Niedozwolony nagłówek Origin dla strumienia SSE.", code: "ORIGIN_FORBIDDEN" });
              return;
            }
            const streamPrincipal = auth.requireViewerPrincipal(req);
            const sseLease = sseLimiter.tryAcquire(resolvePrincipalRateKey(streamPrincipal, req));
            if (!sseLease.allowed) {
              replyJson(
                429,
                {
                  error: "Przekroczono maksymalną liczbę równoległych połączeń SSE na użytkownika/IP.",
                  code: "SSE_CONNECTION_LIMIT_EXCEEDED",
                  retry_after_s: 5,
                },
                { "Retry-After": "5" },
              );
              return;
            }
            openSseStream(req, res, null, isHttps, sseLease.release, url.searchParams.get("snapshot") !== "0");
            return;
          }

          // Provisioner outbound-pull routes use provisioner bearer auth rather than user sessions.
          const isProvisionerMachineRoute =
            pathname === "/api/provisioner/heartbeat" ||
            pathname === "/api/provisioner/claim" ||
            pathname === "/api/provisioner/remote-snapshot" ||
            pathname === "/api/provisioner/slots" ||
            pathname === "/api/provisioner/slots/sync" ||
            pathname === "/api/provisioner/builds/sync" ||
            (method === "GET" && pathname === "/api/provisioner/builds") ||
            /^\/api\/provisioner\/reconcile\/[^/]+\/confirm-clean$/.test(pathname) ||
            /^\/api\/provisioner\/jobs\/[^/]+\/(?:heartbeat|logs|complete)$/.test(pathname);
          const isWorkerMachineRoute = pathname.startsWith("/api/workers/");
          const isWorkerReadOnlyReferenceRoute =
            (method === "GET" || method === "HEAD") &&
            (/^\/api\/studies\/[^/]+\/oracle-reference$/.test(pathname) ||
              pathname === "/api/runs" ||
              /^\/api\/runs\/[^/]+$/.test(pathname) ||
              /^\/api\/attempts\/[^/]+\/artifacts(?:\/.+)?$/.test(pathname));
          const hasValidWorkerToken = (() => {
            if (!isWorkerReadOnlyReferenceRoute) return false;
            try {
              authenticateWorker(req);
              return true;
            } catch {
              return false;
            }
          })();
          const isCiIngestRoute = method === "POST" && pathname === "/api/ingest/runs";
          const isUiRecorderRoute = pathname.startsWith("/api/ui-recorder/");
          const isViewerReadRoute =
            method === "GET" ||
            method === "HEAD" ||
            (method === "POST" &&
              (pathname === "/api/runs/check-cache" ||
                pathname === "/api/remote/resolve" ||
                pathname === "/api/ci/release-qualification/verify"));

          const operatorPrincipal =
            isWorkerMachineRoute ||
            isProvisionerMachineRoute ||
            hasValidWorkerToken ||
            isUiRecorderRoute
              ? null
              : isCiIngestRoute
                ? auth.requireCiIngestPrincipal(req)
                : isViewerReadRoute
                  ? auth.requireViewerPrincipal(req)
                  : auth.requireMemberPrincipal(req);

          if (method === "GET" && pathname === "/api/status") {
            replyJson(200, store.getStatusSnapshot(serverStartedAt));
            return;
          }

          if (method === "GET" && pathname === "/api/nodes") {
            replyJson(200, { nodes: store.listRunnerNodes() });
            return;
          }

          if (method === "GET" && pathname === "/api/remote/status") {
            const refs = store.listRemoteRefs();
            const master = refs.find((r) => r.ref_name === "master") ?? null;
            const branches = refs.filter((r) => r.ref_kind === "branch");
            const prs = refs.filter((r) => r.ref_kind === "pr");
            replyJson(200, {
              repo: githubRemoteSync.repo,
              github_configured: githubRemoteSync.configured,
              master,
              branches,
              prs,
              last_sync: githubRemoteSync.lastSummary,
            });
            return;
          }

          if (method === "POST" && pathname === "/api/remote/sync") {
            const syncDecision = remoteSyncLimiter.consume(
              resolvePrincipalRateKey(operatorPrincipal, req),
            );
            if (!syncDecision.allowed) {
              const closeHdr = drainUnreadRequestBounded(req);
              replyJson(
                429,
                {
                  error: "Przekroczono limit ręcznej synchronizacji z GitHub. Spróbuj ponownie za chwilę.",
                  code: "RATE_LIMITED",
                  retry_after_s: syncDecision.retryAfterSeconds,
                },
                { "Retry-After": String(syncDecision.retryAfterSeconds), ...(closeHdr ?? {}) },
              );
              return;
            }
            const summary = await githubRemoteSync.syncAll();
            const refs = store.listRemoteRefs();
            replyJson(200, {
              summary,
              master: refs.find((r) => r.ref_name === "master") ?? null,
              branches: refs.filter((r) => r.ref_kind === "branch"),
              prs: refs.filter((r) => r.ref_kind === "pr"),
            });
            return;
          }

          if (method === "POST" && pathname === "/api/remote/resolve") {
            const body = await readJsonBody<{
              target_ref_kind?: TargetRefKind | null;
              target_ref?: string | null;
              target_commit?: string | null;
              target_checkout?: string | null;
              target_node_id?: string | null;
              target_dirty?: boolean;
            }>(req);
            const resolved = await githubRemoteSync.resolveTargetRevision(body);
            replyJson(200, { resolved });
            return;
          }

          if (method === "GET" && pathname === "/api/matrix") {
            const limitParam = Number(url.searchParams.get("limit_commits") ?? "12");
            const matrix = store.getRegressionMatrix({
              branch: url.searchParams.get("branch"),
              test_level: url.searchParams.get("test_level"),
              product_area: url.searchParams.get("product_area"),
              purpose: url.searchParams.get("purpose"),
              lane: url.searchParams.get("lane"),
              limit_commits: Number.isFinite(limitParam) ? limitParam : 12,
            });
            replyJson(200, matrix);
            return;
          }

          if (method === "POST" && pathname === "/api/freshness/rerun-impacted") {
            const body = await readJsonBody<{
              ref_name?: string;
              include_never_run?: boolean;
              force_rerun?: boolean;
              scenario_ids?: string[];
              expected_head_sha?: string | null;
            }>(req);
            if (body.scenario_ids !== undefined && (!Array.isArray(body.scenario_ids) ||
                !body.scenario_ids.length || body.scenario_ids.some(id => typeof id !== "string" || !id.trim()))) {
              throw new ValidationError("Wybierz co najmniej jeden scenariusz do ponowienia.");
            }
            if (body.expected_head_sha != null && (typeof body.expected_head_sha !== "string" ||
                !/^[0-9a-f]{40}$/i.test(body.expected_head_sha))) {
              throw new ValidationError("Nieprawidłowa rewizja macierzy.");
            }
            const statuses: Array<"needs_rerun" | "never_run"> = body.include_never_run
              ? ["needs_rerun", "never_run"]
              : ["needs_rerun"];
            const out = store.enqueueImpactedScenarios({
              scenario_ids: body.scenario_ids,
              expected_head_sha: body.expected_head_sha,
              ref_name: body.ref_name ?? "master",
              statuses,
              requested_by: operatorPrincipal?.actorLogin ?? "operator",
              force_rerun: Boolean(body.force_rerun),
            });
            replyJson(202, out);
            return;
          }

          if (method === "POST" && pathname === "/api/ingest/runs") {
            const body = await readJsonBody<CiIngestRunRequest>(req);
            const out = store.ingestExternalReport({
              ...body,
              requested_by: body.requested_by?.trim() || operatorPrincipal?.actorLogin || "github-actions",
            });
            if (!out.deduplicated && githubIssuesSync.enabled) {
              try {
                await githubIssuesSync.onRunCompleted(out.run, null);
              } catch (ghErr) {
                console.error(
                  JSON.stringify({
                    event: "fullmagvalid.github_issues.ingest_sync_error",
                    lab_run_id: out.run.lab_run_id,
                    message: ghErr instanceof Error ? ghErr.message : String(ghErr),
                  }),
                );
              }
            }
            replyJson(out.deduplicated ? 200 : 201, out);
            return;
          }

          if (method === "GET" && pathname === "/api/provisioner/checkouts") {
            const nodes = store.listRunnerNodes();
            const onlineNodes = nodes.filter((n) => n.status === "online");
            if (onlineNodes.length === 0) {
              sendJson(res, 200, {
                available: false,
                reason:
                  "Żaden hostowy agent provisionera Fullmaga nie zgłosił się w ostatnich 45s. Uruchom: node testlab/adapters/fullmag-provisioner/server.mjs",
                checkouts: [],
                nodes,
              });
              return;
            }
            const allCheckouts = onlineNodes.flatMap((n) =>
              n.checkouts.map((c) => ({ ...c, node_id: n.node_id })),
            );
            sendJson(res, 200, {
              available: true,
              main_repo: onlineNodes[0]?.main_repo ?? null,
              checkouts: allCheckouts,
              nodes,
            });
            return;
          }

          if (method === "POST" && pathname === "/api/provisioner/heartbeat") {
            authenticateProvisioner(req);
            const body = await readJsonBody<{
              node_id?: string;
              hostname?: string;
              display_name?: string;
              main_repo?: string;
              checkouts?: ProvisionerCheckoutInfo[];
              capabilities?: string[];
              gpu_available?: boolean;
              gpu_label?: string | null;
              gpu_devices?: Array<{
                uuid: string;
                model: string;
                index?: number | null;
                vram_total_mb?: number | null;
              }>;
            }>(req);
            const nodeId = body.node_id?.trim() || body.hostname?.trim() || "default-node";
            const node = store.upsertRunnerNode({
              node_id: nodeId,
              hostname: body.hostname ?? nodeId,
              display_name: body.display_name ?? body.hostname ?? nodeId,
              main_repo: typeof body.main_repo === "string" ? body.main_repo : null,
              checkouts: Array.isArray(body.checkouts) ? body.checkouts : [],
              capabilities: Array.isArray(body.capabilities) ? body.capabilities : [],
              gpu_available: Boolean(body.gpu_available),
              gpu_label: body.gpu_label ?? null,
              gpu_devices: Array.isArray(body.gpu_devices) ? body.gpu_devices : undefined,
            });
            sendJson(res, 200, {
              ok: true,
              node_id: node.node_id,
              checkouts_count: node.checkouts.length,
              gpu_count: node.gpu_devices?.length ?? 0,
            });
            return;
          }

          if (method === "POST" && pathname === "/api/provisioner/remote-snapshot") {
            authenticateProvisioner(req);
            const body = await readJsonBody<{
              refs?: Array<{
                ref_name: string;
                ref_kind?: "branch" | "pr";
                commit_sha: string;
                commit_date?: string | null;
                commit_title?: string | null;
              }>;
              diffs?: Array<{
                base_sha: string;
                head_sha: string;
                status: "ahead" | "behind" | "diverged" | "identical" | "unknown";
                ahead_by?: number;
                behind_by?: number;
                changed_files: string[];
              }>;
            }>(req);
            const validRefs = (body.refs ?? [])
              .filter((ref) => Boolean(ref?.ref_name && ref?.commit_sha))
              .map((ref) => ({
                ref_name: ref.ref_name,
                ref_kind: (ref.ref_kind === "pr" ? "pr" : "branch") as "branch" | "pr",
                commit_sha: ref.commit_sha,
                commit_date: ref.commit_date ?? null,
                commit_title: ref.commit_title ?? null,
                source: "provisioner_git" as const,
              }));
            const batchRes = store.upsertRemoteRefsBatch(validRefs, { emitEvent: false });
            const refsUpserted = batchRes.upserted;
            const allowedDiffStatuses = new Set(["ahead", "behind", "diverged", "identical", "unknown"]);
            const validDiffs: Array<{
              readonly base_sha: string;
              readonly head_sha: string;
              readonly status: "ahead" | "behind" | "diverged" | "identical" | "unknown";
              readonly ahead_by: number;
              readonly behind_by: number;
              readonly changed_files: readonly string[];
              readonly source: "provisioner_git";
            }> = [];
            for (const diff of body.diffs ?? []) {
              if (!diff?.base_sha || !diff?.head_sha) continue;
              const diffStatus = allowedDiffStatuses.has(String(diff.status ?? ""))
                ? (diff.status as "ahead" | "behind" | "diverged" | "identical" | "unknown")
                : "unknown";
              validDiffs.push({
                base_sha: diff.base_sha,
                head_sha: diff.head_sha,
                status: diffStatus,
                ahead_by: Number(diff.ahead_by ?? 0),
                behind_by: Number(diff.behind_by ?? 0),
                changed_files: Array.isArray(diff.changed_files) ? diff.changed_files : [],
                source: "provisioner_git",
              });
            }
            const diffsUpserted = store.upsertCommitDiffsBatch(validDiffs);
            if (batchRes.changed > 0 || diffsUpserted > 0) {
              store.notifyRemoteUpdated({
                refs_changed: batchRes.changed,
                diffs_changed: diffsUpserted,
                source: "provisioner_git",
              });
            }
            // The agent takes only the first ten pairs. Keep both Hub comparisons ahead
            // of scenario history, including when a partial GitHub response is cached.
            const hubDiffs = hubUpdater.getPendingGitComparisons();
            const history = store.getMissingDiffPairs("master").filter(pair =>
              !hubDiffs.some(hub => hub.base_sha === pair.base_sha && hub.head_sha === pair.head_sha),
            );
            sendJson(res, 200, {
              ok: true,
              refs_upserted: refsUpserted,
              refs_changed: batchRes.changed,
              diffs_upserted: diffsUpserted,
              missing_diffs: [...hubDiffs, ...history],
            });
            return;
          }

          if (method === "POST" && pathname === "/api/provisioner/claim") {
            authenticateProvisioner(req);
            const body = await readJsonBody<{
              node_id?: string;
              claimed_by?: string;
              lanes?: unknown;
              wait_ms?: unknown;
              lease_ttl_s?: unknown;
            }>(req);
            const onlineNodes = store.listRunnerNodes().filter((n) => n.status === "online");
            const claimingNodeId =
              body.node_id?.trim() ||
              url.searchParams.get("node_id")?.trim() ||
              onlineNodes[0]?.node_id ||
              "default-node";
            const claimedBy =
              body.claimed_by?.trim() ||
              url.searchParams.get("claimed_by")?.trim() ||
              `prov-${claimingNodeId}`;

            let lanes: readonly ProvisionJobLane[] = ALL_PROVISION_JOB_LANES;
            if (body.lanes !== undefined) {
              if (!Array.isArray(body.lanes)) {
                throw new ValidationError("Pole lanes musi być tablicą pasów provisionera.");
              }
              const parsedLanes: ProvisionJobLane[] = [];
              for (const item of body.lanes) {
                if (typeof item !== "string" || !VALID_PROVISION_JOB_LANE_SET.has(item)) {
                  throw new ValidationError(`Nieprawidłowy pas zadania provisionera: '${String(item)}'.`);
                }
                parsedLanes.push(item as ProvisionJobLane);
              }
              lanes = parsedLanes;
            } else if (url.searchParams.has("lanes")) {
              const rawQueryLanes = url.searchParams
                .getAll("lanes")
                .flatMap((part) => part.split(","))
                .map((s) => s.trim())
                .filter(Boolean);
              const parsedLanes: ProvisionJobLane[] = [];
              for (const item of rawQueryLanes) {
                if (!VALID_PROVISION_JOB_LANE_SET.has(item)) {
                  throw new ValidationError(`Nieprawidłowy pas zadania provisionera: '${item}'.`);
                }
                parsedLanes.push(item as ProvisionJobLane);
              }
              lanes = parsedLanes;
            }

            let waitMs = 0;
            const rawWait =
              body.wait_ms !== undefined
                ? body.wait_ms
                : url.searchParams.has("wait_ms")
                  ? Number(url.searchParams.get("wait_ms"))
                  : 0;
            if (rawWait !== undefined && rawWait !== null) {
              if (typeof rawWait !== "number" || !Number.isFinite(rawWait) || rawWait < 0) {
                throw new ValidationError("Pole wait_ms musi być liczbą całkowitą z przedziału 0..15000.");
              }
              waitMs = Math.min(15_000, Math.trunc(rawWait));
            }

            let leaseTtlS: number | undefined;
            const rawTtl =
              body.lease_ttl_s !== undefined
                ? body.lease_ttl_s
                : url.searchParams.has("lease_ttl_s")
                  ? Number(url.searchParams.get("lease_ttl_s"))
                  : undefined;
            if (rawTtl !== undefined && rawTtl !== null) {
              if (typeof rawTtl !== "number" || !Number.isFinite(rawTtl) || rawTtl <= 0) {
                throw new ValidationError("Pole lease_ttl_s musi być dodatnią liczbą sekund.");
              }
              leaseTtlS = Math.max(1, Math.trunc(rawTtl));
            }

            if (isClientDisconnected(req, res)) {
              return;
            }
            store.expireStaleProvisionLeases();
            const tryClaim = (): ProvisionJobRecord | null =>
              store.claimNextProvisionJob({
                node_id: claimingNodeId,
                lanes,
                claimed_by: claimedBy,
                lease_ttl_s: leaseTtlS,
              });

            const immediate = tryClaim();
            if (immediate) {
              sendJson(res, 200, { job: formatProvisionerJobResponse(immediate) });
              return;
            }
            if (waitMs <= 0 || lanes.length === 0) {
              sendNoContent(res);
              return;
            }

            const laneFilterSet = new Set<ProvisionJobLane>(lanes);
            const awaitedJob = await new Promise<ProvisionJobRecord | null>((resolve) => {
              let settled = false;
              let timer: ReturnType<typeof setTimeout> | null = null;

              const finish = (job: ProvisionJobRecord | null) => {
                if (settled) return;
                settled = true;
                if (timer !== null) {
                  clearTimeout(timer);
                  timer = null;
                }
                req.off("close", onAbort);
                res.off("close", onAbort);
                unsubscribe();
                resolve(job);
              };

              const onAbort = () => finish(null);

              const unsubscribe = store.subscribe((msg: PortalStreamMessage) => {
                if (settled || res.destroyed || res.writableEnded) return;
                if (msg.type !== "worker.updated" || !isPlainRecord(msg.payload)) return;
                if (msg.payload.kind !== "provision_job.updated") return;
                const evtJob = msg.payload.job as ProvisionJobRecord | undefined;
                if (
                  evtJob &&
                  (evtJob.status !== "queued" ||
                    evtJob.node_id !== claimingNodeId ||
                    !laneFilterSet.has(evtJob.lane))
                ) {
                  return;
                }
                const next = tryClaim();
                if (next) {
                  finish(next);
                }
              });

              req.once("close", onAbort);
              res.once("close", onAbort);

              if (!res.destroyed && !res.writableEnded) {
                const recheck = tryClaim();
                if (recheck) {
                  finish(recheck);
                  return;
                }
              }

              timer = setTimeout(() => finish(null), waitMs);
              timer.unref?.();
            });

            if (res.destroyed || res.writableEnded) {
              return;
            }
            if (!awaitedJob) {
              sendNoContent(res);
              return;
            }
            sendJson(res, 200, { job: formatProvisionerJobResponse(awaitedJob) });
            return;
          }

          const provJobHeartbeatMatch = pathname.match(/^\/api\/provisioner\/jobs\/([^/]+)\/heartbeat$/);
          if (method === "POST" && provJobHeartbeatMatch) {
            authenticateProvisioner(req);
            const jobId = provJobHeartbeatMatch[1]!;
            const existing = store.getProvisionJob(jobId);
            if (!existing) {
              throw new NotFoundError("Nie znaleziono zadania provisionera.");
            }
            const body = await readJsonBody<{
              claimed_by?: string;
              lease_ttl_s?: number;
              log_lines?: unknown;
            }>(req);
            if (body.log_lines !== undefined && !Array.isArray(body.log_lines)) {
              throw new ValidationError("Pole log_lines musi być tablicą ciągów znaków.");
            }
            const claimedBy =
              typeof body.claimed_by === "string" && body.claimed_by.trim().length > 0
                ? body.claimed_by.trim()
                : (existing.claimed_by ?? `prov-${existing.node_id}`);
            const updated = store.heartbeatProvisionJob({
              job_id: jobId,
              claimed_by: claimedBy,
              lease_ttl_s: body.lease_ttl_s,
              log_lines: Array.isArray(body.log_lines)
                ? body.log_lines.map((line) => String(line ?? ""))
                : undefined,
            });
            sendJson(res, 200, { ok: true, job: formatProvisionerJobResponse(updated) });
            return;
          }

          const provJobLogsMatch = pathname.match(/^\/api\/provisioner\/jobs\/([^/]+)\/logs$/);
          if (method === "POST" && provJobLogsMatch) {
            authenticateProvisioner(req);
            const job = store.getProvisionJob(provJobLogsMatch[1]!);
            if (!job) {
              sendJson(res, 404, { error: "Nie znaleziono zadania provisionera.", code: "NOT_FOUND" });
              return;
            }
            const body = await readJsonBody<{
              lines: Array<{ stage_key?: string; stream?: "build" | "system" | "stderr" | "stdout"; line: string }>;
            }>(req);
            const entries = job.attempt_id ? store.appendProvisionerLogs(job.attempt_id, body.lines ?? []) : [];
            sendJson(res, 200, { count: entries.length });
            return;
          }

          const provJobCompleteMatch = pathname.match(/^\/api\/provisioner\/jobs\/([^/]+)\/complete$/);
          if (method === "POST" && provJobCompleteMatch) {
            authenticateProvisioner(req);
            const jobId = provJobCompleteMatch[1]!;
            const existing = store.getProvisionJob(jobId);
            if (!existing) {
              sendJson(res, 404, { error: "Nie znaleziono zadania provisionera.", code: "NOT_FOUND" });
              return;
            }
            const body = await readJsonBody<{
              claimed_by?: string;
              status?: "completed" | "ready" | "failed";
              result?: Record<string, unknown> | null;
              error_code?: string | null;
              error_detail?: string | null;
              error?: string | null;
            }>(req, 16 * 1024 * 1024);
            let normalizedStatus: "completed" | "failed";
            if (body.status === "completed" || body.status === "ready") {
              normalizedStatus = "completed";
            } else if (body.status === "failed") {
              normalizedStatus = "failed";
            } else {
              throw new ValidationError("Pole status musi mieć wartość 'completed' (lub 'ready') albo 'failed'.");
            }
            const claimedBy =
              typeof body.claimed_by === "string" && body.claimed_by.trim().length > 0
                ? body.claimed_by.trim()
                : (existing.claimed_by ?? `prov-${existing.node_id}`);
            const updated = store.completeProvisionJob({
              job_id: jobId,
              claimed_by: claimedBy,
              status: normalizedStatus,
              result: body.result ?? null,
              error_code: body.error_code ?? null,
              error_detail: body.error_detail ?? body.error ?? null,
            });
            sendJson(res, 200, { ok: true, job: formatProvisionerJobResponse(updated) });
            return;
          }

          const provReconcileConfirmMatch = pathname.match(
            /^\/api\/provisioner\/reconcile\/([^/]+)\/confirm-clean$/,
          );
          if (method === "POST" && provReconcileConfirmMatch) {
            authenticateProvisioner(req);
            const attemptId = decodeURIComponent(provReconcileConfirmMatch[1]!);
            const body = await readJsonBody<{
              node_id?: string | null;
              gpu_uuid?: string | null;
              zero_active_compute_pids?: boolean;
              active_compute_pids?: unknown;
              hardware_error?: string | null;
              target_execution_id?: string | null;
              note?: string | null;
            }>(req);

            const activeComputePids = Array.isArray(body.active_compute_pids)
              ? body.active_compute_pids
                  .map((v) => Number(v))
                  .filter((n) => Number.isInteger(n) && n > 0)
              : undefined;
            const zeroActiveComputePids =
              body.zero_active_compute_pids === true &&
              (activeComputePids === undefined || activeComputePids.length === 0);

            const previouslyQuarantined = new Set(
              store.listQuarantinedGpus().map((q) => q.gpu_uuid.toLowerCase()),
            );

            let outcome;
            try {
              outcome = store.confirmProvisionerReconcileClean(attemptId, {
                node_id: body.node_id ?? null,
                gpu_uuid: body.gpu_uuid ?? null,
                zero_active_compute_pids: zeroActiveComputePids,
                active_compute_pids: activeComputePids,
                hardware_error: body.hardware_error ?? null,
                target_execution_id: body.target_execution_id ?? null,
                note: body.note ?? null,
              });
            } catch (confirmErr) {
              for (const q of store.listQuarantinedGpus()) {
                if (!previouslyQuarantined.has(q.gpu_uuid.toLowerCase()) && alertDispatcher.configured) {
                  await alertDispatcher.dispatch(buildGpuQuarantinedAlert(q)).catch((alertErr) => {
                    console.error(
                      JSON.stringify({
                        event: "fullmagvalid.alert_webhook.error",
                        kind: "gpu_quarantined",
                        message: alertErr instanceof Error ? alertErr.message : String(alertErr),
                      }),
                    );
                  });
                }
              }
              throw confirmErr;
            }

            if (outcome.newly_quarantined && outcome.quarantine_record && alertDispatcher.configured) {
              await alertDispatcher
                .dispatch(buildGpuQuarantinedAlert(outcome.quarantine_record))
                .catch((alertErr) => {
                  console.error(
                    JSON.stringify({
                      event: "fullmagvalid.alert_webhook.error",
                      kind: "gpu_quarantined",
                      message: alertErr instanceof Error ? alertErr.message : String(alertErr),
                    }),
                  );
                });
            }

            sendJson(res, 200, { ok: true, ...outcome });
            return;
          }

          if (method === "POST" && pathname === "/api/provisioner/slots/sync") {
            authenticateProvisioner(req);
            const body = await readJsonBody<Record<string, unknown>>(req);
            const defaultNodeId = typeof body.node_id === "string" ? body.node_id.trim() : "";
            const rawSlots: unknown[] = Array.isArray(body.slots)
              ? body.slots
              : isPlainRecord(body.slot)
                ? [body.slot]
                : typeof body.slot_id === "string"
                  ? [body]
                  : (() => {
                      throw new ValidationError("Wymagane pole slots (tablica) lub obiekt slot.");
                    })();
            const now = new Date().toISOString();
            const normalizedSlots: ProvisionSlotRecord[] = [];
            for (let i = 0; i < rawSlots.length; i += 1) {
              const raw = rawSlots[i];
              if (!isPlainRecord(raw)) {
                throw new ValidationError(`Element slots[${i}] musi być obiektem JSON.`);
              }
              const slotNodeId =
                typeof raw.node_id === "string" && raw.node_id.trim().length > 0
                  ? raw.node_id.trim()
                  : defaultNodeId;
              const slotId = typeof raw.slot_id === "string" ? raw.slot_id.trim() : "";
              const composeProject =
                typeof raw.compose_project === "string" && raw.compose_project.trim().length > 0
                  ? raw.compose_project.trim()
                  : slotId
                    ? `fullmag-worktree-${slotId}`
                    : "";
              const stateStr = typeof raw.state === "string" ? raw.state.trim() : "";
              if (!VALID_PROVISION_SLOT_STATE_SET.has(stateStr)) {
                throw new ValidationError(`Nieprawidłowy stan slotu slots[${i}].state: '${stateStr}'.`);
              }
              normalizedSlots.push({
                node_id: slotNodeId,
                slot_id: slotId,
                compose_project: composeProject,
                state: stateStr as ProvisionSlotState,
                current_commit_sha:
                  typeof raw.current_commit_sha === "string" ? raw.current_commit_sha : null,
                frontend_ready: raw.frontend_ready === true || raw.frontend_ready === 1,
                leased_attempt_id:
                  typeof raw.leased_attempt_id === "string" ? raw.leased_attempt_id : null,
                leased_recorder_session_id:
                  typeof raw.leased_recorder_session_id === "string"
                    ? raw.leased_recorder_session_id
                    : null,
                free_disk_bytes:
                  typeof raw.free_disk_bytes === "number" && Number.isFinite(raw.free_disk_bytes)
                    ? raw.free_disk_bytes
                    : null,
                block_reason: typeof raw.block_reason === "string" ? raw.block_reason : null,
                updated_at: typeof raw.updated_at === "string" && raw.updated_at.trim() ? raw.updated_at : now,
              });
            }
            const upserted = store.upsertProvisionSlotsBatch(normalizedSlots);
            sendJson(res, 200, { ok: true, slots: upserted });
            return;
          }

          if (method === "GET" && pathname === "/api/provisioner/slots") {
            const authHeader = readHeaderString(req, "authorization");
            if (authHeader) {
              let authorizedByProvisioner = false;
              try {
                authenticateProvisioner(req);
                authorizedByProvisioner = true;
              } catch (provErr) {
                const rawBearer = authHeader.startsWith("Bearer ")
                  ? authHeader.slice("Bearer ".length).trim()
                  : "";
                if (rawBearer && store.resolveApiToken(rawBearer)) {
                  auth.requireAuthenticatedPrincipal(req);
                  authorizedByProvisioner = true;
                }
                if (!authorizedByProvisioner) {
                  throw provErr;
                }
              }
            } else {
              auth.requireAuthenticatedPrincipal(req);
            }
            const nodeIdParam = url.searchParams.get("node_id")?.trim() || undefined;
            sendJson(res, 200, { slots: store.listProvisionSlots(nodeIdParam) });
            return;
          }

          if (method === "POST" && pathname === "/api/provisioner/builds/sync") {
            authenticateProvisioner(req);
            const body = await readJsonBody<NodeBuildInventorySnapshot>(req);
            const saved = store.upsertNodeBuildInventory(body);
            sendJson(res, 200, { ok: true, inventory: saved });
            return;
          }

          if (method === "GET" && pathname === "/api/provisioner/builds") {
            const authHeader = readHeaderString(req, "authorization");
            if (authHeader) {
              let authorizedByProvisioner = false;
              try {
                authenticateProvisioner(req);
                authorizedByProvisioner = true;
              } catch (provErr) {
                const rawBearer = authHeader.startsWith("Bearer ")
                  ? authHeader.slice("Bearer ".length).trim()
                  : "";
                if (rawBearer && store.resolveApiToken(rawBearer)) {
                  auth.requireAuthenticatedPrincipal(req);
                  authorizedByProvisioner = true;
                }
                if (!authorizedByProvisioner) {
                  throw provErr;
                }
              }
            } else {
              auth.requireAuthenticatedPrincipal(req);
            }
            const nodeIdParam = url.searchParams.get("node_id")?.trim() || undefined;
            sendJson(res, 200, {
              slots: store.listProvisionSlots(nodeIdParam),
              inventories: store.listNodeBuildInventories(nodeIdParam),
              max_built_versions_default: 3,
            });
            return;
          }

          const evictSlotMatch = pathname.match(/^\/api\/provisioner\/slots\/([^/]+)\/evict$/);
          if (method === "POST" && evictSlotMatch) {
            const adminPrincipal = auth.requireAdminSession(req);
            const slotId = decodeURIComponent(evictSlotMatch[1]!).trim();
            if (!/^valid-slot-[1-9][0-9]*$/.test(slotId)) {
              throw new ValidationError(`Nieprawidłowy identyfikator slotu: '${slotId}'.`);
            }
            const body = await readJsonBody<{ node_id?: string | null; reason?: string | null }>(req);
            const allSlots = store.listProvisionSlots(body.node_id?.trim() || undefined);
            const matchedSlots = allSlots.filter((s) => s.slot_id === slotId);
            const requestedNodeId = body.node_id?.trim() || (matchedSlots.length === 1 ? matchedSlots[0]!.node_id : "");
            if (!requestedNodeId) {
              throw new ValidationError("Podaj pole node_id stacji dla zwalnianego slotu.");
            }
            if (!store.nodeExistsForAdminAction(requestedNodeId)) {
              throw new NotFoundError(`Nie znaleziono zarejestrowanej stacji '${requestedNodeId}'.`);
            }
            const slotRecord = matchedSlots.find((s) => s.node_id === requestedNodeId);
            if (
              slotRecord &&
              (slotRecord.state === "leased" ||
                slotRecord.state === "preparing" ||
                slotRecord.state === "promoting_frontend" ||
                slotRecord.state === "resetting" ||
                slotRecord.state === "evicting")
            ) {
              throw new ConflictError(
                `Slot '${slotId}' na stacji '${requestedNodeId}' jest obecnie zajęty (${slotRecord.state}).`,
              );
            }
            const existingEvict = store.findActiveAdminCleanupProvisionJob(
              requestedNodeId,
              "evict_slot",
              slotId,
            );
            if (existingEvict) {
              sendJson(res, 202, {
                ok: true,
                deduplicated: true,
                job: formatProvisionerJobResponse(existingEvict),
              });
              return;
            }
            const evictReason = body.reason?.trim() || "manual_ui_evict";
            const job = store.enqueueProvisionJob({
              node_id: requestedNodeId,
              lane: "cleanup",
              priority: 90,
              slot_id: slotId,
              payload: {
                mode: "cleanup",
                action: "evict_slot",
                slot_id: slotId,
                reason: evictReason,
                requested_by: adminPrincipal.actorLogin,
              },
            });
            const auditCtx = toSecurityAuditContext(adminPrincipal, req, trustProxy);
            store.appendSecurityAuditLog({
              actor_kind: auditCtx.actor_kind ?? "user",
              actor_id: auditCtx.actor_id ?? adminPrincipal.actorLogin,
              action: "provisioner.slot.evict_requested",
              target_type: "provision_slot",
              target_id: `${requestedNodeId}:${slotId}`,
              ip_address: auditCtx.ip_address ?? null,
              metadata: {
                node_id: requestedNodeId,
                slot_id: slotId,
                job_id: job.job_id,
                reason: evictReason,
              },
            });
            sendJson(res, 202, { ok: true, job: formatProvisionerJobResponse(job) });
            return;
          }

          if (method === "POST" && pathname === "/api/provisioner/builds/cleanup") {
            const adminPrincipal = auth.requireAdminSession(req);
            const body = await readJsonBody<{
              node_id?: string | null;
              max_built_versions?: number | null;
            }>(req);
            const onlineNodes = store.listRunnerNodes().filter((n) => n.status === "online");
            const requestedNodeId = body.node_id?.trim() || onlineNodes[0]?.node_id || "";
            if (!requestedNodeId) {
              throw new ValidationError("Brak dostępnej stacji online do wykonania sprzątania pamięci podręcznej.");
            }
            if (!store.nodeExistsForAdminAction(requestedNodeId)) {
              throw new NotFoundError(`Nie znaleziono zarejestrowanej stacji '${requestedNodeId}'.`);
            }
            let maxBuiltVersions: number | undefined;
            if (body.max_built_versions !== undefined && body.max_built_versions !== null) {
              if (
                typeof body.max_built_versions !== "number" ||
                !Number.isFinite(body.max_built_versions) ||
                body.max_built_versions < 1 ||
                body.max_built_versions > 8
              ) {
                throw new ValidationError("Pole max_built_versions musi być liczbą całkowitą z zakresu 1..8.");
              }
              maxBuiltVersions = Math.trunc(body.max_built_versions);
            }
            const existingCleanup = store.findActiveAdminCleanupProvisionJob(
              requestedNodeId,
              "cleanup_build_cache",
            );
            if (existingCleanup) {
              sendJson(res, 202, {
                ok: true,
                deduplicated: true,
                job: formatProvisionerJobResponse(existingCleanup),
              });
              return;
            }
            const job = store.enqueueProvisionJob({
              node_id: requestedNodeId,
              lane: "cleanup",
              priority: 80,
              payload: {
                mode: "cleanup",
                action: "cleanup_build_cache",
                ...(maxBuiltVersions !== undefined ? { max_built_versions: maxBuiltVersions } : {}),
                requested_by: adminPrincipal.actorLogin,
              },
            });
            const auditCtx = toSecurityAuditContext(adminPrincipal, req, trustProxy);
            store.appendSecurityAuditLog({
              actor_kind: auditCtx.actor_kind ?? "user",
              actor_id: auditCtx.actor_id ?? adminPrincipal.actorLogin,
              action: "provisioner.build_cache.cleanup_requested",
              target_type: "node_build_inventory",
              target_id: requestedNodeId,
              ip_address: auditCtx.ip_address ?? null,
              metadata: {
                node_id: requestedNodeId,
                job_id: job.job_id,
                max_built_versions: maxBuiltVersions ?? 3,
              },
            });
            sendJson(res, 202, { ok: true, job: formatProvisionerJobResponse(job) });
            return;
          }

          if (method === "GET" && pathname === "/api/environments") {
            sendJson(res, 200, { environments: store.listEnvironments() });
            return;
          }

          if (method === "GET" && pathname === "/api/events") {
            const limitParam = Number(url.searchParams.get("limit") ?? "50");
            const limit = Number.isFinite(limitParam) ? limitParam : 50;
            sendJson(res, 200, { events: store.listRecentEvents(limit) });
            return;
          }

          // Scenarios & drafts
          if (method === "GET" && pathname === "/api/scenarios") {
            const includeFreshness =
              url.searchParams.get("include_freshness") === "1" ||
              url.searchParams.get("include_freshness") === "true";
            const includeArchivedParam = url.searchParams.get("include_archived");
            const includeArchived =
              includeArchivedParam === "0" || includeArchivedParam === "false"
                ? false
                : includeArchivedParam === "1" || includeArchivedParam === "true"
                  ? true
                  : undefined;
            const scenarios = store.listScenarios({
              mode: url.searchParams.get("mode"),
              status: url.searchParams.get("status"),
              q: url.searchParams.get("q"),
              test_level: url.searchParams.get("test_level"),
              purpose: url.searchParams.get("purpose"),
              product_area: url.searchParams.get("product_area"),
              evidence_tier: url.searchParams.get("evidence_tier"),
              execution_adapter: url.searchParams.get("execution_adapter"),
              requested_lane: url.searchParams.get("requested_lane"),
              catalog_tier: url.searchParams.get("catalog_tier"),
              include_archived: includeArchived,
              include_freshness: includeFreshness,
              ref_name: url.searchParams.get("ref_name"),
            });
            sendJson(res, 200, { scenarios });
            return;
          }

          if (method === "POST" && pathname === "/api/scenarios") {
            const rawBody = await readJsonBody<ScenarioDraftInput & { catalog_managed?: unknown }>(req);
            const { catalog_managed: rawCatalogManaged, ...body } = rawBody;
            if (body.catalog_tier !== undefined && !isCatalogTier(body.catalog_tier)) {
              throw new ValidationError(
                "Nieprawidłowa wartość catalog_tier (dozwolone: exploratory, pr_gate, release_gate).",
              );
            }
            const auditCtx = toSecurityAuditContext(operatorPrincipal, req, trustProxy);
            const requestsProtectedTier =
              body.catalog_tier === "pr_gate" || body.catalog_tier === "release_gate";
            if (
              authMode === "github_oauth" &&
              (requestsProtectedTier || rawCatalogManaged === true) &&
              operatorPrincipal?.rbacRole !== "admin"
            ) {
              store.appendSecurityAuditLog({
                actor_kind: auditCtx.actor_kind ?? "system",
                actor_id: auditCtx.actor_id ?? "anonymous",
                action: "scenario.catalog_tier_mutation_denied",
                target_type: "scenario",
                target_id: typeof body.scenario_id === "string" ? body.scenario_id : null,
                ip_address: auditCtx.ip_address ?? null,
                metadata: {
                  operation: "create_scenario",
                  requested_catalog_tier: body.catalog_tier ?? null,
                  requested_catalog_managed: rawCatalogManaged === true,
                  rbac_role: operatorPrincipal?.rbacRole ?? null,
                },
              });
              throw new ForbiddenError(
                "Tworzenie scenariusza w warstwie 'pr_gate' lub 'release_gate' (oraz modyfikacja catalog_managed) wymaga roli 'admin'.",
              );
            }
            const boundAuthor = resolveAuthenticatedAuthorId(operatorPrincipal);
            const effectiveDraft: ScenarioDraftInput = boundAuthor ? { ...body, author: boundAuthor } : body;
            const idemKey = readHeaderString(req, "idempotency-key");
            const scenario = store.createScenarioDraft(effectiveDraft, idemKey, { audit: auditCtx });
            // A replay of this request still created v1 even when other authors
            // have since added versions to the same scenario.
            const version = scenario.versions.find(item => item.version_number === 1);
            if (!version) throw new Error("Brak pierwszej wersji utworzonego scenariusza.");
            const card_url = `/?scenario=${encodeURIComponent(scenario.scenario_id)}&version=${encodeURIComponent(version.version_id)}`;
            sendJson(res, 201, { scenario, version, card_url });
            return;
          }

          const scenarioHistoryMatch = pathname.match(/^\/api\/scenarios\/([^/]+)\/history$/);
          if (method === "GET" && scenarioHistoryMatch) {
            const limitParam = Number(url.searchParams.get("limit") ?? "50");
            const offsetParam = Number(url.searchParams.get("offset") ?? "0");
            const includeDirtyParam = url.searchParams.get("include_dirty");
            const history = store.listScenarioHistory(scenarioHistoryMatch[1]!, {
              sort: url.searchParams.get("sort"),
              direction: url.searchParams.get("direction"),
              branch: url.searchParams.get("branch"),
              commit: url.searchParams.get("commit"),
              verdict: url.searchParams.get("verdict"),
              lane: url.searchParams.get("lane"),
              environment_id: url.searchParams.get("environment_id"),
              include_dirty:
                includeDirtyParam === "0" || includeDirtyParam === "false" ? false : true,
              limit: limitParam,
              offset: offsetParam,
            });
            sendJson(res, 200, history);
            return;
          }

          const scenarioRegressionMatch = pathname.match(
            /^\/api\/scenarios\/([^/]+)\/regression-summary$/,
          );
          if (method === "GET" && scenarioRegressionMatch) {
            const summary = store.getScenarioRegressionSummary(scenarioRegressionMatch[1]!, {
              branch: url.searchParams.get("branch"),
              environment_id: url.searchParams.get("environment_id"),
              lane: url.searchParams.get("lane"),
            });
            sendJson(res, 200, { summary });
            return;
          }

          const scenarioFreshnessMatch = pathname.match(/^\/api\/scenarios\/([^/]+)\/freshness$/);
          if (method === "GET" && scenarioFreshnessMatch) {
            const refName = url.searchParams.get("ref_name") || "master";
            const freshness = store.getScenarioFreshness(scenarioFreshnessMatch[1]!, refName);
            if (!freshness) {
              sendJson(res, 404, { error: "Nie znaleziono scenariusza.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { freshness });
            return;
          }

          const scenarioMatch = pathname.match(/^\/api\/scenarios\/([^/]+)$/);
          if (method === "GET" && scenarioMatch) {
            const scenario = store.getScenario(scenarioMatch[1]!);
            if (!scenario) {
              sendJson(res, 404, { error: "Nie znaleziono scenariusza.", code: "NOT_FOUND" });
              return;
            }
            const refName = url.searchParams.get("ref_name") || "master";
            const freshness = store.getScenarioFreshness(scenario.scenario_id, refName);
            sendJson(res, 200, { scenario: { ...scenario, freshness } });
            return;
          }

          if (method === "DELETE" && scenarioMatch) {
            const adminPrincipal = auth.requireAdminSession(req);
            const deleted = store.deleteScenario(
              scenarioMatch[1]!,
              toSecurityAuditContext(adminPrincipal, req, trustProxy),
            );
            sendJson(res, 200, deleted);
            return;
          }

          const scenarioArchiveMatch = pathname.match(/^\/api\/scenarios\/([^/]+)\/archive$/);
          if (method === "POST" && scenarioArchiveMatch) {
            const adminPrincipal = auth.requireAdminSession(req);
            const scenario = store.archiveScenario(
              scenarioArchiveMatch[1]!,
              adminPrincipal.user?.user_id ?? adminPrincipal.actorLogin,
              toSecurityAuditContext(adminPrincipal, req, trustProxy),
            );
            replyJson(200, { scenario });
            return;
          }

          const scenarioActivateMatch = pathname.match(/^\/api\/scenarios\/([^/]+)\/activate$/);
          if (method === "POST" && scenarioActivateMatch) {
            const scenarioId = scenarioActivateMatch[1]!;
            const body = await readJsonBody<{
              version_id?: string;
              actor?: string;
              actor_role?: ActorRole;
              expected_previous_version_id?: string | null;
              criteria_review_approved?: boolean;
              reason?: string | null;
            }>(req);
            const targetVersionId =
              typeof body.version_id === "string" ? body.version_id.trim() : "";
            if (!targetVersionId) {
              throw new ValidationError("Wymagane pole version_id do aktywacji wersji scenariusza.");
            }
            const targetVersion = store.getVersion(targetVersionId);
            if (!targetVersion || targetVersion.scenario_id !== scenarioId) {
              throw new NotFoundError(
                `Wersja '${targetVersionId}' nie należy do scenariusza '${scenarioId}'.`,
              );
            }
            const headerRole = readHeaderString(req, "x-testlab-role") as ActorRole | null;
            const effectiveActor =
              authMode === "github_oauth" && operatorPrincipal
                ? operatorPrincipal.actorLogin
                : body.actor;
            const effectiveRole: ActorRole =
              authMode === "github_oauth" && operatorPrincipal
                ? operatorPrincipal.isAdmin
                  ? "admin"
                  : "activator"
                : (body.actor_role ?? headerRole ?? "activator");
            const { scenario, activation } = store.activateScenarioVersion(
              targetVersionId,
              {
                ...body,
                actor: effectiveActor,
                actor_role: effectiveRole,
                actor_rbac_role:
                  authMode === "github_oauth" && operatorPrincipal
                    ? operatorPrincipal.rbacRole
                    : undefined,
              },
              toSecurityAuditContext(operatorPrincipal, req, trustProxy),
            );
            sendJson(res, 200, { scenario, activation });
            return;
          }

          const scenarioExportGitMatch = pathname.match(
            /^\/api\/scenarios\/([^/]+)\/export-git-bundle$/,
          );
          if (method === "POST" && scenarioExportGitMatch) {
            const body = await readJsonBody<{
              version_id?: string | null;
              target_tier?: "pr_gate" | "release_gate";
            }>(req);
            const bundle = buildScenarioGitExportBundle(store, scenarioExportGitMatch[1]!, {
              version_id: body.version_id ?? null,
              target_tier: body.target_tier,
              catalogFilePath: options.catalogFilePath ?? null,
            });
            replyJson(200, bundle);
            return;
          }

          const scenarioVersionsMatch = pathname.match(/^\/api\/scenarios\/([^/]+)\/versions$/);
          if (method === "POST" && scenarioVersionsMatch) {
            const scenarioId = scenarioVersionsMatch[1]!;
            const rawBody = await readJsonBody<
              Omit<ScenarioDraftInput, "scenario_id"> & { catalog_managed?: unknown }
            >(req);
            const { catalog_managed: rawCatalogManaged, ...body } = rawBody;
            if (body.catalog_tier !== undefined && !isCatalogTier(body.catalog_tier)) {
              throw new ValidationError(
                "Nieprawidłowa wartość catalog_tier (dozwolone: exploratory, pr_gate, release_gate).",
              );
            }
            const existingScenario = store.getScenario(scenarioId);
            if (!existingScenario) {
              throw new NotFoundError(`Nie znaleziono scenariusza '${scenarioId}'.`);
            }
            const auditCtx = toSecurityAuditContext(operatorPrincipal, req, trustProxy);
            const tierChanged =
              body.catalog_tier !== undefined && body.catalog_tier !== existingScenario.catalog_tier;
            const managedMutationAttempted =
              rawCatalogManaged !== undefined && rawCatalogManaged !== existingScenario.catalog_managed;
            if (
              authMode === "github_oauth" &&
              (tierChanged || managedMutationAttempted) &&
              operatorPrincipal?.rbacRole !== "admin"
            ) {
              store.appendSecurityAuditLog({
                actor_kind: auditCtx.actor_kind ?? "system",
                actor_id: auditCtx.actor_id ?? "anonymous",
                action: "scenario.catalog_tier_mutation_denied",
                target_type: "scenario",
                target_id: scenarioId,
                ip_address: auditCtx.ip_address ?? null,
                metadata: {
                  operation: "create_version",
                  previous_catalog_tier: existingScenario.catalog_tier,
                  requested_catalog_tier: body.catalog_tier ?? null,
                  previous_catalog_managed: existingScenario.catalog_managed,
                  requested_catalog_managed: rawCatalogManaged ?? null,
                  rbac_role: operatorPrincipal?.rbacRole ?? null,
                },
              });
              throw new ForbiddenError(
                "Zmiana warstwy catalog_tier lub flagi catalog_managed istniejącego scenariusza wymaga roli 'admin'.",
              );
            }
            const boundAuthor = resolveAuthenticatedAuthorId(operatorPrincipal);
            const effectiveBody = boundAuthor ? { ...body, author: boundAuthor } : body;
            const idemKey = readHeaderString(req, "idempotency-key");
            const { scenario, version, reused } = store.createScenarioVersion(
              scenarioId,
              effectiveBody,
              idemKey,
              {
                actor_rbac_role: operatorPrincipal?.rbacRole,
                audit: auditCtx,
              },
            );
            const card_url = `/?scenario=${encodeURIComponent(scenario.scenario_id)}&version=${encodeURIComponent(version.version_id)}`;
            sendJson(res, reused ? 200 : 201, { scenario, version, reused, card_url });
            return;
          }

          const scenarioRollbackMatch = pathname.match(/^\/api\/scenarios\/([^/]+)\/rollback$/);
          if (method === "POST" && scenarioRollbackMatch) {
            const body = await readJsonBody<{
              target_version_id?: string | null;
              expected_previous_version_id?: string | null;
              actor?: string;
              actor_role?: ActorRole;
              reason?: string | null;
            }>(req);
            const headerRole = readHeaderString(req, "x-testlab-role") as ActorRole | null;
            const effectiveActor =
              authMode === "github_oauth" && operatorPrincipal
                ? operatorPrincipal.actorLogin
                : body.actor;
            const effectiveRole: ActorRole =
              authMode === "github_oauth" && operatorPrincipal
                ? operatorPrincipal.isAdmin
                  ? "admin"
                  : "activator"
                : (body.actor_role ?? headerRole ?? "activator");
            const { scenario, activation } = store.rollbackScenarioVersion(
              scenarioRollbackMatch[1]!,
              {
                ...body,
                actor: effectiveActor,
                actor_role: effectiveRole,
                actor_rbac_role:
                  authMode === "github_oauth" && operatorPrincipal
                    ? operatorPrincipal.rbacRole
                    : undefined,
              },
              toSecurityAuditContext(operatorPrincipal, req, trustProxy),
            );
            sendJson(res, 200, { scenario, activation });
            return;
          }

          const scenarioActivationsMatch = pathname.match(/^\/api\/scenarios\/([^/]+)\/activations$/);
          if (method === "GET" && scenarioActivationsMatch) {
            sendJson(res, 200, {
              activations: store.listVersionActivations(scenarioActivationsMatch[1]!),
            });
            return;
          }

          // Authoring / demonstration sessions
          if (method === "GET" && pathname === "/api/authoring-sessions") {
            const sessions = store.listAuthoringSessions(url.searchParams.get("scenario_id"));
            sendJson(res, 200, { sessions });
            return;
          }

          if (method === "POST" && pathname === "/api/authoring-sessions") {
            const body = await readJsonBody<{
              scenario_id: string;
              environment_id?: string | null;
              client_id?: AuthoringClientId;
              author?: string;
              max_actions?: number;
              timeout_s?: number;
            }>(req);
            const boundAuthor = resolveAuthenticatedAuthorId(operatorPrincipal);
            const effectiveSessionInput = boundAuthor ? { ...body, author: boundAuthor } : body;
            const session = store.startAuthoringSession(
              effectiveSessionInput,
              toSecurityAuditContext(operatorPrincipal, req, trustProxy),
            );
            sendJson(res, 201, { session });
            return;
          }

          const sessionMatch = pathname.match(/^\/api\/authoring-sessions\/([^/]+)$/);
          if (method === "GET" && sessionMatch) {
            const session = store.getAuthoringSession(sessionMatch[1]!);
            if (!session) {
              sendJson(res, 404, { error: "Nie znaleziono sesji demonstracji.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { session });
            return;
          }

          const sessionActionsMatch = pathname.match(/^\/api\/authoring-sessions\/([^/]+)\/actions$/);
          if (method === "POST" && sessionActionsMatch) {
            const body = await readJsonBody<{
              action_type: string;
              selector_or_command?: string | null;
              observed_effect: string;
              payload?: Record<string, unknown>;
            }>(req);
            const session = store.recordAuthoringSessionAction(sessionActionsMatch[1]!, body);
            sendJson(res, 200, { session });
            return;
          }

          const sessionFinishMatch = pathname.match(/^\/api\/authoring-sessions\/([^/]+)\/finish$/);
          if (method === "POST" && sessionFinishMatch) {
            const session = store.finishAuthoringSession(sessionFinishMatch[1]!);
            sendJson(res, 200, { session, evidence_ids: session.evidence_ids });
            return;
          }

          const versionMatch = pathname.match(/^\/api\/versions\/([^/]+)$/);
          if (method === "GET" && versionMatch) {
            const version = store.getVersion(versionMatch[1]!);
            if (!version) {
              sendJson(res, 404, { error: "Nie znaleziono wersji scenariusza.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { version });
            return;
          }

          const versionPkgMatch = pathname.match(/^\/api\/versions\/([^/]+)\/package$/);
          if (method === "GET" && versionPkgMatch) {
            const version = store.getVersion(versionPkgMatch[1]!);
            if (!version) {
              sendJson(res, 404, { error: "Nie znaleziono wersji scenariusza.", code: "NOT_FOUND" });
              return;
            }
            const pkg = store.readPackageBundle(version.package_sha256);
            if (!pkg) {
              sendJson(res, 404, { error: "Nie znaleziono pakietu wersji.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { package: pkg });
            return;
          }

          // FullMagValid v3: Version multi-file package listing & secure single-file read
          const versionFilesListMatch = pathname.match(/^\/api\/versions\/([^/]+)\/files$/);
          if (method === "GET" && versionFilesListMatch) {
            const versionId = versionFilesListMatch[1]!;
            const files = store.listVersionPackageFiles(versionId);
            sendJson(res, 200, { version_id: versionId, files });
            return;
          }

          const versionFileReadMatch = pathname.match(/^\/api\/versions\/([^/]+)\/files\/(.+)$/);
          if (method === "GET" && versionFileReadMatch) {
            const versionId = versionFileReadMatch[1]!;
            const relPath = versionFileReadMatch[2]!;
            const file = store.readVersionPackageFile(versionId, relPath);
            if (!file) {
              sendJson(res, 404, {
                error: `Nie znaleziono pliku '${relPath}' w pakiecie wersji '${versionId}'.`,
                code: "NOT_FOUND",
              });
              return;
            }
            sendJson(res, 200, { version_id: versionId, file });
            return;
          }

          // FullMagValid v3: Planner capability matrix, .mx3 translation, variant plan, campaigns, convergence & trends
          if (method === "GET" && pathname === "/api/planner/capabilities") {
            sendJson(res, 200, { capabilities: getPlannerCapabilityMatrix() });
            return;
          }

          if (method === "POST" && pathname === "/api/studies/translate-mx3") {
            const body = await readJsonBody<{ mx3_source?: unknown; study_name?: unknown }>(req);
            if (typeof body.mx3_source !== "string" || body.mx3_source.trim().length === 0) {
              throw new ValidationError("Pole mx3_source musi być niepustym tekstem skryptu MuMax3.", [
                { field: "mx3_source", code: "EMPTY_MX3_SOURCE", message: "Wklej treść skryptu .mx3." },
              ]);
            }
            if (Buffer.byteLength(body.mx3_source, "utf8") > 512 * 1024) {
              throw new ValidationError("Skrypt .mx3 przekracza limit 512 KiB.");
            }
            const studyName =
              typeof body.study_name === "string" && body.study_name.trim().length > 0
                ? body.study_name.trim()
                : undefined;
            const bridgeOutput = await translateMx3WithAstBridge(body.mx3_source, {
              ...(studyName ? { studyName } : {}),
              dispatchFastRpc: async (rpcPayload) => {
                const onlineNode = store
                  .listRunnerNodes()
                  .find((n) => n.status === "online" && n.capabilities.includes("fast-rpc"));
                if (!onlineNode) return null;
                const raw = await dispatchFastRpcToProvisioner(store, {
                  nodeId: onlineNode.node_id,
                  rpcKind: "translate_mx3",
                  payload: rpcPayload,
                  timeoutMs: 15_000,
                });
                return raw as unknown as Mx3ValidBridgeOutput;
              },
            });
            const translation = bridgeOutputToTranslateResponse(bridgeOutput);
            sendJson(res, 200, { translation, bridge: bridgeOutput });
            return;
          }

          if (method === "POST" && pathname === "/api/studies/render-variants") {
            const rawBody = await readJsonBody<Record<string, unknown>>(req);
            if (typeof rawBody.study_py !== "string") {
              throw new ValidationError("Pole study_py musi być tekstem skryptu Python.", [
                { field: "study_py", code: "INVALID_STUDY_PY", message: "Wymagany tekst study_py." },
              ]);
            }
            if (
              rawBody.reference_mx3 !== undefined &&
              rawBody.reference_mx3 !== null &&
              typeof rawBody.reference_mx3 !== "string"
            ) {
              throw new ValidationError("Pole reference_mx3 musi być tekstem skryptu MuMax3.", [
                { field: "reference_mx3", code: "INVALID_REFERENCE_MX3", message: "Oczekiwano tekstu reference_mx3." },
              ]);
            }
            if (
              rawBody.sweep_param_name !== undefined &&
              rawBody.sweep_param_name !== null &&
              typeof rawBody.sweep_param_name !== "string"
            ) {
              throw new ValidationError("Pole sweep_param_name musi być tekstem.");
            }
            if (
              rawBody.sweep_param_unit !== undefined &&
              rawBody.sweep_param_unit !== null &&
              typeof rawBody.sweep_param_unit !== "string"
            ) {
              throw new ValidationError("Pole sweep_param_unit musi być tekstem.");
            }
            const validatedVariants = validateStudyVariantsPayload(rawBody.variants, {
              required: true,
            })!;
            const validatedSweepPoints = validateSweepPointsPayload(rawBody.sweep_points);
            const validatedRequest: RenderVariantsRequest = {
              study_py: rawBody.study_py,
              reference_mx3:
                typeof rawBody.reference_mx3 === "string" ? rawBody.reference_mx3 : null,
              variants: validatedVariants,
              include_mumax3_oracle: Boolean(rawBody.include_mumax3_oracle),
              mumax3_include_sweep: Boolean(rawBody.mumax3_include_sweep),
              mumax3_force_rerun: Boolean(rawBody.mumax3_force_rerun),
              sweep_param_name:
                typeof rawBody.sweep_param_name === "string" ? rawBody.sweep_param_name : null,
              sweep_param_unit:
                typeof rawBody.sweep_param_unit === "string" ? rawBody.sweep_param_unit : null,
              sweep_points: validatedSweepPoints,
            };
            const plan = renderVariantPlan(validatedRequest, store.listRunnerNodes());
            sendJson(res, 200, { plan });
            return;
          }

          const studyRenderVariantsMatch = pathname.match(/^\/api\/studies\/([^/]+)\/render-variants$/);
          if (method === "POST" && studyRenderVariantsMatch) {
            const scenarioId = studyRenderVariantsMatch[1]!;
            const scenario = store.getScenario(scenarioId);
            if (!scenario) {
              sendJson(res, 404, { error: "Nie znaleziono badania.", code: "NOT_FOUND" });
              return;
            }
            const rawBody = await readJsonBody<Record<string, unknown>>(req);
            const requestedVersionId =
              typeof rawBody.version_id === "string" && rawBody.version_id.trim().length > 0
                ? rawBody.version_id.trim()
                : null;
            const targetVersion = requestedVersionId
              ? store.getVersion(requestedVersionId)
              : scenario.latest_version;
            if (!targetVersion || targetVersion.scenario_id !== scenario.scenario_id) {
              sendJson(res, 404, { error: "Nie znaleziono wersji badania.", code: "NOT_FOUND" });
              return;
            }
            if (
              rawBody.study_py !== undefined &&
              rawBody.study_py !== null &&
              typeof rawBody.study_py !== "string"
            ) {
              throw new ValidationError("Pole study_py musi być tekstem skryptu Python.", [
                { field: "study_py", code: "INVALID_STUDY_PY", message: "Oczekiwano tekstu study_py." },
              ]);
            }
            if (
              rawBody.reference_mx3 !== undefined &&
              rawBody.reference_mx3 !== null &&
              typeof rawBody.reference_mx3 !== "string"
            ) {
              throw new ValidationError("Pole reference_mx3 musi być tekstem skryptu MuMax3.", [
                { field: "reference_mx3", code: "INVALID_REFERENCE_MX3", message: "Oczekiwano tekstu reference_mx3." },
              ]);
            }
            if (
              rawBody.sweep_param_name !== undefined &&
              rawBody.sweep_param_name !== null &&
              typeof rawBody.sweep_param_name !== "string"
            ) {
              throw new ValidationError("Pole sweep_param_name musi być tekstem.");
            }
            if (
              rawBody.sweep_param_unit !== undefined &&
              rawBody.sweep_param_unit !== null &&
              typeof rawBody.sweep_param_unit !== "string"
            ) {
              throw new ValidationError("Pole sweep_param_unit musi być tekstem.");
            }
            const validatedVariants = validateStudyVariantsPayload(rawBody.variants, {
              required: false,
            });
            const validatedSweepPoints = validateSweepPointsPayload(rawBody.sweep_points);

            const resolvedStudyPy =
              typeof rawBody.study_py === "string"
                ? rawBody.study_py
                : (store.readVersionPackageFile(targetVersion.version_id, targetVersion.entrypoint)
                    ?.content ?? "");
            const resolvedRefMx3 =
              rawBody.reference_mx3 !== undefined
                ? (rawBody.reference_mx3 as string | null)
                : targetVersion.package_files.includes("reference.mx3")
                  ? (store.readVersionPackageFile(targetVersion.version_id, "reference.mx3")
                      ?.content ?? null)
                  : null;
            const resolvedVariants = validatedVariants ?? targetVersion.default_variants ?? [];

            const plan = renderVariantPlan(
              {
                study_py: resolvedStudyPy,
                reference_mx3: resolvedRefMx3,
                variants: resolvedVariants,
                include_mumax3_oracle: Boolean(rawBody.include_mumax3_oracle),
                mumax3_include_sweep: Boolean(rawBody.mumax3_include_sweep),
                mumax3_force_rerun: Boolean(rawBody.mumax3_force_rerun),
                ...resolveCampaignSweep(targetVersion.manifest, {
                  sweep_param_name:
                    typeof rawBody.sweep_param_name === "string" ? rawBody.sweep_param_name : null,
                  sweep_param_unit:
                    typeof rawBody.sweep_param_unit === "string" ? rawBody.sweep_param_unit : null,
                  sweep_points: validatedSweepPoints,
                }),
              },
              store.listRunnerNodes(),
            );
            sendJson(res, 200, { plan });
            return;
          }

          const studyOracleRefMatch = pathname.match(/^\/api\/studies\/([^/]+)\/oracle-reference$/);
          if (method === "GET" && studyOracleRefMatch) {
            const scenarioId = decodeURIComponent(studyOracleRefMatch[1]!);
            const versionId = url.searchParams.get("version_id") || null;
            const oracleRef = store.getScenarioOracleReference(scenarioId, versionId);
            sendJson(res, 200, oracleRef);
            return;
          }

          const studyCampaignsMatch = pathname.match(/^\/api\/studies\/([^/]+)\/campaigns$/);
          if (method === "GET" && studyCampaignsMatch) {
            const scenarioId = studyCampaignsMatch[1]!;
            const limitParam = Number(url.searchParams.get("limit") ?? "20");
            const campaigns = store.listScenarioCampaigns(
              scenarioId,
              Number.isFinite(limitParam) ? limitParam : 20,
              url.searchParams.get("version_id")?.trim() || null,
            );
            sendJson(res, 200, { campaigns });
            return;
          }

          if (method === "POST" && studyCampaignsMatch) {
            const campaignDecision = campaignLimiter.consume(
              resolvePrincipalRateKey(operatorPrincipal, req),
            );
            if (!campaignDecision.allowed) {
              const closeHdr = drainUnreadRequestBounded(req);
              replyJson(
                429,
                {
                  error: "Przekroczono limit uruchamiania kampanii porównawczych. Spróbuj ponownie za chwilę.",
                  code: "RATE_LIMITED",
                  retry_after_s: campaignDecision.retryAfterSeconds,
                },
                { "Retry-After": String(campaignDecision.retryAfterSeconds), ...(closeHdr ?? {}) },
              );
              return;
            }
            const scenarioId = studyCampaignsMatch[1]!;
            const rawBody = await readJsonBody<Record<string, unknown>>(req);
            const validatedVariants = validateStudyVariantsPayload(rawBody.variants, {
              required: false,
            });
            const validatedSweepPoints = validateSweepPointsPayload(rawBody.sweep_points);
            if (
              rawBody.baseline_mode !== undefined &&
              rawBody.baseline_mode !== null &&
              (typeof rawBody.baseline_mode !== "string" ||
                !VALID_BASELINE_MODES.has(rawBody.baseline_mode))
            ) {
              throw new ValidationError("Nieprawidłowa wartość baseline_mode.", [
                { field: "baseline_mode", code: "INVALID_BASELINE_MODE", message: "Dozwolone: oracle_mumax3, baseline_variant, analytical." },
              ]);
            }
            if (
              rawBody.target_ref_kind !== undefined &&
              rawBody.target_ref_kind !== null &&
              !isTargetRefKind(rawBody.target_ref_kind)
            ) {
              throw new ValidationError("Nieprawidłowa wartość target_ref_kind.", [
                { field: "target_ref_kind", code: "INVALID_TARGET_REF_KIND", message: "Nieprawidłowy rodzaj referencji docelowej." },
              ]);
            }
            if (
              rawBody.target_dirty !== undefined &&
              rawBody.target_dirty !== null &&
              typeof rawBody.target_dirty !== "boolean"
            ) {
              throw new ValidationError("Pole target_dirty musi być wartością logiczną (boolean).", [
                { field: "target_dirty", code: "INVALID_TARGET_DIRTY", message: "Oczekiwano boolean target_dirty." },
              ]);
            }
            const body = rawBody as unknown as CreateCampaignInput & { target_dirty?: boolean };
            const effectiveRequestedBy =
              authMode === "github_oauth" && operatorPrincipal
                ? operatorPrincipal.actorLogin
                : body.requested_by?.trim() || operatorPrincipal?.actorLogin || "operator";
            let resolvedCommit = body.target_commit ?? null;
            let resolvedCheckout = body.target_checkout ?? null;
            let resolvedNodeId = body.target_node_id ?? null;
            let resolvedRef = body.target_ref ?? null;
            let resolvedDirty = Boolean(body.target_dirty);
            if (body.target_ref_kind) {
              const resolved = await githubRemoteSync.resolveTargetRevision({
                target_ref_kind: body.target_ref_kind,
                target_ref: body.target_ref ?? null,
                target_commit: body.target_commit ?? null,
                target_checkout: body.target_checkout ?? null,
                target_node_id: body.target_node_id ?? null,
                target_dirty: body.target_dirty,
              });
              resolvedCommit = resolved.target_commit;
              resolvedCheckout = resolved.target_checkout;
              resolvedNodeId = resolved.requested_node_id;
              resolvedRef = resolved.requested_ref;
              resolvedDirty = resolved.target_dirty;
            }
            const {
              variants: _rawVariants,
              sweep_points: _rawSweepPoints,
              ...restBody
            } = body;
            const campaign = store.createComparisonCampaign(scenarioId, {
              ...restBody,
              variants: validatedVariants ?? [],
              ...(validatedSweepPoints !== undefined ? { sweep_points: validatedSweepPoints } : {}),
              target_commit: resolvedCommit,
              target_checkout: resolvedCheckout,
              target_node_id: resolvedNodeId,
              target_ref: resolvedRef,
              target_dirty: resolvedDirty,
              requested_by: effectiveRequestedBy,
              idempotency_key:
                readHeaderString(req, "idempotency-key") ?? body.idempotency_key ?? null,
            });
            sendJson(res, 201, { campaign });
            return;
          }

          const campaignDetailMatch = pathname.match(/^\/api\/campaigns\/([^/]+)$/);
          if (method === "GET" && campaignDetailMatch) {
            const campaign = store.getCampaignDetail(campaignDetailMatch[1]!);
            if (!campaign) {
              sendJson(res, 404, { error: "Nie znaleziono kampanii porównawczej.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { campaign });
            return;
          }

          const studyCompareMatch = pathname.match(/^\/api\/studies\/([^/]+)\/results\/compare$/);
          if (method === "GET" && studyCompareMatch) {
            const scenarioId = studyCompareMatch[1]!;
            const runIdsRaw = url.searchParams.get("run_ids");
            const runIds = runIdsRaw
              ? runIdsRaw
                  .split(",")
                  .map((s) => s.trim())
                  .filter(Boolean)
              : undefined;
            const comparison = store.compareStudyResults({
              scenarioId,
              campaignId: url.searchParams.get("campaign_id"),
              runIds,
              metricKey: url.searchParams.get("metric"),
              baselineRunId: url.searchParams.get("baseline_run_id"),
            });
            sendJson(res, 200, { comparison });
            return;
          }

          const studyConvergenceMatch = pathname.match(/^\/api\/studies\/([^/]+)\/results\/convergence$/);
          if (method === "GET" && studyConvergenceMatch) {
            const scenarioId = studyConvergenceMatch[1]!;
            const convergence = store.getStudyConvergence({
              scenarioId,
              campaignId: url.searchParams.get("campaign_id"),
              metricKey: url.searchParams.get("metric"),
            });
            sendJson(res, 200, { convergence });
            return;
          }

          const studyTrendsMatch = pathname.match(/^\/api\/studies\/([^/]+)\/checkout-trends$/);
          if (method === "GET" && studyTrendsMatch) {
            const scenarioId = studyTrendsMatch[1]!;
            const limitParam = Number(url.searchParams.get("limit_commits") ?? "30");
            const trends = store.getStudyCheckoutTrends({
              scenarioId,
              metricKey: url.searchParams.get("metric"),
              gpuUuid: url.searchParams.get("gpu_uuid"),
              limitCommits: Number.isFinite(limitParam) ? limitParam : 30,
            });
            sendJson(res, 200, { trends });
            return;
          }

          const studyDraftEvalMatch = pathname.match(/^\/api\/studies\/([^/]+)\/evaluate-draft-criteria$/);
          if (method === "POST" && studyDraftEvalMatch) {
            const scenarioId = studyDraftEvalMatch[1]!;
            const rawBody = await readJsonBody<Record<string, unknown>>(req);
            const validatedBody = validateDraftCriteriaPayload(rawBody);
            const evaluation = store.evaluateDraftCriteria(scenarioId, validatedBody);
            sendJson(res, 200, { evaluation });
            return;
          }

          const versionDiffMatch = pathname.match(/^\/api\/versions\/([^/]+)\/diff$/);
          if (method === "GET" && versionDiffMatch) {
            const diff = store.diffScenarioVersions(
              versionDiffMatch[1]!,
              url.searchParams.get("against"),
            );
            sendJson(res, 200, { diff });
            return;
          }

          const versionVerifyMatch = pathname.match(/^\/api\/versions\/([^/]+)\/verify$/);
          if (method === "POST" && versionVerifyMatch) {
            const body = await readJsonBody<{
              environment_id?: string | null;
              requested_profile?: string | null;
              required_passes?: number;
              requested_by?: string;
            }>(req);
            const qualification = store.startVersionQualification(versionVerifyMatch[1]!, body);
            sendJson(res, 202, { qualification });
            return;
          }

          const versionQualsMatch = pathname.match(/^\/api\/versions\/([^/]+)\/qualifications$/);
          if (method === "GET" && versionQualsMatch) {
            sendJson(res, 200, {
              qualifications: store.listVersionQualifications(versionQualsMatch[1]!),
            });
            return;
          }

          const versionReviewsMatch = pathname.match(/^\/api\/versions\/([^/]+)\/reviews$/);
          if (method === "GET" && versionReviewsMatch) {
            const versionId = versionReviewsMatch[1]!;
            const version = store.getVersion(versionId);
            if (!version) {
              sendJson(res, 404, { error: "Nie znaleziono wersji scenariusza.", code: "NOT_FOUND" });
              return;
            }
            replyJson(200, { reviews: store.listScientificReviews(versionId) });
            return;
          }

          if (method === "POST" && versionReviewsMatch) {
            const reviewerPrincipal = auth.requireReviewerPrincipal(req);
            const versionId = versionReviewsMatch[1]!;
            let reviewerUserId = reviewerPrincipal.user?.user_id ?? null;
            if (!reviewerUserId && reviewerPrincipal.kind === "anonymous_dev") {
              const localAdmin = store.upsertGitHubUser({
                github_id: -1,
                github_login: "local-operator",
                display_name: "Local Operator",
                is_bootstrap_admin: true,
              });
              reviewerUserId = localAdmin.user_id;
            }
            if (!reviewerUserId) {
              throw new ForbiddenError("Recenzja naukowa wymaga aktywnej sesji recenzenta.");
            }
            const body = await readJsonBody<{
              review_kind?: unknown;
              rationale?: unknown;
            }>(req);
            if (
              body.review_kind !== "criteria_change_approval" &&
              body.review_kind !== "exploratory_fidelity_waiver"
            ) {
              throw new ValidationError(
                "Pole review_kind musi mieć wartość 'criteria_change_approval' albo 'exploratory_fidelity_waiver'.",
              );
            }
            if (typeof body.rationale !== "string" || !body.rationale.trim()) {
              throw new ValidationError("Pole rationale recenzji naukowej jest wymagane.");
            }
            const review = store.createScientificReview(
              {
                version_id: versionId,
                review_kind: body.review_kind as ScientificReviewKind,
                reviewer_user_id: reviewerUserId,
                rationale: body.rationale.trim(),
              },
              toSecurityAuditContext(reviewerPrincipal, req, trustProxy),
            );
            replyJson(201, { review });
            return;
          }

          const versionActivateMatch = pathname.match(/^\/api\/versions\/([^/]+)\/activate$/);
          if (method === "POST" && versionActivateMatch) {
            const body = await readJsonBody<{
              actor?: string;
              actor_role?: ActorRole;
              expected_previous_version_id?: string | null;
              criteria_review_approved?: boolean;
              reason?: string | null;
            }>(req);
            const headerRole = readHeaderString(req, "x-testlab-role") as ActorRole | null;
            const effectiveActor =
              authMode === "github_oauth" && operatorPrincipal
                ? operatorPrincipal.actorLogin
                : body.actor;
            const effectiveRole: ActorRole =
              authMode === "github_oauth" && operatorPrincipal
                ? operatorPrincipal.isAdmin
                  ? "admin"
                  : "activator"
                : (body.actor_role ?? headerRole ?? "activator");
            const { scenario, activation } = store.activateScenarioVersion(
              versionActivateMatch[1]!,
              {
                ...body,
                actor: effectiveActor,
                actor_role: effectiveRole,
                actor_rbac_role:
                  authMode === "github_oauth" && operatorPrincipal
                    ? operatorPrincipal.rbacRole
                    : undefined,
              },
              toSecurityAuditContext(operatorPrincipal, req, trustProxy),
            );
            sendJson(res, 200, { scenario, activation });
            return;
          }

          // Reference artifacts
          if (method === "GET" && pathname === "/api/references") {
            sendJson(res, 200, { references: store.listReferenceArtifacts() });
            return;
          }

          if (method === "POST" && pathname === "/api/references") {
            const body = await readJsonBody<ReferenceArtifactInput>(req);
            const reference = store.registerReferenceArtifact(body);
            sendJson(res, 201, { reference });
            return;
          }

          const refMatch = pathname.match(/^\/api\/references\/([^/]+)$/);
          if (method === "GET" && refMatch) {
            const reference = store.getReferenceArtifact(refMatch[1]!);
            if (!reference) {
              sendJson(res, 404, { error: "Nie znaleziono wzorca referencyjnego.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { reference });
            return;
          }

          // Attempt artifacts & certified result.json
          const attemptResultMatch = pathname.match(/^\/api\/attempts\/([^/]+)\/result$/);
          if (method === "GET" && attemptResultMatch) {
            const result = store.getAttemptResult(attemptResultMatch[1]!);
            if (!result) {
              sendJson(res, 404, { error: "Brak zatwierdzonego wyniku dla próby.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { result });
            return;
          }

          const attemptReconcileMatch = pathname.match(/^\/api\/attempts\/([^/]+)\/reconcile$/);
          if (method === "POST" && attemptReconcileMatch) {
            const body = await readJsonBody<ReconcileAttemptInput>(req);
            const headerRole = readHeaderString(req, "x-testlab-role") as ActorRole | null;
            const effectiveActor =
              authMode === "github_oauth" && operatorPrincipal
                ? operatorPrincipal.actorLogin
                : body.actor;
            const effectiveRole: ActorRole =
              authMode === "github_oauth" && operatorPrincipal
                ? operatorPrincipal.isAdmin
                  ? "admin"
                  : "operator"
                : (body.actor_role ?? headerRole ?? "operator");
            const run = store.reconcileAttempt(
              attemptReconcileMatch[1]!,
              {
                ...body,
                actor: effectiveActor,
                actor_role: effectiveRole,
              },
              toSecurityAuditContext(operatorPrincipal, req, trustProxy),
            );
            sendJson(res, 200, { run });
            return;
          }

          const attemptStagesMatch = pathname.match(/^\/api\/attempts\/([^/]+)\/stages$/);
          if (method === "GET" && attemptStagesMatch) {
            sendJson(res, 200, { stages: store.listAttemptStages(attemptStagesMatch[1]!) });
            return;
          }

          const attemptLogsMatch = pathname.match(/^\/api\/attempts\/([^/]+)\/logs$/);
          if (method === "GET" && attemptLogsMatch) {
            const stageKey = url.searchParams.get("stage");
            const afterRaw = Number(url.searchParams.get("after_id") ?? "0");
            const limitRaw = Number(url.searchParams.get("limit") ?? "1000");
            sendJson(res, 200, {
              logs: store.listAttemptLogs(attemptLogsMatch[1]!, {
                stageKey,
                tailStderr: url.searchParams.get("tail_stderr") === "1",
                afterLogId: Number.isFinite(afterRaw) ? afterRaw : 0,
                limit: Number.isFinite(limitRaw) ? limitRaw : 1000,
              }),
            });
            return;
          }

          const attemptLiveFrameMatch = pathname.match(/^\/api\/attempts\/([^/]+)\/live-frame$/);
          if (method === "GET" && attemptLiveFrameMatch) {
            const frame = store.getLiveFrame(attemptLiveFrameMatch[1]!);
            if (!frame) {
              sendNoContent(res);
              return;
            }
            if (url.searchParams.get("format") === "meta") {
              sendJson(res, 200, { frame: frame.meta });
              return;
            }
            res.writeHead(200, {
              ...buildSecurityHeaders({ isHttps }),
              "Content-Type": frame.meta.mime_type,
              "Content-Length": frame.buffer.length,
              "Cache-Control": "no-store",
              "X-TestLab-Frame-Seq": String(frame.meta.seq),
              "X-TestLab-Frame-Captured-At": frame.meta.captured_at,
            });
            res.end(frame.buffer);
            return;
          }

          const attemptArtifactsListMatch = pathname.match(/^\/api\/attempts\/([^/]+)\/artifacts$/);
          if (method === "GET" && attemptArtifactsListMatch) {
            sendJson(res, 200, {
              artifacts: store.listAttemptArtifacts(attemptArtifactsListMatch[1]!),
            });
            return;
          }

          const attemptArtifactFileMatch = pathname.match(/^\/api\/attempts\/([^/]+)\/artifacts\/(.+)$/);
          if ((method === "GET" || method === "HEAD") && attemptArtifactFileMatch) {
            const file = store.resolveAttemptArtifactFilePath(
              attemptArtifactFileMatch[1]!,
              attemptArtifactFileMatch[2]!,
            );
            const sendArtifactNotFound = () => {
              if (method === "HEAD") {
                res.writeHead(404, {
                  ...buildSecurityHeaders({ isHttps }),
                  "Cache-Control": "no-store",
                });
                res.end();
              } else {
                sendJson(res, 404, { error: "Nie znaleziono artefaktu próby.", code: "NOT_FOUND" });
              }
            };
            if (!file) {
              sendArtifactNotFound();
              return;
            }
            // Open the file descriptor BEFORE sending response headers so sizeBytes matches the
            // exact opened inode and ENOENT/EACCES races return clean 404/500 instead of broken headers.
            let fd: number | null = null;
            try {
              let openedSizeBytes: number;
              try {
                fd = openSync(file.fullPath, "r");
                const fdStat = fstatSync(fd);
                if (!fdStat.isFile()) {
                  sendArtifactNotFound();
                  return;
                }
                openedSizeBytes = fdStat.size;
              } catch (openErr) {
                const errCode = (openErr as NodeJS.ErrnoException | null)?.code;
                if (errCode === "ENOENT" || errCode === "ENOTDIR") {
                  sendArtifactNotFound();
                  return;
                }
                throw openErr;
              }

              const rawCt = file.record.content_type.replace(/[\r\n]/g, "").trim();
              const baseMime = (rawCt.split(";")[0] ?? "").trim().toLowerCase();
              const isSafeInline = SAFE_INLINE_ARTIFACT_TYPES.has(baseMime);
              const downloadName = sanitizeDownloadFilename(file.record.relative_path);
              const commonHeaders: Record<string, string | number> = {
                ...buildSecurityHeaders({ isHttps }),
                "Content-Security-Policy": "sandbox; default-src 'none'",
                "Content-Type": isSafeInline ? rawCt : "application/octet-stream",
                ...(isSafeInline
                  ? {}
                  : { "Content-Disposition": `attachment; filename="${downloadName}"` }),
                "Accept-Ranges": "bytes",
                "Cache-Control": "no-store",
                ETag: `"${file.record.sha256}"`,
              };

              const rangeHeader = typeof req.headers.range === "string" ? req.headers.range : "";
              let statusCode = 200;
              let start = 0;
              let end = Math.max(0, openedSizeBytes - 1);
              let contentLength = openedSizeBytes;
              if (rangeHeader) {
                const parsedRange = parseSingleByteRange(rangeHeader, openedSizeBytes);
                if (parsedRange.kind === "unsatisfiable") {
                  res.writeHead(416, {
                    ...buildSecurityHeaders({ isHttps }),
                    "Content-Security-Policy": "sandbox; default-src 'none'",
                    "Content-Range": `bytes */${openedSizeBytes}`,
                    "Content-Length": 0,
                    "Accept-Ranges": "bytes",
                    "Cache-Control": "no-store",
                  });
                  res.end();
                  return;
                }
                if (parsedRange.kind === "range") {
                  statusCode = 206;
                  start = parsedRange.start;
                  end = parsedRange.end;
                  contentLength = end - start + 1;
                  commonHeaders["Content-Range"] = `bytes ${start}-${end}/${openedSizeBytes}`;
                }
              }
              commonHeaders["Content-Length"] = contentLength;
              res.writeHead(statusCode, commonHeaders);
              if (method === "HEAD" || contentLength === 0) {
                res.end();
                return;
              }
              const streamFd = fd;
              const stream = createReadStream(
                "",
                statusCode === 206
                  ? { fd: streamFd, autoClose: true, start, end }
                  : { fd: streamFd, autoClose: true },
              );
              // Ownership of streamFd has transferred to ReadStream (autoClose: true).
              fd = null;
              stream.on("error", () => {
                res.destroy();
              });
              res.on("close", () => {
                stream.destroy();
              });
              stream.pipe(res);
              return;
            } finally {
              if (fd !== null) {
                try {
                  closeSync(fd);
                } catch {
                  // Ignore close error on cleanup.
                }
              }
            }
          }

          // Queue & runs
          if (method === "GET" && pathname === "/api/runs") {
            const limitRaw = url.searchParams.get("limit");
            const limitParsed =
              limitRaw !== null && limitRaw.trim() !== "" ? Number(limitRaw) : undefined;
            if (
              limitParsed !== undefined &&
              (!Number.isFinite(limitParsed) || !Number.isInteger(limitParsed) || limitParsed < 1)
            ) {
              throw new ValidationError("Parametr limit musi być dodatnią liczbą całkowitą.");
            }
            const viewRaw = url.searchParams.get("view")?.trim();
            if (viewRaw && viewRaw !== "summary" && viewRaw !== "full") {
              throw new ValidationError("Parametr view musi mieć wartość 'summary' albo 'full'.");
            }
            const page = store.listRunsPage({
              limit: limitParsed,
              cursor: url.searchParams.get("cursor"),
              query: url.searchParams.get("q"),
              scenario_id: url.searchParams.get("scenario_id"),
              version_id: url.searchParams.get("version_id"),
              campaign_id: url.searchParams.get("campaign_id"),
              status: url.searchParams.get("status"),
              mode: url.searchParams.get("mode"),
              view: viewRaw === "full" ? "full" : "summary",
            });
            sendJson(res, 200, page);
            return;
          }

          if (method === "POST" && pathname === "/api/runs/check-cache") {
            const body = await readJsonBody<{
              items?: Array<{
                scenario_id: string;
                version_id?: string | null;
                environment_id?: string | null;
                target_commit: string | null;
                target_dirty?: boolean;
                requested_profile?: string | null;
              }>;
            }>(req);
            const items = Array.isArray(body.items) ? body.items : [];
            const results = items.map((item) => ({
              scenario_id: item.scenario_id,
              ...store.lookupValidationCache(item),
            }));
            replyJson(200, { results });
            return;
          }

          if (method === "POST" && pathname === "/api/runs/batch") {
            const body = await readJsonBody<
              BatchRunRequest & {
                requested_by?: string;
                triggered_by_user_id?: string | null;
                idempotency_key?: string | null;
              }
            >(req);
            if (!Array.isArray(body.scenario_ids) || body.scenario_ids.length === 0) {
              throw new ValidationError("Pole scenario_ids musi zawierać co najmniej jeden scenariusz.");
            }
            const idemKey = readHeaderString(req, "idempotency-key") ?? body.idempotency_key ?? null;
            const effectiveRequestedBy =
              authMode === "github_oauth" && operatorPrincipal
                ? operatorPrincipal.actorLogin
                : body.requested_by?.trim() || operatorPrincipal?.actorLogin || "operator";
            const effectiveUserId =
              authMode === "github_oauth" && operatorPrincipal
                ? operatorPrincipal.user?.user_id ?? null
                : body.triggered_by_user_id ?? operatorPrincipal?.user?.user_id ?? null;

            const replayedBatch = store.findExistingBatchByIdempotencyKey(idemKey, {
              scenario_ids: body.scenario_ids,
              environment_id: body.environment_id ?? null,
              target_checkout: body.target_checkout ?? null,
              target_commit: body.target_commit ?? null,
              target_ref_kind: body.target_ref_kind ?? null,
              target_ref: body.target_ref ?? null,
              target_node_id: body.target_node_id ?? null,
              requested_lane: body.requested_lane ?? null,
              target_dirty: Boolean(body.target_dirty),
              force_rerun: Boolean(body.force_rerun),
              provision_mode: body.provision_mode ?? "reuse_or_build",
              requested_by: effectiveRequestedBy,
            });
            if (replayedBatch) {
              replyJson(200, replayedBatch);
              return;
            }

            const resolved = body.target_ref_kind
              ? await githubRemoteSync.resolveTargetRevision({
                  target_ref_kind: body.target_ref_kind,
                  target_ref: body.target_ref ?? null,
                  target_commit: body.target_commit ?? null,
                  target_checkout: body.target_checkout ?? null,
                  target_node_id: body.target_node_id ?? null,
                  target_dirty: body.target_dirty,
                })
              : null;

            const batchOut = store.enqueueBatchRuns({
              scenario_ids: body.scenario_ids,
              environment_id: body.environment_id ?? null,
              target_checkout: resolved ? resolved.target_checkout : (body.target_checkout ?? null),
              target_commit: resolved ? resolved.target_commit : (body.target_commit ?? null),
              target_ref_kind: resolved ? resolved.target_ref_kind : (body.target_ref_kind ?? null),
              target_ref: resolved ? resolved.requested_ref : (body.target_ref ?? null),
              target_node_id: resolved ? resolved.requested_node_id : (body.target_node_id ?? null),
              requested_lane: body.requested_lane ?? null,
              target_dirty: resolved ? resolved.target_dirty : Boolean(body.target_dirty),
              force_rerun: Boolean(body.force_rerun),
              provision_mode: body.provision_mode ?? "reuse_or_build",
              trigger_source: "portal",
              requested_by: effectiveRequestedBy,
              triggered_by_user_id: effectiveUserId,
              idempotency_key: idemKey,
            });
            replyJson(202, batchOut);
            return;
          }

          if (method === "POST" && pathname === "/api/runs") {
            const body = await readJsonBody<
              EnqueueRunInput & {
                target_ref_kind?: TargetRefKind | null;
                target_ref?: string | null;
                target_node_id?: string | null;
              }
            >(req);
            const idemKey = readHeaderString(req, "idempotency-key") ?? body.idempotency_key ?? null;
            const effectiveRequestedBy =
              authMode === "github_oauth" && operatorPrincipal
                ? operatorPrincipal.actorLogin
                : body.requested_by?.trim() || operatorPrincipal?.actorLogin || "operator";
            const effectiveUserId =
              authMode === "github_oauth" && operatorPrincipal
                ? operatorPrincipal.user?.user_id ?? null
                : body.triggered_by_user_id ?? operatorPrincipal?.user?.user_id ?? null;

            let resolvedFields: Partial<EnqueueRunInput> = {};
            const targetKind = body.requested_target_kind ?? body.target_ref_kind ?? null;
            if (targetKind) {
              const resolved = await githubRemoteSync.resolveTargetRevision({
                target_ref_kind: targetKind,
                target_ref: body.requested_ref ?? body.target_ref ?? null,
                target_commit: body.target_commit ?? null,
                target_checkout: body.target_checkout ?? null,
                target_node_id: body.requested_node_id ?? body.target_node_id ?? null,
                target_dirty: body.target_dirty,
              });
              resolvedFields = {
                requested_target_kind: resolved.target_ref_kind,
                requested_ref: resolved.requested_ref,
                target_checkout: resolved.target_checkout,
                target_commit: resolved.target_commit,
                target_dirty: resolved.target_dirty,
                requested_node_id: resolved.requested_node_id,
              };
            }

            const { run, reused, dedup_status } = store.enqueueRun({
              ...body,
              requested_node_id: body.requested_node_id ?? body.target_node_id,
              ...resolvedFields,
              requested_by: effectiveRequestedBy,
              triggered_by_user_id: effectiveUserId,
              idempotency_key: idemKey,
            });
            replyJson(reused ? 200 : 202, {
              lab_run_id: run.lab_run_id,
              attempt_id: run.attempts[0]?.attempt_id ?? null,
              reused,
              dedup_status,
              run,
            });
            return;
          }

          const runGhIssueMatch = pathname.match(/^\/api\/runs\/([^/]+)\/github-issue$/);
          if (method === "POST" && runGhIssueMatch) {
            const run = store.getRun(runGhIssueMatch[1]!);
            if (!run) {
              replyJson(404, { error: "Nie znaleziono uruchomienia.", code: "NOT_FOUND" });
              return;
            }
            const latestAttempt = run.attempts[run.attempts.length - 1];
            const result = latestAttempt ? store.getAttemptResult(latestAttempt.attempt_id) : null;
            const link = await githubIssuesSync.reportRunManually(
              run,
              result,
              operatorPrincipal?.actorLogin ?? "operator",
            );
            replyJson(200, { link, run: store.getRun(run.lab_run_id) });
            return;
          }

          const runMatch = pathname.match(/^\/api\/runs\/([^/]+)$/);
          if (method === "GET" && runMatch) {
            const run = store.getRun(runMatch[1]!);
            if (!run) {
              sendJson(res, 404, { error: "Nie znaleziono uruchomienia.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { run });
            return;
          }

          const runEventsMatch = pathname.match(/^\/api\/runs\/([^/]+)\/events$/);
          if (method === "GET" && runEventsMatch) {
            const run = store.getRun(runEventsMatch[1]!);
            if (!run) {
              sendJson(res, 404, { error: "Nie znaleziono uruchomienia.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { events: store.getRunEvents(runEventsMatch[1]!) });
            return;
          }

          const runStreamMatch = pathname.match(/^\/api\/runs\/([^/]+)\/stream$/);
          if (method === "GET" && runStreamMatch) {
            if (!isAllowedStreamOrigin(req, publicOrigin, trustProxy)) {
              replyJson(403, { error: "Niedozwolony nagłówek Origin dla strumienia SSE.", code: "ORIGIN_FORBIDDEN" });
              return;
            }
            const sseLease = sseLimiter.tryAcquire(resolvePrincipalRateKey(operatorPrincipal, req));
            if (!sseLease.allowed) {
              replyJson(
                429,
                {
                  error: "Przekroczono maksymalną liczbę równoległych połączeń SSE na użytkownika/IP.",
                  code: "SSE_CONNECTION_LIMIT_EXCEEDED",
                  retry_after_s: 5,
                },
                { "Retry-After": "5" },
              );
              return;
            }
            const run = store.getRun(runStreamMatch[1]!);
            if (!run) {
              sseLease.release();
              replyJson(404, { error: "Nie znaleziono uruchomienia.", code: "NOT_FOUND" });
              return;
            }
            openSseStream(req, res, runStreamMatch[1]!, isHttps, sseLease.release);
            return;
          }

          // Stage 4: Suites, Pipelines, Schedules & CI API
          if (method === "GET" && pathname === "/api/suites") {
            sendJson(res, 200, { suites: store.listSuites() });
            return;
          }
          if (method === "POST" && pathname === "/api/suites") {
            const body = await readJsonBody<TestSuiteInput>(req);
            const suite = store.createSuite(body);
            sendJson(res, 201, { suite });
            return;
          }
          const suiteMatch = pathname.match(/^\/api\/suites\/([^/]+)$/);
          if (method === "PATCH" && suiteMatch) {
            const body = await readJsonBody<Partial<TestSuiteInput>>(req);
            const suite = store.updateSuite(suiteMatch[1]!, body);
            sendJson(res, 200, { suite });
            return;
          }
          const suiteRunMatch = pathname.match(/^\/api\/suites\/([^/]+)\/run$/);
          if (method === "POST" && suiteRunMatch) {
            const body = await readJsonBody<{
              environment_id?: string | null;
              target_checkout?: string | null;
              target_commit?: string | null;
              target_ref_kind?: TargetRefKind | null;
              target_ref?: string | null;
              target_node_id?: string | null;
              requested_lane?: ExecutionLane | null;
              target_dirty?: boolean;
              force_rerun?: boolean;
              machine_id?: string | null;
              provision_mode?: "reuse_or_build" | "rebuild" | "none" | null;
              trigger_source?: "portal" | "ci" | "schedule";
              requested_by?: string;
            }>(req);
            const idemKey = readHeaderString(req, "idempotency-key");
            const resolved = body.target_ref_kind
              ? await githubRemoteSync.resolveTargetRevision(body)
              : null;
            const effectiveSuiteActor =
              authMode === "github_oauth" && operatorPrincipal
                ? operatorPrincipal.actorLogin
                : body.requested_by?.trim() || operatorPrincipal?.actorLogin || "operator";
            const out = store.runSuite(suiteRunMatch[1]!, {
              ...body,
              requested_by: effectiveSuiteActor,
              ...(resolved
                ? {
                    target_checkout: resolved.target_checkout,
                    target_commit: resolved.target_commit,
                    target_ref_kind: resolved.target_ref_kind,
                    target_ref: resolved.requested_ref,
                    target_node_id: resolved.requested_node_id,
                    target_dirty: resolved.target_dirty,
                  }
                : {}),
              idempotency_key: idemKey,
            });
            sendJson(res, 202, out);
            return;
          }
          if (method === "GET" && pathname === "/api/suite-runs") {
            sendJson(res, 200, { suite_runs: store.listSuiteRuns() });
            return;
          }
          const suiteRunGetMatch = pathname.match(/^\/api\/suite-runs\/([^/]+)$/);
          if (method === "GET" && suiteRunGetMatch) {
            const srun = store.getSuiteRun(suiteRunGetMatch[1]!);
            if (!srun) {
              sendJson(res, 404, { error: "Nie znaleziono wykonania zestawu.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { suite_run: srun });
            return;
          }

          if (method === "GET" && pathname === "/api/pipelines") {
            sendJson(res, 200, { pipelines: store.listPipelines() });
            return;
          }
          if (method === "POST" && pathname === "/api/pipelines") {
            const body = await readJsonBody<TestPipelineInput>(req);
            const pipeline = store.createPipeline(body);
            sendJson(res, 201, { pipeline });
            return;
          }
          const pipelineMatch = pathname.match(/^\/api\/pipelines\/([^/]+)$/);
          if (method === "PATCH" && pipelineMatch) {
            const body = await readJsonBody<Partial<TestPipelineInput>>(req);
            const pipeline = store.updatePipeline(pipelineMatch[1]!, body);
            sendJson(res, 200, { pipeline });
            return;
          }
          const pipelineRunCreateMatch = pathname.match(/^\/api\/pipelines\/([^/]+)\/run$/);
          if (method === "POST" && pipelineRunCreateMatch) {
            const body = await readJsonBody<{
              environment_id?: string | null;
              target_checkout?: string | null;
              target_commit?: string | null;
              target_ref_kind?: TargetRefKind | null;
              target_ref?: string | null;
              target_node_id?: string | null;
              target_dirty?: boolean;
              force_rerun?: boolean;
              provision_mode?: "reuse_or_build" | "rebuild" | "none" | null;
              trigger_source?: "portal" | "ci" | "schedule";
              requested_by?: string;
            }>(req);
            const idemKey = readHeaderString(req, "idempotency-key");
            const resolved = body.target_ref_kind
              ? await githubRemoteSync.resolveTargetRevision(body)
              : null;
            const effectivePipeActor =
              authMode === "github_oauth" && operatorPrincipal
                ? operatorPrincipal.actorLogin
                : body.requested_by?.trim() || operatorPrincipal?.actorLogin || "operator";
            const out = store.startPipelineRun(pipelineRunCreateMatch[1]!, {
              ...body,
              requested_by: effectivePipeActor,
              ...(resolved
                ? {
                    target_checkout: resolved.target_checkout,
                    target_commit: resolved.target_commit,
                    target_ref_kind: resolved.target_ref_kind,
                    target_ref: resolved.requested_ref,
                    target_node_id: resolved.requested_node_id,
                    target_dirty: resolved.target_dirty,
                  }
                : {}),
              idempotency_key: idemKey,
            });
            sendJson(res, out.reused ? 200 : 202, out);
            return;
          }
          if (method === "GET" && pathname === "/api/pipeline-runs") {
            sendJson(res, 200, { pipeline_runs: store.listPipelineRuns() });
            return;
          }
          const pipelineRunGetMatch = pathname.match(/^\/api\/pipeline-runs\/([^/]+)$/);
          if (method === "GET" && pipelineRunGetMatch) {
            const prun = store.getPipelineRun(pipelineRunGetMatch[1]!);
            if (!prun) {
              sendJson(res, 404, { error: "Nie znaleziono wykonania pipeline'u.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { pipeline_run: prun });
            return;
          }

          if (method === "GET" && pathname === "/api/schedules") {
            sendJson(res, 200, { schedules: store.listSchedules() });
            return;
          }
          if (method === "POST" && pathname === "/api/schedules") {
            const body = await readJsonBody<ScheduleInput>(req);
            const schedule = store.createSchedule(body);
            sendJson(res, 201, { schedule });
            return;
          }
          const scheduleMatch = pathname.match(/^\/api\/schedules\/([^/]+)$/);
          if (method === "PATCH" && scheduleMatch) {
            const body = await readJsonBody<Partial<ScheduleInput>>(req);
            const schedule = store.updateSchedule(scheduleMatch[1]!, body);
            sendJson(res, 200, { schedule });
            return;
          }
          const scheduleOccMatch = pathname.match(/^\/api\/schedules\/([^/]+)\/occurrences$/);
          if (method === "GET" && scheduleOccMatch) {
            sendJson(res, 200, { occurrences: store.listScheduleOccurrences(scheduleOccMatch[1]!) });
            return;
          }
          if (method === "POST" && pathname === "/api/schedules/tick") {
            const body = await readJsonBody<{ now_iso?: string }>(req);
            const occurrences = store.tickSchedules(body.now_iso);
            sendJson(res, 200, { occurrences });
            return;
          }

          // CI API (machine-readable trigger & status summary for PR / commit gating)
          if (method === "POST" && pathname === "/api/ci/runs") {
            const body = await readJsonBody<{
              scenario_id?: string;
              suite_id?: string;
              pipeline_id?: string;
              version_id?: string;
              environment_id?: string;
              target_checkout?: string;
              target_commit?: string | null;
              target_dirty?: boolean;
              force_rerun?: boolean;
              machine_id?: string | null;
              provision_mode?: "reuse_or_build" | "rebuild" | "none";
              requested_by?: string;
            }>(req);
            const idemKey = readHeaderString(req, "idempotency-key");
            const effectiveCiActor =
              authMode === "github_oauth" && operatorPrincipal
                ? operatorPrincipal.actorLogin
                : (body.requested_by ?? "ci");
            if (body.pipeline_id) {
              const out = store.startPipelineRun(body.pipeline_id, {
                environment_id: body.environment_id,
                target_checkout: body.target_checkout,
                target_commit: body.target_commit ?? null,
                target_dirty: Boolean(body.target_dirty),
                force_rerun: Boolean(body.force_rerun),
                provision_mode: body.provision_mode,
                trigger_source: "ci",
                requested_by: effectiveCiActor,
                idempotency_key: idemKey,
              });
              sendJson(res, out.reused ? 200 : 202, {
                kind: "pipeline",
                id: out.pipeline_run.pipeline_run_id,
                ...out,
              });
              return;
            }
            if (body.suite_id) {
              const out = store.runSuite(body.suite_id, {
                environment_id: body.environment_id,
                target_checkout: body.target_checkout,
                target_commit: body.target_commit ?? null,
                target_dirty: Boolean(body.target_dirty),
                force_rerun: Boolean(body.force_rerun),
                machine_id: body.machine_id ?? null,
                provision_mode: body.provision_mode,
                trigger_source: "ci",
                requested_by: effectiveCiActor,
                idempotency_key: idemKey,
              });
              sendJson(res, 202, { kind: "suite", id: out.suite_run.suite_run_id, ...out });
              return;
            }
            if (body.scenario_id) {
              const out = store.enqueueRun({
                scenario_id: body.scenario_id,
                version_id: body.version_id,
                environment_id: body.environment_id,
                target_checkout: body.target_checkout,
                target_commit: body.target_commit ?? null,
                target_dirty: Boolean(body.target_dirty),
                force_rerun: Boolean(body.force_rerun),
                machine_id: body.machine_id ?? null,
                provision_mode: body.provision_mode,
                trigger_source: "ci",
                requested_by: effectiveCiActor,
                triggered_by_user_id: operatorPrincipal?.user?.user_id ?? null,
                idempotency_key: idemKey,
              });
              sendJson(res, out.reused ? 200 : 202, {
                kind: "scenario",
                id: out.run.lab_run_id,
                ...out,
              });
              return;
            }
            throw new ValidationError("Podaj scenario_id, suite_id albo pipeline_id.");
          }

          if (method === "POST" && pathname === "/api/ci/release-qualification/verify") {
            const body = await readJsonBody<{
              git_commit?: string;
              source_snapshot_sha256?: string | null;
              key_id?: string | null;
            }>(req);
            const evaluation = evaluateReleaseQualification(store, {
              gitCommit: typeof body.git_commit === "string" ? body.git_commit : "",
            });
            if (!evaluation.ok) {
              replyJson(409, {
                code: "RELEASE_GATE_BLOCKED",
                error:
                  "Bramka wydawnicza FullMagValid zablokowana: nie wszystkie scenariusze release_gate przeszły pomyślnie na wskazanym commicie.",
                git_commit: evaluation.git_commit,
                blocked_gates: evaluation.blocked_gates,
              });
              return;
            }
            if (!releaseSigningSecret) {
              throw new TestLabError(
                503,
                "RELEASE_SIGNING_KEY_MISSING",
                "Brak skonfigurowanego klucza FULLMAGVALID_RELEASE_SIGNING_KEY do podpisania ReleaseQualificationReceipt.v1.",
              );
            }
            const receipt = signReleaseQualificationReceipt(
              {
                git_commit: evaluation.git_commit,
                source_snapshot_sha256: body.source_snapshot_sha256 ?? null,
                hub_origin: publicOrigin,
                covered_lanes: evaluation.covered_lanes,
                scenarios: evaluation.scenarios,
                key_id: body.key_id ?? null,
              },
              releaseSigningSecret,
            );
            replyJson(200, { receipt });
            return;
          }

          const releaseDossierMatch = pathname.match(
            /^\/api\/ci\/release-qualification\/([^/]+)\/dossier\.zip$/,
          );
          if (method === "GET" && releaseDossierMatch) {
            const evaluation = evaluateReleaseQualification(store, {
              gitCommit: releaseDossierMatch[1]!,
            });
            if (!evaluation.ok) {
              replyJson(409, {
                code: "RELEASE_GATE_BLOCKED",
                error:
                  "Nie można wygenerować dossier wydawniczego: bramka release_gate jest zablokowana na wskazanym commicie.",
                git_commit: evaluation.git_commit,
                blocked_gates: evaluation.blocked_gates,
              });
              return;
            }
            if (!releaseSigningSecret) {
              throw new TestLabError(
                503,
                "RELEASE_SIGNING_KEY_MISSING",
                "Brak skonfigurowanego klucza FULLMAGVALID_RELEASE_SIGNING_KEY.",
              );
            }
            const snapshotSha = url.searchParams.get("source_snapshot_sha256");
            const receipt = signReleaseQualificationReceipt(
              {
                git_commit: evaluation.git_commit,
                source_snapshot_sha256:
                  snapshotSha && snapshotSha.trim() ? snapshotSha.trim() : null,
                hub_origin: publicOrigin,
                covered_lanes: evaluation.covered_lanes,
                scenarios: evaluation.scenarios,
              },
              releaseSigningSecret,
            );
            const zipBuffer = buildReleaseQualificationDossierZip(receipt);
            const shortSha = evaluation.git_commit.slice(0, 12);
            res.writeHead(200, {
              ...buildSecurityHeaders({ isHttps }),
              "Content-Type": "application/zip",
              "Content-Disposition": `attachment; filename="fullmagvalid-release-dossier-${shortSha}.zip"`,
              "Content-Length": zipBuffer.length,
              "Cache-Control": "no-store",
            });
            res.end(zipBuffer);
            return;
          }

          const ciRunMatch = pathname.match(/^\/api\/ci\/runs\/([^/]+)$/);
          if (method === "GET" && ciRunMatch) {
            const id = ciRunMatch[1]!;
            const prun = store.getPipelineRun(id);
            if (prun) {
              const childRuns = prun.run_ids
                .map((rid) => store.getRun(rid))
                .filter((r): r is NonNullable<typeof r> => r !== null);
              sendJson(res, 200, {
                kind: "pipeline",
                id: prun.pipeline_run_id,
                status: prun.status,
                verdict: prun.verdict,
                exit_code: prun.status !== "completed" ? null : prun.verdict === "passed" ? 0 : 1,
                pipeline_run: prun,
                runs: childRuns,
              });
              return;
            }
            const suiteRun = store.getSuiteRun(id);
            if (suiteRun) {
              const childRuns = suiteRun.run_ids
                .map((rid) => store.getRun(rid))
                .filter((r): r is NonNullable<typeof r> => r !== null);
              const visualHygieneWarnings = childRuns.filter((r) => {
                const latestAttempt = r.attempts[r.attempts.length - 1] ?? null;
                return (r.visual_hygiene ?? latestAttempt?.visual_hygiene) === "warning";
              }).length;
              sendJson(res, 200, {
                kind: "suite",
                id: suiteRun.suite_run_id,
                status: suiteRun.status,
                verdict: suiteRun.verdict,
                exit_code:
                  suiteRun.status !== "completed" ? null : suiteRun.verdict === "passed" ? 0 : 1,
                total_count: suiteRun.total_count,
                passed_count: suiteRun.passed_count,
                failed_count: suiteRun.failed_count,
                incomplete_count: suiteRun.incomplete_count,
                visual_hygiene_warnings: visualHygieneWarnings,
                suite_run: suiteRun,
                runs: childRuns,
              });
              return;
            }
            const run = store.getRun(id);
            if (!run) {
              sendJson(res, 404, { error: "Nie znaleziono wykonania CI.", code: "NOT_FOUND" });
              return;
            }
            const latest = run.attempts[run.attempts.length - 1] ?? null;
            sendJson(res, 200, {
              kind: "scenario",
              id: run.lab_run_id,
              status: run.status,
              verdict: run.verdict,
              exit_code: run.status !== "completed" ? null : run.verdict === "passed" ? 0 : 1,
              target_checkout: run.target_checkout,
              target_commit: run.target_commit,
              target_software_version: latest?.target_software_version ?? null,
              version_id: run.version_id,
              attempt_id: latest?.attempt_id ?? null,
              result: latest?.result ?? null,
            });
            return;
          }

          const runCancelMatch = pathname.match(/^\/api\/runs\/([^/]+)\/cancel$/);
          if (method === "POST" && runCancelMatch) {
            const body = await readJsonBody<{ requested_by?: string }>(req);
            const cancelActor =
              authMode === "github_oauth" && operatorPrincipal
                ? operatorPrincipal.actorLogin
                : body.requested_by;
            const run = store.cancelRun(runCancelMatch[1]!, cancelActor);
            sendJson(res, 200, { run });
            return;
          }

          // ── Mode A / Mode B Interactive UI Stage Recorder HTTP Routes ──
          if (method === "POST" && pathname === "/api/ui-recorder/sessions") {
            const { principal, ownerUserId } = requireUiRecorderPrincipal(req);
            const body = await readJsonBody<{
              scenario_id: string;
              base_version_id?: string | null;
              mode?: UiRecorderSessionMode;
              node_id?: string | null;
              slot_id?: string | null;
              environment_id?: string | null;
              gpu_uuid?: string | null;
              target_commit_sha?: string;
              webgl_profile?: WebGlProfile;
              viewport_spec?: string;
              seal_modifier?: UiRecorderSealModifier;
              background_tracking?: UiRecorderBackgroundTracking;
              idle_timeout_s?: number;
            }>(req);

            const scenarioId = typeof body.scenario_id === "string" ? body.scenario_id.trim() : "";
            const existingScenario = store.getScenario(scenarioId);
            if (!existingScenario) {
              throw new NotFoundError(`Nie znaleziono scenariusza '${scenarioId}'.`);
            }
            const baseVersion = body.base_version_id
              ? (existingScenario.versions.find((v) => v.version_id === body.base_version_id) ?? null)
              : existingScenario.latest_version;
            let initialCustomBlocks: Record<string, string> = {};
            if (baseVersion) {
              try {
                const specFile = store.readVersionPackageFile(
                  baseVersion.version_id,
                  "scenario.spec.ts",
                );
                if (specFile?.content) {
                  initialCustomBlocks = Object.fromEntries(
                    extractCustomSpecBlocks(specFile.content).entries(),
                  );
                }
              } catch {
                // Keep empty custom blocks if base spec has none or is non-compiled
              }
            }

            const masterCommit =
              store.listRemoteRefs().find((r) => r.ref_name === "master")?.commit_sha ?? null;
            const resolvedCommit =
              (typeof body.target_commit_sha === "string" && body.target_commit_sha.trim()) ||
              baseVersion?.source_commit ||
              masterCommit ||
              null;

            const session = store.createUiRecorderSession(
              {
                scenario_id: scenarioId,
                base_version_id: baseVersion?.version_id ?? null,
                mode: body.mode,
                node_id: body.node_id,
                slot_id: body.slot_id,
                environment_id: body.environment_id,
                gpu_uuid: body.gpu_uuid,
                target_commit_sha: resolvedCommit,
                webgl_profile: body.webgl_profile,
                viewport_spec: body.viewport_spec,
                seal_modifier: body.seal_modifier,
                background_tracking: body.background_tracking,
                custom_blocks: initialCustomBlocks,
                owner_user_id: ownerUserId,
                idle_timeout_s: body.idle_timeout_s,
              },
              toSecurityAuditContext(principal, req, trustProxy),
            );
            uiRecorderRelayHub.registerSession({
              recorderSessionId: session.recorder_session_id,
              ownerUserId: session.owner_user_id,
              ...(body.idle_timeout_s
                ? { idleTimeoutMs: Math.max(10, body.idle_timeout_s) * 1000 }
                : {}),
            });
            sendJson(res, 201, {
              session,
              ws_client_path: `/api/ui-recorder/sessions/${encodeURIComponent(session.recorder_session_id)}/client`,
            });
            return;
          }

          const uiRecSessionMatch = pathname.match(/^\/api\/ui-recorder\/sessions\/([^/]+)$/);
          if (uiRecSessionMatch) {
            const recId = uiRecSessionMatch[1]!;
            if (method === "GET") {
              const viewer = auth.requireViewerPrincipal(req);
              const session = store.getUiRecorderSession(recId);
              if (!session) {
                throw new NotFoundError(`Nie znaleziono sesji rejestratora '${recId}'.`);
              }
              const viewerOwnerId =
                viewer.kind === "user"
                  ? (viewer.user?.user_id ?? viewer.actorLogin)
                  : viewer.kind === "api_token"
                    ? (viewer.apiToken?.owner_user_id ?? "")
                    : "local-operator";
              if (!viewer.isAdmin && viewerOwnerId !== session.owner_user_id) {
                throw new ForbiddenError(
                  "FORBIDDEN_RECORDER_OWNER: Dostęp do szkicu sesji rejestratora ma wyłącznie jej właściciel.",
                );
              }
              sendJson(res, 200, { session });
              return;
            }

            if (method === "PATCH") {
              const { ownerUserId } = requireUiRecorderPrincipal(req);
              const existing = store.getUiRecorderSession(recId);
              if (!existing) {
                throw new NotFoundError(`Nie znaleziono sesji rejestratora '${recId}'.`);
              }
              if (ownerUserId !== existing.owner_user_id) {
                throw new ForbiddenError(
                  "FORBIDDEN_RECORDER_OWNER: Tylko właściciel sesji rejestratora może modyfikować jej szkic.",
                );
              }
              const patch = await readJsonBody<{
                status?: "dirty_prep" | "recording" | "saving" | "closed" | "failed";
                seal_modifier?: UiRecorderSealModifier;
                background_tracking?: UiRecorderBackgroundTracking;
                auto_seed_captured?: boolean;
                draft_ui_seed?: UiSeedSpec | null;
                draft_ui_stages?: readonly UiStageSpec[];
                custom_blocks?: Readonly<Record<string, string>>;
                draft_fixtures?: Readonly<Record<string, string>>;
              }>(req);
              const session = store.updateUiRecorderSessionDraft(recId, patch);
              if (session.status === "closed" || session.status === "failed") {
                uiRecorderRelayHub.closeSession(recId);
              }
              sendJson(res, 200, { session });
              return;
            }

            if (method === "DELETE") {
              const { principal, ownerUserId } = requireUiRecorderPrincipal(req);
              const existing = store.getUiRecorderSession(recId);
              if (!existing) {
                throw new NotFoundError(`Nie znaleziono sesji rejestratora '${recId}'.`);
              }
              if (!principal.isAdmin && ownerUserId !== existing.owner_user_id) {
                throw new ForbiddenError(
                  "FORBIDDEN_RECORDER_OWNER: Tylko właściciel może zamknąć sesję rejestratora.",
                );
              }
              const session = store.closeUiRecorderSession(
                recId,
                "closed",
                toSecurityAuditContext(principal, req, trustProxy),
              );
              uiRecorderRelayHub.closeSession(recId);
              sendJson(res, 200, { session });
              return;
            }
          }

          const uiRecSaveMatch = pathname.match(
            /^\/api\/ui-recorder\/sessions\/([^/]+)\/save-version$/,
          );
          if (method === "POST" && uiRecSaveMatch) {
            const recId = uiRecSaveMatch[1]!;
            const { principal, ownerUserId } = requireUiRecorderPrincipal(req);
            const session = store.getUiRecorderSession(recId);
            if (!session) {
              throw new NotFoundError(`Nie znaleziono sesji rejestratora '${recId}'.`);
            }
            if (ownerUserId !== session.owner_user_id) {
              throw new ForbiddenError(
                "FORBIDDEN_RECORDER_OWNER: Tylko właściciel sesji rejestratora może zapisać z niej nową wersję.",
              );
            }
            const scenario = store.getScenario(session.scenario_id);
            if (!scenario) {
              throw new NotFoundError(`Nie znaleziono scenariusza '${session.scenario_id}'.`);
            }
            const baseVersion = session.base_version_id
              ? (scenario.versions.find((v) => v.version_id === session.base_version_id) ??
                  scenario.latest_version)
              : scenario.latest_version;

            const body = await readJsonBody<{
              title?: string;
              goal?: string;
              ui_seed?: UiSeedSpec | null;
              ui_stages?: readonly UiStageSpec[];
              ui_guardian_policy?: UiGuardianPolicy | null;
              webgl_profile?: WebGlProfile;
              package_files?: Readonly<Record<string, string>>;
              existing_spec_source?: string;
              allow_drop_custom_blocks?: boolean;
              publish_candidate?: boolean;
              close_session?: boolean;
            }>(req);

            const effectiveStages = body.ui_stages ?? session.draft_ui_stages;
            if (!Array.isArray(effectiveStages) || effectiveStages.length === 0) {
              throw new ValidationError(
                "Sesja rejestratora nie zawiera żadnych nagranych etapów (ui_stages[]).",
              );
            }
            const effectiveSeed =
              body.ui_seed !== undefined ? body.ui_seed : session.draft_ui_seed;
            const effectiveGuardianPolicy =
              body.ui_guardian_policy !== undefined
                ? body.ui_guardian_policy
                : (baseVersion.ui_guardian_policy ?? {
                    quick_on_every_stage: true,
                    check_reduced_transparency: true,
                    fail_on_warning: false,
                  });
            const effectiveWebglProfile: WebGlProfile =
              body.webgl_profile ?? session.webgl_profile ?? baseVersion.webgl_profile ?? "swiftshader";
            const nextTitle =
              typeof body.title === "string" && body.title.trim().length >= 2
                ? body.title.trim()
                : baseVersion.manifest.title;
            const nextGoal =
              typeof body.goal === "string" && body.goal.trim().length >= 3
                ? body.goal.trim()
                : baseVersion.goal;

            let existingSpecSource = body.existing_spec_source;
            if (existingSpecSource === undefined) {
              try {
                existingSpecSource =
                  store.readVersionPackageFile(baseVersion.version_id, "scenario.spec.ts")
                    ?.content ?? undefined;
              } catch {
                existingSpecSource = undefined;
              }
            }

            let compiled: { readonly specSource: string; readonly preservedBlockIds: string[] };
            try {
              compiled = compileUiStagesToPlaywrightSpec(
                {
                  scenario_id: scenario.scenario_id,
                  title: nextTitle,
                  ...(effectiveSeed ? { ui_seed: effectiveSeed } : {}),
                  ui_stages: effectiveStages,
                  ...(effectiveGuardianPolicy
                    ? { ui_guardian_policy: effectiveGuardianPolicy }
                    : {}),
                },
                existingSpecSource,
                { allowDropCustomBlocks: body.allow_drop_custom_blocks === true },
              );
            } catch (err) {
              const msg = err instanceof Error ? err.message : String(err);
              if (msg.startsWith("CUSTOM_BLOCK_ORPHANED:")) {
                throw new ConflictError(msg, "CUSTOM_BLOCK_ORPHANED");
              }
              throw new ValidationError(msg);
            }

            // Inherit non-entrypoint files from baseVersion, then overlay recorder draft fixtures & explicit package_files
            const mergedPackageFiles: Record<string, string> = {};
            for (const rel of baseVersion.package_files) {
              if (rel === "scenario.yaml" || rel === "scenario.spec.ts") continue;
              const prevFile = store.readVersionPackageFile(baseVersion.version_id, rel);
              if (prevFile) {
                mergedPackageFiles[rel] = prevFile.content;
              }
            }
            for (const [rel, content] of Object.entries(
              store.readRecorderSessionDraftFixtures(recId),
            )) {
              mergedPackageFiles[rel] = content;
            }
            if (body.package_files) {
              for (const [rel, content] of Object.entries(body.package_files)) {
                if (typeof content === "string") {
                  mergedPackageFiles[rel] = content;
                }
              }
            }

            // Ruling P3-R5: normalize and guard any .fms archive fixture to "base64:<payload>" <= 64 MiB
            const MAX_FMS_BYTES = 64 * 1024 * 1024;
            for (const [rel, rawContent] of Object.entries(mergedPackageFiles)) {
              if (rel.toLowerCase().endsWith(".fms")) {
                const trimmed = rawContent.trim();
                const cleanB64 = trimmed.startsWith("base64:")
                  ? trimmed.slice("base64:".length).trim()
                  : trimmed;
                const decodedLen = Buffer.from(cleanB64, "base64").byteLength;
                if (decodedLen > MAX_FMS_BYTES) {
                  throw new TestLabError(
                    413,
                    "AUTO_SEED_FMS_TOO_LARGE",
                    `Archiwum sesji '${rel}' (${decodedLen} B) przekracza limit 64 MiB.`,
                  );
                }
                mergedPackageFiles[rel] = `base64:${cleanB64}`;
              }
            }
            if (
              effectiveSeed?.kind === "fms_archive" &&
              !mergedPackageFiles[effectiveSeed.archive_path]
            ) {
              throw new ValidationError(
                `Brak wymaganego pliku archiwum '${effectiveSeed.archive_path}' dla ui_seed.kind='fms_archive'.`,
              );
            }

            const auditCtx = toSecurityAuditContext(principal, req, trustProxy);
            const boundAuthor = resolveAuthenticatedAuthorId(principal);
            const idemKey = readHeaderString(req, "idempotency-key");
            const stageIdSet = new Set(effectiveStages.map((st) => st.stage_id));
            const fallbackStageId = effectiveStages[effectiveStages.length - 1]!.stage_id;
            const hasSolverStageBarrier = effectiveStages.some((st) =>
              st.barriers.some(
                (b: { readonly kind?: string }) => b.kind === "simulation_run_completed",
              ),
            );
            const baseScope = baseVersion.ui_scope ?? scenario.ui_scope ?? "interface_only";
            const effectiveUiScope = hasSolverStageBarrier ? "interface_and_solver" : baseScope;
            const remappedAssertions = baseVersion.manifest.assertions.map((assertion) =>
              stageIdSet.has(assertion.step_id)
                ? assertion
                : { ...assertion, step_id: fallbackStageId },
            );

            const saved = store.createScenarioVersion(
              scenario.scenario_id,
              {
                base_version_id: baseVersion.version_id,
                title: nextTitle,
                goal: nextGoal,
                ...(boundAuthor ? { author: boundAuthor } : {}),
                mode: "ui",
                ui_scope: effectiveUiScope,
                target: baseVersion.target,
                profile: baseVersion.profile,
                timeout_s: baseVersion.timeout_s,
                webgl_profile: effectiveWebglProfile,
                ui_seed: effectiveSeed,
                ui_stages: effectiveStages,
                ui_guardian_policy: effectiveGuardianPolicy,
                steps: effectiveStages.map((st) => ({
                  step_id: st.stage_id,
                  action: st.title,
                })),
                assertions: remappedAssertions,
                entrypoint_source: compiled.specSource,
                package_files: mergedPackageFiles,
                source_commit: /^[0-9a-f]{40}$/i.test(session.target_commit_sha)
                  ? session.target_commit_sha
                  : baseVersion.source_commit,
                publish_candidate: body.publish_candidate === true,
              },
              idemKey,
              {
                actor_rbac_role: principal.rbacRole,
                audit: auditCtx,
              },
            );

            const closedOrUpdatedSession =
              body.close_session === false
                ? store.updateUiRecorderSessionDraft(recId, {
                    draft_ui_seed: effectiveSeed,
                    draft_ui_stages: effectiveStages,
                  })
                : (() => {
                    const closed = store.closeUiRecorderSession(recId, "closed", auditCtx);
                    uiRecorderRelayHub.closeSession(recId);
                    return closed;
                  })();

            sendJson(res, saved.reused ? 200 : 201, {
              scenario: saved.scenario,
              version: saved.version,
              reused: saved.reused,
              compiled_spec: compiled.specSource,
              preserved_block_ids: compiled.preservedBlockIds,
              session: closedOrUpdatedSession,
            });
            return;
          }

          if (method === "POST" && pathname === "/api/workers/ui-recorder/claim") {
            const binding = authenticateWorker(req);
            if (binding.worker_type !== "runner-ui") {
              throw new ForbiddenError(
                "Tylko wykonawca typu 'runner-ui' (zakres 'worker:ui') może pobierać sesje rejestratora UI.",
              );
            }
            const body = await readJsonBody<{
              worker_id?: string;
              node_id?: string | null;
              environment_ids?: readonly string[];
            }>(req);
            if (body.worker_id !== undefined) {
              assertBoundWorkerIdentity(
                binding,
                body.worker_id,
                "runner-ui",
                body.environment_ids,
              );
            }
            if (isClientDisconnected(req, res)) {
              return;
            }
            const claimed = store.claimNextUiRecorderSession({
              worker_id: binding.worker_id,
              node_id: body.node_id ?? null,
              allowed_environment_ids: binding.allowed_environment_ids,
            });
            if (!claimed) {
              sendJson(res, 200, {
                claimed: false,
                session: null,
                target_url: null,
                backend_api_url: null,
                tunnel_ws_path: null,
              });
              return;
            }
            uiRecorderRelayHub.registerSession({
              recorderSessionId: claimed.session.recorder_session_id,
              ownerUserId: claimed.session.owner_user_id,
            });
            sendJson(res, 200, {
              claimed: true,
              session: claimed.session,
              target_url: claimed.target_url,
              backend_api_url: claimed.backend_api_url ?? claimed.session.backend_api_url ?? null,
              tunnel_ws_path: `/api/workers/ui-recorder/sessions/${encodeURIComponent(claimed.session.recorder_session_id)}/tunnel`,
            });
            return;
          }

          // Shared worker dispatch protocol
          if (method === "GET" && pathname === "/api/workers") {
            sendJson(res, 200, { workers: store.listWorkers() });
            return;
          }

          if (method === "POST" && pathname === "/api/workers/register") {
            const binding = authenticateWorker(req);
            const body = await readJsonBody<WorkerRegisterInput>(req);
            const { environment_ids } = assertBoundWorkerIdentity(
              binding,
              body.worker_id,
              body.worker_type,
              body.environment_ids,
            );
            const worker = store.registerWorker({
              ...body,
              worker_id: binding.worker_id,
              worker_type: binding.worker_type,
              environment_ids,
            });
            sendJson(res, 200, { worker });
            return;
          }

          if (method === "POST" && pathname === "/api/workers/claim") {
            const binding = authenticateWorker(req);
            const body = await readJsonBody<WorkerClaimRequest>(req);
            const { environment_ids } = assertBoundWorkerIdentity(
              binding,
              body.worker_id,
              body.worker_type,
              body.environment_ids,
            );
            if (isClientDisconnected(req, res)) {
              return;
            }
            const assignment = store.claimNextAttempt({
              ...body,
              worker_id: binding.worker_id,
              worker_type: binding.worker_type,
              environment_ids,
            });
            if (!assignment) {
              sendNoContent(res);
              return;
            }
            if (isClientDisconnected(req, res)) {
              store.releaseUndeliveredClaim(
                assignment.attempt_id,
                binding.worker_id,
                assignment.lease_generation,
              );
              return;
            }
            res.once("close", () => {
              if (!res.writableFinished) {
                try {
                  store.releaseUndeliveredClaim(
                    assignment.attempt_id,
                    binding.worker_id,
                    assignment.lease_generation,
                  );
                } catch {
                  // Ignore rollback errors if store is already closing during shutdown.
                }
              }
            });
            sendJson(res, 200, { assignment });
            return;
          }

          const heartbeatMatch = pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/heartbeat$/);
          if (method === "POST" && heartbeatMatch) {
            const binding = authenticateWorker(req);
            const body = await readJsonBody<WorkerHeartbeatRequest>(req);
            assertBoundWorkerIdentity(binding, body.worker_id);
            const attempt = store.heartbeatAttempt(heartbeatMatch[1]!, {
              ...body,
              worker_id: binding.worker_id,
            });
            sendJson(res, 200, {
              attempt,
              cancel_requested: attempt.cancel_requested,
              cancel_requested_at: attempt.cancel_requested_at,
            });
            return;
          }

          const workerEventsMatch = pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/events$/);
          if (method === "POST" && workerEventsMatch) {
            const binding = authenticateWorker(req);
            const body = await readJsonBody<WorkerEventBatchRequest>(req);
            assertBoundWorkerIdentity(binding, body.worker_id);
            const events = store.appendAttemptEvents(workerEventsMatch[1]!, {
              ...body,
              worker_id: binding.worker_id,
            });
            sendJson(res, 200, { events });
            return;
          }

          const workerStageMatch = pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/stage$/);
          if (method === "POST" && workerStageMatch) {
            const binding = authenticateWorker(req);
            const body = await readJsonBody<WorkerStageUpdateRequest>(req);
            assertBoundWorkerIdentity(binding, body.worker_id);
            const stage = store.updateAttemptStage(workerStageMatch[1]!, {
              ...body,
              worker_id: binding.worker_id,
            });
            sendJson(res, 200, { stage });
            return;
          }

          const workerLogsMatch = pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/logs$/);
          if (method === "POST" && workerLogsMatch) {
            const binding = authenticateWorker(req);
            const body = await readJsonBody<WorkerLogBatchRequest>(req);
            assertBoundWorkerIdentity(binding, body.worker_id);
            const logs = store.appendAttemptLogs(workerLogsMatch[1]!, {
              ...body,
              worker_id: binding.worker_id,
            });
            sendJson(res, 200, { logs });
            return;
          }

          const workerLiveFrameMatch = pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/live-frame$/);
          if (method === "POST" && workerLiveFrameMatch) {
            const binding = authenticateWorker(req);
            const body = await readJsonBody<WorkerLiveFrameRequest>(req, 4 * 1024 * 1024);
            assertBoundWorkerIdentity(binding, body.worker_id);
            const frame = store.setLiveFrame(workerLiveFrameMatch[1]!, {
              ...body,
              worker_id: binding.worker_id,
            });
            sendJson(res, 200, { frame });
            return;
          }

          const workerProvisionCreateMatch = pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/provision$/);
          if (method === "POST" && workerProvisionCreateMatch) {
            const binding = authenticateWorker(req);
            const body = await readJsonBody<{
              worker_id: string;
              node_id?: string | null;
              checkout_id: string;
              target_commit?: string | null;
              needs_frontend?: boolean;
              mode?: "reuse_or_build" | "rebuild" | "cleanup" | "repo_suite" | "exec_solver";
              repo_suite_key?: string | null;
              timeout_s?: number;
              exec_payload?: {
                script_rel_path?: string;
                files?: Array<{ path?: string; content_base64?: string }>;
                env?: Record<string, unknown>;
                timeout_s?: number;
              } | null;
              gpu_access?: "auto" | "disabled" | "required";
              ephemeral_dir?: string | null;
              backend_container?: string | null;
              attached_network?: string | null;
              attached_container?: string | null;
            }>(req, 16 * 1024 * 1024);
            assertBoundWorkerIdentity(binding, body.worker_id);
            store.assertWorkerOwnsActiveAttempt(workerProvisionCreateMatch[1]!, binding.worker_id);
            const onlineNodes = store.listRunnerNodes().filter((n) => n.status === "online");
            const requestedNodeId = body.node_id?.trim() || null;
            const nodeOnline = requestedNodeId
              ? onlineNodes.some((n) => n.node_id === requestedNodeId)
              : onlineNodes.length > 0;
            if (!nodeOnline) {
              throw new TestLabError(
                503,
                "PROVISIONER_OFFLINE",
                requestedNodeId
                  ? `Hostowy agent provisionera na stacji '${requestedNodeId}' nie jest aktywny.`
                  : "Hostowy agent provisionera Fullmaga nie jest aktywny. Uruchom na hoście: node testlab/adapters/fullmag-provisioner/server.mjs",
              );
            }
            const provMode =
              body.mode === "rebuild" ||
              body.mode === "cleanup" ||
              body.mode === "repo_suite" ||
              body.mode === "exec_solver"
                ? body.mode
                : "reuse_or_build";
            let repoSuiteKey: string | null = null;
            let repoSuiteCommand: readonly string[] | null = null;
            let repoSuiteImage: string | null = null;
            let repoSuiteEnv: Record<string, string> | null = null;
            let repoSuiteTimeoutS: number | null = null;
            if (provMode === "repo_suite") {
              repoSuiteKey = body.repo_suite_key?.trim() || null;
              const catalogEntry = repoSuiteKey ? catalogByRepoSuiteKey.get(repoSuiteKey) : undefined;
              if (!repoSuiteKey || !catalogEntry || !catalogEntry.command || catalogEntry.command.length === 0) {
                throw new ValidationError(
                  `Nieznany lub nieautoryzowany repo_suite_key '${String(repoSuiteKey ?? "")}' w katalogu Hub.`,
                );
              }
              repoSuiteCommand = catalogEntry.command;
              repoSuiteImage = catalogEntry.docker_image ?? "python:3.12-slim";
              if (catalogEntry.env && typeof catalogEntry.env === "object" && !Array.isArray(catalogEntry.env)) {
                const validatedEnv: Record<string, string> = {};
                for (const [k, v] of Object.entries(catalogEntry.env)) {
                  if (!REPO_SUITE_SAFE_ENV_RE.test(k)) {
                    throw new ValidationError(`Nieprawidłowa nazwa zmiennej środowiskowej repo_suite: '${k}'.`);
                  }
                  if (typeof v !== "string" || v.length > 4096 || v.includes("\0")) {
                    throw new ValidationError(`Nieprawidłowa wartość zmiennej środowiskowej repo_suite '${k}'.`);
                  }
                  validatedEnv[k] = v;
                }
                if (Object.keys(validatedEnv).length > 0) {
                  repoSuiteEnv = validatedEnv;
                }
              }
              const explicitSuiteTimeout =
                typeof body.timeout_s === "number" && Number.isFinite(body.timeout_s) && body.timeout_s > 0
                  ? body.timeout_s
                  : null;
              const catalogSuiteTimeout =
                typeof catalogEntry.timeout_s === "number" &&
                Number.isFinite(catalogEntry.timeout_s) &&
                catalogEntry.timeout_s > 0
                  ? catalogEntry.timeout_s
                  : null;
              const effectiveSuiteTimeout = explicitSuiteTimeout ?? catalogSuiteTimeout ?? 1800;
              repoSuiteTimeoutS = Math.min(
                MAX_SCENARIO_TIMEOUT_S,
                Math.max(1, Math.round(effectiveSuiteTimeout)),
              );
            }
            // Server-owned container/workspace enforcement: never trust worker-supplied container/network/path targets.
            // Both cleanup and exec_solver are bound strictly to exact resources recorded in SQLite for this attempt.
            const attemptId = workerProvisionCreateMatch[1]!;
            const recordedProvision =
              provMode === "cleanup" || provMode === "exec_solver"
                ? store.getActiveAttemptProvisionTarget(attemptId)
                : null;
            let execPayload: ProvisionExecPayload | null = null;
            if (provMode === "exec_solver") {
              if (!recordedProvision?.backend_container || !recordedProvision?.ephemeral_dir) {
                throw new ValidationError(
                  "Próba exec_solver wymaga wcześniej utworzonego backend_container i ephemeral_dir dla tego attempt_id.",
                );
              }
              const rawExec = body.exec_payload;
              const scriptRel = typeof rawExec?.script_rel_path === "string" ? rawExec.script_rel_path.trim() : "";
              if (!isSafeExecRelPath(scriptRel)) {
                throw new ValidationError(`Nieprawidłowa ścieżka script_rel_path: '${scriptRel}'.`);
              }
              const rawFiles = Array.isArray(rawExec?.files) ? rawExec.files : [];
              if (rawFiles.length === 0 || rawFiles.length > 256) {
                throw new ValidationError(`exec_payload.files musi zawierać 1..256 plików (otrzymano ${rawFiles.length}).`);
              }
              const cleanFiles: ProvisionExecFile[] = [];
              let totalDecodedBytes = 0;
              for (const entry of rawFiles) {
                const relPath = typeof entry?.path === "string" ? entry.path.trim() : "";
                const b64 = typeof entry?.content_base64 === "string" ? entry.content_base64 : "";
                if (!isSafeExecRelPath(relPath)) {
                  throw new ValidationError(`Odrzucono niebezpieczną ścieżkę pliku w exec_payload: '${relPath}'.`);
                }
                const decoded = Buffer.from(b64, "base64");
                totalDecodedBytes += decoded.byteLength;
                if (totalDecodedBytes > 10 * 1024 * 1024) {
                  throw new ValidationError("Łączny rozmiar plików w exec_payload przekracza 10 MiB.");
                }
                cleanFiles.push({ path: relPath, content_base64: b64 });
              }
              const cleanEnv: Record<string, string> = {};
              if (rawExec?.env && typeof rawExec.env === "object" && !Array.isArray(rawExec.env)) {
                for (const [k, v] of Object.entries(rawExec.env)) {
                  if (!EXEC_SOLVER_SAFE_ENV_RE.test(k)) continue;
                  if (typeof v !== "string" || v.length > 8192 || v.includes("\0")) continue;
                  cleanEnv[k] = v;
                }
              }
              const rawTimeout = Number(rawExec?.timeout_s ?? 600);
              const timeoutS = Number.isFinite(rawTimeout)
                ? Math.min(MAX_SCENARIO_TIMEOUT_S, Math.max(1, Math.round(rawTimeout)))
                : 600;
              execPayload = {
                script_rel_path: scriptRel,
                files: cleanFiles,
                env: cleanEnv,
                timeout_s: timeoutS,
              };
            }
            const fallbackNodeId = requestedNodeId ?? onlineNodes[0]!.node_id;
            const checkoutId = String(body.checkout_id || "master").trim();
            if (provMode === "cleanup" && !recordedProvision) {
              const finalNoop = store.createCompletedNoopProvisionJob({
                attempt_id: attemptId,
                node_id: fallbackNodeId,
                lane: "cleanup",
                priority: 100,
                payload: {
                  worker_id: binding.worker_id,
                  checkout_id: checkoutId,
                  target_commit: null,
                  needs_frontend: false,
                  mode: "cleanup",
                  gpu_access: "auto",
                  repo_suite_key: null,
                  repo_suite_command: null,
                  repo_suite_image: null,
                  repo_suite_env: null,
                  repo_suite_timeout_s: null,
                  exec_payload: null,
                  ephemeral_dir: null,
                  backend_container: null,
                  attached_network: null,
                  attached_container: null,
                  noop: true,
                },
                result: { cleaned: false, detached_network: false, noop: true },
              });
              sendJson(res, 202, { job: formatWorkerProvisionJobResponse(finalNoop) });
              return;
            }
            const usesRecordedTarget = provMode === "cleanup" || provMode === "exec_solver";
            const effectiveNodeId = usesRecordedTarget
              ? (recordedProvision?.node_id ?? fallbackNodeId)
              : fallbackNodeId;
            const targetCommit =
              typeof body.target_commit === "string" && body.target_commit.trim()
                ? body.target_commit.trim().toLowerCase()
                : null;
            const lane: ProvisionJobLane = provMode === "cleanup" ? "cleanup" : "build_up";
            const priority = provMode === "cleanup" ? 100 : provMode === "exec_solver" ? 80 : 50;
            const enqueued = store.enqueueProvisionJob({
              attempt_id: attemptId,
              node_id: effectiveNodeId,
              lane,
              priority,
              slot_id: usesRecordedTarget ? (recordedProvision?.slot_id ?? null) : null,
              requested_commit_sha: targetCommit,
              payload: {
                worker_id: binding.worker_id,
                checkout_id: checkoutId,
                target_commit: targetCommit,
                needs_frontend: provMode === "exec_solver" ? false : body.needs_frontend !== false,
                mode: provMode,
                gpu_access:
                  body.gpu_access === "disabled" || body.gpu_access === "required"
                    ? body.gpu_access
                    : "auto",
                repo_suite_key: repoSuiteKey,
                repo_suite_command: repoSuiteCommand,
                repo_suite_image: repoSuiteImage,
                repo_suite_env: repoSuiteEnv,
                repo_suite_timeout_s: repoSuiteTimeoutS,
                exec_payload: execPayload,
                ephemeral_dir: usesRecordedTarget ? (recordedProvision?.ephemeral_dir ?? null) : null,
                backend_container: usesRecordedTarget ? (recordedProvision?.backend_container ?? null) : null,
                attached_network: provMode === "cleanup" ? (recordedProvision?.attached_network ?? null) : null,
                attached_container: provMode === "cleanup" ? (recordedProvision?.attached_container ?? null) : null,
              },
            });
            sendJson(res, 202, { job: formatWorkerProvisionJobResponse(enqueued) });
            return;
          }

          const workerProvisionGetMatch = pathname.match(
            /^\/api\/workers\/attempts\/([^/]+)\/provision\/([^/]+)$/,
          );
          if (method === "GET" && workerProvisionGetMatch) {
            const binding = authenticateWorker(req);
            const job = store.getProvisionJob(workerProvisionGetMatch[2]!);
            if (
              !job ||
              job.attempt_id !== workerProvisionGetMatch[1] ||
              job.payload.worker_id !== binding.worker_id
            ) {
              sendJson(res, 404, { error: "Nie znaleziono zadania provisionera.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { job: formatWorkerProvisionJobResponse(job) });
            return;
          }

          const workerPackageMatch = pathname.match(/^\/api\/workers\/packages\/([a-f0-9]{64})$/);
          if (method === "GET" && workerPackageMatch) {
            const binding = authenticateWorker(req);
            const attemptId = url.searchParams.get("attempt_id")?.trim() || null;
            const pkg = attemptId
              ? store.readAttemptPackageBundle(attemptId, workerPackageMatch[1]!, binding.worker_id)
              : store.readPackageBundle(workerPackageMatch[1]!);
            if (!pkg) {
              sendJson(res, 404, { error: "Nie znaleziono pakietu testowego.", code: "NOT_FOUND" });
              return;
            }
            sendJson(res, 200, { package: pkg });
            return;
          }

          const workerArtifactsStreamMatch = pathname.match(
            /^\/api\/workers\/attempts\/([^/]+)\/artifacts-stream$/,
          );
          if (method === "PUT" && workerArtifactsStreamMatch) {
            const binding = authenticateWorker(req);
            const attemptId = workerArtifactsStreamMatch[1]!;

            const workerIdHeader = readHeaderString(req, "x-worker-id");
            if (workerIdHeader !== null) {
              assertBoundWorkerIdentity(binding, workerIdHeader);
            }

            const rawRelPath = url.searchParams.get("path") ?? "";
            if (!rawRelPath || !isSafeRelativePath(rawRelPath)) {
              throw new ValidationError(`Nieprawidłowa ścieżka artefaktu '${rawRelPath}'.`, [
                {
                  field: "path",
                  code: "INVALID_RELATIVE_PATH",
                  message: "Parametr path musi być bezpieczną ścieżką względną bez '..'.",
                },
              ]);
            }

            const rawRole = url.searchParams.get("role")?.trim() || "worker";
            if (rawRole !== "worker" && rawRole !== "observer") {
              throw new ValidationError(`Nieprawidłowa rola producenta artefaktu '${rawRole}'.`, [
                {
                  field: "role",
                  code: "INVALID_ARTIFACT_ROLE",
                  message: "Dozwolone wartości role to 'worker' albo 'observer'.",
                },
              ]);
            }

            const leaseToken = readHeaderString(req, "x-lease-token");
            if (!leaseToken) {
              throw new ValidationError("Wymagany nagłówek X-Lease-Token.");
            }
            const rawLeaseGen = readHeaderString(req, "x-lease-generation");
            const leaseGeneration = rawLeaseGen !== null ? Number(rawLeaseGen) : Number.NaN;
            if (!Number.isInteger(leaseGeneration) || leaseGeneration < 1) {
              throw new ValidationError("Nagłówek X-Lease-Generation musi być dodatnią liczbą całkowitą.");
            }

            const expectedSha256 = readHeaderString(req, "x-content-sha256")?.toLowerCase() ?? "";
            if (!/^[a-f0-9]{64}$/.test(expectedSha256)) {
              throw new ValidationError(
                "Nagłówek X-Content-Sha256 musi być 64-znakowym skrótem szesnastkowym SHA-256.",
              );
            }

            const contentType = readHeaderString(req, "content-type") ?? "application/octet-stream";
            if (/[\r\n]/.test(contentType)) {
              throw new ValidationError("Nagłówek Content-Type nie może zawierać znaków nowej linii.");
            }

            const maxAllowedBytes = resolveStreamArtifactMaxBytes(rawRelPath, contentType);
            const contentLengthHeader = readHeaderString(req, "content-length");
            if (contentLengthHeader !== null) {
              const declaredLen = Number(contentLengthHeader);
              if (!Number.isFinite(declaredLen) || declaredLen < 0 || !Number.isInteger(declaredLen)) {
                throw new ValidationError("Nieprawidłowy nagłówek Content-Length.");
              }
              if (declaredLen > maxAllowedBytes) {
                throw new TestLabError(
                  413,
                  "PAYLOAD_TOO_LARGE",
                  `Rozmiar artefaktu '${rawRelPath}' przekracza limit ${Math.round(maxAllowedBytes / (1024 * 1024))} MiB.`,
                );
              }
            }

            // Validate active attempt lease BEFORE creating any staging .tmp file on disk.
            store.assertActiveAttemptLease(
              attemptId,
              binding.worker_id,
              leaseToken,
              leaseGeneration,
            );

            const STREAM_HIGH_WATER_MARK = 256 * 1024;
            const stagingTmpPath = store.createArtifactStreamStagingPath(attemptId);
            let renamed = false;
            const sha256Hasher = createHash("sha256");
            let byteLength = 0;

            const sourceStream = new PassThrough({ highWaterMark: STREAM_HIGH_WATER_MARK });
            const onData = (chunk: Buffer | string) => {
              const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
              if (!sourceStream.write(buf)) {
                req.pause();
              }
            };
            const onDrain = () => {
              if (!sourceStream.destroyed) {
                req.resume();
              }
            };
            const onEnd = () => {
              sourceStream.end();
            };
            const onAborted = () => {
              sourceStream.destroy(
                new ValidationError("Połączenie strumienia artefaktu zostało przerwane przed zakończeniem."),
              );
            };
            const onReqError = (err: Error) => {
              sourceStream.destroy(err);
            };
            const onReqClose = () => {
              if (!req.complete && !sourceStream.writableEnded && !sourceStream.destroyed) {
                sourceStream.destroy(
                  new ValidationError("Gniazdo klienta zostało zamknięte przed ukończeniem strumienia."),
                );
              }
            };

            const reqSocket = req.socket;
            req.on("data", onData);
            sourceStream.on("drain", onDrain);
            req.on("end", onEnd);
            req.on("aborted", onAborted);
            req.on("error", onReqError);
            req.on("close", onReqClose);
            res.on("close", onReqClose);
            reqSocket?.on("close", onReqClose);
            reqSocket?.on("error", onReqError);

            const byteLimitAndSha256Transform = new Transform({
              highWaterMark: STREAM_HIGH_WATER_MARK,
              transform(chunk: Buffer, _encoding, callback) {
                byteLength += chunk.length;
                if (byteLength > maxAllowedBytes) {
                  req.off("data", onData);
                  req.pause();
                  callback(
                    new TestLabError(
                      413,
                      "PAYLOAD_TOO_LARGE",
                      `Rozmiar artefaktu '${rawRelPath}' przekracza limit ${Math.round(maxAllowedBytes / (1024 * 1024))} MiB.`,
                    ),
                  );
                  return;
                }
                sha256Hasher.update(chunk);
                callback(null, chunk);
              },
            });

            try {
              await pipeline(
                sourceStream,
                byteLimitAndSha256Transform,
                createWriteStream(stagingTmpPath, { highWaterMark: STREAM_HIGH_WATER_MARK }),
              );
              if (!req.complete) {
                throw new ValidationError("Niekompletny strumień HTTP podczas wysyłania artefaktu.");
              }
              const computedSha256 = sha256Hasher.digest("hex");
              const artifact = store.registerStreamedAttemptArtifact({
                attempt_id: attemptId,
                worker_id: binding.worker_id,
                lease_token: leaseToken,
                lease_generation: leaseGeneration,
                relative_path: rawRelPath,
                role: rawRole,
                content_type: contentType,
                staging_file_path: stagingTmpPath,
                expected_sha256: expectedSha256,
                computed_sha256: computedSha256,
                byte_length: byteLength,
              });
              renamed = true;
              sendJson(res, 201, { artifact });
              return;
            } finally {
              req.off("data", onData);
              sourceStream.off("drain", onDrain);
              req.off("end", onEnd);
              req.off("aborted", onAborted);
              req.off("error", onReqError);
              req.off("close", onReqClose);
              res.off("close", onReqClose);
              reqSocket?.off("close", onReqClose);
              reqSocket?.off("error", onReqError);
              if (!renamed) {
                try {
                  rmSync(stagingTmpPath, { force: true });
                } catch {
                  // Best-effort cleanup of staging .tmp file
                }
              }
            }
          }

          const workerArtifactsMatch = pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/artifacts$/);
          if (method === "POST" && workerArtifactsMatch) {
            const binding = authenticateWorker(req);
            const body = await readJsonBody<WorkerArtifactUploadRequest>(
              req,
              MAX_ARTIFACT_BODY_BYTES,
            );
            assertBoundWorkerIdentity(binding, body.worker_id);
            const artifact = store.uploadAttemptArtifact(workerArtifactsMatch[1]!, {
              ...body,
              worker_id: binding.worker_id,
            });
            sendJson(res, 201, { artifact });
            return;
          }

          const completeMatch = pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/complete$/);
          if (method === "POST" && completeMatch) {
            const binding = authenticateWorker(req);
            const body = await readJsonBody<WorkerCompleteAttemptRequest>(req);
            assertBoundWorkerIdentity(binding, body.worker_id);
            const verifiedBinaryTrust = store.getAttemptVerifiedBinaryTrust(completeMatch[1]!);
            let run = store.completeAttempt(
              completeMatch[1]!,
              {
                ...body,
                worker_id: binding.worker_id,
              },
              verifiedBinaryTrust
                ? {
                    trustedEquivalentBinaryCommitSha: verifiedBinaryTrust.binary_commit_sha,
                    trustedEquivalentCheckoutCommitSha: verifiedBinaryTrust.checkout_commit_sha,
                  }
                : undefined,
            );
            if (githubIssuesSync.enabled) {
              try {
                const result = store.getAttemptResult(completeMatch[1]!);
                const link = await githubIssuesSync.onRunCompleted(run, result);
                if (link) {
                  run = store.getRun(run.lab_run_id) ?? run;
                }
              } catch (ghErr) {
                console.error(
                  JSON.stringify({
                    event: "fullmagvalid.github_issues.sync_error",
                    lab_run_id: run.lab_run_id,
                    message: ghErr instanceof Error ? ghErr.message : String(ghErr),
                  }),
                );
              }
            }
            replyJson(200, { run });
            return;
          }

          replyJson(404, {
            error: `Nieznany zasób API: ${method} ${pathname}`,
            code: "ENDPOINT_NOT_FOUND",
          });
          return;
        }

        // Static web frontend under the same portal URL
        if ((method === "GET" || method === "HEAD") && webDistDir) {
          if (serveStaticFile(res, webDistDir, pathname, isHttps)) {
            return;
          }
        }

        replyJson(404, {
          error: `Nie znaleziono zasobu: ${pathname}`,
          code: "NOT_FOUND",
        });
      } catch (error) {
        if (res.headersSent || res.writableEnded || res.destroyed) {
          if (!req.complete && !req.destroyed) {
            req.destroy();
          }
          return;
        }
        const isOversizedPayload = error instanceof TestLabError && error.statusCode === 413;
        const closeOnUnreadBody = drainUnreadRequestBounded(req, isOversizedPayload);
        if (isOversizedPayload && !req.complete) {
          res.once("finish", () => {
            setTimeout(() => {
              if (!req.destroyed) {
                req.destroy();
              }
            }, 25).unref?.();
          });
        }
        if (error instanceof TestLabError) {
          replyJson(
            error.statusCode,
            {
              error: error.message,
              code: error.code,
              issues: error.issues,
            },
            closeOnUnreadBody,
          );
          return;
        }

        // Keep internal exception details in server logs; never leak stack/messages in HTTP 500 responses.
        console.error(
          JSON.stringify({
            event: "fullmagvalid.portal.internal_error",
            message: error instanceof Error ? error.message : String(error),
          }),
        );
        replyJson(
          500,
          {
            error: "Wewnętrzny błąd portalu FullMagValid.",
            code: "INTERNAL_ERROR",
          },
          closeOnUnreadBody,
        );
      }
    })();
  });
  // Keep upstream HTTP/1.1 keep-alive connections open strictly longer than both
  // Undici client pools (4s–60s) and Caddy's reverse_proxy idle pool (default 2m)
  // so pooled POST requests never race a Node.js half-close (ECONNRESET / wsarecv / HTTP 502).
  server.keepAliveTimeout = 130_000;
  server.headersTimeout = 135_000;
  server.requestTimeout = 300_000;

  // Mode B Outbound Worker Tunnel <-> Portal Owner Client RFC 6455 WebSocket Relay (Ruling P3-R6)
  const activeUpgradedSockets = new Set<import("node:stream").Duplex>();
  server.on("upgrade", (req, socket, head) => {
    activeUpgradedSockets.add(socket);
    socket.once("close", () => {
      activeUpgradedSockets.delete(socket);
    });
    try {
      const url = new URL(req.url ?? "/", "http://localhost");
      const pathname = decodeURIComponent(url.pathname);

      const workerTunnelMatch = pathname.match(
        /^\/api\/workers\/ui-recorder\/sessions\/([^/]+)\/tunnel$/,
      );
      if (workerTunnelMatch) {
        const recId = workerTunnelMatch[1]!;
        let binding: WorkerCredentialBinding;
        try {
          binding = authenticateWorker(req);
        } catch (err) {
          const status = err instanceof TestLabError ? err.statusCode : 401;
          rejectWebSocketUpgrade(
            socket,
            status,
            status === 403 ? "Forbidden" : "Unauthorized",
            err instanceof Error ? err.message : "Unauthorized worker",
          );
          return;
        }
        if (binding.worker_type !== "runner-ui") {
          rejectWebSocketUpgrade(
            socket,
            403,
            "Forbidden",
            "Worker tunnel requires runner-ui (worker:ui) credential.",
          );
          return;
        }

        const session = store.getUiRecorderSession(recId);
        if (!session || session.status === "closed" || session.status === "failed") {
          rejectWebSocketUpgrade(
            socket,
            404,
            "Not Found",
            `Active UI recorder session '${recId}' not found.`,
          );
          return;
        }

        const wsConn = acceptWebSocketUpgrade(req, socket, head, {
          maxPayloadBytes: DEFAULT_WORKER_TUNNEL_MAX_WS_PAYLOAD_BYTES,
        });
        if (!wsConn) return;

        uiRecorderRelayHub.registerSession({
          recorderSessionId: recId,
          ownerUserId: session.owner_user_id,
        });

        const detachWorker = uiRecorderRelayHub.attachWorkerTunnel(
          recId,
          (payload) => wsConn.sendPayload(payload),
          () => wsConn.close(1000, "session_closed"),
        );

        wsConn.onMessage((msg, isBinary) => {
          if (isBinary) {
            uiRecorderRelayHub.forwardWorkerFrame(recId, msg);
            return;
          }
          const text = typeof msg === "string" ? msg : msg.toString("utf8");
          let clientSafeText = text;
          try {
            const parsed = JSON.parse(text) as Record<string, unknown>;
            if (parsed.type === "screencast_frame") {
              uiRecorderRelayHub.forwardWorkerFrame(recId, text);
              return;
            }
            if (
              parsed.type === "draft_fixtures_sync" &&
              parsed.fixtures &&
              typeof parsed.fixtures === "object"
            ) {
              store.updateUiRecorderSessionDraft(recId, {
                draft_fixtures: parsed.fixtures as Record<string, string>,
              });
              return;
            }
            const snap =
              parsed.type === "session_snapshot" ||
              parsed.type === "stage_sealed" ||
              parsed.type === "drift_detected"
                ? (parsed.snapshot as Record<string, unknown> | undefined)
                : undefined;
            if (snap && typeof snap === "object") {
              const autoSeed = Boolean(snap.autoSeedCaptured);
              const nextStatus =
                snap.status === "recording" || autoSeed ? "recording" : "dirty_prep";
              store.updateUiRecorderSessionDraft(recId, {
                status: nextStatus,
                ...(snap.sealModifier === "ctrl" || snap.sealModifier === "alt"
                  ? { seal_modifier: snap.sealModifier }
                  : {}),
                ...(snap.backgroundTracking === "track" ||
                snap.backgroundTracking === "ignore_explore"
                  ? { background_tracking: snap.backgroundTracking }
                  : {}),
                auto_seed_captured: autoSeed,
                ...(snap.uiSeed !== undefined
                  ? { draft_ui_seed: (snap.uiSeed as UiSeedSpec | null) ?? null }
                  : {}),
                ...(Array.isArray(snap.stages)
                  ? { draft_ui_stages: snap.stages as UiStageSpec[] }
                  : {}),
                ...(parsed.fixtures && typeof parsed.fixtures === "object"
                  ? { draft_fixtures: parsed.fixtures as Record<string, string> }
                  : {}),
              });
            }
            if ("fixtures" in parsed) {
              const { fixtures: _omitFixtures, ...withoutFixtures } = parsed;
              clientSafeText = JSON.stringify(withoutFixtures);
            }
          } catch {
            // Forward non-JSON text frame unchanged
          }
          uiRecorderRelayHub.forwardWorkerEvent(recId, clientSafeText);
        });

        wsConn.onClose(() => {
          detachWorker();
        });
        return;
      }

      const clientMatch = pathname.match(/^\/api\/ui-recorder\/sessions\/([^/]+)\/client$/);
      if (clientMatch) {
        const recId = clientMatch[1]!;
        const secFetchSiteRaw = req.headers["sec-fetch-site"];
        const secFetchSite =
          typeof secFetchSiteRaw === "string" ? secFetchSiteRaw.trim().toLowerCase() : "";
        if (secFetchSite && secFetchSite !== "same-origin" && secFetchSite !== "none") {
          rejectWebSocketUpgrade(
            socket,
            403,
            "Forbidden",
            "Cross-site Sec-Fetch-Site rejected on recorder WebSocket.",
          );
          return;
        }
        if (!isAllowedStreamOrigin(req, publicOrigin, trustProxy)) {
          rejectWebSocketUpgrade(
            socket,
            403,
            "Forbidden",
            "Disallowed Origin on recorder WebSocket.",
          );
          return;
        }

        let ownerUserId: string;
        try {
          const authRes = requireUiRecorderPrincipal(req);
          ownerUserId = authRes.ownerUserId;
        } catch (err) {
          const status = err instanceof TestLabError ? err.statusCode : 401;
          rejectWebSocketUpgrade(
            socket,
            status,
            status === 403 ? "Forbidden" : "Unauthorized",
            err instanceof Error ? err.message : "Authentication required",
          );
          return;
        }

        const session = store.getUiRecorderSession(recId);
        if (!session || session.status === "closed" || session.status === "failed") {
          rejectWebSocketUpgrade(
            socket,
            404,
            "Not Found",
            `Active UI recorder session '${recId}' not found.`,
          );
          return;
        }

        uiRecorderRelayHub.registerSession({
          recorderSessionId: recId,
          ownerUserId: session.owner_user_id,
        });

        if (ownerUserId !== session.owner_user_id) {
          rejectWebSocketUpgrade(
            socket,
            403,
            "Forbidden",
            "FORBIDDEN_RECORDER_OWNER: user is not the owner of this recorder session.",
          );
          return;
        }

        const wsConn = acceptWebSocketUpgrade(req, socket, head, {
          maxPayloadBytes: DEFAULT_MAX_WS_PAYLOAD_BYTES,
        });
        if (!wsConn) return;

        let detachClient: () => void;
        try {
          detachClient = uiRecorderRelayHub.attachClient(
            recId,
            ownerUserId,
            (payload) => wsConn.sendPayload(payload),
            () => wsConn.close(1000, "session_closed"),
          );
        } catch (err) {
          wsConn.close(1008, err instanceof Error ? err.message : "FORBIDDEN_RECORDER_OWNER");
          return;
        }

        wsConn.onMessage((msg) => {
          const text = typeof msg === "string" ? msg : msg.toString("utf8");
          try {
            uiRecorderRelayHub.forwardClientCommand(recId, ownerUserId, text);
          } catch (err) {
            wsConn.sendText(
              JSON.stringify({
                type: "recorder_error",
                code: "CLIENT_COMMAND_ERROR",
                message: err instanceof Error ? err.message : String(err),
              }),
            );
          }
        });

        wsConn.onClose(() => {
          detachClient();
        });
        return;
      }

      rejectWebSocketUpgrade(socket, 404, "Not Found", `Unknown WebSocket endpoint '${pathname}'.`);
    } catch {
      rejectWebSocketUpgrade(socket, 400, "Bad Request", "Malformed WebSocket upgrade request.");
    }
  });

  const closeUpgradedWebSockets = () => {
    uiRecorderRelayHub.closeAll();
    for (const sock of [...activeUpgradedSockets]) {
      activeUpgradedSockets.delete(sock);
      if (!sock.destroyed) {
        sock.destroy();
      }
    }
  };

  if (typeof server.closeAllConnections === "function") {
    const origCloseAllConnections = server.closeAllConnections.bind(server);
    server.closeAllConnections = () => {
      closeUpgradedWebSockets();
      origCloseAllConnections();
    };
  }

  const origServerClose = server.close.bind(server);
  server.close = ((cb?: (err?: Error) => void) => {
    closeUpgradedWebSockets();
    return origServerClose(cb);
  }) as typeof server.close;

  server.on("close", () => {
    closeUpgradedWebSockets();
  });

  return server;
}
