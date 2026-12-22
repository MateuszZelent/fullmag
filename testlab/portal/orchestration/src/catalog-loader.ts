import { createHash } from "node:crypto";
import { existsSync, lstatSync, readdirSync, readFileSync, realpathSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  expectedEntrypointForMode,
  isSafeRelativePath,
  isScenarioMode,
  parseScenarioManifestYaml,
  type CatalogTier,
  type DeclarativeCatalogEntry,
  type ExecutionAdapter,
  type NumericCloseAssertion,
  type ScenarioAssertion,
  type ScenarioInputRef,
  type ScenarioManifestV1,
  type ScenarioMode,
  type StudySourceKind,
  type UiGuardianPolicy,
  type UiSeedSpec,
  type UiStageSpec,
  type ValidationIssue,
  type WebGlProfile,
} from "@testlab/contracts";
import { extractNumericPayloadField } from "@testlab/verification";

import { TestLabError, ValidationError } from "./errors.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const MAX_PACKAGE_FILE_BYTES = 2 * 1024 * 1024;
const IGNORED_DIRECTORY_NAMES = new Set([".git", "__pycache__", "node_modules", ".pytest_cache"]);
const FORBIDDEN_OBJECT_KEYS = new Set(["__proto__", "constructor", "prototype"]);
const SHA256_HEX_RE = /^[a-f0-9]{64}$/;
export const LEGACY_DECLARATIVE_STUB_HEADER = "# Managed by declarative FullMagValid catalog";

export type CatalogIntegrityErrorCode =
  | "CATALOG_IMPORT_CONFLICT"
  | "CATALOG_MISSING_SCENARIO_PACKAGE"
  | "CATALOG_REFERENCE_SHA_MISMATCH"
  | "CATALOG_MANIFEST_ASSERTION_DRIFT";

export class CatalogIntegrityError extends TestLabError {
  readonly scenarioId: string;

  constructor(
    code: CatalogIntegrityErrorCode,
    scenarioId: string,
    detail: string,
    issues: readonly ValidationIssue[] = [],
  ) {
    super(422, code, `[${code}] (${scenarioId}) ${detail}`, issues);
    this.name = "CatalogIntegrityError";
    this.scenarioId = scenarioId;
  }
}

export interface LoadDeclarativeCatalogOptions {
  /**
   * Optional explicit root directory containing `<scenario_id>/` scenario packages.
   * When omitted, automatically resolves `../adapters/fullmag-scenarios` relative to
   * `catalogFile`, falling back to standard testlab layout locations.
   */
  readonly scenariosDir?: string | null;
}

export interface LoadRepoSuitesCatalogOptions extends LoadDeclarativeCatalogOptions {
  readonly catalogFile?: string | null;
}

export interface VerifiedRepoSuitesCatalog {
  readonly schema_version: string;
  readonly description: string;
  readonly catalog_file: string;
  readonly scenarios_dir: string | null;
  readonly scenarios: readonly DeclarativeCatalogEntry[];
}

export interface VerifyCatalogEntryInput {
  readonly scenario_id: string;
  readonly catalog_tier?: CatalogTier | string;
  readonly mode?: ScenarioMode | string;
  readonly entrypoint?: string | null;
  readonly target?: string | null;
  readonly execution_adapter?: ExecutionAdapter | string | null;
  readonly command?: readonly string[] | null;
  readonly source_kind?: StudySourceKind | string | null;
  readonly inputs?: readonly ScenarioInputRef[] | null;
  readonly assertions?: readonly ScenarioAssertion[] | null;
  readonly webgl_profile?: WebGlProfile | null;
  readonly ui_seed?: UiSeedSpec | null;
  readonly ui_stages?: readonly UiStageSpec[] | null;
  readonly ui_guardian_policy?: UiGuardianPolicy | null;
}

function isCatalogTierValue(value: unknown): value is CatalogTier {
  return value === "exploratory" || value === "pr_gate" || value === "release_gate";
}

function sha256Hex(buf: Buffer): string {
  return createHash("sha256").update(buf).digest("hex");
}

function isSafeScenarioDirName(scenarioId: string): boolean {
  return (
    typeof scenarioId === "string" &&
    scenarioId.length > 0 &&
    !scenarioId.includes("/") &&
    !scenarioId.includes("\\") &&
    isSafeRelativePath(scenarioId)
  );
}

function resolveDefaultCatalogFile(explicitCatalogFile?: string | null): string {
  const candidates = [
    explicitCatalogFile,
    path.resolve(__dirname, "../../../catalog/repo-suites.json"),
    path.resolve(__dirname, "../../../../catalog/repo-suites.json"),
    path.resolve(process.cwd(), "testlab/catalog/repo-suites.json"),
    path.resolve(process.cwd(), "catalog/repo-suites.json"),
  ].filter((p): p is string => typeof p === "string" && p.trim().length > 0);

  for (const candidate of candidates) {
    if (!existsSync(candidate)) continue;
    try {
      const st = lstatSync(candidate);
      if (st.isFile() && !st.isSymbolicLink()) {
        return realpathSync(candidate);
      }
    } catch {
      continue;
    }
  }

  throw new CatalogIntegrityError(
    "CATALOG_MISSING_SCENARIO_PACKAGE",
    "repo-suites.json",
    "Nie znaleziono pliku katalogu deklaratywnego testlab/catalog/repo-suites.json.",
  );
}

export function resolveScenariosRootDir(
  catalogFile?: string | null,
  explicitScenariosDir?: string | null,
): string | null {
  if (typeof explicitScenariosDir === "string" && explicitScenariosDir.trim().length > 0) {
    if (!existsSync(explicitScenariosDir)) {
      return null;
    }
    try {
      const st = lstatSync(explicitScenariosDir);
      if (st.isDirectory() && !st.isSymbolicLink()) {
        return realpathSync(explicitScenariosDir);
      }
    } catch {
      return null;
    }
    return null;
  }

  const candidates = [
    catalogFile ? path.resolve(path.dirname(catalogFile), "../adapters/fullmag-scenarios") : null,
    path.resolve(__dirname, "../../../adapters/fullmag-scenarios"),
    path.resolve(__dirname, "../../../../adapters/fullmag-scenarios"),
    path.resolve(process.cwd(), "testlab/adapters/fullmag-scenarios"),
    path.resolve(process.cwd(), "adapters/fullmag-scenarios"),
  ].filter((p): p is string => typeof p === "string" && p.trim().length > 0);

  for (const candidate of candidates) {
    if (!existsSync(candidate)) continue;
    try {
      const stat = lstatSync(candidate);
      if (stat.isDirectory()) {
        return realpathSync(candidate);
      }
    } catch {
      continue;
    }
  }
  return null;
}

function resolveConfinedFile(realScenarioDir: string, relPath: string): string | null {
  if (!isSafeRelativePath(relPath)) return null;
  const candidate = path.resolve(realScenarioDir, relPath);
  if (!candidate.startsWith(`${realScenarioDir}${path.sep}`)) return null;
  if (!existsSync(candidate)) return null;
  try {
    const st = lstatSync(candidate);
    if (st.isSymbolicLink() || !st.isFile()) return null;
    if (st.size > MAX_PACKAGE_FILE_BYTES) return null;
    const realTarget = realpathSync(candidate);
    if (!realTarget.startsWith(`${realScenarioDir}${path.sep}`)) return null;
    return realTarget;
  } catch {
    return null;
  }
}

function hasInlineNumericExpectedValue(value: unknown): boolean {
  if (typeof value === "number" && Number.isFinite(value)) {
    return true;
  }
  if (
    Array.isArray(value) &&
    value.length > 0 &&
    value.every((v) => typeof v === "number" && Number.isFinite(v))
  ) {
    return true;
  }
  return false;
}

function collectOnDiskReferences(
  realScenarioDir: string,
  scenarioId: string,
): Map<string, { readonly relPath: string; readonly bytes: Buffer; readonly json: unknown | null }> {
  const bySha = new Map<
    string,
    { readonly relPath: string; readonly bytes: Buffer; readonly json: unknown | null }
  >();
  const refsRoot = path.join(realScenarioDir, "references");
  if (!existsSync(refsRoot)) {
    return bySha;
  }
  let refsStat;
  try {
    refsStat = lstatSync(refsRoot);
  } catch {
    return bySha;
  }
  if (refsStat.isSymbolicLink() || !refsStat.isDirectory()) {
    throw new CatalogIntegrityError(
      "CATALOG_REFERENCE_SHA_MISMATCH",
      scenarioId,
      "Katalog references/ w pakiecie scenariusza nie może być dowiązaniem symbolicznym.",
    );
  }

  const walkRefs = (dir: string): void => {
    for (const item of readdirSync(dir).sort()) {
      if (item.startsWith(".") || IGNORED_DIRECTORY_NAMES.has(item)) continue;
      const full = path.join(dir, item);
      const st = lstatSync(full);
      if (st.isSymbolicLink()) {
        throw new CatalogIntegrityError(
          "CATALOG_REFERENCE_SHA_MISMATCH",
          scenarioId,
          `Plik referencyjny '${item}' nie może być dowiązaniem symbolicznym.`,
        );
      }
      if (st.isDirectory()) {
        walkRefs(full);
        continue;
      }
      if (!st.isFile()) continue;
      const realFile = realpathSync(full);
      if (!realFile.startsWith(`${realScenarioDir}${path.sep}`)) {
        throw new CatalogIntegrityError(
          "CATALOG_REFERENCE_SHA_MISMATCH",
          scenarioId,
          `Plik referencyjny '${item}' ucieka poza katalog pakietu scenariusza.`,
        );
      }
      const bytes = readFileSync(realFile);
      const digest = sha256Hex(bytes);
      const relPath = path.relative(realScenarioDir, realFile).replace(/\\/g, "/");
      let parsedJson: unknown | null = null;
      if (relPath.endsWith(".json")) {
        try {
          parsedJson = JSON.parse(bytes.toString("utf8"));
        } catch (err) {
          throw new CatalogIntegrityError(
            "CATALOG_REFERENCE_SHA_MISMATCH",
            scenarioId,
            `Plik referencyjny '${relPath}' zawiera niepoprawny JSON: ${
              err instanceof Error ? err.message : String(err)
            }`,
          );
        }
      }
      bySha.set(digest, { relPath, bytes, json: parsedJson });
    }
  };

  walkRefs(refsRoot);
  return bySha;
}

/**
 * Verifies fail-closed integrity of a declarative catalog entry against on-disk
 * scenario package files (`scenario.yaml`, `entrypoint`, `reference.mx3`, and
 * SHA-256 digests of all reference/input artifacts).
 */
const PHYSICS_LIMIT_KINDS: ReadonlySet<string> = new Set([
  "numeric.close",
  "parity.close",
  "series.close",
  "field3d.close",
  "convergence.order",
]);

/** Key-ordered JSON of everything that decides the verdict; the description does not. */
function limitFingerprint(assertion: ScenarioAssertion): string {
  const sorted = (value: unknown): unknown =>
    value !== null && typeof value === "object" && !Array.isArray(value)
      ? Object.fromEntries(
          Object.entries(value)
            .filter(([, v]) => v !== undefined)
            .sort(([a], [b]) => (a < b ? -1 : 1))
            .map(([k, v]) => [k, sorted(v)]),
        )
      : value;
  const { description: _description, ...limits } = assertion;
  return JSON.stringify(sorted(limits));
}

export function verifyCatalogEntryFiles(
  entry: VerifyCatalogEntryInput,
  options: LoadDeclarativeCatalogOptions & { readonly catalogFile?: string | null } = {},
): void {
  const scenarioId = typeof entry?.scenario_id === "string" ? entry.scenario_id.trim() : "";
  if (!isSafeScenarioDirName(scenarioId)) {
    throw new CatalogIntegrityError(
      "CATALOG_MISSING_SCENARIO_PACKAGE",
      scenarioId || "<empty>",
      "Nieprawidłowy identyfikator scenariusza w katalogu deklaratywnym.",
    );
  }

  if (entry.catalog_tier !== undefined && !isCatalogTierValue(entry.catalog_tier)) {
    throw new ValidationError(
      `Nieprawidłowa wartość catalog_tier '${String(entry.catalog_tier)}' dla '${scenarioId}'.`,
    );
  }
  const catalogTier: CatalogTier = (entry.catalog_tier as CatalogTier | undefined) ?? "pr_gate";

  const effectiveAdapter: string | undefined =
    typeof entry.execution_adapter === "string" && entry.execution_adapter.trim().length > 0
      ? entry.execution_adapter.trim()
      : entry.target === "fullmag-repo-unit"
        ? "repo_command"
        : entry.target === "github-actions"
          ? "external_ci"
          : undefined;

  const hasExplicitEntrypoint =
    typeof entry.entrypoint === "string" && entry.entrypoint.trim().length > 0;

  if (!hasExplicitEntrypoint && effectiveAdapter === "repo_command") {
    const cmd = entry.command;
    if (
      !Array.isArray(cmd) ||
      cmd.length === 0 ||
      !cmd.every((part) => typeof part === "string" && part.trim().length > 0)
    ) {
      throw new CatalogIntegrityError(
        "CATALOG_MISSING_SCENARIO_PACKAGE",
        scenarioId,
        "Scenariusz repo_command w katalogu deklaratywnym wymaga niepustej komendy wykonawczej.",
      );
    }
    return;
  }

  if (!hasExplicitEntrypoint && effectiveAdapter === "external_ci") {
    if (typeof entry.target !== "string" || entry.target.trim().length === 0) {
      throw new CatalogIntegrityError(
        "CATALOG_MISSING_SCENARIO_PACKAGE",
        scenarioId,
        "Scenariusz external_ci w katalogu deklaratywnym wymaga poprawnego pola target.",
      );
    }
    return;
  }

  const scenariosRoot = resolveScenariosRootDir(options.catalogFile, options.scenariosDir);
  let realScenarioDir: string | null = null;
  if (scenariosRoot) {
    const candidateDir = path.resolve(scenariosRoot, scenarioId);
    if (candidateDir.startsWith(`${scenariosRoot}${path.sep}`) && existsSync(candidateDir)) {
      try {
        const st = lstatSync(candidateDir);
        if (st.isDirectory() && !st.isSymbolicLink()) {
          const resolved = realpathSync(candidateDir);
          if (resolved.startsWith(`${scenariosRoot}${path.sep}`)) {
            realScenarioDir = resolved;
          }
        }
      } catch {
        realScenarioDir = null;
      }
    }
  }

  if (realScenarioDir === null) {
    if (catalogTier === "exploratory" && !hasExplicitEntrypoint) {
      return;
    }
    throw new CatalogIntegrityError(
      "CATALOG_MISSING_SCENARIO_PACKAGE",
      scenarioId,
      `Brak katalogu pakietu scenariusza 'testlab/adapters/fullmag-scenarios/${scenarioId}/' dla bramki '${catalogTier}'.`,
    );
  }

  const expectedEntrypoint = hasExplicitEntrypoint
    ? entry.entrypoint!.trim()
    : isScenarioMode(entry.mode)
      ? expectedEntrypointForMode(entry.mode)
      : "scenario.py";

  const entrypointFile = resolveConfinedFile(realScenarioDir, expectedEntrypoint);
  if (!entrypointFile) {
    throw new CatalogIntegrityError(
      "CATALOG_MISSING_SCENARIO_PACKAGE",
      scenarioId,
      `Brak wymaganego pliku wejściowego '${expectedEntrypoint}' w pakiecie '${scenarioId}'.`,
    );
  }
  const entrypointText = readFileSync(entrypointFile, "utf8");
  if (
    entrypointText.trim().length === 0 ||
    entrypointText.trim() === LEGACY_DECLARATIVE_STUB_HEADER
  ) {
    throw new CatalogIntegrityError(
      "CATALOG_MISSING_SCENARIO_PACKAGE",
      scenarioId,
      `Plik wejściowy '${expectedEntrypoint}' w pakiecie '${scenarioId}' jest pusty lub stanowi zaślepkę.`,
    );
  }

  if (entry.source_kind === "mx3") {
    const mx3File = resolveConfinedFile(realScenarioDir, "reference.mx3");
    if (!mx3File || readFileSync(mx3File, "utf8").trim().length === 0) {
      throw new CatalogIntegrityError(
        "CATALOG_MISSING_SCENARIO_PACKAGE",
        scenarioId,
        `Pakiet '${scenarioId}' (source_kind='mx3') wymaga niepustego pliku 'reference.mx3'.`,
      );
    }
  }

  const manifestFile = resolveConfinedFile(realScenarioDir, "scenario.yaml");
  if (!manifestFile) {
    throw new CatalogIntegrityError(
      "CATALOG_MISSING_SCENARIO_PACKAGE",
      scenarioId,
      `Brak wymaganego pliku manifestu 'scenario.yaml' w pakiecie '${scenarioId}'.`,
    );
  }

  let parsedManifest;
  try {
    parsedManifest = parseScenarioManifestYaml(readFileSync(manifestFile, "utf8"));
  } catch (err) {
    throw new CatalogIntegrityError(
      "CATALOG_MISSING_SCENARIO_PACKAGE",
      scenarioId,
      `Niepoprawny manifest 'scenario.yaml' w pakiecie '${scenarioId}': ${
        err instanceof Error ? err.message : String(err)
      }`,
    );
  }
  if (parsedManifest.scenario_id !== scenarioId) {
    throw new CatalogIntegrityError(
      "CATALOG_MISSING_SCENARIO_PACKAGE",
      scenarioId,
      `Niezgodność scenario_id w 'scenario.yaml' ('${parsedManifest.scenario_id}' != '${scenarioId}').`,
    );
  }

  if (Array.isArray(entry.assertions)) {
    // Physics verdicts use the catalog copy, so its limits must equal the reviewed manifest.
    const spec = (a: ScenarioAssertion) =>
      `${a.assertion_id}:${a.kind}${PHYSICS_LIMIT_KINDS.has(a.kind) ? `:${limitFingerprint(a)}` : ""}`;
    const catalogSpec = entry.assertions.map(spec);
    const manifestSpec = parsedManifest.assertions.map(spec);
    const sameSequence =
      catalogSpec.length === manifestSpec.length &&
      catalogSpec.every((item, idx) => item === manifestSpec[idx]);
    if (!sameSequence) {
      throw new CatalogIntegrityError(
        "CATALOG_MANIFEST_ASSERTION_DRIFT",
        scenarioId,
        `Niezgodność listy asercji między katalogiem ([${catalogSpec.join(", ")}]) a 'scenario.yaml' ([${manifestSpec.join(", ")}]) w pakiecie '${scenarioId}'.`,
      );
    }
  }

  // For mode='ui' packages, fail-closed verify all referenced ui_seed fixture files on disk.
  const effectiveUiSeed = parsedManifest.ui_seed ?? entry.ui_seed ?? null;
  if (effectiveUiSeed) {
    if (effectiveUiSeed.kind === "python_script") {
      const seedScriptFile = resolveConfinedFile(realScenarioDir, effectiveUiSeed.script_path);
      if (!seedScriptFile || readFileSync(seedScriptFile, "utf8").trim().length === 0) {
        throw new CatalogIntegrityError(
          "CATALOG_MISSING_SCENARIO_PACKAGE",
          scenarioId,
          `Pakiet UI '${scenarioId}' wymaga niepustego pliku ui_seed.script_path '${effectiveUiSeed.script_path}'.`,
        );
      }
    } else if (effectiveUiSeed.kind === "fms_archive") {
      const seedArchiveFile = resolveConfinedFile(realScenarioDir, effectiveUiSeed.archive_path);
      if (!seedArchiveFile || lstatSync(seedArchiveFile).size === 0) {
        throw new CatalogIntegrityError(
          "CATALOG_MISSING_SCENARIO_PACKAGE",
          scenarioId,
          `Pakiet UI '${scenarioId}' wymaga niepustego archiwum ui_seed.archive_path '${effectiveUiSeed.archive_path}'.`,
        );
      }
    }
    if (effectiveUiSeed.workspace_state_path) {
      const wsFile = resolveConfinedFile(realScenarioDir, effectiveUiSeed.workspace_state_path);
      if (!wsFile) {
        throw new CatalogIntegrityError(
          "CATALOG_MISSING_SCENARIO_PACKAGE",
          scenarioId,
          `Pakiet UI '${scenarioId}' odwołuje się do brakującego pliku ui_seed.workspace_state_path '${effectiveUiSeed.workspace_state_path}'.`,
        );
      }
      try {
        JSON.parse(readFileSync(wsFile, "utf8"));
      } catch (err) {
        throw new CatalogIntegrityError(
          "CATALOG_MISSING_SCENARIO_PACKAGE",
          scenarioId,
          `Plik ui_seed.workspace_state_path '${effectiveUiSeed.workspace_state_path}' w '${scenarioId}' zawiera niepoprawny JSON: ${
            err instanceof Error ? err.message : String(err)
          }`,
        );
      }
    }
  }

  const onDiskRefsBySha = collectOnDiskReferences(realScenarioDir, scenarioId);

  // Verify all declared inputs against exact on-disk SHA-256 digests
  const allInputs: readonly ScenarioInputRef[] = [
    ...(Array.isArray(entry.inputs) ? entry.inputs : []),
    ...parsedManifest.inputs,
  ];
  for (const inp of allInputs) {
    const expectedSha = typeof inp.sha256 === "string" ? inp.sha256.trim().toLowerCase() : "";
    const inputFile = resolveConfinedFile(realScenarioDir, inp.path);
    if (!inputFile || !SHA256_HEX_RE.test(expectedSha)) {
      throw new CatalogIntegrityError(
        "CATALOG_REFERENCE_SHA_MISMATCH",
        scenarioId,
        `Brak pliku wejściowego/referencyjnego '${inp.path}' lub niepoprawny skrót SHA-256 w '${scenarioId}'.`,
      );
    }
    const actualBytes = readFileSync(inputFile);
    const actualSha = sha256Hex(actualBytes);
    if (actualSha !== expectedSha) {
      throw new CatalogIntegrityError(
        "CATALOG_REFERENCE_SHA_MISMATCH",
        scenarioId,
        `Niezgodność SHA-256 dla '${inp.path}' w '${scenarioId}': oczekiwano ${expectedSha}, obliczono ${actualSha}.`,
      );
    }
    if (!onDiskRefsBySha.has(actualSha)) {
      let parsedJson: unknown | null = null;
      if (inp.path.endsWith(".json")) {
        try {
          parsedJson = JSON.parse(actualBytes.toString("utf8"));
        } catch {
          parsedJson = null;
        }
      }
      onDiskRefsBySha.set(actualSha, { relPath: inp.path, bytes: actualBytes, json: parsedJson });
    }
  }

  // Verify every numeric.close assertion has either inline expected_value or a verified on-disk reference SHA-256
  const allAssertions: readonly ScenarioAssertion[] = [
    ...(Array.isArray(entry.assertions) ? entry.assertions : []),
    ...parsedManifest.assertions,
  ];
  for (const assertion of allAssertions) {
    if (!assertion || assertion.kind !== "numeric.close") continue;
    const numAssertion = assertion as NumericCloseAssertion;
    const rawRefSha =
      typeof numAssertion.reference?.sha256 === "string"
        ? numAssertion.reference.sha256.trim().toLowerCase()
        : "";
    if (rawRefSha.length > 0) {
      if (!SHA256_HEX_RE.test(rawRefSha)) {
        throw new CatalogIntegrityError(
          "CATALOG_REFERENCE_SHA_MISMATCH",
          scenarioId,
          `Asercja '${numAssertion.assertion_id}' ma niepoprawny format reference.sha256 ('${rawRefSha}').`,
        );
      }
      const matchedRef = onDiskRefsBySha.get(rawRefSha);
      if (!matchedRef) {
        throw new CatalogIntegrityError(
          "CATALOG_REFERENCE_SHA_MISMATCH",
          scenarioId,
          `Asercja '${numAssertion.assertion_id}' w '${scenarioId}' wskazuje niezweryfikowany lub nieistniejący artefakt referencyjny sha256=${rawRefSha}.`,
        );
      }
      if (matchedRef.json !== null) {
        const extracted = extractNumericPayloadField(
          matchedRef.json,
          numAssertion.reference.field,
          numAssertion.unit,
        );
        if (!extracted) {
          throw new CatalogIntegrityError(
            "CATALOG_REFERENCE_SHA_MISMATCH",
            scenarioId,
            `Plik referencyjny '${matchedRef.relPath}' (sha256=${rawRefSha}) nie zawiera wymaganego pola '${numAssertion.reference.field}'.`,
          );
        }
      }
    } else if (!hasInlineNumericExpectedValue(numAssertion.expected_value)) {
      throw new CatalogIntegrityError(
        "CATALOG_REFERENCE_SHA_MISMATCH",
        scenarioId,
        `Asercja numeric.close '${numAssertion.assertion_id}' w '${scenarioId}' nie posiada ani zweryfikowanego reference.sha256, ani inline expected_value.`,
      );
    }
  }
}

function collectSafePackageFilesFromDir(scenarioDir: string): Record<string, string> {
  const realRoot = realpathSync(scenarioDir);
  const collected: Record<string, string> = {};

  const walk = (currentDir: string): void => {
    const entries = readdirSync(currentDir).sort();
    for (const entryName of entries) {
      if (IGNORED_DIRECTORY_NAMES.has(entryName)) continue;
      if (entryName.startsWith(".")) continue;

      const fullPath = path.join(currentDir, entryName);
      let lst;
      try {
        lst = lstatSync(fullPath);
      } catch {
        continue;
      }

      // Never follow symlinks when ingesting scenario packages.
      if (lst.isSymbolicLink()) continue;

      if (lst.isDirectory()) {
        walk(fullPath);
        continue;
      }

      if (!lst.isFile()) continue;
      if (lst.size > MAX_PACKAGE_FILE_BYTES) continue;

      const relPath = path.relative(realRoot, fullPath).replace(/\\/g, "/");
      if (!isSafeRelativePath(relPath)) continue;

      let realFilePath: string;
      try {
        realFilePath = realpathSync(fullPath);
      } catch {
        continue;
      }
      if (!realFilePath.startsWith(`${realRoot}${path.sep}`)) continue;

      // Canonical scenario.yaml is generated from the validated manifest by TestLabStore.
      if (relPath === "scenario.yaml" || FORBIDDEN_OBJECT_KEYS.has(relPath)) continue;

      collected[relPath] = readFileSync(realFilePath, "utf8");
    }
  };

  walk(realRoot);
  return collected;
}

/**
 * Universally hydrates a single declarative catalog entry with any package files
 * present under `<scenariosDir>/<scenario_id>/` (e.g. `reference.mx3`, `scenario.py`,
 * `observables.py`, `references/*.json`, `variants/*.py`, `fixtures/*`), sets
 * `entrypoint_source` from the scenario entrypoint file when present, and preserves
 * `catalog_tier`, `source_kind`, `study_family`, and `default_variants`.
 */
export function hydrateCatalogEntryFromDirectory(
  entry: DeclarativeCatalogEntry,
  scenariosDir: string | null,
): DeclarativeCatalogEntry {
  let diskFiles: Record<string, string> = {};
  let diskManifest: ScenarioManifestV1 | null = null;

  if (scenariosDir && isSafeScenarioDirName(entry.scenario_id)) {
    const realScenariosRoot = realpathSync(scenariosDir);
    const candidateDir = path.resolve(realScenariosRoot, entry.scenario_id);
    if (candidateDir.startsWith(`${realScenariosRoot}${path.sep}`) && existsSync(candidateDir)) {
      try {
        const st = lstatSync(candidateDir);
        if (st.isDirectory() && !st.isSymbolicLink()) {
          const realCandidateDir = realpathSync(candidateDir);
          if (realCandidateDir.startsWith(`${realScenariosRoot}${path.sep}`)) {
            diskFiles = collectSafePackageFilesFromDir(realCandidateDir);
            const manifestPath = resolveConfinedFile(realCandidateDir, "scenario.yaml");
            if (manifestPath) {
              try {
                diskManifest = parseScenarioManifestYaml(readFileSync(manifestPath, "utf8"));
              } catch {
                diskManifest = null;
              }
            }
          }
        }
      } catch {
        diskFiles = {};
        diskManifest = null;
      }
    }
  }

  const inlineFiles: Record<string, string> = {};
  if (
    entry.package_files &&
    typeof entry.package_files === "object" &&
    !Array.isArray(entry.package_files)
  ) {
    for (const [rawKey, rawVal] of Object.entries(entry.package_files)) {
      if (typeof rawVal !== "string") continue;
      if (!isSafeRelativePath(rawKey)) continue;
      if (rawKey === "scenario.yaml" || FORBIDDEN_OBJECT_KEYS.has(rawKey)) continue;
      inlineFiles[rawKey] = rawVal;
    }
  }

  const mergedPackageFiles: Record<string, string> = {
    ...diskFiles,
    ...inlineFiles,
  };

  const entrypointFilename = isScenarioMode(entry.mode)
    ? expectedEntrypointForMode(entry.mode)
    : "scenario.py";

  const explicitEntrypointSource =
    typeof entry.entrypoint_source === "string" && entry.entrypoint_source.trim().length > 0
      ? entry.entrypoint_source
      : undefined;

  const diskEntrypointSource =
    typeof mergedPackageFiles[entrypointFilename] === "string" &&
    mergedPackageFiles[entrypointFilename]!.trim().length > 0
      ? mergedPackageFiles[entrypointFilename]
      : undefined;

  const resolvedEntrypointSource = explicitEntrypointSource ?? diskEntrypointSource;

  const sourceKind: StudySourceKind | null | undefined =
    entry.source_kind === "mx3" || entry.source_kind === "fullmag_python"
      ? entry.source_kind
      : entry.source_kind === null
        ? null
        : undefined;

  const studyFamily: string | null | undefined =
    typeof entry.study_family === "string" && entry.study_family.trim().length > 0
      ? entry.study_family.trim()
      : entry.study_family === null
        ? null
        : undefined;

  const defaultVariants = Array.isArray(entry.default_variants)
    ? entry.default_variants
    : undefined;

  const catalogTier: CatalogTier = entry.catalog_tier ?? "pr_gate";
  const webglProfile = entry.webgl_profile ?? diskManifest?.webgl_profile;
  const defaultSweep = entry.default_sweep ?? diskManifest?.default_sweep;
  const uiSeed = entry.ui_seed ?? diskManifest?.ui_seed;
  const uiStages = entry.ui_stages ?? diskManifest?.ui_stages;
  const uiGuardianPolicy = entry.ui_guardian_policy ?? diskManifest?.ui_guardian_policy;

  return {
    ...entry,
    catalog_tier: catalogTier,
    ...(resolvedEntrypointSource !== undefined
      ? { entrypoint_source: resolvedEntrypointSource }
      : {}),
    ...(Object.keys(mergedPackageFiles).length > 0
      ? { package_files: mergedPackageFiles }
      : {}),
    ...(sourceKind !== undefined ? { source_kind: sourceKind } : {}),
    ...(studyFamily !== undefined ? { study_family: studyFamily } : {}),
    ...(defaultVariants !== undefined ? { default_variants: defaultVariants } : {}),
    ...(webglProfile !== undefined ? { webgl_profile: webglProfile } : {}),
    ...(defaultSweep ? { default_sweep: defaultSweep } : {}),
    ...(uiSeed !== undefined ? { ui_seed: uiSeed } : {}),
    ...(uiStages !== undefined ? { ui_stages: uiStages } : {}),
    ...(uiGuardianPolicy !== undefined ? { ui_guardian_policy: uiGuardianPolicy } : {}),
  };
}

/**
 * Loads `repo-suites.json` (or any compatible declarative catalog JSON), verifies
 * fail-closed package & reference SHA-256 integrity on disk, and attaches package files
 * from `testlab/adapters/fullmag-scenarios/<scenario_id>/`.
 */
export function loadDeclarativeCatalogFromFile(
  catalogFile: string,
  options: LoadDeclarativeCatalogOptions = {},
): DeclarativeCatalogEntry[] {
  const parsed = JSON.parse(readFileSync(catalogFile, "utf8")) as {
    scenarios?: DeclarativeCatalogEntry[];
  };
  if (!Array.isArray(parsed.scenarios)) {
    return [];
  }
  const scenariosDir = resolveScenariosRootDir(catalogFile, options.scenariosDir);
  for (const entry of parsed.scenarios) {
    verifyCatalogEntryFiles(entry, { catalogFile, scenariosDir });
  }
  return parsed.scenarios.map((entry) => hydrateCatalogEntryFromDirectory(entry, scenariosDir));
}

/**
 * Resolves, verifies fail-closed on-disk files and reference SHA-256 digests, and
 * returns the canonical FullMagValid `repo-suites.json` catalog.
 */
export function loadAndVerifyRepoSuitesCatalog(
  options: LoadRepoSuitesCatalogOptions = {},
): VerifiedRepoSuitesCatalog {
  const catalogFile = resolveDefaultCatalogFile(options.catalogFile);
  const parsed = JSON.parse(readFileSync(catalogFile, "utf8")) as {
    schema_version?: unknown;
    description?: unknown;
    scenarios?: DeclarativeCatalogEntry[];
  };
  const rawScenarios = Array.isArray(parsed.scenarios) ? parsed.scenarios : [];
  const scenariosDir = resolveScenariosRootDir(catalogFile, options.scenariosDir);

  for (const entry of rawScenarios) {
    verifyCatalogEntryFiles(entry, { catalogFile, scenariosDir });
  }
  const hydrated = rawScenarios.map((entry) =>
    hydrateCatalogEntryFromDirectory(entry, scenariosDir),
  );

  return {
    schema_version:
      typeof parsed.schema_version === "string"
        ? parsed.schema_version
        : "fullmagvalid/catalog-v1",
    description: typeof parsed.description === "string" ? parsed.description : "",
    catalog_file: catalogFile,
    scenarios_dir: scenariosDir,
    scenarios: hydrated,
  };
}
