import assert from "node:assert/strict";
import { test } from "node:test";

import type { OracleReferenceResponse, ParityCloseAssertion, ScenarioVersionRecord } from "@testlab/contracts";
import { buildDraftPayloadFromForm, formStateFromVersion } from "../src/model/draftFormModel.ts";
import * as draft from "../src/model/studyDefinitionDraft.ts";
import { appendWizardOraclePreset, buildAssertionsFromWizardCriteria, wizardCriterionIssue } from "../src/model/v3Helpers.ts";

const scriptSha = "a".repeat(64);
const artifact = { path: "observables.json", sha256: "b".repeat(64) };
const ref: OracleReferenceResponse = {
  scenario_id: "study", version_id: "v1", script_sha256: scriptSha, found: true,
  lab_run_id: "runA", attempt_id: "attemptA", status: "completed", verdict: "passed",
  oracle_version: null, gpu_model: null, created_at: null, ovf_summary: null,
  inflight_run: null, observables: { mx_final: 0.75, my_final: 0, e_total_final: -3e-18 },
  observable_artifact: artifact,
};
const identity = { scenarioId: "study", versionId: "v1", scriptSha256: scriptSha };
const parity: ParityCloseAssertion = {
  assertion_id: "mx", step_id: "s1", kind: "parity.close",
  actual: { artifact: "observables.json", field: "mx_final" }, baseline: { source: "baseline_variant", variant_id: "fdm_cpu", field: "mx_final" },
  norm: "linf", unit: "1", atol: 0.01, rtol: 0,
};
const calibrate = (rows: readonly draft.EditableAssertionRow[], mode: "freeze" | "parity", oracleRef = ref, selectedFields = ["mx_final"]) =>
  draft.applyOracleCalibrationSelection(rows, { stepId: "s1", mode, selectedFields, oracleRef });

test("late reference responses match only the active study, immutable version and unchanged source bytes", async () => {
  const saved = { versionId: "v1", content: "Run(1e-9)\n", sha256: scriptSha };
  const draftB = "Run(2e-9)\n";
  assert.equal(draft.savedOracleScriptSha("v1", saved.content, saved), scriptSha);
  const responseFromA = Promise.resolve(ref);
  const activeB = { ...identity, scriptSha256: draft.savedOracleScriptSha("v1", draftB, saved) };
  assert.equal(draft.oracleReferenceForSource(await responseFromA, activeB), null);
  assert.equal(draft.oracleReferenceForSource(ref, { ...identity, scenarioId: "foreign" }), null);
  assert.equal(draft.oracleReferenceForSource(ref, { ...identity, versionId: "v2" }), null);
  assert.equal(draft.oracleReferenceForSource(ref, { ...identity, scriptSha256: "c".repeat(64) }), null);
  assert.equal(draft.savedOracleScriptSha("v2", saved.content, saved), null);
  assert.equal(draft.oracleReferenceForSource(ref, identity), ref);
});

test("unsubscribing during an Oracle read ignores stale responses and observes the replacement", async () => {
  let finishA!: (res: OracleReferenceResponse) => void;
  let finishB!: (res: OracleReferenceResponse) => void;
  const seen: string[] = [];
  const readA = new Promise<OracleReferenceResponse>(resolve => { finishA = resolve; });
  const readB = new Promise<OracleReferenceResponse>(resolve => { finishB = resolve; });
  const stopA = draft.watchOracleReference(() => readA, (value) => seen.push(value.lab_run_id!), () => {});
  stopA();
  const stopB = draft.watchOracleReference(() => readB, (value) => seen.push(value.lab_run_id!), () => {});
  finishB({ ...ref, lab_run_id: "runB" });
  await readB;
  finishA(ref);
  await readA;
  stopB();
  assert.deepEqual(seen, ["runB"]);
});

test("freeze requires the exact attempt's available observables.json for magnetization and energy", () => {
  for (const bad of [null, { path: "final_m.ovf", sha256: artifact.sha256 }, { ...artifact, sha256: "bad" }]) {
    assert.throws(() => calibrate([], "freeze", { ...ref, observable_artifact: bad }), /observables\.json/);
  }
  assert.throws(() => calibrate([], "freeze", { ...ref, attempt_id: null }), /observables\.json/);
  const frozen = draft.buildAssertionsFromEditable(calibrate([], "freeze", ref, ["mx_final", "e_total_final"]));
  assert.deepEqual(frozen.map(row => row.kind === "numeric.close" && [row.expected_value, row.reference.oracle_run_id, row.reference.oracle_artifact_path, row.reference.oracle_artifact_sha256]),
    [[0.75, "runA", artifact.path, artifact.sha256], [-3e-18, "runA", artifact.path, artifact.sha256]]);
});

test("calibration changes the requested step and observable artifact without rewriting independent comparisons", () => {
  const otherStep = { ...parity, assertion_id: "s2-mx", step_id: "s2" };
  const otherFile = { ...parity, assertion_id: "another-file", actual: { ...parity.actual, artifact: "detail.json" } };
  const mapped = { ...parity, assertion_id: "mapped", baseline: { ...parity.baseline, field: "my_final" } };
  const independent = [otherStep, otherFile, mapped];
  const rows = draft.toEditableRows(independent);
  const built = draft.buildAssertionsFromEditable(calibrate(rows, "freeze"));
  assert.deepEqual(built.slice(0, 3), independent);
  assert.equal(built.length, 4);
  const preset = draft.buildAssertionsFromEditable(draft.appendOraclePresetRows(rows, "m_average", "s1"));
  assert.equal(preset.length, 6);
  assert.deepEqual(preset.slice(0, 3), independent);
});

test("an explicit Oracle selection changes an older analytical or variant baseline and drops its variant selector", () => {
  for (const source of ["baseline_variant", "analytical"] as const) {
    const original = { ...parity, baseline: { ...parity.baseline, source } };
    const [row] = draft.toEditableRows([original]);
    assert.deepEqual(draft.buildAssertionsFromEditable([row!]), [original]);
    const [changed] = draft.buildAssertionsFromEditable(calibrate([row!], "parity"));
    assert.deepEqual(changed?.kind === "parity.close" && changed.baseline, { source: "oracle_mumax3", field: "mx_final" });
    assert.equal(changed?.kind === "parity.close" && changed.norm, "linf");
  }
});

test("a static criterion without a measurement requires user input and manual edits remove Oracle provenance", () => {
  const [unmeasured] = draft.toEditableRows([parity]);
  const fixed = draft.switchEditableRowKind(unmeasured!, "numeric.close");
  assert.equal(fixed.expectedValue, "");
  assert.throws(() => draft.buildAssertionsFromEditable([fixed]), /wartość oczekiwaną/);
  const [frozen] = calibrate([], "freeze");
  const original = draft.buildAssertionsFromEditable([frozen!])[0];
  const preserved = draft.updateEditableAssertion(frozen!, { atol: "0.025" });
  assert.deepEqual(draft.buildAssertionsFromEditable([preserved])[0], { ...original, atol: 0.025 });
  const changed = draft.updateEditableAssertion(frozen!, { expectedValue: "0.1" });
  const [built] = draft.buildAssertionsFromEditable([changed]);
  assert.equal(built?.kind === "numeric.close" && built.expected_value, 0.1);
  assert.deepEqual(built?.kind === "numeric.close" && built.reference, { field: "mx_final" });
  assert.doesNotMatch(built?.description ?? "", /runA/);
});

test("switching the wizard to Python preserves the Oracle draft for review but rejects publishing it without an mx3", () => {
  const rows = appendWizardOraclePreset([], "m_average", "Relax()");
  assert.match(wizardCriterionIssue(rows[0]!, "fullmag_python") ?? "", /MuMax3/);
  assert.throws(() => buildAssertionsFromWizardCriteria(rows, "s1", [], "fullmag_python"), /MuMax3/);
  assert.equal(buildAssertionsFromWizardCriteria(rows, "s1", [], "mx3").length, 3);
});

test("editing only the title in the generic version editor preserves fixed measurements and exact parity selectors", () => {
  const [frozen] = draft.buildAssertionsFromEditable(calibrate([], "freeze"));
  const assertions = [
    { ...frozen!, norm: "abs", source_line: 12 },
    parity,
    { ...parity, assertion_id: "dynamic", baseline: { source: "oracle_mumax3", field: "mx_final" } },
  ];
  const version = {
    scenario_id: "study", goal: "compare", target: "test", profile: "fdm", timeout_s: 30,
    mode: "solver_headless", manifest: { title: "before", inputs: [], steps: [], assertions },
  } as unknown as ScenarioVersionRecord;
  const form = formStateFromVersion(version, "operator");
  assert.deepEqual(buildDraftPayloadFromForm({ ...form, title: "after" }).assertions, assertions);
});

test("energy presets use the published combined exchange when the script can relabel table columns", () => {
  for (const script of ['TableAddAs(E_demag, "energy", "J")', 'TableAddVar(q, "custom", "J")']) {
    const def = draft.appendOraclePresetRows([], "energies", "s1", script);
    const wizard = appendWizardOraclePreset([], "energies", script);
    assert.ok(def.some(row => row.field === "e_exch_final"));
    assert.ok(wizard.some(row => row.metricKey === "e_exch_final"));
    assert.ok(!def.some(row => row.field === "e_ex_final"));
  }
});

test("variant previews and launches require the Oracle only from the selected version's effective criteria", () => {
  const oracle = { ...parity, baseline: { source: "oracle_mumax3" as const, field: "mx_final" } };
  const makeDraft = (assertionRows: readonly draft.EditableAssertionRow[]) => ({ versionId: "v1", assertionsDirty: true, assertionRows });
  const unrelated = { ...draft.toEditableRows([parity])[0]!, baselineSource: undefined };
  const invalidUnrelated = { ...unrelated, atol: "" };
  assert.equal(draft.definitionRequiresOracle("v1", [], makeDraft(draft.toEditableRows([oracle]))), true);
  assert.equal(draft.definitionRequiresOracle("v1", [oracle], makeDraft([invalidUnrelated])), false);
  assert.equal(draft.definitionRequiresOracle("v2", [oracle], makeDraft([unrelated])), true);
  assert.equal(draft.definitionRequiresOracle("v2", [], makeDraft(draft.toEditableRows([oracle]))), false);
});
