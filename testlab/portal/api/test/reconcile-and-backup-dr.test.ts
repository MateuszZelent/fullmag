import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";

import { TestLabStore } from "@testlab/orchestration";
import {
  createPortalServer,
  ReconcileSupervisorLoop,
  WebhookAlertDispatcher,
} from "../dist/index.js";

const __here = path.dirname(fileURLToPath(import.meta.url));
const provisionerServerUrl = new URL("../../../adapters/fullmag-provisioner/server.mjs", import.meta.url);
const slotPoolUrl = new URL("../../../adapters/fullmag-provisioner/slot-pool.mjs", import.meta.url);
const networkRegistryUrl = new URL(
  "../../../adapters/fullmag-provisioner/network-attachments.mjs",
  import.meta.url,
);

const DEFAULT_SOLVER_ASSERTIONS = [
  { assertion_id: "a1", step_id: "s1", kind: "solver.completed" as const },
  {
    assertion_id: "a2",
    step_id: "s1",
    kind: "numeric.close" as const,
    actual: { artifact: "observables.json", field: "mx_final" },
    reference: { field: "mx_final" },
    expected_value: 0,
    atol: 1e-6,
    rtol: 1e-4,
    unit: "1",
  },
];

describe("GPU held_reconciling auto-reconcile, 3-strike quarantine alerts, update-hub.ps1 SQLite rollback & atomic backup-restore.mjs", () => {
  it("auto-dispatches reconcile jobs and releases held_reconciling GPU on confirm-clean, enforces SQLite rollback in update-hub.ps1, and verifies artifact SHA-256 + live-lock guard in backup-restore.mjs", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-rec-dr-"));
    const dbPath = path.join(dir, "hub.sqlite");
    const artifactsDir = path.join(dir, "artifacts");
    const store = new TestLabStore({ dbPath, artifactsDir });
    const alerts: unknown[] = [];

    const server = createPortalServer({
      store,
      provisionerToken: "prov-tok",
      alertDispatchImpl: async (payload) => {
        alerts.push(payload);
      },
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    try {
      // 1. Simulate expired GPU worker lease -> held_reconciling -> ReconcileSupervisorLoop -> confirm-clean -> GPU released!
      store.createScenarioDraft({
        scenario_id: "gpu-rec-scen",
        title: "GPU Reconcile",
        goal: "Auto release GPU",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-solver-gpu",
        steps: [{ step_id: "s1", action: "run" }],
        assertions: DEFAULT_SOLVER_ASSERTIONS,
      });
      store.registerWorker({
        worker_id: "w-gpu",
        worker_type: "runner-solver",
        node_id: "eos",
        environment_ids: ["env-fullmag-solver-gpu"],
        gpu_devices: [
          {
            index: 0,
            uuid: "GPU-11111111-2222-3333-4444-555555555555",
            model: "RTX 3080",
            vram_total_mb: 10240,
          },
        ],
      });
      store.enqueueRun({
        scenario_id: "gpu-rec-scen",
        environment_id: "env-fullmag-solver-gpu",
        requested_solver_spec: {
          engine: "fullmag",
          discretization: "fdm",
          device: "gpu",
          precision: "double",
        },
      });
      const claim = store.claimNextAttempt({
        worker_id: "w-gpu",
        worker_type: "runner-solver",
        node_id: "eos",
        environment_ids: ["env-fullmag-solver-gpu"],
        gpu_devices: [
          {
            index: 0,
            uuid: "GPU-11111111-2222-3333-4444-555555555555",
            model: "RTX 3080",
            vram_total_mb: 10240,
          },
        ],
      })!;
      assert.ok(claim);
      store.transitionExpiredLeasesToReconciling(new Date(Date.now() + 300_000).toISOString());

      const supervisor = new ReconcileSupervisorLoop({
        store,
        onAlert: async (a) => void alerts.push(a),
      });
      const tick = await supervisor.tickOnce();
      assert.equal(tick.dispatched_reconcile_jobs, 1);

      // Calling tickOnce() again while the reconcile job is already queued MUST NOT duplicate jobs
      const dupTick = await supervisor.tickOnce();
      assert.equal(dupTick.dispatched_reconcile_jobs, 0);

      // Fail-closed guard: active compute PIDs remaining on GPU -> 409 and reservation stays held_reconciling
      const dirtyConfirmRes = await fetch(
        `${base}/api/provisioner/reconcile/${claim.attempt_id}/confirm-clean`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json", Authorization: "Bearer prov-tok" },
          body: JSON.stringify({
            node_id: "eos",
            gpu_uuid: "GPU-11111111-2222-3333-4444-555555555555",
            zero_active_compute_pids: false,
            active_compute_pids: [42424],
          }),
        },
      );
      assert.equal(dirtyConfirmRes.status, 409);

      const confirmRes = await fetch(
        `${base}/api/provisioner/reconcile/${claim.attempt_id}/confirm-clean`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json", Authorization: "Bearer prov-tok" },
          body: JSON.stringify({
            node_id: "eos",
            gpu_uuid: "GPU-11111111-2222-3333-4444-555555555555",
            zero_active_compute_pids: true,
          }),
        },
      );
      assert.equal(confirmRes.status, 200);

      // Next run on the exact same GPU UUID can now be claimed immediately without human intervention!
      store.enqueueRun({
        scenario_id: "gpu-rec-scen",
        environment_id: "env-fullmag-solver-gpu",
        force_rerun: true,
        requested_solver_spec: {
          engine: "fullmag",
          discretization: "fdm",
          device: "gpu",
          precision: "double",
        },
      });
      const nextClaim = store.claimNextAttempt({
        worker_id: "w-gpu",
        worker_type: "runner-solver",
        node_id: "eos",
        environment_ids: ["env-fullmag-solver-gpu"],
        gpu_devices: [
          {
            index: 0,
            uuid: "GPU-11111111-2222-3333-4444-555555555555",
            model: "RTX 3080",
            vram_total_mb: 10240,
          },
        ],
      });
      assert.ok(nextClaim, "Expected GPU-1111... to be auto-released and claimable");

      // 2. Review Focus #5: update-hub.ps1 rollback branch MUST restore pre-update SQLite backup and purge -wal/-shm
      const updatePs1 = readFileSync(
        path.resolve(__here, "../../../deploy/windows/update-hub.ps1"),
        "utf8",
      );
      assert.match(updatePs1, /function\s+Restore-PreUpdateSqliteDatabase\b/);
      const rollbackIdx = updatePs1.indexOf("Initiating automatic rollback");
      assert.ok(rollbackIdx > 0);
      const rollbackSection = updatePs1.slice(rollbackIdx, rollbackIdx + 2200);
      assert.match(
        rollbackSection,
        /Restore-PreUpdateSqliteDatabase\s+-BackupPath\s+\$backupFile\s+-DbPath\s+\$dbPath/,
        "Rollback after failed Wait-LocalHealth must restore $backupFile SQLite snapshot",
      );

      // install-hub.ps1 registers FullMagValid-Backup daily snapshot task and AtStartup WSL vEthernet refresh
      const installPs1 = readFileSync(
        path.resolve(__here, "../../../deploy/windows/install-hub.ps1"),
        "utf8",
      );
      assert.match(installPs1, /FullMagValid-Backup/);
      assert.match(installPs1, /backup-restore\.mjs/);
      assert.match(installPs1, /vEthernet \(WSL\*/);

      // 3. backup-restore.mjs records artifacts_sha256, refuses restore while live server holds lock, and detects corrupted artifact on restore
      const backupScript = path.resolve(__here, "../../../deploy/backup-restore.mjs");
      const backupOut = path.join(dir, "bk1");
      const lockFile = `${dbPath}.server.lock`;
      writeFileSync(lockFile, JSON.stringify({ pid: process.pid }), "utf8");

      execFileSync(process.execPath, [
        backupScript,
        "backup",
        "--db",
        dbPath,
        "--artifacts",
        artifactsDir,
        "--out",
        backupOut,
      ]);
      const manifest = JSON.parse(
        readFileSync(path.join(backupOut, "backup-manifest.json"), "utf8"),
      ) as {
        artifacts_sha256: Record<string, string>;
      };
      const artifactKeys = Object.keys(manifest.artifacts_sha256);
      assert.ok(artifactKeys.length >= 1, "Expected per-file artifacts_sha256 in manifest");

      // Restore while live server lock exists -> MUST fail closed (exit non-zero)
      assert.throws(() =>
        execFileSync(
          process.execPath,
          [
            backupScript,
            "restore",
            "--backup",
            backupOut,
            "--db",
            dbPath,
            "--artifacts",
            artifactsDir,
          ],
          { stdio: "pipe" },
        ),
      );

      // Close server/store and remove live lock, then corrupt a backed-up artifact -> restore MUST fail closed without mutating destination or leaking .staging-*
      await new Promise<void>((r) => server.close(() => r()));
      store.close();
      rmSync(lockFile, { force: true });

      const targetRel = artifactKeys[0]!;
      const backedUpArtifactPath = path.join(backupOut, "artifacts", targetRel);
      const originalArtifactBytes = readFileSync(backedUpArtifactPath);
      const liveDestArtifactPath = path.join(artifactsDir, targetRel);
      const liveBytesBeforeFailedRestore = readFileSync(liveDestArtifactPath);
      writeFileSync(backedUpArtifactPath, Buffer.from("CORRUPTED_BYTES_TAMPER"));

      assert.throws(() =>
        execFileSync(
          process.execPath,
          [
            backupScript,
            "restore",
            "--backup",
            backupOut,
            "--db",
            dbPath,
            "--artifacts",
            artifactsDir,
          ],
          { stdio: "pipe" },
        ),
      );
      assert.deepEqual(
        readFileSync(liveDestArtifactPath),
        liveBytesBeforeFailedRestore,
        "Failed restore must leave existing artifacts untouched",
      );
      assert.equal(
        readdirSync(dir).some((entry) => entry.includes(".staging-")),
        false,
        "Failed restore must not leak artifacts.staging-<pid> directories",
      );

      // Restore original artifact bytes in backup, mutate destination, and verify atomic restore recovers both DB and artifacts
      writeFileSync(backedUpArtifactPath, originalArtifactBytes);
      writeFileSync(liveDestArtifactPath, Buffer.from("DEST_MUTATED_AFTER_BACKUP"));
      writeFileSync(`${dbPath}-wal`, Buffer.from("stale-wal"));
      writeFileSync(`${dbPath}-shm`, Buffer.from("stale-shm"));

      execFileSync(
        process.execPath,
        [
          backupScript,
          "restore",
          "--backup",
          backupOut,
          "--db",
          dbPath,
          "--artifacts",
          artifactsDir,
        ],
        { stdio: "pipe" },
      );
      assert.deepEqual(readFileSync(liveDestArtifactPath), originalArtifactBytes);
      assert.equal(existsSync(`${dbPath}-wal`), false);
      assert.equal(existsSync(`${dbPath}-shm`), false);
      assert.equal(
        readdirSync(dir).some((entry) => entry.includes(".staging-")),
        false,
      );
    } finally {
      try {
        server.close();
      } catch {
        // already closed
      }
      try {
        store.close();
      } catch {
        // already closed
      }
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("quarantines only the faulty gpu_uuid after 3 consecutive Xid/ECC hardware failures and dispatches webhook alerts for quarantine, master infra streaks, and all-workers-offline", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-quarantine-alerts-"));
    const dbPath = path.join(dir, "hub.sqlite");
    const artifactsDir = path.join(dir, "artifacts");
    let store = new TestLabStore({ dbPath, artifactsDir });

    const webhookReceived: Array<Record<string, unknown>> = [];
    const webhookServer = http.createServer((req, res) => {
      const chunks: Buffer[] = [];
      req.on("data", (c: Buffer) => chunks.push(c));
      req.on("end", () => {
        webhookReceived.push(JSON.parse(Buffer.concat(chunks).toString("utf8")));
        res.writeHead(200, { "Content-Type": "application/json", Connection: "close" });
        res.end(JSON.stringify({ ok: true }));
      });
    });
    await new Promise<void>((r) => webhookServer.listen(0, "127.0.0.1", r));
    const webhookUrl = `http://127.0.0.1:${(webhookServer.address() as AddressInfo).port}/hooks/alerts`;

    const callbackAlerts: Array<Record<string, unknown>> = [];
    const dispatcher = new WebhookAlertDispatcher({
      webhookUrl,
      dispatchImpl: async (payload) => {
        callbackAlerts.push(payload as unknown as Record<string, unknown>);
      },
    });

    let server = createPortalServer({
      store,
      provisionerToken: "prov-tok",
      alertWebhookUrl: webhookUrl,
      alertDispatchImpl: async (payload) => {
        callbackAlerts.push(payload as Record<string, unknown>);
      },
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    const badGpu = {
      index: 0,
      uuid: "GPU-BAD00000-0000-0000-0000-000000000001",
      model: "RTX 3080 #0",
      vram_total_mb: 10240,
    };
    const goodGpu = {
      index: 1,
      uuid: "GPU-GOOD0000-0000-0000-0000-000000000002",
      model: "RTX 3080 #1",
      vram_total_mb: 10240,
    };

    try {
      store.createScenarioDraft({
        scenario_id: "multi-gpu-quarantine",
        title: "Multi-GPU 3-Strike Quarantine",
        goal: "Quarantine only faulty GPU UUID after 3 Xid/ECC failures",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-solver-gpu",
        steps: [{ step_id: "s1", action: "run" }],
        assertions: DEFAULT_SOLVER_ASSERTIONS,
      });

      store.registerWorker({
        worker_id: "w-mgpu",
        worker_type: "runner-solver",
        node_id: "eos",
        environment_ids: ["env-fullmag-solver-gpu"],
        gpu_devices: [badGpu, goodGpu],
      });

      const hwErrors = [
        "NVRM: Xid (PCI:0000:01:00): 79, GPU has fallen off the bus",
        "CUDA_ERROR_ECC_UNCORRECTABLE: uncorrectable ECC error encountered",
        "NVRM: Xid (PCI:0000:01:00): 31, Ch 00000008, MMU Fault",
      ];

      for (let strike = 1; strike <= 3; strike += 1) {
        store.enqueueRun({
          scenario_id: "multi-gpu-quarantine",
          environment_id: "env-fullmag-solver-gpu",
          target_checkout: "master",
          force_rerun: true,
          requested_solver_spec: {
            engine: "fullmag",
            discretization: "fdm",
            device: "gpu",
            precision: "double",
          },
        });
        const claimed = store.claimNextAttempt({
          worker_id: "w-mgpu",
          worker_type: "runner-solver",
          node_id: "eos",
          environment_ids: ["env-fullmag-solver-gpu"],
          gpu_devices: [badGpu, goodGpu],
        })!;
        assert.equal(claimed.allocated_gpu?.uuid, badGpu.uuid);

        store.completeAttempt(claimed.attempt_id, {
          worker_id: "w-mgpu",
          lease_token: claimed.lease_token,
          lease_generation: claimed.lease_generation,
          status: "failed",
          verdict: "infra_error",
          target_confirmed_stopped: false,
          message: hwErrors[strike - 1],
        });

        const res = await fetch(
          `${base}/api/provisioner/reconcile/${claimed.attempt_id}/confirm-clean`,
          {
            method: "POST",
            headers: {
              "Content-Type": "application/json",
              Authorization: "Bearer prov-tok",
              Connection: "close",
            },
            body: JSON.stringify({
              node_id: "eos",
              gpu_uuid: badGpu.uuid,
              zero_active_compute_pids: true,
              hardware_error: hwErrors[strike - 1],
            }),
          },
        );
        assert.equal(res.status, 200);
        const body = (await res.json()) as {
          gpu_quarantined: boolean;
          consecutive_hardware_failures: number;
        };
        assert.equal(body.consecutive_hardware_failures, strike);
        assert.equal(body.gpu_quarantined, strike >= 3);
      }

      // Webhook & callback alert for gpu_quarantined fired immediately on strike 3
      assert.ok(
        webhookReceived.some(
          (p) =>
            p.kind === "gpu_quarantined" &&
            (p.details as Record<string, unknown>)?.gpu_uuid === badGpu.uuid,
        ),
        "Expected HTTP webhook POST for gpu_quarantined",
      );
      assert.ok(
        callbackAlerts.some(
          (p) =>
            p.kind === "gpu_quarantined" &&
            (p.details as Record<string, unknown>)?.gpu_uuid === badGpu.uuid,
        ),
      );

      // Subsequent run MUST skip quarantined badGpu and claim healthy goodGpu on the same node!
      store.enqueueRun({
        scenario_id: "multi-gpu-quarantine",
        environment_id: "env-fullmag-solver-gpu",
        force_rerun: true,
        requested_solver_spec: {
          engine: "fullmag",
          discretization: "fdm",
          device: "gpu",
          precision: "double",
        },
      });
      const healthyClaim = store.claimNextAttempt({
        worker_id: "w-mgpu",
        worker_type: "runner-solver",
        node_id: "eos",
        environment_ids: ["env-fullmag-solver-gpu"],
        gpu_devices: [badGpu, goodGpu],
      });
      assert.ok(healthyClaim, "Healthy sibling GPU on same host must remain schedulable");
      assert.equal(healthyClaim.allocated_gpu?.uuid, goodGpu.uuid);

      // Supervisor tick detects 3 consecutive infra_error runs on master AND all-workers-offline when heartbeat ages out
      const supervisor = new ReconcileSupervisorLoop({
        store,
        alertDispatcher: dispatcher,
      });
      const masterAlertTick = await supervisor.tickOnce();
      assert.ok(masterAlertTick.quarantined_gpus.includes(badGpu.uuid));
      assert.ok(
        webhookReceived.some((p) => p.kind === "master_consecutive_infra_failures"),
        "Expected webhook alert for 3 consecutive infra_error runs on master",
      );

      // Age worker heartbeat into the past so all registered workers are offline
      const rawDb = new DatabaseSync(dbPath);
      try {
        rawDb.exec("UPDATE workers SET last_heartbeat_at = '2020-01-01T00:00:00.000Z'");
      } finally {
        rawDb.close();
      }
      const offlineTick = await supervisor.tickOnce();
      assert.ok(offlineTick.alerts_sent >= 1);
      assert.ok(
        webhookReceived.some((p) => p.kind === "all_workers_offline"),
        "Expected webhook alert when all registered workers expire offline",
      );

      // Verify GPU quarantine survives store close & reopen via security_audit_log hydration
      server.closeAllConnections();
      await new Promise<void>((r) => server.close(() => r()));
      store.close();

      store = new TestLabStore({ dbPath, artifactsDir });
      assert.equal(store.isGpuQuarantined(badGpu.uuid), true);
      assert.equal(store.isGpuQuarantined(goodGpu.uuid), false);

      // Release goodGpu's active claim before running unquarantine & streak-reset regression checks
      if (healthyClaim) {
        store.cancelRun(healthyClaim.lab_run_id, "cleanup before streak-reset regression check");
        store.completeAttempt(healthyClaim.attempt_id, {
          worker_id: "w-mgpu",
          lease_token: healthyClaim.lease_token,
          lease_generation: healthyClaim.lease_generation,
          status: "cancelled",
          target_confirmed_stopped: true,
        });
      }

      // Regression #1a: clearGpuQuarantine -> supervisor.tickOnce() MUST NOT replay historical Xid/ECC attempts and re-quarantine!
      assert.equal(store.clearGpuQuarantine(badGpu.uuid, "admin"), true);
      assert.equal(store.isGpuQuarantined(badGpu.uuid), false);

      const postClearSupervisor = new ReconcileSupervisorLoop({ store });
      const postClearTick = await postClearSupervisor.tickOnce();
      assert.equal(
        postClearTick.quarantined_gpus.includes(badGpu.uuid),
        false,
        "tickOnce() after clearGpuQuarantine must not replay historical faults",
      );
      assert.equal(store.isGpuQuarantined(badGpu.uuid), false);

      // Reopen store + start server again to verify unquarantined state + watermark also survive restart
      store.close();
      store = new TestLabStore({ dbPath, artifactsDir });
      assert.equal(store.isGpuQuarantined(badGpu.uuid), false);

      server = createPortalServer({
        store,
        provisionerToken: "prov-tok",
        alertWebhookUrl: webhookUrl,
      });
      await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
      const reopenedBase = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

      // Re-register worker heartbeat so w-mgpu is online
      store.registerWorker({
        worker_id: "w-mgpu",
        worker_type: "runner-solver",
        node_id: "eos",
        environment_ids: ["env-fullmag-solver-gpu"],
        gpu_devices: [badGpu, goodGpu],
      });

      const reopenedSupervisor = new ReconcileSupervisorLoop({ store });
      await reopenedSupervisor.tickOnce();
      assert.equal(store.isGpuQuarantined(badGpu.uuid), false);

      // Regression #1b: 2 strikes -> 1 healthy completed GPU run -> 1 strike MUST reset consecutive streak to 1 (NOT quarantine!)
      for (let preStrike = 1; preStrike <= 2; preStrike += 1) {
        store.enqueueRun({
          scenario_id: "multi-gpu-quarantine",
          environment_id: "env-fullmag-solver-gpu",
          force_rerun: true,
          requested_solver_spec: {
            engine: "fullmag",
            discretization: "fdm",
            device: "gpu",
            precision: "double",
          },
        });
        const c = store.claimNextAttempt({
          worker_id: "w-mgpu",
          worker_type: "runner-solver",
          node_id: "eos",
          environment_ids: ["env-fullmag-solver-gpu"],
          gpu_devices: [badGpu],
        })!;
        assert.equal(c.allocated_gpu?.uuid, badGpu.uuid);
        store.completeAttempt(c.attempt_id, {
          worker_id: "w-mgpu",
          lease_token: c.lease_token,
          lease_generation: c.lease_generation,
          status: "failed",
          verdict: "infra_error",
          target_confirmed_stopped: false,
          message: `NVRM: Xid (PCI:0000:01:00): 79 transient strike ${preStrike}`,
        });
        const recRes = await fetch(
          `${reopenedBase}/api/provisioner/reconcile/${c.attempt_id}/confirm-clean`,
          {
            method: "POST",
            headers: {
              "Content-Type": "application/json",
              Authorization: "Bearer prov-tok",
              Connection: "close",
            },
            body: JSON.stringify({
              node_id: "eos",
              gpu_uuid: badGpu.uuid,
              zero_active_compute_pids: true,
              hardware_error: `NVRM: Xid (PCI:0000:01:00): 79 transient strike ${preStrike}`,
            }),
          },
        );
        assert.equal(recRes.status, 200);
        const recBody = (await recRes.json()) as {
          gpu_quarantined: boolean;
          consecutive_hardware_failures: number;
        };
        assert.equal(recBody.consecutive_hardware_failures, preStrike);
        assert.equal(recBody.gpu_quarantined, false);
      }

      // Healthy completed GPU run on badGpu resets consecutive streak back to 0
      store.enqueueRun({
        scenario_id: "multi-gpu-quarantine",
        environment_id: "env-fullmag-solver-gpu",
        force_rerun: true,
        requested_solver_spec: {
          engine: "fullmag",
          discretization: "fdm",
          device: "gpu",
          precision: "double",
        },
      });
      const passClaim = store.claimNextAttempt({
        worker_id: "w-mgpu",
        worker_type: "runner-solver",
        node_id: "eos",
        environment_ids: ["env-fullmag-solver-gpu"],
        gpu_devices: [badGpu],
      })!;
      assert.equal(passClaim.allocated_gpu?.uuid, badGpu.uuid);
      store.uploadAttemptArtifact(passClaim.attempt_id, {
        worker_id: "w-mgpu",
        lease_token: passClaim.lease_token,
        lease_generation: passClaim.lease_generation,
        relative_path: "observables.json",
        content_type: "application/json",
        content_base64: Buffer.from(JSON.stringify({ mx_final: 0 })).toString("base64"),
      });
      const healthyRun = store.completeAttempt(passClaim.attempt_id, {
        worker_id: "w-mgpu",
        lease_token: passClaim.lease_token,
        lease_generation: passClaim.lease_generation,
        status: "completed",
        solver_completed: true,
        solver_exit_code: 0,
        solver_duration_ms: 50,
        target_execution_id: passClaim.lab_run_id,
        target_confirmed_stopped: true,
        confirmed_gpu_uuid: badGpu.uuid,
        resolved_profile: passClaim.requested_profile,
        resolved_lane: "fdm_gpu",
        resolved_solver_spec: {
          engine: "fullmag",
          discretization: "fdm",
          device: "gpu",
          precision: "double",
          gpu_uuid: badGpu.uuid,
        },
        fidelity_status: "verified",
        telemetry: {
          requested_profile: passClaim.requested_profile,
          resolved_profile: passClaim.requested_profile,
          target_execution_id: passClaim.lab_run_id,
          telemetry_profile_version: "telemetry/v1-gpu",
          telemetry_complete: true,
          missing_required_metrics: [],
          cpu_time_s: 0.1,
          cpu_avg_pct: 30,
          cpu_peak_pct: 60,
          ram_peak_bytes: 1024 * 1024,
          gpu_device_id: badGpu.uuid,
          gpu_driver_version: "560.35",
          gpu_avg_util_pct: 55,
          gpu_peak_util_pct: 85,
          vram_peak_bytes: 64 * 1024 * 1024,
          gpu_devices: [],
          telemetry_jsonl_path: null,
          telemetry_jsonl_sha256: null,
        },
      });
      assert.equal(healthyRun.status, "completed");

      await reopenedSupervisor.tickOnce();

      // Now 1 new Xid failure after the healthy GPU run MUST be counted as strike 1 (NOT strike 3 quarantine!)
      store.enqueueRun({
        scenario_id: "multi-gpu-quarantine",
        environment_id: "env-fullmag-solver-gpu",
        force_rerun: true,
        requested_solver_spec: {
          engine: "fullmag",
          discretization: "fdm",
          device: "gpu",
          precision: "double",
        },
      });
      const postHealthyStrikeClaim = store.claimNextAttempt({
        worker_id: "w-mgpu",
        worker_type: "runner-solver",
        node_id: "eos",
        environment_ids: ["env-fullmag-solver-gpu"],
        gpu_devices: [badGpu],
      })!;
      assert.equal(postHealthyStrikeClaim.allocated_gpu?.uuid, badGpu.uuid);
      store.completeAttempt(postHealthyStrikeClaim.attempt_id, {
        worker_id: "w-mgpu",
        lease_token: postHealthyStrikeClaim.lease_token,
        lease_generation: postHealthyStrikeClaim.lease_generation,
        status: "failed",
        verdict: "infra_error",
        target_confirmed_stopped: false,
        message: "CUDA_ERROR_ECC_UNCORRECTABLE: post-healthy single strike",
      });
      const postHealthyConfirm = await fetch(
        `${reopenedBase}/api/provisioner/reconcile/${postHealthyStrikeClaim.attempt_id}/confirm-clean`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json", Authorization: "Bearer prov-tok" },
          body: JSON.stringify({
            node_id: "eos",
            gpu_uuid: badGpu.uuid,
            zero_active_compute_pids: true,
            hardware_error: "CUDA_ERROR_ECC_UNCORRECTABLE: post-healthy single strike",
          }),
        },
      );
      assert.equal(postHealthyConfirm.status, 200);
      const postHealthyBody = (await postHealthyConfirm.json()) as {
        gpu_quarantined: boolean;
        consecutive_hardware_failures: number;
      };
      assert.equal(postHealthyBody.consecutive_hardware_failures, 1);
      assert.equal(postHealthyBody.gpu_quarantined, false);
      assert.equal(store.isGpuQuarantined(badGpu.uuid), false);
    } finally {
      try {
        server.closeAllConnections();
        server.close();
      } catch {
        // already closed
      }
      webhookServer.closeAllConnections();
      webhookServer.close();
      try {
        store.close();
      } catch {
        // already closed
      }
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("executes provisioner reconcile lane with nvidia-smi PID verification, protects newly leased / Multi-GPU slots from late reconcile eviction, rolls back failed post-acquire slot leases, and verifies Restore-PreUpdateSqliteDatabase", async () => {
    const { runConcurrentProvisionerLoops } = (await import(provisionerServerUrl.href)) as {
      runConcurrentProvisionerLoops: (cfg: Record<string, unknown>) => Promise<void>;
    };
    const { SlotPoolManager } = (await import(slotPoolUrl.href)) as {
      SlotPoolManager: new (cfg: Record<string, unknown>) => {
        acquireSlot: (req: Record<string, unknown>) => Promise<{ slotId: string; composeProject: string }>;
        getSlot: (id: string) => { state: string; leased_attempt_id: string | null } | null;
        listSlots: () => Array<Record<string, unknown>>;
      };
    };
    const { RefcountedNetworkRegistry } = (await import(networkRegistryUrl.href)) as {
      RefcountedNetworkRegistry: new (cfg: Record<string, unknown>) => {
        attach: (ctr: string, net: string, att: string) => Promise<unknown>;
        getActiveAttempts: (ctr: string, net: string) => string[];
      };
    };

    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-prov-reconcile-e2e-"));
    const mainRepo = path.join(dir, "fullmag");
    mkdirSync(path.join(mainRepo, "scripts"), { recursive: true });
    writeFileSync(path.join(mainRepo, "scripts", "docker_dev.py"), "# stub\n");
    const dbPath = path.join(dir, "hub.sqlite");
    const artifactsDir = path.join(dir, "artifacts");
    const store = new TestLabStore({ dbPath, artifactsDir });
    const server = createPortalServer({ store, provisionerToken: "prov-tok" });
    const abortController = new AbortController();
    let loopsPromise: Promise<void> | null = null;
    try {
      await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
      const portalUrl = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

      const gpuUuid = "GPU-99999999-8888-7777-6666-555555555555";
      const shaA = "a".repeat(40);
      const digest = "1234567890abcdef";
      const secondProject = "fullmag-worktree-valid-slot-2-" + digest;
      const execCalls: string[][] = [];
      let failMkdirOnce = false;

      const networkRegistry = new RefcountedNetworkRegistry({
        stateFile: path.join(dir, "network-attachments.json"),
        dockerExec: async () => ({ exitCode: 0, stdout: JSON.stringify([{ Containers: {} }]), stderr: "" }),
      });

      const slotPool = new SlotPoolManager({
        mainRepo,
        projectRoot: dir,
        nodeId: "eos",
        maxSlots: 2,
        diskProbe: async () => ({ freeBytes: 80 * 1024 ** 3, usedPct: 40 }),
        execCommand: async (bin: string, args: string[]) => {
          execCalls.push([bin, ...args]);
          if (args.includes("scripts/fullmag_storage.py") && args.includes("register")) {
            const slot = args[args.indexOf("--task-id") + 1]!;
            const registration = {
              owner: "fullmagvalid", task_id: slot, state: "active",
              worktree_id: slot + "-" + digest, repo_root: path.join(dir, "worktrees", slot),
            };
            return { exitCode: 0, stdout: JSON.stringify(registration), stderr: "" };
          }
          return { exitCode: 0, stdout: "", stderr: "" };
        },
        checkReadiness: async ({ commitSha, needsUi }: { commitSha: string; needsUi: boolean }) => ({
          cleanGit: true,
          backendCommitSha: commitSha,
          frontendHttpOk: needsUi,
        }),
      });

      store.createScenarioDraft({
        scenario_id: "prov-rec-e2e",
        title: "Provisioner Reconcile E2E",
        goal: "End-to-end nvidia-smi reconcile & slot lease guards",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-solver-gpu",
        steps: [{ step_id: "s1", action: "run" }],
        assertions: DEFAULT_SOLVER_ASSERTIONS,
      });
      store.registerWorker({
        worker_id: "w-gpu-e2e",
        worker_type: "runner-solver",
        node_id: "eos",
        environment_ids: ["env-fullmag-solver-gpu"],
        gpu_devices: [{ index: 0, uuid: gpuUuid, model: "RTX 4090", vram_total_mb: 24576 }],
      });
      store.enqueueRun({
        scenario_id: "prov-rec-e2e",
        environment_id: "env-fullmag-solver-gpu",
        requested_solver_spec: {
          engine: "fullmag",
          discretization: "fdm",
          device: "gpu",
          precision: "double",
        },
      });
      const claim = store.claimNextAttempt({
        worker_id: "w-gpu-e2e",
        worker_type: "runner-solver",
        node_id: "eos",
        environment_ids: ["env-fullmag-solver-gpu"],
        gpu_devices: [{ index: 0, uuid: gpuUuid, model: "RTX 4090", vram_total_mb: 24576 }],
      })!;
      store.transitionExpiredLeasesToReconciling(new Date(Date.now() + 300_000).toISOString());

      // Pre-lease valid-slot-1 to a NEW active attempt ('att-new-active') so a late reconcile for an old attempt must NOT evict it
      const active = await slotPool.acquireSlot({ attemptId: "att-new-active", commitSha: shaA, needsUi: false });
      await networkRegistry.attach(
        "testlab-runner-solver-1",
        active.composeProject + "_fullmag",
        "att-new-active",
      );

      loopsPromise = runConcurrentProvisionerLoops({
        portalUrl,
        token: "prov-tok",
        nodeId: "eos",
        mainRepo,
        slotPool,
        networkRegistry,
        signal: abortController.signal,
        waitMs: 250,
        pollIdleMs: 15,
        execCommand: async (bin: string, args: string[]) => {
          execCalls.push([bin, ...args]);
          if (bin === "nvidia-smi") {
            return { exitCode: 0, stdout: "\n", stderr: "" };
          }
          if (bin === "docker" && args[0] === "ps") {
            return {
              exitCode: 0,
              stdout: secondProject + "-backend-1\tUp (healthy)\t\t" + secondProject + "\t" + secondProject + "_fullmag",
              stderr: "",
            };
          }
          if (bin === "docker" && args.includes("mkdir") && failMkdirOnce) {
            assert.equal(args[1], secondProject + "-backend-1");
            failMkdirOnce = false;
            return { exitCode: 1, stdout: "", stderr: "simulated container mkdir failure" };
          }
          return { exitCode: 0, stdout: "", stderr: "" };
        },
      });

      // 1. ReconcileSupervisorLoop dispatches reconcile job -> provisioner runs nvidia-smi and calls confirm-clean -> GPU released!
      const supervisor = new ReconcileSupervisorLoop({ store });
      const tick = await supervisor.tickOnce();
      assert.equal(tick.dispatched_reconcile_jobs, 1);

      const deadline = Date.now() + 10_000;
      while (Date.now() < deadline) {
        const runNow = store.getRun(claim.lab_run_id);
        if (runNow && runNow.status !== "reconciling") break;
        await new Promise((r) => setTimeout(r, 20));
      }
      assert.equal(store.getRun(claim.lab_run_id)?.status, "completed");
      assert.ok(
        execCalls.some(
          (c) =>
            c[0] === "nvidia-smi" &&
            c.includes(`--id=${gpuUuid}`) &&
            c.includes("--query-compute-apps=pid") &&
            c.includes("--format=csv,noheader"),
        ),
        "Expected provisioner reconcile lane to query nvidia-smi compute PIDs for the held GPU UUID",
      );

      // 2. Task 4 Carried Ledger #1: Late reconcile job referencing valid-slot-1 for old attempt MUST NOT evict 'att-new-active'
      const lateReconcile = store.enqueueProvisionJob({
        node_id: "eos",
        lane: "reconcile",
        slot_id: "valid-slot-1",
        payload: {
          mode: "reconcile",
          reason: "PROVISIONER_LEASE_EXPIRED",
          slot_id: "valid-slot-1",
          attempt_id: "att-stale-old",
        },
      });
      const lateDeadline = Date.now() + 10_000;
      while (Date.now() < lateDeadline) {
        if (store.getProvisionJob(lateReconcile.job_id)?.status === "completed") break;
        await new Promise((r) => setTimeout(r, 20));
      }
      assert.equal(store.getProvisionJob(lateReconcile.job_id)?.status, "completed");
      assert.equal(slotPool.getSlot("valid-slot-1")?.state, "leased");
      assert.equal(slotPool.getSlot("valid-slot-1")?.leased_attempt_id, "att-new-active");

      // 3. Task 4 Carried Ledger #2: Post-acquire failure in executeBuildUpOrExecJob rolls back slot lease cleanly
      failMkdirOnce = true;
      const failingBuild = store.enqueueProvisionJob({
        node_id: "eos",
        lane: "build_up",
        requested_commit_sha: shaA,
        payload: {
          mode: "reuse_or_build",
          worker_id: "runner-solver-1",
          target_commit: shaA,
          needs_frontend: false,
          ephemeral_attempt_id: "att-post-acquire-fail",
        },
      });
      const failDeadline = Date.now() + 10_000;
      while (Date.now() < failDeadline) {
        if (store.getProvisionJob(failingBuild.job_id)?.status === "failed") break;
        await new Promise((r) => setTimeout(r, 20));
      }
      assert.equal(store.getProvisionJob(failingBuild.job_id)?.status, "failed");
      assert.equal(failMkdirOnce, false, "The failure must occur inside the leased backend after network selection");
      assert.notEqual(
        slotPool.getSlot("valid-slot-2")?.state,
        "leased",
        "Failed post-acquire workspace setup must release valid-slot-2 instead of stranding it in leased state",
      );

      // 4. Verify Restore-PreUpdateSqliteDatabase embedded integrity_check script & WAL/SHM cleanup in update-hub.ps1
      const updatePs1 = readFileSync(
        path.resolve(__here, "../../../deploy/windows/update-hub.ps1"),
        "utf8",
      );
      assert.match(updatePs1, /foreach\s*\(\$suffix\s+in\s+@\("-wal",\s*"-shm"/);
      const restoreVerifyMatch = updatePs1.match(/\$verifyRestoreScript\s*=\s*@'\r?\n([\s\S]*?)\r?\n'@/);
      assert.ok(restoreVerifyMatch?.[1], "Expected $verifyRestoreScript here-string in Restore-PreUpdateSqliteDatabase");
      execFileSync(process.execPath, ["--no-warnings", "-e", restoreVerifyMatch[1], dbPath], {
        stdio: "pipe",
      });
      const corruptDbPath = path.join(dir, "corrupt.sqlite");
      writeFileSync(corruptDbPath, Buffer.from("not-a-valid-sqlite-file"));
      assert.throws(() =>
        execFileSync(process.execPath, ["--no-warnings", "-e", restoreVerifyMatch[1]!, corruptDbPath], {
          stdio: "pipe",
        }),
      );

      abortController.abort();
      await loopsPromise;
    } finally {
      abortController.abort();
      await loopsPromise?.catch(() => {});
      server.closeAllConnections();
      await new Promise<void>((r) => server.close(() => r()));
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
