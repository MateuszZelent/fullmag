import type {
  AssertionKind,
  NumericCloseAssertion,
  ParityCloseAssertion,
  EnvironmentRecord,
  ManifestSweep,
  ScenarioAssertion,
  ScenarioDraftInput,
  ScenarioInputRef,
  ScenarioMode,
  ScenarioRecord,
  ScenarioStep,
  ScenarioVersionRecord,
  UiScope,
} from "@testlab/contracts";

/** One instance per save/launch action; a failed network round-trip may have committed on the Hub. */
export function createSubmissionKey() {
  let payload: string | undefined;
  let key = "";
  return (input: object) => {
    const next = JSON.stringify(input);
    if (payload !== next) {
      payload = next;
      const bytes = globalThis.crypto.getRandomValues(new Uint8Array(16));
      key = `study-${Array.from(bytes, byte => byte.toString(16).padStart(2, "0")).join("")}`;
    }
    return key;
  };
}

export interface DraftAssertionFormRow {
  assertion_id: string;
  step_id: string;
  kind: AssertionKind;
  locatorType: "test_id" | "role";
  locatorValue: string;
  locatorName: string;
  expectedText: string;
  expectedValueType: "string" | "number";
  expectedBool: boolean;
  expectedProfile: string;
  actualArtifact: string;
  actualField: string;
  referenceField: string;
  referenceSource: string;
  referenceSha256: string;
  originalComparison?: NumericCloseAssertion | ParityCloseAssertion;
  originalAssertion?: ScenarioAssertion;
  unit: string;
  atol: string;
  rtol: string;
  description: string;
}

export interface DraftFormState {
  scenario_id: string;
  title: string;
  goal: string;
  author: string;
  mode: ScenarioMode;
  ui_scope: UiScope;
  target: string;
  profile: string;
  timeout_s: string;
  inputs: ScenarioInputRef[];
  steps: ScenarioStep[];
  assertions: DraftAssertionFormRow[];
  /** Base version from which this draft was branched (for package inheritance & diff provenance). */
  baseVersionId?: string | null;
  /** Undefined opts a new UI scenario into the live Playwright template. */
  entrypointSource?: string;
  packageFiles?: Readonly<Record<string, string>>;
  versionMetadata?: Partial<
    Pick<
      ScenarioVersionRecord,
      | "test_level"
      | "purposes"
      | "product_area"
      | "evidence_tier"
      | "execution_adapter"
      | "requested_lane"
      | "repo_suite_key"
      | "watch_paths"
      | "source_kind"
      | "study_family"
      | "default_variants"
      | "fidelity_diagnostics"
      | "webgl_profile"
      | "ui_seed"
      | "ui_stages"
      | "ui_guardian_policy"
    >
  > & { readonly default_sweep?: ManifestSweep };
}

export function createDefaultAssertionRow(
  kind: AssertionKind,
  index: number,
  stepId = "s1",
): DraftAssertionFormRow {
  return {
    assertion_id: `a${index}`,
    step_id: stepId,
    kind,
    locatorType: "test_id",
    locatorValue: "observed-result",
    locatorName: "",
    expectedText: "gotowy",
    expectedValueType: "string",
    expectedBool: true,
    expectedProfile: "",
    actualArtifact: "result_summary.json",
    actualField: "scalar_value",
    referenceField: "scalar_value",
    referenceSource: kind === "parity.close" ? "oracle_mumax3" : "neutral-reference-v1",
    referenceSha256: "",
    unit: "1",
    atol: "1e-6",
    rtol: "1e-4",
    description: "",
  };
}

export function createNeutralDraftState(
  mode: ScenarioMode,
  uiScope: UiScope = "interface_only",
): DraftFormState {
  if (mode === "solver_headless") {
    return {
      scenario_id: "solver-neutral-check",
      title: "Kontrola bazowa solvera bez UI",
      goal: "Zweryfikować uruchomienie neutralnego skryptu obliczeniowego przez adapter oraz porównanie wyniku liczbowego ze wzorcem.",
      author: "operator",
      mode: "solver_headless",
      ui_scope: "interface_only",
      target: "solver-runtime-cpu",
      profile: "solver-cpu-default",
      timeout_s: "3600",
      inputs: [],
      steps: [
        {
          step_id: "s1",
          action: "Przekaż neutralny skrypt scenario.py do adaptera i zapisz podsumowanie obliczeń.",
        },
      ],
      assertions: [
        createDefaultAssertionRow("solver.completed", 1, "s1"),
        createDefaultAssertionRow("numeric.close", 2, "s1"),
      ],
    };
  }

  if (uiScope === "interface_and_solver") {
    return {
      scenario_id: "ui-solver-e2e-check",
      title: "Ścieżka UI uruchamiająca solver",
      goal: "Potwierdzić akcję użytkownika w interfejsie oraz powiązanie jej z zakończonym wykonaniem solvera.",
      author: "operator",
      mode: "ui",
      ui_scope: "interface_and_solver",
      target: "application-ui",
      profile: "chromium-headless",
      timeout_s: "1800",
      inputs: [],
      steps: [
        {
          step_id: "s1",
          action: "Otwórz widok główny aplikacji i zainicjuj zadanie obliczeniowe z poziomu UI.",
        },
      ],
      assertions: [
        createDefaultAssertionRow("ui.visible", 1, "s1"),
        createDefaultAssertionRow("solver.completed", 2, "s1"),
      ],
    };
  }

  return {
    scenario_id: "ui-interface-check",
    title: "Kontrola widoku interfejsu użytkownika",
    goal: "Zweryfikować poprawność interakcji i widoczności elementów interfejsu w izolowanej sesji Playwright.",
    author: "operator",
    mode: "ui",
    ui_scope: "interface_only",
    target: "application-ui",
    profile: "chromium-headless",
    timeout_s: "300",
    inputs: [],
    steps: [
      {
        step_id: "s1",
        action: "Otwórz główny ekran aplikacji, wykonaj akcję testową i potwierdź wynik w DOM.",
      },
    ],
    assertions: [createDefaultAssertionRow("ui.visible", 1, "s1")],
  };
}

export async function loadDraftFromVersion(
  version: ScenarioVersionRecord,
  author: string,
  readVersionFile: (versionId: string, path: string) => Promise<{ readonly content: string }>,
  listVersionFiles?: (versionId: string) => Promise<readonly string[]>,
): Promise<DraftFormState> {
  const listedPaths = listVersionFiles
    ? await listVersionFiles(version.version_id)
    : version.package_files;
  const paths = listedPaths.filter((path) => path !== "scenario.yaml");
  const entries: [string, string][] = [];
  // Keep the entire version atomic, but limit concurrent fixture downloads.
  for (let i = 0; i < paths.length; i += 4) {
    const batch = await Promise.all(paths.slice(i, i + 4).map(async (path): Promise<[string, string]> => {
      const { content } = await readVersionFile(version.version_id, path);
      if (typeof content !== "string") throw new Error(`Nie udało się odczytać pliku ${path}.`);
      return [path, content];
    }));
    entries.push(...batch);
  }
  const { [version.entrypoint]: entrypointSource = "", ...packageFiles } = Object.fromEntries(entries);
  return { ...formStateFromVersion(version, author), entrypointSource, packageFiles };
}

export function formStateFromVersion(
  version: ScenarioVersionRecord,
  author?: string,
  packageFiles?: Readonly<Record<string, string>>,
): DraftFormState;
export function formStateFromVersion(
  scenario: Partial<ScenarioRecord> & Pick<ScenarioRecord, "scenario_id">,
  version: ScenarioVersionRecord,
  packageFiles?: Readonly<Record<string, string>>,
): DraftFormState;
export function formStateFromVersion(
  versionOrScenario: ScenarioVersionRecord | (Partial<ScenarioRecord> & Pick<ScenarioRecord, "scenario_id">),
  authorOrVersion?: string | ScenarioVersionRecord,
  maybePackageFiles?: Readonly<Record<string, string>>,
): DraftFormState {
  const hasScenarioFirst =
    typeof authorOrVersion === "object" && authorOrVersion !== null && "manifest" in authorOrVersion;
  const scenarioFallback = hasScenarioFirst
    ? (versionOrScenario as Partial<ScenarioRecord>)
    : undefined;
  const version = hasScenarioFirst
    ? (authorOrVersion as ScenarioVersionRecord)
    : (versionOrScenario as ScenarioVersionRecord);
  const author =
    typeof authorOrVersion === "string"
      ? authorOrVersion
      : (scenarioFallback?.author ?? version.created_by ?? "operator");

  const manifestAssertions = version.manifest?.assertions ?? [];
  const assertions: DraftAssertionFormRow[] = manifestAssertions.map((a, idx) => {
    const base = createDefaultAssertionRow(a.kind, idx + 1, a.step_id ?? "");
    base.assertion_id = a.assertion_id;
    base.description = a.description ?? "";
    base.originalAssertion = a;

    if (a.kind === "ui.visible") {
      base.expectedBool = a.expected;
      if ("test_id" in a.locator) {
        base.locatorType = "test_id";
        base.locatorValue = a.locator.test_id;
      } else {
        base.locatorType = "role";
        base.locatorValue = a.locator.role;
        base.locatorName = a.locator.name ?? "";
      }
    } else if (a.kind === "ui.text") {
      base.expectedText = a.expected;
      if ("test_id" in a.locator) {
        base.locatorType = "test_id";
        base.locatorValue = a.locator.test_id;
      } else {
        base.locatorType = "role";
        base.locatorValue = a.locator.role;
        base.locatorName = a.locator.name ?? "";
      }
    } else if (a.kind === "ui.value") {
      base.expectedValueType = typeof a.expected === "number" ? "number" : "string";
      base.expectedText = String(a.expected);
      if ("test_id" in a.locator) {
        base.locatorType = "test_id";
        base.locatorValue = a.locator.test_id;
      } else {
        base.locatorType = "role";
        base.locatorValue = a.locator.role;
        base.locatorName = a.locator.name ?? "";
      }
    } else if (a.kind === "solver.completed") {
      // Preserve absence of optional expected_profile instead of injecting version.profile.
      base.expectedProfile = a.expected_profile ?? "";
    } else if (a.kind === "numeric.close") {
      base.originalComparison = a;
      base.actualArtifact = a.actual.artifact;
      base.actualField = a.actual.field;
      base.referenceField = a.reference.field;
      base.referenceSource = a.reference.source ?? "";
      base.referenceSha256 = a.reference.sha256 ?? "";
      base.unit = a.unit;
      base.atol = String(a.atol);
      base.rtol = String(a.rtol);
    } else if (a.kind === "parity.close") {
      base.originalComparison = a;
      base.actualArtifact = a.actual.artifact;
      base.actualField = a.actual.field;
      base.referenceField = a.baseline.field;
      base.referenceSource = a.baseline.variant_id ?? a.baseline.source;
      base.unit = a.unit;
      base.atol = String(a.atol);
      base.rtol = String(a.rtol);
    }
    return base;
  });

  const resolvedScenarioId =
    version.scenario_id ?? version.manifest?.scenario_id ?? scenarioFallback?.scenario_id ?? "";
  const resolvedMode: ScenarioMode =
    version.mode ?? version.manifest?.mode ?? scenarioFallback?.mode ?? "solver_headless";
  const resolvedUiScope: UiScope =
    version.ui_scope ?? version.manifest?.ui_scope ?? scenarioFallback?.ui_scope ?? "interface_only";
  const resolvedTitle =
    version.manifest?.title ?? scenarioFallback?.title ?? resolvedScenarioId;
  const resolvedGoal =
    version.goal ?? version.manifest?.goal ?? scenarioFallback?.goal ?? resolvedTitle;
  const resolvedTarget =
    version.target ??
    version.manifest?.target ??
    (resolvedMode === "ui" ? "application-ui" : "solver-runtime-cpu");
  const resolvedProfile =
    version.profile ??
    version.manifest?.profile ??
    (resolvedMode === "ui" ? "chromium-headless" : "solver-cpu-default");
  const resolvedTimeout = String(
    version.timeout_s ??
      version.manifest?.timeout_s ??
      (resolvedMode === "ui"
        ? resolvedUiScope === "interface_and_solver"
          ? 1800
          : 300
        : 3600),
  );
  const entrypointName =
    version.entrypoint ??
    version.manifest?.entrypoint ??
    (resolvedMode === "ui" ? "scenario.spec.ts" : "scenario.py");

  let preservedPackageFiles: Record<string, string> | undefined;
  let entrypointSource = "";
  if (maybePackageFiles && typeof maybePackageFiles === "object") {
    preservedPackageFiles = {};
    for (const [relPath, content] of Object.entries(maybePackageFiles)) {
      if (relPath === "scenario.yaml" || typeof content !== "string") continue;
      preservedPackageFiles[relPath] = content;
    }
    if (Object.hasOwn(maybePackageFiles, entrypointName)) {
      entrypointSource = maybePackageFiles[entrypointName] ?? "";
    }
  }

  const webglProfile = version.webgl_profile ?? version.manifest?.webgl_profile;
  const uiSeed = version.ui_seed ?? version.manifest?.ui_seed;
  const uiStages = version.ui_stages ?? version.manifest?.ui_stages;
  const uiGuardianPolicy = version.ui_guardian_policy ?? version.manifest?.ui_guardian_policy;

  const versionMetadata: DraftFormState["versionMetadata"] = {
    ...(version.test_level !== undefined ? { test_level: version.test_level } : {}),
    ...(version.purposes !== undefined ? { purposes: version.purposes } : {}),
    ...(version.product_area !== undefined ? { product_area: version.product_area } : {}),
    ...(version.evidence_tier !== undefined ? { evidence_tier: version.evidence_tier } : {}),
    ...(version.execution_adapter !== undefined ? { execution_adapter: version.execution_adapter } : {}),
    ...(version.requested_lane !== undefined ? { requested_lane: version.requested_lane } : {}),
    ...(version.repo_suite_key !== undefined ? { repo_suite_key: version.repo_suite_key } : {}),
    ...(version.watch_paths !== undefined ? { watch_paths: version.watch_paths } : {}),
    ...(version.source_kind !== undefined ? { source_kind: version.source_kind } : {}),
    ...(version.study_family !== undefined ? { study_family: version.study_family } : {}),
    ...(version.default_variants !== undefined ? { default_variants: version.default_variants } : {}),
    ...(version.fidelity_diagnostics !== undefined
      ? { fidelity_diagnostics: version.fidelity_diagnostics }
      : {}),
    ...(version.manifest?.default_sweep ? { default_sweep: version.manifest.default_sweep } : {}),
    ...(webglProfile != null ? { webgl_profile: webglProfile } : {}),
    ...(uiSeed != null ? { ui_seed: uiSeed } : {}),
    ...(uiStages != null ? { ui_stages: uiStages } : {}),
    ...(uiGuardianPolicy != null ? { ui_guardian_policy: uiGuardianPolicy } : {}),
  };

  return {
    scenario_id: resolvedScenarioId,
    title: resolvedTitle,
    goal: resolvedGoal,
    author,
    mode: resolvedMode,
    ui_scope: resolvedUiScope,
    target: resolvedTarget,
    profile: resolvedProfile,
    timeout_s: resolvedTimeout,
    inputs: (version.manifest?.inputs ?? []).map((inp) => ({ ...inp })),
    steps: (version.manifest?.steps ?? []).map((s) => ({ ...s })),
    assertions,
    baseVersionId: version.version_id ?? null,
    // A missing file in a legacy version is not a request for the demo script.
    entrypointSource,
    ...(preservedPackageFiles ? { packageFiles: preservedPackageFiles } : {}),
    versionMetadata,
  };
}

export function draftEntrypointSource(state: DraftFormState): string {
  if (state.entrypointSource !== undefined) return state.entrypointSource;
  if (state.mode === "solver_headless") {
    // Same neutral smoke test contract as authoring/templates/solver_headless.
    return `import json
import os
from pathlib import Path

output = Path(os.environ.get("TESTLAB_OUTPUT_DIR", "output"))
output.mkdir(parents=True, exist_ok=True)
summary = {"schema": "testlab.neutral-result.v1", "scalar_value": 1.0, "unit": "1"}
(output / "result_summary.json").write_text(json.dumps(summary) + "\\n", encoding="utf-8")
`;
  }
  const action = state.ui_scope === "interface_and_solver" ? "run-solver-action" : "action-under-test";
  const lines = [
    'import { test } from "@testlab/playwright";',
    "",
    `test(${JSON.stringify(state.scenario_id.trim())}, async ({ page, lab }) => {`,
  ];
  state.steps.forEach((step, index) => {
    const id = step.step_id.trim();
    lines.push(`  await test.step(${JSON.stringify(id)}, async () => {`);
    if (index === 0) {
      lines.push('    await page.goto("/");');
      if (state.target.trim() === "application-ui") {
        lines.push(`    await page.getByTestId("${action}").click();`);
      }
    }
    for (const row of state.assertions) {
      if (row.step_id.trim() === id) {
        lines.push(`    await lab.check(${JSON.stringify(row.assertion_id.trim())});`);
      }
    }
    lines.push("  });");
  });
  return [...lines, "});", ""].join("\n");
}

export function buildDraftPayloadFromForm(state: DraftFormState): ScenarioDraftInput {
  // Let the contract report a missing value instead of converting an empty field to zero.
  const tolerance = (value: string) => value.trim() ? Number(value) : Number.NaN;
  const assertions: ScenarioAssertion[] = state.assertions.map((row) => {
    const desc = row.description.trim() ? { description: row.description.trim() } : {};
    const locator =
      row.locatorType === "test_id"
        ? { test_id: row.locatorValue.trim() }
        : row.locatorName.trim()
          ? { role: row.locatorValue.trim(), name: row.locatorName.trim() }
          : { role: row.locatorValue.trim() };

    const original = row.originalComparison?.kind === row.kind ? row.originalComparison : undefined;
    const comparisonMetadata = {
      ...(original?.norm ? { norm: original.norm } : {}),
      ...(original?.tolerance_profile ? { tolerance_profile: original.tolerance_profile } : {}),
      ...(original?.apply_on_sweep ? { apply_on_sweep: original.apply_on_sweep } : {}),
      ...(original?.discretization_limits
        ? { discretization_limits: original.discretization_limits }
        : {}),
      ...(original?.source_line != null ? { source_line: original.source_line } : {}),
    };
    switch (row.kind) {
      case "ui.visible":
        return {
          assertion_id: row.assertion_id.trim(),
          step_id: row.step_id.trim(),
          kind: "ui.visible",
          locator,
          expected: row.expectedBool,
          ...desc,
        };
      case "ui.text":
        return {
          assertion_id: row.assertion_id.trim(),
          step_id: row.step_id.trim(),
          kind: "ui.text",
          locator,
          expected: row.expectedText,
          ...desc,
        };
      case "ui.value": {
        const parsedNum = Number(row.expectedText);
        const expectedValue =
          row.expectedValueType === "number" &&
          row.expectedText.trim() !== "" &&
          Number.isFinite(parsedNum)
            ? parsedNum
            : row.expectedText;
        return {
          assertion_id: row.assertion_id.trim(),
          step_id: row.step_id.trim(),
          kind: "ui.value",
          locator,
          expected: expectedValue,
          ...desc,
        };
      }
      case "solver.completed":
        return {
          assertion_id: row.assertion_id.trim(),
          step_id: row.step_id.trim(),
          kind: "solver.completed",
          ...(row.expectedProfile.trim() ? { expected_profile: row.expectedProfile.trim() } : {}),
          ...desc,
        };
      case "numeric.close": {
        const numeric = original?.kind === "numeric.close" ? original : undefined;
        const pinned = numeric && numeric.reference.field === row.referenceField.trim() &&
          (numeric.reference.source ?? "") === row.referenceSource.trim() &&
          (numeric.reference.sha256 ?? "") === row.referenceSha256.trim()
          ? numeric.reference : undefined;
        return {
          ...comparisonMetadata,
          ...(numeric?.expected_value !== undefined
            ? {
                expected_value: Array.isArray(numeric.expected_value)
                  ? [...numeric.expected_value]
                  : numeric.expected_value,
              }
            : {}),
          assertion_id: row.assertion_id.trim(),
          step_id: row.step_id.trim(),
          kind: "numeric.close",
          actual: {
            artifact: row.actualArtifact.trim(),
            field: row.actualField.trim(),
          },
          reference: {
            ...(pinned?.oracle_run_id ? { oracle_run_id: pinned.oracle_run_id } : {}),
            ...(pinned?.oracle_artifact_path ? { oracle_artifact_path: pinned.oracle_artifact_path } : {}),
            ...(pinned?.oracle_artifact_sha256 ? { oracle_artifact_sha256: pinned.oracle_artifact_sha256 } : {}),
            ...(row.referenceSha256.trim() ? { sha256: row.referenceSha256.trim() } : {}),
            field: row.referenceField.trim(),
            ...(row.referenceSource.trim() ? { source: row.referenceSource.trim() } : {}),
          },
          unit: row.unit.trim(),
          atol: tolerance(row.atol),
          rtol: tolerance(row.rtol),
          ...desc,
        };
      }
      case "parity.close": {
        const previous = original?.kind === "parity.close" ? original.baseline : undefined;
        const selector = row.referenceSource.trim();
        const field = row.referenceField.trim() || row.actualField.trim();
        const sameSelector = previous && selector === (previous.variant_id ?? previous.source);
        const baseline: ParityCloseAssertion["baseline"] = sameSelector
          ? { ...previous, field }
          : selector === "analytical" || selector === "oracle_mumax3" || selector === "baseline_variant"
            ? { source: selector, field }
            : selector
              ? { source: "baseline_variant", variant_id: selector, field }
              : { source: "oracle_mumax3", field };
        return {
          ...comparisonMetadata,
          assertion_id: row.assertion_id.trim(),
          step_id: row.step_id.trim(),
          kind: "parity.close",
          actual: {
            artifact: row.actualArtifact.trim(),
            field: row.actualField.trim(),
          },
          baseline,
          unit: row.unit.trim(),
          atol: tolerance(row.atol),
          rtol: tolerance(row.rtol),
          ...desc,
        };
      }
      default: {
        if (row.originalAssertion && row.originalAssertion.kind === row.kind) {
          const trimmedStep = row.step_id.trim();
          const { step_id: _origStep, description: _origDesc, ...restOriginal } =
            row.originalAssertion;
          return {
            ...restOriginal,
            assertion_id: row.assertion_id.trim(),
            ...(trimmedStep ? { step_id: trimmedStep } : {}),
            ...desc,
          } as ScenarioAssertion;
        }
        return {
          assertion_id: row.assertion_id.trim(),
          step_id: row.step_id.trim(),
          kind: "solver.completed",
          ...desc,
        };
      }
    }
  });

  const entrypoint = draftEntrypointSource(state);
  const entrypointFilename = state.mode === "ui" ? "scenario.spec.ts" : "scenario.py";
  const packageFiles = state.packageFiles
    ? {
        ...state.packageFiles,
        ...(entrypoint && Object.hasOwn(state.packageFiles, entrypointFilename)
          ? { [entrypointFilename]: entrypoint }
          : {}),
      }
    : undefined;

  return {
    ...state.versionMetadata,
    ...(state.baseVersionId ? { base_version_id: state.baseVersionId } : {}),
    ...(entrypoint ? { entrypoint_source: entrypoint } : {}),
    ...(packageFiles ? { package_files: packageFiles } : {}),
    scenario_id: state.scenario_id.trim(),
    title: state.title.trim(),
    goal: state.goal.trim(),
    author: state.author.trim() || "operator",
    mode: state.mode,
    // Omit ui_scope completely for solver_headless as mandated by testlab/v1.
    ...(state.mode === "ui" ? { ui_scope: state.ui_scope } : {}),
    target: state.target.trim(),
    profile: state.profile.trim(),
    timeout_s: Number.parseInt(state.timeout_s, 10),
    ...(state.inputs.length > 0 ? { inputs: state.inputs.map((inp) => ({ ...inp })) } : {}),
    steps: state.steps.map((s) => ({
      step_id: s.step_id.trim(),
      action: s.action.trim(),
    })),
    assertions,
  };
}

export function updateDraftStep(
  state: DraftFormState,
  stepIndex: number,
  patch: { step_id?: string; action?: string },
): DraftFormState {
  const previousStep = state.steps[stepIndex];
  if (!previousStep) return state;

  const nextSteps = state.steps.map((step, i) =>
    i === stepIndex ? { ...step, ...patch } : step,
  );

  if (patch.step_id === undefined || patch.step_id === previousStep.step_id) {
    return { ...state, steps: nextSteps };
  }

  const prevId = previousStep.step_id;
  const nextId = patch.step_id;
  const prevTrimmed = prevId.trim();
  const otherStepHasPrevId = nextSteps.some(
    (step, i) =>
      i !== stepIndex &&
      (step.step_id === prevId ||
        (prevTrimmed !== "" && step.step_id.trim() === prevTrimmed)),
  );
  if (otherStepHasPrevId) {
    return { ...state, steps: nextSteps };
  }

  const nextAssertions = state.assertions.map((row) =>
    row.step_id === prevId ||
    (prevTrimmed !== "" && row.step_id.trim() === prevTrimmed)
      ? { ...row, step_id: nextId }
      : row,
  );

  return {
    ...state,
    steps: nextSteps,
    assertions: nextAssertions,
  };
}

export function removeDraftStep(
  state: DraftFormState,
  stepIndex: number,
): DraftFormState {
  if (state.steps.length <= 1 || stepIndex < 0 || stepIndex >= state.steps.length) {
    return state;
  }

  const nextSteps = state.steps.filter((_, i) => i !== stepIndex);
  const fallbackStepId = nextSteps[0]?.step_id ?? "s1";
  const remainingExact = new Set(nextSteps.map((step) => step.step_id));
  const remainingTrimmed = new Set(
    nextSteps.map((step) => step.step_id.trim()).filter((id) => id !== ""),
  );

  const nextAssertions = state.assertions.map((row) => {
    const trimmed = row.step_id.trim();
    if (trimmed === "" && row.originalAssertion && row.originalAssertion.step_id === undefined) {
      return row;
    }
    const stillValid =
      remainingExact.has(row.step_id) ||
      (trimmed !== "" && remainingTrimmed.has(trimmed));
    return stillValid ? row : { ...row, step_id: fallbackStepId };
  });

  return {
    ...state,
    steps: nextSteps,
    assertions: nextAssertions,
  };
}

export function upsertScenarioRecord(
  scenarios: readonly ScenarioRecord[],
  saved: ScenarioRecord,
): ScenarioRecord[] {
  return [saved, ...scenarios.filter((item) => item.scenario_id !== saved.scenario_id)];
}

export function profileNeedsGpu(profile: string | null | undefined): boolean {
  const lower = (profile ?? "").trim().toLowerCase();
  return lower.includes("gpu") || lower.includes("cuda");
}

export function isEnvironmentCompatible(
  env: EnvironmentRecord,
  mode: ScenarioMode,
  requestedProfile?: string | null,
): boolean {
  if (!env.supported_modes.includes(mode)) return false;
  if (profileNeedsGpu(requestedProfile)) {
    return env.hardware_profile.gpu_available === true && env.capabilities.includes("gpu");
  }
  return true;
}

export function resolveCompatibleEnvironment(
  environments: readonly EnvironmentRecord[],
  mode: ScenarioMode,
  requestedProfile: string | null | undefined,
  preferredEnvId: string,
  targetKey?: string | null,
): EnvironmentRecord | null {
  const compatible = environments.filter((env) =>
    isEnvironmentCompatible(env, mode, requestedProfile),
  );
  if (compatible.length === 0) return null;

  // If the scenario declares a target_key owned by a specific registered environment
  // (e.g. `fullmag-control-room` -> `env-fullmag-ui`), never route it to an unrelated target.
  const exactTargetPool = targetKey
    ? compatible.filter((env) => env.target_key === targetKey)
    : [];
  const pool = exactTargetPool.length > 0 ? exactTargetPool : compatible;

  if (preferredEnvId) {
    const preferred = pool.find((env) => env.environment_id === preferredEnvId);
    if (preferred) return preferred;
  }
  return (
    pool.find(
      (env) =>
        env.status === "online" &&
        ((targetKey && env.target_key === targetKey) ||
          (requestedProfile && env.default_profile === requestedProfile)),
    ) ??
    pool.find((env) => env.status === "online") ??
    pool[0] ??
    null
  );
}

export function resolvePreferredEnvironmentId(
  environments: readonly EnvironmentRecord[],
  mode: ScenarioMode,
  currentEnvId: string,
  requestedProfile?: string | null,
): string {
  const matched = resolveCompatibleEnvironment(
    environments,
    mode,
    requestedProfile,
    currentEnvId,
  );
  return matched?.environment_id ?? "";
}

export function allowedAssertionKindsForMode(
  mode: ScenarioMode,
  uiScope: UiScope,
): readonly AssertionKind[] {
  if (mode === "solver_headless") {
    return ["solver.completed", "numeric.close", "parity.close"];
  }
  if (uiScope === "interface_and_solver") {
    return ["ui.visible", "ui.text", "ui.value", "solver.completed", "numeric.close", "parity.close"];
  }
  return ["ui.visible", "ui.text", "ui.value"];
}
