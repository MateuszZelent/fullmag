import { createHash, randomBytes, randomUUID } from "node:crypto";
import { EventEmitter } from "node:events";
import { existsSync, mkdirSync, readdirSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";

import {
  expectedEntrypointForMode,
  isScenarioMode,
  requiredResourcesForExecution,
  resolveTestRepositoryLayout,
  validateModeAndScope,
  validateScenarioDraftInput,
  workerTypeForMode,
  type ActorRole,
  type ApiTokenRecord,
  type ApiTokenScope,
  type AttemptArtifactRecord,
  type AttemptEvidenceRecord,
  type AttemptEventRecord,
  type AttemptLogEntry,
  type AttemptLogStream,
  type AttemptStageKey,
  type AttemptStageRecord,
  type AttemptStageStatus,
  type AttemptTelemetrySummary,
  type AuthUserRecord,
  type AuthoringClientId,
  type AuthoringSessionActionRecord,
  type AuthoringSessionRecord,
  type CertifiedAttemptResult,
  type EnvironmentRecord,
  type FrozenScenarioPin,
  type GitHubIssueLinkRecord,
  type GpuDeviceTelemetrySummary,
  type HubUserRole,
  type LabRunRecord,
  type LiveFrameRecord,
  type NumericCloseAssertion,
  type PackageBundleRecord,
  type PipelineRunRecord,
  type PipelineStageDefinition,
  type PipelineStageExecutionState,
  type PortalStatusSnapshot,
  type PortalStreamMessage,
  type ReconcileAttemptInput,
  type ReferenceArtifactInput,
  type ReferenceArtifactRecord,
  type ResourceReservationRecord,
  type RunAttemptRecord,
  type RunDedupStatus,
  type RunTriggerSource,
  type ScenarioDetailRecord,
  type ScenarioDraftInput,
  type ScenarioManifestV1,
  type ScenarioMode,
  type ScenarioRecord,
  type ScenarioVersionDiffRecord,
  type ScenarioVersionRecord,
  type ScheduleInput,
  type ScheduleOccurrenceRecord,
  type SuiteRunRecord,
  type ScheduleRecord,
  type TestPipelineInput,
  type TestPipelineRecord,
  type TestSuiteInput,
  type TestSuiteRecord,
  type UiScope,
  type UserSessionRecord,
  type ValidationCacheLookupResult,
  type Verdict,
  type VersionActivationRecord,
  type VersionQualificationRecord,
  type WorkerArtifactUploadRequest,
  type WorkerClaimAssignment,
  type WorkerClaimRequest,
  type WorkerCompleteAttemptRequest,
  type WorkerEventBatchRequest,
  type WorkerHeartbeatRequest,
  type WorkerLiveFrameRequest,
  type WorkerLogBatchRequest,
  type WorkerRegisterInput,
  type WorkerRegistrationRecord,
  type WorkerStageUpdateRequest,
  type WorkerType,
} from "@testlab/contracts";
import {
  evaluateAttemptVerdict,
  evaluateNumericClose,
  evaluateTelemetryCompleteness,
  extractNumericPayloadField,
  profileRequiresGpu,
} from "@testlab/verification";

import { buildScenarioVersionDiff } from "./diff.js";
import {
  ConflictError,
  ForbiddenError,
  LeaseMismatchError,
  NotFoundError,
  ValidationError,
} from "./errors.js";
import { applyMigrations, seedDefaultEnvironments } from "./migrations.js";

export interface TestLabStoreOptions {
  readonly dbPath: string;
  readonly artifactsDir: string;
}

export interface EnqueueRunInput {
  readonly scenario_id: string;
  readonly version_id?: string | null;
  readonly environment_id?: string | null;
  readonly requested_profile?: string | null;
  readonly target_checkout?: string | null;
  readonly target_commit?: string | null;
  readonly target_dirty?: boolean;
  readonly force_rerun?: boolean;
  readonly machine_id?: string | null;
  readonly triggered_by_user_id?: string | null;
  readonly provision_mode?: "reuse_or_build" | "rebuild" | "none" | null;
  readonly trigger_source?: RunTriggerSource;
  readonly requested_by?: string;
  readonly idempotency_key?: string | null;
}

export interface EnqueueRunResult {
  readonly run: LabRunRecord;
  readonly reused: boolean;
  readonly dedup_status: RunDedupStatus;
}

const COMMIT_SHA_RE = /^[0-9a-f]{40}$/i;

export function computeValidationKey(input: {
  readonly commitSha: string | null | undefined;
  readonly targetDirty?: boolean;
  readonly scenarioId: string;
  readonly packageSha256: string;
  readonly requestedProfile: string;
  readonly environmentId?: string | null;
}): string | null {
  if (input.targetDirty) return null;
  const normalizedCommit = typeof input.commitSha === "string" ? input.commitSha.trim().toLowerCase() : "";
  if (!COMMIT_SHA_RE.test(normalizedCommit)) return null;
  const envId = typeof input.environmentId === "string" && input.environmentId.trim() ? input.environmentId.trim() : null;
  return sha256Json({
    v: 1,
    commit_sha: normalizedCommit,
    scenario_id: input.scenarioId.trim(),
    package_sha256: input.packageSha256.trim().toLowerCase(),
    profile: input.requestedProfile.trim(),
    ...(envId ? { environment_id: envId } : {}),
  });
}

export interface CreateScenarioVersionResult {
  readonly scenario: ScenarioDetailRecord;
  readonly version: ScenarioVersionRecord;
  readonly reused: boolean;
}

const VALID_VERDICTS: ReadonlySet<Verdict> = new Set<Verdict>([
  "passed",
  "failed",
  "incomplete",
  "infra_error",
  "timed_out",
  "cancelled",
]);

function parseLeaseTtlSeconds(raw: unknown): number {
  if (raw === undefined) {
    return 120;
  }
  if (typeof raw !== "number" || !Number.isFinite(raw) || raw < 15 || raw > 3600) {
    throw new ValidationError("lease_ttl_s musi być skończoną liczbą sekund z zakresu 15..3600.", [
      {
        field: "lease_ttl_s",
        code: "INVALID_LEASE_TTL",
        message: "lease_ttl_s musi być skończoną liczbą z zakresu 15..3600.",
      },
    ]);
  }
  return raw;
}

function sha256Json(value: unknown): string {
  return createHash("sha256").update(JSON.stringify(value), "utf8").digest("hex");
}

export function computePackageSha256(
  manifestYaml: string,
  extraFiles: Record<string, string> = {},
): string {
  const hash = createHash("sha256");
  hash.update("scenario.yaml\0");
  hash.update(manifestYaml, "utf8");
  for (const key of Object.keys(extraFiles).sort()) {
    hash.update("\0");
    hash.update(key, "utf8");
    hash.update("\0");
    hash.update(extraFiles[key] ?? "", "utf8");
  }
  return hash.digest("hex");
}

const MAX_ARTIFACT_BYTES = 96 * 1024 * 1024;
const SHA256_RE = /^[a-f0-9]{64}$/;

function sanitizeRelativePath(raw: string, fieldName = "relative_path"): string {
  const trimmed = typeof raw === "string" ? raw.trim().replace(/\\/g, "/") : "";
  if (!trimmed || trimmed.includes("\0") || trimmed.startsWith("/")) {
    throw new ValidationError(`Nieprawidłowa ścieżka względna '${raw}'.`, [
      { field: fieldName, code: "INVALID_RELATIVE_PATH", message: "Ścieżka musi być niepustą ścieżką względną." },
    ]);
  }
  const normalized = path.posix.normalize(trimmed);
  if (
    !normalized ||
    normalized === "." ||
    normalized === ".." ||
    normalized.startsWith("../") ||
    normalized.startsWith("/")
  ) {
    throw new ValidationError(`Ścieżka '${raw}' wychodzi poza katalog docelowy.`, [
      { field: fieldName, code: "PATH_TRAVERSAL", message: "Niedozwolony segment '..' w ścieżce." },
    ]);
  }
  return normalized;
}

function buildExtraPackageFiles(
  entrypoint: string,
  entrypointSource?: string | null,
  fixtures?: Record<string, string> | null,
): Record<string, string> {
  const extraFiles: Record<string, string> = {};
  if (typeof entrypointSource === "string" && entrypointSource.trim().length > 0) {
    extraFiles[entrypoint] = entrypointSource;
  }
  if (fixtures && typeof fixtures === "object" && !Array.isArray(fixtures)) {
    for (const [rawKey, rawVal] of Object.entries(fixtures)) {
      if (typeof rawVal !== "string") continue;
      const clean = sanitizeRelativePath(rawKey, "fixtures");
      const targetKey = clean.startsWith("fixtures/") ? clean : `fixtures/${clean}`;
      extraFiles[targetKey] = rawVal;
    }
  }
  return extraFiles;
}

function sha256Buffer(buf: Buffer): string {
  return createHash("sha256").update(buf).digest("hex");
}

function validatePublishedCandidateFiles(
  manifest: ScenarioManifestV1,
  extraFiles: Record<string, string>,
): void {
  const entryContent = extraFiles[manifest.entrypoint];
  if (typeof entryContent !== "string" || entryContent.trim().length === 0) {
    throw new ValidationError(
      `Publikacja kandydata wymaga zawartości pliku wykonawczego '${manifest.entrypoint}'.`,
      [
        {
          field: "entrypoint_source",
          code: "MISSING_ENTRYPOINT_SOURCE",
          message: `Brak źródła pliku '${manifest.entrypoint}' podczas publikacji.`,
        },
      ],
    );
  }
  for (const [idx, inp] of manifest.inputs.entries()) {
    const isFixture = inp.source === "fixture" || inp.path.startsWith("fixtures/");
    if (!isFixture) continue;
    const normPath = inp.path.replace(/\\/g, "/");
    const fileKey = normPath.startsWith("fixtures/") ? normPath : `fixtures/${normPath}`;
    const content = extraFiles[fileKey];
    if (content === undefined) {
      throw new ValidationError(
        `Brak zadeklarowanego pliku wejściowego '${fileKey}' w publikowanym pakiecie.`,
        [
          {
            field: `inputs[${idx}].path`,
            code: "MISSING_FIXTURE_FILE",
            message: `Plik '${fileKey}' nie został dołączony do pakietu.`,
          },
        ],
      );
    }
    const actualSha = sha256Buffer(Buffer.from(content, "utf8"));
    if (actualSha !== inp.sha256.toLowerCase()) {
      throw new ValidationError(
        `Niezgodność skrótu SHA-256 pliku '${fileKey}' (oczekiwano ${inp.sha256}, obliczono ${actualSha}).`,
        [
          {
            field: `inputs[${idx}].sha256`,
            code: "FIXTURE_SHA256_MISMATCH",
            message: `Skrót SHA-256 pliku '${fileKey}' nie odpowiada manifestowi.`,
          },
        ],
      );
    }
  }
}

function nowIso(): string {
  return new Date().toISOString();
}

function addSecondsIso(seconds: number): string {
  return new Date(Date.now() + seconds * 1000).toISOString();
}

export interface StoredLiveFrame {
  readonly meta: LiveFrameRecord;
  readonly buffer: Buffer;
}

const MAX_CACHED_LIVE_FRAMES = 32;
const MAX_LIVE_FRAME_BYTES = 2 * 1024 * 1024;
const VALID_STAGE_STATUSES: ReadonlySet<AttemptStageStatus> = new Set([
  "pending",
  "running",
  "completed",
  "failed",
  "skipped",
  "cancelled",
]);
const VALID_LOG_STREAMS: ReadonlySet<AttemptLogStream> = new Set([
  "build",
  "system",
  "step",
  "stdout",
  "stderr",
  "verify",
]);

export class TestLabStore {
  readonly dbPath: string;
  readonly artifactsDir: string;
  private readonly db: DatabaseSync;
  private readonly streamBus = new EventEmitter();
  private readonly liveFrames = new Map<string, StoredLiveFrame>();
  private liveFrameSeq = 0;

  constructor(options: TestLabStoreOptions) {
    this.dbPath = options.dbPath;
    this.artifactsDir = options.artifactsDir;
    this.streamBus.setMaxListeners(128);

    if (options.dbPath !== ":memory:") {
      mkdirSync(path.dirname(options.dbPath), { recursive: true });
    }
    mkdirSync(path.join(options.artifactsDir, "packages"), { recursive: true });
    mkdirSync(path.join(options.artifactsDir, "attempts"), { recursive: true });
    mkdirSync(path.join(options.artifactsDir, "references"), { recursive: true });

    this.db = new DatabaseSync(options.dbPath);
    applyMigrations(this.db);
    seedDefaultEnvironments(this.db);
  }

  subscribe(listener: (message: PortalStreamMessage) => void): () => void {
    this.streamBus.on("message", listener);
    return () => {
      this.streamBus.off("message", listener);
    };
  }

  private emitStream(
    type: PortalStreamMessage["type"],
    payload: unknown,
    scope?: { lab_run_id?: string; attempt_id?: string },
  ): void {
    const message: PortalStreamMessage = {
      type,
      ...(scope?.lab_run_id ? { lab_run_id: scope.lab_run_id } : {}),
      ...(scope?.attempt_id ? { attempt_id: scope.attempt_id } : {}),
      payload,
      emitted_at: nowIso(),
    };
    this.streamBus.emit("message", message);
  }

  close(): void {
    this.streamBus.removeAllListeners();
    this.liveFrames.clear();
    this.db.close();
  }

  private runInTransaction<T>(fn: () => T): T {
    this.db.exec("BEGIN IMMEDIATE;");
    try {
      const result = fn();
      this.db.exec("COMMIT;");
      return result;
    } catch (error) {
      try {
        this.db.exec("ROLLBACK;");
      } catch {
        // Ignore rollback failure when transaction is already aborted.
      }
      throw error;
    }
  }

  private writePackageSnapshot(
    packageSha256: string,
    manifestYaml: string,
    extraFiles: Record<string, string> = {},
  ): void {
    const packagesRoot = path.join(this.artifactsDir, "packages");
    mkdirSync(packagesRoot, { recursive: true });
    const finalDir = path.join(packagesRoot, packageSha256);
    if (existsSync(path.join(finalDir, "scenario.yaml"))) {
      return;
    }

    const tmpDir = path.join(packagesRoot, `.tmp-${packageSha256.slice(0, 12)}-${randomUUID().slice(0, 8)}`);
    mkdirSync(tmpDir, { recursive: true });
    try {
      writeFileSync(path.join(tmpDir, "scenario.yaml"), manifestYaml, "utf8");
      for (const [relPath, content] of Object.entries(extraFiles)) {
        const safe = sanitizeRelativePath(relPath, "package_file");
        const target = path.resolve(tmpDir, safe);
        if (!target.startsWith(`${path.resolve(tmpDir)}${path.sep}`)) {
          throw new ValidationError(`Nieprawidłowa ścieżka pliku pakietu '${relPath}'.`);
        }
        mkdirSync(path.dirname(target), { recursive: true });
        writeFileSync(target, content, "utf8");
      }
      try {
        renameSync(tmpDir, finalDir);
      } catch (err) {
        if (!existsSync(path.join(finalDir, "scenario.yaml"))) {
          throw err;
        }
        rmSync(tmpDir, { recursive: true, force: true });
      }
    } catch (error) {
      rmSync(tmpDir, { recursive: true, force: true });
      throw error;
    }
  }

  private walkFilesRelative(rootDir: string, currentDir = rootDir): string[] {
    if (!existsSync(currentDir)) return [];
    const results: string[] = [];
    for (const entry of readdirSync(currentDir)) {
      const fullPath = path.join(currentDir, entry);
      const stat = statSync(fullPath);
      if (stat.isDirectory()) {
        results.push(...this.walkFilesRelative(rootDir, fullPath));
      } else if (stat.isFile()) {
        results.push(path.relative(rootDir, fullPath).replace(/\\/g, "/"));
      }
    }
    return results.sort();
  }

  listPackageFiles(packageSha256: string): string[] {
    if (!SHA256_RE.test(packageSha256)) return [];
    const dir = path.join(this.artifactsDir, "packages", packageSha256);
    const files = this.walkFilesRelative(dir);
    return files.length > 0 ? files : ["scenario.yaml"];
  }

  readPackageBundle(packageSha256: string): PackageBundleRecord | null {
    if (!SHA256_RE.test(packageSha256)) return null;
    const dir = path.join(this.artifactsDir, "packages", packageSha256);
    if (!existsSync(dir)) return null;
    const relPaths = this.walkFilesRelative(dir);
    if (relPaths.length === 0) return null;
    const files: Record<string, string> = {};
    for (const rel of relPaths) {
      files[rel] = readFileSync(path.join(dir, rel), "utf8");
    }
    return { package_sha256: packageSha256, files };
  }

  private mapEnvironment(row: Record<string, unknown>): EnvironmentRecord {
    return {
      environment_id: String(row.environment_id),
      name: String(row.name),
      kind: row.kind as EnvironmentRecord["kind"],
      supported_modes: JSON.parse(String(row.supported_modes_json)) as ScenarioMode[],
      capabilities: JSON.parse(String(row.capabilities_json)) as string[],
      target_key: String(row.target_key),
      default_profile: String(row.default_profile),
      target_url: row.target_url === null ? null : String(row.target_url),
      hardware_profile: JSON.parse(
        String(row.hardware_profile_json),
      ) as EnvironmentRecord["hardware_profile"],
      status: row.status as EnvironmentRecord["status"],
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
    };
  }

  private mapVersion(row: Record<string, unknown>): ScenarioVersionRecord {
    const mode = row.mode as ScenarioMode;
    const scenarioId = String(row.scenario_id);
    return {
      version_id: String(row.version_id),
      scenario_id: scenarioId,
      version_number: Number(row.version_number),
      schema_version: "testlab/v1",
      mode,
      ui_scope: row.ui_scope === null ? null : (row.ui_scope as UiScope),
      entrypoint: row.entrypoint as ScenarioVersionRecord["entrypoint"],
      target: String(row.target_key),
      profile: String(row.profile_key),
      timeout_s: Number(row.timeout_s),
      goal: String(row.goal),
      manifest: JSON.parse(String(row.manifest_json)) as ScenarioManifestV1,
      manifest_yaml: String(row.manifest_yaml),
      layout: resolveTestRepositoryLayout(scenarioId, mode),
      source_commit: row.source_commit === null ? null : String(row.source_commit),
      package_sha256: String(row.package_sha256),
      package_files: this.listPackageFiles(String(row.package_sha256)),
      authoring_session_id:
        row.authoring_session_id === null ? null : String(row.authoring_session_id),
      qualification_status:
        row.qualification_status as ScenarioVersionRecord["qualification_status"],
      created_by: String(row.created_by),
      created_at: String(row.created_at),
    };
  }

  private mapScenario(row: Record<string, unknown>): ScenarioRecord {
    const mode = row.mode as ScenarioMode;
    const scenarioId = String(row.scenario_id);
    return {
      scenario_id: scenarioId,
      title: String(row.title),
      goal: String(row.goal),
      author: String(row.author),
      mode,
      ui_scope: row.ui_scope === null ? null : (row.ui_scope as UiScope),
      status: row.status as ScenarioRecord["status"],
      active_version_id: row.active_version_id === null ? null : String(row.active_version_id),
      latest_version_id: String(row.latest_version_id),
      latest_version_number: Number(row.latest_version_number),
      layout: resolveTestRepositoryLayout(scenarioId, mode),
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
    };
  }

  listEnvironments(): EnvironmentRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM environments ORDER BY environment_id ASC")
      .all() as Record<string, unknown>[];
    return rows.map((row) => this.mapEnvironment(row));
  }

  getEnvironment(environmentId: string): EnvironmentRecord | null {
    const row = this.db
      .prepare("SELECT * FROM environments WHERE environment_id = ?")
      .get(environmentId) as Record<string, unknown> | undefined;
    return row ? this.mapEnvironment(row) : null;
  }

  listScenarios(filter: { mode?: string | null; status?: string | null; q?: string | null } = {}): ScenarioRecord[] {
    const clauses: string[] = [];
    const params: (string | number | null)[] = [];

    if (filter.mode) {
      if (!isScenarioMode(filter.mode)) {
        throw new ValidationError("Nieprawidłowy filtr mode.", [
          {
            field: "mode",
            code: "INVALID_MODE",
            message: "Filtr mode musi mieć wartość 'solver_headless' albo 'ui'.",
          },
        ]);
      }
      clauses.push("mode = ?");
      params.push(filter.mode);
    }

    if (filter.status) {
      clauses.push("status = ?");
      params.push(filter.status);
    }

    if (filter.q && filter.q.trim().length > 0) {
      const pattern = `%${filter.q.trim().toLowerCase()}%`;
      clauses.push(
        "(LOWER(scenario_id) LIKE ? OR LOWER(title) LIKE ? OR LOWER(goal) LIKE ?)",
      );
      params.push(pattern, pattern, pattern);
    }

    const where = clauses.length > 0 ? `WHERE ${clauses.join(" AND ")}` : "";
    const rows = this.db
      .prepare(`SELECT * FROM scenarios ${where} ORDER BY updated_at DESC, scenario_id ASC`)
      .all(...params) as Record<string, unknown>[];
    return rows.map((r) => this.mapScenario(r));
  }

  getScenario(scenarioId: string): ScenarioDetailRecord | null {
    const scenarioRow = this.db
      .prepare("SELECT * FROM scenarios WHERE scenario_id = ?")
      .get(scenarioId) as Record<string, unknown> | undefined;
    if (!scenarioRow) return null;

    const versionRows = this.db
      .prepare(
        "SELECT * FROM scenario_versions WHERE scenario_id = ? ORDER BY version_number DESC",
      )
      .all(scenarioId) as Record<string, unknown>[];
    const versions = versionRows.map((row) => this.mapVersion(row));
    const latest = versions[0];
    if (!latest) return null;

    return {
      ...this.mapScenario(scenarioRow),
      latest_version: latest,
      versions,
    };
  }

  getVersion(versionId: string): ScenarioVersionRecord | null {
    const row = this.db
      .prepare("SELECT * FROM scenario_versions WHERE version_id = ?")
      .get(versionId) as Record<string, unknown> | undefined;
    return row ? this.mapVersion(row) : null;
  }

  deleteScenario(scenarioId: string): { deleted: boolean; scenario_id: string; removed_runs: number } {
    const existing = this.db
      .prepare("SELECT scenario_id FROM scenarios WHERE scenario_id = ?")
      .get(scenarioId) as { scenario_id: string } | undefined;
    if (!existing) {
      throw new NotFoundError(`Scenariusz '${scenarioId}' nie istnieje.`);
    }

    const activeAttempt = this.db
      .prepare(
        `SELECT attempt_id, status FROM run_attempts
          WHERE scenario_id = ? AND status IN ('queued', 'claimed', 'running', 'reconciling')
          LIMIT 1`,
      )
      .get(scenarioId) as { attempt_id: string; status: string } | undefined;
    if (activeAttempt) {
      throw new ConflictError(
        `Nie można usunąć scenariusza '${scenarioId}', ponieważ próba '${activeAttempt.attempt_id}' jest aktywna (${activeAttempt.status}). Anuluj uruchomienie przed usunięciem.`,
        "SCENARIO_HAS_ACTIVE_RUNS",
      );
    }

    const attemptRows = this.db
      .prepare("SELECT attempt_id FROM run_attempts WHERE scenario_id = ?")
      .all(scenarioId) as Array<{ attempt_id: string }>;
    const runCountRow = this.db
      .prepare("SELECT COUNT(*) AS cnt FROM lab_runs WHERE scenario_id = ?")
      .get(scenarioId) as { cnt: number };

    this.runInTransaction(() => {
      this.db.prepare("DELETE FROM version_activations WHERE scenario_id = ?").run(scenarioId);
      this.db.prepare("DELETE FROM version_qualifications WHERE scenario_id = ?").run(scenarioId);
      this.db.prepare("DELETE FROM authoring_sessions WHERE scenario_id = ?").run(scenarioId);
      this.db.prepare("DELETE FROM run_attempts WHERE scenario_id = ?").run(scenarioId);
      this.db.prepare("DELETE FROM lab_runs WHERE scenario_id = ?").run(scenarioId);
      this.db
        .prepare("DELETE FROM schedules WHERE target_kind = 'scenario' AND target_id = ?")
        .run(scenarioId);
      this.db.prepare("DELETE FROM scenarios WHERE scenario_id = ?").run(scenarioId);
    });

    for (const row of attemptRows) {
      this.liveFrames.delete(row.attempt_id);
      const attemptDir = path.join(this.artifactsDir, "attempts", row.attempt_id);
      try {
        rmSync(attemptDir, { recursive: true, force: true });
      } catch {
        // Best-effort cleanup of attempt artifacts.
      }
    }

    return {
      deleted: true,
      scenario_id: scenarioId,
      removed_runs: Number(runCountRow?.cnt ?? 0),
    };
  }

  createScenarioDraft(
    input: ScenarioDraftInput,
    idempotencyKey?: string | null,
  ): ScenarioDetailRecord {
    const validation = validateScenarioDraftInput(input);
    if (!validation.ok || !validation.manifest || !validation.manifest_yaml) {
      throw new ValidationError("Walidacja szkicu scenariusza nie powiodła się.", validation.errors);
    }

    const manifest = validation.manifest;
    const manifestYaml = validation.manifest_yaml;
    const extraFiles = buildExtraPackageFiles(
      manifest.entrypoint,
      input.entrypoint_source,
      input.fixtures,
    );
    const isCandidatePublish = input.publish_candidate === true;
    if (isCandidatePublish) {
      validatePublishedCandidateFiles(manifest, extraFiles);
    }
    const packageSha256 = computePackageSha256(manifestYaml, extraFiles);
    const author =
      typeof input.author === "string" && input.author.trim().length > 0
        ? input.author.trim()
        : "operator";
    const key = idempotencyKey && idempotencyKey.trim().length > 0 ? idempotencyKey.trim() : null;
    const sourceCommit =
      typeof input.source_commit === "string" && input.source_commit.trim().length > 0
        ? input.source_commit.trim()
        : null;
    const authoringSessionId =
      typeof input.authoring_session_id === "string" && input.authoring_session_id.trim().length > 0
        ? input.authoring_session_id.trim()
        : null;
    const clientId = input.client_id ?? null;
    const payloadHash = sha256Json({
      manifest,
      author,
      extraFiles,
      isCandidatePublish,
      source_commit: sourceCommit,
      authoring_session_id: authoringSessionId,
      client_id: clientId,
    });
    const initialQualStatus = isCandidatePublish ? "pending_verification" : "draft";
    const initialScenarioStatus = isCandidatePublish ? "pending_verification" : "draft";

    // Write content-addressed package atomically BEFORE committing SQLite transaction.
    this.writePackageSnapshot(packageSha256, manifestYaml, extraFiles);

    const createdId = this.runInTransaction(() => {
      if (key) {
        const existingByKey = this.db
          .prepare("SELECT scenario_id, request_payload_hash FROM scenario_versions WHERE idempotency_key = ?")
          .get(key) as { scenario_id: string; request_payload_hash: string | null } | undefined;
        if (existingByKey) {
          if (existingByKey.request_payload_hash !== payloadHash) {
            throw new ConflictError(
              "Klucz idempotencji został już użyty dla innej treści scenariusza.",
              "IDEMPOTENCY_CONFLICT",
            );
          }
          return existingByKey.scenario_id;
        }
      }

      const existing = this.db
        .prepare("SELECT scenario_id FROM scenarios WHERE scenario_id = ?")
        .get(manifest.scenario_id) as { scenario_id: string } | undefined;
      if (existing) {
        throw new ConflictError(
          `Scenariusz o identyfikatorze '${manifest.scenario_id}' już istnieje.`,
          "SCENARIO_ALREADY_EXISTS",
        );
      }

      const now = nowIso();
      const versionId = `${manifest.scenario_id}@v1`;

      this.db
        .prepare(
          `INSERT INTO scenarios (
            scenario_id, title, goal, author, mode, ui_scope, status,
            active_version_id, latest_version_id, latest_version_number,
            created_at, updated_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, NULL, ?, 1, ?, ?)`,
        )
        .run(
          manifest.scenario_id,
          manifest.title,
          manifest.goal ?? "",
          author,
          manifest.mode,
          manifest.mode === "ui" ? (manifest.ui_scope ?? null) : null,
          initialScenarioStatus,
          versionId,
          now,
          now,
        );

      this.db
        .prepare(
          `INSERT INTO scenario_versions (
            version_id, scenario_id, version_number, schema_version,
            mode, ui_scope, entrypoint, target_key, profile_key, timeout_s,
            goal, manifest_yaml, manifest_json, inputs_json, steps_json,
            assertions_json, source_commit, package_sha256, authoring_session_id,
            qualification_status, idempotency_key, request_payload_hash,
            created_by, created_at
          ) VALUES (?, ?, 1, 'testlab/v1', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
        )
        .run(
          versionId,
          manifest.scenario_id,
          manifest.mode,
          manifest.mode === "ui" ? (manifest.ui_scope ?? null) : null,
          manifest.entrypoint,
          manifest.target,
          manifest.profile,
          manifest.timeout_s,
          manifest.goal ?? "",
          manifestYaml,
          JSON.stringify(manifest),
          JSON.stringify(manifest.inputs),
          JSON.stringify(manifest.steps),
          JSON.stringify(manifest.assertions),
          sourceCommit,
          packageSha256,
          authoringSessionId,
          initialQualStatus,
          key,
          payloadHash,
          author,
          now,
        );

      return manifest.scenario_id;
    });

    const detail = this.getScenario(createdId);
    if (!detail) {
      throw new Error("Failed to read newly created scenario.");
    }
    return detail;
  }

  createScenarioVersion(
    scenarioId: string,
    input: Omit<ScenarioDraftInput, "scenario_id"> & { scenario_id?: string },
    idempotencyKey?: string | null,
  ): CreateScenarioVersionResult {
    const existingScenario = this.getScenario(scenarioId);
    if (!existingScenario) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${scenarioId}'.`);
    }

    const modeCandidate = input.mode ?? existingScenario.mode;
    const modeCheck = validateModeAndScope(modeCandidate, input.ui_scope);
    if (!modeCheck.ok) {
      throw new ValidationError("Nieprawidłowa kombinacja trybu i zakresu.", modeCheck.errors);
    }
    if (modeCheck.mode !== existingScenario.mode) {
      throw new ValidationError("Zmiana głównego trybu istniejącego scenariusza nie jest dozwolona.", [
        {
          field: "mode",
          code: "MODE_IMMUTABLE",
          message: `Scenariusz '${scenarioId}' należy do trybu '${existingScenario.mode}'.`,
        },
      ]);
    }

    const validation = validateScenarioDraftInput({
      ...input,
      scenario_id: scenarioId,
      mode: modeCheck.mode,
      ui_scope: modeCheck.ui_scope ?? undefined,
    });
    if (!validation.ok || !validation.manifest || !validation.manifest_yaml) {
      throw new ValidationError("Walidacja nowej wersji scenariusza nie powiodła się.", validation.errors);
    }

    const manifest = validation.manifest;
    const manifestYaml = validation.manifest_yaml;
    const extraFiles = buildExtraPackageFiles(
      manifest.entrypoint,
      input.entrypoint_source,
      input.fixtures,
    );
    const isCandidatePublish = input.publish_candidate === true;
    if (isCandidatePublish) {
      validatePublishedCandidateFiles(manifest, extraFiles);
    }
    const packageSha256 = computePackageSha256(manifestYaml, extraFiles);
    const author =
      typeof input.author === "string" && input.author.trim().length > 0
        ? input.author.trim()
        : existingScenario.author;
    const key = idempotencyKey && idempotencyKey.trim().length > 0 ? idempotencyKey.trim() : null;
    const sourceCommit =
      typeof input.source_commit === "string" && input.source_commit.trim().length > 0
        ? input.source_commit.trim()
        : null;
    const authoringSessionId =
      typeof input.authoring_session_id === "string" && input.authoring_session_id.trim().length > 0
        ? input.authoring_session_id.trim()
        : null;
    const clientId = input.client_id ?? null;
    const payloadHash = sha256Json({
      scenarioId,
      manifest,
      author,
      extraFiles,
      isCandidatePublish,
      source_commit: sourceCommit,
      authoring_session_id: authoringSessionId,
      client_id: clientId,
    });
    const nextQualStatus = isCandidatePublish ? "pending_verification" : "draft";

    // Write content-addressed package atomically BEFORE committing SQLite transaction.
    this.writePackageSnapshot(packageSha256, manifestYaml, extraFiles);

    const outcome = this.runInTransaction(() => {
      if (key) {
        const existingByKey = this.db
          .prepare(
            "SELECT version_id, scenario_id, request_payload_hash FROM scenario_versions WHERE idempotency_key = ?",
          )
          .get(key) as
          | { version_id: string; scenario_id: string; request_payload_hash: string | null }
          | undefined;
        if (existingByKey) {
          if (
            existingByKey.scenario_id !== scenarioId ||
            existingByKey.request_payload_hash !== payloadHash
          ) {
            throw new ConflictError(
              "Klucz idempotencji został już użyty dla innej treści wersji.",
              "IDEMPOTENCY_CONFLICT",
            );
          }
          return { versionId: existingByKey.version_id, reused: true };
        }
      }

      const row = this.db
        .prepare("SELECT latest_version_number FROM scenarios WHERE scenario_id = ?")
        .get(scenarioId) as { latest_version_number: number } | undefined;
      if (!row) {
        throw new NotFoundError(`Nie znaleziono scenariusza '${scenarioId}'.`);
      }

      const nextNumber = Number(row.latest_version_number) + 1;
      const versionId = `${scenarioId}@v${nextNumber}`;
      const now = nowIso();

      this.db
        .prepare(
          `INSERT INTO scenario_versions (
            version_id, scenario_id, version_number, schema_version,
            mode, ui_scope, entrypoint, target_key, profile_key, timeout_s,
            goal, manifest_yaml, manifest_json, inputs_json, steps_json,
            assertions_json, source_commit, package_sha256, authoring_session_id,
            qualification_status, idempotency_key, request_payload_hash,
            created_by, created_at
          ) VALUES (?, ?, ?, 'testlab/v1', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
        )
        .run(
          versionId,
          scenarioId,
          nextNumber,
          manifest.mode,
          manifest.mode === "ui" ? (manifest.ui_scope ?? null) : null,
          manifest.entrypoint,
          manifest.target,
          manifest.profile,
          manifest.timeout_s,
          manifest.goal ?? "",
          manifestYaml,
          JSON.stringify(manifest),
          JSON.stringify(manifest.inputs),
          JSON.stringify(manifest.steps),
          JSON.stringify(manifest.assertions),
          sourceCommit,
          packageSha256,
          authoringSessionId,
          nextQualStatus,
          key,
          payloadHash,
          author,
          now,
        );

      const nextScenarioStatus =
        existingScenario.status === "active"
          ? "active"
          : isCandidatePublish
            ? "pending_verification"
            : existingScenario.status;

      this.db
        .prepare(
          `UPDATE scenarios
             SET title = ?, goal = ?, ui_scope = ?, status = ?, latest_version_id = ?,
                 latest_version_number = ?, updated_at = ?
           WHERE scenario_id = ?`,
        )
        .run(
          manifest.title,
          manifest.goal ?? "",
          manifest.mode === "ui" ? (manifest.ui_scope ?? null) : null,
          nextScenarioStatus,
          versionId,
          nextNumber,
          now,
          scenarioId,
        );

      return { versionId, reused: false };
    });

    const updated = this.getScenario(scenarioId);
    const version = this.getVersion(outcome.versionId);
    if (!updated || !version) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${scenarioId}'.`);
    }
    return {
      scenario: updated,
      version,
      reused: outcome.reused,
    };
  }

  private mapReference(row: Record<string, unknown>): ReferenceArtifactRecord {
    return {
      reference_id: String(row.reference_id),
      sha256: String(row.sha256),
      name: String(row.name),
      unit: String(row.unit),
      source_description: String(row.source_description),
      approved_by: String(row.approved_by),
      approved_at: String(row.approved_at),
      storage_path: String(row.storage_path),
      metadata: JSON.parse(String(row.metadata_json)) as Record<string, unknown>,
    };
  }

  registerReferenceArtifact(input: ReferenceArtifactInput): ReferenceArtifactRecord {
    const name = typeof input.name === "string" ? input.name.trim() : "";
    const unit = typeof input.unit === "string" ? input.unit.trim() : "";
    const sourceDescription =
      typeof input.source_description === "string" ? input.source_description.trim() : "";
    const approvedBy = typeof input.approved_by === "string" ? input.approved_by.trim() : "";

    if (!name || !unit || !sourceDescription || !approvedBy) {
      throw new ValidationError(
        "Wzorzec wymaga pól: name, unit, source_description oraz approved_by.",
      );
    }
    if (!input.data || typeof input.data !== "object" || Array.isArray(input.data)) {
      throw new ValidationError("Pole data wzorca musi być obiektem JSON z wartościami liczbowymi.");
    }

    const canonicalObj = {
      unit,
      ...input.data,
    };
    const serialized = Buffer.from(JSON.stringify(canonicalObj, null, 2), "utf8");
    const sha256 = sha256Buffer(serialized);
    const relativeStoragePath = `references/${sha256}.json`;
    const fullPath = path.join(this.artifactsDir, relativeStoragePath);
    mkdirSync(path.dirname(fullPath), { recursive: true });
    writeFileSync(fullPath, serialized);

    const refId = this.runInTransaction(() => {
      const existing = this.db
        .prepare("SELECT reference_id FROM reference_artifacts WHERE sha256 = ?")
        .get(sha256) as { reference_id: string } | undefined;
      if (existing) {
        return existing.reference_id;
      }
      const now = nowIso();
      const referenceId = `ref_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
      this.db
        .prepare(
          `INSERT INTO reference_artifacts (
            reference_id, sha256, name, unit, source_description,
            approved_by, approved_at, storage_path, metadata_json, created_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
        )
        .run(
          referenceId,
          sha256,
          name,
          unit,
          sourceDescription,
          approvedBy,
          now,
          relativeStoragePath,
          JSON.stringify(input.metadata ?? {}),
          now,
        );
      return referenceId;
    });

    const found = this.getReferenceArtifact(refId);
    if (!found) {
      throw new Error("Failed to read registered reference artifact.");
    }
    return found;
  }

  listReferenceArtifacts(): ReferenceArtifactRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM reference_artifacts ORDER BY created_at DESC")
      .all() as Record<string, unknown>[];
    return rows.map((row) => this.mapReference(row));
  }

  getReferenceArtifact(idOrSha256: string): ReferenceArtifactRecord | null {
    const row = this.db
      .prepare("SELECT * FROM reference_artifacts WHERE reference_id = ? OR sha256 = ?")
      .get(idOrSha256, idOrSha256.toLowerCase()) as Record<string, unknown> | undefined;
    return row ? this.mapReference(row) : null;
  }

  private mapAttemptArtifact(row: Record<string, unknown>): AttemptArtifactRecord {
    return {
      artifact_id: String(row.artifact_id),
      attempt_id: String(row.attempt_id),
      relative_path: String(row.relative_path),
      content_type: String(row.content_type),
      size_bytes: Number(row.size_bytes),
      sha256: String(row.sha256),
      producer: row.producer as AttemptArtifactRecord["producer"],
      created_at: String(row.created_at),
    };
  }

  private writeAttemptArtifactInternal(params: {
    attemptId: string;
    relativePath: string;
    contentType: string;
    content: Buffer;
    producer: "worker" | "observer" | "portal";
  }): AttemptArtifactRecord {
    const safeRel = sanitizeRelativePath(params.relativePath, "relative_path");
    const attemptDir = path.resolve(this.artifactsDir, "attempts", params.attemptId);
    const targetPath = path.resolve(attemptDir, safeRel);
    if (!targetPath.startsWith(`${attemptDir}${path.sep}`)) {
      throw new ValidationError("Ścieżka artefaktu wychodzi poza katalog próby.");
    }
    mkdirSync(path.dirname(targetPath), { recursive: true });
    writeFileSync(targetPath, params.content);

    const sha256 = sha256Buffer(params.content);
    const now = nowIso();
    const existing = this.db
      .prepare("SELECT artifact_id FROM attempt_artifacts WHERE attempt_id = ? AND relative_path = ?")
      .get(params.attemptId, safeRel) as { artifact_id: string } | undefined;

    const artifactId = existing?.artifact_id ?? `art_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
    if (existing) {
      this.db
        .prepare(
          `UPDATE attempt_artifacts
              SET content_type = ?, size_bytes = ?, sha256 = ?, producer = ?, created_at = ?
            WHERE artifact_id = ?`,
        )
        .run(params.contentType, params.content.length, sha256, params.producer, now, artifactId);
    } else {
      this.db
        .prepare(
          `INSERT INTO attempt_artifacts (
            artifact_id, attempt_id, relative_path, content_type,
            size_bytes, sha256, producer, created_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
        )
        .run(
          artifactId,
          params.attemptId,
          safeRel,
          params.contentType,
          params.content.length,
          sha256,
          params.producer,
          now,
        );
    }

    return {
      artifact_id: artifactId,
      attempt_id: params.attemptId,
      relative_path: safeRel,
      content_type: params.contentType,
      size_bytes: params.content.length,
      sha256,
      producer: params.producer,
      created_at: now,
    };
  }

  uploadAttemptArtifact(
    attemptId: string,
    req: WorkerArtifactUploadRequest,
  ): AttemptArtifactRecord {
    if (typeof req.content_base64 !== "string") {
      throw new ValidationError("Pole content_base64 jest wymagane.");
    }
    const content = Buffer.from(req.content_base64, "base64");
    if (content.length > MAX_ARTIFACT_BYTES) {
      throw new ValidationError(
        `Rozmiar artefaktu przekracza limit ${Math.round(MAX_ARTIFACT_BYTES / (1024 * 1024))} MiB.`,
      );
    }
    const safeRel = sanitizeRelativePath(req.relative_path, "relative_path");
    const rawContentType =
      typeof req.content_type === "string" && req.content_type.trim().length > 0
        ? req.content_type.trim()
        : "application/octet-stream";
    if (/[\r\n]/.test(rawContentType)) {
      throw new ValidationError("Pole content_type nie może zawierać znaków nowej linii.");
    }
    const contentType = rawContentType;
    const producer: "worker" | "observer" = req.producer === "observer" ? "observer" : "worker";

    this.reconcileExpiredLeases();
    return this.runInTransaction(() => {
      const now = nowIso();
      this.assertValidLease(attemptId, req.worker_id, req.lease_token, req.lease_generation, now);
      return this.writeAttemptArtifactInternal({
        attemptId,
        relativePath: safeRel,
        contentType,
        content,
        producer,
      });
    });
  }

  listAttemptArtifacts(attemptId: string): AttemptArtifactRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM attempt_artifacts WHERE attempt_id = ? ORDER BY created_at ASC, relative_path ASC")
      .all(attemptId) as Record<string, unknown>[];
    return rows.map((row) => this.mapAttemptArtifact(row));
  }

  readAttemptArtifactFile(
    attemptId: string,
    relativePath: string,
  ): { record: AttemptArtifactRecord; content: Buffer } | null {
    const safeRel = sanitizeRelativePath(relativePath, "relative_path");
    const row = this.db
      .prepare("SELECT * FROM attempt_artifacts WHERE attempt_id = ? AND relative_path = ?")
      .get(attemptId, safeRel) as Record<string, unknown> | undefined;
    if (!row) return null;
    const record = this.mapAttemptArtifact(row);
    const attemptDir = path.resolve(this.artifactsDir, "attempts", attemptId);
    const fullPath = path.resolve(attemptDir, record.relative_path);
    if (!fullPath.startsWith(`${attemptDir}${path.sep}`) || !existsSync(fullPath)) {
      return null;
    }
    return { record, content: readFileSync(fullPath) };
  }

  getAttemptResult(attemptId: string): CertifiedAttemptResult | null {
    const row = this.db
      .prepare("SELECT result_json FROM run_attempts WHERE attempt_id = ?")
      .get(attemptId) as { result_json: string | null } | undefined;
    if (!row || !row.result_json) return null;
    return JSON.parse(row.result_json) as CertifiedAttemptResult;
  }

  private appendEventInternal(params: {
    lab_run_id: string;
    attempt_id: string | null;
    level: "info" | "warn" | "error";
    source: "portal" | "worker" | "verifier";
    event_type: string;
    message: string;
    payload?: Record<string, unknown>;
  }): AttemptEventRecord {
    const seqRow = this.db
      .prepare("SELECT COALESCE(MAX(seq), 0) as max_seq FROM attempt_events WHERE lab_run_id = ?")
      .get(params.lab_run_id) as { max_seq: number };
    const seq = Number(seqRow.max_seq) + 1;
    const event_id = `evt_${randomUUID().slice(0, 12)}`;
    const created_at = nowIso();
    const payload = params.payload ?? {};

    this.db
      .prepare(
        `INSERT INTO attempt_events (
          event_id, lab_run_id, attempt_id, seq, level, source,
          event_type, message, payload_json, created_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      )
      .run(
        event_id,
        params.lab_run_id,
        params.attempt_id,
        seq,
        params.level,
        params.source,
        params.event_type,
        params.message,
        JSON.stringify(payload),
        created_at,
      );

    return {
      event_id,
      lab_run_id: params.lab_run_id,
      attempt_id: params.attempt_id,
      seq,
      level: params.level,
      source: params.source,
      event_type: params.event_type,
      message: params.message,
      payload,
      created_at,
    };
  }

  private hydrateAttemptsForRun(
    labRunId: string,
    cancelRequestedAt: string | null,
  ): RunAttemptRecord[] {
    const attemptRows = this.db
      .prepare("SELECT * FROM run_attempts WHERE lab_run_id = ? ORDER BY attempt_number ASC")
      .all(labRunId) as Record<string, unknown>[];

    return attemptRows.map((row) => {
      const attemptId = String(row.attempt_id);
      const reservationRows = this.db
        .prepare("SELECT * FROM resource_reservations WHERE attempt_id = ? ORDER BY acquired_at ASC")
        .all(attemptId) as Record<string, unknown>[];
      const evidenceRows = this.db
        .prepare("SELECT * FROM attempt_evidence WHERE attempt_id = ? ORDER BY observed_at ASC")
        .all(attemptId) as Record<string, unknown>[];
      const telemetryRow = this.db
        .prepare("SELECT * FROM attempt_telemetry_summary WHERE attempt_id = ?")
        .get(attemptId) as Record<string, unknown> | undefined;
      const artifactRows = this.db
        .prepare(
          "SELECT * FROM attempt_artifacts WHERE attempt_id = ? ORDER BY created_at ASC, relative_path ASC",
        )
        .all(attemptId) as Record<string, unknown>[];
      const stageRows = this.db
        .prepare(
          "SELECT * FROM attempt_stages WHERE attempt_id = ? ORDER BY position ASC, stage_id ASC",
        )
        .all(attemptId) as Record<string, unknown>[];
      const stages: AttemptStageRecord[] = stageRows.map((s) => this.mapAttemptStage(s));
      const artifacts = artifactRows.map((a) => this.mapAttemptArtifact(a));
      const parsedResult =
        typeof row.result_json === "string" && row.result_json.length > 0
          ? (JSON.parse(row.result_json) as CertifiedAttemptResult)
          : null;

      const reservations: ResourceReservationRecord[] = reservationRows.map((r) => ({
        reservation_id: String(r.reservation_id),
        attempt_id: String(r.attempt_id),
        environment_id: String(r.environment_id),
        resource_kind: r.resource_kind as ResourceReservationRecord["resource_kind"],
        lease_generation: Number(r.lease_generation),
        holder_worker_id: String(r.holder_worker_id),
        status: r.status as ResourceReservationRecord["status"],
        acquired_at: String(r.acquired_at),
        expires_at: String(r.expires_at),
        released_at: r.released_at === null ? null : String(r.released_at),
      }));

      const evidence: AttemptEvidenceRecord[] = evidenceRows.map((e) => ({
        evidence_id: String(e.evidence_id),
        attempt_id: String(e.attempt_id),
        assertion_id: String(e.assertion_id),
        producer_id: String(e.producer_id),
        target_execution_id:
          e.target_execution_id === null ? null : String(e.target_execution_id),
        kind: e.kind as AttemptEvidenceRecord["kind"],
        artifact_path: e.artifact_path === null ? null : String(e.artifact_path),
        artifact_sha256: e.artifact_sha256 === null ? null : String(e.artifact_sha256),
        reference_id: e.reference_id === null ? null : String(e.reference_id),
        expected: e.expected_json ? JSON.parse(String(e.expected_json)) : null,
        observed: e.observed_json ? JSON.parse(String(e.observed_json)) : null,
        deviation: e.deviation_json ? JSON.parse(String(e.deviation_json)) : null,
        passed: Number(e.passed) === 1,
        observed_at: String(e.observed_at),
      }));

      const telemetry: AttemptTelemetrySummary | null = telemetryRow
        ? {
            attempt_id: String(telemetryRow.attempt_id),
            target_execution_id:
              telemetryRow.target_execution_id === null
                ? null
                : String(telemetryRow.target_execution_id),
            requested_profile: String(telemetryRow.requested_profile),
            resolved_profile:
              telemetryRow.resolved_profile === null
                ? null
                : String(telemetryRow.resolved_profile),
            telemetry_profile_version: String(telemetryRow.telemetry_profile_version),
            telemetry_complete: Number(telemetryRow.telemetry_complete) === 1,
            missing_required_metrics: JSON.parse(
              String(telemetryRow.missing_required_metrics_json),
            ) as string[],
            cpu_time_s: telemetryRow.cpu_time_s === null ? null : Number(telemetryRow.cpu_time_s),
            cpu_avg_pct: telemetryRow.cpu_avg_pct === null ? null : Number(telemetryRow.cpu_avg_pct),
            cpu_peak_pct:
              telemetryRow.cpu_peak_pct === null ? null : Number(telemetryRow.cpu_peak_pct),
            ram_peak_bytes:
              telemetryRow.ram_peak_bytes === null ? null : Number(telemetryRow.ram_peak_bytes),
            gpu_device_id:
              telemetryRow.gpu_device_id === null ? null : String(telemetryRow.gpu_device_id),
            gpu_driver_version:
              telemetryRow.gpu_driver_version === null
                ? null
                : String(telemetryRow.gpu_driver_version),
            gpu_avg_util_pct:
              telemetryRow.gpu_avg_util_pct === null
                ? null
                : Number(telemetryRow.gpu_avg_util_pct),
            gpu_peak_util_pct:
              telemetryRow.gpu_peak_util_pct === null
                ? null
                : Number(telemetryRow.gpu_peak_util_pct),
            vram_peak_bytes:
              telemetryRow.vram_peak_bytes === null ? null : Number(telemetryRow.vram_peak_bytes),
            gpu_devices: telemetryRow.gpu_devices_json
              ? (JSON.parse(String(telemetryRow.gpu_devices_json)) as GpuDeviceTelemetrySummary[])
              : [],
            telemetry_jsonl_path:
              telemetryRow.telemetry_jsonl_path === null
                ? null
                : String(telemetryRow.telemetry_jsonl_path),
            telemetry_jsonl_sha256:
              telemetryRow.telemetry_jsonl_sha256 === null
                ? null
                : String(telemetryRow.telemetry_jsonl_sha256),
            recorded_at: String(telemetryRow.recorded_at),
          }
        : null;

      return {
        attempt_id: attemptId,
        lab_run_id: String(row.lab_run_id),
        attempt_number: Number(row.attempt_number),
        scenario_id: String(row.scenario_id),
        version_id: String(row.version_id),
        mode: row.mode as ScenarioMode,
        ui_scope: row.ui_scope === null ? null : (row.ui_scope as UiScope),
        environment_id: String(row.environment_id),
        requested_profile: String(row.requested_profile),
        resolved_profile: row.resolved_profile === null ? null : String(row.resolved_profile),
        target_checkout:
          row.target_checkout === null || row.target_checkout === undefined
            ? null
            : String(row.target_checkout),
        target_commit:
          row.target_commit === null || row.target_commit === undefined
            ? null
            : String(row.target_commit),
        requested_commit_sha:
          row.requested_commit_sha === null || row.requested_commit_sha === undefined
            ? null
            : String(row.requested_commit_sha),
        executed_commit_sha:
          row.executed_commit_sha === null || row.executed_commit_sha === undefined
            ? null
            : String(row.executed_commit_sha),
        commit_mismatch: Boolean(Number(row.commit_mismatch ?? 0)),
        target_dirty: Boolean(row.target_dirty),
        provision_mode:
          row.provision_mode === null || row.provision_mode === undefined
            ? null
            : (String(row.provision_mode) as RunAttemptRecord["provision_mode"]),
        target_software_version:
          row.target_software_version === null ? null : String(row.target_software_version),
        target_execution_id:
          row.target_execution_id === null ? null : String(row.target_execution_id),
        status: row.status as RunAttemptRecord["status"],
        verdict: row.verdict === null ? null : (row.verdict as RunAttemptRecord["verdict"]),
        wait_reason: row.wait_reason === null ? null : String(row.wait_reason),
        claimed_by_worker_id:
          row.claimed_by_worker_id === null ? null : String(row.claimed_by_worker_id),
        lease_generation: Number(row.lease_generation),
        lease_expires_at: row.lease_expires_at === null ? null : String(row.lease_expires_at),
        cancel_requested: cancelRequestedAt !== null,
        cancel_requested_at: cancelRequestedAt,
        queued_at: String(row.queued_at),
        started_at: row.started_at === null ? null : String(row.started_at),
        finished_at: row.finished_at === null ? null : String(row.finished_at),
        solver_duration_ms:
          row.solver_duration_ms === null ? null : Number(row.solver_duration_ms),
        stages,
        reservations,
        evidence,
        telemetry,
        artifacts,
        result: parsedResult,
      };
    });
  }

  private mapAttemptStage(row: Record<string, unknown>): AttemptStageRecord {
    return {
      stage_id: String(row.stage_id),
      attempt_id: String(row.attempt_id),
      stage_key: String(row.stage_key) as AttemptStageKey,
      title: String(row.title),
      position: Number(row.position),
      status: String(row.status) as AttemptStageStatus,
      summary: row.summary === null || row.summary === undefined ? null : String(row.summary),
      started_at: row.started_at === null || row.started_at === undefined ? null : String(row.started_at),
      finished_at: row.finished_at === null || row.finished_at === undefined ? null : String(row.finished_at),
      duration_ms:
        row.duration_ms === null || row.duration_ms === undefined ? null : Number(row.duration_ms),
      updated_at: String(row.updated_at),
    };
  }

  private mapRun(row: Record<string, unknown>): LabRunRecord {
    const labRunId = String(row.lab_run_id);
    const cancelRequestedAt =
      row.cancel_requested_at === null ? null : String(row.cancel_requested_at);
    return {
      lab_run_id: labRunId,
      trigger_source: row.trigger_source as RunTriggerSource,
      scenario_id: String(row.scenario_id),
      version_id: String(row.version_id),
      mode: row.mode as ScenarioMode,
      ui_scope: row.ui_scope === null ? null : (row.ui_scope as UiScope),
      environment_id: String(row.environment_id),
      requested_profile: String(row.requested_profile),
      target_checkout:
        row.target_checkout === null || row.target_checkout === undefined
          ? null
          : String(row.target_checkout),
      target_commit:
        row.target_commit === null || row.target_commit === undefined
          ? null
          : String(row.target_commit),
      requested_commit_sha:
        row.requested_commit_sha === null || row.requested_commit_sha === undefined
          ? null
          : String(row.requested_commit_sha),
      executed_commit_sha:
        row.executed_commit_sha === null || row.executed_commit_sha === undefined
          ? null
          : String(row.executed_commit_sha),
      commit_mismatch: Boolean(Number(row.commit_mismatch ?? 0)),
      target_dirty: Boolean(Number(row.target_dirty ?? 0)),
      validation_key:
        row.validation_key === null || row.validation_key === undefined
          ? null
          : String(row.validation_key),
      machine_id:
        row.machine_id === null || row.machine_id === undefined
          ? null
          : String(row.machine_id),
      triggered_by_user_id:
        row.triggered_by_user_id === null || row.triggered_by_user_id === undefined
          ? null
          : String(row.triggered_by_user_id),
      github_issue_number:
        row.github_issue_number === null || row.github_issue_number === undefined
          ? null
          : Number(row.github_issue_number),
      github_issue_url:
        row.github_issue_url === null || row.github_issue_url === undefined
          ? null
          : String(row.github_issue_url),
      provision_mode:
        row.provision_mode === null || row.provision_mode === undefined
          ? null
          : (String(row.provision_mode) as LabRunRecord["provision_mode"]),
      status: row.status as LabRunRecord["status"],
      verdict: row.verdict === null ? null : (row.verdict as LabRunRecord["verdict"]),
      idempotency_key: row.idempotency_key === null ? null : String(row.idempotency_key),
      requested_by: String(row.requested_by),
      cancel_requested_at: cancelRequestedAt,
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
      attempts: this.hydrateAttemptsForRun(labRunId, cancelRequestedAt),
    };
  }

  enqueueRun(input: EnqueueRunInput): EnqueueRunResult {
    const scenarioId = typeof input.scenario_id === "string" ? input.scenario_id.trim() : "";
    if (!scenarioId) {
      throw new ValidationError("Pole scenario_id jest wymagane.", [
        { field: "scenario_id", code: "INVALID_SCENARIO_ID", message: "Podaj scenario_id." },
      ]);
    }

    const rawVersionId =
      typeof input.version_id === "string" && input.version_id.trim().length > 0
        ? input.version_id.trim()
        : null;
    const rawEnvironmentId =
      typeof input.environment_id === "string" && input.environment_id.trim().length > 0
        ? input.environment_id.trim()
        : null;
    const rawRequestedProfile =
      typeof input.requested_profile === "string" && input.requested_profile.trim().length > 0
        ? input.requested_profile.trim()
        : null;
    const rawTargetCheckout =
      typeof input.target_checkout === "string" && input.target_checkout.trim().length > 0
        ? input.target_checkout.trim()
        : null;
    const rawTargetCommit =
      typeof input.target_commit === "string" && input.target_commit.trim().length > 0
        ? input.target_commit.trim().toLowerCase()
        : null;
    const targetDirty = Boolean(input.target_dirty);
    const forceRerun = Boolean(input.force_rerun);
    const machineId =
      typeof input.machine_id === "string" && input.machine_id.trim().length > 0
        ? input.machine_id.trim()
        : null;
    const triggeredByUserId =
      typeof input.triggered_by_user_id === "string" && input.triggered_by_user_id.trim().length > 0
        ? input.triggered_by_user_id.trim()
        : null;
    const rawProvisionMode =
      input.provision_mode === "reuse_or_build" ||
      input.provision_mode === "rebuild" ||
      input.provision_mode === "none"
        ? input.provision_mode
        : null;
    const triggerSource: RunTriggerSource = input.trigger_source ?? "portal";
    const requestedBy =
      typeof input.requested_by === "string" && input.requested_by.trim().length > 0
        ? input.requested_by.trim()
        : "operator";
    const key =
      typeof input.idempotency_key === "string" && input.idempotency_key.trim().length > 0
        ? input.idempotency_key.trim()
        : null;

    // Hash the normalized raw request BEFORE resolving mutable defaults (active/latest version, default env).
    const payloadHash = sha256Json({
      scenario_id: scenarioId,
      version_id: rawVersionId,
      environment_id: rawEnvironmentId,
      requested_profile: rawRequestedProfile,
      ...(rawTargetCheckout ? { target_checkout: rawTargetCheckout } : {}),
      ...(rawTargetCommit ? { target_commit: rawTargetCommit } : {}),
      ...(targetDirty ? { target_dirty: true } : {}),
      ...(forceRerun ? { force_rerun: true } : {}),
      ...(machineId ? { machine_id: machineId } : {}),
      ...(rawProvisionMode ? { provision_mode: rawProvisionMode } : {}),
      trigger_source: triggerSource,
      requested_by: requestedBy,
    });

    this.reconcileExpiredLeases();
    const outcome = this.runInTransaction(() => {
      if (key) {
        const existing = this.db
          .prepare("SELECT lab_run_id, request_payload_hash, status, target_dirty FROM lab_runs WHERE idempotency_key = ?")
          .get(key) as
          | { lab_run_id: string; request_payload_hash: string | null; status: string; target_dirty: number }
          | undefined;
        if (existing) {
          if (existing.request_payload_hash !== payloadHash) {
            throw new ConflictError(
              "Powtórzony klucz idempotencji z inną treścią żądania RUN.",
              "IDEMPOTENCY_CONFLICT",
            );
          }
          const replayStatus: RunDedupStatus =
            existing.status === "queued" || existing.status === "running"
              ? "in_progress"
              : existing.target_dirty
                ? "executed"
                : "cache_hit";
          return { labRunId: existing.lab_run_id, reused: true, dedupStatus: replayStatus };
        }
      }

      const scenario = this.getScenario(scenarioId);
      if (!scenario) {
        throw new NotFoundError(`Nie znaleziono scenariusza '${scenarioId}'.`);
      }

      const pinnedVersionId =
        rawVersionId ?? scenario.active_version_id ?? scenario.latest_version_id;
      const version = this.getVersion(pinnedVersionId);
      if (!version || version.scenario_id !== scenario.scenario_id) {
        throw new NotFoundError(
          `Wersja '${pinnedVersionId}' nie należy do scenariusza '${scenario.scenario_id}'.`,
        );
      }

      const requestedProfile = rawRequestedProfile ?? version.profile;
      const needsGpu = profileRequiresGpu(requestedProfile);
      const envs = this.listEnvironments();

      const envSatisfiesCapabilities = (env: EnvironmentRecord): boolean => {
        if (!env.supported_modes.includes(version.mode)) return false;
        if (needsGpu) {
          return env.hardware_profile.gpu_available === true && env.capabilities.includes("gpu");
        }
        return true;
      };

      let resolvedEnv: EnvironmentRecord | undefined;
      if (rawEnvironmentId) {
        resolvedEnv = envs.find((e) => e.environment_id === rawEnvironmentId);
        if (!resolvedEnv) {
          throw new ValidationError("Brak zarejestrowanego środowiska dla wybranego scenariusza.", [
            {
              field: "environment_id",
              code: "ENVIRONMENT_NOT_FOUND",
              message: `Środowisko '${rawEnvironmentId}' nie istnieje.`,
            },
          ]);
        }
        if (!resolvedEnv.supported_modes.includes(version.mode)) {
          throw new ValidationError(
            `Środowisko '${resolvedEnv.environment_id}' nie obsługuje trybu '${version.mode}'.`,
            [
              {
                field: "environment_id",
                code: "ENVIRONMENT_MODE_MISMATCH",
                message: `Środowisko '${resolvedEnv.environment_id}' obsługuje tryby: ${resolvedEnv.supported_modes.join(", ")}.`,
              },
            ],
          );
        }
        if (needsGpu && !envSatisfiesCapabilities(resolvedEnv)) {
          throw new ValidationError(
            `Profil GPU '${requestedProfile}' nie może zostać przypisany do środowiska CPU '${resolvedEnv.environment_id}' (brak cichego fallbacku CPU).`,
            [
              {
                field: "environment_id",
                code: "ENVIRONMENT_CAPABILITY_MISMATCH",
                message: `Środowisko '${resolvedEnv.environment_id}' nie udostępnia wymaganego zasobu GPU.`,
              },
            ],
          );
        }
        const registeredTargetOwner = envs.find(
          (e) =>
            e.supported_modes.includes(version.mode) &&
            e.target_key === version.target &&
            envSatisfiesCapabilities(e),
        );
        if (registeredTargetOwner && resolvedEnv.target_key !== version.target) {
          throw new ValidationError(
            `Scenariusz '${scenario.scenario_id}' wymaga celu '${version.target}' (środowisko '${registeredTargetOwner.environment_id}'), nie '${resolvedEnv.environment_id}' (cel '${resolvedEnv.target_key}').`,
            [
              {
                field: "environment_id",
                code: "ENVIRONMENT_TARGET_MISMATCH",
                message: `Wybierz środowisko '${registeredTargetOwner.environment_id}' dla celu '${version.target}'.`,
              },
            ],
          );
        }
      } else {
        const compatible = envs.filter(envSatisfiesCapabilities);
        resolvedEnv =
          (rawTargetCheckout
            ? compatible.find(
                (e) => e.status === "online" && e.capabilities.includes("fullmag-checkout-provision"),
              )
            : undefined) ??
          compatible.find((e) => e.status === "online" && e.target_key === version.target) ??
          compatible.find((e) => e.status === "online" && e.default_profile === requestedProfile) ??
          compatible.find(
            (e) => e.status === "online" && !e.capabilities.includes("fullmag-checkout-provision"),
          ) ??
          compatible.find((e) => e.status === "online") ??
          compatible[0];

        if (!resolvedEnv) {
          throw new ValidationError(
            needsGpu
              ? `Brak środowiska z obsługą GPU dla profilu '${requestedProfile}' (brak cichego fallbacku CPU).`
              : "Brak zarejestrowanego środowiska dla wybranego scenariusza.",
            [
              {
                field: "environment_id",
                code: needsGpu ? "ENVIRONMENT_CAPABILITY_MISMATCH" : "ENVIRONMENT_NOT_FOUND",
                message: needsGpu
                  ? `Żadne środowisko nie spełnia wymagań profilu GPU '${requestedProfile}'.`
                  : "Wskaż poprawne środowisko obsługujące tryb scenariusza.",
              },
            ],
          );
        }
      }

      const initialWaitReason =
        resolvedEnv.status !== "online"
          ? `Środowisko ${resolvedEnv.environment_id} jest niedostępne (${resolvedEnv.status})`
          : needsGpu
            ? `Oczekuje na dostępnego wykonawcę z obsługą GPU (${requestedProfile})`
            : "Oczekuje na dostępnego wykonawcę";

      const validationKey = computeValidationKey({
        commitSha: rawTargetCommit,
        targetDirty,
        scenarioId: scenario.scenario_id,
        packageSha256: version.package_sha256,
        requestedProfile,
        environmentId: resolvedEnv.environment_id,
      });

      if (validationKey && !forceRerun) {
        const certifiedHit = this.db
          .prepare(
            `SELECT lab_run_id FROM lab_runs
             WHERE validation_key = ? AND status = 'completed' AND verdict IN ('passed', 'failed')
             ORDER BY created_at DESC LIMIT 1`,
          )
          .get(validationKey) as { lab_run_id: string } | undefined;
        if (certifiedHit) {
          return {
            labRunId: certifiedHit.lab_run_id,
            reused: true,
            dedupStatus: "cache_hit" as RunDedupStatus,
          };
        }

        const inflightHit = this.db
          .prepare(
            `SELECT lab_run_id FROM lab_runs
             WHERE validation_key = ? AND status IN ('queued', 'running')
             ORDER BY created_at DESC LIMIT 1`,
          )
          .get(validationKey) as { lab_run_id: string } | undefined;
        if (inflightHit) {
          return {
            labRunId: inflightHit.lab_run_id,
            reused: true,
            dedupStatus: "in_progress" as RunDedupStatus,
          };
        }
      }

      const now = nowIso();
      const labRunId = `run_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
      const attemptId = `att_${randomUUID().replace(/-/g, "").slice(0, 12)}`;

      this.db
        .prepare(
          `INSERT INTO lab_runs (
            lab_run_id, trigger_source, scenario_id, version_id, mode, ui_scope,
            environment_id, requested_profile, target_checkout, target_commit,
            requested_commit_sha, executed_commit_sha, commit_mismatch,
            target_dirty, validation_key, machine_id, triggered_by_user_id,
            provision_mode, status, verdict, idempotency_key,
            request_payload_hash, requested_by, cancel_requested_at, created_at, updated_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, 0, ?, ?, ?, ?, ?, 'queued', NULL, ?, ?, ?, NULL, ?, ?)`,
        )
        .run(
          labRunId,
          triggerSource,
          scenario.scenario_id,
          version.version_id,
          version.mode,
          version.ui_scope,
          resolvedEnv.environment_id,
          requestedProfile,
          rawTargetCheckout,
          rawTargetCommit,
          rawTargetCommit,
          targetDirty ? 1 : 0,
          validationKey,
          machineId,
          triggeredByUserId,
          rawProvisionMode,
          key,
          payloadHash,
          requestedBy,
          now,
          now,
        );

      this.db
        .prepare(
          `INSERT INTO run_attempts (
            attempt_id, lab_run_id, attempt_number, scenario_id, version_id,
            mode, ui_scope, environment_id, requested_profile,
            target_checkout, target_commit, requested_commit_sha, executed_commit_sha, commit_mismatch,
            target_dirty, provision_mode,
            status, wait_reason, lease_generation, queued_at, created_at, updated_at
          ) VALUES (?, ?, 1, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, 0, ?, ?, 'queued', ?, 0, ?, ?, ?)`,
        )
        .run(
          attemptId,
          labRunId,
          scenario.scenario_id,
          version.version_id,
          version.mode,
          version.ui_scope,
          resolvedEnv.environment_id,
          requestedProfile,
          rawTargetCheckout,
          rawTargetCommit,
          rawTargetCommit,
          targetDirty ? 1 : 0,
          rawProvisionMode,
          initialWaitReason,
          now,
          now,
          now,
        );

      const defaultStages: Array<{ key: AttemptStageKey; title: string; position: number }> = [
        {
          key: "checkout_build",
          title: rawTargetCheckout
            ? `Przygotowanie checkoutu (${rawTargetCheckout}) i budowanie kontenera`
            : "Przygotowanie środowiska i kontenera celu",
          position: 1,
        },
        {
          key: "readiness",
          title: "Gotowość celu i healthcheck",
          position: 2,
        },
        {
          key: "execution",
          title:
            version.mode === "ui"
              ? "Wykonanie testu UI (Playwright Chromium)"
              : "Wykonanie testu solverowego (Python)",
          position: 3,
        },
        {
          key: "verification",
          title: "Weryfikacja portalu i certyfikacja wyniku",
          position: 4,
        },
      ];
      const stageStmt = this.db.prepare(
        `INSERT INTO attempt_stages (
          stage_id, attempt_id, stage_key, title, position, status, summary,
          started_at, finished_at, duration_ms, updated_at
        ) VALUES (?, ?, ?, ?, ?, 'pending', NULL, NULL, NULL, NULL, ?)`,
      );
      for (const st of defaultStages) {
        stageStmt.run(
          `stg_${randomUUID().replace(/-/g, "").slice(0, 12)}`,
          attemptId,
          st.key,
          st.title,
          st.position,
          now,
        );
      }

      this.db
        .prepare(
          `INSERT INTO attempt_logs (attempt_id, stage_key, stream, line, created_at)
           VALUES (?, 'checkout_build', 'system', ?, ?)`,
        )
        .run(
          attemptId,
          `Zlecono wykonanie ${labRunId} (${version.version_id}) w środowisku ${resolvedEnv.environment_id}${rawTargetCheckout ? ` [checkout: ${rawTargetCheckout}]` : ""}. ${initialWaitReason}.`,
          now,
        );

      this.appendEventInternal({
        lab_run_id: labRunId,
        attempt_id: attemptId,
        level: "info",
        source: "portal",
        event_type: "run.queued",
        message: `Dodano próbę ${attemptId} (${version.version_id}) do trwałej kolejki w środowisku ${resolvedEnv.environment_id}.`,
        payload: {
          scenario_id: scenario.scenario_id,
          version_id: version.version_id,
          mode: version.mode,
          ui_scope: version.ui_scope,
          environment_id: resolvedEnv.environment_id,
          requested_profile: requestedProfile,
          required_resources: requiredResourcesForExecution(version.mode, version.ui_scope),
        },
      });

      return { labRunId, reused: false, dedupStatus: "executed" as RunDedupStatus };
    });

    const run = this.getRun(outcome.labRunId);
    if (!run) {
      throw new Error("Failed to read newly queued run.");
    }
    if (!outcome.reused) {
      this.emitStream("run.updated", { run }, { lab_run_id: run.lab_run_id });
    }
    return { run, reused: outcome.reused, dedup_status: outcome.dedupStatus };
  }

  listRuns(filter: { mode?: string | null; status?: string | null } = {}): LabRunRecord[] {
    this.reconcileExpiredLeases();
    const clauses: string[] = [];
    const params: string[] = [];
    if (filter.mode) {
      if (!isScenarioMode(filter.mode)) {
        throw new ValidationError("Nieprawidłowy filtr mode.");
      }
      clauses.push("mode = ?");
      params.push(filter.mode);
    }
    if (filter.status) {
      clauses.push("status = ?");
      params.push(filter.status);
    }
    const where = clauses.length > 0 ? `WHERE ${clauses.join(" AND ")}` : "";
    const rows = this.db
      .prepare(`SELECT * FROM lab_runs ${where} ORDER BY created_at DESC`)
      .all(...params) as Record<string, unknown>[];
    return rows.map((row) => this.mapRun(row));
  }

  getRun(labRunId: string): LabRunRecord | null {
    this.reconcileExpiredLeases();
    const row = this.db
      .prepare("SELECT * FROM lab_runs WHERE lab_run_id = ?")
      .get(labRunId) as Record<string, unknown> | undefined;
    return row ? this.mapRun(row) : null;
  }

  getRunEvents(labRunId: string): AttemptEventRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM attempt_events WHERE lab_run_id = ? ORDER BY seq ASC")
      .all(labRunId) as Record<string, unknown>[];
    return rows.map((row) => ({
      event_id: String(row.event_id),
      lab_run_id: String(row.lab_run_id),
      attempt_id: row.attempt_id === null ? null : String(row.attempt_id),
      seq: Number(row.seq),
      level: row.level as AttemptEventRecord["level"],
      source: row.source as AttemptEventRecord["source"],
      event_type: String(row.event_type),
      message: String(row.message),
      payload: JSON.parse(String(row.payload_json)) as Record<string, unknown>,
      created_at: String(row.created_at),
    }));
  }

  listRecentEvents(limit = 50): AttemptEventRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM attempt_events ORDER BY created_at DESC, seq DESC LIMIT ?")
      .all(Math.max(1, Math.min(200, limit))) as Record<string, unknown>[];
    return rows.map((row) => ({
      event_id: String(row.event_id),
      lab_run_id: String(row.lab_run_id),
      attempt_id: row.attempt_id === null ? null : String(row.attempt_id),
      seq: Number(row.seq),
      level: row.level as AttemptEventRecord["level"],
      source: row.source as AttemptEventRecord["source"],
      event_type: String(row.event_type),
      message: String(row.message),
      payload: JSON.parse(String(row.payload_json)) as Record<string, unknown>,
      created_at: String(row.created_at),
    }));
  }

  cancelRun(labRunId: string, requestedBy = "operator"): LabRunRecord {
    this.runInTransaction(() => {
      const now = nowIso();
      this.transitionExpiredLeasesToReconciling(now);
      const runRow = this.db
        .prepare("SELECT * FROM lab_runs WHERE lab_run_id = ?")
        .get(labRunId) as Record<string, unknown> | undefined;
      if (!runRow) {
        throw new NotFoundError(`Nie znaleziono wykonania '${labRunId}'.`);
      }
      if (runRow.status === "completed" || runRow.status === "cancelled") {
        return;
      }

      const attempts = this.db
        .prepare("SELECT attempt_id, status FROM run_attempts WHERE lab_run_id = ?")
        .all(labRunId) as Array<{ attempt_id: string; status: string }>;

      const allQueued = attempts.every((a) => a.status === "queued");
      if (allQueued) {
        this.db
          .prepare(
            `UPDATE run_attempts
                SET status = 'cancelled', verdict = 'cancelled', wait_reason = NULL,
                    finished_at = ?, updated_at = ?
              WHERE lab_run_id = ? AND status = 'queued'`,
          )
          .run(now, now, labRunId);
        this.db
          .prepare(
            `UPDATE lab_runs
                SET status = 'cancelled', verdict = 'cancelled', cancel_requested_at = ?, updated_at = ?
              WHERE lab_run_id = ?`,
          )
          .run(now, now, labRunId);
        this.appendEventInternal({
          lab_run_id: labRunId,
          attempt_id: attempts[0]?.attempt_id ?? null,
          level: "warn",
          source: "portal",
          event_type: "run.cancelled",
          message: `Anulowano oczekujące zlecenie ${labRunId} przez ${requestedBy}.`,
          payload: { requested_by: requestedBy },
        });
      } else if (runRow.cancel_requested_at === null) {
        this.db
          .prepare(
            `UPDATE lab_runs
                SET cancel_requested_at = ?, updated_at = ?
              WHERE lab_run_id = ?`,
          )
          .run(now, now, labRunId);
        this.appendEventInternal({
          lab_run_id: labRunId,
          attempt_id: attempts[attempts.length - 1]?.attempt_id ?? null,
          level: "warn",
          source: "portal",
          event_type: "run.cancel_requested",
          message: `Zarejestrowano żądanie anulowania ${labRunId}; oczekiwanie na rozliczenie u wykonawcy.`,
          payload: { requested_by: requestedBy },
        });
      }
    });

    const updated = this.getRun(labRunId);
    if (!updated) {
      throw new NotFoundError(`Nie znaleziono wykonania '${labRunId}'.`);
    }
    this.emitStream("run.updated", { run: updated }, { lab_run_id: updated.lab_run_id });
    return updated;
  }

  private validateWorkerModes(
    workerType: WorkerType,
    supportedModes?: readonly ScenarioMode[],
  ): ScenarioMode[] {
    const allowedMode: ScenarioMode =
      workerType === "runner-ui" ? "ui" : "solver_headless";
    if (!supportedModes || supportedModes.length === 0) {
      return [allowedMode];
    }
    for (const mode of supportedModes) {
      if (!isScenarioMode(mode) || mode !== allowedMode) {
        throw new ValidationError(
          `Wykonawca typu '${workerType}' może obsługiwać wyłącznie tryb '${allowedMode}'.`,
          [
            {
              field: "supported_modes",
              code: "WORKER_MODE_MISMATCH",
              message: `Niezgodny tryb '${String(mode)}' dla workera '${workerType}'.`,
            },
          ],
        );
      }
    }
    return [allowedMode];
  }

  registerWorker(input: WorkerRegisterInput): WorkerRegistrationRecord {
    const workerId = typeof input.worker_id === "string" ? input.worker_id.trim() : "";
    if (!workerId) {
      throw new ValidationError("worker_id jest wymagany.");
    }
    if (input.worker_type !== "runner-solver" && input.worker_type !== "runner-ui") {
      throw new ValidationError("worker_type musi mieć wartość 'runner-solver' albo 'runner-ui'.");
    }

    const modes = this.validateWorkerModes(input.worker_type, input.supported_modes);
    const capabilities = Array.isArray(input.capabilities) ? input.capabilities.map(String) : [];
    const environmentIds = Array.isArray(input.environment_ids)
      ? input.environment_ids.map(String)
      : [];
    const now = nowIso();

    this.runInTransaction(() => {
      const existing = this.db
        .prepare("SELECT worker_id, worker_type FROM workers WHERE worker_id = ?")
        .get(workerId) as { worker_id: string; worker_type: string } | undefined;
      if (existing) {
        if (existing.worker_type !== input.worker_type) {
          throw new ConflictError(
            `Wykonawca '${workerId}' jest już zarejestrowany jako '${existing.worker_type}' i nie może zmienić typu na '${input.worker_type}'.`,
            "WORKER_TYPE_IMMUTABLE",
          );
        }
        this.db
          .prepare(
            `UPDATE workers
                SET supported_modes_json = ?, capabilities_json = ?,
                    environment_ids_json = ?, status = 'online', last_heartbeat_at = ?
              WHERE worker_id = ?`,
          )
          .run(
            JSON.stringify(modes),
            JSON.stringify(capabilities),
            JSON.stringify(environmentIds),
            now,
            workerId,
          );
      } else {
        this.db
          .prepare(
            `INSERT INTO workers (
              worker_id, worker_type, supported_modes_json, capabilities_json,
              environment_ids_json, status, last_heartbeat_at, created_at
            ) VALUES (?, ?, ?, ?, ?, 'online', ?, ?)`,
          )
          .run(
            workerId,
            input.worker_type,
            JSON.stringify(modes),
            JSON.stringify(capabilities),
            JSON.stringify(environmentIds),
            now,
            now,
          );
      }
    });

    const found = this.listWorkers().find((w) => w.worker_id === workerId);
    if (!found) {
      throw new Error("Failed to register worker.");
    }
    return found;
  }

  listWorkers(): WorkerRegistrationRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM workers ORDER BY last_heartbeat_at DESC")
      .all() as Record<string, unknown>[];
    const staleThreshold = Date.now() - 60_000;
    return rows.map((row) => {
      const lastHb = String(row.last_heartbeat_at);
      const isOnline = Date.parse(lastHb) >= staleThreshold && row.status !== "offline";
      return {
        worker_id: String(row.worker_id),
        worker_type: row.worker_type as WorkerType,
        supported_modes: JSON.parse(String(row.supported_modes_json)) as ScenarioMode[],
        capabilities: JSON.parse(String(row.capabilities_json)) as string[],
        environment_ids: JSON.parse(String(row.environment_ids_json)) as string[],
        status: isOnline ? (row.status as WorkerRegistrationRecord["status"]) : "offline",
        last_heartbeat_at: lastHb,
        created_at: String(row.created_at),
      };
    });
  }

  private reconcileExpiredLeases(): void {
    const now = nowIso();
    const hasExpired = this.db
      .prepare(
        `SELECT 1 FROM run_attempts
          WHERE status IN ('claimed', 'running')
            AND lease_expires_at IS NOT NULL
            AND lease_expires_at < ?
          LIMIT 1`,
      )
      .get(now);
    if (!hasExpired) return;
    this.runInTransaction(() => {
      this.transitionExpiredLeasesToReconciling(now);
    });
  }

  private transitionExpiredLeasesToReconciling(now: string): void {
    const expired = this.db
      .prepare(
        `SELECT attempt_id, lab_run_id, claimed_by_worker_id, lease_generation
           FROM run_attempts
          WHERE status IN ('claimed', 'running')
            AND lease_expires_at IS NOT NULL
            AND lease_expires_at < ?`,
      )
      .all(now) as Array<{
      attempt_id: string;
      lab_run_id: string;
      claimed_by_worker_id: string | null;
      lease_generation: number;
    }>;

    for (const row of expired) {
      this.db
        .prepare(
          `UPDATE run_attempts
              SET status = 'reconciling',
                  wait_reason = 'Utracono kontakt z wykonawcą — wymagane uzgodnienie stanu próby',
                  updated_at = ?
            WHERE attempt_id = ?`,
        )
        .run(now, row.attempt_id);
      this.db
        .prepare("UPDATE lab_runs SET status = 'reconciling', updated_at = ? WHERE lab_run_id = ?")
        .run(now, row.lab_run_id);
      this.db
        .prepare(
          `UPDATE resource_reservations
              SET status = 'held_reconciling'
            WHERE attempt_id = ? AND status = 'active'`,
        )
        .run(row.attempt_id);
      this.appendEventInternal({
        lab_run_id: row.lab_run_id,
        attempt_id: row.attempt_id,
        level: "warn",
        source: "portal",
        event_type: "attempt.reconciling",
        message: `Wygasła dzierżawa próby ${row.attempt_id} (worker ${row.claimed_by_worker_id ?? "unknown"}, gen ${row.lease_generation}). Rezerwacja zasobu utrzymana do uzgodnienia.`,
        payload: {
          worker_id: row.claimed_by_worker_id,
          lease_generation: row.lease_generation,
        },
      });
    }
  }

  claimNextAttempt(request: WorkerClaimRequest): WorkerClaimAssignment | null {
    const workerId = typeof request.worker_id === "string" ? request.worker_id.trim() : "";
    if (!workerId) {
      throw new ValidationError("worker_id jest wymagany.");
    }
    if (request.worker_type !== "runner-solver" && request.worker_type !== "runner-ui") {
      throw new ValidationError("worker_type musi mieć wartość 'runner-solver' albo 'runner-ui'.");
    }

    const allowedModes = this.validateWorkerModes(request.worker_type, request.supported_modes);
    const allowedMode = allowedModes[0]!;
    const leaseTtlS = parseLeaseTtlSeconds(request.lease_ttl_s);

    const assignment = this.runInTransaction(() => {
      const now = nowIso();
      this.transitionExpiredLeasesToReconciling(now);

      // Preserve previously registered worker type & environment restrictions instead of silently overwriting them.
      const existingWorker = this.db
        .prepare("SELECT * FROM workers WHERE worker_id = ?")
        .get(workerId) as Record<string, unknown> | undefined;

      let effectiveCapabilities: string[];
      let restrictedEnvs: Set<string> | null = null;

      if (existingWorker) {
        if (String(existingWorker.worker_type) !== request.worker_type) {
          throw new ConflictError(
            `Wykonawca '${workerId}' jest zarejestrowany jako '${String(existingWorker.worker_type)}', nie '${request.worker_type}'.`,
            "WORKER_TYPE_MISMATCH",
          );
        }
        const registeredCaps = JSON.parse(String(existingWorker.capabilities_json)) as string[];
        const registeredEnvs = JSON.parse(String(existingWorker.environment_ids_json)) as string[];
        effectiveCapabilities =
          Array.isArray(request.capabilities) && request.capabilities.length > 0
            ? request.capabilities.map(String)
            : registeredCaps;

        const reqEnvs =
          Array.isArray(request.environment_ids) && request.environment_ids.length > 0
            ? request.environment_ids.map(String)
            : null;
        if (registeredEnvs.length > 0 && reqEnvs) {
          restrictedEnvs = new Set(reqEnvs.filter((id) => registeredEnvs.includes(id)));
        } else if (registeredEnvs.length > 0) {
          restrictedEnvs = new Set(registeredEnvs);
        } else if (reqEnvs) {
          restrictedEnvs = new Set(reqEnvs);
        }

        this.db
          .prepare("UPDATE workers SET last_heartbeat_at = ? WHERE worker_id = ?")
          .run(now, workerId);
      } else {
        effectiveCapabilities = Array.isArray(request.capabilities)
          ? request.capabilities.map(String)
          : [];
        const initialEnvs = Array.isArray(request.environment_ids)
          ? request.environment_ids.map(String)
          : [];
        if (initialEnvs.length > 0) {
          restrictedEnvs = new Set(initialEnvs);
        }
        this.db
          .prepare(
            `INSERT INTO workers (
              worker_id, worker_type, supported_modes_json, capabilities_json,
              environment_ids_json, status, last_heartbeat_at, created_at
            ) VALUES (?, ?, ?, ?, ?, 'online', ?, ?)`,
          )
          .run(
            workerId,
            request.worker_type,
            JSON.stringify(allowedModes),
            JSON.stringify(effectiveCapabilities),
            JSON.stringify(initialEnvs),
            now,
            now,
          );
      }

      const candidates = this.db
        .prepare(
          `SELECT * FROM run_attempts
            WHERE status = 'queued' AND mode = ?
            ORDER BY queued_at ASC, attempt_number ASC`,
        )
        .all(allowedMode) as Record<string, unknown>[];

      for (const candidate of candidates) {
        const attemptId = String(candidate.attempt_id);
        const envId = String(candidate.environment_id);
        if (restrictedEnvs && !restrictedEnvs.has(envId)) {
          continue;
        }

        const mode = candidate.mode as ScenarioMode;
        const uiScope = candidate.ui_scope === null ? null : (candidate.ui_scope as UiScope);
        if (workerTypeForMode(mode) !== request.worker_type) {
          continue;
        }

        const environment = this.getEnvironment(envId);
        if (!environment || environment.status === "offline") {
          this.db
            .prepare("UPDATE run_attempts SET wait_reason = ?, updated_at = ? WHERE attempt_id = ?")
            .run(`Środowisko ${envId} jest niedostępne (offline)`, now, attemptId);
          continue;
        }

        const requestedProfile = String(candidate.requested_profile);
        if (profileRequiresGpu(requestedProfile)) {
          if (!environment.hardware_profile.gpu_available || !environment.capabilities.includes("gpu")) {
            this.db
              .prepare("UPDATE run_attempts SET wait_reason = ?, updated_at = ? WHERE attempt_id = ?")
              .run(
                `Środowisko ${envId} nie spełnia wymagania GPU dla profilu ${requestedProfile}`,
                now,
                attemptId,
              );
            continue;
          }
          const workerHasGpu =
            effectiveCapabilities.length === 0 ||
            effectiveCapabilities.includes("gpu") ||
            effectiveCapabilities.includes("nvidia-telemetry");
          if (!workerHasGpu) {
            this.db
              .prepare("UPDATE run_attempts SET wait_reason = ?, updated_at = ? WHERE attempt_id = ?")
              .run(
                `Oczekuje na wykonawcę z obsługą GPU (${requestedProfile}) w środowisku ${envId}`,
                now,
                attemptId,
              );
            continue;
          }
        }

        const requiredResources = requiredResourcesForExecution(mode, uiScope);
        let blockedResource: string | null = null;
        for (const resourceKind of requiredResources) {
          const busy = this.db
            .prepare(
              `SELECT reservation_id, attempt_id, status
                 FROM resource_reservations
                WHERE environment_id = ?
                  AND resource_kind = ?
                  AND status IN ('active', 'held_reconciling')
                LIMIT 1`,
            )
            .get(envId, resourceKind) as
            | { reservation_id: string; attempt_id: string; status: string }
            | undefined;
          if (busy) {
            blockedResource = `${resourceKind} (zajęty przez próbę ${busy.attempt_id}, stan ${busy.status})`;
            break;
          }

          // Also respect active authoring/demonstration sessions reserving the same environment & resource.
          const activeSession = this.db
            .prepare(
              `SELECT session_id, mode, ui_scope
                 FROM authoring_sessions
                WHERE environment_id = ?
                  AND status = 'active'
                  AND expires_at > ?
                LIMIT 1`,
            )
            .get(envId, now) as
            | { session_id: string; mode: ScenarioMode; ui_scope: UiScope | null }
            | undefined;
          if (
            activeSession &&
            requiredResourcesForExecution(activeSession.mode, activeSession.ui_scope).includes(
              resourceKind,
            )
          ) {
            blockedResource = `${resourceKind} (zajęty przez sesję demonstracji ${activeSession.session_id})`;
            break;
          }
        }

        if (blockedResource) {
          this.db
            .prepare("UPDATE run_attempts SET wait_reason = ?, updated_at = ? WHERE attempt_id = ?")
            .run(`Oczekuje na zasób ${blockedResource} w środowisku ${envId}`, now, attemptId);
          continue;
        }

        const version = this.getVersion(String(candidate.version_id));
        if (!version) {
          continue;
        }

        const nextGeneration = Number(candidate.lease_generation) + 1;
        const leaseToken = `lease_${randomUUID().replace(/-/g, "")}`;
        const leaseExpiresAt = addSecondsIso(leaseTtlS);

        this.db
          .prepare(
            `UPDATE run_attempts
                SET status = 'claimed',
                    wait_reason = NULL,
                    claimed_by_worker_id = ?,
                    lease_token = ?,
                    lease_generation = ?,
                    lease_expires_at = ?,
                    started_at = COALESCE(started_at, ?),
                    updated_at = ?
              WHERE attempt_id = ?`,
          )
          .run(workerId, leaseToken, nextGeneration, leaseExpiresAt, now, now, attemptId);

        this.db
          .prepare("UPDATE lab_runs SET status = 'running', updated_at = ? WHERE lab_run_id = ?")
          .run(now, String(candidate.lab_run_id));

        for (const resourceKind of requiredResources) {
          this.db
            .prepare(
              `INSERT INTO resource_reservations (
                reservation_id, attempt_id, environment_id, resource_kind,
                lease_generation, holder_worker_id, status, acquired_at, expires_at, released_at
              ) VALUES (?, ?, ?, ?, ?, ?, 'active', ?, ?, NULL)`,
            )
            .run(
              `res_${randomUUID().replace(/-/g, "").slice(0, 12)}`,
              attemptId,
              envId,
              resourceKind,
              nextGeneration,
              workerId,
              now,
              leaseExpiresAt,
            );
        }

        this.db
          .prepare("UPDATE workers SET status = 'busy', last_heartbeat_at = ? WHERE worker_id = ?")
          .run(now, workerId);

        this.appendEventInternal({
          lab_run_id: String(candidate.lab_run_id),
          attempt_id: attemptId,
          level: "info",
          source: "portal",
          event_type: "attempt.claimed",
          message: `Przydzielono próbę ${attemptId} wykonawcy ${workerId} (${request.worker_type}, gen ${nextGeneration}).`,
          payload: {
            worker_id: workerId,
            worker_type: request.worker_type,
            lease_generation: nextGeneration,
            required_resources: requiredResources,
          },
        });

        return {
          attempt_id: attemptId,
          lab_run_id: String(candidate.lab_run_id),
          scenario_id: version.scenario_id,
          version_id: version.version_id,
          mode: version.mode,
          ui_scope: version.ui_scope,
          environment,
          requested_profile: String(candidate.requested_profile),
          target_checkout:
            candidate.target_checkout === null || candidate.target_checkout === undefined
              ? null
              : String(candidate.target_checkout),
          provision_mode:
            candidate.provision_mode === null || candidate.provision_mode === undefined
              ? null
              : (String(candidate.provision_mode) as WorkerClaimAssignment["provision_mode"]),
          timeout_s: version.timeout_s,
          manifest: version.manifest,
          manifest_yaml: version.manifest_yaml,
          package_sha256: version.package_sha256,
          layout: version.layout,
          required_resources: requiredResources,
          lease_token: leaseToken,
          lease_generation: nextGeneration,
          lease_expires_at: leaseExpiresAt,
        };
      }

      return null;
    });

    if (assignment) {
      const updatedRun = this.getRun(assignment.lab_run_id);
      if (updatedRun) {
        this.emitStream(
          "run.updated",
          { run: updatedRun },
          { lab_run_id: assignment.lab_run_id, attempt_id: assignment.attempt_id },
        );
      }
    }
    return assignment;
  }

  private assertValidLease(
    attemptId: string,
    workerId: string,
    leaseToken: string,
    leaseGeneration: number,
    now: string,
  ): Record<string, unknown> {
    const attempt = this.db
      .prepare("SELECT * FROM run_attempts WHERE attempt_id = ?")
      .get(attemptId) as Record<string, unknown> | undefined;
    if (!attempt) {
      throw new NotFoundError(`Nie znaleziono próby '${attemptId}'.`);
    }
    const status = String(attempt.status);
    if (status !== "claimed" && status !== "running") {
      throw new LeaseMismatchError(
        `Próba '${attemptId}' nie ma aktywnej dzierżawy (bieżący stan: '${status}').`,
      );
    }
    // Check lease expiry INSIDE the write transaction to avoid race windows between check and lock.
    if (attempt.lease_expires_at !== null && String(attempt.lease_expires_at) < now) {
      throw new LeaseMismatchError(
        `Dzierżawa próby '${attemptId}' wygasła (${String(attempt.lease_expires_at)} < ${now}).`,
      );
    }
    if (
      attempt.claimed_by_worker_id !== workerId ||
      attempt.lease_token !== leaseToken ||
      typeof leaseGeneration !== "number" ||
      !Number.isInteger(leaseGeneration) ||
      Number(attempt.lease_generation) !== leaseGeneration
    ) {
      throw new LeaseMismatchError(
        `Niezgodność właściciela lub generacji rezerwacji dla próby '${attemptId}'.`,
      );
    }
    return attempt;
  }

  heartbeatAttempt(attemptId: string, req: WorkerHeartbeatRequest): RunAttemptRecord {
    const leaseTtlS = parseLeaseTtlSeconds(req.lease_ttl_s);
    if (req.status !== undefined && req.status !== "running" && req.status !== "reconciling") {
      throw new ValidationError("status w heartbeat musi mieć wartość 'running' albo 'reconciling'.", [
        {
          field: "status",
          code: "INVALID_HEARTBEAT_STATUS",
          message: "Dozwolone wartości statusu w heartbeat to 'running' albo 'reconciling'.",
        },
      ]);
    }
    this.reconcileExpiredLeases();

    const labRunId = this.runInTransaction(() => {
      const now = nowIso();
      const attempt = this.assertValidLease(
        attemptId,
        req.worker_id,
        req.lease_token,
        req.lease_generation,
        now,
      );
      const nextExpiry = addSecondsIso(leaseTtlS);
      const nextStatus =
        req.status ?? (attempt.status === "claimed" ? "running" : String(attempt.status));

      this.db
        .prepare(
          `UPDATE run_attempts
              SET status = ?,
                  lease_expires_at = ?,
                  target_execution_id = COALESCE(?, target_execution_id),
                  updated_at = ?
            WHERE attempt_id = ?`,
        )
        .run(nextStatus, nextExpiry, req.target_execution_id ?? null, now, attemptId);

      if (nextStatus === "reconciling") {
        this.db
          .prepare("UPDATE lab_runs SET status = 'reconciling', updated_at = ? WHERE lab_run_id = ?")
          .run(now, String(attempt.lab_run_id));
        this.db
          .prepare(
            `UPDATE resource_reservations
                SET status = 'held_reconciling', expires_at = ?
              WHERE attempt_id = ? AND lease_generation = ? AND status = 'active'`,
          )
          .run(nextExpiry, attemptId, req.lease_generation);
      } else {
        this.db
          .prepare(
            `UPDATE resource_reservations
                SET expires_at = ?
              WHERE attempt_id = ? AND lease_generation = ? AND status = 'active'`,
          )
          .run(nextExpiry, attemptId, req.lease_generation);
      }

      this.db
        .prepare("UPDATE workers SET last_heartbeat_at = ? WHERE worker_id = ?")
        .run(now, req.worker_id);

      return String(attempt.lab_run_id);
    });

    const run = this.getRun(labRunId);
    const updated = run?.attempts.find((a) => a.attempt_id === attemptId);
    if (!updated) throw new NotFoundError(`Nie znaleziono próby '${attemptId}'.`);
    return updated;
  }

  appendAttemptEvents(attemptId: string, req: WorkerEventBatchRequest): AttemptEventRecord[] {
    if (!Array.isArray(req.events) || req.events.length === 0) {
      throw new ValidationError("events musi być niepustą tablicą zdarzeń.");
    }
    this.reconcileExpiredLeases();

    const createdEvents = this.runInTransaction(() => {
      const now = nowIso();
      const attempt = this.assertValidLease(
        attemptId,
        req.worker_id,
        req.lease_token,
        req.lease_generation,
        now,
      );
      const labRunId = String(attempt.lab_run_id);
      const created: AttemptEventRecord[] = [];
      for (const item of req.events) {
        created.push(
          this.appendEventInternal({
            lab_run_id: labRunId,
            attempt_id: attemptId,
            level: item.level ?? "info",
            source: "worker",
            event_type: item.event_type,
            message: item.message,
            payload: item.payload ?? {},
          }),
        );
      }
      return { labRunId, created };
    });

    for (const evt of createdEvents.created) {
      this.emitStream("event.created", { event: evt }, { lab_run_id: createdEvents.labRunId, attempt_id: attemptId });
    }
    return createdEvents.created;
  }

  listAttemptStages(attemptId: string): AttemptStageRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM attempt_stages WHERE attempt_id = ? ORDER BY position ASC, stage_id ASC")
      .all(attemptId) as Record<string, unknown>[];
    return rows.map((row) => this.mapAttemptStage(row));
  }

  listAttemptLogs(
    attemptId: string,
    options: { stageKey?: string | null; afterLogId?: number; limit?: number } = {},
  ): AttemptLogEntry[] {
    const clauses: string[] = ["attempt_id = ?"];
    const params: Array<string | number> = [attemptId];
    if (options.stageKey) {
      clauses.push("stage_key = ?");
      params.push(options.stageKey);
    }
    if (typeof options.afterLogId === "number" && Number.isFinite(options.afterLogId) && options.afterLogId > 0) {
      clauses.push("log_id > ?");
      params.push(Math.floor(options.afterLogId));
    }
    const bounded = Math.max(1, Math.min(2000, Math.floor(options.limit ?? 800)));
    params.push(bounded);
    const rows = this.db
      .prepare(
        `SELECT * FROM attempt_logs
          WHERE ${clauses.join(" AND ")}
          ORDER BY log_id ASC
          LIMIT ?`,
      )
      .all(...params) as Record<string, unknown>[];
    return rows.map((row) => ({
      log_id: Number(row.log_id),
      attempt_id: String(row.attempt_id),
      stage_key: String(row.stage_key) as AttemptStageKey,
      stream: String(row.stream) as AttemptLogStream,
      line: String(row.line),
      created_at: String(row.created_at),
    }));
  }

  updateAttemptStage(attemptId: string, req: WorkerStageUpdateRequest): AttemptStageRecord {
    const stageKey = typeof req.stage_key === "string" ? req.stage_key.trim() : "";
    if (!stageKey) {
      throw new ValidationError("stage_key jest wymagany.");
    }
    if (!VALID_STAGE_STATUSES.has(req.status)) {
      throw new ValidationError(`Nieprawidłowy status etapu '${String(req.status)}'.`);
    }
    this.reconcileExpiredLeases();

    const result = this.runInTransaction(() => {
      const now = nowIso();
      const attempt = this.assertValidLease(
        attemptId,
        req.worker_id,
        req.lease_token,
        req.lease_generation,
        now,
      );
      const labRunId = String(attempt.lab_run_id);

      const existing = this.db
        .prepare("SELECT * FROM attempt_stages WHERE attempt_id = ? AND stage_key = ?")
        .get(attemptId, stageKey) as Record<string, unknown> | undefined;

      const isTerminal =
        req.status === "completed" ||
        req.status === "failed" ||
        req.status === "skipped" ||
        req.status === "cancelled";

      if (existing) {
        const startedAt =
          existing.started_at !== null && existing.started_at !== undefined
            ? String(existing.started_at)
            : req.status === "running" || isTerminal
              ? now
              : null;
        const finishedAt = isTerminal ? now : null;
        const durationMs =
          startedAt && finishedAt
            ? Math.max(0, Date.parse(finishedAt) - Date.parse(startedAt))
            : null;
        this.db
          .prepare(
            `UPDATE attempt_stages
                SET title = COALESCE(?, title),
                    status = ?,
                    summary = COALESCE(?, summary),
                    started_at = ?,
                    finished_at = ?,
                    duration_ms = ?,
                    updated_at = ?
              WHERE stage_id = ?`,
          )
          .run(
            req.title ?? null,
            req.status,
            req.summary !== undefined ? req.summary : null,
            startedAt,
            finishedAt,
            durationMs,
            now,
            String(existing.stage_id),
          );
      } else {
        const maxPos = this.db
          .prepare("SELECT COALESCE(MAX(position), 0) AS mp FROM attempt_stages WHERE attempt_id = ?")
          .get(attemptId) as { mp: number };
        const pos = typeof req.position === "number" ? req.position : Number(maxPos.mp) + 1;
        const startedAt = req.status === "running" || isTerminal ? now : null;
        const finishedAt = isTerminal ? now : null;
        this.db
          .prepare(
            `INSERT INTO attempt_stages (
              stage_id, attempt_id, stage_key, title, position, status, summary,
              started_at, finished_at, duration_ms, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
          )
          .run(
            `stg_${randomUUID().replace(/-/g, "").slice(0, 12)}`,
            attemptId,
            stageKey,
            req.title ?? stageKey,
            pos,
            req.status,
            req.summary ?? null,
            startedAt,
            finishedAt,
            startedAt && finishedAt ? 0 : null,
            now,
          );
      }

      if (req.target_commit || req.target_software_version) {
        const reportedSha =
          typeof req.target_commit === "string" && req.target_commit.trim().length > 0
            ? req.target_commit.trim().toLowerCase()
            : null;
        if (reportedSha) {
          const runMeta = this.db
            .prepare(
              `SELECT r.scenario_id, r.version_id, r.environment_id, r.requested_profile,
                      r.target_dirty, r.requested_commit_sha, v.package_sha256
                 FROM lab_runs r
                 JOIN scenario_versions v ON v.version_id = r.version_id
                WHERE r.lab_run_id = ?`,
            )
            .get(labRunId) as
            | {
                scenario_id: string;
                version_id: string;
                environment_id: string;
                requested_profile: string;
                target_dirty: number;
                requested_commit_sha: string | null;
                package_sha256: string;
              }
            | undefined;
          const requestedSha =
            typeof runMeta?.requested_commit_sha === "string" &&
            runMeta.requested_commit_sha.trim().length > 0
              ? runMeta.requested_commit_sha.trim().toLowerCase()
              : null;
          const isCommitMismatch = Boolean(requestedSha && reportedSha !== requestedSha);
          const computedKey =
            !isCommitMismatch && runMeta
              ? computeValidationKey({
                  commitSha: reportedSha,
                  targetDirty: Boolean(runMeta.target_dirty),
                  scenarioId: runMeta.scenario_id,
                  packageSha256: runMeta.package_sha256,
                  requestedProfile: runMeta.requested_profile,
                  environmentId: runMeta.environment_id,
                })
              : null;
          this.db
            .prepare(
              `UPDATE run_attempts
                  SET target_commit = ?,
                      executed_commit_sha = ?,
                      commit_mismatch = CASE WHEN ? = 1 THEN 1 ELSE commit_mismatch END,
                      target_software_version = COALESCE(?, target_software_version),
                      updated_at = ?
                WHERE attempt_id = ?`,
            )
            .run(
              reportedSha,
              reportedSha,
              isCommitMismatch ? 1 : 0,
              req.target_software_version ?? null,
              now,
              attemptId,
            );
          this.db
            .prepare(
              `UPDATE lab_runs
                  SET target_commit = ?,
                      executed_commit_sha = ?,
                      commit_mismatch = CASE WHEN ? = 1 THEN 1 ELSE commit_mismatch END,
                      validation_key = ?,
                      updated_at = ?
                WHERE lab_run_id = ?`,
            )
            .run(
              reportedSha,
              reportedSha,
              isCommitMismatch ? 1 : 0,
              isCommitMismatch ? null : computedKey,
              now,
              labRunId,
            );
        } else {
          this.db
            .prepare(
              `UPDATE run_attempts
                  SET target_software_version = COALESCE(?, target_software_version),
                      updated_at = ?
                WHERE attempt_id = ?`,
            )
            .run(req.target_software_version ?? null, now, attemptId);
        }
      }

      const stageRow = this.db
        .prepare("SELECT * FROM attempt_stages WHERE attempt_id = ? AND stage_key = ?")
        .get(attemptId, stageKey) as Record<string, unknown>;
      return { labRunId, stage: this.mapAttemptStage(stageRow) };
    });

    this.emitStream(
      "stage.updated",
      { stage: result.stage },
      { lab_run_id: result.labRunId, attempt_id: attemptId },
    );
    const updatedRun = this.getRun(result.labRunId);
    if (updatedRun) {
      this.emitStream("run.updated", { run: updatedRun }, { lab_run_id: result.labRunId, attempt_id: attemptId });
    }
    return result.stage;
  }

  appendAttemptLogs(attemptId: string, req: WorkerLogBatchRequest): AttemptLogEntry[] {
    if (!Array.isArray(req.lines) || req.lines.length === 0) {
      throw new ValidationError("lines musi być niepustą tablicą wierszy logu.");
    }
    this.reconcileExpiredLeases();

    const result = this.runInTransaction(() => {
      const now = nowIso();
      const attempt = this.assertValidLease(
        attemptId,
        req.worker_id,
        req.lease_token,
        req.lease_generation,
        now,
      );
      const labRunId = String(attempt.lab_run_id);
      const stmt = this.db.prepare(
        `INSERT INTO attempt_logs (attempt_id, stage_key, stream, line, created_at)
         VALUES (?, ?, ?, ?, ?)`,
      );
      const entries: AttemptLogEntry[] = [];
      for (const item of req.lines.slice(0, 500)) {
        const stageKey = typeof item.stage_key === "string" && item.stage_key.trim() ? item.stage_key.trim() : "execution";
        const stream: AttemptLogStream =
          item.stream && VALID_LOG_STREAMS.has(item.stream) ? item.stream : "stdout";
        const line = String(item.line ?? "").slice(0, 8192);
        const createdAt = typeof item.created_at === "string" && item.created_at ? item.created_at : now;
        const info = stmt.run(attemptId, stageKey, stream, line, createdAt);
        entries.push({
          log_id: Number(info.lastInsertRowid),
          attempt_id: attemptId,
          stage_key: stageKey as AttemptStageKey,
          stream,
          line,
          created_at: createdAt,
        });
      }
      return { labRunId, entries };
    });

    this.emitStream(
      "log.appended",
      { entries: result.entries },
      { lab_run_id: result.labRunId, attempt_id: attemptId },
    );
    return result.entries;
  }

  appendProvisionerLogs(
    attemptId: string,
    lines: readonly { stage_key?: string; stream?: AttemptLogStream; line: string; created_at?: string }[],
  ): AttemptLogEntry[] {
    if (!Array.isArray(lines) || lines.length === 0) return [];
    const attempt = this.db
      .prepare("SELECT lab_run_id FROM run_attempts WHERE attempt_id = ?")
      .get(attemptId) as { lab_run_id: string } | undefined;
    if (!attempt) return [];
    const labRunId = String(attempt.lab_run_id);
    const now = nowIso();
    const entries: AttemptLogEntry[] = [];
    this.runInTransaction(() => {
      const stmt = this.db.prepare(
        `INSERT INTO attempt_logs (attempt_id, stage_key, stream, line, created_at)
         VALUES (?, ?, ?, ?, ?)`,
      );
      for (const item of lines.slice(0, 500)) {
        const stageKey = (item.stage_key?.trim() || "checkout_build") as AttemptStageKey;
        const stream: AttemptLogStream =
          item.stream && VALID_LOG_STREAMS.has(item.stream) ? item.stream : "build";
        const line = String(item.line ?? "").slice(0, 8192);
        const createdAt = item.created_at || now;
        const info = stmt.run(attemptId, stageKey, stream, line, createdAt);
        entries.push({
          log_id: Number(info.lastInsertRowid),
          attempt_id: attemptId,
          stage_key: stageKey,
          stream,
          line,
          created_at: createdAt,
        });
      }
    });
    this.emitStream("log.appended", { entries }, { lab_run_id: labRunId, attempt_id: attemptId });
    return entries;
  }

  setLiveFrame(attemptId: string, req: WorkerLiveFrameRequest): LiveFrameRecord {
    if (typeof req.content_base64 !== "string" || req.content_base64.length === 0) {
      throw new ValidationError("content_base64 jest wymagany dla podglądu na żywo.");
    }
    const buf = Buffer.from(req.content_base64, "base64");
    if (buf.length === 0 || buf.length > MAX_LIVE_FRAME_BYTES) {
      throw new ValidationError("Rozmiar klatki podglądu musi mieścić się w zakresie 1 B .. 2 MiB.");
    }

    const now = nowIso();
    const attempt = this.assertValidLease(
      attemptId,
      req.worker_id,
      req.lease_token,
      req.lease_generation,
      now,
    );
    const labRunId = String(attempt.lab_run_id);
    const seq = ++this.liveFrameSeq;
    const mimeType = req.mime_type === "image/png" ? "image/png" : "image/jpeg";
    const meta: LiveFrameRecord = {
      attempt_id: attemptId,
      lab_run_id: labRunId,
      seq,
      mime_type: mimeType,
      width: typeof req.width === "number" ? req.width : null,
      height: typeof req.height === "number" ? req.height : null,
      url: typeof req.url === "string" ? req.url : null,
      active_step: typeof req.active_step === "string" ? req.active_step : null,
      active_action: typeof req.active_action === "string" ? req.active_action : null,
      captured_at: typeof req.captured_at === "string" ? req.captured_at : now,
    };

    if (this.liveFrames.size >= MAX_CACHED_LIVE_FRAMES && !this.liveFrames.has(attemptId)) {
      const oldestKey = this.liveFrames.keys().next().value;
      if (oldestKey) this.liveFrames.delete(oldestKey);
    }
    this.liveFrames.set(attemptId, { meta, buffer: buf });
    this.emitStream(
      "live_frame.updated",
      { frame: meta },
      { lab_run_id: labRunId, attempt_id: attemptId },
    );
    return meta;
  }

  getLiveFrame(attemptId: string): StoredLiveFrame | null {
    return this.liveFrames.get(attemptId) ?? null;
  }

  completeAttempt(attemptId: string, req: WorkerCompleteAttemptRequest): LabRunRecord {
    if (req.status !== "completed" && req.status !== "failed" && req.status !== "cancelled") {
      throw new ValidationError("status musi mieć wartość 'completed', 'failed' albo 'cancelled'.", [
        {
          field: "status",
          code: "INVALID_COMPLETION_STATUS",
          message: "Dozwolone statusy zakończenia próby to 'completed', 'failed' albo 'cancelled'.",
        },
      ]);
    }
    if (req.verdict !== undefined && !VALID_VERDICTS.has(req.verdict)) {
      throw new ValidationError(`Nieprawidłowy werdykt '${String(req.verdict)}'.`, [
        {
          field: "verdict",
          code: "INVALID_VERDICT",
          message:
            "Dozwolone werdykty to passed, failed, incomplete, infra_error, timed_out lub cancelled.",
        },
      ]);
    }
    this.reconcileExpiredLeases();

    const labRunId = this.runInTransaction(() => {
      const now = nowIso();
      const attempt = this.assertValidLease(
        attemptId,
        req.worker_id,
        req.lease_token,
        req.lease_generation,
        now,
      );
      const version = this.getVersion(String(attempt.version_id));
      const targetExecutionId =
        req.target_execution_id !== undefined
          ? req.target_execution_id
          : attempt.target_execution_id === null
            ? null
            : String(attempt.target_execution_id);

      const uploadedArtifacts = this.listAttemptArtifacts(attemptId);
      const artifactByPath = new Map<string, AttemptArtifactRecord>(
        uploadedArtifacts.map((a) => [a.relative_path, a]),
      );

      const workerEvidenceList = Array.isArray(req.evidence) ? req.evidence : [];
      const workerEvidenceByAssertion = new Map<
        string,
        Omit<AttemptEvidenceRecord, "evidence_id" | "attempt_id">
      >();
      for (const item of workerEvidenceList) {
        workerEvidenceByAssertion.set(item.assertion_id, item);
      }

      const finalEvidenceItems: Omit<AttemptEvidenceRecord, "evidence_id" | "attempt_id">[] = [];
      const portalIncompleteReasons: string[] = [];

      const findAttemptArtifact = (declaredArtifactPath: string): AttemptArtifactRecord | null => {
        const cleaned = declaredArtifactPath.trim().replace(/\\/g, "/").replace(/^\.\//, "");
        if (artifactByPath.has(cleaned)) return artifactByPath.get(cleaned)!;
        if (cleaned.startsWith("output/") && artifactByPath.has(cleaned.slice("output/".length))) {
          return artifactByPath.get(cleaned.slice("output/".length))!;
        }
        const prefixed = `output/${cleaned}`;
        if (artifactByPath.has(prefixed)) return artifactByPath.get(prefixed)!;
        return null;
      };

      const evaluateNumericAssertionFromArtifacts = (
        assertion: NumericCloseAssertion,
      ): {
        evidence: Omit<AttemptEvidenceRecord, "evidence_id" | "attempt_id"> | null;
        incompleteReason: string | null;
      } => {
        const actualArtifact = findAttemptArtifact(assertion.actual.artifact);
        if (!actualArtifact) {
          return {
            evidence: null,
            incompleteReason: `MISSING_ACTUAL_ARTIFACT:${assertion.assertion_id}:${assertion.actual.artifact}`,
          };
        }

        const refSha = assertion.reference.sha256?.trim().toLowerCase() ?? "";
        if (!refSha) {
          return {
            evidence: null,
            incompleteReason: `MISSING_REFERENCE_ARTIFACT:${assertion.assertion_id}:NO_SHA256`,
          };
        }

        const refRecord = this.getReferenceArtifact(refSha);
        if (!refRecord) {
          return {
            evidence: null,
            incompleteReason: `MISSING_REFERENCE_ARTIFACT:${assertion.assertion_id}:${refSha}`,
          };
        }

        const refFullPath = path.resolve(this.artifactsDir, refRecord.storage_path);
        if (!existsSync(refFullPath)) {
          return {
            evidence: null,
            incompleteReason: `MISSING_REFERENCE_FILE:${assertion.assertion_id}:${refSha}`,
          };
        }

        const refBytes = readFileSync(refFullPath);
        const actualRefSha = sha256Buffer(refBytes);
        if (actualRefSha !== refSha) {
          return {
            evidence: null,
            incompleteReason: `REFERENCE_SHA_MISMATCH:${assertion.assertion_id}`,
          };
        }

        const actualFile = this.readAttemptArtifactFile(attemptId, actualArtifact.relative_path);
        if (!actualFile) {
          return {
            evidence: null,
            incompleteReason: `MISSING_ACTUAL_ARTIFACT:${assertion.assertion_id}:${assertion.actual.artifact}`,
          };
        }

        let actualJson: unknown;
        let refJson: unknown;
        try {
          actualJson = JSON.parse(actualFile.content.toString("utf8"));
        } catch {
          return {
            evidence: {
              assertion_id: assertion.assertion_id,
              producer_id: "portal-verifier",
              target_execution_id: targetExecutionId,
              kind: "numeric.close",
              artifact_path: actualArtifact.relative_path,
              artifact_sha256: actualArtifact.sha256,
              reference_id: refRecord.reference_id,
              expected: null,
              observed: null,
              deviation: { reason: "INVALID_ACTUAL_JSON" },
              passed: false,
              observed_at: now,
            },
            incompleteReason: null,
          };
        }

        try {
          refJson = JSON.parse(refBytes.toString("utf8"));
        } catch {
          return {
            evidence: null,
            incompleteReason: `INVALID_REFERENCE_JSON:${assertion.assertion_id}`,
          };
        }

        const extractedActual = extractNumericPayloadField(
          actualJson,
          assertion.actual.field,
          assertion.unit,
        );
        const extractedRef = extractNumericPayloadField(
          refJson,
          assertion.reference.field,
          refRecord.unit,
        );

        if (!extractedActual) {
          return {
            evidence: null,
            incompleteReason: `MISSING_ACTUAL_FIELD:${assertion.assertion_id}:${assertion.actual.field}`,
          };
        }
        if (!extractedRef) {
          return {
            evidence: null,
            incompleteReason: `MISSING_REFERENCE_FIELD:${assertion.assertion_id}:${assertion.reference.field}`,
          };
        }

        const actualUnit = (extractedActual.unit ?? assertion.unit).trim();
        const refRecordUnit = refRecord.unit.trim();
        const refPayloadUnit = extractedRef.unit?.trim() ?? null;
        const refUnitConflict = Boolean(refPayloadUnit && refRecordUnit && refPayloadUnit !== refRecordUnit);
        const referenceUnit = refUnitConflict
          ? `${refPayloadUnit}!=${refRecordUnit}`
          : (refPayloadUnit ?? refRecordUnit);

        const comparison = evaluateNumericClose({
          actual: extractedActual.value,
          reference: extractedRef.value,
          atol: assertion.atol,
          rtol: assertion.rtol,
          actualUnit,
          referenceUnit,
          expectedUnit: assertion.unit,
        });

        return {
          evidence: {
            assertion_id: assertion.assertion_id,
            producer_id: "portal-verifier",
            target_execution_id: targetExecutionId,
            kind: "numeric.close",
            artifact_path: actualArtifact.relative_path,
            artifact_sha256: actualArtifact.sha256,
            reference_id: refRecord.reference_id,
            expected: {
              value: extractedRef.value,
              unit: refPayloadUnit ?? refRecordUnit,
              reference_sha256: refSha,
              field: assertion.reference.field,
            },
            observed: {
              value: extractedActual.value,
              unit: actualUnit,
              field: assertion.actual.field,
            },
            deviation: {
              max_deviation: comparison.maxDeviation,
              allowed_tolerance: comparison.allowedTolerance,
              worst_index: comparison.worstIndex,
              reason: comparison.reason,
              atol: assertion.atol,
              rtol: assertion.rtol,
              actual_unit: actualUnit,
              reference_unit: refPayloadUnit ?? refRecordUnit,
              assertion_unit: assertion.unit,
            },
            passed: comparison.passed,
            observed_at: now,
          },
          incompleteReason: null,
        };
      };

      if (version) {
        const handledIds = new Set<string>();
        for (const assertion of version.manifest.assertions) {
          if (assertion.kind === "numeric.close") {
            if (req.status === "completed") {
              handledIds.add(assertion.assertion_id);
              // Unconditionally verify numeric.close against uploaded attempt artifacts and approved reference_artifacts.
              const res = evaluateNumericAssertionFromArtifacts(assertion);
              if (res.evidence) {
                finalEvidenceItems.push(res.evidence);
              }
              if (res.incompleteReason) {
                portalIncompleteReasons.push(res.incompleteReason);
              }
              continue;
            }
          } else if (assertion.kind === "solver.completed" && req.status === "completed") {
            handledIds.add(assertion.assertion_id);
            const workerEv = workerEvidenceByAssertion.get(assertion.assertion_id);
            const hasExecId = Boolean(targetExecutionId && targetExecutionId.trim().length > 0);
            const requestedProf = String(attempt.requested_profile);
            const resolvedProf = req.resolved_profile?.trim() ?? "";

            if (
              workerEv &&
              workerEv.target_execution_id &&
              targetExecutionId &&
              workerEv.target_execution_id !== targetExecutionId
            ) {
              portalIncompleteReasons.push(
                `TARGET_EXECUTION_MISMATCH:${assertion.assertion_id}`,
              );
              continue;
            }

            if (!hasExecId) {
              portalIncompleteReasons.push(`MISSING_TARGET_EXECUTION_ID:${assertion.assertion_id}`);
              continue;
            }

            if (!resolvedProf) {
              portalIncompleteReasons.push(`MISSING_RESOLVED_PROFILE:${assertion.assertion_id}`);
              continue;
            }

            const workerSolverProof =
              workerEv !== undefined &&
              workerEv.kind === "solver.completed" &&
              typeof workerEv.producer_id === "string" &&
              workerEv.producer_id.trim().length > 0 &&
              workerEv.passed === true;
            const solverDone = req.solver_completed === true || workerSolverProof;
            if (req.solver_completed === undefined && !workerEv) {
              portalIncompleteReasons.push(`MISSING_SOLVER_COMPLETION_PROOF:${assertion.assertion_id}`);
              continue;
            }

            const expectedProfileMatches =
              !assertion.expected_profile || resolvedProf === assertion.expected_profile;
            const gpuFallbackBlocked =
              !profileRequiresGpu(requestedProf) || profileRequiresGpu(resolvedProf);
            const profileMatches = expectedProfileMatches && gpuFallbackBlocked;

            finalEvidenceItems.push({
              assertion_id: assertion.assertion_id,
              producer_id: "portal-verifier",
              target_execution_id: targetExecutionId,
              kind: "solver.completed",
              artifact_path: workerEv?.artifact_path ?? null,
              artifact_sha256: workerEv?.artifact_sha256 ?? null,
              reference_id: null,
              expected: {
                completed: true,
                ...(assertion.expected_profile ? { profile: assertion.expected_profile } : {}),
                ...(profileRequiresGpu(requestedProf) ? { requires_gpu: true } : {}),
              },
              observed: {
                completed: solverDone,
                profile: resolvedProf,
                exit_code: req.solver_exit_code ?? null,
                target_execution_id: targetExecutionId,
              },
              deviation: profileMatches
                ? solverDone
                  ? null
                  : { reason: "SOLVER_NOT_COMPLETED" }
                : {
                    reason: !gpuFallbackBlocked ? "GPU_FALLBACK_FORBIDDEN" : "PROFILE_MISMATCH",
                    expected_profile: assertion.expected_profile ?? requestedProf,
                    resolved_profile: resolvedProf,
                  },
              passed: solverDone && profileMatches,
              observed_at: now,
            });
            continue;
          } else if (
            (assertion.kind === "ui.visible" ||
              assertion.kind === "ui.text" ||
              assertion.kind === "ui.value") &&
            req.status === "completed"
          ) {
            const workerEv = workerEvidenceByAssertion.get(assertion.assertion_id);
            if (!workerEv) {
              continue;
            }
            handledIds.add(assertion.assertion_id);

            const producerId =
              typeof workerEv.producer_id === "string" ? workerEv.producer_id.trim() : "";
            if (!producerId) {
              portalIncompleteReasons.push(`MISSING_EVIDENCE_PRODUCER:${assertion.assertion_id}`);
              continue;
            }

            if (
              workerEv.target_execution_id &&
              targetExecutionId &&
              workerEv.target_execution_id !== targetExecutionId
            ) {
              portalIncompleteReasons.push(
                `TARGET_EXECUTION_MISMATCH:${assertion.assertion_id}`,
              );
              continue;
            }

            if (workerEv.artifact_path) {
              const linkedArt = findAttemptArtifact(workerEv.artifact_path);
              if (!linkedArt) {
                portalIncompleteReasons.push(
                  `MISSING_EVIDENCE_ARTIFACT:${assertion.assertion_id}:${workerEv.artifact_path}`,
                );
                continue;
              }
              if (workerEv.artifact_sha256 && linkedArt.sha256 !== workerEv.artifact_sha256) {
                portalIncompleteReasons.push(
                  `EVIDENCE_ARTIFACT_SHA_MISMATCH:${assertion.assertion_id}`,
                );
                continue;
              }
            }

            if (workerEv.kind !== assertion.kind) {
              finalEvidenceItems.push({
                ...workerEv,
                producer_id: producerId,
                expected: assertion.expected,
                deviation: {
                  reason: "ASSERTION_KIND_MISMATCH",
                  expected_kind: assertion.kind,
                  observed_kind: workerEv.kind,
                },
                passed: false,
              });
              continue;
            }

            let observedValid = false;
            let matchesExpected = false;
            if (assertion.kind === "ui.visible") {
              if (typeof workerEv.observed === "boolean") {
                observedValid = true;
                matchesExpected = workerEv.observed === assertion.expected;
              }
            } else if (assertion.kind === "ui.text") {
              if (typeof workerEv.observed === "string") {
                observedValid = true;
                matchesExpected = workerEv.observed.includes(assertion.expected);
              }
            } else if (assertion.kind === "ui.value") {
              if (
                typeof workerEv.observed === "string" ||
                (typeof workerEv.observed === "number" && Number.isFinite(workerEv.observed))
              ) {
                observedValid = true;
                if (typeof assertion.expected === "number") {
                  matchesExpected =
                    typeof workerEv.observed === "number"
                      ? workerEv.observed === assertion.expected
                      : workerEv.observed === String(assertion.expected);
                } else {
                  matchesExpected = String(workerEv.observed) === assertion.expected;
                }
              }
            }

            if (!observedValid) {
              portalIncompleteReasons.push(`INVALID_OBSERVED_VALUE:${assertion.assertion_id}`);
              continue;
            }

            const verifiedPassed = matchesExpected && workerEv.passed === true;
            finalEvidenceItems.push({
              ...workerEv,
              producer_id: producerId,
              expected: assertion.expected,
              deviation: verifiedPassed
                ? null
                : (workerEv.deviation ?? {
                    reason: "OBSERVED_VALUE_MISMATCH",
                    expected: assertion.expected,
                    observed: workerEv.observed,
                  }),
              passed: verifiedPassed,
            });
            continue;
          }

          const workerEv = workerEvidenceByAssertion.get(assertion.assertion_id);
          if (workerEv) {
            handledIds.add(assertion.assertion_id);
            finalEvidenceItems.push(workerEv);
          }
        }

        // Preserve any extra non-manifest evidence items submitted by observer/worker
        for (const extra of workerEvidenceList) {
          if (!handledIds.has(extra.assertion_id)) {
            finalEvidenceItems.push(extra);
          }
        }
      } else {
        finalEvidenceItems.push(...workerEvidenceList);
      }

      const persistedEvidence: AttemptEvidenceRecord[] = [];
      for (const ev of finalEvidenceItems) {
        const evidenceId = `ev_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
        const observedAt = ev.observed_at ?? now;
        const evTargetExecId = ev.target_execution_id ?? targetExecutionId;
        this.db
          .prepare(
            `INSERT INTO attempt_evidence (
              evidence_id, attempt_id, assertion_id, producer_id,
              target_execution_id, kind, artifact_path, artifact_sha256,
              reference_id, expected_json, observed_json, deviation_json,
              passed, observed_at, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
          )
          .run(
            evidenceId,
            attemptId,
            ev.assertion_id,
            ev.producer_id,
            evTargetExecId,
            ev.kind,
            ev.artifact_path ?? null,
            ev.artifact_sha256 ?? null,
            ev.reference_id ?? null,
            JSON.stringify(ev.expected ?? null),
            JSON.stringify(ev.observed ?? null),
            ev.deviation ? JSON.stringify(ev.deviation) : null,
            ev.passed === true ? 1 : 0,
            observedAt,
            now,
          );
        persistedEvidence.push({
          evidence_id: evidenceId,
          attempt_id: attemptId,
          assertion_id: ev.assertion_id,
          producer_id: ev.producer_id,
          target_execution_id: evTargetExecId,
          kind: ev.kind,
          artifact_path: ev.artifact_path ?? null,
          artifact_sha256: ev.artifact_sha256 ?? null,
          reference_id: ev.reference_id ?? null,
          expected: ev.expected ?? null,
          observed: ev.observed ?? null,
          deviation: ev.deviation ?? null,
          passed: ev.passed === true,
          observed_at: observedAt,
        });
      }

      const requiresSolver =
        version !== null &&
        (version.mode === "solver_headless" ||
          (version.mode === "ui" && version.ui_scope === "interface_and_solver"));

      let telemetryComplete: boolean | null = null;
      let persistedTelemetry: AttemptTelemetrySummary | null = null;

      if (req.telemetry || (requiresSolver && req.status === "completed")) {
        const requestedProfileForTelemetry = String(attempt.requested_profile);
        const completeness = evaluateTelemetryCompleteness(
          requestedProfileForTelemetry,
          req.telemetry ?? null,
          req.solver_duration_ms ??
            (attempt.solver_duration_ms === null ? null : Number(attempt.solver_duration_ms)),
        );
        let computedComplete = completeness.complete;
        const t = req.telemetry;

        if (
          t?.target_execution_id &&
          targetExecutionId &&
          t.target_execution_id !== targetExecutionId
        ) {
          computedComplete = false;
          portalIncompleteReasons.push("TELEMETRY_EXECUTION_MISMATCH");
        }
        if (t?.telemetry_jsonl_path && t.telemetry_jsonl_sha256) {
          const uploadedTel = findAttemptArtifact(t.telemetry_jsonl_path);
          if (uploadedTel && uploadedTel.sha256 !== t.telemetry_jsonl_sha256) {
            computedComplete = false;
            portalIncompleteReasons.push("TELEMETRY_JSONL_SHA_MISMATCH");
          }
        }

        telemetryComplete = computedComplete;
        const gpuDevices: readonly GpuDeviceTelemetrySummary[] = Array.isArray(t?.gpu_devices)
          ? t.gpu_devices
          : [];
        const telemetrySummary: AttemptTelemetrySummary = {
          attempt_id: attemptId,
          target_execution_id: t?.target_execution_id ?? targetExecutionId,
          requested_profile: requestedProfileForTelemetry,
          resolved_profile: t?.resolved_profile ?? req.resolved_profile ?? null,
          telemetry_profile_version: t?.telemetry_profile_version ?? completeness.profile.version,
          telemetry_complete: computedComplete,
          missing_required_metrics: completeness.missingRequiredMetrics,
          cpu_time_s: t?.cpu_time_s ?? null,
          cpu_avg_pct: t?.cpu_avg_pct ?? null,
          cpu_peak_pct: t?.cpu_peak_pct ?? null,
          ram_peak_bytes: t?.ram_peak_bytes ?? null,
          gpu_device_id: t?.gpu_device_id ?? null,
          gpu_driver_version: t?.gpu_driver_version ?? null,
          gpu_avg_util_pct: t?.gpu_avg_util_pct ?? null,
          gpu_peak_util_pct: t?.gpu_peak_util_pct ?? null,
          vram_peak_bytes: t?.vram_peak_bytes ?? null,
          gpu_devices: gpuDevices,
          telemetry_jsonl_path: t?.telemetry_jsonl_path ?? null,
          telemetry_jsonl_sha256: t?.telemetry_jsonl_sha256 ?? null,
          recorded_at: now,
        };
        persistedTelemetry = telemetrySummary;

        this.db
          .prepare(
            `INSERT OR REPLACE INTO attempt_telemetry_summary (
              attempt_id, target_execution_id, requested_profile, resolved_profile,
              telemetry_profile_version, telemetry_complete, missing_required_metrics_json,
              cpu_time_s, cpu_avg_pct, cpu_peak_pct, ram_peak_bytes,
              gpu_device_id, gpu_driver_version, gpu_avg_util_pct, gpu_peak_util_pct,
              vram_peak_bytes, gpu_devices_json, telemetry_jsonl_path, telemetry_jsonl_sha256, recorded_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
          )
          .run(
            telemetrySummary.attempt_id,
            telemetrySummary.target_execution_id,
            telemetrySummary.requested_profile,
            telemetrySummary.resolved_profile,
            telemetrySummary.telemetry_profile_version,
            telemetrySummary.telemetry_complete ? 1 : 0,
            JSON.stringify(telemetrySummary.missing_required_metrics),
            telemetrySummary.cpu_time_s,
            telemetrySummary.cpu_avg_pct,
            telemetrySummary.cpu_peak_pct,
            telemetrySummary.ram_peak_bytes,
            telemetrySummary.gpu_device_id,
            telemetrySummary.gpu_driver_version,
            telemetrySummary.gpu_avg_util_pct,
            telemetrySummary.gpu_peak_util_pct,
            telemetrySummary.vram_peak_bytes,
            JSON.stringify(gpuDevices),
            telemetrySummary.telemetry_jsonl_path,
            telemetrySummary.telemetry_jsonl_sha256,
            telemetrySummary.recorded_at,
          );
      }

      const requestedShaAtComplete =
        typeof attempt.requested_commit_sha === "string" && attempt.requested_commit_sha.trim().length > 0
          ? attempt.requested_commit_sha.trim().toLowerCase()
          : null;
      const reportedCompleteSha =
        typeof (req.executed_commit_sha ?? req.target_commit) === "string" &&
        String(req.executed_commit_sha ?? req.target_commit).trim().length > 0
          ? String(req.executed_commit_sha ?? req.target_commit).trim().toLowerCase()
          : null;
      const effectiveExecutedSha =
        reportedCompleteSha ??
        (typeof attempt.executed_commit_sha === "string" && attempt.executed_commit_sha.trim().length > 0
          ? attempt.executed_commit_sha.trim().toLowerCase()
          : null);
      const hasCommitMismatch =
        Boolean(Number(attempt.commit_mismatch ?? 0)) ||
        Boolean(
          requestedShaAtComplete &&
            effectiveExecutedSha &&
            requestedShaAtComplete !== effectiveExecutedSha,
        );

      let finalVerdict: Verdict;
      let evaluationReasons: string[] = [...portalIncompleteReasons];
      if (hasCommitMismatch) {
        evaluationReasons.push(
          `COMMIT_SHA_MISMATCH:requested=${requestedShaAtComplete ?? "unknown"}:executed=${effectiveExecutedSha ?? "unknown"}`,
        );
      }
      if (req.status === "cancelled") {
        finalVerdict = "cancelled";
      } else if (hasCommitMismatch) {
        finalVerdict = "infra_error";
      } else if (req.verdict === "infra_error" || req.verdict === "timed_out") {
        finalVerdict = req.verdict;
      } else if (version) {
        const evaluation = evaluateAttemptVerdict({
          mode: version.mode,
          uiScope: version.ui_scope,
          requiredAssertionIds: version.manifest.assertions.map((a) => a.assertion_id),
          evidence: persistedEvidence.map((e) => ({
            assertion_id: e.assertion_id,
            passed: e.passed === true,
          })),
          targetExecutionId,
          telemetryComplete,
        });
        evaluationReasons = Array.from(
          new Set([
            ...portalIncompleteReasons,
            ...(hasCommitMismatch
              ? [
                  `COMMIT_SHA_MISMATCH:requested=${requestedShaAtComplete ?? "unknown"}:executed=${effectiveExecutedSha ?? "unknown"}`,
                ]
              : []),
            ...evaluation.reasons,
          ]),
        );
        if (req.status === "failed") {
          finalVerdict = req.verdict === "incomplete" ? "incomplete" : "failed";
        } else if (
          (req.verdict === "failed" || req.verdict === "incomplete") &&
          evaluation.verdict === "passed"
        ) {
          finalVerdict = req.verdict;
        } else if (portalIncompleteReasons.length > 0 && evaluation.verdict === "passed") {
          finalVerdict = "incomplete";
        } else {
          finalVerdict = evaluation.verdict;
        }
      } else {
        finalVerdict = req.status === "failed" ? "failed" : "incomplete";
      }

      const numericEvidence = persistedEvidence.filter((e) => e.kind === "numeric.close");
      const physicalVerificationPassed =
        numericEvidence.length > 0 ? numericEvidence.every((e) => e.passed) : null;

      const queuedMs = Date.parse(String(attempt.queued_at));
      const startedMs = attempt.started_at ? Date.parse(String(attempt.started_at)) : null;
      const finishedMs = Date.parse(now);
      const queueDurationMs =
        Number.isFinite(queuedMs) && startedMs !== null && Number.isFinite(startedMs)
          ? Math.max(0, startedMs - queuedMs)
          : null;
      const totalDurationMs =
        startedMs !== null && Number.isFinite(startedMs) && Number.isFinite(finishedMs)
          ? Math.max(0, finishedMs - startedMs)
          : null;

      const certifiedResult: CertifiedAttemptResult = {
        schema_version: "testlab/result-v1",
        lab_run_id: String(attempt.lab_run_id),
        attempt_id: attemptId,
        scenario_id: String(attempt.scenario_id),
        version_id: String(attempt.version_id),
        mode: attempt.mode as ScenarioMode,
        ui_scope: attempt.ui_scope === null ? null : (attempt.ui_scope as UiScope),
        environment_id: String(attempt.environment_id),
        requested_profile: String(attempt.requested_profile),
        resolved_profile:
          req.resolved_profile ??
          (attempt.resolved_profile === null ? null : String(attempt.resolved_profile)),
        target_software_version:
          req.target_software_version ??
          (attempt.target_software_version === null
            ? null
            : String(attempt.target_software_version)),
        target_execution_id: targetExecutionId,
        package_sha256: version?.package_sha256 ?? "",
        status: req.status,
        verdict: finalVerdict,
        verification_reasons: evaluationReasons,
        physical_verification_passed: physicalVerificationPassed,
        telemetry_complete: telemetryComplete,
        solver_duration_ms:
          req.solver_duration_ms ??
          (attempt.solver_duration_ms === null ? null : Number(attempt.solver_duration_ms)),
        total_duration_ms: totalDurationMs,
        queue_duration_ms: queueDurationMs,
        assertions: persistedEvidence,
        telemetry_summary: persistedTelemetry,
        artifacts: uploadedArtifacts,
        certified_at: now,
      };

      const resultBuffer = Buffer.from(JSON.stringify(certifiedResult, null, 2), "utf8");
      const resultArtifactRecord = this.writeAttemptArtifactInternal({
        attemptId,
        relativePath: "result.json",
        contentType: "application/json; charset=utf-8",
        content: resultBuffer,
        producer: "portal",
      });

      const finalResultWithSelf: CertifiedAttemptResult = {
        ...certifiedResult,
        artifacts: [
          ...uploadedArtifacts.filter((a) => a.relative_path !== "result.json"),
          resultArtifactRecord,
        ],
      };
      const finalResultText = JSON.stringify(finalResultWithSelf, null, 2);
      this.writeAttemptArtifactInternal({
        attemptId,
        relativePath: "result.json",
        contentType: "application/json; charset=utf-8",
        content: Buffer.from(finalResultText, "utf8"),
        producer: "portal",
      });

      // If a submitted target job ends with timed_out or infra_error WITHOUT confirmed stop,
      // keep the resource held in `held_reconciling` and fence off the old worker until reconciled.
      const needsReconciliation =
        (finalVerdict === "timed_out" || finalVerdict === "infra_error") &&
        Boolean(targetExecutionId && targetExecutionId.trim().length > 0) &&
        req.target_confirmed_stopped !== true;

      const nextAttemptStatus = needsReconciliation ? "reconciling" : req.status;
      const nextWaitReason = needsReconciliation
        ? `Wymagane uzgodnienie stanu zadania ${targetExecutionId} na celu po werdykcie ${finalVerdict}`
        : null;
      const fencedGeneration = needsReconciliation
        ? Number(attempt.lease_generation) + 1
        : Number(attempt.lease_generation);

      this.db
        .prepare(
          `UPDATE run_attempts
              SET status = ?,
                  verdict = ?,
                  wait_reason = ?,
                  lease_token = NULL,
                  lease_generation = ?,
                  resolved_profile = COALESCE(?, resolved_profile),
                  target_software_version = COALESCE(?, target_software_version),
                  target_commit = COALESCE(?, target_commit),
                  executed_commit_sha = COALESCE(?, executed_commit_sha),
                  commit_mismatch = CASE WHEN ? = 1 THEN 1 ELSE commit_mismatch END,
                  target_execution_id = ?,
                  solver_duration_ms = COALESCE(?, solver_duration_ms),
                  result_json = ?,
                  finished_at = ?,
                  updated_at = ?
            WHERE attempt_id = ?`,
        )
        .run(
          nextAttemptStatus,
          finalVerdict,
          nextWaitReason,
          fencedGeneration,
          req.resolved_profile ?? null,
          req.target_software_version ?? null,
          effectiveExecutedSha,
          effectiveExecutedSha,
          hasCommitMismatch ? 1 : 0,
          targetExecutionId,
          req.solver_duration_ms ?? null,
          finalResultText,
          needsReconciliation ? null : now,
          now,
          attemptId,
        );

      const nextRunStatus = needsReconciliation
        ? "reconciling"
        : req.status === "cancelled"
          ? "cancelled"
          : "completed";
      const cacheEligible =
        !hasCommitMismatch &&
        !Boolean(Number(attempt.target_dirty ?? 0)) &&
        (finalVerdict === "passed" || finalVerdict === "failed");
      const finalValidationKey =
        cacheEligible && version
          ? computeValidationKey({
              commitSha: effectiveExecutedSha ?? requestedShaAtComplete,
              targetDirty: Boolean(Number(attempt.target_dirty ?? 0)),
              scenarioId: String(attempt.scenario_id),
              packageSha256: version.package_sha256,
              requestedProfile: String(attempt.requested_profile),
              environmentId: String(attempt.environment_id),
            })
          : null;
      this.db
        .prepare(
          `UPDATE lab_runs
              SET status = ?,
                  verdict = ?,
                  target_commit = COALESCE(?, target_commit),
                  executed_commit_sha = COALESCE(?, executed_commit_sha),
                  commit_mismatch = CASE WHEN ? = 1 THEN 1 ELSE commit_mismatch END,
                  validation_key = ?,
                  updated_at = ?
            WHERE lab_run_id = ?`,
        )
        .run(
          nextRunStatus,
          finalVerdict,
          effectiveExecutedSha,
          effectiveExecutedSha,
          hasCommitMismatch ? 1 : 0,
          finalValidationKey,
          now,
          String(attempt.lab_run_id),
        );

      if (needsReconciliation) {
        this.db
          .prepare(
            `UPDATE resource_reservations
                SET status = 'held_reconciling'
              WHERE attempt_id = ? AND status = 'active'`,
          )
          .run(attemptId);
      } else {
        this.db
          .prepare(
            `UPDATE resource_reservations
                SET status = 'released', released_at = ?
              WHERE attempt_id = ? AND status IN ('active', 'held_reconciling')`,
          )
          .run(now, attemptId);
      }

      this.db
        .prepare("UPDATE workers SET status = 'online', last_heartbeat_at = ? WHERE worker_id = ?")
        .run(now, req.worker_id);

      // Finalize any still-running worker stages and record the portal verification stage cleanly.
      const terminalFallbackStatus: AttemptStageStatus =
        req.status === "cancelled"
          ? "cancelled"
          : finalVerdict === "passed"
            ? "completed"
            : "failed";
      const runningStages = this.db
        .prepare("SELECT stage_id, started_at FROM attempt_stages WHERE attempt_id = ? AND status = 'running'")
        .all(attemptId) as Array<{ stage_id: string; started_at: string | null }>;
      for (const st of runningStages) {
        const dur = st.started_at ? Math.max(0, Date.parse(now) - Date.parse(st.started_at)) : 0;
        this.db
          .prepare(
            `UPDATE attempt_stages
                SET status = ?, finished_at = ?, duration_ms = ?, updated_at = ?
              WHERE stage_id = ?`,
          )
          .run(terminalFallbackStatus, now, dur, now, st.stage_id);
      }

      const verifyStageStatus: AttemptStageStatus =
        req.status === "cancelled"
          ? "cancelled"
          : finalVerdict === "passed"
            ? "completed"
            : "failed";
      const verifySummary =
        evaluationReasons.length > 0
          ? `Werdykt: ${finalVerdict} (${evaluationReasons.join(", ")})`
          : `Werdykt portalu: ${finalVerdict} (${persistedEvidence.filter((e) => e.passed).length}/${persistedEvidence.length} asercji OK)`;

      this.db
        .prepare(
          `UPDATE attempt_stages
              SET status = ?,
                  summary = ?,
                  started_at = COALESCE(started_at, ?),
                  finished_at = ?,
                  duration_ms = COALESCE(duration_ms, 0),
                  updated_at = ?
            WHERE attempt_id = ? AND stage_key = 'verification'`,
        )
        .run(verifyStageStatus, verifySummary, now, now, now, attemptId);

      const verifyLines: string[] = [
        `[PORTAL VERIFIER] Certyfikacja próby ${attemptId} (${String(attempt.version_id)})`,
        `  status=${nextAttemptStatus} · verdict=${finalVerdict} · profile=${certifiedResult.resolved_profile ?? certifiedResult.requested_profile}`,
        `  assertions=${persistedEvidence.filter((e) => e.passed).length}/${persistedEvidence.length} passed · telemetry=${telemetryComplete === null ? "n/a" : telemetryComplete ? "complete" : "incomplete"}`,
      ];
      if (evaluationReasons.length > 0) {
        verifyLines.push(`  reasons=${evaluationReasons.join(", ")}`);
      }
      if (req.message) {
        verifyLines.push(`  worker_note=${req.message}`);
      }
      const vLogStmt = this.db.prepare(
        `INSERT INTO attempt_logs (attempt_id, stage_key, stream, line, created_at)
         VALUES (?, 'verification', 'verify', ?, ?)`,
      );
      for (const line of verifyLines) {
        vLogStmt.run(attemptId, line, now);
      }

      this.appendEventInternal({
        lab_run_id: String(attempt.lab_run_id),
        attempt_id: attemptId,
        level: finalVerdict === "passed" ? "info" : "warn",
        source: "verifier",
        event_type: needsReconciliation ? "attempt.reconciling_required" : "attempt.completed",
        message:
          req.message ??
          (needsReconciliation
            ? `Próba ${attemptId} (${finalVerdict}) wstrzymała zasób w stanie held_reconciling do potwierdzenia zatrzymania ${targetExecutionId}.`
            : `Zakończono próbę ${attemptId} ze statusem ${req.status} i werdyktem ${finalVerdict}.`),
        payload: {
          status: nextAttemptStatus,
          verdict: finalVerdict,
          target_execution_id: targetExecutionId,
          needs_reconciliation: needsReconciliation,
          verification_reasons: evaluationReasons,
        },
      });

      if (!needsReconciliation) {
        this.updateQualificationsForRunInternal(String(attempt.lab_run_id), finalVerdict, now);
      }

      return String(attempt.lab_run_id);
    });

    this.advancePipelineRunsForRun(labRunId);
    this.advanceSuiteRunsForRun(labRunId);

    const run = this.getRun(labRunId);
    if (!run) throw new NotFoundError(`Nie znaleziono wykonania '${labRunId}'.`);
    this.emitStream("run.updated", { run }, { lab_run_id: labRunId, attempt_id: attemptId });
    return run;
  }

  reconcileAttempt(attemptId: string, input: ReconcileAttemptInput): LabRunRecord {
    const allowedStates = new Set(["stopped", "completed", "failed", "not_started"]);
    if (!allowedStates.has(input.confirmed_target_state)) {
      throw new ValidationError(
        "confirmed_target_state musi mieć wartość 'stopped', 'completed', 'failed' albo 'not_started'.",
        [
          {
            field: "confirmed_target_state",
            code: "INVALID_CONFIRMED_TARGET_STATE",
            message: "Dozwolone stany potwierdzenia na celu: stopped, completed, failed, not_started.",
          },
        ],
      );
    }

    const actorRole: ActorRole = input.actor_role ?? "operator";
    if (actorRole !== "operator" && actorRole !== "activator" && actorRole !== "admin") {
      throw new ForbiddenError(
        `Rola '${actorRole}' nie ma uprawnień do uzgadniania i zwalniania rezerwacji zasobu.`,
      );
    }
    const actor =
      typeof input.actor === "string" && input.actor.trim().length > 0
        ? input.actor.trim()
        : "operator";

    const labRunId = this.runInTransaction(() => {
      const now = nowIso();
      this.transitionExpiredLeasesToReconciling(now);

      const attempt = this.db
        .prepare("SELECT * FROM run_attempts WHERE attempt_id = ?")
        .get(attemptId) as Record<string, unknown> | undefined;
      if (!attempt) {
        throw new NotFoundError(`Nie znaleziono próby '${attemptId}'.`);
      }
      if (String(attempt.status) !== "reconciling") {
        throw new ConflictError(
          `Próba '${attemptId}' nie znajduje się w stanie uzgadniania (bieżący stan: '${String(attempt.status)}').`,
          "ATTEMPT_NOT_RECONCILING",
        );
      }

      const prevGen = Number(attempt.lease_generation);
      const fencedGen = prevGen + 1;
      const existingVerdict = attempt.verdict === null ? null : (attempt.verdict as Verdict);
      const finalVerdict: Verdict =
        existingVerdict === "timed_out" || existingVerdict === "infra_error"
          ? existingVerdict
          : "incomplete";
      const targetExecId =
        input.target_execution_id !== undefined
          ? input.target_execution_id
          : attempt.target_execution_id === null
            ? null
            : String(attempt.target_execution_id);

      this.db
        .prepare(
          `UPDATE run_attempts
              SET status = 'failed',
                  verdict = ?,
                  wait_reason = NULL,
                  lease_token = NULL,
                  lease_generation = ?,
                  target_execution_id = ?,
                  finished_at = COALESCE(finished_at, ?),
                  updated_at = ?
            WHERE attempt_id = ?`,
        )
        .run(finalVerdict, fencedGen, targetExecId, now, now, attemptId);

      this.db
        .prepare(
          `UPDATE lab_runs
              SET status = 'completed', verdict = ?, updated_at = ?
            WHERE lab_run_id = ?`,
        )
        .run(finalVerdict, now, String(attempt.lab_run_id));

      this.db
        .prepare(
          `UPDATE resource_reservations
              SET status = 'released', released_at = ?
            WHERE attempt_id = ? AND status IN ('active', 'held_reconciling')`,
        )
        .run(now, attemptId);

      if (attempt.claimed_by_worker_id) {
        this.db
          .prepare("UPDATE workers SET status = 'online' WHERE worker_id = ? AND status = 'busy'")
          .run(String(attempt.claimed_by_worker_id));
      }

      this.appendEventInternal({
        lab_run_id: String(attempt.lab_run_id),
        attempt_id: attemptId,
        level: "info",
        source: "portal",
        event_type: "attempt.reconciled",
        message: `Uzgodniono stan próby ${attemptId} (cel: ${input.confirmed_target_state}, odcięto gen ${prevGen} -> ${fencedGen}) i zwolniono rezerwację zasobu.`,
        payload: {
          confirmed_target_state: input.confirmed_target_state,
          actor,
          actor_role: actorRole,
          previous_lease_generation: prevGen,
          fenced_lease_generation: fencedGen,
          target_execution_id: targetExecId,
          verdict: finalVerdict,
          note: input.note ?? null,
        },
      });

      this.updateQualificationsForRunInternal(String(attempt.lab_run_id), finalVerdict, now);
      return String(attempt.lab_run_id);
    });

    const run = this.getRun(labRunId);
    if (!run) throw new NotFoundError(`Nie znaleziono wykonania '${labRunId}'.`);
    return run;
  }

  private updateQualificationsForRunInternal(
    labRunId: string,
    finalVerdict: Verdict,
    now: string,
  ): void {
    const runningQuals = this.db
      .prepare("SELECT * FROM version_qualifications WHERE status = 'running'")
      .all() as Record<string, unknown>[];

    for (const q of runningQuals) {
      const runIds = JSON.parse(String(q.run_ids_json)) as string[];
      if (!runIds.includes(labRunId)) continue;

      const qualificationId = String(q.qualification_id);
      const versionId = String(q.version_id);
      const requiredPasses = Number(q.required_passes);
      let completedPasses = Number(q.completed_passes);
      let failedRuns = Number(q.failed_runs);

      if (finalVerdict === "passed") {
        completedPasses += 1;
      } else {
        failedRuns += 1;
      }

      if (failedRuns > 0) {
        this.db
          .prepare(
            `UPDATE version_qualifications
                SET completed_passes = ?, failed_runs = ?, status = 'rejected', finished_at = ?
              WHERE qualification_id = ?`,
          )
          .run(completedPasses, failedRuns, now, qualificationId);
        this.db
          .prepare(
            `UPDATE scenario_versions
                SET qualification_status = 'rejected'
              WHERE version_id = ?`,
          )
          .run(versionId);
        // Cancel remaining queued sibling runs for this failed qualification.
        for (const siblingId of runIds) {
          if (siblingId === labRunId) continue;
          this.db
            .prepare(
              `UPDATE run_attempts
                  SET status = 'cancelled', verdict = 'cancelled',
                      wait_reason = 'Anulowano po niepowodzeniu wcześniejszej próby kwalifikacji',
                      finished_at = ?, updated_at = ?
                WHERE lab_run_id = ? AND status = 'queued'`,
            )
            .run(now, now, siblingId);
          this.db
            .prepare(
              `UPDATE lab_runs
                  SET status = 'cancelled', verdict = 'cancelled', cancel_requested_at = ?, updated_at = ?
                WHERE lab_run_id = ? AND status = 'queued'`,
            )
            .run(now, now, now, siblingId);
        }
      } else if (completedPasses >= requiredPasses) {
        this.db
          .prepare(
            `UPDATE version_qualifications
                SET completed_passes = ?, failed_runs = ?, status = 'qualified', finished_at = ?
              WHERE qualification_id = ?`,
          )
          .run(completedPasses, failedRuns, now, qualificationId);
        this.db
          .prepare(
            `UPDATE scenario_versions
                SET qualification_status = 'qualified'
              WHERE version_id = ?`,
          )
          .run(versionId);
      } else {
        this.db
          .prepare(
            `UPDATE version_qualifications
                SET completed_passes = ?, failed_runs = ?
              WHERE qualification_id = ?`,
          )
          .run(completedPasses, failedRuns, qualificationId);
      }
    }
  }

  private expireAuthoringSessionsInternal(now: string): void {
    this.db
      .prepare(
        `UPDATE authoring_sessions
            SET status = 'expired', finished_at = COALESCE(finished_at, ?)
          WHERE status = 'active' AND expires_at <= ?`,
      )
      .run(now, now);
  }

  private mapAuthoringSession(row: Record<string, unknown>): AuthoringSessionRecord {
    const sessionId = String(row.session_id);
    const actionRows = this.db
      .prepare("SELECT * FROM authoring_session_actions WHERE session_id = ? ORDER BY seq ASC")
      .all(sessionId) as Record<string, unknown>[];
    const actions: AuthoringSessionActionRecord[] = actionRows.map((a) => ({
      action_id: String(a.action_id),
      session_id: sessionId,
      seq: Number(a.seq),
      action_type: String(a.action_type),
      selector_or_command: a.selector_or_command === null ? null : String(a.selector_or_command),
      observed_effect: String(a.observed_effect),
      payload: JSON.parse(String(a.payload_json)) as Record<string, unknown>,
      created_at: String(a.created_at),
    }));
    return {
      session_id: sessionId,
      scenario_id: String(row.scenario_id),
      mode: row.mode as ScenarioMode,
      ui_scope: row.ui_scope === null ? null : (row.ui_scope as UiScope),
      environment_id: String(row.environment_id),
      client_id: row.client_id as AuthoringClientId,
      author: String(row.author),
      status: row.status as AuthoringSessionRecord["status"],
      max_actions: Number(row.max_actions),
      actions_used: Number(row.actions_used),
      timeout_s: Number(row.timeout_s),
      expires_at: String(row.expires_at),
      evidence_ids: JSON.parse(String(row.evidence_ids_json)) as string[],
      actions,
      created_at: String(row.created_at),
      finished_at: row.finished_at === null ? null : String(row.finished_at),
    };
  }

  startAuthoringSession(input: {
    readonly scenario_id: string;
    readonly environment_id?: string | null;
    readonly client_id?: AuthoringClientId;
    readonly author?: string;
    readonly max_actions?: number;
    readonly timeout_s?: number;
  }): AuthoringSessionRecord {
    const scenario = this.getScenario(input.scenario_id);
    if (!scenario) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${input.scenario_id}'.`);
    }
    const clientId: AuthoringClientId =
      input.client_id === "codex" || input.client_id === "gemini" ? input.client_id : "portal";
    const envs = this.listEnvironments();
    const resolvedEnv = input.environment_id
      ? envs.find((e) => e.environment_id === input.environment_id)
      : envs.find((e) => e.supported_modes.includes(scenario.mode));
    if (!resolvedEnv || !resolvedEnv.supported_modes.includes(scenario.mode)) {
      throw new ValidationError("Środowisko sesji demonstracji nie obsługuje trybu scenariusza.");
    }
    const maxActions =
      typeof input.max_actions === "number" && Number.isInteger(input.max_actions) && input.max_actions >= 1 && input.max_actions <= 200
        ? input.max_actions
        : 25;
    const timeoutS =
      typeof input.timeout_s === "number" && Number.isInteger(input.timeout_s) && input.timeout_s >= 10 && input.timeout_s <= 3600
        ? input.timeout_s
        : 600;
    const author =
      typeof input.author === "string" && input.author.trim().length > 0
        ? input.author.trim()
        : clientId;

    const sessionId = this.runInTransaction(() => {
      const now = nowIso();
      this.transitionExpiredLeasesToReconciling(now);
      this.expireAuthoringSessionsInternal(now);

      const reqResources = requiredResourcesForExecution(scenario.mode, scenario.ui_scope);
      for (const resKind of reqResources) {
        const busyRun = this.db
          .prepare(
            `SELECT attempt_id FROM resource_reservations
              WHERE environment_id = ? AND resource_kind = ? AND status IN ('active', 'held_reconciling')
              LIMIT 1`,
          )
          .get(resolvedEnv.environment_id, resKind) as { attempt_id: string } | undefined;
        if (busyRun) {
          throw new ConflictError(
            `Zasób ${resKind} w środowisku ${resolvedEnv.environment_id} jest zajęty przez próbę ${busyRun.attempt_id}.`,
            "RESOURCE_BUSY",
          );
        }
        const busySession = this.db
          .prepare(
            `SELECT session_id, mode, ui_scope FROM authoring_sessions
              WHERE environment_id = ? AND status = 'active' AND expires_at > ?
              LIMIT 1`,
          )
          .get(resolvedEnv.environment_id, now) as
          | { session_id: string; mode: ScenarioMode; ui_scope: UiScope | null }
          | undefined;
        if (
          busySession &&
          requiredResourcesForExecution(busySession.mode, busySession.ui_scope).includes(resKind)
        ) {
          throw new ConflictError(
            `Zasób ${resKind} w środowisku ${resolvedEnv.environment_id} jest zajęty przez sesję ${busySession.session_id}.`,
            "RESOURCE_BUSY",
          );
        }
      }

      const id = `auth_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
      const expiresAt = addSecondsIso(timeoutS);
      this.db
        .prepare(
          `INSERT INTO authoring_sessions (
            session_id, scenario_id, mode, ui_scope, environment_id, client_id,
            author, status, max_actions, actions_used, timeout_s, expires_at,
            evidence_ids_json, created_at, finished_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, 'active', ?, 0, ?, ?, '[]', ?, NULL)`,
        )
        .run(
          id,
          scenario.scenario_id,
          scenario.mode,
          scenario.ui_scope,
          resolvedEnv.environment_id,
          clientId,
          author,
          maxActions,
          timeoutS,
          expiresAt,
          now,
        );
      return id;
    });

    return this.getAuthoringSession(sessionId)!;
  }

  recordAuthoringSessionAction(
    sessionId: string,
    input: {
      readonly action_type: string;
      readonly selector_or_command?: string | null;
      readonly observed_effect: string;
      readonly payload?: Record<string, unknown>;
    },
  ): AuthoringSessionRecord {
    const actionType = typeof input.action_type === "string" ? input.action_type.trim() : "";
    const observedEffect =
      typeof input.observed_effect === "string" ? input.observed_effect.trim() : "";
    if (!actionType || !observedEffect) {
      throw new ValidationError("Akcja demonstracji wymaga pól action_type oraz observed_effect.");
    }

    this.runInTransaction(() => {
      const now = nowIso();
      this.expireAuthoringSessionsInternal(now);
      const row = this.db
        .prepare("SELECT * FROM authoring_sessions WHERE session_id = ?")
        .get(sessionId) as Record<string, unknown> | undefined;
      if (!row) {
        throw new NotFoundError(`Nie znaleziono sesji demonstracji '${sessionId}'.`);
      }
      if (row.status !== "active") {
        throw new ConflictError(
          `Sesja demonstracji '${sessionId}' nie jest aktywna (stan: ${String(row.status)}).`,
          "SESSION_NOT_ACTIVE",
        );
      }

      const mode = row.mode as ScenarioMode;
      const uiScope = row.ui_scope === null ? null : (row.ui_scope as UiScope);
      const isUiAction = actionType.startsWith("ui.");
      const isSolverAction = actionType.startsWith("solver.");
      if (mode === "solver_headless" && !isSolverAction) {
        throw new ValidationError("Sesja solver_headless dopuszcza wyłącznie operacje 'solver.*'.");
      }
      if (mode === "ui" && uiScope === "interface_only" && !isUiAction) {
        throw new ValidationError("Sesja ui (interface_only) dopuszcza wyłącznie operacje 'ui.*'.");
      }
      if (mode === "ui" && uiScope === "interface_and_solver" && !isUiAction && !isSolverAction) {
        throw new ValidationError(
          "Sesja ui (interface_and_solver) dopuszcza operacje 'ui.*' lub 'solver.*'.",
        );
      }

      const actionsUsed = Number(row.actions_used);
      const maxActions = Number(row.max_actions);
      const seq = actionsUsed + 1;
      const actionId = `act_${randomUUID().replace(/-/g, "").slice(0, 12)}`;

      this.db
        .prepare(
          `INSERT INTO authoring_session_actions (
            action_id, session_id, seq, action_type, selector_or_command,
            observed_effect, payload_json, created_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
        )
        .run(
          actionId,
          sessionId,
          seq,
          actionType,
          input.selector_or_command ?? null,
          observedEffect,
          JSON.stringify(input.payload ?? {}),
          now,
        );

      const evidenceIds = JSON.parse(String(row.evidence_ids_json)) as string[];
      evidenceIds.push(actionId);
      const exhausted = seq >= maxActions;

      this.db
        .prepare(
          `UPDATE authoring_sessions
              SET actions_used = ?,
                  evidence_ids_json = ?,
                  status = ?,
                  finished_at = ?
            WHERE session_id = ?`,
        )
        .run(
          seq,
          JSON.stringify(evidenceIds),
          exhausted ? "budget_exhausted" : "active",
          exhausted ? now : null,
          sessionId,
        );
    });

    return this.getAuthoringSession(sessionId)!;
  }

  finishAuthoringSession(sessionId: string): AuthoringSessionRecord {
    this.runInTransaction(() => {
      const now = nowIso();
      const row = this.db
        .prepare("SELECT status FROM authoring_sessions WHERE session_id = ?")
        .get(sessionId) as { status: string } | undefined;
      if (!row) {
        throw new NotFoundError(`Nie znaleziono sesji demonstracji '${sessionId}'.`);
      }
      if (row.status === "active") {
        this.db
          .prepare(
            `UPDATE authoring_sessions
                SET status = 'finished', finished_at = ?
              WHERE session_id = ?`,
          )
          .run(now, sessionId);
      }
    });
    return this.getAuthoringSession(sessionId)!;
  }

  getAuthoringSession(sessionId: string): AuthoringSessionRecord | null {
    const now = nowIso();
    this.expireAuthoringSessionsInternal(now);
    const row = this.db
      .prepare("SELECT * FROM authoring_sessions WHERE session_id = ?")
      .get(sessionId) as Record<string, unknown> | undefined;
    return row ? this.mapAuthoringSession(row) : null;
  }

  listAuthoringSessions(scenarioId?: string | null): AuthoringSessionRecord[] {
    const now = nowIso();
    this.expireAuthoringSessionsInternal(now);
    const rows = scenarioId
      ? (this.db
          .prepare(
            "SELECT * FROM authoring_sessions WHERE scenario_id = ? ORDER BY created_at DESC",
          )
          .all(scenarioId) as Record<string, unknown>[])
      : (this.db
          .prepare("SELECT * FROM authoring_sessions ORDER BY created_at DESC LIMIT 50")
          .all() as Record<string, unknown>[]);
    return rows.map((r) => this.mapAuthoringSession(r));
  }

  diffScenarioVersions(
    targetVersionId: string,
    againstVersionId?: string | null,
  ): ScenarioVersionDiffRecord {
    const target = this.getVersion(targetVersionId);
    if (!target) {
      throw new NotFoundError(`Nie znaleziono wersji '${targetVersionId}'.`);
    }
    const scenario = this.getScenario(target.scenario_id);
    if (!scenario) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${target.scenario_id}'.`);
    }

    let base: ScenarioVersionRecord | null = null;
    if (againstVersionId && againstVersionId.trim().length > 0) {
      const candidate = this.getVersion(againstVersionId.trim());
      if (!candidate || candidate.scenario_id !== target.scenario_id) {
        throw new NotFoundError(`Wersja bazowa '${againstVersionId}' nie należy do scenariusza.`);
      }
      base = candidate;
    } else if (scenario.active_version_id && scenario.active_version_id !== target.version_id) {
      base = this.getVersion(scenario.active_version_id);
    } else {
      base =
        scenario.versions.find((v) => v.version_number < target.version_number) ?? null;
    }

    const targetPkg = this.readPackageBundle(target.package_sha256);
    const basePkg = base ? this.readPackageBundle(base.package_sha256) : null;

    return buildScenarioVersionDiff({
      target,
      targetEntrypointSource: targetPkg?.files[target.entrypoint] ?? "",
      base,
      baseEntrypointSource: base ? (basePkg?.files[base.entrypoint] ?? "") : "",
    });
  }

  private mapQualification(row: Record<string, unknown>): VersionQualificationRecord {
    return {
      qualification_id: String(row.qualification_id),
      version_id: String(row.version_id),
      scenario_id: String(row.scenario_id),
      package_sha256: String(row.package_sha256),
      environment_id: String(row.environment_id),
      requested_profile: String(row.requested_profile),
      required_passes: Number(row.required_passes),
      completed_passes: Number(row.completed_passes),
      failed_runs: Number(row.failed_runs),
      status: row.status as VersionQualificationRecord["status"],
      run_ids: JSON.parse(String(row.run_ids_json)) as string[],
      requested_by: String(row.requested_by),
      created_at: String(row.created_at),
      finished_at: row.finished_at === null ? null : String(row.finished_at),
    };
  }

  startVersionQualification(
    versionId: string,
    input: {
      readonly environment_id?: string | null;
      readonly requested_profile?: string | null;
      readonly required_passes?: number;
      readonly requested_by?: string;
    } = {},
  ): VersionQualificationRecord {
    const version = this.getVersion(versionId);
    if (!version) {
      throw new NotFoundError(`Nie znaleziono wersji '${versionId}'.`);
    }
    const pkg = this.readPackageBundle(version.package_sha256);
    if (!pkg || !pkg.files[version.entrypoint]) {
      throw new ValidationError(
        `Wersja '${versionId}' nie zawiera pliku wykonawczego '${version.entrypoint}' — najpierw opublikuj pakiet przez testlab publish.`,
      );
    }

    const defaultPasses = version.timeout_s <= 300 ? 3 : 1;
    const requiredPasses =
      typeof input.required_passes === "number" &&
      Number.isInteger(input.required_passes) &&
      input.required_passes >= 1 &&
      input.required_passes <= 5
        ? input.required_passes
        : defaultPasses;
    const requestedBy =
      typeof input.requested_by === "string" && input.requested_by.trim().length > 0
        ? input.requested_by.trim()
        : "verifier";

    const runIds: string[] = [];
    let resolvedEnvId = "";
    let resolvedProfile = "";

    for (let i = 0; i < requiredPasses; i += 1) {
      const { run } = this.enqueueRun({
        scenario_id: version.scenario_id,
        version_id: version.version_id,
        environment_id: input.environment_id ?? undefined,
        requested_profile: input.requested_profile ?? undefined,
        trigger_source: "verification",
        requested_by: requestedBy,
      });
      runIds.push(run.lab_run_id);
      resolvedEnvId = run.environment_id;
      resolvedProfile = run.requested_profile;
    }

    const qualId = `qual_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
    const now = nowIso();
    this.runInTransaction(() => {
      this.db
        .prepare(
          `INSERT INTO version_qualifications (
            qualification_id, version_id, scenario_id, package_sha256,
            environment_id, requested_profile, required_passes,
            completed_passes, failed_runs, status, run_ids_json,
            requested_by, created_at, finished_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, 0, 0, 'running', ?, ?, ?, NULL)`,
        )
        .run(
          qualId,
          version.version_id,
          version.scenario_id,
          version.package_sha256,
          resolvedEnvId,
          resolvedProfile,
          requiredPasses,
          JSON.stringify(runIds),
          requestedBy,
          now,
        );
      this.db
        .prepare("UPDATE scenario_versions SET qualification_status = 'pending_verification' WHERE version_id = ?")
        .run(version.version_id);
    });

    return this.listVersionQualifications(version.version_id).find(
      (q) => q.qualification_id === qualId,
    )!;
  }

  listVersionQualifications(versionId: string): VersionQualificationRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM version_qualifications WHERE version_id = ? ORDER BY created_at DESC")
      .all(versionId) as Record<string, unknown>[];
    return rows.map((r) => this.mapQualification(r));
  }

  private mapActivation(row: Record<string, unknown>): VersionActivationRecord {
    return {
      activation_id: String(row.activation_id),
      scenario_id: String(row.scenario_id),
      version_id: String(row.version_id),
      previous_version_id:
        row.previous_version_id === null ? null : String(row.previous_version_id),
      action: row.action as VersionActivationRecord["action"],
      actor: String(row.actor),
      actor_role: row.actor_role as ActorRole,
      criteria_changed: Number(row.criteria_changed) === 1,
      reason: row.reason === null ? null : String(row.reason),
      created_at: String(row.created_at),
    };
  }

  listVersionActivations(scenarioId: string): VersionActivationRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM version_activations WHERE scenario_id = ? ORDER BY created_at DESC")
      .all(scenarioId) as Record<string, unknown>[];
    return rows.map((r) => this.mapActivation(r));
  }

  activateScenarioVersion(
    versionId: string,
    input: {
      readonly actor?: string;
      readonly actor_role?: ActorRole;
      readonly expected_previous_version_id?: string | null;
      readonly criteria_review_approved?: boolean;
      readonly reason?: string | null;
    } = {},
  ): { scenario: ScenarioDetailRecord; activation: VersionActivationRecord } {
    const role: ActorRole = input.actor_role ?? "activator";
    if (role !== "activator" && role !== "admin") {
      throw new ForbiddenError(
        `Rola '${role}' nie posiada uprawnień do aktywacji wersji scenariusza.`,
      );
    }

    const version = this.getVersion(versionId);
    if (!version) {
      throw new NotFoundError(`Nie znaleziono wersji '${versionId}'.`);
    }
    if (version.qualification_status !== "qualified") {
      throw new ConflictError(
        `Wersja '${versionId}' nie przeszła kwalifikacji (bieżący stan: '${version.qualification_status}').`,
        "VERSION_NOT_QUALIFIED",
      );
    }

    const scenarioBefore = this.getScenario(version.scenario_id);
    if (!scenarioBefore) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${version.scenario_id}'.`);
    }

    const diff = scenarioBefore.active_version_id
      ? this.diffScenarioVersions(versionId, scenarioBefore.active_version_id)
      : null;
    const criteriaChanged = diff?.criteria_changed ?? false;

    if (criteriaChanged && input.criteria_review_approved !== true) {
      throw new ConflictError(
        "Zmiana kryteriów, wzorca lub tolerancji wymaga jawnego zatwierdzenia przeglądu merytorycznego (criteria_review_approved: true).",
        "CRITERIA_REVIEW_REQUIRED",
      );
    }

    const actor =
      typeof input.actor === "string" && input.actor.trim().length > 0
        ? input.actor.trim()
        : "operator";

    const activationId = this.runInTransaction(() => {
      const currentRow = this.db
        .prepare("SELECT active_version_id FROM scenarios WHERE scenario_id = ?")
        .get(version.scenario_id) as { active_version_id: string | null } | undefined;
      if (!currentRow) {
        throw new NotFoundError(`Nie znaleziono scenariusza '${version.scenario_id}'.`);
      }

      if (
        input.expected_previous_version_id !== undefined &&
        currentRow.active_version_id !== input.expected_previous_version_id
      ) {
        throw new ConflictError(
          `Konflikt aktywnej wersji: oczekiwano '${String(input.expected_previous_version_id)}', bieżąca aktywna to '${String(currentRow.active_version_id)}'. Wymagany ponowny przegląd.`,
          "ACTIVE_VERSION_CONFLICT",
        );
      }

      const now = nowIso();
      const id = `actv_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
      this.db
        .prepare(
          `UPDATE scenarios
              SET active_version_id = ?, status = 'active', updated_at = ?
            WHERE scenario_id = ?`,
        )
        .run(version.version_id, now, version.scenario_id);

      this.db
        .prepare(
          `INSERT INTO version_activations (
            activation_id, scenario_id, version_id, previous_version_id,
            action, actor, actor_role, criteria_changed, reason, created_at
          ) VALUES (?, ?, ?, ?, 'activate', ?, ?, ?, ?, ?)`,
        )
        .run(
          id,
          version.scenario_id,
          version.version_id,
          currentRow.active_version_id,
          actor,
          role,
          criteriaChanged ? 1 : 0,
          input.reason ?? null,
          now,
        );
      return id;
    });

    const updated = this.getScenario(version.scenario_id)!;
    const activation = this.listVersionActivations(version.scenario_id).find(
      (a) => a.activation_id === activationId,
    )!;
    return { scenario: updated, activation };
  }

  rollbackScenarioVersion(
    scenarioId: string,
    input: {
      readonly target_version_id?: string | null;
      readonly expected_previous_version_id?: string | null;
      readonly actor?: string;
      readonly actor_role?: ActorRole;
      readonly reason?: string | null;
    } = {},
  ): { scenario: ScenarioDetailRecord; activation: VersionActivationRecord } {
    const role: ActorRole = input.actor_role ?? "activator";
    if (role !== "activator" && role !== "admin") {
      throw new ForbiddenError(
        `Rola '${role}' nie posiada uprawnień do cofnięcia aktywnej wersji.`,
      );
    }

    const scenario = this.getScenario(scenarioId);
    if (!scenario) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${scenarioId}'.`);
    }

    let targetVersionId = input.target_version_id?.trim() || null;
    if (!targetVersionId) {
      const history = this.listVersionActivations(scenarioId);
      const prev = history.find(
        (h) =>
          h.previous_version_id &&
          h.previous_version_id !== scenario.active_version_id &&
          this.getVersion(h.previous_version_id)?.qualification_status === "qualified",
      );
      targetVersionId = prev?.previous_version_id ?? null;
    }

    if (!targetVersionId) {
      throw new ConflictError(
        "Brak poprzedniej zakwalifikowanej wersji do cofnięcia.",
        "NO_ROLLBACK_TARGET",
      );
    }

    const targetVersion = this.getVersion(targetVersionId);
    if (!targetVersion || targetVersion.scenario_id !== scenarioId) {
      throw new NotFoundError(`Wersja '${targetVersionId}' nie należy do scenariusza '${scenarioId}'.`);
    }
    if (targetVersion.qualification_status !== "qualified") {
      throw new ConflictError(
        `Docelowa wersja cofnięcia '${targetVersionId}' nie jest zakwalifikowana.`,
        "VERSION_NOT_QUALIFIED",
      );
    }

    const actor =
      typeof input.actor === "string" && input.actor.trim().length > 0
        ? input.actor.trim()
        : "operator";

    const activationId = this.runInTransaction(() => {
      const currentRow = this.db
        .prepare("SELECT active_version_id FROM scenarios WHERE scenario_id = ?")
        .get(scenarioId) as { active_version_id: string | null } | undefined;
      if (!currentRow) {
        throw new NotFoundError(`Nie znaleziono scenariusza '${scenarioId}'.`);
      }
      if (
        input.expected_previous_version_id !== undefined &&
        currentRow.active_version_id !== input.expected_previous_version_id
      ) {
        throw new ConflictError(
          `Konflikt aktywnej wersji przy rollbacku: oczekiwano '${String(input.expected_previous_version_id)}', bieżąca to '${String(currentRow.active_version_id)}'.`,
          "ACTIVE_VERSION_CONFLICT",
        );
      }

      const now = nowIso();
      const id = `actv_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
      this.db
        .prepare(
          `UPDATE scenarios
              SET active_version_id = ?, status = 'active', updated_at = ?
            WHERE scenario_id = ?`,
        )
        .run(targetVersion.version_id, now, scenarioId);

      this.db
        .prepare(
          `INSERT INTO version_activations (
            activation_id, scenario_id, version_id, previous_version_id,
            action, actor, actor_role, criteria_changed, reason, created_at
          ) VALUES (?, ?, ?, ?, 'rollback', ?, ?, 0, ?, ?)`,
        )
        .run(
          id,
          scenarioId,
          targetVersion.version_id,
          currentRow.active_version_id,
          actor,
          role,
          input.reason ?? "Cofnięcie do poprzedniej zakwalifikowanej wersji",
          now,
        );
      return id;
    });

    const updated = this.getScenario(scenarioId)!;
    const activation = this.listVersionActivations(scenarioId).find(
      (a) => a.activation_id === activationId,
    )!;
    return { scenario: updated, activation };
  }

  getStatusSnapshot(serverStartedAt: string): PortalStatusSnapshot {
    this.reconcileExpiredLeases();
    const scenarioCounts = this.db
      .prepare(
        `SELECT
           COUNT(*) AS total,
           SUM(CASE WHEN mode = 'solver_headless' THEN 1 ELSE 0 END) AS solver_headless,
           SUM(CASE WHEN mode = 'ui' THEN 1 ELSE 0 END) AS ui
         FROM scenarios`,
      )
      .get() as { total: number; solver_headless: number | null; ui: number | null };

    const queueCounts = this.db
      .prepare(
        `SELECT
           SUM(CASE WHEN status = 'queued' THEN 1 ELSE 0 END) AS pending,
           SUM(CASE WHEN status IN ('claimed', 'running') THEN 1 ELSE 0 END) AS running,
           SUM(CASE WHEN status = 'reconciling' THEN 1 ELSE 0 END) AS reconciling
         FROM run_attempts`,
      )
      .get() as {
      pending: number | null;
      running: number | null;
      reconciling: number | null;
    };

    const runsTotal = this.db
      .prepare("SELECT COUNT(*) AS total FROM lab_runs")
      .get() as { total: number };

    const workers = this.listWorkers();
    const solverWorkers = workers.filter((w) => w.worker_type === "runner-solver");
    const uiWorkers = workers.filter((w) => w.worker_type === "runner-ui");
    const solverOnline = solverWorkers.filter((w) => w.status !== "offline").length;
    const uiOnline = uiWorkers.filter((w) => w.status !== "offline").length;

    return {
      service: "testlab-portal",
      status: "ready",
      schema_version: "testlab/v1",
      storage: {
        sqlite_path: this.dbPath,
        artifacts_dir: this.artifactsDir,
        persistent: this.dbPath !== ":memory:",
      },
      counts: {
        scenarios_total: Number(scenarioCounts.total ?? 0),
        scenarios_solver_headless: Number(scenarioCounts.solver_headless ?? 0),
        scenarios_ui: Number(scenarioCounts.ui ?? 0),
        queue_pending: Number(queueCounts.pending ?? 0),
        queue_running: Number(queueCounts.running ?? 0),
        queue_reconciling: Number(queueCounts.reconciling ?? 0),
        runs_total: Number(runsTotal.total ?? 0),
      },
      workers: {
        solver_headless: {
          online: solverOnline,
          total: solverWorkers.length,
          status: solverOnline > 0 ? "ready" : "standby",
        },
        ui: {
          online: uiOnline,
          total: uiWorkers.length,
          status: uiOnline > 0 ? "ready" : "standby",
        },
      },
      server_started_at: serverStartedAt,
      now: nowIso(),
    };
  }

  // ── Stage 4: Suites, Pipelines (DAG + dependency gating), Schedules & Consistent Backup ──

  private mapSuite(row: Record<string, unknown>): TestSuiteRecord {
    return {
      suite_id: String(row.suite_id),
      name: String(row.name),
      description: String(row.description ?? ""),
      version_number: Number(row.version_number),
      scenario_ids: JSON.parse(String(row.scenario_ids_json)) as string[],
      created_by: String(row.created_by),
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
    };
  }

  listSuites(): TestSuiteRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM test_suites ORDER BY updated_at DESC")
      .all() as Record<string, unknown>[];
    return rows.map((r) => this.mapSuite(r));
  }

  getSuite(suiteId: string): TestSuiteRecord | null {
    const row = this.db
      .prepare("SELECT * FROM test_suites WHERE suite_id = ?")
      .get(suiteId) as Record<string, unknown> | undefined;
    return row ? this.mapSuite(row) : null;
  }

  createSuite(input: TestSuiteInput): TestSuiteRecord {
    const name = typeof input.name === "string" ? input.name.trim() : "";
    if (!name) throw new ValidationError("Nazwa zestawu jest wymagana.");
    const scenarioIds = Array.isArray(input.scenario_ids)
      ? Array.from(new Set(input.scenario_ids.map((s) => String(s).trim()).filter(Boolean)))
      : [];
    if (scenarioIds.length === 0) {
      throw new ValidationError("Zestaw musi zawierać co najmniej jeden scenariusz.");
    }
    for (const sid of scenarioIds) {
      if (!this.getScenario(sid)) {
        throw new ValidationError(`Scenariusz '${sid}' nie istnieje w katalogu.`);
      }
    }
    const suiteId =
      typeof input.suite_id === "string" && /^[a-z0-9][a-z0-9-_]{1,62}$/.test(input.suite_id.trim())
        ? input.suite_id.trim()
        : `suite_${randomUUID().replace(/-/g, "").slice(0, 10)}`;
    const now = nowIso();
    this.runInTransaction(() => {
      if (this.getSuite(suiteId)) {
        throw new ConflictError(`Zestaw '${suiteId}' już istnieje.`, "SUITE_EXISTS");
      }
      this.db
        .prepare(
          `INSERT INTO test_suites (
            suite_id, name, description, version_number, scenario_ids_json,
            created_by, created_at, updated_at
          ) VALUES (?, ?, ?, 1, ?, ?, ?, ?)`,
        )
        .run(
          suiteId,
          name,
          typeof input.description === "string" ? input.description.trim() : "",
          JSON.stringify(scenarioIds),
          input.created_by?.trim() || "operator",
          now,
          now,
        );
    });
    return this.getSuite(suiteId)!;
  }

  updateSuite(suiteId: string, patch: Partial<TestSuiteInput>): TestSuiteRecord {
    const existing = this.getSuite(suiteId);
    if (!existing) throw new NotFoundError(`Nie znaleziono zestawu '${suiteId}'.`);
    const nextName =
      typeof patch.name === "string" && patch.name.trim() ? patch.name.trim() : existing.name;
    const nextDesc =
      typeof patch.description === "string" ? patch.description.trim() : existing.description;
    const nextScenarioIds = Array.isArray(patch.scenario_ids)
      ? Array.from(new Set(patch.scenario_ids.map((s) => String(s).trim()).filter(Boolean)))
      : [...existing.scenario_ids];
    if (nextScenarioIds.length === 0) {
      throw new ValidationError("Zestaw musi zawierać co najmniej jeden scenariusz.");
    }
    for (const sid of nextScenarioIds) {
      if (!this.getScenario(sid)) {
        throw new ValidationError(`Scenariusz '${sid}' nie istnieje w katalogu.`);
      }
    }
    const now = nowIso();
    this.db
      .prepare(
        `UPDATE test_suites
            SET name = ?, description = ?, version_number = version_number + 1,
                scenario_ids_json = ?, updated_at = ?
          WHERE suite_id = ?`,
      )
      .run(nextName, nextDesc, JSON.stringify(nextScenarioIds), now, suiteId);
    return this.getSuite(suiteId)!;
  }

  private mapSuiteRun(row: Record<string, unknown>): SuiteRunRecord {
    return {
      suite_run_id: String(row.suite_run_id),
      suite_id: String(row.suite_id),
      suite_version: Number(row.suite_version),
      trigger_source: row.trigger_source as RunTriggerSource,
      environment_id: row.environment_id === null ? null : String(row.environment_id),
      target_checkout: row.target_checkout === null ? null : String(row.target_checkout),
      target_commit: row.target_commit === null ? null : String(row.target_commit),
      target_dirty: Boolean(Number(row.target_dirty ?? 0)),
      status: row.status as SuiteRunRecord["status"],
      verdict: row.verdict === null ? null : (row.verdict as Verdict),
      frozen_items: JSON.parse(String(row.frozen_items_json ?? "[]")) as FrozenScenarioPin[],
      run_ids: JSON.parse(String(row.run_ids_json ?? "[]")) as string[],
      total_count: Number(row.total_count ?? 0),
      passed_count: Number(row.passed_count ?? 0),
      failed_count: Number(row.failed_count ?? 0),
      incomplete_count: Number(row.incomplete_count ?? 0),
      requested_by: String(row.requested_by),
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
    };
  }

  listSuiteRuns(limit = 50): SuiteRunRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM suite_runs ORDER BY created_at DESC LIMIT ?")
      .all(Math.max(1, Math.min(200, limit))) as Record<string, unknown>[];
    return rows.map((r) => this.mapSuiteRun(r));
  }

  getSuiteRun(suiteRunId: string): SuiteRunRecord | null {
    const row = this.db
      .prepare("SELECT * FROM suite_runs WHERE suite_run_id = ?")
      .get(suiteRunId) as Record<string, unknown> | undefined;
    return row ? this.mapSuiteRun(row) : null;
  }

  private recomputeSuiteRun(suiteRunId: string): SuiteRunRecord | null {
    const srun = this.getSuiteRun(suiteRunId);
    if (!srun) return null;
    const missingCount = srun.frozen_items.filter((it) => it.missing).length;
    const totalCount = srun.frozen_items.length;
    const childRuns = srun.run_ids
      .map((rid) => this.getRun(rid))
      .filter((r): r is LabRunRecord => r !== null);

    let passedCount = 0;
    let failedCount = missingCount;
    let incompleteCount = 0;
    let anyActive = false;

    for (const run of childRuns) {
      if (run.status === "queued" || run.status === "running" || run.status === "reconciling") {
        anyActive = true;
      } else if (run.verdict === "passed") {
        passedCount += 1;
      } else if (run.verdict === "incomplete") {
        incompleteCount += 1;
      } else {
        failedCount += 1;
      }
    }

    const expectedRuns = totalCount - missingCount;
    if (childRuns.length < expectedRuns) {
      failedCount += expectedRuns - childRuns.length;
    }

    let finalStatus: SuiteRunRecord["status"] = anyActive ? "running" : "completed";
    let finalVerdict: Verdict | null = null;
    if (!anyActive) {
      if (totalCount === 0 || missingCount > 0 || failedCount > 0) {
        finalVerdict = "failed";
      } else if (incompleteCount > 0) {
        finalVerdict = "incomplete";
      } else if (passedCount === totalCount) {
        finalVerdict = "passed";
      } else {
        finalVerdict = "failed";
      }
      finalStatus = "completed";
    }

    const now = nowIso();
    this.db
      .prepare(
        `UPDATE suite_runs
            SET status = ?, verdict = ?, total_count = ?, passed_count = ?,
                failed_count = ?, incomplete_count = ?, updated_at = ?
          WHERE suite_run_id = ?`,
      )
      .run(
        finalStatus,
        finalVerdict,
        totalCount,
        passedCount,
        failedCount,
        incompleteCount,
        now,
        suiteRunId,
      );
    return this.getSuiteRun(suiteRunId);
  }

  private advanceSuiteRunsForRun(labRunId: string): void {
    const activeRows = this.db
      .prepare("SELECT suite_run_id, run_ids_json FROM suite_runs WHERE status IN ('queued', 'running')")
      .all() as Array<{ suite_run_id: string; run_ids_json: string }>;
    for (const row of activeRows) {
      const runIds = JSON.parse(row.run_ids_json) as string[];
      if (runIds.includes(labRunId)) {
        this.recomputeSuiteRun(row.suite_run_id);
      }
    }
  }

  private freezeScenarioIds(scenarioIds: readonly string[]): FrozenScenarioPin[] {
    const unique = Array.from(new Set(scenarioIds));
    return unique.map((sid) => {
      const scenario = this.getScenario(sid);
      if (!scenario) {
        return { scenario_id: sid, version_id: null, package_sha256: null, missing: true };
      }
      const pinnedVersionId = scenario.active_version_id ?? scenario.latest_version_id;
      const version = this.getVersion(pinnedVersionId);
      if (!version) {
        return { scenario_id: sid, version_id: null, package_sha256: null, missing: true };
      }
      return {
        scenario_id: sid,
        version_id: version.version_id,
        package_sha256: version.package_sha256,
        missing: false,
      };
    });
  }

  runSuite(
    suiteId: string,
    options: {
      environment_id?: string | null;
      target_checkout?: string | null;
      target_commit?: string | null;
      target_dirty?: boolean;
      force_rerun?: boolean;
      machine_id?: string | null;
      provision_mode?: "reuse_or_build" | "rebuild" | "none" | null;
      trigger_source?: RunTriggerSource;
      requested_by?: string;
      idempotency_key?: string | null;
    } = {},
  ): { suite: TestSuiteRecord; suite_run: SuiteRunRecord; runs: LabRunRecord[] } {
    const suite = this.getSuite(suiteId);
    if (!suite) throw new NotFoundError(`Nie znaleziono zestawu '${suiteId}'.`);
    const frozenItems = this.freezeScenarioIds(suite.scenario_ids);
    const targetCommit =
      typeof options.target_commit === "string" && options.target_commit.trim().length > 0
        ? options.target_commit.trim().toLowerCase()
        : null;
    const targetDirty = Boolean(options.target_dirty);
    const forceRerun = Boolean(options.force_rerun);
    const runs: LabRunRecord[] = [];
    for (const pin of frozenItems) {
      if (pin.missing || !pin.version_id) continue;
      const scenario = this.getScenario(pin.scenario_id);
      if (!scenario) continue;
      const envForScenario =
        options.environment_id &&
        this.getEnvironment(options.environment_id)?.supported_modes.includes(scenario.mode)
          ? options.environment_id
          : null;
      const { run } = this.enqueueRun({
        scenario_id: pin.scenario_id,
        version_id: pin.version_id,
        environment_id: envForScenario,
        target_checkout: options.target_checkout ?? null,
        target_commit: targetCommit,
        target_dirty: targetDirty,
        force_rerun: forceRerun,
        machine_id: options.machine_id ?? null,
        provision_mode: options.provision_mode ?? null,
        trigger_source: options.trigger_source ?? "portal",
        requested_by: options.requested_by ?? "operator",
        idempotency_key: options.idempotency_key ? `${options.idempotency_key}:${pin.scenario_id}` : null,
      });
      runs.push(run);
    }

    const now = nowIso();
    const suiteRunId = `srun_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
    this.db
      .prepare(
        `INSERT INTO suite_runs (
          suite_run_id, suite_id, suite_version, trigger_source,
          environment_id, target_checkout, target_commit, target_dirty, force_rerun,
          status, verdict, frozen_items_json, run_ids_json,
          total_count, passed_count, failed_count, incomplete_count,
          requested_by, idempotency_key, request_payload_hash, created_at, updated_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'running', NULL, ?, ?, ?, 0, 0, 0, ?, ?, NULL, ?, ?)`,
      )
      .run(
        suiteRunId,
        suite.suite_id,
        suite.version_number,
        options.trigger_source ?? "portal",
        options.environment_id ?? null,
        options.target_checkout ?? null,
        targetCommit,
        targetDirty ? 1 : 0,
        forceRerun ? 1 : 0,
        JSON.stringify(frozenItems),
        JSON.stringify(runs.map((r) => r.lab_run_id)),
        frozenItems.length,
        options.requested_by ?? "operator",
        options.idempotency_key ? `suite:${options.idempotency_key}` : null,
        now,
        now,
      );
    const suiteRun = this.recomputeSuiteRun(suiteRunId)!;
    return { suite, suite_run: suiteRun, runs };
  }

  private validatePipelineDag(stages: readonly PipelineStageDefinition[]): PipelineStageDefinition[] {
    if (!Array.isArray(stages) || stages.length === 0) {
      throw new ValidationError("Pipeline musi zawierać co najmniej jeden etap.");
    }
    const normalized: PipelineStageDefinition[] = [];
    const ids = new Set<string>();
    for (const raw of stages) {
      const stageId = typeof raw.stage_id === "string" ? raw.stage_id.trim() : "";
      const name = typeof raw.name === "string" ? raw.name.trim() : "";
      if (!stageId || !name) {
        throw new ValidationError("Każdy etap pipeline'u wymaga stage_id oraz name.");
      }
      if (ids.has(stageId)) {
        throw new ValidationError(`Zduplikowany identyfikator etapu '${stageId}'.`);
      }
      ids.add(stageId);
      const deps: string[] = Array.isArray(raw.depends_on)
        ? Array.from(new Set(raw.depends_on.map((d: unknown) => String(d).trim()).filter(Boolean)))
        : [];
      const scenarioIds: string[] = Array.isArray(raw.scenario_ids)
        ? Array.from(new Set(raw.scenario_ids.map((s: unknown) => String(s).trim()).filter(Boolean)))
        : [];
      const suiteId = typeof raw.suite_id === "string" && raw.suite_id.trim() ? raw.suite_id.trim() : null;
      if (!suiteId && scenarioIds.length === 0) {
        throw new ValidationError(`Etap '${stageId}' musi wskazywać suite_id albo scenario_ids.`);
      }
      if (suiteId && !this.getSuite(suiteId)) {
        throw new ValidationError(`Etap '${stageId}' wskazuje nieistniejący zestaw '${suiteId}'.`);
      }
      for (const sid of scenarioIds) {
        if (!this.getScenario(sid)) {
          throw new ValidationError(`Etap '${stageId}' wskazuje nieistniejący scenariusz '${sid}'.`);
        }
      }
      normalized.push({
        stage_id: stageId,
        name,
        suite_id: suiteId,
        scenario_ids: scenarioIds,
        depends_on: deps,
        required: raw.required !== false,
      });
    }

    // Reject unknown dependencies and cycles (Kahn / DFS three-color check) per v3.2 §6.
    const byId = new Map(normalized.map((s) => [s.stage_id, s]));
    for (const st of normalized) {
      for (const dep of st.depends_on) {
        if (!byId.has(dep)) {
          throw new ValidationError(`Etap '${st.stage_id}' zależy od nieistniejącego etapu '${dep}'.`);
        }
        if (dep === st.stage_id) {
          throw new ValidationError(`Wykryto cykl zależności w etapie '${st.stage_id}'.`, [
            { field: "stages", code: "PIPELINE_CYCLE", message: `Cykl w etapie '${st.stage_id}'.` },
          ]);
        }
      }
    }
    const color = new Map<string, 0 | 1 | 2>();
    const visit = (id: string): void => {
      color.set(id, 1);
      const node = byId.get(id)!;
      for (const dep of node.depends_on) {
        const c = color.get(dep) ?? 0;
        if (c === 1) {
          throw new ValidationError(`Wykryto cykl zależności w definicji pipeline'u (${id} -> ${dep}).`, [
            { field: "stages", code: "PIPELINE_CYCLE", message: "Definicja pipeline'u zawiera cykl." },
          ]);
        }
        if (c === 0) visit(dep);
      }
      color.set(id, 2);
    };
    for (const st of normalized) {
      if ((color.get(st.stage_id) ?? 0) === 0) visit(st.stage_id);
    }
    return normalized;
  }

  private mapPipeline(row: Record<string, unknown>): TestPipelineRecord {
    return {
      pipeline_id: String(row.pipeline_id),
      name: String(row.name),
      description: String(row.description ?? ""),
      version_number: Number(row.version_number),
      stages: JSON.parse(String(row.stages_json)) as PipelineStageDefinition[],
      created_by: String(row.created_by),
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
    };
  }

  listPipelines(): TestPipelineRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM test_pipelines ORDER BY updated_at DESC")
      .all() as Record<string, unknown>[];
    return rows.map((r) => this.mapPipeline(r));
  }

  getPipeline(pipelineId: string): TestPipelineRecord | null {
    const row = this.db
      .prepare("SELECT * FROM test_pipelines WHERE pipeline_id = ?")
      .get(pipelineId) as Record<string, unknown> | undefined;
    return row ? this.mapPipeline(row) : null;
  }

  createPipeline(input: TestPipelineInput): TestPipelineRecord {
    const name = typeof input.name === "string" ? input.name.trim() : "";
    if (!name) throw new ValidationError("Nazwa pipeline'u jest wymagana.");
    const stages = this.validatePipelineDag(input.stages);
    const pipelineId =
      typeof input.pipeline_id === "string" && /^[a-z0-9][a-z0-9-_]{1,62}$/.test(input.pipeline_id.trim())
        ? input.pipeline_id.trim()
        : `pipe_${randomUUID().replace(/-/g, "").slice(0, 10)}`;
    const now = nowIso();
    this.runInTransaction(() => {
      if (this.getPipeline(pipelineId)) {
        throw new ConflictError(`Pipeline '${pipelineId}' już istnieje.`, "PIPELINE_EXISTS");
      }
      this.db
        .prepare(
          `INSERT INTO test_pipelines (
            pipeline_id, name, description, version_number, stages_json,
            created_by, created_at, updated_at
          ) VALUES (?, ?, ?, 1, ?, ?, ?, ?)`,
        )
        .run(
          pipelineId,
          name,
          typeof input.description === "string" ? input.description.trim() : "",
          JSON.stringify(stages),
          input.created_by?.trim() || "operator",
          now,
          now,
        );
    });
    return this.getPipeline(pipelineId)!;
  }

  updatePipeline(pipelineId: string, patch: Partial<TestPipelineInput>): TestPipelineRecord {
    const existing = this.getPipeline(pipelineId);
    if (!existing) throw new NotFoundError(`Nie znaleziono pipeline'u '${pipelineId}'.`);
    const nextName =
      typeof patch.name === "string" && patch.name.trim() ? patch.name.trim() : existing.name;
    const nextDesc =
      typeof patch.description === "string" ? patch.description.trim() : existing.description;
    const nextStages = patch.stages ? this.validatePipelineDag(patch.stages) : existing.stages;
    const now = nowIso();
    this.db
      .prepare(
        `UPDATE test_pipelines
            SET name = ?, description = ?, version_number = version_number + 1,
                stages_json = ?, updated_at = ?
          WHERE pipeline_id = ?`,
      )
      .run(nextName, nextDesc, JSON.stringify(nextStages), now, pipelineId);
    return this.getPipeline(pipelineId)!;
  }

  private mapPipelineRun(row: Record<string, unknown>): PipelineRunRecord {
    return {
      pipeline_run_id: String(row.pipeline_run_id),
      pipeline_id: String(row.pipeline_id),
      pipeline_version: Number(row.pipeline_version),
      trigger_source: row.trigger_source as RunTriggerSource,
      environment_id: row.environment_id === null ? null : String(row.environment_id),
      target_checkout: row.target_checkout === null ? null : String(row.target_checkout),
      target_commit:
        row.target_commit === null || row.target_commit === undefined
          ? null
          : String(row.target_commit),
      target_dirty: Boolean(Number(row.target_dirty ?? 0)),
      status: row.status as PipelineRunRecord["status"],
      verdict: row.verdict === null ? null : (row.verdict as Verdict),
      stages: JSON.parse(String(row.stage_states_json)) as PipelineStageExecutionState[],
      run_ids: JSON.parse(String(row.run_ids_json)) as string[],
      requested_by: String(row.requested_by),
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
    };
  }

  listPipelineRuns(limit = 50): PipelineRunRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM pipeline_runs ORDER BY created_at DESC LIMIT ?")
      .all(Math.max(1, Math.min(200, limit))) as Record<string, unknown>[];
    return rows.map((r) => this.mapPipelineRun(r));
  }

  getPipelineRun(pipelineRunId: string): PipelineRunRecord | null {
    const row = this.db
      .prepare("SELECT * FROM pipeline_runs WHERE pipeline_run_id = ?")
      .get(pipelineRunId) as Record<string, unknown> | undefined;
    return row ? this.mapPipelineRun(row) : null;
  }

  startPipelineRun(
    pipelineId: string,
    options: {
      environment_id?: string | null;
      target_checkout?: string | null;
      target_commit?: string | null;
      target_dirty?: boolean;
      force_rerun?: boolean;
      provision_mode?: "reuse_or_build" | "rebuild" | "none" | null;
      trigger_source?: RunTriggerSource;
      requested_by?: string;
      idempotency_key?: string | null;
    } = {},
  ): { pipeline_run: PipelineRunRecord; reused: boolean } {
    const pipeline = this.getPipeline(pipelineId);
    if (!pipeline) throw new NotFoundError(`Nie znaleziono pipeline'u '${pipelineId}'.`);
    const targetCommit =
      typeof options.target_commit === "string" && options.target_commit.trim().length > 0
        ? options.target_commit.trim().toLowerCase()
        : null;
    const targetDirty = Boolean(options.target_dirty);
    const forceRerun = Boolean(options.force_rerun);
    const key = options.idempotency_key?.trim() || null;
    const payloadHash = sha256Json({
      pipeline_id: pipelineId,
      environment_id: options.environment_id ?? null,
      target_checkout: options.target_checkout ?? null,
      target_commit: targetCommit,
      target_dirty: targetDirty,
      force_rerun: forceRerun,
      trigger_source: options.trigger_source ?? "portal",
      requested_by: options.requested_by ?? "operator",
    });

    if (key) {
      const existing = this.db
        .prepare("SELECT pipeline_run_id, request_payload_hash FROM pipeline_runs WHERE idempotency_key = ?")
        .get(key) as { pipeline_run_id: string; request_payload_hash: string | null } | undefined;
      if (existing) {
        if (existing.request_payload_hash !== payloadHash) {
          throw new ConflictError(
            "Powtórzony klucz idempotencji z inną treścią żądania pipeline'u.",
            "IDEMPOTENCY_CONFLICT",
          );
        }
        return { pipeline_run: this.getPipelineRun(existing.pipeline_run_id)!, reused: true };
      }
    }

    const now = nowIso();
    const pipelineRunId = `prun_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
    const frozenStages = pipeline.stages.map((st) => {
      const ids: string[] = [];
      if (st.suite_id) {
        const suite = this.getSuite(st.suite_id);
        if (suite) ids.push(...suite.scenario_ids);
      }
      if (st.scenario_ids) {
        ids.push(...st.scenario_ids);
      }
      return {
        stage_id: st.stage_id,
        name: st.name,
        depends_on: [...st.depends_on],
        required: st.required !== false,
        frozen_scenarios: this.freezeScenarioIds(ids),
      };
    });
    const initialStages: PipelineStageExecutionState[] = pipeline.stages.map((st) => ({
      stage_id: st.stage_id,
      name: st.name,
      status: "pending",
      blocked_reason: null,
      run_ids: [],
    }));

    this.db
      .prepare(
        `INSERT INTO pipeline_runs (
          pipeline_run_id, pipeline_id, pipeline_version, trigger_source,
          environment_id, target_checkout, target_commit, target_dirty, force_rerun,
          frozen_stages_json, status, verdict,
          stage_states_json, run_ids_json, requested_by,
          idempotency_key, request_payload_hash, created_at, updated_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'running', NULL, ?, '[]', ?, ?, ?, ?, ?)`,
      )
      .run(
        pipelineRunId,
        pipeline.pipeline_id,
        pipeline.version_number,
        options.trigger_source ?? "portal",
        options.environment_id ?? null,
        options.target_checkout ?? null,
        targetCommit,
        targetDirty ? 1 : 0,
        forceRerun ? 1 : 0,
        JSON.stringify(frozenStages),
        JSON.stringify(initialStages),
        options.requested_by ?? "operator",
        key,
        payloadHash,
        now,
        now,
      );

    this.advanceSinglePipelineRun(pipelineRunId, options.provision_mode ?? null);
    const finalRecord = this.getPipelineRun(pipelineRunId)!;
    this.emitStream("pipeline_run.updated", { pipeline_run: finalRecord });
    return { pipeline_run: finalRecord, reused: false };
  }

  private advancePipelineRunsForRun(labRunId: string): void {
    const activeRows = this.db
      .prepare("SELECT pipeline_run_id, run_ids_json FROM pipeline_runs WHERE status IN ('queued', 'running')")
      .all() as Array<{ pipeline_run_id: string; run_ids_json: string }>;
    for (const row of activeRows) {
      const runIds = JSON.parse(row.run_ids_json) as string[];
      if (runIds.includes(labRunId)) {
        this.advanceSinglePipelineRun(row.pipeline_run_id, null);
      }
    }
  }

  private advanceSinglePipelineRun(
    pipelineRunId: string,
    provisionMode: "reuse_or_build" | "rebuild" | "none" | null,
  ): void {
    const rawRow = this.db
      .prepare("SELECT * FROM pipeline_runs WHERE pipeline_run_id = ?")
      .get(pipelineRunId) as Record<string, unknown> | undefined;
    if (!rawRow) return;
    const prun = this.mapPipelineRun(rawRow);
    if (prun.status === "completed" || prun.status === "cancelled") return;
    const pipeline = this.getPipeline(prun.pipeline_id);

    interface FrozenPipelineStage {
      readonly stage_id: string;
      readonly name: string;
      readonly depends_on: readonly string[];
      readonly required: boolean;
      readonly frozen_scenarios: readonly FrozenScenarioPin[];
    }

    let frozenStages: FrozenPipelineStage[];
    if (rawRow.frozen_stages_json) {
      frozenStages = JSON.parse(String(rawRow.frozen_stages_json)) as FrozenPipelineStage[];
    } else if (pipeline) {
      frozenStages = pipeline.stages.map((st) => {
        const ids: string[] = [];
        if (st.suite_id) {
          const suite = this.getSuite(st.suite_id);
          if (suite) ids.push(...suite.scenario_ids);
        }
        if (st.scenario_ids) ids.push(...st.scenario_ids);
        return {
          stage_id: st.stage_id,
          name: st.name,
          depends_on: st.depends_on,
          required: st.required !== false,
          frozen_scenarios: this.freezeScenarioIds(ids),
        };
      });
    } else {
      return;
    }

    const inheritedCommit =
      rawRow.target_commit === null || rawRow.target_commit === undefined
        ? null
        : String(rawRow.target_commit);
    const inheritedDirty = Boolean(Number(rawRow.target_dirty ?? 0));
    const inheritedForceRerun = Boolean(Number(rawRow.force_rerun ?? 0));

    const defsById = new Map(frozenStages.map((s) => [s.stage_id, s]));
    const states: PipelineStageExecutionState[] = prun.stages.map((s) => ({ ...s, run_ids: [...s.run_ids] }));
    const allRunIds = new Set<string>(prun.run_ids);

    // 1. Refresh running stages from their underlying LabRuns
    for (let i = 0; i < states.length; i += 1) {
      const st = states[i]!;
      if (st.status !== "running") continue;
      const def = defsById.get(st.stage_id);
      const runs = st.run_ids.map((id) => this.getRun(id)).filter((r): r is LabRunRecord => r !== null);
      if (runs.length < st.run_ids.length) {
        states[i] = {
          ...st,
          status: "failed",
          blocked_reason: "Brak części wyników wykonań potomnych w wymaganym etapie.",
        };
        continue;
      }
      if (runs.length === 0) {
        states[i] = {
          ...st,
          status: def?.required !== false ? "failed" : "skipped",
          blocked_reason: def?.required !== false ? "EMPTY_REQUIRED_STAGE" : null,
        };
        continue;
      }
      const allTerminal = runs.every((r) => r.status === "completed" || r.status === "cancelled");
      if (!allTerminal) continue;
      const expectedCount = def?.frozen_scenarios.length ?? st.run_ids.length;
      const allPassed = runs.length === expectedCount && runs.every((r) => r.verdict === "passed");
      states[i] = {
        ...st,
        status: allPassed ? "passed" : "failed",
        blocked_reason: allPassed ? null : st.blocked_reason,
      };
    }

    // 2. Evaluate pending stages: block if required dependency failed/blocked, dispatch if all deps satisfied
    let progress = true;
    while (progress) {
      progress = false;
      const byId = new Map(states.map((s) => [s.stage_id, s]));
      for (let i = 0; i < states.length; i += 1) {
        const st = states[i]!;
        if (st.status !== "pending") continue;
        const def = defsById.get(st.stage_id);
        if (!def) continue;

        const failedDep = def.depends_on.find((depId) => {
          const depState = byId.get(depId);
          const depDef = defsById.get(depId);
          return (
            depState &&
            (depState.status === "failed" ||
              depState.status === "blocked" ||
              (depState.status === "skipped" && depDef?.required !== false)) &&
            depDef?.required !== false
          );
        });
        if (failedDep) {
          states[i] = {
            ...st,
            status: "blocked",
            blocked_reason: `Zatrzymany przez niezaliczony wymagany etap '${failedDep}'.`,
          };
          progress = true;
          continue;
        }

        const depsReady = def.depends_on.every((depId) => {
          const depState = byId.get(depId);
          const depDef = defsById.get(depId);
          return (
            depState &&
            (depState.status === "passed" ||
              ((depState.status === "failed" || depState.status === "skipped") &&
                depDef?.required === false))
          );
        });
        if (!depsReady) continue;

        const missingIds: string[] = [];
        const dispatchedIds: string[] = [];
        for (const pin of def.frozen_scenarios) {
          if (pin.missing || !pin.version_id) {
            missingIds.push(pin.scenario_id);
            continue;
          }
          const scenario = this.getScenario(pin.scenario_id);
          if (!scenario) {
            missingIds.push(pin.scenario_id);
            continue;
          }
          const envForScenario =
            prun.environment_id &&
            this.getEnvironment(prun.environment_id)?.supported_modes.includes(scenario.mode)
              ? prun.environment_id
              : null;
          const { run } = this.enqueueRun({
            scenario_id: pin.scenario_id,
            version_id: pin.version_id,
            environment_id: envForScenario,
            target_checkout: prun.target_checkout,
            target_commit: inheritedCommit,
            target_dirty: inheritedDirty,
            force_rerun: inheritedForceRerun,
            provision_mode: provisionMode,
            trigger_source: prun.trigger_source,
            requested_by: prun.requested_by,
          });
          dispatchedIds.push(run.lab_run_id);
          allRunIds.add(run.lab_run_id);
        }

        if (def.required !== false && (missingIds.length > 0 || dispatchedIds.length === 0)) {
          states[i] = {
            ...st,
            status: "failed",
            blocked_reason:
              missingIds.length > 0
                ? `MISSING_REQUIRED_SCENARIO:${missingIds.join(",")}`
                : "EMPTY_REQUIRED_STAGE",
            run_ids: dispatchedIds,
          };
        } else if (dispatchedIds.length === 0) {
          states[i] = {
            ...st,
            status: "skipped",
            run_ids: [],
          };
        } else {
          // Immediately evaluate in case all dispatched runs were already terminal cache hits!
          const dispatchedRuns = dispatchedIds
            .map((id) => this.getRun(id))
            .filter((r): r is LabRunRecord => r !== null);
          const allTerminal =
            dispatchedRuns.length === dispatchedIds.length &&
            dispatchedRuns.every((r) => r.status === "completed" || r.status === "cancelled");
          if (allTerminal) {
            const allPassed = dispatchedRuns.every((r) => r.verdict === "passed");
            states[i] = {
              ...st,
              status: allPassed ? "passed" : "failed",
              run_ids: dispatchedIds,
            };
          } else {
            states[i] = {
              ...st,
              status: "running",
              run_ids: dispatchedIds,
            };
          }
        }
        progress = true;
      }
    }

    const anyActive = states.some((s) => s.status === "pending" || s.status === "running");
    let finalStatus: PipelineRunRecord["status"] = anyActive ? "running" : "completed";
    let finalVerdict: Verdict | null = null;
    if (!anyActive) {
      const requiredStages = states.filter((s) => defsById.get(s.stage_id)?.required !== false);
      const anyRequiredNotPassed = requiredStages.some((s) => s.status !== "passed");
      const totalExecutedRequiredRuns = requiredStages.reduce((acc, s) => acc + s.run_ids.length, 0);
      finalVerdict =
        anyRequiredNotPassed || (requiredStages.length > 0 && totalExecutedRequiredRuns === 0)
          ? "failed"
          : "passed";
      finalStatus = "completed";
    }

    const now = nowIso();
    this.db
      .prepare(
        `UPDATE pipeline_runs
            SET status = ?, verdict = ?, stage_states_json = ?, run_ids_json = ?, updated_at = ?
          WHERE pipeline_run_id = ?`,
      )
      .run(
        finalStatus,
        finalVerdict,
        JSON.stringify(states),
        JSON.stringify(Array.from(allRunIds)),
        now,
        pipelineRunId,
      );

    const updated = this.getPipelineRun(pipelineRunId);
    if (updated) {
      this.emitStream("pipeline_run.updated", { pipeline_run: updated });
    }
  }

  private mapSchedule(row: Record<string, unknown>): ScheduleRecord {
    return {
      schedule_id: String(row.schedule_id),
      name: String(row.name),
      target_kind: row.target_kind as ScheduleRecord["target_kind"],
      target_id: String(row.target_id),
      environment_id: row.environment_id === null ? null : String(row.environment_id),
      target_checkout: row.target_checkout === null ? null : String(row.target_checkout),
      version_policy: row.version_policy as ScheduleRecord["version_policy"],
      interval_minutes: Number(row.interval_minutes),
      timezone: String(row.timezone),
      enabled: Number(row.enabled) === 1,
      last_triggered_at: row.last_triggered_at === null ? null : String(row.last_triggered_at),
      next_run_at: String(row.next_run_at),
      created_by: String(row.created_by),
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
    };
  }

  listSchedules(): ScheduleRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM schedules ORDER BY created_at DESC")
      .all() as Record<string, unknown>[];
    return rows.map((r) => this.mapSchedule(r));
  }

  getSchedule(scheduleId: string): ScheduleRecord | null {
    const row = this.db
      .prepare("SELECT * FROM schedules WHERE schedule_id = ?")
      .get(scheduleId) as Record<string, unknown> | undefined;
    return row ? this.mapSchedule(row) : null;
  }

  listScheduleOccurrences(scheduleId: string, limit = 30): ScheduleOccurrenceRecord[] {
    const rows = this.db
      .prepare("SELECT * FROM schedule_occurrences WHERE schedule_id = ? ORDER BY created_at DESC LIMIT ?")
      .all(scheduleId, Math.max(1, Math.min(200, limit))) as Record<string, unknown>[];
    return rows.map((r) => ({
      occurrence_id: String(r.occurrence_id),
      schedule_id: String(r.schedule_id),
      logical_key: String(r.logical_key),
      scheduled_for: String(r.scheduled_for),
      status: r.status as ScheduleOccurrenceRecord["status"],
      lab_run_id: r.lab_run_id === null ? null : String(r.lab_run_id),
      pipeline_run_id: r.pipeline_run_id === null ? null : String(r.pipeline_run_id),
      detail: r.detail === null ? null : String(r.detail),
      created_at: String(r.created_at),
    }));
  }

  createSchedule(input: ScheduleInput): ScheduleRecord {
    const name = typeof input.name === "string" ? input.name.trim() : "";
    if (!name) throw new ValidationError("Nazwa harmonogramu jest wymagana.");
    if (input.target_kind !== "scenario" && input.target_kind !== "suite" && input.target_kind !== "pipeline") {
      throw new ValidationError("target_kind musi być 'scenario', 'suite' albo 'pipeline'.");
    }
    const targetId = typeof input.target_id === "string" ? input.target_id.trim() : "";
    if (!targetId) throw new ValidationError("target_id jest wymagany.");
    if (input.target_kind === "scenario" && !this.getScenario(targetId)) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${targetId}'.`);
    }
    if (input.target_kind === "suite" && !this.getSuite(targetId)) {
      throw new NotFoundError(`Nie znaleziono zestawu '${targetId}'.`);
    }
    if (input.target_kind === "pipeline" && !this.getPipeline(targetId)) {
      throw new NotFoundError(`Nie znaleziono pipeline'u '${targetId}'.`);
    }
    if (!Number.isInteger(input.interval_minutes) || input.interval_minutes < 1 || input.interval_minutes > 43200) {
      throw new ValidationError("interval_minutes musi być liczbą całkowitą z zakresu 1..43200.");
    }
    const now = nowIso();
    const nextRunAt = new Date(Date.now() + input.interval_minutes * 60_000).toISOString();
    const scheduleId = `sch_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
    this.db
      .prepare(
        `INSERT INTO schedules (
          schedule_id, name, target_kind, target_id, environment_id, target_checkout,
          version_policy, interval_minutes, timezone, enabled,
          last_triggered_at, next_run_at, created_by, created_at, updated_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, ?, ?, ?, ?)`,
      )
      .run(
        scheduleId,
        name,
        input.target_kind,
        targetId,
        input.environment_id ?? null,
        input.target_checkout ?? null,
        input.version_policy === "latest" ? "latest" : "active",
        input.interval_minutes,
        input.timezone?.trim() || "Europe/Warsaw",
        input.enabled === false ? 0 : 1,
        nextRunAt,
        input.created_by?.trim() || "operator",
        now,
        now,
      );
    return this.getSchedule(scheduleId)!;
  }

  updateSchedule(
    scheduleId: string,
    patch: Partial<Pick<ScheduleInput, "name" | "enabled" | "interval_minutes" | "timezone" | "environment_id" | "target_checkout" | "version_policy">>,
  ): ScheduleRecord {
    const existing = this.getSchedule(scheduleId);
    if (!existing) throw new NotFoundError(`Nie znaleziono harmonogramu '${scheduleId}'.`);
    const nextInterval = patch.interval_minutes ?? existing.interval_minutes;
    if (!Number.isInteger(nextInterval) || nextInterval < 1 || nextInterval > 43200) {
      throw new ValidationError("interval_minutes musi być liczbą całkowitą z zakresu 1..43200.");
    }
    const now = nowIso();
    this.db
      .prepare(
        `UPDATE schedules
            SET name = ?, enabled = ?, interval_minutes = ?, timezone = ?,
                environment_id = ?, target_checkout = ?, version_policy = ?, updated_at = ?
          WHERE schedule_id = ?`,
      )
      .run(
        patch.name?.trim() || existing.name,
        (patch.enabled ?? existing.enabled) ? 1 : 0,
        nextInterval,
        patch.timezone?.trim() || existing.timezone,
        patch.environment_id !== undefined ? patch.environment_id : existing.environment_id,
        patch.target_checkout !== undefined ? patch.target_checkout : existing.target_checkout,
        patch.version_policy ?? existing.version_policy,
        now,
        scheduleId,
      );
    return this.getSchedule(scheduleId)!;
  }

  tickSchedules(referenceTimeIso = nowIso()): ScheduleOccurrenceRecord[] {
    const dueRows = this.db
      .prepare("SELECT * FROM schedules WHERE enabled = 1 AND next_run_at <= ?")
      .all(referenceTimeIso) as Record<string, unknown>[];
    const triggered: ScheduleOccurrenceRecord[] = [];

    for (const row of dueRows) {
      const sched = this.mapSchedule(row);
      const scheduledFor = sched.next_run_at;
      const logicalKey = `${sched.schedule_id}:${scheduledFor}`;
      const already = this.db
        .prepare("SELECT 1 FROM schedule_occurrences WHERE logical_key = ?")
        .get(logicalKey);
      if (already) continue;

      const occId = `occ_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
      const now = referenceTimeIso;
      const nextMs = Math.max(Date.parse(scheduledFor), Date.parse(now)) + sched.interval_minutes * 60_000;
      const nextRunAt = new Date(nextMs).toISOString();

      let labRunId: string | null = null;
      let pipelineRunId: string | null = null;
      let status: ScheduleOccurrenceRecord["status"] = "triggered";
      let detail: string | null = null;

      try {
        if (sched.target_kind === "scenario") {
          const scenario = this.getScenario(sched.target_id);
          if (!scenario) throw new Error(`Brak scenariusza ${sched.target_id}`);
          const versionId =
            sched.version_policy === "active"
              ? (scenario.active_version_id ?? scenario.latest_version_id)
              : scenario.latest_version_id;
          const activeOverlap = this.db
            .prepare(
              "SELECT lab_run_id FROM lab_runs WHERE scenario_id = ? AND status IN ('queued', 'running', 'reconciling') LIMIT 1",
            )
            .get(sched.target_id) as { lab_run_id: string } | undefined;
          if (activeOverlap) {
            status = "skipped_overlap";
            detail = `Pominięto z powodu aktywnego wykonania ${activeOverlap.lab_run_id}.`;
          } else {
            const { run } = this.enqueueRun({
              scenario_id: sched.target_id,
              version_id: versionId,
              environment_id: sched.environment_id,
              target_checkout: sched.target_checkout,
              trigger_source: "schedule",
              requested_by: `schedule:${sched.schedule_id}`,
              idempotency_key: `sched:${logicalKey}`,
            });
            labRunId = run.lab_run_id;
            detail = `Uruchomiono ${run.lab_run_id} (${run.version_id}).`;
          }
        } else if (sched.target_kind === "suite") {
          const res = this.runSuite(sched.target_id, {
            environment_id: sched.environment_id,
            target_checkout: sched.target_checkout,
            trigger_source: "schedule",
            requested_by: `schedule:${sched.schedule_id}`,
            idempotency_key: `sched:${logicalKey}`,
          });
          labRunId = res.runs[0]?.lab_run_id ?? null;
          detail = `Zlecono zestaw '${res.suite.name}' (${res.runs.length} scenariuszy).`;
        } else {
          const activeOverlap = this.db
            .prepare(
              "SELECT pipeline_run_id FROM pipeline_runs WHERE pipeline_id = ? AND status IN ('queued', 'running') LIMIT 1",
            )
            .get(sched.target_id) as { pipeline_run_id: string } | undefined;
          if (activeOverlap) {
            status = "skipped_overlap";
            detail = `Pominięto z powodu aktywnego pipeline'u ${activeOverlap.pipeline_run_id}.`;
          } else {
            const res = this.startPipelineRun(sched.target_id, {
              environment_id: sched.environment_id,
              target_checkout: sched.target_checkout,
              trigger_source: "schedule",
              requested_by: `schedule:${sched.schedule_id}`,
              idempotency_key: `sched:${logicalKey}`,
            });
            pipelineRunId = res.pipeline_run.pipeline_run_id;
            detail = `Uruchomiono pipeline ${pipelineRunId}.`;
          }
        }
      } catch (err) {
        status = "failed";
        detail = err instanceof Error ? err.message : String(err);
      }

      this.db
        .prepare(
          `INSERT INTO schedule_occurrences (
            occurrence_id, schedule_id, logical_key, scheduled_for, status,
            lab_run_id, pipeline_run_id, detail, created_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)`,
        )
        .run(occId, sched.schedule_id, logicalKey, scheduledFor, status, labRunId, pipelineRunId, detail, now);

      this.db
        .prepare("UPDATE schedules SET last_triggered_at = ?, next_run_at = ?, updated_at = ? WHERE schedule_id = ?")
        .run(now, nextRunAt, now, sched.schedule_id);

      triggered.push({
        occurrence_id: occId,
        schedule_id: sched.schedule_id,
        logical_key: logicalKey,
        scheduled_for: scheduledFor,
        status,
        lab_run_id: labRunId,
        pipeline_run_id: pipelineRunId,
        detail,
        created_at: now,
      });
    }
    return triggered;
  }

  exportSqliteBackup(destFilePath: string): { path: string; size_bytes: number; sha256: string } {
    const resolved = path.resolve(destFilePath);
    mkdirSync(path.dirname(resolved), { recursive: true });
    if (existsSync(resolved)) {
      rmSync(resolved, { force: true });
    }
    // Consistent online SQLite snapshot safe under WAL mode.
    const escaped = resolved.replace(/'/g, "''");
    this.db.exec(`VACUUM INTO '${escaped}';`);
    const buf = readFileSync(resolved);
    return {
      path: resolved,
      size_bytes: buf.length,
      sha256: sha256Buffer(buf),
    };
  }

  // ── FullMagValid Hub: Users, Sessions, Machine API Tokens, Dedup Lookup & GitHub Issues ──

  private mapUser(row: Record<string, unknown>): AuthUserRecord {
    return {
      user_id: String(row.user_id),
      github_id: Number(row.github_id),
      github_login: String(row.github_login),
      display_name: row.display_name === null || row.display_name === undefined ? null : String(row.display_name),
      avatar_url: row.avatar_url === null || row.avatar_url === undefined ? null : String(row.avatar_url),
      role: row.role === "admin" ? "admin" : "member",
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
      last_login_at: String(row.last_login_at),
    };
  }

  private mapApiToken(row: Record<string, unknown>): ApiTokenRecord {
    return {
      token_id: String(row.token_id),
      owner_user_id: String(row.owner_user_id),
      owner_github_login:
        row.owner_github_login === null || row.owner_github_login === undefined
          ? null
          : String(row.owner_github_login),
      label: String(row.label),
      token_prefix: String(row.token_prefix),
      scopes: JSON.parse(String(row.scopes_json || "[]")) as ApiTokenScope[],
      worker_id: row.worker_id === null || row.worker_id === undefined ? null : String(row.worker_id),
      worker_type:
        row.worker_type === "runner-solver" || row.worker_type === "runner-ui" ? row.worker_type : null,
      allowed_environment_ids: JSON.parse(String(row.allowed_environments_json || "[]")) as string[],
      created_at: String(row.created_at),
      last_used_at: row.last_used_at === null || row.last_used_at === undefined ? null : String(row.last_used_at),
      revoked_at: row.revoked_at === null || row.revoked_at === undefined ? null : String(row.revoked_at),
    };
  }

  private mapGitHubIssueLink(row: Record<string, unknown>): GitHubIssueLinkRecord {
    return {
      link_id: String(row.link_id),
      scenario_id: String(row.scenario_id),
      profile: String(row.profile),
      repo: String(row.repo),
      issue_number: Number(row.issue_number),
      issue_url: String(row.issue_url),
      state: row.state === "closed" ? "closed" : "open",
      last_lab_run_id:
        row.last_lab_run_id === null || row.last_lab_run_id === undefined ? null : String(row.last_lab_run_id),
      last_commit_sha:
        row.last_commit_sha === null || row.last_commit_sha === undefined ? null : String(row.last_commit_sha),
      created_at: String(row.created_at),
      updated_at: String(row.updated_at),
    };
  }

  upsertGitHubUser(input: {
    readonly github_id: number;
    readonly github_login: string;
    readonly display_name?: string | null;
    readonly avatar_url?: string | null;
    readonly role?: HubUserRole;
  }): AuthUserRecord {
    const now = nowIso();
    const login = input.github_login.trim();
    if (!login || !Number.isInteger(input.github_id) || input.github_id <= 0) {
      throw new ValidationError("Nieprawidłowe dane użytkownika GitHub.");
    }
    const existing = this.db
      .prepare("SELECT * FROM users WHERE github_id = ?")
      .get(input.github_id) as Record<string, unknown> | undefined;

    if (existing) {
      const nextRole: HubUserRole = input.role ?? (existing.role === "admin" ? "admin" : "member");
      this.db
        .prepare(
          `UPDATE users
           SET github_login = ?, display_name = ?, avatar_url = ?, role = ?, updated_at = ?, last_login_at = ?
           WHERE user_id = ?`,
        )
        .run(
          login,
          input.display_name ?? null,
          input.avatar_url ?? null,
          nextRole,
          now,
          now,
          String(existing.user_id),
        );
      const updated = this.db
        .prepare("SELECT * FROM users WHERE user_id = ?")
        .get(String(existing.user_id)) as Record<string, unknown>;
      return this.mapUser(updated);
    }

    const userId = `usr_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
    const role: HubUserRole = input.role ?? "member";
    this.db
      .prepare(
        `INSERT INTO users (
          user_id, github_id, github_login, display_name, avatar_url, role, created_at, updated_at, last_login_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      )
      .run(
        userId,
        input.github_id,
        login,
        input.display_name ?? null,
        input.avatar_url ?? null,
        role,
        now,
        now,
        now,
      );
    const created = this.db
      .prepare("SELECT * FROM users WHERE user_id = ?")
      .get(userId) as Record<string, unknown>;
    return this.mapUser(created);
  }

  createUserSession(
    userId: string,
    ttlSeconds: number,
  ): { readonly rawToken: string; readonly session: UserSessionRecord } {
    const now = new Date();
    const nowStr = now.toISOString();
    const expiresAt = new Date(now.getTime() + Math.max(60, ttlSeconds) * 1000).toISOString();
    const sessionId = `ses_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
    const rawToken = `fmvs_${randomBytes(32).toString("base64url")}`;
    const tokenHash = createHash("sha256").update(rawToken, "utf8").digest("hex");

    this.db
      .prepare(
        `INSERT INTO user_sessions (
          session_id, user_id, token_hash, expires_at, revoked_at, created_at, last_seen_at
        ) VALUES (?, ?, ?, ?, NULL, ?, ?)`,
      )
      .run(sessionId, userId, tokenHash, expiresAt, nowStr, nowStr);

    return {
      rawToken,
      session: {
        session_id: sessionId,
        user_id: userId,
        expires_at: expiresAt,
        revoked_at: null,
        created_at: nowStr,
        last_seen_at: nowStr,
      },
    };
  }

  resolveUserSession(
    rawToken: string,
  ): { readonly user: AuthUserRecord; readonly session: UserSessionRecord } | null {
    const trimmed = rawToken.trim();
    if (!trimmed) return null;
    const tokenHash = createHash("sha256").update(trimmed, "utf8").digest("hex");
    const row = this.db
      .prepare(
        `SELECT s.session_id, s.user_id, s.expires_at, s.revoked_at, s.created_at AS session_created_at, s.last_seen_at,
                u.github_id, u.github_login, u.display_name, u.avatar_url, u.role,
                u.created_at AS user_created_at, u.updated_at AS user_updated_at, u.last_login_at
         FROM user_sessions s
         JOIN users u ON u.user_id = s.user_id
         WHERE s.token_hash = ?`,
      )
      .get(tokenHash) as Record<string, unknown> | undefined;
    if (!row) return null;
    if (row.revoked_at !== null) return null;
    if (Date.parse(String(row.expires_at)) <= Date.now()) return null;

    const now = nowIso();
    this.db.prepare("UPDATE user_sessions SET last_seen_at = ? WHERE session_id = ?").run(now, String(row.session_id));

    return {
      user: {
        user_id: String(row.user_id),
        github_id: Number(row.github_id),
        github_login: String(row.github_login),
        display_name: row.display_name === null ? null : String(row.display_name),
        avatar_url: row.avatar_url === null ? null : String(row.avatar_url),
        role: row.role === "admin" ? "admin" : "member",
        created_at: String(row.user_created_at),
        updated_at: String(row.user_updated_at),
        last_login_at: String(row.last_login_at),
      },
      session: {
        session_id: String(row.session_id),
        user_id: String(row.user_id),
        expires_at: String(row.expires_at),
        revoked_at: null,
        created_at: String(row.session_created_at),
        last_seen_at: now,
      },
    };
  }

  revokeUserSession(rawToken: string): void {
    const trimmed = rawToken.trim();
    if (!trimmed) return;
    const tokenHash = createHash("sha256").update(trimmed, "utf8").digest("hex");
    this.db
      .prepare("UPDATE user_sessions SET revoked_at = ? WHERE token_hash = ? AND revoked_at IS NULL")
      .run(nowIso(), tokenHash);
  }

  assertWorkerOwnsActiveAttempt(attemptId: string, workerId: string): void {
    const row = this.db
      .prepare(
        `SELECT status, claimed_by_worker_id
           FROM run_attempts
          WHERE attempt_id = ?`,
      )
      .get(attemptId) as { status: string; claimed_by_worker_id: string | null } | undefined;
    if (!row) {
      throw new NotFoundError(`Nie znaleziono próby '${attemptId}'.`);
    }
    if (row.claimed_by_worker_id !== workerId || (row.status !== "running" && row.status !== "reconciling")) {
      throw new ForbiddenError(
        `Wykonawca '${workerId}' nie posiada aktywnej dzierżawy próby '${attemptId}'.`,
      );
    }
  }

  createApiToken(input: {
    readonly owner_user_id: string;
    readonly label: string;
    readonly scopes: readonly ApiTokenScope[];
    readonly worker_id?: string | null;
    readonly worker_type?: "runner-solver" | "runner-ui" | null;
    readonly allowed_environment_ids?: readonly string[];
  }): { readonly rawToken: string; readonly token: ApiTokenRecord } {
    const label = typeof input.label === "string" ? input.label.trim() : "";
    if (!label) {
      throw new ValidationError("Pole label tokenu jest wymagane.");
    }
    const validScopes = new Set<ApiTokenScope>([
      "worker:solver",
      "worker:ui",
      "provisioner",
      "reporter",
      "operator",
    ]);
    const scopes = Array.from(new Set(input.scopes.filter((s): s is ApiTokenScope => validScopes.has(s))));
    if (scopes.length === 0) {
      throw new ValidationError("Token musi posiadać co najmniej jeden zakres uprawnień (scope).");
    }
    const workerId = input.worker_id?.trim() || null;
    const workerType = input.worker_type ?? null;
    if (workerType !== null && workerType !== "runner-solver" && workerType !== "runner-ui") {
      throw new ValidationError("Nieprawidłowa wartość worker_type (dozwolone: runner-solver, runner-ui).");
    }
    if ((scopes.includes("worker:solver") || scopes.includes("worker:ui")) && (!workerId || !workerType)) {
      throw new ValidationError("Token workera wymaga worker_id oraz worker_type.");
    }
    const now = nowIso();
    const tokenId = `tok_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
    const rawToken = `fmv_${randomBytes(32).toString("base64url")}`;
    const tokenPrefix = rawToken.slice(0, 12);
    const tokenHash = createHash("sha256").update(rawToken, "utf8").digest("hex");
    const allowedEnvs = (input.allowed_environment_ids ?? []).map((e) => e.trim()).filter(Boolean);

    this.db
      .prepare(
        `INSERT INTO api_tokens (
          token_id, owner_user_id, label, token_prefix, token_hash, scopes_json,
          worker_id, worker_type, allowed_environments_json, created_at, last_used_at, revoked_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL)`,
      )
      .run(
        tokenId,
        input.owner_user_id,
        label,
        tokenPrefix,
        tokenHash,
        JSON.stringify(scopes),
        workerId,
        workerType,
        JSON.stringify(allowedEnvs),
        now,
      );

    const row = this.db
      .prepare(
        `SELECT t.*, u.github_login AS owner_github_login
         FROM api_tokens t LEFT JOIN users u ON u.user_id = t.owner_user_id
         WHERE t.token_id = ?`,
      )
      .get(tokenId) as Record<string, unknown>;
    return { rawToken, token: this.mapApiToken(row) };
  }

  listApiTokens(ownerUserId?: string): ApiTokenRecord[] {
    const rows = ownerUserId
      ? (this.db
          .prepare(
            `SELECT t.*, u.github_login AS owner_github_login
             FROM api_tokens t LEFT JOIN users u ON u.user_id = t.owner_user_id
             WHERE t.owner_user_id = ?
             ORDER BY t.created_at DESC`,
          )
          .all(ownerUserId) as Record<string, unknown>[])
      : (this.db
          .prepare(
            `SELECT t.*, u.github_login AS owner_github_login
             FROM api_tokens t LEFT JOIN users u ON u.user_id = t.owner_user_id
             ORDER BY t.created_at DESC`,
          )
          .all() as Record<string, unknown>[]);
    return rows.map((r) => this.mapApiToken(r));
  }

  resolveApiToken(rawToken: string): ApiTokenRecord | null {
    const trimmed = rawToken.trim();
    if (!trimmed.startsWith("fmv_")) return null;
    const tokenHash = createHash("sha256").update(trimmed, "utf8").digest("hex");
    const row = this.db
      .prepare(
        `SELECT t.*, u.github_login AS owner_github_login
         FROM api_tokens t LEFT JOIN users u ON u.user_id = t.owner_user_id
         WHERE t.token_hash = ? AND t.revoked_at IS NULL`,
      )
      .get(tokenHash) as Record<string, unknown> | undefined;
    if (!row) return null;
    const now = nowIso();
    this.db.prepare("UPDATE api_tokens SET last_used_at = ? WHERE token_id = ?").run(now, String(row.token_id));
    return this.mapApiToken({ ...row, last_used_at: now });
  }

  revokeApiToken(tokenId: string, actorUserId: string, isAdmin: boolean): boolean {
    const existing = this.db
      .prepare("SELECT token_id, owner_user_id, revoked_at FROM api_tokens WHERE token_id = ?")
      .get(tokenId) as { token_id: string; owner_user_id: string; revoked_at: string | null } | undefined;
    if (!existing || existing.revoked_at !== null) return false;
    if (!isAdmin && existing.owner_user_id !== actorUserId) return false;
    this.db.prepare("UPDATE api_tokens SET revoked_at = ? WHERE token_id = ?").run(nowIso(), tokenId);
    return true;
  }

  lookupValidationCache(input: {
    readonly scenario_id: string;
    readonly version_id?: string | null;
    readonly environment_id?: string | null;
    readonly target_commit: string | null;
    readonly target_dirty?: boolean;
    readonly requested_profile?: string | null;
  }): ValidationCacheLookupResult {
    if (input.target_dirty) {
      return { validation_key: null, status: "ineligible_dirty", existing_run: null };
    }
    this.reconcileExpiredLeases();
    const scenario = this.getScenario(input.scenario_id);
    if (!scenario) {
      return { validation_key: null, status: "miss", existing_run: null };
    }
    const pinnedVersionId = input.version_id ?? scenario.active_version_id ?? scenario.latest_version_id;
    const version = this.getVersion(pinnedVersionId);
    if (!version || version.scenario_id !== scenario.scenario_id) {
      return { validation_key: null, status: "miss", existing_run: null };
    }
    const profile = input.requested_profile?.trim() || version.profile;
    let resolvedEnvId = input.environment_id?.trim() || null;
    if (!resolvedEnvId) {
      const needsGpu = profileRequiresGpu(profile);
      const envs = this.listEnvironments().filter(
        (e) =>
          e.supported_modes.includes(version.mode) &&
          (!needsGpu || (e.hardware_profile.gpu_available === true && e.capabilities.includes("gpu"))),
      );
      const picked =
        envs.find((e) => e.status === "online" && e.target_key === version.target) ??
        envs.find((e) => e.status === "online" && e.default_profile === profile) ??
        envs.find((e) => e.status === "online" && !e.capabilities.includes("fullmag-checkout-provision")) ??
        envs.find((e) => e.status === "online") ??
        envs[0];
      resolvedEnvId = picked?.environment_id ?? null;
    }
    const validationKey = computeValidationKey({
      commitSha: input.target_commit,
      targetDirty: false,
      scenarioId: scenario.scenario_id,
      packageSha256: version.package_sha256,
      requestedProfile: profile,
      environmentId: resolvedEnvId,
    });
    if (!validationKey) {
      return { validation_key: null, status: "miss", existing_run: null };
    }
    const certifiedHit = this.db
      .prepare(
        `SELECT lab_run_id FROM lab_runs
         WHERE validation_key = ? AND status = 'completed' AND verdict IN ('passed', 'failed')
         ORDER BY created_at DESC LIMIT 1`,
      )
      .get(validationKey) as { lab_run_id: string } | undefined;
    if (certifiedHit) {
      return {
        validation_key: validationKey,
        status: "cache_hit",
        existing_run: this.getRun(certifiedHit.lab_run_id),
      };
    }
    const inflightHit = this.db
      .prepare(
        `SELECT lab_run_id FROM lab_runs
         WHERE validation_key = ? AND status IN ('queued', 'running')
         ORDER BY created_at DESC LIMIT 1`,
      )
      .get(validationKey) as { lab_run_id: string } | undefined;
    if (inflightHit) {
      return {
        validation_key: validationKey,
        status: "in_progress",
        existing_run: this.getRun(inflightHit.lab_run_id),
      };
    }
    return { validation_key: validationKey, status: "miss", existing_run: null };
  }

  getOpenGitHubIssueLink(scenarioId: string, profile: string): GitHubIssueLinkRecord | null {
    const row = this.db
      .prepare(
        `SELECT * FROM github_issue_links
         WHERE scenario_id = ? AND profile = ? AND state = 'open'
         ORDER BY updated_at DESC LIMIT 1`,
      )
      .get(scenarioId, profile) as Record<string, unknown> | undefined;
    return row ? this.mapGitHubIssueLink(row) : null;
  }

  upsertGitHubIssueLink(input: {
    readonly scenario_id: string;
    readonly profile: string;
    readonly repo: string;
    readonly issue_number: number;
    readonly issue_url: string;
    readonly state: "open" | "closed";
    readonly last_lab_run_id?: string | null;
    readonly last_commit_sha?: string | null;
  }): GitHubIssueLinkRecord {
    const now = nowIso();
    const existing = this.db
      .prepare(
        `SELECT * FROM github_issue_links
         WHERE scenario_id = ? AND profile = ? AND issue_number = ?`,
      )
      .get(input.scenario_id, input.profile, input.issue_number) as Record<string, unknown> | undefined;

    let linkId: string;
    if (existing) {
      linkId = String(existing.link_id);
      this.db
        .prepare(
          `UPDATE github_issue_links
           SET state = ?, issue_url = ?, last_lab_run_id = ?, last_commit_sha = ?, updated_at = ?
           WHERE link_id = ?`,
        )
        .run(
          input.state,
          input.issue_url,
          input.last_lab_run_id ?? null,
          input.last_commit_sha ?? null,
          now,
          linkId,
        );
    } else {
      linkId = `ghl_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
      this.db
        .prepare(
          `INSERT INTO github_issue_links (
            link_id, scenario_id, profile, repo, issue_number, issue_url, state,
            last_lab_run_id, last_commit_sha, created_at, updated_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
        )
        .run(
          linkId,
          input.scenario_id,
          input.profile,
          input.repo,
          input.issue_number,
          input.issue_url,
          input.state,
          input.last_lab_run_id ?? null,
          input.last_commit_sha ?? null,
          now,
          now,
        );
    }

    if (input.last_lab_run_id) {
      this.db
        .prepare(
          `UPDATE lab_runs
           SET github_issue_number = ?, github_issue_url = ?, updated_at = ?
           WHERE lab_run_id = ?`,
        )
        .run(input.issue_number, input.issue_url, now, input.last_lab_run_id);
      const updatedRun = this.getRun(input.last_lab_run_id);
      if (updatedRun) {
        this.emitStream("run.updated", { run: updatedRun }, { lab_run_id: updatedRun.lab_run_id });
      }
    }

    const row = this.db
      .prepare("SELECT * FROM github_issue_links WHERE link_id = ?")
      .get(linkId) as Record<string, unknown>;
    return this.mapGitHubIssueLink(row);
  }
}

export { expectedEntrypointForMode };
