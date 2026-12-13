import assert from "node:assert/strict";
import { describe, it } from "node:test";

import type {
  ProvisionerCheckoutInfo,
  ScenarioFreshnessRecord,
  ScenarioHistoryItem,
  ScenarioRecord,
} from "@testlab/contracts";
import {
  buildTargetRevisionPayload,
  targetRevisionIssue,
  createDefaultTargetRevision,
  filterScenariosV2,
  getFreshnessVisualMeta,
  isValidCommitSha,
  sortScenarioHistory,
  summarizeFreshnessCounts,
} from "../src/model/v2Helpers.ts";

function makeHistoryItem(overrides: Partial<ScenarioHistoryItem>): ScenarioHistoryItem {
  return {
    lab_run_id: "run_1",
    attempt_id: "att_1",
    scenario_id: "contract-guard-storage",
    version_id: "contract-guard-storage@v1",
    status: "completed",
    verdict: "passed",
    trigger_source: "portal",
    requested_target_kind: "latest_remote_master",
    requested_ref: "master",
    target_checkout: null,
    requested_commit_sha: "1".repeat(40),
    executed_commit_sha: "1".repeat(40),
    executed_commit_date: "2026-12-07T10:00:00.000Z",
    commit_mismatch: false,
    target_dirty: false,
    executed_worktree_state: "clean",
    executed_source_snapshot_sha256: null,
    executed_built_at_utc: "2026-12-07T10:05:00.000Z",
    executed_product_version: "0.1.0",
    environment_id: "env-fullmag-repo-unit",
    requested_profile: "repo-unit-python",
    resolved_profile: "repo-unit-python",
    requested_lane: null,
    resolved_lane: null,
    provenance_completeness: "verified",
    missing_provenance_fields: [],
    external_source: null,
    external_run_id: null,
    external_run_attempt: null,
    external_job_id: null,
    external_job_url: null,
    external_pr_number: null,
    requested_by: "operator",
    machine_id: null,
    duration_ms: 1200,
    assertions_total: 1,
    assertions_failed: 0,
    cases_total: 10,
    cases_failed: 0,
    created_at: "2026-12-07T10:10:00.000Z",
    finished_at: "2026-12-07T10:10:01.200Z",
    ...overrides,
  };
}

function makeScenario(
  id: string,
  overrides: Partial<ScenarioRecord> = {},
): ScenarioRecord {
  return {
    scenario_id: id,
    title: id,
    goal: "Goal",
    author: "operator",
    mode: "solver_headless",
    ui_scope: null,
    status: "active",
    active_version_id: `${id}@v1`,
    latest_version_id: `${id}@v1`,
    latest_version_number: 1,
    layout: {
      directory: `tests/${id}`,
      manifest_path: `tests/${id}/scenario.yaml`,
      entrypoint_path: `tests/${id}/scenario.py`,
      entrypoint_filename: "scenario.py",
      fixtures_dir: `tests/${id}/fixtures`,
      runner_service: "runner-solver",
    },
    test_level: "unit",
    purposes: ["smoke"],
    product_area: "storage_build",
    evidence_tier: "source_unit",
    execution_adapter: "repo_command",
    requested_lane: null,
    repo_suite_key: id,
    watch_paths: ["scripts/**"],
    catalog_managed: true,
    created_at: "2026-12-07T00:00:00.000Z",
    updated_at: "2026-12-07T00:00:00.000Z",
    ...overrides,
  };
}

function makeFreshness(
  scenarioId: string,
  status: ScenarioFreshnessRecord["status"],
  extra: Partial<ScenarioFreshnessRecord> = {},
): ScenarioFreshnessRecord {
  return {
    scenario_id: scenarioId,
    status,
    ref_name: "master",
    remote_head_sha: "a".repeat(40),
    remote_head_date: "2026-12-07T12:00:00.000Z",
    last_verified_run_id: "run_1",
    last_verified_verdict: "passed",
    last_verified_sha: "b".repeat(40),
    last_verified_at: "2026-12-07T08:00:00.000Z",
    last_verified_version_id: `${scenarioId}@v1`,
    active_version_id: `${scenarioId}@v1`,
    scenario_version_changed: false,
    commits_behind: 2,
    age_hours: 4,
    impacting_files: [],
    unrelated_files_count: 0,
    watch_paths: ["crates/fullmag-engine/**"],
    reason: "Test freshness",
    ...extra,
  };
}

describe("v2Helpers", () => {
  it("validates 40-char Git SHAs and builds payloads for all 4 target modes", () => {
    assert.equal(isValidCommitSha("a".repeat(40)), true);
    assert.equal(isValidCommitSha("A1b2".repeat(10)), true);
    assert.equal(isValidCommitSha("shortsha"), false);
    assert.equal(isValidCommitSha("z".repeat(40)), false);

    const def = createDefaultTargetRevision();
    const masterPayload = buildTargetRevisionPayload(def);
    assert.equal(masterPayload.target_ref_kind, "latest_remote_master");
    assert.equal(masterPayload.target_ref, "master");
    assert.equal(masterPayload.target_dirty, false);

    const branchPayload = buildTargetRevisionPayload({
      ...def,
      kind: "branch",
      refName: "feat/fem-gpu",
      requestedLane: "fem_gpu",
      forceRerun: true,
    });
    assert.equal(branchPayload.target_ref_kind, "branch");
    assert.equal(branchPayload.target_ref, "feat/fem-gpu");
    assert.equal(branchPayload.requested_lane, "fem_gpu");
    assert.equal(branchPayload.force_rerun, true);

    const shaPayload = buildTargetRevisionPayload({
      ...def,
      kind: "commit_sha",
      commitSha: "ABCDEF0123456789ABCDEF0123456789ABCDEF01",
    });
    assert.equal(shaPayload.target_ref_kind, "commit_sha");
    assert.equal(shaPayload.target_commit, "abcdef0123456789abcdef0123456789abcdef01");

    const checkouts: ProvisionerCheckoutInfo[] = [
      {
        checkout_id: "wt-gpu-fix",
        label: "wt-gpu-fix",
        path: "/home/dev/worktrees/wt-gpu-fix",
        branch: "antigravity/gpu-fix",
        commit_sha: "c".repeat(40),
        dirty: true,
        node_id: "node-gpu-01",
        compose_project: "fullmag-worktree-wt-gpu-fix",
        is_main: false,
        running: true,
        healthy: true,
        frontend_port: 3001,
      },
    ];
    const wtPayload = buildTargetRevisionPayload(
      { ...def, kind: "worktree", nodeId: "node-gpu-01", checkoutId: "wt-gpu-fix" },
      checkouts,
    );
    assert.equal(wtPayload.target_ref_kind, "worktree");
    assert.equal(wtPayload.target_node_id, "node-gpu-01");
    assert.equal(wtPayload.target_checkout, "wt-gpu-fix");
    assert.equal(wtPayload.target_dirty, true);
    assert.equal(wtPayload.target_commit, "c".repeat(40));
  });

  it("a local worktree never borrows a different station's commit or dirty flag", () => {
    const local = {
      checkout_id: "master", label: "Local checkout", path: "/app/main", branch: "master",
      commit_sha: "a".repeat(40), dirty: false, node_id: null, compose_project: "fullmag-master",
      is_main: true, running: true, healthy: true, frontend_port: 3197,
    };
    const remote = { ...local, node_id: "workstation", dirty: true, commit_sha: "b".repeat(40) };
    const selection = { ...createDefaultTargetRevision(), kind: "worktree" as const, checkoutId: "master" };
    const selected = buildTargetRevisionPayload(selection, [remote, local]);
    assert.equal(selected.target_node_id, null);
    assert.equal(selected.target_commit, local.commit_sha);
    assert.equal(selected.target_dirty, false);
    const external = buildTargetRevisionPayload({ ...selection, nodeId: remote.node_id }, [local, remote]);
    assert.equal(external.target_node_id, remote.node_id);
    assert.equal(external.target_commit, remote.commit_sha);
    assert.equal(external.target_dirty, true);
    assert.equal(buildTargetRevisionPayload(selection, [remote]).target_commit, null);
    assert.ok(targetRevisionIssue(selection, [remote]));
    assert.equal(targetRevisionIssue(selection, [remote, local]), null);
    assert.ok(targetRevisionIssue({ ...selection, nodeId: "gone" }, [remote, local]));
    assert.ok(targetRevisionIssue({ ...selection, kind: "branch", refName: " " }, []));
  });

  it("sorts scenario history cleanly by raw UTC timestamps, numeric durations, and verdict rank", () => {
    const items: ScenarioHistoryItem[] = [
      makeHistoryItem({
        lab_run_id: "run_mid",
        created_at: "2026-12-07T10:00:00.000Z",
        duration_ms: 5000,
        verdict: "passed",
      }),
      makeHistoryItem({
        lab_run_id: "run_new",
        created_at: "2026-12-07T12:00:00.000Z",
        duration_ms: 800,
        verdict: "failed",
      }),
      makeHistoryItem({
        lab_run_id: "run_old",
        created_at: "2026-12-07T08:00:00.000Z",
        duration_ms: 12000,
        verdict: "incomplete",
      }),
    ];

    assert.deepEqual(
      sortScenarioHistory(items, "created_at", "desc").map((i) => i.lab_run_id),
      ["run_new", "run_mid", "run_old"],
    );
    assert.deepEqual(
      sortScenarioHistory(items, "duration_ms", "asc").map((i) => i.lab_run_id),
      ["run_new", "run_mid", "run_old"],
    );
    assert.deepEqual(
      sortScenarioHistory(items, "verdict", "asc").map((i) => i.lab_run_id),
      ["run_new", "run_old", "run_mid"],
    );
  });

  it("searches visible Polish names and metadata without accents or token order constraints", () => {
    const sc = makeScenario("fdm-1", { title: "Prędkość ściany", goal: "Próba łączona", product_area: "mesh" });
    const ui = makeScenario("fdm-2", { ...sc, mode: "ui" });
    for (const q of ["predkosc siatki", "ŁĄCZONA", "jednostkowy   FDM-1", "PROBA ściany"]) {
      assert.deepEqual(filterScenariosV2([sc, ui], { q, mode: "solver_headless" }), [sc], q);
    }
    assert.deepEqual(filterScenariosV2([sc], { q: "próba 2" }), []);
  });

  it("classifies freshness badges (urgent red needs_rerun vs amber stale_unrelated) and filters scenarios", () => {
    const sc1 = makeScenario("fdm-llg", {
      test_level: "physics_validation",
      product_area: "fdm",
      freshness: makeFreshness("fdm-llg", "needs_rerun", {
        impacting_files: ["crates/fullmag-engine/src/llg.rs"],
      }),
    });
    const sc2 = makeScenario("ui-smoke", {
      mode: "ui",
      test_level: "ui_e2e",
      product_area: "control_room",
      freshness: makeFreshness("ui-smoke", "stale_unrelated", {
        commits_behind: 3,
        unrelated_files_count: 2,
      }),
    });
    const sc3 = makeScenario("storage-guard", {
      test_level: "contract",
      product_area: "storage_build",
      freshness: makeFreshness("storage-guard", "current", { commits_behind: 0 }),
    });

    const dangerMeta = getFreshnessVisualMeta(sc1.freshness);
    assert.equal(dangerMeta.tone, "danger");
    assert.equal(dangerMeta.urgent, true);
    assert.match(dangerMeta.label, /Wymaga powtórzenia/);

    const warnMeta = getFreshnessVisualMeta(sc2.freshness);
    assert.equal(warnMeta.tone, "warn");
    assert.equal(warnMeta.urgent, false);
    assert.match(warnMeta.label, /Poza obszarem/);

    const counts = summarizeFreshnessCounts([sc1, sc2, sc3]);
    assert.equal(counts.needs_rerun, 1);
    assert.equal(counts.stale_unrelated, 1);
    assert.equal(counts.current, 1);

    const onlyImpacted = filterScenariosV2([sc1, sc2, sc3], { onlyImpacted: true });
    assert.deepEqual(
      onlyImpacted.map((s) => s.scenario_id),
      ["fdm-llg"],
    );

    const byArea = filterScenariosV2([sc1, sc2, sc3], { productArea: "storage_build" });
    assert.deepEqual(
      byArea.map((s) => s.scenario_id),
      ["storage-guard"],
    );
  });
});
