import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";

import { TestLabStore } from "@testlab/orchestration";

import { createPortalServer, loadDeclarativeCatalogFromFile } from "../dist/index.js";

const __testDirname = path.dirname(fileURLToPath(import.meta.url));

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
          translator_source?: string;
          study_py: string;
          fem_study_py?: string;
          diagnostics: Array<{ symbol?: string; line?: number; severity: string }>;
          fidelity_status: string;
        };
      };
      assert.equal(trBody.translation.translator_source, "fullmag_importer");
      assert.ok(
        !trBody.translation.diagnostics.some((d) => d.severity === "unsupported"),
        `unexpected unsupported diagnostics: ${JSON.stringify(trBody.translation.diagnostics)}`,
      );
      assert.match(trBody.translation.study_py, /body\.alpha = 1\.0[\s\S]*body\.alpha = 0\.0/);
      assert.ok(trBody.translation.fem_study_py, "expected fem_study_py from /api/studies/translate-mx3");
      assert.match(trBody.translation.fem_study_py!, /study\.engine\("fem"\)/);
      assert.match(trBody.translation.fem_study_py!, /study\.airbox\.auto\(True\)/);
      assert.match(trBody.translation.fem_study_py!, /(?:body|film)\.mesh\.auto\(True\)/);

      // Preserve saved manual airboxes and allow new variants to opt into automesh.
      const savedAirbox = {
        padding_factor: 3,
        boundary: "poisson_robin",
        hmax_nm: 6,
        growth_rate: 1.3,
      };
      const femSpec = {
        engine: "fullmag",
        discretization: "fem",
        device: "gpu",
        precision: "double",
        fem_demag: "poisson_robin",
      };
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
              spec: { ...femSpec, fem_airbox: { ...savedAirbox, mode: "auto" } },
            },
            {
              variant_id: "legacy-fem-airbox",
              label: "Saved FEM with manual airbox",
              enabled: true,
              spec: { ...femSpec, fem_airbox: savedAirbox },
            },
          ],
        }),
      });
      assert.equal(renderRes.status, 200);
      const renderBody = (await renderRes.json()) as {
        plan: { total_simulations: number; runnable_simulations: number; jobs: Array<{ effective_script: string }> };
      };
      assert.equal(renderBody.plan.total_simulations, 5); // 1 MuMax3 + 2 points per FEM variant
      assert.equal(renderBody.plan.runnable_simulations, 5);
      assert.match(renderBody.plan.jobs[1]!.effective_script, /study\.engine\("fem"\)/);
      assert.match(renderBody.plan.jobs[1]!.effective_script, /study\.universe\(mode="auto"\)/);
      assert.match(renderBody.plan.jobs[1]!.effective_script, /(?:body|film)\.mesh\.auto\(True\)/);
      assert.match(renderBody.plan.jobs[1]!.effective_script, /study\.airbox\.auto\(True\)/);
      assert.doesNotMatch(renderBody.plan.jobs[1]!.effective_script, /study\.build_domain_mesh\(/);
      const legacyScript = renderBody.plan.jobs[3]!.effective_script;
      assert.match(legacyScript, /study\.universe\.mesh\(/);
      assert.match(legacyScript, /growth_rate=1\.3/);
      assert.doesNotMatch(legacyScript, /airbox\.auto|mesh\.auto/);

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
      for (const [version, expected] of [[scenario.latest_version_id, [campaign.campaign_id]], ["absent", []]] as const) {
        const filtered = await fetch(
          `${baseUrl}/api/studies/${scenario.scenario_id}/campaigns?limit=1&version_id=${encodeURIComponent(version)}`,
        );
        assert.equal(filtered.status, 200);
        const body = await filtered.json() as { campaigns: { campaign_id: string }[] };
        assert.deepEqual(body.campaigns.map(c => c.campaign_id), expected);
      }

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

  it("universally loads canonical reference benchmark packages via catalog sync and serves files via GET /api/versions/:id/files", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-v3-catalog-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "fmv.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    const catalogPath = path.resolve(__testDirname, "../../../catalog/repo-suites.json");
    const entries = loadDeclarativeCatalogFromFile(catalogPath);
    const firstSync = store.syncDeclarativeCatalog(entries);
    assert.ok(firstSync.created >= 10);

    // Re-syncing the exact same catalog must be strictly idempotent (zero duplicate versions).
    const secondSync = store.syncDeclarativeCatalog(entries);
    assert.equal(secondSync.created, 0);
    assert.equal(secondSync.updated, 0);
    assert.equal(secondSync.unchanged, entries.length);

    const server = createPortalServer({ store, catalogEntries: entries });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const { port } = server.address() as AddressInfo;
    const baseUrl = `http://127.0.0.1:${port}`;

    try {
      // 1. Verify anisenergy-parity-convergence metadata, default_variants, and package files
      const anisRes = await fetch(`${baseUrl}/api/scenarios/anisenergy-parity-convergence`);
      assert.equal(anisRes.status, 200);
      const anisBody = (await anisRes.json()) as {
        scenario: {
          scenario_id: string;
          status: string;
          source_kind?: string;
          study_family?: string | null;
          latest_version_id: string;
          latest_version: {
            default_variants?: Array<{
              variant_id: string;
              spec: {
                discretization?: string;
                device: string;
                precision: string;
                fem_demag?: string;
                fem_airbox?: { boundary: string; padding_factor: number };
              };
            }>;
          };
        };
      };
      assert.equal(anisBody.scenario.status, "active");
      assert.equal(anisBody.scenario.source_kind, "mx3");
      assert.equal(anisBody.scenario.study_family, "anisotropy_energy");
      const anisVariants = anisBody.scenario.latest_version.default_variants ?? [];
      assert.equal(anisVariants.length, 5);
      assert.ok(anisVariants.some((v) => v.variant_id === "fdm-cpu-fp64" && v.spec.device === "cpu" && v.spec.precision === "double"));
      assert.ok(anisVariants.some((v) => v.variant_id === "fdm-gpu-fp64" && v.spec.device === "gpu" && v.spec.precision === "double"));
      assert.ok(anisVariants.some((v) => v.variant_id === "fdm-gpu-fp32" && v.spec.device === "gpu" && v.spec.precision === "single"));
      for (const device of ["cpu", "gpu"]) {
        const variant = anisVariants.find((v) => v.variant_id === `fem-${device}-fp64`);
        assert.equal(variant?.spec.discretization, "fem");
        assert.equal(variant?.spec.device, device);
        assert.equal(variant?.spec.precision, "double");
        assert.ok(!variant?.spec.fem_demag && !variant?.spec.fem_airbox);
      }

      const anisFilesRes = await fetch(
        `${baseUrl}/api/versions/${encodeURIComponent(anisBody.scenario.latest_version_id)}/files`,
      );
      assert.equal(anisFilesRes.status, 200);
      const anisFilesBody = (await anisFilesRes.json()) as { files: string[] };
      assert.ok(anisFilesBody.files.includes("reference.mx3"));
      assert.ok(anisFilesBody.files.includes("scenario.py"));
      assert.ok(anisFilesBody.files.includes("scenario.yaml"));

      const anisMx3Res = await fetch(
        `${baseUrl}/api/versions/${encodeURIComponent(anisBody.scenario.latest_version_id)}/files/reference.mx3`,
      );
      assert.equal(anisMx3Res.status, 200);
      const anisMx3Body = (await anisMx3Res.json()) as { file: { content: string } };
      assert.match(anisMx3Body.file.content, /SetGridsize\(32,\s*10,\s*2\)/i);
      assert.match(anisMx3Body.file.content, /SetCellsize\(1e-9,\s*2e-9,\s*3e-9\)/i);
      assert.match(anisMx3Body.file.content, /expect\("energy_ratio_R",\s*abs\(dE0\/dE1\),\s*0,\s*1e-6\)/);

      const anisPyRes = await fetch(
        `${baseUrl}/api/versions/${encodeURIComponent(anisBody.scenario.latest_version_id)}/files/scenario.py`,
      );
      assert.equal(anisPyRes.status, 200);
      const anisPyBody = (await anisPyRes.json()) as { file: { content: string } };
      assert.match(anisPyBody.file.content, /import fullmag as fm/);
      assert.match(anisPyBody.file.content, /study = fm\.study\("anisenergy_parity_convergence"\)/);
      assert.match(anisPyBody.file.content, /study\.device\("auto", precision="double"\)/);
      assert.match(anisPyBody.file.content, /film\.alpha = 1\.0/);
      assert.match(anisPyBody.file.content, /film\.alpha = 0\.0/);
      assert.match(anisPyBody.file.content, /study\.stages\.add_run\(/);
      assert.doesNotMatch(anisPyBody.file.content, /from fullmagvalid_harness import/);

      // 2. Verify regional-exchange-spatial-convergence metadata, default_variants, and package files
      const regRes = await fetch(`${baseUrl}/api/scenarios/regional-exchange-spatial-convergence`);
      assert.equal(regRes.status, 200);
      const regBody = (await regRes.json()) as {
        scenario: {
          scenario_id: string;
          status: string;
          source_kind?: string;
          study_family?: string | null;
          latest_version_id: string;
          latest_version: {
            default_variants?: Array<{ variant_id: string }>;
          };
        };
      };
      assert.equal(regBody.scenario.status, "active");
      assert.equal(regBody.scenario.source_kind, "fullmag_python");
      assert.equal(regBody.scenario.study_family, "exchange_convergence");
      // Fullmag rejects FP32 on the GPU with periodic axes, so the rod declares that lane disabled.
      assert.deepEqual(regBody.scenario.latest_version.default_variants,
        anisVariants?.map(v => v.variant_id === "fdm-gpu-fp32" ? { ...v, enabled: false } : v));
      for (const study of [anisBody.scenario, regBody.scenario]) {
        const submission = await fetch(`${baseUrl}/api/studies/${study.scenario_id}/campaigns`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            version_id: study.latest_version_id, target_commit: "d".repeat(40),
            variants: study.latest_version.default_variants,
          }),
        });
        assert.equal(submission.status, 201, submission.ok ? undefined : await submission.text());
        const { campaign } = await submission.json() as { campaign: { run_ids: string[] } };
        // The rod manifest declares a three-point sweep, so its four enabled variants run once per point.
        assert.equal(campaign.run_ids.length, study === regBody.scenario ? 12 : 5);
        const queued = campaign.run_ids.map(id => store.getRun(id)!.requested_solver_spec!);
        const fem = queued.filter(spec => spec.discretization === "fem");
        assert.deepEqual(new Set(fem.map(spec => spec.device)), new Set(["cpu", "gpu"]));
        for (const spec of fem) {
          assert.equal(spec.fem_demag, null);
          assert.equal(spec.fem_airbox, null);
          assert.equal(spec.precision, "double");
          const file = store.readVersionPackageFile(study.latest_version_id, spec.script_path!);
          assert.match(file!.content, /study\.disable_demag\(\)/);
          assert.doesNotMatch(file!.content, /study\.(?:airbox\.auto|fem_demag_solver)\(/);
          assert.equal(/study\.universe\(/.test(file!.content), study === regBody.scenario);
        }
      }

      const regFilesRes = await fetch(
        `${baseUrl}/api/versions/${encodeURIComponent(regBody.scenario.latest_version_id)}/files`,
      );
      assert.equal(regFilesRes.status, 200);
      const regFilesBody = (await regFilesRes.json()) as { files: string[] };
      assert.ok(regFilesBody.files.includes("scenario.py"));
      assert.ok(regFilesBody.files.includes("observables.py"));
      assert.ok(regFilesBody.files.includes("scenario.yaml"));

      const regPyRes = await fetch(
        `${baseUrl}/api/versions/${encodeURIComponent(regBody.scenario.latest_version_id)}/files/scenario.py`,
      );
      assert.equal(regPyRes.status, 200);
      const regPyBody = (await regPyRes.json()) as { file: { content: string } };
      assert.match(regPyBody.file.content, /import fullmag as fm/);
      assert.match(regPyBody.file.content, /study = fm\.study\("regional_exchange_spatial_convergence"\)/);
      assert.match(regPyBody.file.content, /rod\.add_region\(\s*"right_half",/);
      assert.match(regPyBody.file.content, /right_half\.material\.Ms = MS2/);
      assert.match(regPyBody.file.content, /right_half\.material\.Aex = A2/);
      assert.doesNotMatch(regPyBody.file.content, /def compute_observables/);
      assert.doesNotMatch(regPyBody.file.content, /from fullmagvalid_harness import/);

      const regObsRes = await fetch(
        `${baseUrl}/api/versions/${encodeURIComponent(regBody.scenario.latest_version_id)}/files/observables.py`,
      );
      assert.equal(regObsRes.status, 200);
      const regObsBody = (await regObsRes.json()) as { file: { content: string } };
      assert.match(regObsBody.file.content, /def compute_observables\(/);
      assert.match(regObsBody.file.content, /energy_relative/);
      assert.match(regObsBody.file.content, /field_relative_l2/);
      assert.match(regObsBody.file.content, /amplitude_relative/);
      assert.match(regObsBody.file.content, /_fem_quadrature/);
      assert.match(regObsBody.file.content, /mode_shape/);

      // 3. Verify 100% universality for any arbitrary scenario directory (including nested variants/*.py & symlink rejection)
      const customRoot = mkdtempSync(path.join(os.tmpdir(), "fmv-v3-universal-"));
      try {
        const customCatalogDir = path.join(customRoot, "catalog");
        const customScenariosDir = path.join(customRoot, "adapters", "fullmag-scenarios");
        const customScenarioDir = path.join(customScenariosDir, "arbitrary-custom-study");
        mkdirSync(customCatalogDir, { recursive: true });
        mkdirSync(path.join(customScenarioDir, "variants"), { recursive: true });

        writeFileSync(path.join(customScenarioDir, "reference.mx3"), "SetGridsize(8, 8, 1)\nRun(1e-10)\n", "utf8");
        writeFileSync(path.join(customScenarioDir, "scenario.py"), "print('arbitrary universal study')\n", "utf8");
        writeFileSync(path.join(customScenarioDir, "variants", "fem_custom.py"), "# custom fem variant\n", "utf8");
        writeFileSync(
          path.join(customScenarioDir, "scenario.yaml"),
          [
            "schema_version: testlab/v1",
            "scenario_id: arbitrary-custom-study",
            "title: Arbitrary Custom Study",
            "goal: Verify universal directory loading works for any scenario_id.",
            "mode: solver_headless",
            "entrypoint: scenario.py",
            "target: fullmag-solver",
            "profile: fullmag-solver-cpu",
            "timeout_s: 300",
            "inputs: []",
            "steps:",
            "  - step_id: s1",
            "    action: Run custom study",
            "assertions:",
            "  - assertion_id: ok",
            "    step_id: s1",
            "    kind: solver.completed",
            "  - assertion_id: metric_check",
            "    step_id: s1",
            "    kind: numeric.close",
            "    actual:",
            "      artifact: observables.json",
            "      field: energy_ratio_R",
            "    reference:",
            "      field: energy_ratio_R",
            "    expected_value: 0",
            '    unit: "1"',
            "    atol: 1e-6",
            "    rtol: 0",
            "",
          ].join("\n"),
          "utf8",
        );
        // Create an outside secret file and a symlink inside the scenario dir that must be ignored!
        const outsideFile = path.join(customRoot, "secret.txt");
        writeFileSync(outsideFile, "DO_NOT_LOAD\n", "utf8");
        symlinkSync(outsideFile, path.join(customScenarioDir, "escaped_link.txt"));

        const customCatalogFile = path.join(customCatalogDir, "repo-suites.json");
        writeFileSync(
          customCatalogFile,
          JSON.stringify({
            schema_version: "fullmagvalid/catalog-v1",
            scenarios: [
              {
                scenario_id: "arbitrary-custom-study",
                title: "Arbitrary Custom Study",
                goal: "Verify universal directory loading works for any scenario_id.",
                mode: "solver_headless",
                target: "fullmag-solver",
                profile: "fullmag-solver-cpu",
                test_level: "physics_validation",
                purposes: ["regression"],
                product_area: "fdm",
                evidence_tier: "runtime_solver",
                execution_adapter: "fullmag_solver",
                source_kind: "mx3",
                study_family: "custom_family",
                steps: [{ step_id: "s1", action: "Run custom study" }],
                assertions: [
            { assertion_id: "ok", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "metric_check",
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
              },
            ],
          }),
          "utf8",
        );

        const loadedCustom = loadDeclarativeCatalogFromFile(customCatalogFile);
        assert.equal(loadedCustom.length, 1);
        const item = loadedCustom[0]!;
        assert.equal(item.source_kind, "mx3");
        assert.equal(item.study_family, "custom_family");
        assert.equal(item.entrypoint_source, "print('arbitrary universal study')\n");
        assert.equal(item.package_files?.["reference.mx3"], "SetGridsize(8, 8, 1)\nRun(1e-10)\n");
        assert.equal(item.package_files?.["variants/fem_custom.py"], "# custom fem variant\n");
        assert.equal(item.package_files?.["escaped_link.txt"], undefined);
      } finally {
        rmSync(customRoot, { recursive: true, force: true });
      }
    } finally {
      await new Promise<void>((resolve, reject) =>
        server.close((err) => (err ? reject(err) : resolve())),
      );
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("returns HTTP 400 on malformed v3 payloads, avoids double URL decoding 500s, defaults study render-variants, and preserves target_dirty & campaign idempotency", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-v3-api-hardening-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "fmv.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    const server = createPortalServer({ store });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const { port } = server.address() as AddressInfo;
    const baseUrl = `http://127.0.0.1:${port}`;

    try {
      // Seed a study with reference.mx3 + default_variants
      const createRes = await fetch(`${baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "api-hardening-study",
          title: "API Hardening Study",
          goal: "Verify strict HTTP 400 validation, single URL decoding, target_dirty, and idempotency.",
          mode: "solver_headless",
          target: "fullmag-solver",
          profile: "fullmag-solver-cpu",
          evidence_tier: "legacy_compat",
          source_kind: "mx3",
          entrypoint_source: "print('saved scenario py')\n",
          package_files: {
            "reference.mx3": "SetGridsize(16, 16, 1)\nRun(1e-9)\n",
          },
          default_variants: [
            {
              variant_id: "fdm-cpu-fp64",
              label: "FDM CPU FP64",
              enabled: true,
              spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
            },
          ],
          steps: [{ step_id: "s1", action: "Run study" }],
          assertions: [
            { assertion_id: "ok", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "metric_check",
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

      // 1. Malformed bodies MUST return 400 (NEVER 500 TypeError)
      const badRender1 = await fetch(`${baseUrl}/api/studies/render-variants`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({}),
      });
      assert.equal(badRender1.status, 400);

      const badRender2 = await fetch(`${baseUrl}/api/studies/render-variants`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ study_py: "print(1)", variants: "not-an-array" }),
      });
      assert.equal(badRender2.status, 400);

      const badStudyRender = await fetch(`${baseUrl}/api/studies/api-hardening-study/render-variants`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ variants: [123] }),
      });
      assert.equal(badStudyRender.status, 400);

      const badCamp = await fetch(`${baseUrl}/api/studies/api-hardening-study/campaigns`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ variants: "not-an-array" }),
      });
      assert.equal(badCamp.status, 400);

      const badDry1 = await fetch(`${baseUrl}/api/studies/api-hardening-study/evaluate-draft-criteria`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ lab_run_id: "run_x", assertions: "bad" }),
      });
      assert.equal(badDry1.status, 400);

      const badDry2 = await fetch(`${baseUrl}/api/studies/api-hardening-study/evaluate-draft-criteria`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ assertions: [] }),
      });
      assert.equal(badDry2.status, 400);

      // 2. Single URL decoding: literal encoded '%' must not throw 500; malformed '%' returns 400
      const literalPctRes = await fetch(`${baseUrl}/api/studies/study%251/campaigns`);
      assert.equal(literalPctRes.status, 200);
      const badPctRes = await fetch(`${baseUrl}/api/studies/%ZZ/campaigns`);
      assert.equal(badPctRes.status, 400);

      // 3. POST /api/studies/:id/render-variants defaults omitted study_py, reference_mx3 & variants from latest_version
      const defaultedRenderRes = await fetch(
        `${baseUrl}/api/studies/api-hardening-study/render-variants`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ include_mumax3_oracle: true }),
        },
      );
      assert.equal(defaultedRenderRes.status, 200);
      const defaultedBody = (await defaultedRenderRes.json()) as {
        plan: { total_simulations: number; jobs: Array<{ effective_script: string }> };
      };
      assert.equal(defaultedBody.plan.total_simulations, 2); // 1 oracle (reference.mx3) + 1 default_variant (scenario.py)
      assert.match(defaultedBody.plan.jobs[0]!.effective_script, /SetGridsize\(16, 16, 1\)/);
      assert.match(defaultedBody.plan.jobs[1]!.effective_script, /saved scenario py/);

      // 4. target_dirty & Idempotency-Key propagation via HTTP POST /api/studies/:id/campaigns
      const campReqBody = JSON.stringify({
        title: "Dirty Idempotent HTTP Campaign",
        target_commit: "d".repeat(40),
        target_dirty: true,
        variants: [
          {
            variant_id: "fdm-cpu-fp64",
            label: "FDM CPU FP64",
            enabled: true,
            spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
          },
        ],
      });
      const firstCampRes = await fetch(`${baseUrl}/api/studies/api-hardening-study/campaigns`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "Idempotency-Key": "http-camp-idem-1",
        },
        body: campReqBody,
      });
      assert.equal(firstCampRes.status, 201);
      const firstCampBody = (await firstCampRes.json()) as {
        campaign: { campaign_id: string; target_dirty: boolean; run_ids: string[] };
      };
      assert.equal(firstCampBody.campaign.target_dirty, true);
      assert.equal(firstCampBody.campaign.run_ids.length, 1);

      const childRun = store.getRun(firstCampBody.campaign.run_ids[0]!);
      assert.equal(childRun?.target_dirty, true);

      // Replay with same Idempotency-Key must return exact same campaign without creating duplicate child runs
      const runsCountBeforeReplay = store.listRuns().length;
      const replayCampRes = await fetch(`${baseUrl}/api/studies/api-hardening-study/campaigns`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "Idempotency-Key": "http-camp-idem-1",
        },
        body: campReqBody,
      });
      assert.equal(replayCampRes.status, 201);
      const replayCampBody = (await replayCampRes.json()) as {
        campaign: { campaign_id: string; run_ids: string[] };
      };
      assert.equal(replayCampBody.campaign.campaign_id, firstCampBody.campaign.campaign_id);
      assert.deepEqual(replayCampBody.campaign.run_ids, firstCampBody.campaign.run_ids);
      assert.equal(store.listRuns().length, runsCountBeforeReplay);
    } finally {
      await new Promise<void>((resolve, reject) =>
        server.close((err) => (err ? reject(err) : resolve())),
      );
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("exposes GET /api/studies/:id/oracle-reference and rejects campaigns disabling MuMax3 Oracle on parity.close studies", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "testlab-api-oracle-ref-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "testlab.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    const server = createPortalServer({ store });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const { port } = server.address() as AddressInfo;
    const baseUrl = `http://127.0.0.1:${port}`;

    try {
      const createRes = await fetch(`${baseUrl}/api/scenarios`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "api-oracle-ref-study",
          title: "API Oracle Reference Study",
          goal: "Verify oracle-reference endpoint and campaign oracle guard.",
          mode: "solver_headless",
          target: "fullmag-solver",
          profile: "fullmag-solver-cpu",
          source_kind: "mx3",
          study_family: "relaxation",
          evidence_tier: "legacy_compat",
          entrypoint_source: "print('fullmag')\n",
          package_files: {
            "reference.mx3": "SetGridsize(8, 8, 1)\nSetCellsize(4e-9, 4e-9, 4e-9)\nRelax()\n",
          },
          steps: [{ step_id: "s1", action: "Run study" }],
          assertions: [
            { assertion_id: "solver_ok", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "mx_oracle",
              step_id: "s1",
              kind: "parity.close",
              actual: { artifact: "observables.json", field: "mx_final" },
              baseline: { source: "oracle_mumax3", field: "mx_final" },
              atol: 1e-3,
              rtol: 0,
              unit: "1",
            },
          ],
        }),
      });
      assert.equal(createRes.status, 201);

      const refRes = await fetch(`${baseUrl}/api/studies/api-oracle-ref-study/oracle-reference`);
      assert.equal(refRes.status, 200);
      const refBody = (await refRes.json()) as {
        found: boolean;
        script_sha256: string | null;
        observables: Record<string, number>;
        observable_artifact: { path: string; sha256: string } | null;
      };
      assert.equal(refBody.found, false);
      assert.ok(refBody.script_sha256 && refBody.script_sha256.length === 64);
      assert.deepEqual(refBody.observables, {});
      assert.equal(refBody.observable_artifact, null);

      // Disabling MuMax3 Oracle on a parity.close (oracle_mumax3) scenario must return 400
      const blockedCampRes = await fetch(`${baseUrl}/api/studies/api-oracle-ref-study/campaigns`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          title: "No Oracle Allowed",
          include_mumax3_oracle: false,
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
      assert.equal(blockedCampRes.status, 400);
    } finally {
      await new Promise<void>((resolve, reject) =>
        server.close((err) => (err ? reject(err) : resolve())),
      );
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
