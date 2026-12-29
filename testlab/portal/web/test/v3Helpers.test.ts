import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";

import type { CampaignDagEdgeRecord, CampaignDagNodeRecord, ScenarioRecord } from "@testlab/contracts";

import {
  autoAirboxIssue,
  usesFemAirbox,
  readWizardPreset,
  buildAssertionsFromWizardCriteria,
  buildNumericAssertionsFromMx3Expects,
  buildNumericAssertionsFromWizardCriteria,
  computeDagLayout,
  createDefaultStudyVariants,
  createFemPreviewRequest,
  DEFAULT_STUDY_AIRBOX,
  initialStudyAirbox,
  presentFemPreview,
  watchFemPreview,
  type FemPreviewResult,
  formatBytes,
  formatDurationMs,
  formatScientific,
  getWizardSteps,
  groupScenariosByFamily,
  mergeStudyVariantsWithDefaults,
  mx3ExpectsToWizardCriteria,
  parseCustomSweepPoints,
  resolveComparePairSelection,
  resolveWizardSourceSwitch,
  sampleTrajectoryAtX,
} from "../src/model/v3Helpers.ts";

describe("v3Helpers", () => {
  it("builds dynamic 4-step wizard for MuMax3 (.mx3) and 3-step wizard for Fullmag Python", () => {
    const mx3Steps = getWizardSteps("mx3");
    assert.equal(mx3Steps.length, 4);
    assert.equal(mx3Steps[1]!.id, "translate");

    const pySteps = getWizardSteps("fullmag_python");
    assert.equal(pySteps.length, 3);
    assert.ok(!pySteps.some((s) => s.id === "translate"));
  });

  it("groups physical studies by study_family while separating repo/CI suites cleanly", () => {
    const mk = (overrides: Partial<ScenarioRecord>): ScenarioRecord => ({
      scenario_id: "s1",
      title: "S1",
      goal: "g",
      author: "op",
      mode: "solver_headless",
      ui_scope: null,
      status: "active",
      active_version_id: "s1@v1",
      latest_version_id: "s1@v1",
      latest_version_number: 1,
      layout: {
        directory: "d",
        manifest_path: "d/scenario.yaml",
        entrypoint_path: "d/scenario.py",
        entrypoint_filename: "scenario.py",
        fixtures_dir: "d/fixtures",
        runner_service: "runner-solver",
      },
      test_level: "physics_validation",
      purposes: ["regression"],
      product_area: "fdm",
      evidence_tier: "runtime_solver",
      execution_adapter: "fullmag_solver",
      requested_lane: "fdm_cpu",
      repo_suite_key: null,
      watch_paths: [],
      catalog_managed: false,
      created_at: "2026-12-08T00:00:00Z",
      updated_at: "2026-12-08T00:00:00Z",
      ...overrides,
    });

    const groups = groupScenariosByFamily([
      mk({ scenario_id: "ci-1", execution_adapter: "repo_command", test_level: "unit" }),
      mk({ scenario_id: "anis-1", study_family: "anisotropy_energy" }),
      mk({ scenario_id: "ex-1", study_family: "exchange_convergence" }),
    ]);

    assert.equal(groups[0]!.familyKey, "anisotropy_energy");
    assert.equal(groups[1]!.familyKey, "exchange_convergence");
    assert.equal(groups[2]!.familyKey, "repo_unit_ci");
  });

  it("computes non-overlapping DAG coordinates placing MuMax3 Oracle branch at the top", () => {
    const mkNode = (
      id: string,
      kind: CampaignDagNodeRecord["kind"],
      branch: string,
    ): CampaignDagNodeRecord => ({
      node_id: id,
      kind,
      branch_id: branch,
      branch_label: branch,
      title: id,
      subtitle: "",
      lab_run_id: null,
      attempt_id: null,
      spec: null,
      resolved_spec: null,
      status: "completed",
      execution_status: "completed",
      fidelity_status: "verified",
      physics_verdict: "passed",
      verdict: "passed",
      progress_pct: 100,
      worker_id: null,
      duration_ms: null,
      vram_peak_bytes: null,
      ram_peak_bytes: null,
      cache_hit: false,
      primary_metric_label: null,
      primary_metric_value: null,
      primary_metric_unit: null,
      tolerance_budget_pct: null,
    });

    const nodes = [
      mkNode("root", "root", "root"),
      mkNode("fdm-1", "variant_run", "fdm-cpu"),
      mkNode("fdm-2", "variant_run", "fdm-cpu"),
      mkNode("oracle-1", "oracle", "mumax3-oracle"),
      mkNode("aggregation", "aggregation", "aggregation"),
    ];
    const edges: CampaignDagEdgeRecord[] = [
      { from_node_id: "root", to_node_id: "oracle-1", style: "reference_dashed" },
      { from_node_id: "root", to_node_id: "fdm-1", style: "solid" },
      { from_node_id: "fdm-1", to_node_id: "fdm-2", style: "solid" },
      { from_node_id: "fdm-2", to_node_id: "aggregation", style: "solid" },
      { from_node_id: "oracle-1", to_node_id: "aggregation", style: "reference_dashed" },
    ];

    const layout = computeDagLayout(nodes, edges);
    assert.equal(layout.positionedNodes.length, 5);
    assert.equal(layout.edges.length, 5);
    const oraclePos = layout.positionedNodes.find((p) => p.node.node_id === "oracle-1")!;
    const fdm1Pos = layout.positionedNodes.find((p) => p.node.node_id === "fdm-1")!;
    const fdm2Pos = layout.positionedNodes.find((p) => p.node.node_id === "fdm-2")!;
    assert.ok(oraclePos.y < fdm1Pos.y, "MuMax3 oracle branch should be placed above solver branches");
    assert.ok(fdm2Pos.x > fdm1Pos.x, "Sequential sweep points should advance horizontally");
  });

  it("provides default solver variants and formats scientific numbers, durations, and bytes cleanly", () => {
    const variants = createDefaultStudyVariants();
    assert.equal(variants.filter(usesFemAirbox).length, 2);
    assert.ok(variants.some((v) => v.spec.discretization === "fem" && v.spec.fem_demag === "poisson_robin"));
    assert.ok(variants.some((v) => v.spec.discretization === "fem" && v.spec.fem_demag === "fredkin_koehler"));
    assert.equal(formatScientific(5.78e-7, 2), "5.78e-7");
    assert.equal(formatDurationMs(1420), "1.42 s");
    assert.equal(formatBytes(2 * 1024 * 1024 * 1024), "2.00 GiB");
  });

  it("merges saved study variants with the full FDM/FEM catalog without losing custom variants", () => {
    const merged = mergeStudyVariantsWithDefaults([
      {
        variant_id: "fdm-gpu-fp64",
        label: "FDM GPU FP64",
        enabled: true,
        spec: {
          engine: "fullmag",
          discretization: "fdm",
          device: "gpu",
          precision: "double",
          execution_mode: "strict",
          integrator: "rk45",
        },
      },
      {
        variant_id: "custom-fem-dirichlet",
        label: "Custom FEM Dirichlet",
        enabled: true,
        spec: {
          engine: "fullmag",
          discretization: "fem",
          device: "cpu",
          precision: "double",
          execution_mode: "strict",
          fem_demag: "poisson_dirichlet",
          integrator: "rk4",
        },
      },
    ]);

    assert.equal(merged.length, 7);
    const fdmGpu = merged.find((v) => v.variant_id === "fdm-gpu-fp64")!;
    assert.equal(fdmGpu.enabled, true);
    assert.equal(fdmGpu.spec.integrator, "rk45");
    const fdmCpu = merged.find((v) => v.variant_id === "fdm-cpu-fp64")!;
    assert.equal(fdmCpu.enabled, false, "Catalog defaults not listed in savedVariants start disabled");
    assert.ok(merged.some((v) => v.variant_id === "fem-gpu-robin"));
    assert.ok(merged.some((v) => v.variant_id === "custom-fem-dirichlet"));
  });

  it("reopens body-only presets without adding Poisson or Fredkin-Koehler lanes", () => {
    const catalog = readFileSync(new URL("../../../catalog/repo-suites.json", import.meta.url), "utf8");
    for (const id of ["anisenergy-parity-convergence", "regional-exchange-spatial-convergence"]) {
      const { variants, criteria, fixedAssertions } = readWizardPreset(catalog, id);
      assert.equal(variants.some(usesFemAirbox), false);
      const rules = buildAssertionsFromWizardCriteria(criteria, "run_study", ["solver_ok"]);
      // A study made from a preset keeps every limit of the catalog study.
      const entry = JSON.parse(catalog).scenarios.find((s: { scenario_id: string }) => s.scenario_id === id);
      const limits = (r: any) => [r.kind, r.actual?.field ?? r.metric, r.atol, r.rtol, r.unit, r.norm, r.apply_on_sweep];
      assert.deepEqual([...rules, ...fixedAssertions].map(limits), entry.assertions.slice(1).map(limits));
      const restored = mergeStudyVariantsWithDefaults(variants);
      assert.equal(restored.some(usesFemAirbox), false);
      const fem = restored.filter(v => v.spec.discretization === "fem");
      assert.equal(fem.length, 2);
      assert.deepEqual(new Set(fem.map(v => v.spec.device)), new Set(["cpu", "gpu"]));
      assert.ok(fem.every(v => v.enabled && !v.spec.fem_demag && !v.spec.fem_airbox));
      assert.deepEqual(mergeStudyVariantsWithDefaults(restored), restored);
    }
  });

  it("deduplicates alias FEM variant_ids matching the same solver signature", () => {
    const merged = mergeStudyVariantsWithDefaults([
      {
        variant_id: "fem-gpu-fp64-robin",
        label: "FEM GPU FP64 (Poisson-Robin + Airbox)",
        enabled: true,
        spec: {
          engine: "fullmag",
          discretization: "fem",
          device: "gpu",
          precision: "double",
          execution_mode: "strict",
          fem_demag: "poisson_robin",
          integrator: "rk4",
        },
      },
    ]);

    assert.equal(merged.length, 6, "Must not duplicate equivalent FEM GPU Poisson-Robin slot");
    const femGpuSlots = merged.filter(
      (v) =>
        v.spec.discretization === "fem" &&
        v.spec.device === "gpu" &&
        v.spec.fem_demag === "poisson_robin",
    );
    assert.equal(femGpuSlots.length, 1);
    assert.equal(femGpuSlots[0]?.variant_id, "fem-gpu-fp64-robin");
    assert.equal(femGpuSlots[0]?.enabled, true);
  });

  it("parses arbitrary custom sweep points cleanly and ignores invalid tokens", () => {
    const pts = parseCustomSweepPoints("40, 20; 10  abc 20", "fs");
    assert.deepEqual(pts, [
      { label: "40fs", value: 40 },
      { label: "20fs", value: 20 },
      { label: "10fs", value: 10 },
    ]);
    assert.deepEqual(parseCustomSweepPoints("8, 16, 32", ""), [
      { label: "8", value: 8 },
      { label: "16", value: 16 },
      { label: "32", value: 32 },
    ]);
  });
});

it("samples each trajectory at the same physical time without extrapolating", () => {
  const earlier = [1, 2];
  const later = [2, 3];
  assert.equal(sampleTrajectoryAtX(earlier, [10, 20], 1), 10);
  assert.equal(sampleTrajectoryAtX(later, [20, 30], 1), undefined);
  assert.equal(sampleTrajectoryAtX(earlier, [10, 20], 2), 20);
  assert.equal(sampleTrajectoryAtX(later, [20, 30], 2), 20);
  assert.equal(sampleTrajectoryAtX(later, [20, 30], 2.5), 25);
  assert.equal(sampleTrajectoryAtX(earlier, [10, 20], 2.5), undefined);
  assert.equal(sampleTrajectoryAtX([], [42], 2), undefined);
});

describe("wizard source switching and side-by-side script comparison helpers", () => {
  it("preserves translated Fullmag script and MuMax3 source across mx3 <-> python switches", () => {
    const mx3 = "SetGridsize(32, 32, 1)\nRun(1e-9)\n";
    const translatedPy = "import fullmag as fm\nstudy = fm.study('from_mx3')\n";

    // Switching to Python after translating must keep the translated script AND keep mx3 intact
    const toPy = resolveWizardSourceSwitch({
      nextKind: "fullmag_python",
      currentMx3Source: mx3,
      currentStudyPy: translatedPy,
      defaultPythonStarter: "DEFAULT_PY",
      defaultMx3Starter: "DEFAULT_MX3",
    });
    assert.equal(toPy.sourceKind, "fullmag_python");
    assert.equal(toPy.studyPy, translatedPy);
    assert.equal(toPy.mx3Source, mx3);
    assert.equal(toPy.preservedExistingPython, true);
    assert.equal(toPy.includeMumax3Oracle, false);

    // Switching back to MuMax3 restores the exact .mx3 script and keeps studyPy intact
    const backToMx3 = resolveWizardSourceSwitch({
      nextKind: "mx3",
      currentMx3Source: toPy.mx3Source,
      currentStudyPy: toPy.studyPy,
      defaultPythonStarter: "DEFAULT_PY",
      defaultMx3Starter: "DEFAULT_MX3",
    });
    assert.equal(backToMx3.sourceKind, "mx3");
    assert.equal(backToMx3.mx3Source, mx3);
    assert.equal(backToMx3.studyPy, translatedPy);
    assert.equal(backToMx3.includeMumax3Oracle, true);

    // Switching to Python when studyPy is empty loads defaultPythonStarter without losing mx3
    const freshToPy = resolveWizardSourceSwitch({
      nextKind: "fullmag_python",
      currentMx3Source: mx3,
      currentStudyPy: "",
      defaultPythonStarter: "SIMPLE_STARTER_PY",
      defaultMx3Starter: "DEFAULT_MX3",
    });
    assert.equal(freshToPy.studyPy, "SIMPLE_STARTER_PY");
    assert.equal(freshToPy.mx3Source, mx3);
    assert.equal(freshToPy.preservedExistingPython, false);
  });

  it("selects distinct left/right scripts for side-by-side comparison and prefers reference.mx3 on the left", () => {
    const items = [
      { key: "reference.mx3", label: "MuMax3 (.mx3)" },
      { key: "fdm-gpu-fp64", label: "FDM GPU FP64" },
      { key: "fem-gpu-robin", label: "FEM GPU FP64" },
    ];
    const initial = resolveComparePairSelection(items, "", "", "reference.mx3");
    assert.deepEqual(initial, { leftKey: "reference.mx3", rightKey: "fdm-gpu-fp64" });

    // Choosing same script on both sides automatically picks another distinct script on the right
    const dedup = resolveComparePairSelection(items, "fdm-gpu-fp64", "fdm-gpu-fp64", "reference.mx3");
    assert.equal(dedup.leftKey, "fdm-gpu-fp64");
    assert.notEqual(dedup.rightKey, "fdm-gpu-fp64");

    // Explicit distinct user choice is preserved
    const custom = resolveComparePairSelection(items, "fdm-gpu-fp64", "fem-gpu-robin", "reference.mx3");
    assert.deepEqual(custom, { leftKey: "fdm-gpu-fp64", rightKey: "fem-gpu-robin" });

    // Single item degrades gracefully
    assert.deepEqual(resolveComparePairSelection([items[0]!], "", ""), {
      leftKey: "reference.mx3",
      rightKey: "reference.mx3",
    });
  });

  it("maps multiple MuMax3 expect()/expectv() entries into unique canonical assertions and wizard criteria", () => {
    const expects = [
      {
        line: 24,
        label: "m[0]",
        actual_expr: "m.average()[0]",
        expected_value: 0.59293,
        tolerance: 1e-3,
        kind: "vector_component" as const,
        component: "x" as const,
        observable_key: "mx_final",
        unit: "1",
      },
      {
        line: 24,
        label: "m[1]",
        actual_expr: "m.average()[1]",
        expected_value: 0.63278,
        tolerance: 1e-3,
        kind: "vector_component" as const,
        component: "y" as const,
        observable_key: "my_final",
        unit: "1",
      },
      {
        line: 28,
        label: "m[0]",
        actual_expr: "m.average()[0]",
        expected_value: 0.59293,
        tolerance: 1e-3,
        kind: "vector_component" as const,
        component: "x" as const,
        observable_key: "mx_final",
        unit: "1",
      },
      {
        line: 30,
        label: "E_total",
        actual_expr: "E_total.Get()",
        expected_value: -1.25e-18,
        tolerance: 1e-22,
        kind: "scalar" as const,
        component: null,
        observable_key: "e_total_final",
        unit: "J",
      },
    ];

    const assertions = buildNumericAssertionsFromMx3Expects(expects, "run_study");
    assert.equal(assertions.length, 4);
    assert.deepEqual(
      assertions.map((a) => ({
        id: a.assertion_id,
        field: a.actual.field,
        expected: a.expected_value,
        atol: a.atol,
        unit: a.unit,
        line: a.source_line,
      })),
      [
        { id: "mx_final", field: "mx_final", expected: 0.59293, atol: 1e-3, unit: "1", line: 24 },
        { id: "my_final", field: "my_final", expected: 0.63278, atol: 1e-3, unit: "1", line: 24 },
        { id: "mx_final_l28", field: "mx_final", expected: 0.59293, atol: 1e-3, unit: "1", line: 28 },
        { id: "e_total_final", field: "e_total_final", expected: -1.25e-18, atol: 1e-22, unit: "J", line: 30 },
      ],
    );

    const wizardRows = mx3ExpectsToWizardCriteria(expects);
    assert.equal(wizardRows.length, 4);
    assert.equal(wizardRows[2]!.id, "mx_final_l28");
    assert.equal(wizardRows[3]!.unit, "J");

    const roundTripped = buildNumericAssertionsFromWizardCriteria(wizardRows, "run_study");
    assert.equal(roundTripped.length, 4);
    assert.deepEqual(
      roundTripped.map((r) => [r.assertion_id, r.actual.field, r.expected_value, r.atol, r.unit]),
      [
        ["mx_final", "mx_final", 0.59293, 1e-3, "1"],
        ["my_final", "my_final", 0.63278, 1e-3, "1"],
        ["mx_final_l28", "mx_final", 0.59293, 1e-3, "1"],
        ["e_total_final", "e_total_final", -1.25e-18, 1e-22, "J"],
      ],
    );
  });

  it("defaults FEM Poisson variants to automatic airbox/mesh sizing (automesh) and preserves explicit manual mode", () => {
    const defaults = createDefaultStudyVariants();
    const femGpu = defaults.find((v) => v.variant_id === "fem-gpu-robin")!;
    const femCpu = defaults.find((v) => v.variant_id === "fem-cpu-robin")!;
    assert.equal(femGpu.spec.fem_airbox?.mode, "auto");
    assert.equal(femCpu.spec.fem_airbox?.mode, "auto");

    // An airbox saved before mode existed was authored as a manual mesh.
    const legacyMerged = mergeStudyVariantsWithDefaults([
      {
        variant_id: "fem-gpu-robin",
        label: "Legacy FEM GPU",
        enabled: true,
        spec: {
          engine: "fullmag",
          discretization: "fem",
          device: "gpu",
          precision: "double",
          fem_demag: "poisson_robin",
          fem_airbox: {
            padding_factor: 3,
            boundary: "poisson_robin",
            hmax_nm: 6,
            growth_rate: 1.3,
          },
        },
      },
    ]);
    const restored = legacyMerged.find((v) => v.variant_id === "fem-gpu-robin")!;
    assert.equal(restored.spec.fem_airbox?.mode, "manual");
    assert.equal(initialStudyAirbox(legacyMerged).hmax_nm, 6);
    const custom = { ...restored, variant_id: "custom-dirichlet", spec: {
      ...restored.spec, device: "cpu" as const, fem_demag: "poisson_dirichlet" as const,
      fem_airbox: { padding_factor: 5, hmax_nm: 9, boundary: "poisson_dirichlet" as const, growth_rate: 1.4 },
    } };
    const customMerged = mergeStudyVariantsWithDefaults([custom]);
    assert.equal(customMerged.find((v) => v.variant_id === custom.variant_id)?.spec.fem_airbox?.mode, "manual");
    assert.equal(initialStudyAirbox(customMerged).padding_factor, 5);

    // Explicit `manual` mode is preserved on merge
    const manualMerged = mergeStudyVariantsWithDefaults([
      {
        variant_id: "fem-gpu-robin",
        label: "Manual FEM GPU",
        enabled: true,
        spec: {
          engine: "fullmag",
          discretization: "fem",
          device: "gpu",
          precision: "double",
          fem_demag: "poisson_robin",
          fem_airbox: {
            mode: "manual",
            padding_factor: 4,
            boundary: "poisson_robin",
            hmax_nm: 6,
            growth_rate: 1.25,
          },
        },
      },
    ]);
    assert.equal(manualMerged.find((v) => v.variant_id === "fem-gpu-robin")?.spec.fem_airbox?.mode, "manual");
  });
});

describe("FEM preview input identity", () => {
  const translation = { study_py: "A", fem_study_py: "cached auto/Robin A" };

  it("accepts fractional field tolerances and every positive safe integer budget", () => {
    assert.equal(autoAirboxIssue({ ...DEFAULT_STUDY_AIRBOX, field_atol: 0.5, field_rtol: 0, max_dofs: 100001 }), null);
    for (const options of [{ field_atol: 0 }, { field_rtol: -1 }, { max_dofs: 1.5 }, { max_dofs: 2 ** 53 }]) {
      const request = createFemPreviewRequest("A", null, { ...DEFAULT_STUDY_AIRBOX, ...options }, translation)!;
      assert.equal(presentFemPreview(request, null).badge, "podgląd niedostępny");
    }
  });

  it("uses the translated script only for the matching source and default FEM options", () => {
    const auto = createFemPreviewRequest("A", "mx3", DEFAULT_STUDY_AIRBOX, translation)!;
    assert.equal(presentFemPreview(auto, null).text, translation.fem_study_py);
    for (const airbox of [
      { ...DEFAULT_STUDY_AIRBOX, mode: "manual" as const },
      { ...DEFAULT_STUDY_AIRBOX, boundary: "poisson_dirichlet" as const },
      { ...DEFAULT_STUDY_AIRBOX, field_rtol: 0 },
      { ...DEFAULT_STUDY_AIRBOX, max_dofs: 100001 },
    ]) {
      const request = createFemPreviewRequest("A", "mx3", airbox, translation)!;
      assert.equal(request.cachedScript, null);
      assert.deepEqual(request.payload.variants[0]!.spec.fem_airbox, airbox);
      assert.equal(request.payload.variants[0]!.spec.fem_demag, airbox.boundary);
    }
    assert.equal(createFemPreviewRequest("B", "mx3", DEFAULT_STUDY_AIRBOX, translation)!.cachedScript, null);
    assert.equal(createFemPreviewRequest(" ", "mx3", DEFAULT_STUDY_AIRBOX, translation), null);
  });

  it("hides stale output while refreshing and reports failed and blocked previews", async () => {
    const old = createFemPreviewRequest("A", null, DEFAULT_STUDY_AIRBOX, null)!;
    const now = createFemPreviewRequest("B", null, DEFAULT_STUDY_AIRBOX, null)!;
    const previous: FemPreviewResult = { request: old, script: "previous script" };
    assert.doesNotMatch(presentFemPreview(now, previous).text, /previous script/);
    assert.doesNotMatch(presentFemPreview(null, previous).text, /previous script/);
    for (const render of [
      async () => { throw new Error("render failed"); },
      async () => ({ jobs: [{ effective_script: "blocked script", blocked: true, block_reason: "blocked by planner" }] }),
      async () => ({ jobs: [] }),
    ]) {
      const result = await new Promise<FemPreviewResult>((publish) => watchFemPreview(now, render, publish));
      const shown = presentFemPreview(now, result);
      assert.equal(shown.badge, "podgląd niedostępny");
      assert.doesNotMatch(shown.text, /previous script|blocked script/);
      assert.match(shown.text, /render failed|blocked by planner|Brak/);
    }
  });

  it("discards a late response when switching to a cached translation or an empty source", async () => {
    const pending = createFemPreviewRequest("B", "mx3", DEFAULT_STUDY_AIRBOX, null)!;
    const cached = createFemPreviewRequest("A", "mx3", DEFAULT_STUDY_AIRBOX, translation)!;
    let started!: () => void;
    let finish!: () => void;
    const inFlight = new Promise<void>((resolve) => { started = resolve; });
    const gate = new Promise<void>((resolve) => { finish = resolve; });
    const outputs: FemPreviewResult[] = [];
    const render = async () => {
      started();
      await gate;
      return { jobs: [{ effective_script: "late B", blocked: false, block_reason: null }] };
    };
    const cancel = watchFemPreview(pending, render, (result) => outputs.push(result))!;
    await inFlight;
    cancel();
    assert.equal(watchFemPreview(cached, render, (result) => outputs.push(result)), undefined);
    assert.equal(watchFemPreview(null, render, (result) => outputs.push(result)), undefined);
    finish();
    await new Promise((resolve) => setTimeout(resolve, 0));
    assert.deepEqual(outputs, []);
    assert.equal(presentFemPreview(cached, null).text, translation.fem_study_py);
  });

  it("exposes automesh v10 force/optimize defaults and bypasses cached preview when changed", () => {
    assert.equal(DEFAULT_STUDY_AIRBOX.mode, "auto");
    assert.equal(DEFAULT_STUDY_AIRBOX.optimize, "Netgen");
    assert.equal(DEFAULT_STUDY_AIRBOX.force, false);
    assert.equal(autoAirboxIssue({ ...DEFAULT_STUDY_AIRBOX, optimize_iterations: 0 }), "optimize_iterations musi być dodatnią liczbą całkowitą.");
    assert.equal(autoAirboxIssue({ ...DEFAULT_STUDY_AIRBOX, force: true, optimize: "Gmsh", optimize_iterations: 2 }), null);
    const forcedReq = createFemPreviewRequest("A", "mx3", { ...DEFAULT_STUDY_AIRBOX, force: true }, translation)!;
    assert.equal(forcedReq.cachedScript, null);
    const gmshReq = createFemPreviewRequest("A", "mx3", { ...DEFAULT_STUDY_AIRBOX, optimize: "Gmsh" }, translation)!;
    assert.equal(gmshReq.cachedScript, null);
  });
});
