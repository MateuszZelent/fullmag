import assert from "node:assert/strict";
import { test } from "node:test";

import {
  appendWizardOraclePreset,
  buildAssertionsFromWizardCriteria,
  buildNumericAssertionsFromMx3Expects,
  wizardCriterionIssue,
} from "../src/model/v3Helpers.ts";
import {
  appendOraclePresetRows,
  applyOracleCalibrationSelection,
  buildAssertionsFromEditable,
  defaultSelectedCalibrationFields,
  definitionAssertionCounts,
  definitionAssertionsForVersion,
  retainedDefinitionRows,
  switchEditableRowKind,
  toEditableRows,
} from "../src/model/studyDefinitionDraft.ts";

const solver = { kind: "solver.completed" as const, step_id: "s1", assertion_id: "solver_ok" };
const [imported] = buildNumericAssertionsFromMx3Expects([{
  line: 12, label: "mx", actual_expr: "m.average()[0]",
  observable_key: "mx_final", expected_value: 0.125, tolerance: 1e-5, unit: "1",
}], "s1");
const raw = { ...imported!, norm: "linf" as const, reference: { field: "reference_mx", sha256: "f".repeat(64), source: "fixture" } };

test("the variants version receives the exact definition draft, including deliberate deletion", () => {
  const criteria = [solver, raw];
  const draft = { versionId: "a@1", assertionRows: toEditableRows(criteria), assertionsDirty: true };
  assert.deepEqual(definitionAssertionsForVersion("a@1", [solver], draft), criteria);
  assert.deepEqual(definitionAssertionsForVersion("b@1", [solver], draft), [solver]);
  assert.deepEqual(definitionAssertionsForVersion("a@1", criteria, { ...draft, assertionRows: [] }), []);
  assert.deepEqual(definitionAssertionsForVersion("a@1", criteria, null), criteria);
});

test("inspector counts include completion and preview only the matching draft, even mid-edit", () => {
  const criteria = [solver, raw];
  const rows = appendOraclePresetRows(toEditableRows(criteria), "m_average", "s1", "Relax()");
  const draft = { versionId: "a@1", assertionRows: rows.map(row => ({ ...row, atol: "" })), assertionsDirty: true };
  const saved = { total: 2, completion: 1, numeric: 1, parity: 0, oracle: 0 };
  assert.deepEqual(definitionAssertionCounts("a@1", criteria, draft),
    { total: 5, completion: 1, numeric: 1, parity: 3, oracle: 3 });
  assert.deepEqual(definitionAssertionCounts("b@1", criteria, draft), saved);
  assert.deepEqual(definitionAssertionCounts("a@1", criteria, { ...draft, assertionsDirty: false }), saved);
  assert.deepEqual(definitionAssertionCounts("a@1", criteria, { ...draft, assertionRows: [] }),
    { total: 0, completion: 0, numeric: 0, parity: 0, oracle: 0 });
});

test("incomplete edits survive tab switching and block both new version paths", () => {
  const [row] = toEditableRows([imported!]);
  for (const patch of [{ expectedValue: "" }, { expectedValue: "nan" }, { atol: "" }, { rtol: "-1" }, { field: "" }]) {
    const rows = [{ ...row!, ...patch }];
    assert.throws(() => buildAssertionsFromEditable(rows), /Kryterium 1/);
    assert.throws(() => definitionAssertionsForVersion("a@1", [solver], {
      versionId: "a@1", assertionRows: rows, assertionsDirty: true,
    }), /Kryterium 1/);
  }
  const [namedReference] = toEditableRows([raw]);
  assert.throws(() => buildAssertionsFromEditable([{
    ...namedReference!, expectedValue: "", referenceSha256: "",
  }]), /Kryterium 1/);
  const pinnedOnly = { ...raw, expected_value: undefined };
  assert.deepEqual(buildAssertionsFromEditable(toEditableRows([pinnedOnly]))[0]?.reference, raw.reference);
});

test("replacing auto-imported criteria preserves manual collisions and unrelated steps", () => {
  const manual = { ...imported!, source_line: 20, description: "Independent check", assertion_id: "mx_final" };
  const elsewhere = { ...imported!, step_id: "s2", assertion_id: "second_step" };
  const rows = toEditableRows([manual, solver, elsewhere, imported!]);
  const keep = retainedDefinitionRows(rows, "s1");
  assert.deepEqual(keep.map(row => row.raw), [manual, solver, elsewhere]);
  const replaced = buildNumericAssertionsFromMx3Expects([{
    label: "mx", actual_expr: "m.average()[0]", observable_key: "mx_final",
    line: 12, expected_value: -1, tolerance: 0, unit: "1",
  }], "s1", keep.map(row => row.assertion_id));
  assert.equal(replaced[0]?.assertion_id, "mx_final_l12");
});

test("supports switching criteria between numeric.close and MuMax3 parity.close, DMI-aware presets with 1e-24 energy floor, and calibration freeze provenance", () => {
  const baseRows = toEditableRows([solver]);
  const withAvg = appendOraclePresetRows(baseRows, "m_average", "s1", "Relax()");
  assert.equal(withAvg.length, 4);
  const builtAvg = buildAssertionsFromEditable(withAvg);
  assert.equal(builtAvg[1]?.kind, "parity.close");
  if (builtAvg[1]?.kind === "parity.close") {
    assert.equal(builtAvg[1].baseline.source, "oracle_mumax3");
    assert.equal(builtAvg[1].actual.field, "mx_final");
    assert.equal(builtAvg[1].atol, 1e-3);
  }

  // Energies preset respects DMI guard (e_exch_final when Dind present) and uses atol = 1e-24 J
  const withDmiEnergies = appendOraclePresetRows(withAvg, "energies", "s1", "Dind = 3e-3\nRelax()");
  const energyFields = withDmiEnergies.slice(4).map((r) => r.field);
  assert.deepEqual(energyFields, ["e_total_final", "e_exch_final", "e_demag_final"]);
  assert.equal(withDmiEnergies[4]?.atol, "1e-24");
  assert.equal(withDmiEnergies[4]?.rtol, "0.01");

  // Default calibration selection excludes zero-valued energies and includes mx/my/mz + non-zero energies
  const selected = defaultSelectedCalibrationFields(
    {
      mx_final: 0.99,
      my_final: 0.01,
      mz_final: 0.0,
      e_total_final: -1.2e-17,
      e_demag_final: 0.0,
    },
    "Relax()",
  );
  assert.deepEqual(selected, ["mx_final", "my_final", "mz_final", "e_total_final"]);

  // Calibration freeze preserves custom user rows & custom tolerances while recording OVF provenance (never reference.sha256!)
  const customRow = toEditableRows([{
    assertion_id: "energy_ratio_R",
    step_id: "s1",
    kind: "numeric.close",
    actual: { artifact: "observables.json", field: "energy_ratio_R" },
    reference: { field: "energy_ratio_R" },
    expected_value: 0,
    atol: 1e-6,
    rtol: 0,
    unit: "1",
  }])[0]!;
  const mxCustomTol = { ...withAvg[1]!, atol: "0.005" };
  const oracleRef = {
    scenario_id: "test",
    version_id: "v1",
    script_sha256: "a".repeat(64),
    found: true,
    lab_run_id: "run_mx_99",
    attempt_id: "att_mx_99",
    status: "completed",
    verdict: "passed",
    oracle_version: "mumax 3.10",
    gpu_model: "RTX 4090",
    created_at: "2026-12-10T18:00:00Z",
    observables: { mx_final: 0.9912, e_total_final: -1.2e-17 },
    observable_artifact: { path: "observables.json", sha256: "c".repeat(64) },
    ovf_summary: {
      file: "final_m.ovf",
      sha256: "b".repeat(64),
      format: "Binary 4",
      valuedim: 3,
      grid_nodes: [8, 8, 1] as const,
      cell_size_m: [4e-9, 4e-9, 4e-9] as const,
      total_cells: 64,
      active_cells: 64,
      active_fraction: 1,
      ovf_masked_geometry: false,
      ovf_mx_final: 0.9912,
      ovf_my_final: 0,
      ovf_mz_final: 0,
      ovf_m_norm_final: 0.9912,
      ovf_grid_mx_final: 0.9912,
      ovf_grid_my_final: 0,
      ovf_grid_mz_final: 0,
      ovf_m_rms_x: 0.9912,
      ovf_m_rms_y: 0,
      ovf_m_rms_z: 0,
      ovf_m_norm_max_err: 0,
    },
    inflight_run: null,
  };
  const frozenRows = applyOracleCalibrationSelection([toEditableRows([solver])[0]!, customRow, mxCustomTol], {
    stepId: "s1",
    mode: "freeze",
    selectedFields: ["mx_final", "e_total_final"],
    oracleRef,
  });
  const frozenAssertions = buildAssertionsFromEditable(frozenRows);
  assert.equal(frozenAssertions.length, 4);
  assert.equal(frozenAssertions[1]?.assertion_id, "energy_ratio_R");
  const frozenMx = frozenAssertions[2];
  assert.equal(frozenMx?.kind, "numeric.close");
  if (frozenMx?.kind === "numeric.close") {
    assert.equal(frozenMx.expected_value, 0.9912);
    assert.equal(frozenMx.atol, 0.005); // preserved existing tolerance!
    assert.equal(frozenMx.reference.sha256, undefined);
    assert.equal(frozenMx.reference.source, "mumax3_oracle");
    assert.equal(frozenMx.reference.oracle_run_id, "run_mx_99");
    assert.equal(frozenMx.reference.oracle_artifact_path, "observables.json");
    assert.equal(frozenMx.reference.oracle_artifact_sha256, "c".repeat(64));
  }

  // Switching row kind numeric.close -> parity.close works cleanly
  const switched = switchEditableRowKind(frozenRows[2]!, "parity.close");
  const switchedBuilt = buildAssertionsFromEditable([switched])[0];
  assert.equal(switchedBuilt?.kind, "parity.close");

  // Wizard oracle preset + mixed assertions builder
  const wizRows = appendWizardOraclePreset([], "m_average", "Relax()");
  assert.equal(wizRows.length, 3);
  assert.equal(wizardCriterionIssue(wizRows[0]!), null);
  const wizBuilt = buildAssertionsFromWizardCriteria(wizRows, "s1", ["solver_ok"]);
  assert.equal(wizBuilt[0]?.kind, "parity.close");
});
