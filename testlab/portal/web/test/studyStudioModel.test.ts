import assert from "node:assert/strict";
import { describe, it } from "node:test";

import type {
  CampaignDagNodeRecord,
  ComparisonCampaignRecord,
  ScenarioDetailRecord,
  ScenarioVersionRecord,
} from "@testlab/contracts";
import {
  buildStudyTreeGroups,
  defaultStudyFocusForSubTab,
  formatObservableUnitSuffix,
  formatPolishCount,
  formatWorkerDisplayName,
  isSameStudyFocus,
  mapStudyFocusToSubTab,
  studyFocusTitle,
  studyFocusToDefinitionSection,
} from "../src/model/studyStudioModel.ts";

function makeVersion(overrides: Partial<ScenarioVersionRecord> = {}): ScenarioVersionRecord {
  return {
    version_id: "mx3-relax@v1",
    scenario_id: "mx3-relax",
    version_number: 1,
    schema_version: "testlab/v1",
    mode: "solver_headless",
    target: "fullmag-solver",
    profile: "fullmag-solver-gpu",
    entrypoint: "scenario.py",
    timeout_s: 600,
    test_level: "physics_validation",
    purposes: ["parity"],
    product_area: "fdm",
    evidence_tier: "runtime_solver",
    execution_adapter: "fullmag_solver",
    requested_lane: "fdm_gpu",
    source_kind: "mx3",
    study_family: "mumax_parity",
    package_files: ["reference.mx3", "scenario.py", "scenario.yaml"],
    default_variants: [
      {
        variant_id: "fdm-gpu-fp64",
        label: "FDM GPU FP64",
        enabled: true,
        spec: {
          engine: "fullmag",
          discretization: "fdm",
          device: "gpu",
          precision: "double",
          mode: "strict",
          fem_demag: "none",
        },
      },
      {
        variant_id: "fem-cpu-robin",
        label: "FEM CPU Robin",
        enabled: true,
        spec: {
          engine: "fullmag",
          discretization: "fem",
          device: "cpu",
          precision: "double",
          mode: "strict",
          fem_demag: "airbox_robin",
        },
      },
    ],
    qualification_status: "qualified",
    manifest_yaml: "schema_version: testlab/v1",
    manifest: {
      schema_version: "testlab/v1",
      scenario_id: "mx3-relax",
      title: "Relaksacja MuMax3 vs Fullmag",
      goal: "Parytet",
      author: "operator",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-gpu",
      entrypoint: "scenario.py",
      timeout_s: 600,
      steps: [{ step_id: "run_study", action: "Run study" }],
      assertions: [
        {
          assertion_id: "solver_ok",
          step_id: "run_study",
          kind: "solver.completed",
          description: "Solver ok",
        },
        {
          assertion_id: "mx_final",
          step_id: "run_study",
          kind: "parity.close",
          actual: { artifact: "observables.json", field: "mx_final" },
          baseline: { source: "oracle_mumax3", field: "mx_final" },
          atol: 1e-3,
          rtol: 0,
          unit: "1",
          description: "mx parity",
        },
      ],
    },
    layout: {
      directory: "d",
      manifest_path: "d/scenario.yaml",
      entrypoint_path: "d/scenario.py",
      entrypoint_filename: "scenario.py",
      fixtures_dir: "d/fixtures",
      runner_service: "runner-solver",
    },
    package_sha256: "abc123",
    created_by: "operator",
    created_at: "2026-12-10T12:00:00Z",
    ...overrides,
  };
}

function makeScenario(
  version: ScenarioVersionRecord,
  overrides: Partial<ScenarioDetailRecord> = {},
): ScenarioDetailRecord {
  return {
    scenario_id: version.scenario_id,
    title: version.manifest.title,
    goal: version.manifest.goal,
    author: "operator",
    mode: version.mode,
    ui_scope: null,
    status: "active",
    active_version_id: version.version_id,
    latest_version_id: version.version_id,
    latest_version_number: version.version_number,
    layout: version.layout,
    test_level: version.test_level,
    purposes: version.purposes,
    product_area: version.product_area,
    evidence_tier: version.evidence_tier,
    execution_adapter: version.execution_adapter,
    requested_lane: version.requested_lane,
    source_kind: version.source_kind,
    study_family: version.study_family,
    repo_suite_key: null,
    watch_paths: [],
    catalog_managed: false,
    created_at: "2026-12-10T12:00:00Z",
    updated_at: "2026-12-10T12:00:00Z",
    latest_version: version,
    versions: [version],
    ...overrides,
  };
}

function makeDagNode(overrides: Partial<CampaignDagNodeRecord>): CampaignDagNodeRecord {
  return {
    node_id: "oracle-1",
    kind: "oracle",
    branch_id: "oracle",
    branch_label: "MuMax3 Oracle",
    title: "MuMax3 Oracle (CUDA FP32)",
    subtitle: "reference.mx3",
    lab_run_id: "run-1",
    attempt_id: "att-1",
    spec: null,
    resolved_spec: null,
    status: "completed",
    execution_status: "completed",
    fidelity_status: "verified",
    physics_verdict: "passed",
    verdict: "passed",
    progress_pct: 100,
    worker_id: "runner-solver-runner-solver-orion",
    duration_ms: 1200,
    vram_peak_bytes: null,
    ram_peak_bytes: null,
    cache_hit: false,
    primary_metric_label: "mx_final",
    primary_metric_value: 0.99875,
    primary_metric_unit: "1",
    tolerance_budget_pct: 5,
    ...overrides,
  };
}

describe("studyStudioModel", () => {
  it("formats Polish plurals accurately across 0, 1, 2-4, 5-21, 22-24", () => {
    const forms = ["symulacja", "symulacje", "symulacji"] as const;
    assert.equal(formatPolishCount(0, forms), "0 symulacji");
    assert.equal(formatPolishCount(1, forms), "1 symulacja");
    assert.equal(formatPolishCount(2, forms), "2 symulacje");
    assert.equal(formatPolishCount(4, forms), "4 symulacje");
    assert.equal(formatPolishCount(5, forms), "5 symulacji");
    assert.equal(formatPolishCount(12, forms), "12 symulacji");
    assert.equal(formatPolishCount(22, forms), "22 symulacje");
    assert.equal(formatPolishCount(25, forms), "25 symulacji");
  });

  it("normalizes duplicated worker prefixes while preserving clean names", () => {
    assert.equal(formatWorkerDisplayName("runner-solver-runner-solver-orion"), "runner-solver-orion");
    assert.equal(formatWorkerDisplayName("runner-ui-runner-ui-win"), "runner-ui-win");
    assert.equal(formatWorkerDisplayName("runner-solver-orion"), "runner-solver-orion");
    assert.equal(formatWorkerDisplayName(null), "oczekuje");
    assert.equal(formatWorkerDisplayName("   "), "oczekuje");
  });

  it("omits dimensionless '1' suffix while formatting physical SI units", () => {
    assert.equal(formatObservableUnitSuffix("1"), "");
    assert.equal(formatObservableUnitSuffix(" 1 "), "");
    assert.equal(formatObservableUnitSuffix(null), "");
    assert.equal(formatObservableUnitSuffix("J"), " J");
    assert.equal(formatObservableUnitSuffix("A/m"), " A/m");
  });

  it("builds physical Study Studio tree with .mx3, FDM/FEM scripts, Oracle status, criteria, and live DAG nodes", () => {
    const version = makeVersion();
    const scenario = makeScenario(version);
    const campaign = {
      campaign_id: "camp-1",
      scenario_id: scenario.scenario_id,
      version_id: version.version_id,
      title: "Kampania 1",
      status: "completed",
      execution_summary: {
        total: 2,
        queued: 0,
        running: 0,
        completed: 1,
        failed: 1,
        blocked: 0,
        cancelled: 0,
        unsupported: 0,
      },
      nodes: [
        makeDagNode({ node_id: "oracle-1", status: "completed", physics_verdict: "passed" }),
        makeDagNode({
          node_id: "fdm-1",
          kind: "variant_run",
          title: "FDM GPU FP64",
          status: "failed",
          execution_status: "failed",
          physics_verdict: "incomplete",
          primary_metric_label: null,
          primary_metric_value: null,
        }),
      ],
    } as unknown as ComparisonCampaignRecord;

    const groups = buildStudyTreeGroups({
      scenario,
      version,
      activeCampaign: campaign,
      oracleStatus: "ready",
    });

    assert.equal(groups.length, 4);
    assert.deepEqual(
      groups.map((g) => g.id),
      ["sources", "reference", "variants", "measurements"],
    );

    const scriptIds = groups[0]!.items.map((i) => i.id);
    assert.deepEqual(scriptIds, ["source_mx3", "script_base", "script_fem"]);

    const oracleItem = groups[1]!.items.find((i) => i.id === "oracle")!;
    assert.equal(oracleItem.badge, "OVF OK");
    assert.equal(oracleItem.statusDot, "ok");

    const variantsItem = groups[2]!.items.find((i) => i.id === "variants")!;
    assert.equal(variantsItem.badge, "2");

    const measurementItems = groups[3]!.items;
    const dagRoot = measurementItems.find((i) => i.id === "dag")!;
    assert.equal(dagRoot.badge, "1/2");
    assert.equal(dagRoot.badgeTone, "danger");

    const oracleNodeItem = measurementItems.find((i) => i.id === "dag-node-oracle-1")!;
    assert.equal(oracleNodeItem.indent, true);
    assert.equal(oracleNodeItem.statusDot, "ok");
    assert.equal(oracleNodeItem.sublabel, "mx_final = 0.9988");

    const failedNodeItem = measurementItems.find((i) => i.id === "dag-node-fdm-1")!;
    assert.equal(failedNodeItem.statusDot, "danger");
  });

  it("omits MuMax3 & Oracle tree nodes for pure Fullmag Python studies and surfaces dirty indicators", () => {
    const version = makeVersion({
      source_kind: "fullmag_python",
      package_files: ["scenario.py", "scenario.yaml"],
    });
    const scenario = makeScenario(version, { source_kind: "fullmag_python" });

    const groups = buildStudyTreeGroups({
      scenario,
      version,
      liveDraft: {
        versionId: version.version_id,
        studyPy: "import fullmag as fm",
        mx3Source: null,
        dirtyFiles: { "scenario.py": true },
        assertionRows: [],
        assertionsDirty: true,
      },
    });

    assert.ok(!groups[0]!.items.some((i) => i.id === "source_mx3"));
    assert.ok(!groups[1]!.items.some((i) => i.id === "oracle"));
    const baseScript = groups[0]!.items.find((i) => i.id === "script_base")!;
    assert.equal(baseScript.dirty, true);
    assert.equal(baseScript.badge, "zmien.");

    const criteria = groups[1]!.items.find((i) => i.id === "criteria")!;
    assert.equal(criteria.dirty, true);
    assert.equal(criteria.badgeTone, "warn");
  });

  it("builds streamlined non-physical tree for UI scenarios", () => {
    const version = makeVersion({
      mode: "ui",
      entrypoint: "scenario.spec.ts",
      execution_adapter: "playwright",
      test_level: "ui_e2e",
      source_kind: undefined,
      package_files: ["scenario.spec.ts", "scenario.yaml"],
    });
    const scenario = makeScenario(version, {
      mode: "ui",
      execution_adapter: "playwright",
      test_level: "ui_e2e",
      source_kind: undefined,
    });

    const groups = buildStudyTreeGroups({ scenario, version });
    assert.deepEqual(
      groups.map((g) => g.id),
      ["scenario-core", "scenario-runs"],
    );
    assert.deepEqual(
      groups[0]!.items.map((i) => i.id),
      ["overview", "script_base", "assertions", "yaml"],
    );
  });

  it("maps StudyNodeFocus consistently to sub-tabs, definition sections, titles, and equality", () => {
    assert.equal(mapStudyFocusToSubTab({ kind: "oracle" }, true), "definition");
    assert.equal(mapStudyFocusToSubTab({ kind: "script_fem" }, true), "definition");
    assert.equal(mapStudyFocusToSubTab({ kind: "dag", nodeId: "n1" }, true), "dag");
    assert.equal(mapStudyFocusToSubTab({ kind: "results", subView: "convergence" }, true), "results");
    assert.equal(mapStudyFocusToSubTab({ kind: "assertions" }, false), "assertions");

    assert.equal(studyFocusToDefinitionSection({ kind: "oracle" }), "oracle");
    assert.equal(studyFocusToDefinitionSection({ kind: "criteria" }), "criteria");
    assert.equal(studyFocusToDefinitionSection({ kind: "script_fem" }), "scripts");
    assert.equal(studyFocusToDefinitionSection({ kind: "variants" }), "all");

    assert.deepEqual(defaultStudyFocusForSubTab("definition", true, true), { kind: "source_mx3" });
    assert.deepEqual(defaultStudyFocusForSubTab("definition", true, false), { kind: "script_base" });
    assert.equal(isSameStudyFocus({ kind: "dag", nodeId: "a" }, { kind: "dag", nodeId: "a" }), true);
    assert.equal(isSameStudyFocus({ kind: "dag", nodeId: "a" }, { kind: "dag", nodeId: "b" }), false);
    assert.equal(
      isSameStudyFocus({ kind: "results", subView: "convergence" }, { kind: "results", subView: "trajectories" }),
      false,
    );
    assert.match(studyFocusTitle({ kind: "script_fem" }), /FEM/);
  });
});
