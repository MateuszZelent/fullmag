import { createHash, randomUUID } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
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
  type AttemptArtifactRecord,
  type AttemptEvidenceRecord,
  type AttemptEventRecord,
  type AttemptTelemetrySummary,
  type CertifiedAttemptResult,
  type EnvironmentRecord,
  type LabRunRecord,
  type NumericCloseAssertion,
  type PackageBundleRecord,
  type PortalStatusSnapshot,
  type ReferenceArtifactInput,
  type ReferenceArtifactRecord,
  type ResourceReservationRecord,
  type RunAttemptRecord,
  type RunTriggerSource,
  type ScenarioDetailRecord,
  type ScenarioDraftInput,
  type ScenarioManifestV1,
  type ScenarioMode,
  type ScenarioRecord,
  type ScenarioVersionRecord,
  type UiScope,
  type Verdict,
  type WorkerArtifactUploadRequest,
  type WorkerClaimAssignment,
  type WorkerClaimRequest,
  type WorkerCompleteAttemptRequest,
  type WorkerEventBatchRequest,
  type WorkerHeartbeatRequest,
  type WorkerRegisterInput,
  type WorkerRegistrationRecord,
  type WorkerType,
} from "@testlab/contracts";
import {
  evaluateAttemptVerdict,
  evaluateNumericClose,
  evaluateTelemetryCompleteness,
  extractNumericPayloadField,
} from "@testlab/verification";

import {
  ConflictError,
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
  readonly trigger_source?: RunTriggerSource;
  readonly requested_by?: string;
  readonly idempotency_key?: string | null;
}

export interface EnqueueRunResult {
  readonly run: LabRunRecord;
  readonly reused: boolean;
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

const MAX_ARTIFACT_BYTES = 16 * 1024 * 1024;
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

function nowIso(): string {
  return new Date().toISOString();
}

function addSecondsIso(seconds: number): string {
  return new Date(Date.now() + seconds * 1000).toISOString();
}

export class TestLabStore {
  readonly dbPath: string;
  readonly artifactsDir: string;
  private readonly db: DatabaseSync;

  constructor(options: TestLabStoreOptions) {
    this.dbPath = options.dbPath;
    this.artifactsDir = options.artifactsDir;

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

  close(): void {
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
    const dir = path.join(this.artifactsDir, "packages", packageSha256);
    mkdirSync(dir, { recursive: true });
    writeFileSync(path.join(dir, "scenario.yaml"), manifestYaml, "utf8");
    for (const [relPath, content] of Object.entries(extraFiles)) {
      const safe = sanitizeRelativePath(relPath, "package_file");
      const target = path.resolve(dir, safe);
      if (!target.startsWith(`${path.resolve(dir)}${path.sep}`)) {
        throw new ValidationError(`Nieprawidłowa ścieżka pliku pakietu '${relPath}'.`);
      }
      mkdirSync(path.dirname(target), { recursive: true });
      writeFileSync(target, content, "utf8");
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
    const packageSha256 = computePackageSha256(manifestYaml, extraFiles);
    const author =
      typeof input.author === "string" && input.author.trim().length > 0
        ? input.author.trim()
        : "operator";
    const key = idempotencyKey && idempotencyKey.trim().length > 0 ? idempotencyKey.trim() : null;
    const payloadHash = sha256Json({ manifest, author, extraFiles });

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
          ) VALUES (?, ?, ?, ?, ?, ?, 'draft', NULL, ?, 1, ?, ?)`,
        )
        .run(
          manifest.scenario_id,
          manifest.title,
          manifest.goal ?? "",
          author,
          manifest.mode,
          manifest.mode === "ui" ? (manifest.ui_scope ?? null) : null,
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
          ) VALUES (?, ?, 1, 'testlab/v1', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'draft', ?, ?, ?, ?)`,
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
          input.source_commit ?? null,
          packageSha256,
          input.authoring_session_id ?? null,
          key,
          payloadHash,
          author,
          now,
        );

      return manifest.scenario_id;
    });

    this.writePackageSnapshot(packageSha256, manifestYaml, extraFiles);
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
    const packageSha256 = computePackageSha256(manifestYaml, extraFiles);
    const author =
      typeof input.author === "string" && input.author.trim().length > 0
        ? input.author.trim()
        : existingScenario.author;
    const key = idempotencyKey && idempotencyKey.trim().length > 0 ? idempotencyKey.trim() : null;
    const payloadHash = sha256Json({ scenarioId, manifest, author, extraFiles });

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
          ) VALUES (?, ?, ?, 'testlab/v1', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'draft', ?, ?, ?, ?)`,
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
          input.source_commit ?? null,
          packageSha256,
          input.authoring_session_id ?? null,
          key,
          payloadHash,
          author,
          now,
        );

      this.db
        .prepare(
          `UPDATE scenarios
             SET title = ?, goal = ?, ui_scope = ?, latest_version_id = ?,
                 latest_version_number = ?, updated_at = ?
           WHERE scenario_id = ?`,
        )
        .run(
          manifest.title,
          manifest.goal ?? "",
          manifest.mode === "ui" ? (manifest.ui_scope ?? null) : null,
          versionId,
          nextNumber,
          now,
          scenarioId,
        );

      return { versionId, reused: false };
    });

    if (!outcome.reused) {
      this.writePackageSnapshot(packageSha256, manifestYaml, extraFiles);
    }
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
      throw new ValidationError("Rozmiar artefaktu przekracza limit 16 MiB.");
    }
    const safeRel = sanitizeRelativePath(req.relative_path, "relative_path");
    const contentType =
      typeof req.content_type === "string" && req.content_type.trim().length > 0
        ? req.content_type.trim()
        : "application/octet-stream";
    const producer: "worker" | "observer" = req.producer === "observer" ? "observer" : "worker";

    this.reconcileExpiredLeases();
    return this.runInTransaction(() => {
      this.assertValidLease(attemptId, req.worker_id, req.lease_token, req.lease_generation);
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
        reservations,
        evidence,
        telemetry,
        artifacts,
        result: parsedResult,
      };
    });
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
    const scenario = this.getScenario(input.scenario_id);
    if (!scenario) {
      throw new NotFoundError(`Nie znaleziono scenariusza '${input.scenario_id}'.`);
    }

    const pinnedVersionId =
      input.version_id && input.version_id.trim().length > 0
        ? input.version_id.trim()
        : scenario.active_version_id ?? scenario.latest_version_id;
    const version = this.getVersion(pinnedVersionId);
    if (!version || version.scenario_id !== scenario.scenario_id) {
      throw new NotFoundError(
        `Wersja '${pinnedVersionId}' nie należy do scenariusza '${scenario.scenario_id}'.`,
      );
    }

    const envs = this.listEnvironments();
    const resolvedEnv = input.environment_id
      ? envs.find((e) => e.environment_id === input.environment_id)
      : envs.find(
          (e) =>
            e.supported_modes.includes(version.mode) &&
            (e.target_key === version.target || e.default_profile === version.profile),
        ) ?? envs.find((e) => e.supported_modes.includes(version.mode));

    if (!resolvedEnv) {
      throw new ValidationError("Brak zarejestrowanego środowiska dla wybranego scenariusza.", [
        {
          field: "environment_id",
          code: "ENVIRONMENT_NOT_FOUND",
          message: "Wskaż poprawne środowisko obsługujące tryb scenariusza.",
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

    const requestedProfile =
      input.requested_profile && input.requested_profile.trim().length > 0
        ? input.requested_profile.trim()
        : version.profile;
    const triggerSource: RunTriggerSource = input.trigger_source ?? "portal";
    const requestedBy =
      input.requested_by && input.requested_by.trim().length > 0
        ? input.requested_by.trim()
        : "operator";
    const key =
      input.idempotency_key && input.idempotency_key.trim().length > 0
        ? input.idempotency_key.trim()
        : null;
    const payloadHash = sha256Json({
      scenario_id: scenario.scenario_id,
      version_id: version.version_id,
      environment_id: resolvedEnv.environment_id,
      requested_profile: requestedProfile,
    });

    const outcome = this.runInTransaction(() => {
      if (key) {
        const existing = this.db
          .prepare("SELECT lab_run_id, request_payload_hash FROM lab_runs WHERE idempotency_key = ?")
          .get(key) as { lab_run_id: string; request_payload_hash: string | null } | undefined;
        if (existing) {
          if (existing.request_payload_hash !== payloadHash) {
            throw new ConflictError(
              "Powtórzony klucz idempotencji z inną treścią żądania RUN.",
              "IDEMPOTENCY_CONFLICT",
            );
          }
          return { labRunId: existing.lab_run_id, reused: true };
        }
      }

      const now = nowIso();
      const labRunId = `run_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
      const attemptId = `att_${randomUUID().replace(/-/g, "").slice(0, 12)}`;

      this.db
        .prepare(
          `INSERT INTO lab_runs (
            lab_run_id, trigger_source, scenario_id, version_id, mode, ui_scope,
            environment_id, requested_profile, status, verdict, idempotency_key,
            request_payload_hash, requested_by, cancel_requested_at, created_at, updated_at
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'queued', NULL, ?, ?, ?, NULL, ?, ?)`,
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
            status, wait_reason, lease_generation, queued_at, created_at, updated_at
          ) VALUES (?, ?, 1, ?, ?, ?, ?, ?, ?, 'queued', 'Oczekuje na dostępnego wykonawcę', 0, ?, ?, ?)`,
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
          now,
          now,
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
          required_resources: requiredResourcesForExecution(version.mode, version.ui_scope),
        },
      });

      return { labRunId, reused: false };
    });

    const run = this.getRun(outcome.labRunId);
    if (!run) {
      throw new Error("Failed to read newly queued run.");
    }
    return { run, reused: outcome.reused };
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
        .prepare("SELECT worker_id FROM workers WHERE worker_id = ?")
        .get(workerId);
      if (existing) {
        this.db
          .prepare(
            `UPDATE workers
                SET worker_type = ?, supported_modes_json = ?, capabilities_json = ?,
                    environment_ids_json = ?, status = 'online', last_heartbeat_at = ?
              WHERE worker_id = ?`,
          )
          .run(
            input.worker_type,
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
    const restrictedEnvs =
      Array.isArray(request.environment_ids) && request.environment_ids.length > 0
        ? new Set(request.environment_ids.map(String))
        : null;

    this.registerWorker({
      worker_id: workerId,
      worker_type: request.worker_type,
      supported_modes: allowedModes,
      capabilities: request.capabilities,
      environment_ids: request.environment_ids,
    });

    return this.runInTransaction(() => {
      const now = nowIso();
      this.transitionExpiredLeasesToReconciling(now);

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
        }

        if (blockedResource) {
          this.db
            .prepare("UPDATE run_attempts SET wait_reason = ?, updated_at = ? WHERE attempt_id = ?")
            .run(`Oczekuje na zasób ${blockedResource} w środowisku ${envId}`, now, attemptId);
          continue;
        }

        const version = this.getVersion(String(candidate.version_id));
        const environment = this.getEnvironment(envId);
        if (!version || !environment) {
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
  }

  private assertValidLease(
    attemptId: string,
    workerId: string,
    leaseToken: string,
    leaseGeneration: number,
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
      const attempt = this.assertValidLease(
        attemptId,
        req.worker_id,
        req.lease_token,
        req.lease_generation,
      );
      const now = nowIso();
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

    return this.runInTransaction(() => {
      const attempt = this.assertValidLease(
        attemptId,
        req.worker_id,
        req.lease_token,
        req.lease_generation,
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
      return created;
    });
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
      const attempt = this.assertValidLease(
        attemptId,
        req.worker_id,
        req.lease_token,
        req.lease_generation,
      );
      const now = nowIso();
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

        const comparison = evaluateNumericClose({
          actual: extractedActual.value,
          reference: extractedRef.value,
          atol: assertion.atol,
          rtol: assertion.rtol,
          actualUnit: extractedActual.unit ?? assertion.unit,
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
              unit: extractedRef.unit ?? refRecord.unit,
              reference_sha256: refSha,
              field: assertion.reference.field,
            },
            observed: {
              value: extractedActual.value,
              unit: extractedActual.unit ?? assertion.unit,
              field: assertion.actual.field,
            },
            deviation: {
              max_deviation: comparison.maxDeviation,
              allowed_tolerance: comparison.allowedTolerance,
              worst_index: comparison.worstIndex,
              reason: comparison.reason,
              atol: assertion.atol,
              rtol: assertion.rtol,
            },
            passed: comparison.passed,
            observed_at: now,
          },
          incompleteReason: null,
        };
      };

      const verifyModeActive = req.verify_artifacts === true || uploadedArtifacts.length > 0;

      if (version) {
        const handledIds = new Set<string>();
        for (const assertion of version.manifest.assertions) {
          if (assertion.kind === "numeric.close") {
            const workerEv = workerEvidenceByAssertion.get(assertion.assertion_id);
            const shouldVerify =
              verifyModeActive || Boolean(assertion.reference.sha256) || !workerEv;
            if (shouldVerify && req.status === "completed") {
              handledIds.add(assertion.assertion_id);
              const res = evaluateNumericAssertionFromArtifacts(assertion);
              if (res.evidence) {
                finalEvidenceItems.push(res.evidence);
              }
              if (res.incompleteReason) {
                portalIncompleteReasons.push(res.incompleteReason);
              }
              continue;
            }
          } else if (assertion.kind === "solver.completed" && verifyModeActive && req.status === "completed") {
            handledIds.add(assertion.assertion_id);
            const workerEv = workerEvidenceByAssertion.get(assertion.assertion_id);
            const hasExecId = Boolean(targetExecutionId && targetExecutionId.trim().length > 0);
            const solverDone = req.solver_completed === true || workerEv?.passed === true;
            const resolvedProf = req.resolved_profile ?? String(attempt.requested_profile);
            const profileMatches =
              !assertion.expected_profile || resolvedProf === assertion.expected_profile;

            if (!hasExecId) {
              portalIncompleteReasons.push(`MISSING_TARGET_EXECUTION_ID:${assertion.assertion_id}`);
            } else {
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
                },
                observed: {
                  completed: solverDone,
                  profile: resolvedProf,
                  exit_code: req.solver_exit_code ?? null,
                  target_execution_id: targetExecutionId,
                },
                deviation: profileMatches
                  ? null
                  : {
                      reason: "PROFILE_MISMATCH",
                      expected_profile: assertion.expected_profile,
                      resolved_profile: resolvedProf,
                    },
                passed: solverDone && profileMatches,
                observed_at: now,
              });
            }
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

      if (req.telemetry || (req.verify_artifacts === true && requiresSolver && req.status === "completed")) {
        const requestedProfileForTelemetry =
          req.telemetry?.requested_profile ?? String(attempt.requested_profile);
        const completeness = evaluateTelemetryCompleteness(
          requestedProfileForTelemetry,
          req.telemetry ?? null,
          req.solver_duration_ms ?? (attempt.solver_duration_ms === null ? null : Number(attempt.solver_duration_ms)),
        );
        telemetryComplete = completeness.complete;
        const t = req.telemetry;
        const telemetrySummary: AttemptTelemetrySummary = {
          attempt_id: attemptId,
          target_execution_id: t?.target_execution_id ?? targetExecutionId,
          requested_profile: requestedProfileForTelemetry,
          resolved_profile: t?.resolved_profile ?? req.resolved_profile ?? null,
          telemetry_profile_version: t?.telemetry_profile_version ?? completeness.profile.version,
          telemetry_complete: completeness.complete,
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
              vram_peak_bytes, telemetry_jsonl_path, telemetry_jsonl_sha256, recorded_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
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
            telemetrySummary.telemetry_jsonl_path,
            telemetrySummary.telemetry_jsonl_sha256,
            telemetrySummary.recorded_at,
          );
      }

      let finalVerdict: Verdict;
      let evaluationReasons: string[] = [...portalIncompleteReasons];
      if (req.status === "cancelled") {
        finalVerdict = "cancelled";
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
        evaluationReasons = Array.from(new Set([...portalIncompleteReasons, ...evaluation.reasons]));
        if (req.status === "failed" && evaluation.verdict === "passed") {
          finalVerdict = "failed";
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

      this.db
        .prepare(
          `UPDATE run_attempts
              SET status = ?,
                  verdict = ?,
                  resolved_profile = COALESCE(?, resolved_profile),
                  target_software_version = COALESCE(?, target_software_version),
                  target_execution_id = ?,
                  solver_duration_ms = COALESCE(?, solver_duration_ms),
                  result_json = ?,
                  finished_at = ?,
                  updated_at = ?
            WHERE attempt_id = ?`,
        )
        .run(
          req.status,
          finalVerdict,
          req.resolved_profile ?? null,
          req.target_software_version ?? null,
          targetExecutionId,
          req.solver_duration_ms ?? null,
          finalResultText,
          now,
          now,
          attemptId,
        );

      const nextRunStatus = req.status === "cancelled" ? "cancelled" : "completed";
      this.db
        .prepare(
          `UPDATE lab_runs
              SET status = ?, verdict = ?, updated_at = ?
            WHERE lab_run_id = ?`,
        )
        .run(nextRunStatus, finalVerdict, now, String(attempt.lab_run_id));

      this.db
        .prepare(
          `UPDATE resource_reservations
              SET status = 'released', released_at = ?
            WHERE attempt_id = ? AND status IN ('active', 'held_reconciling')`,
        )
        .run(now, attemptId);

      this.db
        .prepare("UPDATE workers SET status = 'online', last_heartbeat_at = ? WHERE worker_id = ?")
        .run(now, req.worker_id);

      this.appendEventInternal({
        lab_run_id: String(attempt.lab_run_id),
        attempt_id: attemptId,
        level: finalVerdict === "passed" ? "info" : "warn",
        source: "verifier",
        event_type: "attempt.completed",
        message:
          req.message ??
          `Zakończono próbę ${attemptId} ze statusem ${req.status} i werdyktem ${finalVerdict}.`,
        payload: {
          status: req.status,
          verdict: finalVerdict,
          target_execution_id: targetExecutionId,
          verification_reasons: evaluationReasons,
        },
      });

      return String(attempt.lab_run_id);
    });

    const run = this.getRun(labRunId);
    if (!run) throw new NotFoundError(`Nie znaleziono wykonania '${labRunId}'.`);
    return run;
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
}

export { expectedEntrypointForMode };
