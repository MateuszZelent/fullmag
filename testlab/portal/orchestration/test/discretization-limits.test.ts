import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import type { ScenarioAssertion } from "@testlab/contracts";
import {
  evaluateReleaseQualification,
  loadAndVerifyRepoSuitesCatalog,
  TestLabStore,
  verifyCatalogEntryFiles,
} from "../dist/index.js";

const catalog = loadAndVerifyRepoSuitesCatalog();
const entry = (id: string) => catalog.scenarios.find((s) => s.scenario_id === id)!;

function withStore(fn: (store: TestLabStore) => void): void {
  const root = mkdtempSync(path.join(os.tmpdir(), "fmv-limits-"));
  const store = new TestLabStore({ dbPath: path.join(root, "lab.sqlite"), artifactsDir: root });
  try {
    fn(store);
  } finally {
    store.close();
    rmSync(root, { recursive: true, force: true });
  }
}

test("a campaign without an explicit sweep runs the refinement declared in the manifest", () => {
  withStore((store) => {
    store.syncDeclarativeCatalog([entry("demag-sphere-analytic")]);
    const values = (request: object) => {
      const campaign = store.createComparisonCampaign("demag-sphere-analytic", {
        variants: [entry("demag-sphere-analytic").default_variants![0]!],
        ...request,
      });
      return campaign.nodes.flatMap((n) => n.spec?.sweep_param_numeric ?? []).sort();
    };
    assert.deepEqual(values({}), [1, 1.2, 1.5, 2]);
    assert.deepEqual(
      values({ sweep_param_name: "s_k", sweep_points: [{ label: "1.1", value: 1.1 }] }),
      [1.1],
    );
  });
});

test("the catalog cannot carry other limits than the reviewed manifest", () => {
  const sphere = entry("demag-sphere-analytic");
  const files = { catalogFile: catalog.catalog_file };
  verifyCatalogEntryFiles(sphere, files);
  const loosened = sphere.assertions!.map((a) =>
    a.assertion_id === "n_demag_factor_finest" ? { ...a, atol: 0.5 } : a,
  ) as ScenarioAssertion[];
  assert.throws(
    () => verifyCatalogEntryFiles({ ...sphere, assertions: loosened }, files),
    /n_demag_factor_finest/,
  );
});

test("the same error passes on FEM and fails on FDM, and a coarse point does not release a sweep", () => {
  withStore((store) => {
    const commit = "a".repeat(40);
    store.createScenarioDraft({
      scenario_id: "lane-limits", title: "Lane limits", goal: "Judge each discretization by its own limit.",
      author: "test", mode: "solver_headless", target: "fullmag-solver", profile: "fullmag-solver",
      entrypoint_source: "import fullmag as fm\nstudy = fm.study('x')\n",
      steps: [{ step_id: "solve", action: "Solve." }],
      assertions: [
        { assertion_id: "ok", step_id: "solve", kind: "solver.completed" },
        { assertion_id: "mz", step_id: "solve", kind: "numeric.close",
          actual: { artifact: "observables.json", field: "mz_final" }, reference: { field: "mz_final" },
          expected_value: 1, norm: "abs", unit: "1", atol: 0.001, rtol: 0,
          discretization_limits: { fem: { atol: 0.01 } } },
      ],
    });
    const verdicts = (["fdm", "fem"] as const).map((discretization) => {
      const variant_id = `${discretization}-cpu-fp64`;
      const spec = { engine: "fullmag", variant_id, label: variant_id, discretization, device: "cpu",
        precision: "double", execution_mode: "strict", integrator: "rk4" } as const;
      const campaign = store.createComparisonCampaign("lane-limits", {
        include_mumax3_oracle: false, target_commit: commit, force_rerun: true,
        variants: [{ variant_id, label: variant_id, enabled: true, spec }],
      });
      const worker = {
        worker_id: `w-${discretization}`, worker_type: "runner-solver" as const,
        capabilities: ["python3", "fullmag", "fdm", "fem", "cpu", `${discretization}_cpu`],
        environment_ids: ["env-fullmag-solver"],
      };
      const claim = store.claimNextAttempt(worker);
      assert.ok(claim, `no attempt for ${discretization}: ${JSON.stringify(campaign.nodes)}`);
      const lease = { worker_id: worker.worker_id, lease_token: claim.lease_token, lease_generation: claim.lease_generation };
      store.uploadAttemptArtifact(claim.attempt_id, {
        ...lease, relative_path: "observables.json", content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify({ mz_final: 0.995 })).toString("base64"),
      });
      const done = store.completeAttempt(claim.attempt_id, {
        ...lease, status: "completed", resolved_profile: claim.requested_profile, executed_commit_sha: commit,
        target_execution_id: variant_id, solver_completed: true, solver_duration_ms: 1,
        resolved_lane: `${discretization}_cpu`, resolved_solver_spec: spec, fidelity_status: "verified",
      });
      const check = done.attempts[0]!.evidence?.find((e: { assertion_id: string }) => e.assertion_id === "mz");
      return check?.passed;
    });
    assert.deepEqual(verdicts, [false, true]);
    assert.equal(evaluateReleaseQualification(store, { gitCommit: commit }).ok, false);
  });
});
