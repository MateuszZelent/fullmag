import YAML from "yaml";

import type {
  EvidenceTier,
  ExecutionAdapter,
  ExecutionLane,
  Field3dInvarianceKind,
  NumericCloseAssertion,
  ParityCloseAssertion,
  PhysicsBaselineSource,
  ProductArea,
  ResourceKind,
  ScenarioAssertion,
  ScenarioDraftInput,
  ScenarioEntrypoint,
  ScenarioInputRef,
  ScenarioManifestV1,
  ScenarioMode,
  ScenarioSchemaVersion,
  ScenarioStep,
  ScenarioTestLayout,
  SweepApplicationScope,
  TargetRefKind,
  TestLevel,
  ToleranceProfileId,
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
export const VALID_SCHEMA_VERSIONS: readonly ScenarioSchemaVersion[] = [
  "testlab/v1",
  "testlab/scenario-v1",
];
export const VALID_TOLERANCE_PROFILES: readonly ToleranceProfileId[] = [
  "same_disc_fp64_cpu_gpu",
  "fdm_fp64_vs_fp32",
  "fdm_vs_mumax3_fp32",
  "fdm_vs_fem_converged",
];
export const VALID_SWEEP_APPLICATION_SCOPES: readonly SweepApplicationScope[] = [
  "all",
  "finest_only",
];
export const VALID_FIELD3D_INVARIANCES: readonly Field3dInvarianceKind[] = [
  "none",
  "collective_shift",
  "discrete_group",
  "zero_mean_gauge",
  "u1_complex_phase",
];
export const VALID_PHYSICS_BASELINE_SOURCES: readonly PhysicsBaselineSource[] = [
  "oracle_mumax3",
  "baseline_variant",
  "analytical",
];

export function isScenarioSchemaVersion(value: unknown): value is ScenarioSchemaVersion {
  return typeof value === "string" && (VALID_SCHEMA_VERSIONS as readonly string[]).includes(value);
}

export function isToleranceProfileId(value: unknown): value is ToleranceProfileId {
  return (
    typeof value === "string" && (VALID_TOLERANCE_PROFILES as readonly string[]).includes(value)
  );
}

export function isSweepApplicationScope(value: unknown): value is SweepApplicationScope {
  return (
    typeof value === "string" &&
    (VALID_SWEEP_APPLICATION_SCOPES as readonly string[]).includes(value)
  );
}

export function isField3dInvarianceKind(value: unknown): value is Field3dInvarianceKind {
  return (
    typeof value === "string" && (VALID_FIELD3D_INVARIANCES as readonly string[]).includes(value)
  );
}

export function isPhysicsBaselineSource(value: unknown): value is PhysicsBaselineSource {
  return (
    typeof value === "string" &&
    (VALID_PHYSICS_BASELINE_SOURCES as readonly string[]).includes(value)
  );
}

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
  const normalizedMode = mode === "solver" ? "solver_headless" : mode;

  if (!isScenarioMode(normalizedMode)) {
    errors.push({
      field: "mode",
      code: "INVALID_MODE",
      message: "Tryb musi mieć wartość 'solver_headless' ('solver') albo 'ui'.",
    });
    return { ok: false, ui_scope: null, errors };
  }

  const hasScope =
    uiScope !== undefined &&
    uiScope !== null &&
    !(typeof uiScope === "string" && uiScope.trim() === "");

  if (normalizedMode === "solver_headless") {
    if (hasScope) {
      errors.push({
        field: "ui_scope",
        code: "UI_SCOPE_FORBIDDEN_FOR_SOLVER_HEADLESS",
        message: "Dla trybu 'solver_headless' pole 'ui_scope' musi pozostać puste.",
      });
      return { ok: false, mode: normalizedMode, ui_scope: null, errors };
    }
    return { ok: true, mode: normalizedMode, ui_scope: null, errors: [] };
  }

  // normalizedMode === "ui"
  if (!hasScope) {
    errors.push({
      field: "ui_scope",
      code: "UI_SCOPE_REQUIRED_FOR_UI",
      message: "Dla trybu 'ui' wymagane jest pole 'ui_scope' ('interface_only' albo 'interface_and_solver').",
    });
    return { ok: false, mode: normalizedMode, ui_scope: null, errors };
  }

  if (!isUiScope(uiScope)) {
    errors.push({
      field: "ui_scope",
      code: "INVALID_UI_SCOPE",
      message: "Pole 'ui_scope' musi mieć wartość 'interface_only' albo 'interface_and_solver'.",
    });
    return { ok: false, mode: normalizedMode, ui_scope: null, errors };
  }

  return { ok: true, mode: normalizedMode, ui_scope: uiScope, errors: [] };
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

  if (input.schema_version !== undefined && !isScenarioSchemaVersion(input.schema_version)) {
    errors.push({
      field: "schema_version",
      code: "UNSUPPORTED_SCHEMA_VERSION",
      message: "Manifest musi deklarować schema_version: 'testlab/v1' albo 'testlab/scenario-v1'.",
    });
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

  const fallbackGoal = title.length >= 3 ? title : scenarioId ? `Scenario ${scenarioId}` : title;
  const goal =
    input.goal === undefined || input.goal === null
      ? fallbackGoal
      : typeof input.goal === "string"
        ? input.goal.trim()
        : "";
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
  if ((input.steps === undefined || input.steps === null) && mode === "solver_headless") {
    normalizedSteps.push({ step_id: "solve", action: "Execute solver scenario" });
    stepIds.add("solve");
  } else if (!Array.isArray(input.steps) || input.steps.length === 0) {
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
      const hasExplicitStepId =
        rawAssertion.step_id !== undefined && rawAssertion.step_id !== null;
      const stepId = hasExplicitStepId
        ? typeof rawAssertion.step_id === "string"
          ? rawAssertion.step_id.trim()
          : ""
        : (normalizedSteps[0]?.step_id ?? "solve");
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

      if (hasExplicitStepId && (!stepId || !stepIds.has(stepId))) {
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

        const rawExpectedVal = (numAssertion as { expected_value?: unknown }).expected_value;
        let expectedValue: number | readonly number[] | undefined;
        if (rawExpectedVal !== undefined && rawExpectedVal !== null) {
          if (typeof rawExpectedVal === "number" && Number.isFinite(rawExpectedVal)) {
            expectedValue = rawExpectedVal;
          } else if (
            Array.isArray(rawExpectedVal) &&
            rawExpectedVal.length > 0 &&
            rawExpectedVal.every((v) => typeof v === "number" && Number.isFinite(v))
          ) {
            expectedValue = [...(rawExpectedVal as number[])];
          } else {
            errors.push({
              field: `${prefix}.expected_value`,
              code: "INVALID_EXPECTED_VALUE",
              message:
                "expected_value w numeric.close musi być skończoną liczbą albo niepustą tablicą skończonych liczb.",
            });
          }
        }

        const hasExplicitReference =
          rawAssertion.reference !== undefined && rawAssertion.reference !== null;
        const rawRefField =
          typeof numAssertion.reference?.field === "string" ? numAssertion.reference.field.trim() : "";
        const refField =
          !hasExplicitReference && expectedValue !== undefined ? actualField : rawRefField;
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

        const rawToleranceProfile = (numAssertion as { tolerance_profile?: unknown }).tolerance_profile;
        let toleranceProfile: ToleranceProfileId | undefined;
        if (rawToleranceProfile !== undefined && rawToleranceProfile !== null) {
          if (isToleranceProfileId(rawToleranceProfile)) {
            toleranceProfile = rawToleranceProfile;
          } else {
            errors.push({
              field: `${prefix}.tolerance_profile`,
              code: "INVALID_TOLERANCE_PROFILE",
              message: `Nieznany profil tolerancji '${String(rawToleranceProfile)}'.`,
            });
          }
        }

        const rawApplyOnSweep = (numAssertion as { apply_on_sweep?: unknown }).apply_on_sweep;
        let applyOnSweep: SweepApplicationScope | undefined;
        if (rawApplyOnSweep !== undefined && rawApplyOnSweep !== null) {
          if (isSweepApplicationScope(rawApplyOnSweep)) {
            applyOnSweep = rawApplyOnSweep;
          } else {
            errors.push({
              field: `${prefix}.apply_on_sweep`,
              code: "INVALID_APPLY_ON_SWEEP",
              message: "apply_on_sweep musi mieć wartość 'all' albo 'finest_only'.",
            });
          }
        }

        const rawAtol = (numAssertion as { atol?: unknown }).atol;
        const rawRtol = (numAssertion as { rtol?: unknown }).rtol;
        const explicitValidAtol =
          typeof rawAtol === "number" && Number.isFinite(rawAtol) && rawAtol >= 0;
        const explicitValidRtol =
          typeof rawRtol === "number" && Number.isFinite(rawRtol) && rawRtol >= 0;
        const validAtol =
          explicitValidAtol ||
          (rawAtol === undefined && (explicitValidRtol || toleranceProfile !== undefined));
        const validRtol =
          explicitValidRtol ||
          (rawRtol === undefined && (explicitValidAtol || toleranceProfile !== undefined));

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
            message: "numeric.close wymaga nazwy pola reference.field albo inline expected_value.",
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

        const rawNorm = (numAssertion as { norm?: unknown }).norm;
        if (
          rawNorm !== undefined &&
          rawNorm !== null &&
          rawNorm !== "abs" &&
          rawNorm !== "rel" &&
          rawNorm !== "l2" &&
          rawNorm !== "linf"
        ) {
          errors.push({
            field: `${prefix}.norm`,
            code: "INVALID_NORM",
            message: "norm w numeric.close musi mieć wartość 'abs', 'rel', 'l2' albo 'linf'.",
          });
        }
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
          ...(toleranceProfile ? { tolerance_profile: toleranceProfile } : {}),
          ...(applyOnSweep ? { apply_on_sweep: applyOnSweep } : {}),
          ...(sourceLine !== undefined ? { source_line: sourceLine } : {}),
          unit,
          atol: explicitValidAtol ? rawAtol : 0,
          rtol: explicitValidRtol ? rawRtol : 0,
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

        const rawToleranceProfile = (parityAssertion as { tolerance_profile?: unknown }).tolerance_profile;
        let toleranceProfile: ToleranceProfileId | undefined;
        if (rawToleranceProfile !== undefined && rawToleranceProfile !== null) {
          if (isToleranceProfileId(rawToleranceProfile)) {
            toleranceProfile = rawToleranceProfile;
          } else {
            errors.push({
              field: `${prefix}.tolerance_profile`,
              code: "INVALID_TOLERANCE_PROFILE",
              message: `Nieznany profil tolerancji '${String(rawToleranceProfile)}'.`,
            });
          }
        }

        const rawApplyOnSweep = (parityAssertion as { apply_on_sweep?: unknown }).apply_on_sweep;
        let applyOnSweep: SweepApplicationScope | undefined;
        if (rawApplyOnSweep !== undefined && rawApplyOnSweep !== null) {
          if (isSweepApplicationScope(rawApplyOnSweep)) {
            applyOnSweep = rawApplyOnSweep;
          } else {
            errors.push({
              field: `${prefix}.apply_on_sweep`,
              code: "INVALID_APPLY_ON_SWEEP",
              message: "apply_on_sweep musi mieć wartość 'all' albo 'finest_only'.",
            });
          }
        }

        const rawAtol = (parityAssertion as { atol?: unknown }).atol;
        const rawRtol = (parityAssertion as { rtol?: unknown }).rtol;
        const explicitValidAtol =
          typeof rawAtol === "number" && Number.isFinite(rawAtol) && rawAtol >= 0;
        const explicitValidRtol =
          typeof rawRtol === "number" && Number.isFinite(rawRtol) && rawRtol >= 0;
        const validAtol =
          explicitValidAtol ||
          (rawAtol === undefined && (explicitValidRtol || toleranceProfile !== undefined));
        const validRtol =
          explicitValidRtol ||
          (rawRtol === undefined && (explicitValidAtol || toleranceProfile !== undefined));

        const rawNorm = (parityAssertion as { norm?: unknown }).norm;
        if (
          rawNorm !== undefined &&
          rawNorm !== null &&
          rawNorm !== "abs" &&
          rawNorm !== "rel" &&
          rawNorm !== "l2" &&
          rawNorm !== "linf"
        ) {
          errors.push({
            field: `${prefix}.norm`,
            code: "INVALID_NORM",
            message: "norm w parity.close musi mieć wartość 'abs', 'rel', 'l2' albo 'linf'.",
          });
        }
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
        if (!isPhysicsBaselineSource(baselineSource)) {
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
            source: isPhysicsBaselineSource(baselineSource) ? baselineSource : "oracle_mumax3",
            ...(baselineVariantId ? { variant_id: baselineVariantId } : {}),
            field: baselineField,
          },
          norm,
          ...(toleranceProfile ? { tolerance_profile: toleranceProfile } : {}),
          ...(applyOnSweep ? { apply_on_sweep: applyOnSweep } : {}),
          ...(sourceLine !== undefined ? { source_line: sourceLine } : {}),
          unit,
          atol: explicitValidAtol ? rawAtol : 0,
          rtol: explicitValidRtol ? rawRtol : 0,
          ...(description ? { description } : {}),
        });
      } else if (kind === "series.close") {
        const metric = typeof rawAssertion.metric === "string" ? rawAssertion.metric.trim() : "";
        const unit = typeof rawAssertion.unit === "string" ? rawAssertion.unit.trim() : "";
        const rawArtifact = rawAssertion.artifact;
        const artifact =
          typeof rawArtifact === "string" && rawArtifact.trim().length > 0
            ? rawArtifact.trim()
            : undefined;
        const baselineSource = rawAssertion.baseline_source;
        const baselineVariantId =
          typeof rawAssertion.baseline_variant_id === "string" &&
          rawAssertion.baseline_variant_id.trim().length > 0
            ? rawAssertion.baseline_variant_id.trim()
            : undefined;
        const maxRelL2 = rawAssertion.max_rel_l2;
        const maxLinf = rawAssertion.max_linf;
        const maxLagS = rawAssertion.max_lag_s;
        const maxSwitchTimeErrS = rawAssertion.max_switch_time_err_s;
        const minDomainCoverage = rawAssertion.min_domain_coverage;

        if (!metric) {
          errors.push({
            field: `${prefix}.metric`,
            code: "INVALID_SERIES_METRIC",
            message: "series.close wymaga niepustej nazwy metryki (np. 'mx').",
          });
        }
        if (!unit) {
          errors.push({
            field: `${prefix}.unit`,
            code: "INVALID_UNIT",
            message: "series.close wymaga określenia jednostki SI.",
          });
        }
        if (rawArtifact !== undefined && rawArtifact !== null && (!artifact || !isSafeRelativePath(artifact))) {
          errors.push({
            field: `${prefix}.artifact`,
            code: "INVALID_SERIES_ARTIFACT",
            message: "series.close.artifact musi być bezpieczną ścieżką względną.",
          });
        }
        if (!isPhysicsBaselineSource(baselineSource)) {
          errors.push({
            field: `${prefix}.baseline_source`,
            code: "INVALID_SERIES_BASELINE",
            message:
              "series.close wymaga baseline_source ('oracle_mumax3', 'baseline_variant' lub 'analytical').",
          });
        }
        const validMaxRelL2 =
          typeof maxRelL2 === "number" && Number.isFinite(maxRelL2) && maxRelL2 >= 0;
        if (!validMaxRelL2) {
          errors.push({
            field: `${prefix}.max_rel_l2`,
            code: "INVALID_TOLERANCE",
            message: "series.close.max_rel_l2 musi być skończoną liczbą nieujemną.",
          });
        }
        const validMaxLinf =
          typeof maxLinf === "number" && Number.isFinite(maxLinf) && maxLinf >= 0;
        if (!validMaxLinf) {
          errors.push({
            field: `${prefix}.max_linf`,
            code: "INVALID_TOLERANCE",
            message: "series.close.max_linf musi być skończoną liczbą nieujemną.",
          });
        }
        if (
          maxLagS !== undefined &&
          maxLagS !== null &&
          !(typeof maxLagS === "number" && Number.isFinite(maxLagS) && maxLagS >= 0)
        ) {
          errors.push({
            field: `${prefix}.max_lag_s`,
            code: "INVALID_TOLERANCE",
            message: "series.close.max_lag_s musi być skończoną liczbą nieujemną.",
          });
        }
        if (
          maxSwitchTimeErrS !== undefined &&
          maxSwitchTimeErrS !== null &&
          !(
            typeof maxSwitchTimeErrS === "number" &&
            Number.isFinite(maxSwitchTimeErrS) &&
            maxSwitchTimeErrS >= 0
          )
        ) {
          errors.push({
            field: `${prefix}.max_switch_time_err_s`,
            code: "INVALID_TOLERANCE",
            message: "series.close.max_switch_time_err_s musi być skończoną liczbą nieujemną.",
          });
        }
        if (
          minDomainCoverage !== undefined &&
          minDomainCoverage !== null &&
          !(
            typeof minDomainCoverage === "number" &&
            Number.isFinite(minDomainCoverage) &&
            minDomainCoverage > 0 &&
            minDomainCoverage <= 1
          )
        ) {
          errors.push({
            field: `${prefix}.min_domain_coverage`,
            code: "INVALID_SERIES_COVERAGE",
            message: "series.close.min_domain_coverage musi należeć do przedziału (0, 1].",
          });
        }

        const rawToleranceProfile = rawAssertion.tolerance_profile;
        if (
          rawToleranceProfile !== undefined &&
          rawToleranceProfile !== null &&
          !isToleranceProfileId(rawToleranceProfile)
        ) {
          errors.push({
            field: `${prefix}.tolerance_profile`,
            code: "INVALID_TOLERANCE_PROFILE",
            message: `Nieznany profil tolerancji '${String(rawToleranceProfile)}'.`,
          });
        }
        const rawApplyOnSweep = rawAssertion.apply_on_sweep;
        if (
          rawApplyOnSweep !== undefined &&
          rawApplyOnSweep !== null &&
          !isSweepApplicationScope(rawApplyOnSweep)
        ) {
          errors.push({
            field: `${prefix}.apply_on_sweep`,
            code: "INVALID_APPLY_ON_SWEEP",
            message: "apply_on_sweep musi mieć wartość 'all' albo 'finest_only'.",
          });
        }

        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          metric,
          unit,
          ...(artifact ? { artifact } : {}),
          baseline_source: isPhysicsBaselineSource(baselineSource)
            ? baselineSource
            : "oracle_mumax3",
          ...(baselineVariantId ? { baseline_variant_id: baselineVariantId } : {}),
          max_rel_l2: validMaxRelL2 ? maxRelL2 : 0,
          max_linf: validMaxLinf ? maxLinf : 0,
          ...(typeof maxLagS === "number" && Number.isFinite(maxLagS) && maxLagS >= 0
            ? { max_lag_s: maxLagS }
            : {}),
          ...(typeof maxSwitchTimeErrS === "number" &&
          Number.isFinite(maxSwitchTimeErrS) &&
          maxSwitchTimeErrS >= 0
            ? { max_switch_time_err_s: maxSwitchTimeErrS }
            : {}),
          ...(typeof minDomainCoverage === "number" &&
          Number.isFinite(minDomainCoverage) &&
          minDomainCoverage > 0 &&
          minDomainCoverage <= 1
            ? { min_domain_coverage: minDomainCoverage }
            : {}),
          ...(isToleranceProfileId(rawToleranceProfile)
            ? { tolerance_profile: rawToleranceProfile }
            : {}),
          ...(isSweepApplicationScope(rawApplyOnSweep) ? { apply_on_sweep: rawApplyOnSweep } : {}),
          ...(description ? { description } : {}),
        });
      } else if (kind === "field3d.close") {
        const quantity =
          typeof rawAssertion.quantity === "string" ? rawAssertion.quantity.trim() : "";
        const baselineSource = rawAssertion.baseline_source;
        const baselineVariantId =
          typeof rawAssertion.baseline_variant_id === "string" &&
          rawAssertion.baseline_variant_id.trim().length > 0
            ? rawAssertion.baseline_variant_id.trim()
            : undefined;
        const rawArtifact = rawAssertion.artifact;
        const artifact =
          typeof rawArtifact === "string" && rawArtifact.trim().length > 0
            ? rawArtifact.trim()
            : undefined;
        const stageId =
          typeof rawAssertion.stage_id === "string" && rawAssertion.stage_id.trim().length > 0
            ? rawAssertion.stage_id.trim()
            : undefined;
        const rawInvariance = rawAssertion.invariance ?? "none";

        if (!quantity) {
          errors.push({
            field: `${prefix}.quantity`,
            code: "INVALID_FIELD3D_QUANTITY",
            message: "field3d.close wymaga określenia pola fizycznego quantity (np. 'm').",
          });
        }
        if (!isPhysicsBaselineSource(baselineSource)) {
          errors.push({
            field: `${prefix}.baseline_source`,
            code: "INVALID_FIELD3D_BASELINE",
            message:
              "field3d.close wymaga baseline_source ('oracle_mumax3', 'baseline_variant' lub 'analytical').",
          });
        }
        if (rawArtifact !== undefined && rawArtifact !== null && (!artifact || !isSafeRelativePath(artifact))) {
          errors.push({
            field: `${prefix}.artifact`,
            code: "INVALID_FIELD3D_ARTIFACT",
            message: "field3d.close.artifact musi być bezpieczną ścieżką względną.",
          });
        }
        if (!isField3dInvarianceKind(rawInvariance)) {
          errors.push({
            field: `${prefix}.invariance`,
            code: "INVALID_FIELD3D_INVARIANCE",
            message: `Nieznany tryb niezmienniczości field3d.close '${String(rawInvariance)}'.`,
          });
        }

        const toleranceFields = [
          "max_rel_l2_global",
          "max_linf_global",
          "max_rel_l2_interior",
          "max_linf_interior",
          "max_core_shift_nm",
          "max_skyrmion_charge_err",
          "max_unit_norm_defect",
        ] as const;
        const parsedTolerances: Partial<Record<(typeof toleranceFields)[number], number>> = {};
        let hasAnyField3dThreshold = false;

        for (const key of toleranceFields) {
          const val = rawAssertion[key];
          if (val === undefined || val === null) continue;
          hasAnyField3dThreshold = true;
          if (typeof val === "number" && Number.isFinite(val) && val >= 0) {
            parsedTolerances[key] = val;
          } else {
            errors.push({
              field: `${prefix}.${key}`,
              code: "INVALID_TOLERANCE",
              message: `field3d.close.${key} musi być skończoną liczbą nieujemną.`,
            });
          }
        }

        if (!hasAnyField3dThreshold) {
          errors.push({
            field: prefix,
            code: "INVALID_TOLERANCE",
            message: "field3d.close wymaga co najmniej jednego progu błędu (np. max_rel_l2_interior).",
          });
        }

        const minOverlap = rawAssertion.min_volume_overlap_ratio;
        if (
          minOverlap !== undefined &&
          minOverlap !== null &&
          !(typeof minOverlap === "number" && Number.isFinite(minOverlap) && minOverlap > 0 && minOverlap <= 1)
        ) {
          errors.push({
            field: `${prefix}.min_volume_overlap_ratio`,
            code: "INVALID_FIELD3D_OVERLAP",
            message: "min_volume_overlap_ratio musi należeć do przedziału (0, 1].",
          });
        }

        const interiorMargin = rawAssertion.interior_margin_cells;
        if (
          interiorMargin !== undefined &&
          interiorMargin !== null &&
          !(typeof interiorMargin === "number" && Number.isFinite(interiorMargin) && interiorMargin >= 0)
        ) {
          errors.push({
            field: `${prefix}.interior_margin_cells`,
            code: "INVALID_FIELD3D_MARGIN",
            message: "interior_margin_cells musi być skończoną liczbą nieujemną.",
          });
        }

        const retainArchive = rawAssertion.retain_raw_field_archive;
        if (
          retainArchive !== undefined &&
          retainArchive !== null &&
          retainArchive !== "on_failure" &&
          retainArchive !== "always" &&
          retainArchive !== "never"
        ) {
          errors.push({
            field: `${prefix}.retain_raw_field_archive`,
            code: "INVALID_FIELD3D_ARCHIVE_POLICY",
            message: "retain_raw_field_archive musi mieć wartość 'on_failure', 'always' albo 'never'.",
          });
        }

        const rawToleranceProfile = rawAssertion.tolerance_profile;
        if (
          rawToleranceProfile !== undefined &&
          rawToleranceProfile !== null &&
          !isToleranceProfileId(rawToleranceProfile)
        ) {
          errors.push({
            field: `${prefix}.tolerance_profile`,
            code: "INVALID_TOLERANCE_PROFILE",
            message: `Nieznany profil tolerancji '${String(rawToleranceProfile)}'.`,
          });
        }
        const rawApplyOnSweep = rawAssertion.apply_on_sweep;
        if (
          rawApplyOnSweep !== undefined &&
          rawApplyOnSweep !== null &&
          !isSweepApplicationScope(rawApplyOnSweep)
        ) {
          errors.push({
            field: `${prefix}.apply_on_sweep`,
            code: "INVALID_APPLY_ON_SWEEP",
            message: "apply_on_sweep musi mieć wartość 'all' albo 'finest_only'.",
          });
        }

        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          quantity,
          baseline_source: isPhysicsBaselineSource(baselineSource)
            ? baselineSource
            : "oracle_mumax3",
          ...(baselineVariantId ? { baseline_variant_id: baselineVariantId } : {}),
          ...(artifact ? { artifact } : {}),
          ...(stageId ? { stage_id: stageId } : {}),
          invariance: isField3dInvarianceKind(rawInvariance) ? rawInvariance : "none",
          ...parsedTolerances,
          ...(typeof minOverlap === "number" &&
          Number.isFinite(minOverlap) &&
          minOverlap > 0 &&
          minOverlap <= 1
            ? { min_volume_overlap_ratio: minOverlap }
            : {}),
          ...(typeof interiorMargin === "number" &&
          Number.isFinite(interiorMargin) &&
          interiorMargin >= 0
            ? { interior_margin_cells: interiorMargin }
            : {}),
          ...(retainArchive === "on_failure" ||
          retainArchive === "always" ||
          retainArchive === "never"
            ? { retain_raw_field_archive: retainArchive }
            : {}),
          ...(isToleranceProfileId(rawToleranceProfile)
            ? { tolerance_profile: rawToleranceProfile }
            : {}),
          ...(isSweepApplicationScope(rawApplyOnSweep) ? { apply_on_sweep: rawApplyOnSweep } : {}),
          ...(description ? { description } : {}),
        });
      } else if (kind === "convergence.order") {
        const metric = typeof rawAssertion.metric === "string" ? rawAssertion.metric.trim() : "";
        const rawArtifact = rawAssertion.artifact;
        const artifact =
          typeof rawArtifact === "string" && rawArtifact.trim().length > 0
            ? rawArtifact.trim()
            : undefined;
        const minOrderP = rawAssertion.min_order_p;
        const rawMinR2 = rawAssertion.min_r2;
        const rawRequireMonotonic = rawAssertion.require_monotonic_tail;
        const noiseFloor = rawAssertion.noise_floor;
        const maxFinestError = rawAssertion.max_finest_error;
        const maxGciFine = rawAssertion.max_gci_fine;

        if (!metric) {
          errors.push({
            field: `${prefix}.metric`,
            code: "INVALID_CONVERGENCE_METRIC",
            message: "convergence.order wymaga niepustej nazwy metryki błędu (np. 'l2_error').",
          });
        }
        if (rawArtifact !== undefined && rawArtifact !== null && (!artifact || !isSafeRelativePath(artifact))) {
          errors.push({
            field: `${prefix}.artifact`,
            code: "INVALID_CONVERGENCE_ARTIFACT",
            message: "convergence.order.artifact musi być bezpieczną ścieżką względną.",
          });
        }
        const validMinOrderP =
          typeof minOrderP === "number" && Number.isFinite(minOrderP) && minOrderP > 0;
        if (!validMinOrderP) {
          errors.push({
            field: `${prefix}.min_order_p`,
            code: "INVALID_MIN_ORDER_P",
            message: "convergence.order.min_order_p musi być dodatnią liczbą skończoną.",
          });
        }
        if (
          rawMinR2 !== undefined &&
          !(typeof rawMinR2 === "number" && Number.isFinite(rawMinR2) && rawMinR2 > 0 && rawMinR2 <= 1)
        ) {
          errors.push({
            field: `${prefix}.min_r2`,
            code: "INVALID_MIN_R2",
            message: "convergence.order.min_r2 musi należeć do przedziału (0, 1].",
          });
        }
        if (rawRequireMonotonic !== undefined && typeof rawRequireMonotonic !== "boolean") {
          errors.push({
            field: `${prefix}.require_monotonic_tail`,
            code: "INVALID_CONVERGENCE_MONOTONIC_TAIL",
            message: "convergence.order.require_monotonic_tail musi być wartością logiczną.",
          });
        }
        for (const [key, val] of [
          ["noise_floor", noiseFloor],
          ["max_finest_error", maxFinestError],
          ["max_gci_fine", maxGciFine],
        ] as const) {
          if (
            val !== undefined &&
            val !== null &&
            !(typeof val === "number" && Number.isFinite(val) && val >= 0)
          ) {
            errors.push({
              field: `${prefix}.${key}`,
              code: "INVALID_TOLERANCE",
              message: `convergence.order.${key} musi być skończoną liczbą nieujemną.`,
            });
          }
        }

        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          metric,
          ...(artifact ? { artifact } : {}),
          min_order_p: validMinOrderP ? minOrderP : 1,
          ...(typeof rawMinR2 === "number" &&
          Number.isFinite(rawMinR2) &&
          rawMinR2 > 0 &&
          rawMinR2 <= 1
            ? { min_r2: rawMinR2 }
            : {}),
          ...(typeof rawRequireMonotonic === "boolean"
            ? { require_monotonic_tail: rawRequireMonotonic }
            : {}),
          ...(typeof noiseFloor === "number" && Number.isFinite(noiseFloor) && noiseFloor >= 0
            ? { noise_floor: noiseFloor }
            : {}),
          ...(typeof maxFinestError === "number" &&
          Number.isFinite(maxFinestError) &&
          maxFinestError >= 0
            ? { max_finest_error: maxFinestError }
            : {}),
          ...(typeof maxGciFine === "number" && Number.isFinite(maxGciFine) && maxGciFine >= 0
            ? { max_gci_fine: maxGciFine }
            : {}),
          ...(description ? { description } : {}),
        });
      } else if (kind === "spectrum.peaks") {
        const rawArtifact = rawAssertion.artifact ?? "spectrum.json";
        const artifact = typeof rawArtifact === "string" ? rawArtifact.trim() : "";
        const maxFreqErrGhz = rawAssertion.max_freq_err_ghz;
        const maxFwhmRelErr = rawAssertion.max_fwhm_rel_err;
        const maxDampingRelErr = rawAssertion.max_damping_rel_err;
        const rawExpectedPeaks = rawAssertion.expected_peaks_ghz;
        const baselineSource = rawAssertion.baseline_source;
        const baselineVariantId =
          typeof rawAssertion.baseline_variant_id === "string" &&
          rawAssertion.baseline_variant_id.trim().length > 0
            ? rawAssertion.baseline_variant_id.trim()
            : undefined;
        const dispersionRelation = rawAssertion.dispersion_relation;

        if (!artifact || !isSafeRelativePath(artifact)) {
          errors.push({
            field: `${prefix}.artifact`,
            code: "INVALID_SPECTRUM_ARTIFACT",
            message: "spectrum.peaks wymaga bezpiecznej ścieżki względnej artifact (np. 'spectrum.json').",
          });
        }
        const validMaxFreq =
          typeof maxFreqErrGhz === "number" &&
          Number.isFinite(maxFreqErrGhz) &&
          maxFreqErrGhz >= 0;
        if (!validMaxFreq) {
          errors.push({
            field: `${prefix}.max_freq_err_ghz`,
            code: "INVALID_TOLERANCE",
            message: "spectrum.peaks.max_freq_err_ghz musi być skończoną liczbą nieujemną.",
          });
        }
        if (
          maxFwhmRelErr !== undefined &&
          maxFwhmRelErr !== null &&
          !(typeof maxFwhmRelErr === "number" && Number.isFinite(maxFwhmRelErr) && maxFwhmRelErr >= 0)
        ) {
          errors.push({
            field: `${prefix}.max_fwhm_rel_err`,
            code: "INVALID_TOLERANCE",
            message: "spectrum.peaks.max_fwhm_rel_err musi być skończoną liczbą nieujemną.",
          });
        }
        if (
          maxDampingRelErr !== undefined &&
          maxDampingRelErr !== null &&
          !(
            typeof maxDampingRelErr === "number" &&
            Number.isFinite(maxDampingRelErr) &&
            maxDampingRelErr >= 0
          )
        ) {
          errors.push({
            field: `${prefix}.max_damping_rel_err`,
            code: "INVALID_TOLERANCE",
            message: "spectrum.peaks.max_damping_rel_err musi być skończoną liczbą nieujemną.",
          });
        }
        if (
          rawExpectedPeaks !== undefined &&
          rawExpectedPeaks !== null &&
          !(
            Array.isArray(rawExpectedPeaks) &&
            rawExpectedPeaks.length > 0 &&
            rawExpectedPeaks.every((v) => typeof v === "number" && Number.isFinite(v) && v >= 0)
          )
        ) {
          errors.push({
            field: `${prefix}.expected_peaks_ghz`,
            code: "INVALID_SPECTRUM_PEAKS",
            message: "expected_peaks_ghz musi być niepustą tablicą nieujemnych częstotliwości GHz.",
          });
        }
        if (
          baselineSource !== undefined &&
          baselineSource !== null &&
          !isPhysicsBaselineSource(baselineSource)
        ) {
          errors.push({
            field: `${prefix}.baseline_source`,
            code: "INVALID_SPECTRUM_BASELINE",
            message:
              "baseline_source w spectrum.peaks musi mieć wartość 'oracle_mumax3', 'baseline_variant' lub 'analytical'.",
          });
        }
        if (
          dispersionRelation !== undefined &&
          dispersionRelation !== null &&
          dispersionRelation !== "kittel" &&
          dispersionRelation !== "kalinikos_slavin"
        ) {
          errors.push({
            field: `${prefix}.dispersion_relation`,
            code: "INVALID_DISPERSION_RELATION",
            message: "dispersion_relation musi mieć wartość 'kittel' albo 'kalinikos_slavin'.",
          });
        }
        const rawApplyOnSweep = rawAssertion.apply_on_sweep;
        if (
          rawApplyOnSweep !== undefined &&
          rawApplyOnSweep !== null &&
          !isSweepApplicationScope(rawApplyOnSweep)
        ) {
          errors.push({
            field: `${prefix}.apply_on_sweep`,
            code: "INVALID_APPLY_ON_SWEEP",
            message: "apply_on_sweep musi mieć wartość 'all' albo 'finest_only'.",
          });
        }

        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          artifact,
          ...(Array.isArray(rawExpectedPeaks) && rawExpectedPeaks.length > 0
            ? { expected_peaks_ghz: [...(rawExpectedPeaks as number[])] }
            : {}),
          ...(isPhysicsBaselineSource(baselineSource) ? { baseline_source: baselineSource } : {}),
          ...(baselineVariantId ? { baseline_variant_id: baselineVariantId } : {}),
          ...(dispersionRelation === "kittel" || dispersionRelation === "kalinikos_slavin"
            ? { dispersion_relation: dispersionRelation }
            : {}),
          max_freq_err_ghz: validMaxFreq ? maxFreqErrGhz : 0,
          ...(typeof maxFwhmRelErr === "number" &&
          Number.isFinite(maxFwhmRelErr) &&
          maxFwhmRelErr >= 0
            ? { max_fwhm_rel_err: maxFwhmRelErr }
            : {}),
          ...(typeof maxDampingRelErr === "number" &&
          Number.isFinite(maxDampingRelErr) &&
          maxDampingRelErr >= 0
            ? { max_damping_rel_err: maxDampingRelErr }
            : {}),
          ...(isSweepApplicationScope(rawApplyOnSweep) ? { apply_on_sweep: rawApplyOnSweep } : {}),
          ...(description ? { description } : {}),
        });
      } else if (kind === "hysteresis.metrics") {
        const rawArtifact = rawAssertion.artifact ?? "hysteresis.json";
        const artifact = typeof rawArtifact === "string" ? rawArtifact.trim() : "";
        const baselineSource = rawAssertion.baseline_source;

        if (!artifact || !isSafeRelativePath(artifact)) {
          errors.push({
            field: `${prefix}.artifact`,
            code: "INVALID_HYSTERESIS_ARTIFACT",
            message: "hysteresis.metrics wymaga bezpiecznej ścieżki względnej artifact (np. 'hysteresis.json').",
          });
        }
        if (
          baselineSource !== undefined &&
          baselineSource !== null &&
          !isPhysicsBaselineSource(baselineSource)
        ) {
          errors.push({
            field: `${prefix}.baseline_source`,
            code: "INVALID_HYSTERESIS_BASELINE",
            message:
              "baseline_source w hysteresis.metrics musi mieć wartość 'oracle_mumax3', 'baseline_variant' lub 'analytical'.",
          });
        }

        const expectedKeys = [
          "hc_expected_t",
          "mr_expected",
          "ms_sat_expected",
          "loop_area_expected",
          "heb_expected_t",
        ] as const;
        const toleranceKeys = [
          "hc_atol_t",
          "mr_atol",
          "ms_sat_atol",
          "loop_area_rtol",
          "heb_atol_t",
          "max_branch_asymmetry",
        ] as const;

        const parsedExpected: Partial<Record<(typeof expectedKeys)[number], number>> = {};
        const parsedTol: Partial<Record<(typeof toleranceKeys)[number], number>> = {};
        let hasAnyHysteresisTol = false;

        for (const key of expectedKeys) {
          const val = rawAssertion[key];
          if (val === undefined || val === null) continue;
          if (typeof val === "number" && Number.isFinite(val)) {
            parsedExpected[key] = val;
          } else {
            errors.push({
              field: `${prefix}.${key}`,
              code: "INVALID_EXPECTED_VALUE",
              message: `hysteresis.metrics.${key} musi być skończoną liczbą.`,
            });
          }
        }
        for (const key of toleranceKeys) {
          const val = rawAssertion[key];
          if (val === undefined || val === null) continue;
          hasAnyHysteresisTol = true;
          if (typeof val === "number" && Number.isFinite(val) && val >= 0) {
            parsedTol[key] = val;
          } else {
            errors.push({
              field: `${prefix}.${key}`,
              code: "INVALID_TOLERANCE",
              message: `hysteresis.metrics.${key} musi być skończoną liczbą nieujemną.`,
            });
          }
        }
        if (!hasAnyHysteresisTol) {
          errors.push({
            field: prefix,
            code: "INVALID_TOLERANCE",
            message: "hysteresis.metrics wymaga co najmniej jednej nieujemnej tolerancji (np. hc_atol_t, mr_atol).",
          });
        }

        const rawApplyOnSweep = rawAssertion.apply_on_sweep;
        if (
          rawApplyOnSweep !== undefined &&
          rawApplyOnSweep !== null &&
          !isSweepApplicationScope(rawApplyOnSweep)
        ) {
          errors.push({
            field: `${prefix}.apply_on_sweep`,
            code: "INVALID_APPLY_ON_SWEEP",
            message: "apply_on_sweep musi mieć wartość 'all' albo 'finest_only'.",
          });
        }

        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          artifact,
          ...(isPhysicsBaselineSource(baselineSource) ? { baseline_source: baselineSource } : {}),
          ...parsedExpected,
          ...parsedTol,
          ...(isSweepApplicationScope(rawApplyOnSweep) ? { apply_on_sweep: rawApplyOnSweep } : {}),
          ...(description ? { description } : {}),
        });
      } else if (kind === "stochastic.ensemble") {
        const rawArtifact = rawAssertion.artifact ?? "ensemble_summary.json";
        const artifact = typeof rawArtifact === "string" ? rawArtifact.trim() : "";
        const confidenceLevel = rawAssertion.confidence_level;
        const maxKsStat = rawAssertion.max_ks_stat;
        const meanExpected = rawAssertion.mean_expected;
        const meanAtol = rawAssertion.mean_atol;
        const varianceExpected = rawAssertion.variance_expected;
        const varianceRtol = rawAssertion.variance_rtol;
        const minSamples = rawAssertion.min_samples;

        if (!artifact || !isSafeRelativePath(artifact)) {
          errors.push({
            field: `${prefix}.artifact`,
            code: "INVALID_STOCHASTIC_ARTIFACT",
            message:
              "stochastic.ensemble wymaga bezpiecznej ścieżki względnej artifact (np. 'ensemble_summary.json').",
          });
        }
        const validConfidence =
          typeof confidenceLevel === "number" &&
          Number.isFinite(confidenceLevel) &&
          confidenceLevel > 0 &&
          confidenceLevel < 1;
        if (!validConfidence) {
          errors.push({
            field: `${prefix}.confidence_level`,
            code: "INVALID_CONFIDENCE_LEVEL",
            message: "stochastic.ensemble.confidence_level musi należeć do przedziału (0, 1).",
          });
        }

        let hasAnyStochasticTol = false;
        for (const [key, val] of [
          ["max_ks_stat", maxKsStat],
          ["mean_atol", meanAtol],
          ["variance_rtol", varianceRtol],
        ] as const) {
          if (val === undefined || val === null) continue;
          hasAnyStochasticTol = true;
          if (!(typeof val === "number" && Number.isFinite(val) && val >= 0)) {
            errors.push({
              field: `${prefix}.${key}`,
              code: "INVALID_TOLERANCE",
              message: `stochastic.ensemble.${key} musi być skończoną liczbą nieujemną.`,
            });
          }
        }
        if (!hasAnyStochasticTol) {
          errors.push({
            field: prefix,
            code: "INVALID_TOLERANCE",
            message:
              "stochastic.ensemble wymaga co najmniej jednego progu (max_ks_stat, mean_atol lub variance_rtol).",
          });
        }
        for (const [key, val] of [
          ["mean_expected", meanExpected],
          ["variance_expected", varianceExpected],
        ] as const) {
          if (val !== undefined && val !== null && !(typeof val === "number" && Number.isFinite(val))) {
            errors.push({
              field: `${prefix}.${key}`,
              code: "INVALID_EXPECTED_VALUE",
              message: `stochastic.ensemble.${key} musi być skończoną liczbą.`,
            });
          }
        }
        if (
          minSamples !== undefined &&
          minSamples !== null &&
          !(typeof minSamples === "number" && Number.isInteger(minSamples) && minSamples >= 1)
        ) {
          errors.push({
            field: `${prefix}.min_samples`,
            code: "INVALID_MIN_SAMPLES",
            message: "stochastic.ensemble.min_samples musi być dodatnią liczbą całkowitą.",
          });
        }

        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          artifact,
          confidence_level: validConfidence ? confidenceLevel : 0.99,
          ...(typeof maxKsStat === "number" && Number.isFinite(maxKsStat) && maxKsStat >= 0
            ? { max_ks_stat: maxKsStat }
            : {}),
          ...(typeof meanExpected === "number" && Number.isFinite(meanExpected)
            ? { mean_expected: meanExpected }
            : {}),
          ...(typeof meanAtol === "number" && Number.isFinite(meanAtol) && meanAtol >= 0
            ? { mean_atol: meanAtol }
            : {}),
          ...(typeof varianceExpected === "number" && Number.isFinite(varianceExpected)
            ? { variance_expected: varianceExpected }
            : {}),
          ...(typeof varianceRtol === "number" && Number.isFinite(varianceRtol) && varianceRtol >= 0
            ? { variance_rtol: varianceRtol }
            : {}),
          ...(typeof minSamples === "number" && Number.isInteger(minSamples) && minSamples >= 1
            ? { min_samples: minSamples }
            : {}),
          ...(description ? { description } : {}),
        });
      } else if (kind === "perf.regression") {
        const msPerStepMaxRatio = rawAssertion.ms_per_step_max_ratio;
        const vramMaxRatio = rawAssertion.vram_max_ratio;
        const maxMsPerStep = rawAssertion.max_ms_per_step;
        const maxVramBytes = rawAssertion.max_vram_bytes;
        const requireSameGpuUuid = rawAssertion.require_same_gpu_uuid;

        let hasAnyPerfBound = false;
        for (const [key, val] of [
          ["ms_per_step_max_ratio", msPerStepMaxRatio],
          ["vram_max_ratio", vramMaxRatio],
          ["max_ms_per_step", maxMsPerStep],
          ["max_vram_bytes", maxVramBytes],
        ] as const) {
          if (val === undefined || val === null) continue;
          hasAnyPerfBound = true;
          if (!(typeof val === "number" && Number.isFinite(val) && val > 0)) {
            errors.push({
              field: `${prefix}.${key}`,
              code: "INVALID_TOLERANCE",
              message: `perf.regression.${key} musi być dodatnią liczbą skończoną.`,
            });
          }
        }
        if (!hasAnyPerfBound) {
          errors.push({
            field: prefix,
            code: "INVALID_TOLERANCE",
            message:
              "perf.regression wymaga co najmniej jednego limitu (np. ms_per_step_max_ratio lub vram_max_ratio).",
          });
        }
        if (requireSameGpuUuid !== undefined && typeof requireSameGpuUuid !== "boolean") {
          errors.push({
            field: `${prefix}.require_same_gpu_uuid`,
            code: "INVALID_PERF_GPU_POLICY",
            message: "perf.regression.require_same_gpu_uuid musi być wartością logiczną.",
          });
        }

        normalizedAssertions.push({
          assertion_id: assertionId,
          step_id: stepId,
          kind,
          ...(typeof msPerStepMaxRatio === "number" &&
          Number.isFinite(msPerStepMaxRatio) &&
          msPerStepMaxRatio > 0
            ? { ms_per_step_max_ratio: msPerStepMaxRatio }
            : {}),
          ...(typeof vramMaxRatio === "number" && Number.isFinite(vramMaxRatio) && vramMaxRatio > 0
            ? { vram_max_ratio: vramMaxRatio }
            : {}),
          ...(typeof maxMsPerStep === "number" && Number.isFinite(maxMsPerStep) && maxMsPerStep > 0
            ? { max_ms_per_step: maxMsPerStep }
            : {}),
          ...(typeof maxVramBytes === "number" && Number.isFinite(maxVramBytes) && maxVramBytes > 0
            ? { max_vram_bytes: maxVramBytes }
            : {}),
          ...(typeof requireSameGpuUuid === "boolean"
            ? { require_same_gpu_uuid: requireSameGpuUuid }
            : {}),
          ...(description ? { description } : {}),
        });
      } else {
        errors.push({
          field: `${prefix}.kind`,
          code: "INVALID_ASSERTION_KIND",
          message:
            "Dozwolone typy asercji: ui.visible, ui.text, ui.value, solver.completed, numeric.close, parity.close, series.close, field3d.close, convergence.order, spectrum.peaks, hysteresis.metrics, stochastic.ensemble, perf.regression.",
        });
      }
    });
  }

  // Cross-mode assertion requirements from Section 4 of the TestLab v3.2 / v4 specification.
  if (mode && normalizedAssertions.length > 0) {
    const hasUiAssertion = normalizedAssertions.some(
      (a) => a.kind === "ui.visible" || a.kind === "ui.text" || a.kind === "ui.value",
    );
    const hasSolverCompleted = normalizedAssertions.some((a) => a.kind === "solver.completed");
    const hasPhysicsAssertion = normalizedAssertions.some(
      (a) =>
        a.kind === "numeric.close" ||
        a.kind === "parity.close" ||
        a.kind === "series.close" ||
        a.kind === "field3d.close" ||
        a.kind === "convergence.order" ||
        a.kind === "spectrum.peaks" ||
        a.kind === "hysteresis.metrics" ||
        a.kind === "stochastic.ensemble" ||
        a.kind === "perf.regression",
    );

    if (mode === "ui" && uiScope === "interface_only") {
      if (!hasUiAssertion) {
        errors.push({
          field: "assertions",
          code: "UI_ASSERTION_REQUIRED",
          message: "Zakres 'interface_only' wymaga co najmniej jednej asercji UI (ui.visible, ui.text lub ui.value).",
        });
      }
      if (hasSolverCompleted || hasPhysicsAssertion) {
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
      if (isSourceSuiteAdapter ? !hasSolverCompleted && !hasPhysicsAssertion : !hasPhysicsAssertion) {
        errors.push({
          field: "assertions",
          code: "SOLVER_AND_NUMERIC_ASSERTIONS_REQUIRED",
          message: isSourceSuiteAdapter
            ? "Scenariusz repo_command / external_ci wymaga co najmniej asercji 'solver.completed'."
            : "Scenariusz 'solver_headless' wymaga co najmniej jednej asercji fizycznej / liczbowej.",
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

export const validateScenarioDraft = validateScenarioDraftInput;

export function validateScenarioManifestYaml(yamlText: string): DraftValidationResult {
  let parsedRaw: unknown;
  try {
    parsedRaw = YAML.parse(yamlText);
  } catch (err) {
    return {
      ok: false,
      errors: [
        {
          field: "scenario.yaml",
          code: "INVALID_YAML",
          message: `Błąd parsowania YAML: ${err instanceof Error ? err.message : String(err)}`,
        },
      ],
    };
  }

  if (!isPlainObject(parsedRaw)) {
    return {
      ok: false,
      errors: [
        {
          field: "scenario.yaml",
          code: "INVALID_MANIFEST_ROOT",
          message: "Manifest YAML musi być obiektem mapującym pola scenariusza.",
        },
      ],
    };
  }

  if (!isScenarioSchemaVersion(parsedRaw.schema_version)) {
    return {
      ok: false,
      errors: [
        {
          field: "schema_version",
          code: "UNSUPPORTED_SCHEMA_VERSION",
          message: "Manifest musi deklarować schema_version: 'testlab/v1' albo 'testlab/scenario-v1'.",
        },
      ],
    };
  }

  return validateScenarioDraftInput({
    schema_version: parsedRaw.schema_version,
    scenario_id: typeof parsedRaw.scenario_id === "string" ? parsedRaw.scenario_id : "",
    title: typeof parsedRaw.title === "string" ? parsedRaw.title : "",
    ...(parsedRaw.goal !== undefined ? { goal: String(parsedRaw.goal) } : {}),
    mode: parsedRaw.mode,
    ui_scope: parsedRaw.ui_scope,
    entrypoint: parsedRaw.entrypoint,
    target: typeof parsedRaw.target === "string" ? parsedRaw.target : undefined,
    profile: typeof parsedRaw.profile === "string" ? parsedRaw.profile : undefined,
    timeout_s: typeof parsedRaw.timeout_s === "number" ? parsedRaw.timeout_s : undefined,
    ...(parsedRaw.inputs !== undefined
      ? { inputs: parsedRaw.inputs as ScenarioDraftInput["inputs"] }
      : {}),
    ...(parsedRaw.steps !== undefined
      ? { steps: parsedRaw.steps as ScenarioDraftInput["steps"] }
      : {}),
    assertions: (parsedRaw.assertions as ScenarioDraftInput["assertions"]) ?? [],
  });
}

export function parseScenarioManifestYaml(yamlText: string): ScenarioManifestV1 {
  const result = validateScenarioManifestYaml(yamlText);
  if (!result.ok || !result.manifest) {
    const details = result.errors
      .map((err) => `${err.field} [${err.code}]: ${err.message}`)
      .join("; ");
    throw new Error(`Invalid scenario manifest YAML: ${details}`);
  }
  return result.manifest;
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
      (assertion.kind === "parity.close" && assertion.baseline.source === "oracle_mumax3") ||
      ((assertion.kind === "series.close" ||
        assertion.kind === "field3d.close" ||
        assertion.kind === "spectrum.peaks" ||
        assertion.kind === "hysteresis.metrics") &&
        assertion.baseline_source === "oracle_mumax3"),
  );
}
