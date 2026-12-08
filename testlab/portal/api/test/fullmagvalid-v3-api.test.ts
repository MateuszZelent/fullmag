import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { TestLabStore } from "@testlab/orchestration";

import { createPortalServer } from "../dist/index.js";

describe("FullMagValid v3 HTTP API: Planner Matrix, .mx3 Translation, Package Files, Campaigns, Convergence & Trends", () => {
  it("exposes planner capabilities, .mx3 translation, variant rendering, multi-file traversal guard, campaigns, convergence, trends, and dry-run criteria", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-v3-api-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "fmv.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    const server = createPortalServer({ store });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const { port } = server.address() as AddressInfo;
    const baseUrl = `http://127.0.0.1:${port}`;

    try {
      // 1. Planner capability matrix
      const capRes = await fetch(`${baseUrl}/api/planner/capabilities`);
      assert.equal(capRes.status, 200);
      const capBody = (await capRes.json()) as {
        capabilities: Array<{ cell_id: string; supported: boolean; reason: string }>;
      };
      assert.ok(capBody.capabilities.some((c) => c.cell_id === "fdm-cpu-fp32" && !c.supported));
      assert.ok(capBody.capabilities.some((c) => c.cell_id === "fdm-gpu-fp32" && c.supported));
      assert.ok(capBody.capabilities.some((c) => c.cell_id === "fem-gpu-fp64-robin" && c.supported));
      assert.ok(capBody.capabilities.some((c) => c.cell_id === "fem-gpu-fp32" && !c.supported));

      // 2. .mx3 translation + fidelity diagnostics
      const emptyMx3 = await fetch(`${baseUrl}/api/studies/translate-mx3`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ mx3_source: "   " }),
      });
      assert.equal(emptyMx3.status, 400);

      const mx3Source = [
        "SetGridsize(32, 32, 1)",
        "SetCellsize(4e-9, 4e-9, 4e-9)",
        "Msat = 800e3",
        "Ku1 = 5e5",
        "m = uniform(1, 0, 0.1)",
        "alpha = 1",
        "Run(1e-9)",
        "m = uniform(1, 0, 0.1)",
        "alpha = 0",
        "Run(1e-9)",
      ].join("\n");
      const trRes = await fetch(`${baseUrl}/api/studies/translate-mx3`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ mx3_source: mx3Source }),
      });
      assert.equal(trRes.status, 200);
      const trBody = (await trRes.json()) as {
        translation: {
          study_py: string;
          diagnostics: Array<{ symbol: string; line: number }>;
          fidelity_status: string;
        };
      };
      assert.equal(trBody.translation.fidelity_status, "warning");
      assert.equal(trBody.translation.diagnostics.length, 2);
      assert.match(trBody.translation.study_py, /FIDELITY FIX/);

      // 3. Variant plan preview (FDM + FEM Airbox + MuMax3 Oracle)
      const renderRes = await fetch(`${baseUrl}/api/studies/render-variants`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          study_py: trBody.translation.study_py,
          reference_mx3: mx3Source,
          include_mumax3_oracle: true,
          sweep_param_name: "dt",
          sweep_param_unit: "fs",
          sweep_points: [
            { label: "40fs", value: 40 },
            { label: "20fs", value: 20 },
          ],
          variants: [
            {
              variant_id: "fem-gpu-robin",
              label: "FEM GPU Poisson-Robin",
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
          ],
        }),
      });
      assert.equal(renderRes.status, 200);
      const renderBody = (await renderRes.json()) as {
        plan: { total_simulations: number; runnable_simulations: number; jobs: Array<{ effective_script: string }> };
      };
      assert.equal(renderBody.plan.total_simulations, 3); // 1 MuMax3 + 2 FEM sweep points
      assert.equal(renderBody.plan.runnable_simulations, 3);
      assert.match(renderBody.plan.jobs[1]!.effective_script, /FEM_AIRBOX_CONFIG/);

      // 4. Create multi-file study & verify file listing + path traversal defense
      const createRes = await fetch(`${baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "api-v3-study",
          title: "API v3 Study",
          goal: "Test v3 API flow",
          mode: "solver_headless",
          target: "fullmag-solver",
          profile: "fullmag-solver-cpu",
          evidence_tier: "legacy_compat",
          source_kind: "mx3",
          study_family: "anisotropy_energy",
          entrypoint_source: trBody.translation.study_py,
          package_files: {
            "reference.mx3": mx3Source,
            "variants/fem_gpu_robin.py": renderBody.plan.jobs[1]!.effective_script,
          },
          steps: [{ step_id: "s1", action: "Run study" }],
          assertions: [
            { assertion_id: "a_ok", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "energy_ratio",
              step_id: "s1",
              kind: "numeric.close",
              actual: { artifact: "observables.json", field: "energy_ratio_R" },
              reference: { field: "energy_ratio_R" },
              expected_value: 0,
              atol: 1e-6,
              rtol: 0,
              unit: "1",
            },
          ],
        }),
      });
      assert.equal(createRes.status, 201);
      const { scenario } = (await createRes.json()) as {
        scenario: { scenario_id: string; latest_version_id: string };
      };

      const filesListRes = await fetch(
        `${baseUrl}/api/versions/${encodeURIComponent(scenario.latest_version_id)}/files`,
      );
      assert.equal(filesListRes.status, 200);
      const filesList = (await filesListRes.json()) as { files: string[] };
      assert.ok(filesList.files.includes("reference.mx3"));
      assert.ok(filesList.files.includes("variants/fem_gpu_robin.py"));

      const fileReadRes = await fetch(
        `${baseUrl}/api/versions/${encodeURIComponent(scenario.latest_version_id)}/files/reference.mx3`,
      );
      assert.equal(fileReadRes.status, 200);
      assert.equal(fileReadRes.headers.get("x-content-type-options"), "nosniff");
      const filePayload = (await fileReadRes.json()) as { file: { content: string } };
      assert.match(filePayload.file.content, /SetGridsize/);

      const traversalRes = await fetch(
        `${baseUrl}/api/versions/${encodeURIComponent(scenario.latest_version_id)}/files/..%2F..%2Fetc%2Fpasswd`,
      );
      assert.equal(traversalRes.status, 400);

      // 5. Launch campaign via HTTP & query compare / convergence / checkout-trends / dry-run
      const campRes = await fetch(`${baseUrl}/api/studies/${scenario.scenario_id}/campaigns`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          title: "HTTP Campaign Test",
          target_commit: "c".repeat(40),
          variants: [
            {
              variant_id: "fdm-cpu-fp64",
              label: "FDM CPU FP64",
              enabled: true,
              spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
            },
          ],
        }),
      });
      assert.equal(campRes.status, 201);
      const { campaign } = (await campRes.json()) as {
        campaign: { campaign_id: string; run_ids: string[] };
      };
      assert.equal(campaign.run_ids.length, 1);

      const getCampRes = await fetch(`${baseUrl}/api/campaigns/${campaign.campaign_id}`);
      assert.equal(getCampRes.status, 200);

      const listCampRes = await fetch(`${baseUrl}/api/studies/${scenario.scenario_id}/campaigns`);
      assert.equal(listCampRes.status, 200);

      const cmpRes = await fetch(
        `${baseUrl}/api/studies/${scenario.scenario_id}/results/compare?campaign_id=${campaign.campaign_id}`,
      );
      assert.equal(cmpRes.status, 200);

      const convRes = await fetch(
        `${baseUrl}/api/studies/${scenario.scenario_id}/results/convergence?campaign_id=${campaign.campaign_id}`,
      );
      assert.equal(convRes.status, 200);

      const trendsRes = await fetch(
        `${baseUrl}/api/studies/${scenario.scenario_id}/checkout-trends`,
      );
      assert.equal(trendsRes.status, 200);

      const dryRes = await fetch(
        `${baseUrl}/api/studies/${scenario.scenario_id}/evaluate-draft-criteria`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            lab_run_id: campaign.run_ids[0],
            assertions: [],
          }),
        },
      );
      assert.equal(dryRes.status, 200);
    } finally {
      await new Promise<void>((resolve, reject) =>
        server.close((err) => (err ? reject(err) : resolve())),
      );
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("enforces github_oauth authentication on v3 study routes", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-v3-auth-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "fmv.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    const server = createPortalServer({
      store,
      authMode: "github_oauth",
      publicOrigin: "https://valid.example.test",
      githubOAuth: {
        clientId: "cid",
        clientSecret: "csec",
        repo: "owner/repo",
        sessionSecret: "0123456789abcdef0123456789abcdef",
        sessionTtlHours: 24,
        adminLogins: ["admin"],
      },
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const { port } = server.address() as AddressInfo;
    const baseUrl = `http://127.0.0.1:${port}`;
    try {
      const capRes = await fetch(`${baseUrl}/api/planner/capabilities`);
      assert.equal(capRes.status, 401);
      const trRes = await fetch(`${baseUrl}/api/studies/translate-mx3`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ mx3_source: "Run(1e-9)" }),
      });
      assert.equal(trRes.status, 401);
    } finally {
      await new Promise<void>((resolve, reject) =>
        server.close((err) => (err ? reject(err) : resolve())),
      );
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
