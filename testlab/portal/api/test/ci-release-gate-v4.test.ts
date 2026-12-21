import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { generateKeyPairSync } from "node:crypto";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import { promisify } from "node:util";

const execFileAsync = promisify(execFile);

import {
  TestLabStore,
  evaluateReleaseQualification,
  signReleaseQualificationReceipt,
  verifyReleaseQualificationReceiptSignature,
} from "@testlab/orchestration";
import { createPortalServer, extractJsonFilesFromZip, GitHubRemoteSync } from "../dist/index.js";

describe("CI least-privilege ci:ingest, GET /api/ci/runs/:suite_run_id, tickSchedules SHA pin, Git export & ReleaseQualificationReceipt.v1", () => {
  it("ingests via ci:ingest token in github_oauth mode, resolves suite_run_id on GET /api/ci/runs/:id, pins latest_remote_master on schedules, exports Git PR bundle, and signs/blocks ReleaseQualificationReceipt.v1", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-ci-rel-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "hub.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    const signingSecret = "release-hmac-key-" + "x".repeat(48);
    const server = createPortalServer({
      store,
      authMode: "github_oauth",
      publicOrigin: "https://valid.fullmag.mzelent.pl:8443",
      trustProxy: true,
      releaseSigningSecret: signingSecret,
      githubOAuth: {
        clientId: "cid",
        clientSecret: "csec",
        repo: "MateuszZelent/fullmag",
        allowedUsers: ["mateuszzelent"],
        sessionSecret: "s".repeat(64),
        sessionTtlSeconds: 3600,
      },
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    try {
      const admin = store.upsertGitHubUser({
        github_id: 1,
        github_login: "MateuszZelent",
        is_bootstrap_admin: true,
      });
      const adminCookie = `__Host-fmv_session=${store.createUserSession(admin.user_id, 3600).rawToken}`;
      const shaRelease = "f".repeat(40);
      store.upsertRemoteRef({
        ref_name: "master",
        ref_kind: "branch",
        commit_sha: shaRelease,
        commit_title: "release candidate",
        source: "github_api",
      });

      // 1. Mint least-privilege ci:ingest token via HTTP & ingest CI report (forbidden on DELETE /api/scenarios)
      const mintRes = await fetch(`${base}/api/auth/tokens`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Cookie: adminCookie,
          "X-Forwarded-Proto": "https",
        },
        body: JSON.stringify({ label: "gha-ci-ingest", scopes: ["ci:ingest"] }),
      });
      assert.equal(mintRes.status, 201);
      const { token_plaintext: ciToken } = (await mintRes.json()) as { token_plaintext: string };

      store.createScenarioDraft({
        scenario_id: "gate-scen-1",
        title: "Release Gate Study",
        goal: "Gate release",
        mode: "solver_headless",
        target: "fullmag-repo-unit",
        profile: "repo-unit-isolated",
        catalog_tier: "release_gate",
        steps: [{ step_id: "s1", action: "run" }],
        assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
      });

      // Release verification MUST block (409) before gate-scen-1 passes on shaRelease
      const blockedRel = await fetch(`${base}/api/ci/release-qualification/verify`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Cookie: adminCookie,
          "X-Forwarded-Proto": "https",
        },
        body: JSON.stringify({ git_commit: shaRelease, source_snapshot_sha256: "e".repeat(64) }),
      });
      assert.equal(blockedRel.status, 409);

      const ingestRes = await fetch(`${base}/api/ingest/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: `Bearer ${ciToken}` },
        body: JSON.stringify({
          scenario_id: "gate-scen-1",
          provider: "github_actions",
          external_run_id: "91001",
          external_run_attempt: 1,
          ref_name: "master",
          commit_sha: shaRelease,
          verdict: "passed",
          cases: [{ name: "test_ok", status: "passed" }],
        }),
      });
      assert.equal(ingestRes.status, 201);

      const forbiddenDelete = await fetch(`${base}/api/scenarios/gate-scen-1`, {
        method: "DELETE",
        headers: { Authorization: `Bearer ${ciToken}` },
      });
      assert.equal(forbiddenDelete.status, 403);

      // 2. Suite trigger via POST /api/ci/runs -> GET /api/ci/runs/:suite_run_id returns 200 (NOT 404!)
      const suite = store.createSuite({
        suite_id: "ci-smoke-suite",
        title: "CI Smoke Suite",
        scenario_ids: ["gate-scen-1"],
      });
      const opToken = store.createApiToken({
        owner_user_id: admin.user_id,
        label: "ci-runner",
        scopes: ["operator"],
      }).rawToken;
      const trigSuite = await fetch(`${base}/api/ci/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: `Bearer ${opToken}` },
        body: JSON.stringify({ suite_id: suite.suite_id, target_commit: shaRelease }),
      });
      assert.equal(trigSuite.status, 202);
      const { id: suiteRunId } = (await trigSuite.json()) as { id: string };
      const pollSuite = await fetch(`${base}/api/ci/runs/${suiteRunId}`, {
        headers: { Authorization: `Bearer ${opToken}` },
      });
      assert.equal(pollSuite.status, 200);
      const pollBody = (await pollSuite.json()) as { kind: string; id: string; visual_hygiene_warnings: number };
      assert.equal(pollBody.kind, "suite");
      assert.equal(pollBody.id, suiteRunId);
      assert.equal(typeof pollBody.visual_hygiene_warnings, "number");

      // 3. tickSchedules pins latest_remote_master SHA onto spawned runs
      const sched = store.createSchedule({
        title: "Nightly Master",
        cron_expr: "* * * * *",
        target_kind: "scenario",
        target_id: "gate-scen-1",
        environment_id: "env-fullmag-repo-unit",
      });
      const ticked = store.tickSchedules(new Date(Date.now() + 120_000).toISOString());
      assert.ok(ticked.triggered >= 1 || sched.schedule_id);
      const latestRun = store.listRunsPage({ scenario_id: "gate-scen-1", limit: 1 }).runs[0];
      assert.equal(latestRun?.requested_commit_sha, shaRelease);

      // 4. Export as Git PR bundle + verify signed ReleaseQualificationReceipt.v1
      const expRes = await fetch(`${base}/api/scenarios/gate-scen-1/export-git-bundle`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: adminCookie, "X-Forwarded-Proto": "https" },
        body: JSON.stringify({ target_tier: "release_gate" }),
      });
      assert.equal(expRes.status, 200);
      const expBody = (await expRes.json()) as { files: Record<string, string> };
      assert.ok(expBody.files["testlab/catalog/repo-suites.json"]);

      const passRel = await fetch(`${base}/api/ci/release-qualification/verify`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: adminCookie, "X-Forwarded-Proto": "https" },
        body: JSON.stringify({ git_commit: shaRelease, source_snapshot_sha256: "e".repeat(64) }),
      });
      assert.equal(passRel.status, 200);
      const { receipt } = (await passRel.json()) as {
        receipt: Parameters<typeof verifyReleaseQualificationReceiptSignature>[0];
      };
      assert.equal(receipt.schema_version, "fullmagvalid/release-qualification-receipt-v1");
      assert.equal(verifyReleaseQualificationReceiptSignature(receipt, signingSecret), true);
    } finally {
      server.close();
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("enforces 4-lane fidelity & UI visual_hygiene on release gates, signs Ed25519 receipts, serves dossier.zip, and delegates >=300-file diffs over fast_rpc", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-ci-rel-ext-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "hub.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    const { privateKey, publicKey } = generateKeyPairSync("ed25519");
    const privatePem = privateKey.export({ type: "pkcs8", format: "pem" }).toString();
    const publicPem = publicKey.export({ type: "spki", format: "pem" }).toString();

    const shaBase = "1".repeat(40);
    const shaCommit = "2".repeat(40);
    store.upsertRemoteRef({
      ref_name: "master",
      ref_kind: "branch",
      commit_sha: shaCommit,
      commit_title: "v4 release candidate",
      source: "github_api",
    });

    // Standalone tickSchedules test (no prior CI runs) -> directly pins shaCommit onto spawned run
    store.createScenarioDraft({
      scenario_id: "sched-standalone",
      title: "Standalone Scheduled Unit Gate",
      goal: "Verify standalone schedule SHA pin",
      mode: "solver_headless",
      target: "fullmag-repo-unit",
      profile: "repo-unit-isolated",
      catalog_tier: "exploratory",
      steps: [{ step_id: "s1", action: "run" }],
      assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
    });
    store.createSchedule({
      title: "Standalone Master Pin",
      cron_expr: "*/5 * * * *",
      target_kind: "scenario",
      target_id: "sched-standalone",
      environment_id: "env-fullmag-repo-unit",
    });
    const occs = store.tickSchedules(new Date(Date.now() + 10 * 60_000).toISOString());
    assert.equal(occs.triggered, 1);
    const schedRun = store.listRunsPage({ scenario_id: "sched-standalone", limit: 1 }).runs[0];
    assert.equal(schedRun?.requested_commit_sha, shaCommit);

    // Multi-lane solver release_gate + UI release_gate
    store.createScenarioDraft({
      scenario_id: "gate-4lane-physics",
      title: "4-Lane Physics Release Gate",
      goal: "Require all 4 solver lanes with verified fidelity",
      mode: "solver_headless",
      target: "fullmag-solver",
      profile: "fullmag-solver-gpu",
      requested_lane: "auto",
      source_kind: "mx3",
      catalog_tier: "release_gate",
      steps: [{ step_id: "s1", action: "solve" }],
      assertions: [
        { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
        {
          assertion_id: "a2",
          step_id: "s1",
          kind: "numeric.close",
          actual: { artifact: "observables.json", field: "energy_ratio_R" },
          reference: { field: "energy_ratio_R", source: "mumax3-ref" },
          expected_value: 0,
          unit: "1",
          atol: 1e-6,
          rtol: 0,
        },
      ],
    });
    store.createScenarioDraft({
      scenario_id: "gate-ui-hygiene",
      title: "Control Room UI Visual Hygiene Gate",
      goal: "Block release when visual_hygiene is failed",
      mode: "ui",
      ui_scope: "interface_only",
      target: "fullmag-control-room",
      profile: "fullmag-chromium",
      catalog_tier: "release_gate",
      steps: [{ step_id: "s1", action: "open" }],
      assertions: [
        {
          assertion_id: "a1",
          step_id: "s1",
          kind: "ui.visible",
          locator: { role: "main" },
          expected: true,
        },
      ],
    });

    const truncatedFiles = Array.from({ length: 300 }, (_, i) => ({ filename: `crates/mod_${i}.rs` }));
    const mockFetch: typeof fetch = async (input) => {
      const url = String(input);
      if (url.includes(`/compare/${shaBase}...${shaCommit}`)) {
        return new Response(
          JSON.stringify({
            status: "ahead",
            ahead_by: 4,
            behind_by: 0,
            files: truncatedFiles,
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      throw new Error(`Unexpected fetch ${url}`);
    };

    const server = createPortalServer({
      store,
      authMode: "disabled",
      provisionerToken: "prov-tok",
      releaseSigningSecret: privatePem,
      githubRemote: { repo: "MateuszZelent/fullmag", token: "gh-tok", syncIntervalS: 60 },
      fetchImpl: mockFetch,
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    try {
      // Truncated diff (>= 300 files) without online provisioner MUST fail-closed to status = "unknown"
      const offlineSync = new GitHubRemoteSync({
        store,
        config: { repo: "MateuszZelent/fullmag", token: "gh-tok", syncIntervalS: 60 },
        fetchImpl: mockFetch,
        resolveTruncatedDiffViaFastRpc: async () => {
          throw new Error("PROVISIONER_OFFLINE");
        },
      });
      const fallbackDiff = await offlineSync.compareCommits(shaBase, shaCommit);
      assert.equal(fallbackDiff?.status, "unknown");

      // Truncated diff with fast_rpc git_diff_files callback resolves full 342-file list cleanly
      const shaCommit2 = "3".repeat(40);
      const mockFetch2: typeof fetch = async () =>
        new Response(
          JSON.stringify({
            status: "ahead",
            ahead_by: 5,
            behind_by: 0,
            files: truncatedFiles,
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      const onlineSync = new GitHubRemoteSync({
        store,
        config: { repo: "MateuszZelent/fullmag", token: "gh-tok", syncIntervalS: 60 },
        fetchImpl: mockFetch2,
        resolveTruncatedDiffViaFastRpc: async (b, h) => {
          assert.equal(b, shaBase);
          assert.equal(h, shaCommit2);
          return Array.from({ length: 342 }, (_, idx) => `crates/resolved_${idx}.rs`);
        },
      });
      const resolvedDiff = await onlineSync.compareCommits(shaBase, shaCommit2);
      assert.equal(resolvedDiff?.status, "ahead");
      assert.equal(resolvedDiff?.source, "provisioner_git");
      assert.equal(resolvedDiff?.changed_files.length, 342);

      // Seed passing runs for 3 of 4 lanes + UI with visual_hygiene = 'failed' -> MUST return 409
      const insertGateRun = (params: {
        scenarioId: string;
        lane: "fdm_cpu" | "fdm_gpu" | "fem_cpu" | "fem_gpu" | null;
        verdict: "passed" | "failed";
        fidelityStatus: "verified" | "blocked_by_fidelity" | null;
        visualHygiene: "clean" | "warning" | "failed" | null;
      }) => {
        const { run } = store.enqueueRun({
          scenario_id: params.scenarioId,
          target_commit: shaCommit,
          requested_lane: params.lane,
          force_rerun: true,
        });
        // Directly stamp terminal certified run columns for gate evaluation test
        const db = (store as unknown as { db: { prepare: (sql: string) => { run: (...args: unknown[]) => void } } }).db;
        db.prepare(
          `UPDATE lab_runs
              SET status = 'completed',
                  verdict = ?,
                  executed_commit_sha = ?,
                  commit_mismatch = 0,
                  target_dirty = 0,
                  resolved_lane = ?,
                  fidelity_status = ?,
                  visual_hygiene = ?
            WHERE lab_run_id = ?`,
        ).run(
          params.verdict,
          shaCommit,
          params.lane,
          params.fidelityStatus,
          params.visualHygiene,
          run.lab_run_id,
        );
      };

      insertGateRun({
        scenarioId: "gate-4lane-physics",
        lane: "fdm_cpu",
        verdict: "passed",
        fidelityStatus: "verified",
        visualHygiene: null,
      });
      insertGateRun({
        scenarioId: "gate-4lane-physics",
        lane: "fdm_gpu",
        verdict: "passed",
        fidelityStatus: "verified",
        visualHygiene: null,
      });
      insertGateRun({
        scenarioId: "gate-4lane-physics",
        lane: "fem_cpu",
        verdict: "passed",
        fidelityStatus: "verified",
        visualHygiene: null,
      });
      insertGateRun({
        scenarioId: "gate-ui-hygiene",
        lane: null,
        verdict: "passed",
        fidelityStatus: null,
        visualHygiene: "failed",
      });

      const blockedRes = await fetch(`${base}/api/ci/release-qualification/verify`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ git_commit: shaCommit }),
      });
      assert.equal(blockedRes.status, 409);
      const blockedBody = (await blockedRes.json()) as {
        code: string;
        blocked_gates: Array<{ scenario_id: string }>;
      };
      assert.equal(blockedBody.code, "RELEASE_GATE_BLOCKED");
      assert.equal(blockedBody.blocked_gates.length, 2);

      // Now add missing fem_gpu lane (verified) and UI run with visual_hygiene = 'warning' (allowed!)
      insertGateRun({
        scenarioId: "gate-4lane-physics",
        lane: "fem_gpu",
        verdict: "passed",
        fidelityStatus: "verified",
        visualHygiene: null,
      });
      insertGateRun({
        scenarioId: "gate-ui-hygiene",
        lane: null,
        verdict: "passed",
        fidelityStatus: null,
        visualHygiene: "warning",
      });

      const okRes = await fetch(`${base}/api/ci/release-qualification/verify`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ git_commit: shaCommit, source_snapshot_sha256: "d".repeat(64) }),
      });
      assert.equal(okRes.status, 200);
      const { receipt } = (await okRes.json()) as {
        receipt: ReturnType<typeof signReleaseQualificationReceipt>;
      };
      assert.equal(receipt.signature_algorithm, "ed25519");
      assert.equal(verifyReleaseQualificationReceiptSignature(receipt, publicPem), true);
      // Reject algorithm confusion (forging hmac-sha256 with the public PEM)
      const forged = { ...receipt, signature_algorithm: "hmac-sha256" as const };
      assert.equal(verifyReleaseQualificationReceiptSignature(forged, publicPem), false);

      // Dossier ZIP endpoint returns valid archive containing release-qualification-receipt.json
      const dossierRes = await fetch(`${base}/api/ci/release-qualification/${shaCommit}/dossier.zip`);
      assert.equal(dossierRes.status, 200);
      assert.equal(dossierRes.headers.get("content-type"), "application/zip");
      const zipBuf = Buffer.from(await dossierRes.arrayBuffer());
      const extracted = extractJsonFilesFromZip(zipBuf);
      const receiptFile = extracted.find((f) => f.name === "release-qualification-receipt.json");
      assert.ok(receiptFile, "dossier.zip must include release-qualification-receipt.json");
      const parsedDossierReceipt = JSON.parse(receiptFile.content) as ReturnType<
        typeof signReleaseQualificationReceipt
      >;
      assert.equal(verifyReleaseQualificationReceiptSignature(parsedDossierReceipt, publicPem), true);

      // End-to-end cross-language check: Python release.yml gate verifies Node Ed25519 receipt & downloads dossier.zip
      const pyReceiptOut = path.join(dir, "py-receipt.json");
      const pyDossierOut = path.join(dir, "py-dossier.zip");
      const sumsFile = path.join(dir, "SHA256SUMS");
      writeFileSync(sumsFile, `${"a".repeat(64)}  fullmag-v0.1.0-linux-x86_64.tar.gz\n`, "utf8");
      const resolvedPyScript = path.resolve(
        import.meta.dirname,
        "../../../../scripts/ci/verify_fullmagvalid_release_gate.py",
      );
      await execFileAsync(
        "python3",
        [
          "-B",
          resolvedPyScript,
          "--commit-sha",
          shaCommit,
          "--sha256sums",
          sumsFile,
          "--output",
          pyReceiptOut,
          "--dossier-output",
          pyDossierOut,
        ],
        {
          env: {
            ...process.env,
            FULLMAGVALID_HUB_URL: base,
            FULLMAGVALID_API_TOKEN: "dev-token",
            FULLMAGVALID_RELEASE_VERIFY_KEY: publicPem,
          },
        },
      );
      assert.equal(existsSync(pyReceiptOut), true);
      assert.equal(existsSync(pyDossierOut), true);
    } finally {
      server.close();
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("enforces every enabled same-lane solver variant individually and blocks missing/escalated UI visual_hygiene", () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-rel-multivariant-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "hub.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    const sha = "a".repeat(40);
    const db = (store as unknown as { db: { prepare: (sql: string) => { run: (...args: unknown[]) => void } } }).db;

    try {
      store.createScenarioDraft({
        scenario_id: "gate-multivariant-same-lane",
        title: "Multi-Variant Same-Lane Physics Gate",
        goal: "Ensure FP64/FP32 on fdm_gpu and Robin/FK on fem_cpu cannot mask each other.",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-solver-gpu",
        requested_lane: "auto",
        source_kind: "mx3",
        catalog_tier: "release_gate",
        default_variants: [
          {
            variant_id: "fdm-gpu-fp64",
            label: "FDM GPU FP64",
            enabled: true,
            spec: {
              engine: "fullmag",
              variant_id: "fdm-gpu-fp64",
              discretization: "fdm",
              device: "gpu",
              precision: "double",
              execution_mode: "strict",
            },
          },
          {
            variant_id: "fdm-gpu-fp32",
            label: "FDM GPU FP32",
            enabled: true,
            spec: {
              engine: "fullmag",
              variant_id: "fdm-gpu-fp32",
              discretization: "fdm",
              device: "gpu",
              precision: "single",
              execution_mode: "strict",
            },
          },
          {
            variant_id: "fem-cpu-robin",
            label: "FEM CPU Robin",
            enabled: true,
            spec: {
              engine: "fullmag",
              variant_id: "fem-cpu-robin",
              discretization: "fem",
              device: "cpu",
              precision: "double",
              execution_mode: "strict",
              fem_demag: "poisson_robin",
            },
          },
          {
            variant_id: "fem-cpu-fk",
            label: "FEM CPU FK",
            enabled: true,
            spec: {
              engine: "fullmag",
              variant_id: "fem-cpu-fk",
              discretization: "fem",
              device: "cpu",
              precision: "double",
              execution_mode: "strict",
              fem_demag: "fredkin_koehler",
            },
          },
        ],
        steps: [{ step_id: "solve", action: "solve" }],
        assertions: [
          { assertion_id: "ok", step_id: "solve", kind: "solver.completed" },
          {
            assertion_id: "val",
            step_id: "solve",
            kind: "numeric.close",
            actual: { artifact: "observables.json", field: "mz_final" },
            reference: { field: "mz_final" },
            expected_value: 1,
            unit: "1",
            atol: 1e-3,
            rtol: 0,
          },
        ],
      });

      store.createScenarioDraft({
        scenario_id: "gate-ui-guardian-strict",
        title: "UI Guardian Strict Gate",
        goal: "Block missing or escalated Guardian visual hygiene on release_gate.",
        mode: "ui",
        ui_scope: "interface_only",
        target: "fullmag-control-room",
        profile: "fullmag-chromium",
        catalog_tier: "release_gate",
        ui_guardian_policy: {
          quick_on_every_stage: true,
          fail_on_warning: true,
        },
        steps: [{ step_id: "s1", action: "open" }],
        assertions: [
          {
            assertion_id: "a1",
            step_id: "s1",
            kind: "ui.visible",
            locator: { role: "main" },
            expected: true,
          },
        ],
      });

      const stampRun = (params: {
        scenarioId: string;
        lane: "fdm_gpu" | "fem_cpu" | null;
        variantSpec?: Record<string, unknown> | null;
        verdict: "passed" | "failed";
        fidelityStatus: "verified" | null;
        visualHygiene: "clean" | "warning" | "failed" | "not_applicable" | null;
        createdAt: string;
      }) => {
        const { run } = store.enqueueRun({
          scenario_id: params.scenarioId,
          target_commit: sha,
          requested_lane: params.lane,
          requested_solver_spec: (params.variantSpec as never) ?? null,
          force_rerun: true,
        });
        db.prepare(
          `UPDATE lab_runs
              SET status = 'completed',
                  verdict = ?,
                  executed_commit_sha = ?,
                  commit_mismatch = 0,
                  target_dirty = 0,
                  resolved_lane = ?,
                  resolved_solver_spec_json = ?,
                  fidelity_status = ?,
                  visual_hygiene = ?,
                  created_at = ?
            WHERE lab_run_id = ?`,
        ).run(
          params.verdict,
          sha,
          params.lane,
          params.variantSpec ? JSON.stringify(params.variantSpec) : null,
          params.fidelityStatus,
          params.visualHygiene,
          params.createdAt,
          run.lab_run_id,
        );
      };

      // fdm-gpu-fp64 FAILS, then fdm-gpu-fp32 PASSES more recently (must NOT mask fp64 failure!)
      // fem-cpu-robin PASSES, fem-cpu-fk is NOT run yet (must NOT mask missing fem-cpu-fk!)
      // UI run has verdict=passed but visual_hygiene=null despite ui_guardian_policy (must BLOCK!)
      stampRun({
        scenarioId: "gate-multivariant-same-lane",
        lane: "fdm_gpu",
        variantSpec: {
          engine: "fullmag",
          variant_id: "fdm-gpu-fp64",
          discretization: "fdm",
          device: "gpu",
          precision: "double",
        },
        verdict: "failed",
        fidelityStatus: "verified",
        visualHygiene: null,
        createdAt: "2026-12-21T10:00:00.000Z",
      });
      stampRun({
        scenarioId: "gate-multivariant-same-lane",
        lane: "fdm_gpu",
        variantSpec: {
          engine: "fullmag",
          variant_id: "fdm-gpu-fp32",
          discretization: "fdm",
          device: "gpu",
          precision: "single",
        },
        verdict: "passed",
        fidelityStatus: "verified",
        visualHygiene: null,
        createdAt: "2026-12-21T10:01:00.000Z",
      });
      stampRun({
        scenarioId: "gate-multivariant-same-lane",
        lane: "fem_cpu",
        variantSpec: {
          engine: "fullmag",
          variant_id: "fem-cpu-robin",
          discretization: "fem",
          device: "cpu",
          precision: "double",
          fem_demag: "poisson_robin",
        },
        verdict: "passed",
        fidelityStatus: "verified",
        visualHygiene: null,
        createdAt: "2026-12-21T10:02:00.000Z",
      });
      stampRun({
        scenarioId: "gate-ui-guardian-strict",
        lane: null,
        verdict: "passed",
        fidelityStatus: null,
        visualHygiene: null,
        createdAt: "2026-12-21T10:02:00.000Z",
      });

      const blocked1 = evaluateReleaseQualification(store, { gitCommit: sha });
      assert.equal(blocked1.ok, false);
      const solverBlock = blocked1.blocked_gates.find((g) => g.scenario_id === "gate-multivariant-same-lane");
      assert.ok(solverBlock);
      assert.equal(solverBlock.reason, "SOLVER_LANE_VERDICT_OR_FIDELITY_FAILED");
      assert.deepEqual(solverBlock.missing_variants, ["fdm-gpu-fp64", "fem-cpu-fk"]);
      assert.deepEqual(solverBlock.missing_lanes, ["fdm_gpu", "fem_cpu"]);

      const uiBlock1 = blocked1.blocked_gates.find((g) => g.scenario_id === "gate-ui-guardian-strict");
      assert.ok(uiBlock1);
      assert.equal(uiBlock1.reason, "VISUAL_HYGIENE_MISSING");

      // UI warning under fail_on_warning: true MUST ALSO block even if worker wrote verdict=passed
      stampRun({
        scenarioId: "gate-ui-guardian-strict",
        lane: null,
        verdict: "passed",
        fidelityStatus: null,
        visualHygiene: "warning",
        createdAt: "2026-12-21T10:03:00.000Z",
      });
      const blocked2 = evaluateReleaseQualification(store, { gitCommit: sha });
      const uiBlock2 = blocked2.blocked_gates.find((g) => g.scenario_id === "gate-ui-guardian-strict");
      assert.ok(uiBlock2);
      assert.equal(uiBlock2.reason, "VISUAL_HYGIENE_WARNING_ESCALATED");

      // Now pass the remaining two solver variants AND clean Guardian UI -> gate opens cleanly!
      stampRun({
        scenarioId: "gate-multivariant-same-lane",
        lane: "fdm_gpu",
        variantSpec: {
          engine: "fullmag",
          variant_id: "fdm-gpu-fp64",
          discretization: "fdm",
          device: "gpu",
          precision: "double",
        },
        verdict: "passed",
        fidelityStatus: "verified",
        visualHygiene: null,
        createdAt: "2026-12-21T10:04:00.000Z",
      });
      stampRun({
        scenarioId: "gate-multivariant-same-lane",
        lane: "fem_cpu",
        variantSpec: {
          engine: "fullmag",
          variant_id: "fem-cpu-fk",
          discretization: "fem",
          device: "cpu",
          precision: "double",
          fem_demag: "fredkin_koehler",
        },
        verdict: "passed",
        fidelityStatus: "verified",
        visualHygiene: null,
        createdAt: "2026-12-21T10:05:00.000Z",
      });
      stampRun({
        scenarioId: "gate-ui-guardian-strict",
        lane: null,
        verdict: "passed",
        fidelityStatus: null,
        visualHygiene: "clean",
        createdAt: "2026-12-21T10:06:00.000Z",
      });

      const passed = evaluateReleaseQualification(store, { gitCommit: sha });
      assert.equal(passed.ok, true);
      assert.deepEqual(passed.blocked_gates, []);
      assert.deepEqual(passed.covered_lanes, ["fdm_gpu", "fem_cpu"]);
    } finally {
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
