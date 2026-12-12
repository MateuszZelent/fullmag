import type {
  EvidenceTier,
  ExecutionAdapter,
  ExecutionLane,
  NumericCloseAssertion,
  ParityCloseAssertion,
  ProductArea,
  ResourceKind,
  ScenarioAssertion,
  ScenarioDraftInput,
  ScenarioEntrypoint,
  ScenarioInputRef,
  ScenarioManifestV1,
  ScenarioMode,
  ScenarioStep,
  ScenarioTestLayout,
  TargetRefKind,
  TestLevel,
  UiLocator,
  UiScope,
  ValidationIssue,
  WorkerType,
} from "./types.js";
import { canonicalizeScenarioYaml } from "./yaml.js";

const SCENARIO_ID_RE = /^[a-z0-9][a-z0-9_-]{1,63}$/;
const IDENTIFIER_RE = /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$/;
const SHA256_RE = /^[a-f0-9]{64}$/;
const VALID_INPUT_SOURCES = new Set(["fixture", "artifact_store"]);

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function isSafeRelativePath(rawPath: string): boolean {
  const normalized = rawPath.replace(/\\/g, "/").trim();
  if (!normalized || normalized.includes("\0") || normalized.startsWith("/")) {
    return false;
  }
  if (/^[a-zA-Z]:/.test(normalized)) {
    return false;
  }
  const segments = normalized.split("/");
  return segments.every((seg) => seg !== "" && seg !== "." && seg !== "..");
}

export const VALID_SCENARIO_MODES: readonly ScenarioMode[] = ["solver_headless", "ui"];
export const VALID_UI_SCOPES: readonly UiScope[] = ["interface_only", "interface_and_solver"];
export const VALID_TEST_LEVELS: readonly TestLevel[] = [
  "unit",
  "contract",
  "integration",
  "physics_validation",
  "ui_e2e",
  "performance",
];
export const VALID_PRODUCT_AREAS: readonly ProductArea[] = [
  "fdm",
  "fem",
  "mesh",
  "control_room",
  "api",
  "python_dsl",
  "storage_build",
  "docs_contracts",
  "other",
];
export const VALID_EVIDENCE_TIERS: readonly EvidenceTier[] = [
  "source_unit",
  "runtime_api",
  "runtime_solver",
  "legacy_compat",
];
export const VALID_EXECUTION_ADAPTERS: readonly ExecutionAdapter[] = [
  "fullmag_solver",
  "mumax3_oracle",
  "playwright_ui",
  "repo_command",
  "external_ci",
];
export const VALID_EXECUTION_LANES: readonly ExecutionLane[] = [
  "fdm_cpu",
  "fdm_gpu",
  "fem_cpu",
  "fem_gpu",
  "auto",
];
export const VALID_TARGET_REF_KINDS: readonly TargetRefKind[] = [
  "latest_remote_master",
  "branch",
  "commit_sha",
  "worktree",
];

export function isTestLevel(value: unknown): value is TestLevel {
  return typeof value === "string" && (VALID_TEST_LEVELS as readonly string[]).includes(value);
}

export function isProductArea(value: unknown): value is ProductArea {
  return typeof value === "string" && (VALID_PRODUCT_AREAS as readonly string[]).includes(value);
}

export function isEvidenceTier(value: unknown): value is EvidenceTier {
  return typeof value === "string" && (VALID_EVIDENCE_TIERS as readonly string[]).includes(value);
}

export function isExecutionAdapter(value: unknown): value is ExecutionAdapter {
  return typeof value === "string" && (VALID_EXECUTION_ADAPTERS as readonly string[]).includes(value);
}

export function isExecutionLane(value: unknown): value is ExecutionLane {
  return typeof value === "string" && (VALID_EXECUTION_LANES as readonly string[]).includes(value);
}

export function isTargetRefKind(value: unknown): value is TargetRefKind {
  return typeof value === "string" && (VALID_TARGET_REF_KINDS as readonly string[]).includes(value);
}

export function isScenarioMode(value: unknown): value is ScenarioMode {
  return value === "solver_headless" || value === "ui";
}

export function isUiScope(value: unknown): value is UiScope {
  return value === "interface_only" || value === "interface_and_solver";
}

export function expectedEntrypointForMode(mode: ScenarioMode): ScenarioEntrypoint {
  return mode === "ui" ? "scenario.spec.ts" : "scenario.py";
}

export function workerTypeForMode(mode: ScenarioMode): WorkerType {
  return mode === "ui" ? "runner-ui" : "runner-solver";
}

export function requiredResourcesForExecution(
  mode: ScenarioMode,
  uiScope: UiScope | null,
): readonly ResourceKind[] {
  if (mode === "solver_headless") {
    return ["solver_compute"];
  }
  if (uiScope === "interface_and_solver") {
    return ["browser_session", "solver_compute"];
  }
  return ["browser_session"];
}

export function resolveTestRepositoryLayout(
  scenarioId: string,
  mode: ScenarioMode,
): ScenarioTestLayout {
  const entrypoint_filename = expectedEntrypointForMode(mode);
  const rootPrefix = mode === "ui" ? "<frontend>/tests" : "<backend>/tests";
  const directory = `${rootPrefix}/${scenarioId}`;
  return {
    directory,
    manifest_path: `${directory}/scenario.yaml`,
    entrypoint_path: `${directory}/${entrypoint_filename}`,
    entrypoint_filename,
    fixtures_dir: `${directory}/fixtures`,
    runner_service: workerTypeForMode(mode),
  };
}

export interface ModeScopeValidationResult {
  readonly ok: boolean;
  readonly mode?: ScenarioMode;
  readonly ui_scope: UiScope | null;
  readonly errors: readonly ValidationIssue[];
}

export function validateModeAndScope(
  mode: unknown,
  uiScope: unknown,
): ModeScopeValidationResult {
  const errors: ValidationIssue[] = [];

  if (!isScenarioMode(mode)) {
    errors.push({
      field: "mode",
      code: "INVALID_MODE",
      message: "Tryb musi mieć wartość 'solver_headless' albo 'ui'.",
    });
    return { ok: false, ui_scope: null, errors };
  }

  const hasScope =
    uiScope !== undefined &&
    uiScope !== null &&
    !(typeof uiScope === "string" && uiScope.trim() === "");

  if (mode === "solver_headless") {
    if (hasScope) {
      errors.push({
        field: "ui_scope",
        code: "UI_SCOPE_FORBIDDEN_FOR_SOLVER_HEADLESS",
        message: "Dla trybu 'solver_headless' pole 'ui_scope' musi pozostać puste.",
      });
      return { ok: false, mode, ui_scope: null, errors };
    }
    return { ok: true, mode, ui_scope: null, errors: [] };
  }

  // mode === "ui"
  if (!hasScope) {
    errors.push({
      field: "ui_scope",
      code: "UI_SCOPE_REQUIRED_FOR_UI",
      message: "Dla trybu 'ui' wymagane jest pole 'ui_scope' ('interface_only' albo 'interface_and_solver').",
    });
    return { ok: false, mode, ui_scope: null, errors };
  }

  if (!isUiScope(uiScope)) {
    errors.push({
      field: "ui_scope",
      code: "INVALID_UI_SCOPE",
      message: "Pole 'ui_scope' musi mieć wartość 'interface_only' albo 'interface_and_solver'.",
    });
    return { ok: false, mode, ui_scope: null, errors };
  }

  return { ok: true, mode, ui_scope: uiScope, errors: [] };
}

function validateUiLocator(locator: unknown, fieldPrefix: string, errors: ValidationIssue[]): UiLocator | null {
  if (!locator || typeof locator !== "object" || Array.isArray(locator)) {
    errors.push({
      field: `${fieldPrefix}.locator`,
      code: "INVALID_LOCATOR",
      message: "Asercja UI wymaga obiektu locator z 'test_id' albo 'role'.",
    });
    return null;
  }

  const record = locator as Record<string, unknown>;
  const definedKeys = Object.keys(record).filter((k) => record[k] !== undefined);
  const testId = typeof record.test_id === "string" ? record.test_id.trim() : "";
  const role = typeof record.role === "string" ? record.role.trim() : "";
  const hasName = record.name !== undefined;
  const name = typeof record.name === "string" ? record.name.trim() : "";

  if (testId && !role) {
    const extraKeys = definedKeys.filter((k) => k !== "test_id");
    if (extraKeys.length > 0) {
      errors.push({
        field: `${fieldPrefix}.locator`,
        code: "INVALID_LOCATOR",
        message: "Locator z 'test_id' nie dopuszcza dodatkowych pól (np. 'name' ani 'role').",
      });
      return null;
    }
    return { test_id: testId };
  }
  if (role && !testId) {
    const extraKeys = definedKeys.filter((k) => k !== "role" && k !== "name");
    if (extraKeys.length > 0) {
      errors.push({
        field: `${fieldPrefix}.locator`,
        code: "INVALID_LOCATOR",
        message: "Locator z 'role' dopuszcza wyłącznie opcjonalne pole 'name'.",
      });
      return null;
    }
    if (hasName && (typeof record.name !== "string" || !name)) {
      errors.push({
        field: `${fieldPrefix}.locator.name`,
        code: "INVALID_LOCATOR",
        message: "Opcjonalne pole 'name' w locatorze 'role' musi być niepustym tekstem.",
      });
      return null;
    }
    return hasName ? { role, name } : { role };
  }

  errors.push({
    field: `${fieldPrefix}.locator`,
    code: "INVALID_LOCATOR",
    message: "Locator UI musi podawać wyłącznie 'test_id' albo 'role' (z opcjonalnym 'name').",
  });
  return null;
}

export interface DraftValidationResult {
  readonly ok: boolean;
  readonly errors: readonly ValidationIssue[];
  readonly manifest?: ScenarioManifestV1;
  readonly manifest_yaml?: string;
  readonly layout?: ScenarioTestLayout;
}

export function validateScenarioDraftInput(input: ScenarioDraftInput): DraftValidationResult {
  const errors: ValidationIssue[] = [];
  if (!isPlainObject(input)) {
    return {
      ok: false,
      errors: [
        {
          field: "body",
          code: "INVALID_PAYLOAD",
          message: "Treść żądania scenariusza musi być obiektem JSON.",
        },
      ],
    };
  }

  const scenarioId = typeof input.scenario_id === "string" ? input.scenario_id.trim() : "";
  if (!SCENARIO_ID_RE.test(scenarioId)) {
    errors.push({
      field: "scenario_id",
      code: "INVALID_SCENARIO_ID",
      message:
        "Identyfikator scenariusza musi składać się z 2–64 małych liter, cyfr, '-' lub '_' i zaczynać od litery lub cyfry.",
    });
  }

  const title = typeof input.title === "string" ? input.title.trim() : "";
  if (title.length < 2 || title.length > 160) {
    errors.push({
      field: "title",
      code: "INVALID_TITLE",
      message: "Tytuł scenariusza musi mieć od 2 do 160 znaków.",
    });
  }

  const goal = typeof input.goal === "string" ? input.goal.trim() : "";
  if (goal.length < 3 || goal.length > 2000) {
    errors.push({
      field: "goal",
      code: "INVALID_GOAL",
      message: "Cel scenariusza jest wymagany (3–2000 znaków).",
    });
  }

  const modeScope = validateModeAndScope(input.mode, input.ui_scope);
  errors.push(...modeScope.errors);

  const mode = modeScope.mode;
  const uiScope = modeScope.ui_scope;

  let entrypoint: ScenarioEntrypoint = mode ? expectedEntrypointForMode(mode) : "scenario.py";
  if (mode && input.entrypoint !== undefined && input.entrypoint !== null && input.entrypoint !== "") {
    const expectedEntry = expectedEntrypointForMode(mode);
    if (input.entrypoint !== expectedEntry) {
      errors.push({
        field: "entrypoint",
        code: "ENTRYPOINT_MODE_MISMATCH",
        message: `Dla trybu '${mode}' wymagany plik wykonawczy to '${expectedEntry}'.`,
      });
    } else {
      entrypoint = expectedEntry;
    }
  }

  const defaultTarget = mode === "ui" ? "application-ui" : "solver-runtime-cpu";
  const target =
    typeof input.target === "string" && input.target.trim().length > 0
      ? input.target.trim()
      : defaultTarget;

  const defaultProfile = mode === "ui" ? "chromium-headless" : "solver-cpu-default";
  const profile =
    typeof input.profile === "string" && input.profile.trim().length > 0
      ? input.profile.trim()
      : defaultProfile;

  const timeoutRaw = input.timeout_s ?? 120;
  const timeout_s =
    typeof timeoutRaw === "number" && Number.isInteger(timeoutRaw) && timeoutRaw >= 1 && timeoutRaw <= 86400
      ? timeoutRaw
      : -1;
  if (timeout_s < 1) {
    errors.push({
      field: "timeout_s",
      code: "INVALID_TIMEOUT",
      message: "Limit timeout_s musi być liczbą całkowitą z zakresu 1..86400.",
    });
  }

  const normalizedInputs: ScenarioInputRef[] = [];
  if (input.inputs !== undefined) {
    if (!Array.isArray(input.inputs)) {
      errors.push({
        field: "inputs",
        code: "INVALID_INPUTS",
        message: "Pole inputs musi być tablicą.",
      });
    } else {
      input.inputs.forEach((entry, idx) => {
        if (!isPlainObject(entry)) {
          errors.push({
            field: `inputs[${idx}]`,
            code: "INVALID_INPUT",
            message: "Każdy element inputs musi być obiektem JSON.",
          });
          return;
        }
        const path = typeof entry.path === "string" ? entry.path.trim() : "";
        const sha256 = typeof entry.sha256 === "string" ? entry.sha256.trim().toLowerCase() : "";
        const hasInputId = entry.input_id !== undefined && entry.input_id !== null && entry.input_id !== "";
        const inputId = typeof entry.input_id === "string" ? entry.input_id.trim() : "";
        const hasSource = entry.source !== undefined && entry.source !== null && entry.source !== "";
        const source = typeof entry.source === "string" ? entry.source.trim() : "";
        const hasDescription =
          entry.description !== undefined && entry.description !== null && entry.description !== "";
        const description = typeof entry.description === "string" ? entry.description.trim() : "";

        if (!path || !isSafeRelativePath(path)) {
          errors.push({
            field: `inputs[${idx}].path`,
            code: "INVALID_INPUT_PATH",
            message: "Wejście musi wskazywać bezpieczną ścieżkę względną bez segmentów '..'.",
          });
        } else if (source === "fixture" && !path.replace(/\\/g, "/").startsWith("fixtures/")) {
          errors.push({
            field: `inputs[${idx}].path`,
            code: "INVALID_FIXTURE_BOUNDARY",
            message: "Wejście ze źródłem 'fixture' musi znajdować się w katalogu 'fixtures/'.",
          });
        }
        if (!SHA256_RE.test(sha256)) {
          errors.push({
            field: `inputs[${idx}].sha256`,
            code: "INVALID_INPUT_SHA256",
            message: "Wejście wymaga poprawnego 64-znakowego skrótu SHA-256.",
          });
        }
        if (hasInputId && (typeof entry.input_id !== "string" || !IDENTIFIER_RE.test(inputId))) {
          errors.push({
            field: `inputs[${idx}].input_id`,
            code: "INVALID_INPUT_ID",
            message: "Opcjonalne pole input_id musi być poprawnym identyfikatorem tekstowym.",
          });
        }
        if (hasSource && (typeof entry.source !== "string" || !VALID_INPUT_SOURCES.has(source))) {
          errors.push({
            field: `inputs[${idx}].source`,
            code: "INVALID_INPUT_SOURCE",
            message: "Dozwolone źródła wejścia to wyłącznie 'fixture' albo 'artifact_store'.",
          });
        }
        if (hasDescription && typeof entry.description !== "string") {
          errors.push({
            field: `inputs[${idx}].description`,
            code: "INVALID_INPUT_DESCRIPTION",
            message: "Pole description w inputs musi być tekstem.",
          });
        }
        normalizedInputs.push({
          ...(hasInputId && inputId ? { input_id: inputId } : {}),
          path: path.replace(/\\/g, "/"),
          sha256,
          ...(hasSource && VALID_INPUT_SOURCES.has(source)
            ? { source: source as "fixture" | "artifact_store" }
            : {}),
          ...(hasDescription && description ? { description } : {}),
        });
      });
    }
  }

  const normalizedSteps: ScenarioStep[] = [];
  const stepIds = new Set<string>();
  if (!Array.isArray(input.steps) || input.steps.length === 0) {
    errors.push({
      field: "steps",
      code: "STEPS_REQUIRED",
      message: "Scenariusz musi zawierać co najmniej jeden krok.",
    });
  } else {
    input.steps.forEach((step, idx) => {
      if (!isPlainObject(step)) {
        errors.push({
          field: `steps[${idx}]`,
          code: "INVALID_STEP",
          message: "Każdy element steps musi być obiektem JSON.",
        });
        return;
      }
      const stepId = typeof step.step_id === "string" ? step.step_id.trim() : "";
      const action = typeof step.action === "string" ? step.action.trim() : "";
      if (!IDENTIFIER_RE.test(stepId)) {
        errors.push({
          field: `steps[${idx}].step_id`,
          code: "INVALID_STEP_ID",
          message: "step_id musi być poprawnym identyfikatorem (np. s1).",
        });
      } else if (stepIds.has(stepId)) {
        errors.push({
          field: `steps[${idx}].step_id`,
          code: "DUPLICATE_STEP_ID",
          message: `Zduplikowany identyfikator kroku '${stepId}'.`,
        });
      } else {
        stepIds.add(stepId);
      }
      if (!action) {
        errors.push({
          field: `steps[${idx}].action`,
          code: "EMPTY_STEP_ACTION",
          message: "Opis działania kroku nie może być pusty.",
        });
      }
      normalizedSteps.push({ step_id: stepId, action });
    });
  }

  const normalizedAssertions: ScenarioAssertion[] = [];
  const assertionIds = new Set<string>();
  if (!Array.isArray(input.assertions) || input.assertions.length === 0) {
    errors.push({
      field: "assertions",
      code: "ASSERTIONS_REQUIRED",
      message: "Scenariusz musi definiować co najmniej jeden oczekiwany wynik (asercję).",
    });
  } else {
    input.assertions.forEach((rawAssertion, idx) => {
      const prefix = `assertions[${idx}]`;
      if (!isPlainObject(rawAssertion)) {
        errors.push({
          field: prefix,
          code: "INVALID_ASSERTION",
          message: "Każda asercja musi być obiektem JSON.",
        });
        return;
      }
      const assertionId =
        typeof rawAssertion.assertion_id === "string" ? rawAssertion.assertion_id.trim() : "";
      const stepId = typeof rawAssertion.step_id === "string" ? rawAssertion.step_id.trim() : "";
      const kind = rawAssertion.kind;
      const description =
        typeof rawAssertion.description === "string" && rawAssertion.description.trim().length > 0
          ? rawAssertion.description.trim()
          : undefined;

      if (!IDENTIFIER_RE.test(assertionId)) {
        errors.push({
          field: `${prefix}.assertion_id`,
          code: "INVALID_ASSERTION_ID",
          message: "assertion_id musi być poprawnym identyfikatorem (np. a1).",
        });
      } else if (assertionIds.has(assertionId)) {
        errors.push({
          field: `${prefix}.assertion_id`,
          code: "DUPLICATE_ASSERTION_ID",
          message: `Zduplikowany identyfikator asercji '${assertionId}'.`,
        });
      } else {
        assertionIds.add(assertionId);
      }

      if (!stepId || !stepIds.has(stepId)) {
        errors.push({
          field: `${prefix}.step_id`,
          code: "UNKNOWN_STEP_REF",
          message: `Asercja '${assertionId || idx}' odwołuje się do nieistniejącego kroku '${stepId}'.`,
        });
      }

      if (kind === "ui.visible") {
        const locator = validateUiLocator(rawAssertion.locator, prefix, errors);
        if (typeof rawAssertion.expected !== "boolean") {
          errors.push({
            field: `${prefix}.expected`,
            code: "INVALID_EXPECTED",
            message: "Asercja ui.visible wymaga wartości logicznej expected (true/false).",
          });
        }
        if (locator && typeof rawAssertion.expected === "boolean") {
          normalizedAssertions.push({
            assertion_id: assertionId,
            step_id: stepId,
            kind,
            locator,
            expected: rawAssertion.expected,
            ...(description ? { description } : {}),
          });
        }
      } else if (kind === "ui.text") {
        const locator = validateUiLocator(rawAssertion.locator, prefix, errors);
        if (typeof rawAssertion.expected !== "string" || rawAssertion.expected.length === 0) {
          errors.push({
            field: `${prefix}.expected`,
            code: "INVALID_EXPECTED",
            message: "Asercja ui.text wymaga niepustego ciągu znaków expected.",
          });
        }
        if (locator && typeof rawAssertion.expected === "string" && rawAssertion.expected.length > 0) {
          normalizedAssertions.push({
            assertion_id: assertionId,
            step_id: stepId,
            kind,
            locator,
            expected: rawAssertion.expected,
            ...(description ? { description } : {}),
          });
        }
      } else if (kind === "ui.value") {
        const locator = validateUiLocator(rawAssertion.locator, prefix, errors);
        const validExpected =
          typeof rawAssertion.expected === "string" ||
          (typeof rawAssertion.expected === "number" && Number.isFinite(rawAssertion.expected));
        if (!validExpected) {
          errors.push({
            field: `${prefix}.expected`,
            code: "INVALID_EXPECTED",
            message: "Asercja ui.value wymaga tekstu lub skończonej liczby expected.",
          });
        }
        if (locator && validExpected) {
          normalizedAssertions.push({
            assertion_id: assertionId,
            step_id: stepId,
            kind,
            locator,
            expected: rawAssertion.expected as string | number,
            ...(description ? { description } : {}),
          });
        }
      } else if (kind === "solver.completed") {
        const expectedProfile =
          typeof rawAssertion.expected_profile === "string" &&
          rawAssertion.expected_profile.trim().length > 0
            ? rawAssertion.expected_profile.trim()
            : undefined;
        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          ...(expectedProfile ? { expected_profile: expectedProfile } : {}),
          ...(description ? { description } : {}),
        });
      } else if (kind === "numeric.close") {
        const numAssertion = rawAssertion as unknown as NumericCloseAssertion;
        const actualArtifact =
          typeof numAssertion.actual?.artifact === "string" ? numAssertion.actual.artifact.trim() : "";
        const actualField =
          typeof numAssertion.actual?.field === "string" ? numAssertion.actual.field.trim() : "";
        const refField =
          typeof numAssertion.reference?.field === "string" ? numAssertion.reference.field.trim() : "";
        const refSha =
          typeof numAssertion.reference?.sha256 === "string" &&
          numAssertion.reference.sha256.trim().length > 0
            ? numAssertion.reference.sha256.trim().toLowerCase()
            : undefined;
        const refSource =
          typeof numAssertion.reference?.source === "string" &&
          numAssertion.reference.source.trim().length > 0
            ? numAssertion.reference.source.trim()
            : undefined;
        const rawOracleRunId: unknown = numAssertion.reference?.oracle_run_id;
        const rawOracleArtifactPath: unknown = numAssertion.reference?.oracle_artifact_path;
        const rawOracleArtifactSha: unknown = numAssertion.reference?.oracle_artifact_sha256;
        const oracleRunId = typeof rawOracleRunId === "string" ? rawOracleRunId.trim() : undefined;
        const oracleArtifactPath = typeof rawOracleArtifactPath === "string"
          ? rawOracleArtifactPath.trim() : undefined;
        const oracleArtifactSha = typeof rawOracleArtifactSha === "string"
          ? rawOracleArtifactSha.trim().toLowerCase() : undefined;
        const unit = typeof numAssertion.unit === "string" ? numAssertion.unit.trim() : "";
        const rawAtol = (numAssertion as { atol?: unknown }).atol;
        const rawRtol = (numAssertion as { rtol?: unknown }).rtol;
        const validAtol = typeof rawAtol === "number" && Number.isFinite(rawAtol) && rawAtol >= 0;
        const validRtol = typeof rawRtol === "number" && Number.isFinite(rawRtol) && rawRtol >= 0;

        if (!actualArtifact || !isSafeRelativePath(actualArtifact)) {
          errors.push({
            field: `${prefix}.actual.artifact`,
            code: "INVALID_NUMERIC_ACTUAL",
            message: "numeric.close wymaga bezpiecznej ścieżki względnej actual.artifact wewnątrz katalogu wyników.",
          });
        }
        if (!actualField) {
          errors.push({
            field: `${prefix}.actual.field`,
            code: "INVALID_NUMERIC_ACTUAL",
            message: "numeric.close wymaga nazwy pola actual.field.",
          });
        }
        if (!refField) {
          errors.push({
            field: `${prefix}.reference.field`,
            code: "INVALID_NUMERIC_REFERENCE",
            message: "numeric.close wymaga nazwy pola reference.field.",
          });
        }
        if (refSha !== undefined && !SHA256_RE.test(refSha)) {
          errors.push({
            field: `${prefix}.reference.sha256`,
            code: "INVALID_REFERENCE_SHA256",
            message: "reference.sha256 musi być 64-znakowym skrótem SHA-256.",
          });
        }
        if (rawOracleRunId !== undefined && (!oracleRunId || Array.from(oracleRunId).length > 120)) {
          errors.push({
            field: `${prefix}.reference.oracle_run_id`,
            code: "INVALID_ORACLE_RUN_ID",
            message: "reference.oracle_run_id musi zawierać od 1 do 120 znaków.",
          });
        }
        if (
          rawOracleArtifactPath !== undefined &&
          (!oracleArtifactPath || Array.from(oracleArtifactPath).length > 260 || !isSafeRelativePath(oracleArtifactPath))
        ) {
          errors.push({
            field: `${prefix}.reference.oracle_artifact_path`,
            code: "INVALID_ORACLE_ARTIFACT_PATH",
            message: "reference.oracle_artifact_path musi być bezpieczną ścieżką względną o długości do 260 znaków.",
          });
        }
        if (
          rawOracleArtifactSha !== undefined &&
          (oracleArtifactSha === undefined || !SHA256_RE.test(oracleArtifactSha))
        ) {
          errors.push({
            field: `${prefix}.reference.oracle_artifact_sha256`,
            code: "INVALID_ORACLE_ARTIFACT_SHA256",
            message: "reference.oracle_artifact_sha256 musi być 64-znakowym skrótem SHA-256.",
          });
        }
        if (!unit) {
          errors.push({
            field: `${prefix}.unit`,
            code: "INVALID_UNIT",
            message: "numeric.close wymaga określenia jednostki (np. '1', 'A/m', 'T', 'J/m^3').",
          });
        }
        if (!validAtol) {
          errors.push({
            field: `${prefix}.atol`,
            code: "INVALID_ATOL",
            message: "Tolerancja bezwzględna atol musi być liczbą nieujemną.",
          });
        }
        if (!validRtol) {
          errors.push({
            field: `${prefix}.rtol`,
            code: "INVALID_RTOL",
            message: "Tolerancja względna rtol musi być liczbą nieujemną.",
          });
        }

        const rawExpectedVal = (numAssertion as { expected_value?: unknown }).expected_value;
        const expectedValue =
          typeof rawExpectedVal === "number" && Number.isFinite(rawExpectedVal)
            ? rawExpectedVal
            : undefined;
        const rawNorm = (numAssertion as { norm?: unknown }).norm;
        const norm =
          rawNorm === "abs" || rawNorm === "rel" || rawNorm === "l2" || rawNorm === "linf"
            ? rawNorm
            : undefined;
        const rawSourceLine = (numAssertion as { source_line?: unknown }).source_line;
        const sourceLine =
          typeof rawSourceLine === "number" && Number.isInteger(rawSourceLine) && rawSourceLine >= 1
            ? rawSourceLine
            : undefined;

        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          actual: { artifact: actualArtifact, field: actualField },
          reference: {
            ...(refSha ? { sha256: refSha } : {}),
            field: refField,
            ...(refSource ? { source: refSource } : {}),
            ...(oracleRunId ? { oracle_run_id: oracleRunId } : {}),
            ...(oracleArtifactPath ? { oracle_artifact_path: oracleArtifactPath } : {}),
            ...(oracleArtifactSha ? { oracle_artifact_sha256: oracleArtifactSha } : {}),
          },
          ...(expectedValue !== undefined ? { expected_value: expectedValue } : {}),
          ...(norm ? { norm } : {}),
          ...(sourceLine !== undefined ? { source_line: sourceLine } : {}),
          unit,
          atol: validAtol ? rawAtol : 0,
          rtol: validRtol ? rawRtol : 0,
          ...(description ? { description } : {}),
        });
      } else if (kind === "parity.close") {
        const parityAssertion = rawAssertion as unknown as ParityCloseAssertion;
        const actualArtifact =
          typeof parityAssertion.actual?.artifact === "string"
            ? parityAssertion.actual.artifact.trim()
            : "";
        const actualField =
          typeof parityAssertion.actual?.field === "string"
            ? parityAssertion.actual.field.trim()
            : "";
        const baselineSource = parityAssertion.baseline?.source;
        const baselineField =
          typeof parityAssertion.baseline?.field === "string"
            ? parityAssertion.baseline.field.trim()
            : "";
        const baselineVariantId =
          typeof parityAssertion.baseline?.variant_id === "string" &&
          parityAssertion.baseline.variant_id.trim().length > 0
            ? parityAssertion.baseline.variant_id.trim()
            : undefined;
        const unit = typeof parityAssertion.unit === "string" ? parityAssertion.unit.trim() : "";
        const rawAtol = (parityAssertion as { atol?: unknown }).atol;
        const rawRtol = (parityAssertion as { rtol?: unknown }).rtol;
        const validAtol = typeof rawAtol === "number" && Number.isFinite(rawAtol) && rawAtol >= 0;
        const validRtol = typeof rawRtol === "number" && Number.isFinite(rawRtol) && rawRtol >= 0;
        const rawNorm = (parityAssertion as { norm?: unknown }).norm;
        const norm =
          rawNorm === "abs" || rawNorm === "rel" || rawNorm === "l2" || rawNorm === "linf"
            ? rawNorm
            : "linf";
        const rawSourceLine = (parityAssertion as { source_line?: unknown }).source_line;
        const sourceLine =
          typeof rawSourceLine === "number" && Number.isInteger(rawSourceLine) && rawSourceLine >= 1
            ? rawSourceLine
            : undefined;

        if (!actualArtifact || !isSafeRelativePath(actualArtifact)) {
          errors.push({
            field: `${prefix}.actual.artifact`,
            code: "INVALID_PARITY_ACTUAL",
            message: "parity.close wymaga bezpiecznej ścieżki względnej actual.artifact.",
          });
        }
        if (!actualField) {
          errors.push({
            field: `${prefix}.actual.field`,
            code: "INVALID_PARITY_ACTUAL",
            message: "parity.close wymaga nazwy pola actual.field.",
          });
        }
        if (
          baselineSource !== "oracle_mumax3" &&
          baselineSource !== "baseline_variant" &&
          baselineSource !== "analytical"
        ) {
          errors.push({
            field: `${prefix}.baseline.source`,
            code: "INVALID_PARITY_BASELINE",
            message:
              "parity.close wymaga baseline.source ('oracle_mumax3', 'baseline_variant' lub 'analytical').",
          });
        }
        if (!baselineField) {
          errors.push({
            field: `${prefix}.baseline.field`,
            code: "INVALID_PARITY_BASELINE",
            message: "parity.close wymaga nazwy pola baseline.field.",
          });
        }
        if (!unit) {
          errors.push({
            field: `${prefix}.unit`,
            code: "INVALID_UNIT",
            message: "parity.close wymaga określenia jednostki SI.",
          });
        }
        if (!validAtol) {
          errors.push({
            field: `${prefix}.atol`,
            code: "INVALID_ATOL",
            message: "Tolerancja atol w parity.close musi być liczbą nieujemną.",
          });
        }
        if (!validRtol) {
          errors.push({
            field: `${prefix}.rtol`,
            code: "INVALID_RTOL",
            message: "Tolerancja rtol w parity.close musi być liczbą nieujemną.",
          });
        }

        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          actual: { artifact: actualArtifact, field: actualField },
          baseline: {
            source:
              baselineSource === "oracle_mumax3" ||
              baselineSource === "baseline_variant" ||
              baselineSource === "analytical"
                ? baselineSource
                : "oracle_mumax3",
            ...(baselineVariantId ? { variant_id: baselineVariantId } : {}),
            field: baselineField,
          },
          norm,
          ...(sourceLine !== undefined ? { source_line: sourceLine } : {}),
          unit,
          atol: validAtol ? rawAtol : 0,
          rtol: validRtol ? rawRtol : 0,
          ...(description ? { description } : {}),
        });
      } else {
        errors.push({
          field: `${prefix}.kind`,
          code: "INVALID_ASSERTION_KIND",
          message:
            "Dozwolone typy asercji testlab/v1: ui.visible, ui.text, ui.value, solver.completed, numeric.close, parity.close.",
        });
      }
    });
  }

  // Cross-mode assertion requirements from Section 4 of the TestLab v3.2 specification.
  if (mode && normalizedAssertions.length > 0) {
    const hasUiAssertion = normalizedAssertions.some(
      (a) => a.kind === "ui.visible" || a.kind === "ui.text" || a.kind === "ui.value",
    );
    const hasSolverCompleted = normalizedAssertions.some((a) => a.kind === "solver.completed");
    const hasNumericClose = normalizedAssertions.some(
      (a) => a.kind === "numeric.close" || a.kind === "parity.close",
    );

    if (mode === "ui" && uiScope === "interface_only") {
      if (!hasUiAssertion) {
        errors.push({
          field: "assertions",
          code: "UI_ASSERTION_REQUIRED",
          message: "Zakres 'interface_only' wymaga co najmniej jednej asercji UI (ui.visible, ui.text lub ui.value).",
        });
      }
      if (hasSolverCompleted || hasNumericClose) {
        errors.push({
          field: "assertions",
          code: "SOLVER_ASSERTION_FORBIDDEN_FOR_INTERFACE_ONLY",
          message:
            "Zakres 'interface_only' nie może zawierać asercji solverowych; użyj 'interface_and_solver'.",
        });
      }
    } else if (mode === "ui" && uiScope === "interface_and_solver") {
      if (!hasUiAssertion || !hasSolverCompleted) {
        errors.push({
          field: "assertions",
          code: "UI_AND_SOLVER_ASSERTIONS_REQUIRED",
          message:
            "Zakres 'interface_and_solver' wymaga zarówno asercji UI, jak i asercji 'solver.completed'.",
        });
      }
    } else if (mode === "solver_headless") {
      if (hasUiAssertion) {
        errors.push({
          field: "assertions",
          code: "UI_ASSERTION_FORBIDDEN_FOR_SOLVER_HEADLESS",
          message: "Tryb 'solver_headless' działa bez przeglądarki i nie dopuszcza asercji UI.",
        });
      }
      const isSourceSuiteAdapter =
        input.execution_adapter === "repo_command" || input.execution_adapter === "external_ci";
      if (!hasSolverCompleted || (!isSourceSuiteAdapter && !hasNumericClose)) {
        errors.push({
          field: "assertions",
          code: "SOLVER_AND_NUMERIC_ASSERTIONS_REQUIRED",
          message: isSourceSuiteAdapter
            ? "Scenariusz repo_command / external_ci wymaga co najmniej asercji 'solver.completed'."
            : "Scenariusz 'solver_headless' wymaga asercji 'solver.completed' oraz co najmniej jednej 'numeric.close'.",
        });
      }
    }
  }

  if (errors.length > 0 || !mode) {
    return { ok: false, errors };
  }

  const manifest: ScenarioManifestV1 = {
    schema_version: "testlab/v1",
    scenario_id: scenarioId,
    title,
    goal,
    mode,
    ...(mode === "ui" && uiScope ? { ui_scope: uiScope } : {}),
    entrypoint,
    target,
    profile,
    timeout_s,
    inputs: normalizedInputs,
    steps: normalizedSteps,
    assertions: normalizedAssertions,
  };

  const manifest_yaml = canonicalizeScenarioYaml(manifest);
  const layout = resolveTestRepositoryLayout(scenarioId, mode);

  return {
    ok: true,
    errors: [],
    manifest,
    manifest_yaml,
    layout,
  };
}

export function hasEnergyRatioAssertion(assertions: readonly ScenarioAssertion[]): boolean {
  return assertions.some((assertion) =>
    (assertion.kind === "numeric.close" || assertion.kind === "parity.close") &&
    assertion.actual.artifact === "observables.json" && assertion.actual.field === "energy_ratio_R",
  );
}

export function hasOracleParityAssertions(assertions: readonly ScenarioAssertion[]): boolean {
  return assertions.some(
    (assertion) =>
      assertion.kind === "parity.close" && assertion.baseline.source === "oracle_mumax3",
  );
}
