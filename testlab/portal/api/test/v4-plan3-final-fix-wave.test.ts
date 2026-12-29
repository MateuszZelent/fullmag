import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import type { GuardianReport } from "@testlab/contracts";
import { evaluateReleaseQualification, TestLabStore } from "@testlab/orchestration";
import { GuardianSuite } from "@testlab/playwright";
import { WorkerProtocolClient, WorkerRunnerLoop } from "@testlab/worker-common";
import { collectPlaywrightOutputArtifactsAndGuardianVerdict } from "@testlab/worker-ui";
import { RefcountedNetworkRegistry } from "../../../adapters/fullmag-provisioner/network-attachments.mjs";
import {
  executeBuildUpOrExecJob,
  executeCleanupJob,
} from "../../../adapters/fullmag-provisioner/server.mjs";
import { SlotPoolManager } from "../../../adapters/fullmag-provisioner/slot-pool.mjs";
import { createPortalServer } from "../dist/server.js";
import {
  connectOutboundWebSocket,
  DEFAULT_MAX_WS_PAYLOAD_BYTES,
  DEFAULT_WORKER_TUNNEL_MAX_WS_PAYLOAD_BYTES,
} from "../dist/ui-recorder-relay.js";

const SLOT_WORKTREE = "valid-slot-1-1234567890abcdef";
const SLOT_PROJECT = `fullmag-worktree-${SLOT_WORKTREE}`;
const SLOT_NETWORK = `${SLOT_PROJECT}_fullmag`;

function slotCommand(root: string) {
  return async (_bin: string, args: string[]) => {
    const stdout = args.includes("register") ? JSON.stringify({
      task_id: "valid-slot-1", owner: "fullmagvalid", state: "active",
      worktree_id: SLOT_WORKTREE, repo_root: path.join(root, "worktrees", "valid-slot-1"),
    }) : "";
    return { exitCode: 0, stdout, stderr: "" };
  };
}

const TINY_PNG = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==",
  "base64",
);

test("Critical #1 E2E: GuardianSuite multi-stage accumulation -> PlaywrightUiExecutor collector -> WorkerRunnerLoop -> completeWorkerAttempt (composeUiAttemptVerdict) -> ReleaseQualificationReceipt & UiStageStudio artifact matching", async () => {
  const tmpDir = mkdtempSync(path.join(os.tmpdir(), "fmv-p3-crit1-"));
  const store = new TestLabStore({
    dbPath: path.join(tmpDir, "hub.sqlite"),
    artifactsDir: path.join(tmpDir, "artifacts"),
  });
  const server = createPortalServer({
    store,
    authMode: "none",
    provisionerToken: "prov-eos-secret",
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const port = (server.address() as { port: number }).port;
  const baseUrl = `http://127.0.0.1:${port}`;
  const commitSha = "a".repeat(40);

  try {
    // 1. Verify GuardianSuite.run accumulates stage_1 + stage_2 findings into a single guardian-report.json
    const sharedPwTestOutDir = path.join(tmpDir, "pw-shared-test-out");
    mkdirSync(sharedPwTestOutDir, { recursive: true });

    const makeFakePage = (corruptedLabel: string | null) => ({
      url: () => "http://127.0.0.1:8080/workspace",
      viewportSize: () => ({ width: 1440, height: 900 }),
      setViewportSize: async () => {},
      screenshot: async () => TINY_PNG,
      evaluate: async (_fn: unknown, arg?: { guardianOp?: string }) => {
        if (arg?.guardianOp === "collectDomAudit") {
          return {
            innerWidth: 1440,
            innerHeight: 900,
            scrollWidth: 1440,
            isCoarsePointer: false,
            theme: "dark",
            reducedTransparency: false,
            glassTextTargets: [],
            corruptedTexts: corruptedLabel
              ? [
                  {
                    selector: `[data-testid='${corruptedLabel}']`,
                    text: "NaN T",
                    rect: { x: 10, y: 10, width: 80, height: 20 },
                  },
                ]
              : [],
            overflowCandidates: [],
            siblingGroups: [],
            landmarks: [
              {
                selector: "main",
                rect: { x: 0, y: 40, width: 1000, height: 800 },
                collapsed: false,
              },
            ],
            controls: [],
            hasNonEmptyScene: false,
            webglContextLostCount: 0,
            webglHealth: {
              hasContext: true,
              isContextLost: false,
              renderer: "ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device))",
              drawingBuffer: [1000, 800],
            },
            canvasRect: { x: 0, y: 40, width: 1000, height: 800 },
            charts: [],
            frameDeltasMs: [16, 16, 17],
            stuckLoadingSelectors: [],
          };
        }
        return { theme: "dark", reducedTransparency: false };
      },
    });

    await GuardianSuite.run(makeFakePage("stage1-bad") as any, {
      stageId: "stage_1",
      mode: "quick",
      artifactDir: sharedPwTestOutDir,
      skipAxeScan: true,
    });
    const cumulativeAfterStage2 = await GuardianSuite.run(makeFakePage(null) as any, {
      stageId: "stage_2",
      mode: "quick",
      artifactDir: sharedPwTestOutDir,
      skipAxeScan: true,
    });
    assert.equal(cumulativeAfterStage2.status, "clean");

    // And guardian-report.json on disk must have preserved stage_1's failed finding + stage_2's matrix entry!
    const collectedMultiStage = await collectPlaywrightOutputArtifactsAndGuardianVerdict({
      pwOutputDir: sharedPwTestOutDir,
      pwReportPath: path.join(sharedPwTestOutDir, "missing-pw-report.json"),
      exitCode: 0,
      uploadFile: async (rel) => ({
        artifact_id: rel,
        attempt_id: "att_local",
        relative_path: rel,
        content_type: "image/png",
        size_bytes: TINY_PNG.byteLength,
        sha256: "0".repeat(64),
        producer: "observer",
        created_at: new Date().toISOString(),
      }),
      uploadArtifact: async (rel, content) => ({
        artifact_id: rel,
        attempt_id: "att_local",
        relative_path: rel,
        content_type: "application/json",
        size_bytes: Buffer.byteLength(content),
        sha256: "1".repeat(64),
        producer: "observer",
        created_at: new Date().toISOString(),
      }),
    });
    assert.equal(collectedMultiStage.visualHygiene, "failed");
    assert.deepEqual(collectedMultiStage.guardianSummary?.stage_ids, ["stage_1", "stage_2"]);
    assert.equal(collectedMultiStage.guardianReport?.failed_count, 1);

    // 2. End-to-end WorkerRunnerLoop -> PortalServer -> TestLabStore.completeWorkerAttempt -> ReleaseQualificationReceipt
    const createReleaseGateUiScenario = (id: string, failOnWarning: boolean | null) => {
      const created = store.createScenarioDraft({
        scenario_id: id,
        title: `UI Guardian Gate ${id}`,
        goal: "Verify end-to-end GuardianSuite verdict composition",
        mode: "ui",
        ui_scope: "interface_only",
        target: "fullmag-control-room",
        profile: "fullmag-chromium",
        catalog_tier: "release_gate",
        entrypoint_source: 'import { test } from "@playwright/test";\ntest("ui", async () => {});\n',
        ...(failOnWarning !== null
          ? {
              ui_guardian_policy: {
                quick_on_every_stage: true,
                fail_on_warning: failOnWarning,
              },
            }
          : {}),
        steps: [{ step_id: "stage_1", action: "Open workspace" }],
        assertions: [
          {
            assertion_id: "shell_visible",
            step_id: "stage_1",
            kind: "ui.visible",
            locator: { test_id: "control-room-shell" },
            expected: true,
          },
        ],
      });
      return created;
    };

    createReleaseGateUiScenario("ui-gate-warn-allowed", false);
    createReleaseGateUiScenario("ui-gate-warn-escalated", true);
    createReleaseGateUiScenario("ui-gate-failed-hygiene", false);
    createReleaseGateUiScenario("ui-gate-legacy-no-guardian", null);

    const workerOwner = store.upsertGitHubUser({ github_id: 801, github_login: "ui-runner-bot" });

    const runScenarioThroughWorkerLoop = async (opts: {
      scenarioId: string;
      exitCode: number;
      guardianReport: GuardianReport | null;
      pwErrorMsg?: string;
    }) => {
      const enq = store.enqueueRun({
        scenario_id: opts.scenarioId,
        environment_id: "env-fullmag-ui",
        target_commit: commitSha,
      });

      const fakePwDir = mkdtempSync(path.join(tmpDir, "pw-out-"));
      const subDir = path.join(fakePwDir, "chromium-test-0");
      mkdirSync(subDir, { recursive: true });
      const pwReportPath = path.join(tmpDir, `pw-report-${enq.run.lab_run_id}.json`);

      if (opts.guardianReport) {
        writeFileSync(
          path.join(subDir, "guardian-report.json"),
          JSON.stringify(opts.guardianReport, null, 2),
          "utf8",
        );
        for (const shot of opts.guardianReport.annotated_screenshots ?? []) {
          writeFileSync(path.join(subDir, shot), TINY_PNG);
        }
      }
      writeFileSync(path.join(subDir, "test-failed-1.png"), TINY_PNG);
      writeFileSync(
        pwReportPath,
        JSON.stringify({
          errors: [],
          suites: [
            {
              specs: [
                {
                  tests: [
                    {
                      results: [
                        {
                          status: opts.exitCode === 0 ? "passed" : "failed",
                          errors: opts.pwErrorMsg ? [{ message: opts.pwErrorMsg }] : [],
                        },
                      ],
                    },
                  ],
                },
              ],
            },
          ],
        }),
        "utf8",
      );

      const workerId = `worker-ui-${opts.scenarioId}`;
      const workerTok = store.createApiToken({
        owner_user_id: workerOwner.user_id,
        label: workerId,
        scopes: ["worker:ui"],
        worker_id: workerId,
        worker_type: "runner-ui",
      });
      const client = new WorkerProtocolClient({ baseUrl, workerToken: workerTok.rawToken });
      let executedOnce = false;
      const loop = new WorkerRunnerLoop({
        client,
        workerId,
        workerType: "runner-ui",
        supportedModes: ["ui"],
        capabilities: [
          "chromium",
          "playwright",
          "trace-zip",
          "solver-evidence-read",
          "fullmag-checkout-provision",
          "contract-v1",
        ],
        environmentIds: ["env-fullmag-ui"],
        pollIntervalMs: 25,
        logger: () => {},
        executor: async (ctx) => {
          const collected = await collectPlaywrightOutputArtifactsAndGuardianVerdict({
            pwOutputDir: fakePwDir,
            pwReportPath,
            exitCode: opts.exitCode,
            uploadFile: ctx.uploadFile,
            uploadArtifact: ctx.uploadArtifact,
            appendLog: ctx.appendLog,
          });
          executedOnce = true;
          setTimeout(() => loop.stop(), 10);
          return {
            status:
              opts.exitCode === 0 || collected.onlyGuardianSoftCheckFailed ? "completed" : "failed",
            verifyArtifacts: true,
            executedCommitSha: commitSha,
            buildIdentity: {
              git_commit: commitSha,
              worktree_state: "clean",
              built_at_utc: "2026-12-13T20:00:00Z",
              source_snapshot_sha256: "b".repeat(64),
              product_version: "0.4.0",
            },
            evidence: [
              {
                assertion_id: "shell_visible",
                producer_id: "runner-ui-observer",
                target_execution_id: null,
                kind: "ui.visible",
                artifact_path: null,
                artifact_sha256: null,
                reference_id: null,
                expected: true,
                observed: true,
                deviation: null,
                passed: true,
                observed_at: new Date().toISOString(),
              },
            ],
            ...(opts.guardianReport
              ? {
                  functionalVerdict: collected.functionalVerdict,
                  visualHygiene: collected.visualHygiene,
                  guardianSummary: collected.guardianSummary,
                }
              : {}),
          };
        },
      });

      const safetyTimer = setTimeout(() => loop.stop(), 5000);
      try {
        await loop.start();
      } finally {
        clearTimeout(safetyTimer);
      }
      assert.equal(executedOnce, true);
      return store.getRun(enq.run.lab_run_id)!;
    };

    const warningReport: GuardianReport = {
      schema_version: "fullmagvalid/guardian-report-v1",
      stage_id: "stage_2",
      mode: "full_matrix",
      status: "warning",
      visual_hygiene: "warning",
      failed_count: 0,
      warning_count: 1,
      findings: [
        {
          engine: "contrast_glass",
          code: "CONTRAST_GLASS_MARGINAL",
          severity: "warning",
          viewport: "1440x900",
          theme: "dark",
          stage_id: "stage_1",
          selector: ".fm-glass",
          message: "Marginal glass contrast p90=4.2",
        },
      ],
      matrix: [
        {
          stage_id: "stage_1",
          viewport: "1440x900",
          theme: "dark",
          status: "warning",
          findings_count: 1,
          failed_count: 0,
          warning_count: 1,
          annotated_screenshot_path: "guardian-stage_1-1440x900-dark.png",
        },
        {
          stage_id: "stage_2",
          viewport: "1280x800",
          theme: "light",
          status: "clean",
          findings_count: 0,
          failed_count: 0,
          warning_count: 0,
        },
      ],
      annotated_screenshots: ["guardian-stage_1-1440x900-dark.png"],
      generated_at: "2026-12-13T22:00:00.000Z",
    };

    // Case A: warning + fail_on_warning: false -> verdict = "passed", visual_hygiene = "warning"
    const warnAllowedRun = await runScenarioThroughWorkerLoop({
      scenarioId: "ui-gate-warn-allowed",
      exitCode: 0,
      guardianReport: warningReport,
    });
    assert.equal(warnAllowedRun.verdict, "passed");
    assert.equal(warnAllowedRun.functional_verdict, "passed");
    assert.equal(warnAllowedRun.visual_hygiene, "warning");
    assert.equal(warnAllowedRun.attempts[0]?.visual_hygiene, "warning");
    assert.equal(warnAllowedRun.attempts[0]?.functional_verdict, "passed");
    assert.equal((warnAllowedRun.guardian_summary as any)?.warning_count, 1);
    assert.deepEqual((warnAllowedRun.guardian_summary as any)?.stage_ids, ["stage_1", "stage_2"]);
    assert.ok(
      warnAllowedRun.attempts[0]?.result?.verification_reasons.includes("VISUAL_HYGIENE_WARNING"),
    );

    // Verify artifacts match UiStageStudioTab lookup rules
    const uploadedArts = warnAllowedRun.attempts[0]?.artifacts ?? [];
    const reportArt = uploadedArts.find((a) =>
      a.relative_path.toLowerCase().endsWith("/guardian-report.json"),
    );
    assert.ok(reportArt, "Expected guardian/guardian-report.json artifact");
    const heatmapArts = uploadedArts.filter((a) => {
      const base = a.relative_path.toLowerCase().split("/").pop() ?? "";
      return base.startsWith("guardian-") && base.endsWith(".png");
    });
    assert.equal(heatmapArts.length, 1);
    assert.equal(heatmapArts[0]?.relative_path, "guardian/guardian-stage_1-1440x900-dark.png");
    assert.ok(
      uploadedArts.some((a) => a.relative_path === "screenshots/failure-1.png"),
      "Non-guardian PNGs must remain screenshots/failure-N.png",
    );

    // Case B: warning + fail_on_warning: true (Playwright exited 1 on escalated Guardian soft check) -> verdict = "failed"
    const warnEscalatedRun = await runScenarioThroughWorkerLoop({
      scenarioId: "ui-gate-warn-escalated",
      exitCode: 1,
      guardianReport: warningReport,
      pwErrorMsg:
        "Error: GuardianSuite escalated warnings on stage_1: CONTRAST_GLASS_MARGINAL (Marginal glass contrast)",
    });
    assert.equal(warnEscalatedRun.functional_verdict, "passed");
    assert.equal(warnEscalatedRun.visual_hygiene, "warning");
    assert.equal(warnEscalatedRun.verdict, "failed");
    assert.ok(
      warnEscalatedRun.attempts[0]?.result?.verification_reasons.includes(
        "VISUAL_HYGIENE_WARNING_ESCALATED",
      ),
    );

    // Case C: failed visual hygiene -> verdict = "failed", functional_verdict = "passed"
    const failedReport: GuardianReport = {
      ...warningReport,
      status: "failed",
      visual_hygiene: "failed",
      failed_count: 1,
      warning_count: 0,
      findings: [
        {
          engine: "text_collision",
          code: "CORRUPTED_TEXT_TOKEN",
          severity: "failed",
          viewport: "1440x900",
          theme: "dark",
          stage_id: "stage_1",
          selector: ".inspector-value",
          message: "NaN rendered in inspector",
        },
      ],
    };
    const failedHygieneRun = await runScenarioThroughWorkerLoop({
      scenarioId: "ui-gate-failed-hygiene",
      exitCode: 1,
      guardianReport: failedReport,
      pwErrorMsg:
        "Error: GuardianSuite failed findings on stage_1: CORRUPTED_TEXT_TOKEN (NaN rendered in inspector)",
    });
    assert.equal(failedHygieneRun.functional_verdict, "passed");
    assert.equal(failedHygieneRun.visual_hygiene, "failed");
    assert.equal(failedHygieneRun.verdict, "failed");
    assert.ok(
      failedHygieneRun.attempts[0]?.result?.verification_reasons.includes("VISUAL_HYGIENE_FAILED"),
    );

    // Case D: Legacy UI test without Guardian -> visual_hygiene = "not_applicable", verdict = "passed"
    const legacyUiRun = await runScenarioThroughWorkerLoop({
      scenarioId: "ui-gate-legacy-no-guardian",
      exitCode: 0,
      guardianReport: null,
    });
    assert.equal(legacyUiRun.verdict, "passed");
    assert.equal(legacyUiRun.functional_verdict, "passed");
    assert.equal(legacyUiRun.visual_hygiene, "not_applicable");

    // ReleaseQualificationReceipt reflects real visual_hygiene (passes warnAllowed + legacyUi, blocks warnEscalated + failedHygiene)
    const qual = evaluateReleaseQualification(store, { gitCommit: commitSha });
    assert.equal(qual.ok, false);
    const passedGateIds = qual.scenarios.map((g) => `${g.scenario_id}:${g.visual_hygiene}`);
    assert.ok(passedGateIds.includes("ui-gate-warn-allowed:warning"));
    assert.ok(passedGateIds.includes("ui-gate-legacy-no-guardian:not_applicable"));
    const blockedIds = qual.blocked_gates.map((b) => b.scenario_id);
    assert.ok(blockedIds.includes("ui-gate-warn-escalated"));
    assert.ok(blockedIds.includes("ui-gate-failed-hygiene"));

    // 3. Critical #2 & Important #4 E2E (sharing same Hub server & store to keep --test-concurrency=3 CPU footprint light):
    const wsBaseUrl = `ws://127.0.0.1:${port}`;
    const masterSha = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
    const alice = store.upsertGitHubUser({ github_id: 901, github_login: "alice" });
    const recorderToken = store.createApiToken({
      owner_user_id: alice.user_id,
      label: "alice-rec",
      scopes: ["ui:recorder"],
    });
    const workerToken = store.createApiToken({
      owner_user_id: alice.user_id,
      label: "worker-ui-eos",
      scopes: ["worker:ui"],
      worker_id: "runner-ui-eos",
      worker_type: "runner-ui",
    });

    const uiDraft = store.createScenarioDraft({
      scenario_id: "ui-mode-b-prov-seam",
      title: "Mode B Provisioning Lifecycle Seam",
      goal: "Verify build_up hold, slot URL propagation, and cleanup release",
      mode: "ui",
      ui_scope: "interface_only",
      target: "fullmag-control-room",
      profile: "fullmag-chromium",
      entrypoint_source: 'import { test } from "@playwright/test";\ntest("x", async () => {});\n',
      steps: [{ step_id: "stage_1", action: "Open" }],
      assertions: [
        {
          assertion_id: "a1",
          step_id: "stage_1",
          kind: "ui.visible",
          locator: { test_id: "root" },
          expected: true,
        },
      ],
    });

    // Register provisioner node 'eos' in runner_nodes (initially WITHOUT remote_refs to verify null target_commit fallback!)
    store.upsertRunnerNode({
      node_id: "eos",
      hostname: "eos.lan",
      display_name: "EOS Workstation",
      main_repo: "/repo/fullmag",
      checkouts: [],
      capabilities: ["docker", "nvidia-gpu", "slot-pool"],
      gpu_available: true,
      gpu_devices: [
        {
          index: 0,
          uuid: "GPU-aaaa1111-bbbb-2222-cccc-333344445555",
          model: "NVIDIA RTX 4090",
          total_vram_mib: 24576,
        },
      ],
    });

    // Subcase A: No 40-char SHA in remote_refs or checkouts -> target_commit is null (NEVER "HEAD") and failed build_up releases GPU!
    const fallbackSess = store.createUiRecorderSession({
      scenario_id: uiDraft.scenario_id,
      mode: "remote_stream",
      environment_id: "env-fullmag-ui",
      webgl_profile: "swiftshader",
      owner_user_id: alice.user_id,
    });
    assert.equal(fallbackSess.node_id, "eos");
    assert.equal(fallbackSess.target_commit_sha, "");

    const claimedFallbackJob = store.claimNextProvisionJob({
      node_id: "eos",
      lanes: ["build_up"],
      claimed_by: "prov-eos",
    });
    assert.ok(claimedFallbackJob);
    assert.equal(claimedFallbackJob.requested_commit_sha, null);
    assert.equal(claimedFallbackJob.payload.target_commit, null);
    assert.equal(claimedFallbackJob.payload.checkout_id, "master");
    assert.equal(claimedFallbackJob.payload.mode, "reuse_or_build");
    assert.equal(claimedFallbackJob.payload.gpu_access, "auto");

    // Failing build_up transitions session to 'failed' and releases browser_session reservation!
    store.completeProvisionJob({
      job_id: claimedFallbackJob.job_id,
      claimed_by: "prov-eos",
      status: "failed",
      error_code: "DOCKER_BUILD_FAILED",
      error_detail: "Simulated build failure",
    });
    assert.equal(store.getUiRecorderSession(fallbackSess.recorder_session_id)?.status, "failed");

    // Subcase B: Sync remote_refs 'master' -> 40-char SHA, start Mode B session WITHOUT target_commit_sha & WITH nvidia_egl
    store.upsertRemoteRef({
      ref_name: "master",
      ref_kind: "branch",
      commit_sha: masterSha,
      commit_date: "2026-12-13T12:00:00Z",
      commit_title: "Head commit on master",
      source: "provisioner_git",
    });

    const createRes = await fetch(`${baseUrl}/api/ui-recorder/sessions`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Authorization: `Bearer ${recorderToken.rawToken}`,
      },
      body: JSON.stringify({
        scenario_id: uiDraft.scenario_id,
        mode: "remote_stream",
        environment_id: "env-fullmag-ui",
        webgl_profile: "nvidia_egl",
      }),
    });
    assert.equal(createRes.status, 201);
    const createdBody = (await createRes.json()) as {
      session: { recorder_session_id: string; target_commit_sha: string; node_id: string };
    };
    const recId = createdBody.session.recorder_session_id;
    assert.equal(createdBody.session.node_id, "eos");
    assert.equal(createdBody.session.target_commit_sha, masterSha);

    // 1. Before build_up completes, runner-ui claim MUST hold (return claimed: false)!
    const prematureClaimRes = await fetch(`${baseUrl}/api/workers/ui-recorder/claim`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Authorization: `Bearer ${workerToken.rawToken}`,
      },
      body: JSON.stringify({ worker_id: "runner-ui-eos", node_id: "eos" }),
    });
    const prematureClaim = (await prematureClaimRes.json()) as { claimed: boolean };
    assert.equal(prematureClaim.claimed, false);

    // 2. Run real fullmag-provisioner dispatcher (SlotPoolManager + RefcountedNetworkRegistry) for build_up!
    const slotRoot = path.join(tmpDir, "slot-root");
    const mainRepo = path.join(slotRoot, "fullmag");
    mkdirSync(mainRepo, { recursive: true });
    const attachedPairs: string[] = [];
    const detachedPairs: string[] = [];

    const slotPool = new SlotPoolManager({
      mainRepo,
      projectRoot: slotRoot,
      nodeId: "eos",
      maxSlots: 2,
      diskProbe: async () => ({ freeBytes: 80 * 1024 ** 3, usedPct: 40 }),
      execCommand: slotCommand(slotRoot),
      checkReadiness: async ({ commitSha }: { commitSha: string }) => ({
        cleanGit: true,
        backendCommitSha: commitSha,
        frontendHttpOk: true,
      }),
    });
    const networkRegistry = new RefcountedNetworkRegistry({
      stateFile: path.join(tmpDir, "network-attachments.json"),
      dockerExec: async (args: string[]) => {
        if (args[0] === "network" && args[1] === "connect") {
          attachedPairs.push(`${args[args.length - 1]}@${args[args.length - 2]}`);
        } else if (args[0] === "network" && args[1] === "disconnect") {
          detachedPairs.push(`${args[args.length - 1]}@${args[args.length - 2]}`);
        }
        return { exitCode: 0, stdout: "", stderr: "" };
      },
    });
    const attemptToSlot = new Map<string, string>();
    const provCtx = {
      nodeId: "eos",
      claimedBy: "prov-eos",
      repoDir: mainRepo,
      projectRoot: slotRoot,
      slotPool,
      networkRegistry,
      attemptToSlot,
      runnerUiContainer: "fullmagvalid-runner-ui",
      runnerSolverContainer: "fullmagvalid-runner-solver",
      jobHeartbeatMs: 60_000,
      execCmd: async (_bin: string, args: string[]) => {
        if (args[0] === "ps") {
          return {
            exitCode: 0,
            stdout: [
              `${SLOT_PROJECT}-frontend-1\tUp 2m (healthy)\t0.0.0.0:18080->8080/tcp\t${SLOT_PROJECT}\t${SLOT_NETWORK}`,
              `${SLOT_PROJECT}-backend-1\tUp 2m (healthy)\t\t${SLOT_PROJECT}\t${SLOT_NETWORK}`,
            ].join("\n"),
            stderr: "",
          };
        }
        if (args[0] === "inspect") {
          const targetName = args[args.length - 1] ?? "";
          const ip = targetName.includes("frontend") ? "172.28.0.10" : "172.28.0.11";
          return {
            exitCode: 0,
            stdout: JSON.stringify({
              [SLOT_NETWORK]: { IPAddress: ip },
            }),
            stderr: "",
          };
        }
        if (args.includes("-d")) {
          // cleanupEphemeralWorkspaceInContainerAsync verifies `test ! -d <ephemeralDir>` -> exitCode 0 when absent
          return { exitCode: 0, stdout: "", stderr: "" };
        }
        return { exitCode: 0, stdout: "", stderr: "" };
      },
      portalRequest: async (apiPath: string, body: unknown) => {
        const res = await fetch(`${baseUrl}${apiPath}`, {
          method: "POST",
          headers: {
            "Content-Type": "application/json",
            Authorization: "Bearer prov-eos-secret",
          },
          body: JSON.stringify(body),
        });
        const data = await res.json().catch(() => ({}));
        return { status: res.status, data };
      },
    };

    const buildUpJob = store.claimNextProvisionJob({
      node_id: "eos",
      lanes: ["build_up"],
      claimed_by: "prov-eos",
    })!;
    assert.ok(buildUpJob);
    assert.equal(buildUpJob.payload.mode, "reuse_or_build");
    assert.equal(buildUpJob.payload.gpu_access, "required");
    assert.equal(buildUpJob.payload.target_commit, masterSha);

    await executeBuildUpOrExecJob(buildUpJob, provCtx);
    assert.deepEqual(attachedPairs, [`fullmagvalid-runner-ui@${SLOT_NETWORK}`]);
    assert.equal(slotPool.getSlot("valid-slot-1")?.state, "leased");
    assert.equal(slotPool.getSlot("valid-slot-1")?.leased_recorder_session_id, recId);

    // 3. Now claimNextUiRecorderSession succeeds and propagates slot_id, target_url, and backend_api_url!
    const readyClaimRes = await fetch(`${baseUrl}/api/workers/ui-recorder/claim`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Authorization: `Bearer ${workerToken.rawToken}`,
      },
      body: JSON.stringify({ worker_id: "runner-ui-eos", node_id: "eos" }),
    });
    const readyClaim = (await readyClaimRes.json()) as {
      claimed: boolean;
      target_url: string;
      backend_api_url: string;
      session: { slot_id: string; target_url: string; backend_api_url: string };
    };
    assert.equal(readyClaim.claimed, true);
    assert.equal(readyClaim.session.slot_id, "valid-slot-1");
    assert.equal(readyClaim.target_url, "http://172.28.0.10:8080");
    assert.equal(readyClaim.backend_api_url, "http://172.28.0.11:8081");
    assert.equal(readyClaim.session.backend_api_url, "http://172.28.0.11:8081");

    // 4. Important #4: Verify /client WS caps frames at DEFAULT_MAX_WS_PAYLOAD_BYTES (16 MiB), rejecting 16.5 MiB with 1009!
    assert.equal(DEFAULT_MAX_WS_PAYLOAD_BYTES, 16 * 1024 * 1024);
    assert.equal(DEFAULT_WORKER_TUNNEL_MAX_WS_PAYLOAD_BYTES, 96 * 1024 * 1024);
    const clientWs = await connectOutboundWebSocket(
      `${wsBaseUrl}/api/ui-recorder/sessions/${recId}/client`,
      {
        headers: {
          Authorization: `Bearer ${recorderToken.rawToken}`,
          Origin: baseUrl,
          "Sec-Fetch-Site": "same-origin",
        },
        maxPayloadBytes: 32 * 1024 * 1024,
      },
    );
    const closeCodePromise = new Promise<number>((resolve) => {
      clientWs.onClose((code) => resolve(code));
    });
    clientWs.sendText("x".repeat(DEFAULT_MAX_WS_PAYLOAD_BYTES + 64 * 1024));
    const closeCode = await closeCodePromise;
    assert.equal(closeCode, 1009);

    // 5. Close recorder session -> enqueues cleanup job -> provisioner detaches runner-ui network and releases valid-slot-1!
    const delRes = await fetch(`${baseUrl}/api/ui-recorder/sessions/${recId}`, {
      method: "DELETE",
      headers: { Authorization: `Bearer ${recorderToken.rawToken}` },
    });
    assert.equal(delRes.status, 200);

    const cleanupJob = store.claimNextProvisionJob({
      node_id: "eos",
      lanes: ["cleanup"],
      claimed_by: "prov-eos",
    });
    assert.ok(cleanupJob, "Expected closeUiRecorderSession to enqueue a lane='cleanup' provision job");
    assert.equal(cleanupJob.payload.kind, "ui_recorder_session");
    assert.equal(cleanupJob.payload.recorder_session_id, recId);
    assert.equal(cleanupJob.payload.slot_id, "valid-slot-1");

    // Older close requests can omit the network. Recover only the recorded attachment.
    const { attached_network: _unused, ...withoutNetwork } = cleanupJob.payload;
    await executeCleanupJob({ ...cleanupJob, attached_network: null, payload: withoutNetwork }, provCtx);
    assert.deepEqual(detachedPairs, [`fullmagvalid-runner-ui@${SLOT_NETWORK}`]);
    assert.equal(slotPool.getSlot("valid-slot-1")?.state, "warm_idle");
    assert.equal(slotPool.getSlot("valid-slot-1")?.leased_recorder_session_id, null);
  } finally {
    server.closeAllConnections();
    await new Promise<void>((resolve) => server.close(() => resolve()));
    store.close();
    rmSync(tmpDir, { recursive: true, force: true });
  }
});

test("Regression: composeUiAttemptVerdict stays monotonic and never upgrades evaluateThreePartVerdict failed/incomplete on interface_and_solver UI attempts", () => {
  const tmpDir = mkdtempSync(path.join(os.tmpdir(), "fmv-p3-ui-3part-"));
  const store = new TestLabStore({
    dbPath: path.join(tmpDir, "hub.sqlite"),
    artifactsDir: path.join(tmpDir, "artifacts"),
  });
  const commitSha = "c".repeat(40);

  try {
    store.createScenarioDraft({
      scenario_id: "ui-solver-3part-gate",
      title: "UI + Solver Three-Part Monotonicity Gate",
      goal: "Ensure composeUiAttemptVerdict never upgrades PRECISION_MISMATCH or blocked_by_fidelity",
      mode: "ui",
      ui_scope: "interface_and_solver",
      target: "fullmag-control-room",
      profile: "fullmag-chromium",
      catalog_tier: "release_gate",
      entrypoint_source: 'import { test } from "@playwright/test";\ntest("ui+solver", async () => {});\n',
      ui_guardian_policy: {
        quick_on_every_stage: true,
        fail_on_warning: false,
      },
      steps: [{ step_id: "stage_1", action: "Run solver from workspace" }],
      assertions: [
        {
          assertion_id: "shell_visible",
          step_id: "stage_1",
          kind: "ui.visible",
          locator: { test_id: "control-room-shell" },
          expected: true,
        },
        {
          assertion_id: "solver_done",
          step_id: "stage_1",
          kind: "solver.completed",
        },
      ],
    });

    store.registerWorker({
      worker_id: "worker-ui-3part",
      worker_type: "runner-ui",
      supported_modes: ["ui"],
      capabilities: [
        "chromium",
        "playwright",
        "trace-zip",
        "solver-evidence-read",
        "contract-v1",
      ],
      environment_ids: ["env-fullmag-ui"],
    });

    const requestedSpec = {
      engine: "fullmag" as const,
      discretization: "fdm" as const,
      device: "cpu" as const,
      precision: "double" as const,
      execution_mode: "in_house" as const,
    };

    const runUiSolverAttempt = (opts: {
      targetCommit: string;
      resolvedPrecision?: "double" | "single" | null;
      stagePrecision?: "double" | "single";
      stageFallbackOccurred?: boolean;
      unsupportedReason?: string;
      explicitFidelityStatus?: "verified" | "blocked_by_fidelity";
      visualHygiene: "clean" | "failed";
    }) => {
      const enq = store.enqueueRun({
        scenario_id: "ui-solver-3part-gate",
        environment_id: "env-fullmag-ui",
        target_commit: opts.targetCommit,
        requested_lane: "fdm_cpu",
        requested_solver_spec: requestedSpec,
        force_rerun: true,
      });
      const claim = store.claimNextAttempt({
        worker_id: "worker-ui-3part",
        worker_type: "runner-ui",
        supported_modes: ["ui"],
        capabilities: [
          "chromium",
          "playwright",
          "trace-zip",
          "solver-evidence-read",
          "contract-v1",
        ],
        environment_ids: ["env-fullmag-ui"],
      });
      assert.ok(claim, "Expected UI+solver attempt to be claimable");
      void enq;

      return store.completeWorkerAttempt(claim.attempt_id, {
        worker_id: "worker-ui-3part",
        lease_token: claim.lease_token,
        lease_generation: claim.lease_generation,
        status: "completed",
        solver_completed: true,
        solver_exit_code: 0,
        executed_commit_sha: opts.targetCommit,
        build_identity: {
          git_commit: opts.targetCommit,
          worktree_state: "clean",
          built_at_utc: "2026-12-14T00:00:00Z",
          source_snapshot_sha256: "d".repeat(64),
          product_version: "0.4.0",
        },
        target_execution_id: "native_fdm_run_01",
        resolved_profile: "fullmag-chromium",
        resolved_lane: "fdm_cpu",
        ...(opts.resolvedPrecision
          ? {
              resolved_solver_spec: {
                ...requestedSpec,
                precision: opts.resolvedPrecision,
              },
            }
          : {}),
        ...(opts.stagePrecision || opts.stageFallbackOccurred !== undefined
          ? {
              stages_provenance: [
                {
                  stage_index: 1,
                  stage_id: "stage_1",
                  study_kind: "Relaxation",
                  discretization: "fdm",
                  device: "cpu",
                  precision: opts.stagePrecision ?? "double",
                  execution_mode: "in_house",
                  fallback_occurred: Boolean(opts.stageFallbackOccurred),
                },
              ],
            }
          : {}),
        ...(opts.unsupportedReason ? { unsupported_reason: opts.unsupportedReason } : {}),
        ...(opts.explicitFidelityStatus
          ? { fidelity_status: opts.explicitFidelityStatus }
          : {}),
        solver_duration_ms: 120,
        telemetry: {
          target_execution_id: "native_fdm_run_01",
          telemetry_complete: true,
          missing_required_metrics: [],
          cpu_time_s: 0.25,
          ram_peak_bytes: 128 * 1024 * 1024,
        },
        evidence: [
          {
            assertion_id: "shell_visible",
            producer_id: "runner-ui-observer",
            target_execution_id: "native_fdm_run_01",
            kind: "ui.visible",
            artifact_path: null,
            artifact_sha256: null,
            reference_id: null,
            expected: true,
            observed: true,
            deviation: null,
            passed: true,
            observed_at: "2026-12-14T00:00:01Z",
          },
        ],
        functional_verdict: "passed",
        visual_hygiene: opts.visualHygiene,
        guardian_summary: {
          visual_hygiene: opts.visualHygiene,
          failed_count: opts.visualHygiene === "failed" ? 1 : 0,
          warning_count: 0,
          stage_ids: ["stage_1"],
        },
      });
    };

    // Control: matching double precision + clean Guardian -> passed
    const controlSha = "e".repeat(40);
    const control = runUiSolverAttempt({
      targetCommit: controlSha,
      resolvedPrecision: "double",
      visualHygiene: "clean",
    });
    assert.equal(control.run.verdict, "passed");
    assert.equal(control.attempt?.verdict, "passed");

    // 1a. Stage-level PRECISION_MISMATCH + STAGE_FALLBACK_OCCURRED (where portalUiAssertionVerdict === "passed",
    //     functionalVerdict === "passed", visualHygiene === "clean", and ONLY evaluateThreePartVerdict fails) MUST stay "failed"!
    const stageMismatchSha = "f".repeat(40);
    const stageMismatch = runUiSolverAttempt({
      targetCommit: stageMismatchSha,
      resolvedPrecision: "double",
      stagePrecision: "single",
      stageFallbackOccurred: true,
      visualHygiene: "clean",
    });
    assert.equal(stageMismatch.run.verdict, "failed");
    assert.equal(stageMismatch.attempt?.verdict, "failed");
    assert.equal(stageMismatch.result?.verdict, "failed");
    assert.equal(stageMismatch.run.execution_status, "failed");
    assert.equal(stageMismatch.run.physics_verdict, "failed");
    assert.equal(stageMismatch.run.functional_verdict, "failed");
    assert.equal(stageMismatch.run.visual_hygiene, "clean");
    assert.ok(stageMismatch.result?.verification_reasons.includes("PRECISION_MISMATCH"));
    assert.ok(stageMismatch.result?.verification_reasons.includes("STAGE_FALLBACK_OCCURRED"));

    // 1b. Top-level resolved_solver_spec PRECISION_MISMATCH ("double" -> "single") with functionalVerdict: "passed" & visualHygiene: "clean" MUST stay "failed"
    const mismatch = runUiSolverAttempt({
      targetCommit: commitSha,
      resolvedPrecision: "single",
      visualHygiene: "clean",
    });
    assert.equal(mismatch.run.verdict, "failed");
    assert.equal(mismatch.attempt?.verdict, "failed");
    assert.equal(mismatch.result?.verdict, "failed");
    assert.equal(mismatch.run.execution_status, "failed");
    assert.equal(mismatch.run.physics_verdict, "failed");
    assert.equal(mismatch.run.functional_verdict, "failed");
    assert.equal(mismatch.run.visual_hygiene, "clean");
    assert.ok(mismatch.result?.verification_reasons.includes("PRECISION_MISMATCH"));

    const qualOnMismatch = evaluateReleaseQualification(store, { gitCommit: stageMismatchSha });
    assert.equal(qualOnMismatch.ok, false);
    assert.ok(
      qualOnMismatch.blocked_gates.some(
        (g) => g.scenario_id === "ui-solver-3part-gate" && g.reason === "VERDICT_NOT_PASSED",
      ),
    );

    // 2. blocked_by_fidelity with clean UI stays "incomplete" / "blocked_by_fidelity" (not "passed" and not "failed")
    const blockedClean = runUiSolverAttempt({
      targetCommit: "1".repeat(40),
      resolvedPrecision: "double",
      explicitFidelityStatus: "blocked_by_fidelity",
      visualHygiene: "clean",
    });
    assert.equal(blockedClean.run.verdict, "incomplete");
    assert.equal(blockedClean.attempt?.verdict, "incomplete");
    assert.equal(blockedClean.result?.verdict, "incomplete");
    assert.equal(blockedClean.run.fidelity_status, "blocked_by_fidelity");
    assert.equal(blockedClean.run.physics_verdict, "blocked_by_fidelity");
    assert.equal(blockedClean.run.functional_verdict, "passed");

    // 3. blocked_by_fidelity + visual_hygiene: "failed" tightens monotonically to "failed"
    const blockedFailedVisual = runUiSolverAttempt({
      targetCommit: "2".repeat(40),
      resolvedPrecision: "double",
      explicitFidelityStatus: "blocked_by_fidelity",
      visualHygiene: "failed",
    });
    assert.equal(blockedFailedVisual.run.verdict, "failed");
    assert.equal(blockedFailedVisual.result?.verdict, "failed");
    assert.ok(blockedFailedVisual.result?.verification_reasons.includes("VISUAL_HYGIENE_FAILED"));

    // 4. UNSUPPORTED_COMBINATION & MISSING_RESOLVED_SOLVER_SPEC with clean UI stay "incomplete" (never upgraded to "passed")
    const unsupportedComb = runUiSolverAttempt({
      targetCommit: "4".repeat(40),
      resolvedPrecision: "double",
      unsupportedReason: "FEM GPU hybrid demag unsupported on target adapter",
      visualHygiene: "clean",
    });
    assert.equal(unsupportedComb.run.verdict, "incomplete");
    assert.equal(unsupportedComb.result?.verdict, "incomplete");
    assert.ok(
      unsupportedComb.result?.verification_reasons.some((r) =>
        r.startsWith("UNSUPPORTED_COMBINATION"),
      ),
    );

    const missingSpec = runUiSolverAttempt({
      targetCommit: "3".repeat(40),
      resolvedPrecision: null,
      visualHygiene: "clean",
    });
    assert.equal(missingSpec.run.verdict, "incomplete");
    assert.equal(missingSpec.result?.verdict, "incomplete");
    assert.ok(
      missingSpec.result?.verification_reasons.includes("MISSING_RESOLVED_SOLVER_SPEC"),
    );
  } finally {
    store.close();
    rmSync(tmpDir, { recursive: true, force: true });
  }
});

test("Regression: closing a Mode B UI recorder session while build_up is 'claimed' defers cleanup until completeProvisionJob supplies slot_id", async () => {
  const tmpDir = mkdtempSync(path.join(os.tmpdir(), "fmv-p3-defer-cleanup-"));
  const store = new TestLabStore({
    dbPath: path.join(tmpDir, "hub.sqlite"),
    artifactsDir: path.join(tmpDir, "artifacts"),
  });
  const server = createPortalServer({
    store,
    authMode: "none",
    provisionerToken: "prov-eos-secret",
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const port = (server.address() as { port: number }).port;
  const baseUrl = `http://127.0.0.1:${port}`;
  const masterSha = "9".repeat(40);

  try {
    const alice = store.upsertGitHubUser({ github_id: 950, github_login: "alice-defer" });
    const recorderToken = store.createApiToken({
      owner_user_id: alice.user_id,
      label: "alice-defer-rec",
      scopes: ["ui:recorder"],
    });

    const uiDraft = store.createScenarioDraft({
      scenario_id: "ui-mode-b-claimed-close",
      title: "Mode B Deferred Cleanup While Build-Up Claimed",
      goal: "Ensure closing session during in-flight build_up waits for slot_id before enqueuing cleanup",
      mode: "ui",
      ui_scope: "interface_only",
      target: "fullmag-control-room",
      profile: "fullmag-chromium",
      entrypoint_source: 'import { test } from "@playwright/test";\ntest("x", async () => {});\n',
      steps: [{ step_id: "stage_1", action: "Open" }],
      assertions: [
        {
          assertion_id: "a1",
          step_id: "stage_1",
          kind: "ui.visible",
          locator: { test_id: "root" },
          expected: true,
        },
      ],
    });

    store.upsertRunnerNode({
      node_id: "eos",
      hostname: "eos.lan",
      display_name: "EOS Workstation",
      main_repo: "/repo/fullmag",
      checkouts: [],
      capabilities: ["docker", "nvidia-gpu", "slot-pool"],
      gpu_available: true,
      gpu_devices: [],
    });
    store.upsertRemoteRef({
      ref_name: "master",
      ref_kind: "branch",
      commit_sha: masterSha,
      commit_date: "2026-12-14T00:00:00Z",
      commit_title: "Head on master",
      source: "provisioner_git",
    });

    const createRes = await fetch(`${baseUrl}/api/ui-recorder/sessions`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Authorization: `Bearer ${recorderToken.rawToken}`,
      },
      body: JSON.stringify({
        scenario_id: uiDraft.scenario_id,
        mode: "remote_stream",
        environment_id: "env-fullmag-ui",
        webgl_profile: "swiftshader",
      }),
    });
    assert.equal(createRes.status, 201);
    const createdBody = (await createRes.json()) as {
      session: { recorder_session_id: string; slot_id: string | null };
    };
    const recId = createdBody.session.recorder_session_id;
    assert.equal(createdBody.session.slot_id, null);

    // 1. Provisioner claims build_up (cold slot build starts; slot_id is still null)
    const buildUpJob = store.claimNextProvisionJob({
      node_id: "eos",
      lanes: ["build_up"],
      claimed_by: "prov-eos",
    });
    assert.ok(buildUpJob);
    assert.equal(buildUpJob.status, "claimed");
    assert.equal(buildUpJob.slot_id, null);

    // 2. Operator closes session WHILE build_up is 'claimed' -> MUST NOT enqueue premature slot_id:null cleanup!
    const delRes = await fetch(`${baseUrl}/api/ui-recorder/sessions/${recId}`, {
      method: "DELETE",
      headers: { Authorization: `Bearer ${recorderToken.rawToken}` },
    });
    assert.equal(delRes.status, 200);
    assert.equal(store.getUiRecorderSession(recId)?.status, "closed");

    const prematureCleanup = store.claimNextProvisionJob({
      node_id: "eos",
      lanes: ["cleanup"],
      claimed_by: "prov-eos",
    });
    assert.equal(
      prematureCleanup,
      null,
      "Must NOT enqueue a premature slot_id:null cleanup job while build_up is still claimed",
    );

    // 3. In-flight build_up completes via fullmag-provisioner -> completeProvisionJob records slot_id and immediately enqueues cleanup!
    const slotRoot = path.join(tmpDir, "slot-root");
    const mainRepo = path.join(slotRoot, "fullmag");
    mkdirSync(mainRepo, { recursive: true });
    const attachedPairs: string[] = [];
    const detachedPairs: string[] = [];

    const slotPool = new SlotPoolManager({
      mainRepo,
      projectRoot: slotRoot,
      nodeId: "eos",
      maxSlots: 2,
      diskProbe: async () => ({ freeBytes: 80 * 1024 ** 3, usedPct: 40 }),
      execCommand: slotCommand(slotRoot),
      checkReadiness: async ({ commitSha }: { commitSha: string }) => ({
        cleanGit: true,
        backendCommitSha: commitSha,
        frontendHttpOk: true,
      }),
    });
    const networkRegistry = new RefcountedNetworkRegistry({
      stateFile: path.join(tmpDir, "network-attachments.json"),
      dockerExec: async (args: string[]) => {
        if (args[0] === "network" && args[1] === "connect") {
          attachedPairs.push(`${args[args.length - 1]}@${args[args.length - 2]}`);
        } else if (args[0] === "network" && args[1] === "disconnect") {
          detachedPairs.push(`${args[args.length - 1]}@${args[args.length - 2]}`);
        }
        return { exitCode: 0, stdout: "", stderr: "" };
      },
    });
    const provCtx = {
      nodeId: "eos",
      claimedBy: "prov-eos",
      repoDir: mainRepo,
      projectRoot: slotRoot,
      slotPool,
      networkRegistry,
      attemptToSlot: new Map<string, string>(),
      runnerUiContainer: "fullmagvalid-runner-ui",
      runnerSolverContainer: "fullmagvalid-runner-solver",
      jobHeartbeatMs: 60_000,
      execCmd: async (_bin: string, args: string[]) => {
        if (args[0] === "ps") {
          return {
            exitCode: 0,
            stdout: [
              `${SLOT_PROJECT}-frontend-1\tUp 2m (healthy)\t0.0.0.0:18080->8080/tcp\t${SLOT_PROJECT}\t${SLOT_NETWORK}`,
              `${SLOT_PROJECT}-backend-1\tUp 2m (healthy)\t\t${SLOT_PROJECT}\t${SLOT_NETWORK}`,
            ].join("\n"),
            stderr: "",
          };
        }
        if (args[0] === "inspect") {
          const targetName = args[args.length - 1] ?? "";
          const ip = targetName.includes("frontend") ? "172.28.0.10" : "172.28.0.11";
          return {
            exitCode: 0,
            stdout: JSON.stringify({
              [SLOT_NETWORK]: { IPAddress: ip },
            }),
            stderr: "",
          };
        }
        return { exitCode: 0, stdout: "", stderr: "" };
      },
      portalRequest: async (apiPath: string, body: unknown) => {
        const res = await fetch(`${baseUrl}${apiPath}`, {
          method: "POST",
          headers: {
            "Content-Type": "application/json",
            Authorization: "Bearer prov-eos-secret",
          },
          body: JSON.stringify(body),
        });
        const data = await res.json().catch(() => ({}));
        return { status: res.status, data };
      },
    };

    await executeBuildUpOrExecJob(buildUpJob, provCtx);
    assert.equal(slotPool.getSlot("valid-slot-1")?.state, "leased");
    assert.equal(store.getUiRecorderSession(recId)?.status, "closed");
    assert.equal(store.getUiRecorderSession(recId)?.slot_id, "valid-slot-1");

    const deferredCleanupJob = store.claimNextProvisionJob({
      node_id: "eos",
      lanes: ["cleanup"],
      claimed_by: "prov-eos",
    });
    assert.ok(
      deferredCleanupJob,
      "Expected completeProvisionJob to immediately enqueue deferred cleanup once slot_id is known",
    );
    assert.equal(deferredCleanupJob.slot_id, "valid-slot-1");
    assert.equal(deferredCleanupJob.payload.kind, "ui_recorder_session");
    assert.equal(deferredCleanupJob.payload.recorder_session_id, recId);
    assert.equal(deferredCleanupJob.payload.slot_id, "valid-slot-1");
    assert.equal(
      deferredCleanupJob.payload.attached_network,
      SLOT_NETWORK,
    );

    await executeCleanupJob(deferredCleanupJob, provCtx);
    assert.deepEqual(attachedPairs, [`fullmagvalid-runner-ui@${SLOT_NETWORK}`]);
    assert.deepEqual(detachedPairs, [`fullmagvalid-runner-ui@${SLOT_NETWORK}`]);
    assert.equal(slotPool.getSlot("valid-slot-1")?.state, "warm_idle");
    assert.equal(slotPool.getSlot("valid-slot-1")?.leased_recorder_session_id, null);
  } finally {
    server.closeAllConnections();
    await new Promise<void>((resolve) => server.close(() => resolve()));
    store.close();
    rmSync(tmpDir, { recursive: true, force: true });
  }
});
