import assert from "node:assert/strict";
import { test } from "node:test";

import {
  airboxNumber,
  campaignSettings,
  classifyPlan,
  matchesStudyPreview,
  oracleOptions,
  preserveCompanions,
  pythonWizardCriteria,
  reconcileWizardCriteria,
  studyId,
  sweepIssue,
  targetLabel,
  variantEditConflict,
  workerLabel,
} from "../src/model/studyPlan.ts";
import { mx3ExpectsToWizardCriteria, parseCustomSweepPoints } from "../src/model/v3Helpers.ts";
import { buildTargetRevisionPayload, createDefaultTargetRevision } from "../src/model/v2Helpers.ts";

test("Airbox drafts never replace an empty or unfinished number with a default", () => {
  for (const raw of ["", " ", "1e", "1e-", "0x40", "NaN", "1.2.3", "1e500"]) {
    assert.ok(airboxNumber("hmax_nm", raw).issue, raw);
  }
  assert.equal(airboxNumber("hmax_nm", "1,25").value, 1.25);
  assert.equal(airboxNumber("field_atol", "9e-4").value, 0.0009);
  assert.deepEqual(airboxNumber("field_rtol", ""), { value: null, issue: null });
  assert.equal(airboxNumber("field_rtol", "0").value, 0);
  assert.ok(airboxNumber("field_atol", "0").issue);
  assert.ok(airboxNumber("growth_rate", "2.6").issue);
  assert.ok(airboxNumber("padding_factor", "0").issue);
  assert.ok(airboxNumber("max_dofs", "2.5").issue);
  assert.ok(airboxNumber("optimize_iterations", "9007199254740992").issue);
});

test("incomplete or ambiguous sweeps cannot silently collapse to one baseline or lose a point", () => {
  const check = (name: string, unit: string, text: string) =>
    sweepIssue({ name, unit, text }, parseCustomSweepPoints(text, unit));
  assert.equal(check("dt", "fs", "40, 20, 1e1"), null);
  assert.equal(check("alpha", "", "1.5; -2; 0"), null);
  assert.equal(check("dt", "fs", "40, X, 10")?.field, "values");
  assert.equal(check("dt", "fs", "20, 2e1")?.field, "values");
  assert.equal(check("dt", "s", "0")?.field, "values");
  assert.equal(check("dt", "cells", "20")?.field, "unit");
  assert.equal(check("nx", "cells", "8;16.5")?.field, "values");
  assert.equal(check("nx", "cells", "")?.field, "values");
  assert.equal(check("1 bad", "m", "1")?.field, "name");
});

const expectRow = { label: "energy", line: 12, actual_expr: "E_total", observable_key: "energy.total",
  expected_value: 5, tolerance: 0.01, unit: "J" };
test("the Python-only path keeps numeric values without a dangling MuMax3 source line or Oracle baseline", () => {
  const [row] = mx3ExpectsToWizardCriteria([expectRow]);
  const [fixed, ...extra] = pythonWizardCriteria([row, { ...row, mode: "oracle_mumax3" }]);
  assert.equal(extra.length, 0);
  assert.equal(fixed.expectedValue, row.expectedValue);
  assert.equal(fixed.sourceLine, null);
  assert.equal(fixed.sourceLabel, null);
  assert.equal(fixed.description, null);
  assert.equal(row.sourceLine, 12);
});

test("retranslation rebases only manual fields, keeps explicit criteria and tracks moved source lines", () => {
  const previous = mx3ExpectsToWizardCriteria([expectRow]);
  const incoming = mx3ExpectsToWizardCriteria([{ ...expectRow, line: 19, expected_value: 7, tolerance: 2 }]);
  const extra = { ...previous[0], id: "my-custom", sourceLine: null };
  const draft = { ...previous[0], atol: "3e-7", rtol: "1e-4", unit: "mJ", metricKey: "energy.custom" };
  const result = reconcileWizardCriteria([extra, draft], previous, incoming);
  assert.deepEqual(result.rows, [extra, {
    ...incoming[0], atol: "3e-7", rtol: "1e-4", unit: "mJ", metricKey: "energy.custom",
  }]);
  assert.equal(result.detached, 0);
  assert.deepEqual(reconcileWizardCriteria(previous, previous, incoming).rows, incoming);
  assert.deepEqual(reconcileWizardCriteria([], previous, incoming).rows, []);
  assert.deepEqual(reconcileWizardCriteria(previous, previous, []).rows, []);
});

test("ambiguous or removed observations never inherit another expression's tolerances", () => {
  const previous = mx3ExpectsToWizardCriteria([expectRow]);
  const draft = { ...previous[0], rtol: "0.001" };
  for (const expressions of [[], [{ ...expectRow, actual_expr: "E_exch" }], [expectRow, { ...expectRow, line: 28 }]]) {
    const incoming = mx3ExpectsToWizardCriteria(expressions);
    const result = reconcileWizardCriteria([draft], previous, incoming);
    assert.equal(result.detached, 1);
    assert.equal(result.rows.find(row => row.sourceLine == null)?.rtol, "0.001");
    assert.deepEqual(result.rows.filter(row => row.sourceLine != null), incoming);
  }
});

test("the queue distinguishes unavailable catalog combinations from blocked selected jobs and namespaces worker hints", () => {
  const plan = { capabilities: [{ supported: false }, { supported: true }, { supported: false }],
    blocked_simulations: 0, runnable_simulations: 4, total_simulations: 4 };
  assert.deepEqual(classifyPlan(plan), { disabled: [plan.capabilities[0], plan.capabilities[2]],
    blocked: 0, runnable: 4, total: 4 });
  assert.equal(workerLabel("env-fullmag-solver-gpu", "eos"), "Fullmag GPU · eos");
  assert.equal(workerLabel("env-mumax3-oracle", "eos"), "MuMax3 Oracle · eos");
  assert.equal(workerLabel("custom", "eos"), "custom · eos");
});

test("a fresh preview with a different runnable set requires review even with unchanged totals", () => {
  const first = { node_id: "fdm", blocked: true, effective_script: "a" };
  const last = { node_id: "fem", blocked: false, effective_script: "b" };
  const plan = { jobs: [first, last], runnable_simulations: 1, blocked_simulations: 1 };
  assert.ok(matchesStudyPreview(plan, structuredClone(plan)));
  assert.equal(matchesStudyPreview(plan, { ...plan, jobs: [{ ...first, blocked: false }, { ...last, blocked: true }] }), false);
  assert.equal(matchesStudyPreview(plan, { ...plan, jobs: [first, { ...last, effective_script: "c" }] }), false);
});

test("queue and submission use identical effective Oracle, sweep and target settings", () => {
  const settings = { requested: false, sweep: true, rerun: true };
  const oracle = oracleOptions(settings, true, true, true);
  assert.deepEqual(oracle, { include_mumax3_oracle: true, mumax3_include_sweep: true, mumax3_force_rerun: true });
  assert.deepEqual(oracleOptions(settings, false, false, true), {
    include_mumax3_oracle: false, mumax3_include_sweep: false, mumax3_force_rerun: false,
  });
  assert.equal(oracleOptions(settings, true, true, false).mumax3_include_sweep, false);
  const target = buildTargetRevisionPayload({ ...createDefaultTargetRevision(), kind: "worktree",
    checkoutId: "trial-042", nodeId: "n8" });
  assert.match(targetLabel(target), /trial-042/);
  assert.match(targetLabel(target), /n8/);
  const rendered = { study_py: "run()", reference_mx3: "Run(1)", variants: [], ...oracle,
    sweep_param_name: "dt", sweep_param_unit: "fs", sweep_points: [{ label: "20fs", value: 20 }] };
  const payload = campaignSettings(rendered, target);
  assert.equal("study_py" in payload, false);
  assert.equal(payload.target_checkout, "trial-042");
  assert.equal(payload.target_node_id, "n8");
  assert.equal(payload.target_dirty, false);
  assert.equal(payload.baseline_mode, "oracle_mumax3");
  assert.equal(payload.sweep_points, rendered.sweep_points);
});

test("manual edits to generated files cannot be overwritten by a refreshed variant plan", () => {
  const file = "variants/custom.py";
  const job = { variant_id: "custom", script_filename: file, effective_script: "generated()", blocked: false };
  const edited = { dirtyFiles: { [file]: true }, extraFiles: { [file]: "custom()" } };
  assert.equal(variantEditConflict([job], edited), job);
  assert.equal(variantEditConflict([{ ...job, effective_script: "custom()" }], edited), undefined);
  assert.equal(variantEditConflict([job], { ...edited, dirtyFiles: {} }), undefined);
});

test("the previewed study id and submitted identifier share normalization", () => {
  assert.equal(studyId("", "Próba  ŁLG 42"), "proba-llg-42");
  assert.equal(studyId("  Spec_Case  ", "ŁLG"), "spec_case");
  assert.equal(studyId("", "???"), "");
});

test("a version preserves edited and saved companions and fails closed on a missing file", async () => {
  const files = ["scenario.yaml", "scenario.py", "reference.mx3", "observables.py", "fixture.csv", "variants/old.py"];
  const edits = { "observables.py": "edited", "new.py": "new" };
  const loaded: string[] = [];
  assert.deepEqual(await preserveCompanions(files, "scenario.py", edits, async path => {
    loaded.push(path);
    return "saved";
  }), { "observables.py": "edited", "fixture.csv": "saved", "new.py": "new" });
  assert.deepEqual(loaded, ["fixture.csv"]);
  await assert.rejects(preserveCompanions(files, "scenario.py", edits, async () => {
    throw new Error("failed");
  }), /fixture.csv/);
});

test("empty edited or saved files are valid but a response missing its content is not", async () => {
  const paths = ["empty-edit", "empty-saved", "unloaded"];
  const reads: string[] = [];
  const result = await preserveCompanions(paths, "scenario.py", { "empty-edit": "", unloaded: undefined }, async path => {
    reads.push(path);
    return path === "unloaded" ? "original" : "";
  });
  assert.deepEqual(result, { "empty-edit": "", "empty-saved": "", unloaded: "original" });
  assert.deepEqual(reads, ["empty-saved", "unloaded"]);
  await assert.rejects(preserveCompanions(["bad.txt"], "scenario.py", {}, async () => undefined), /bad.txt/);
});
