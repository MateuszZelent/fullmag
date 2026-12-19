import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, truncateSync, writeFileSync } from "node:fs";
import http from "node:http";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { Readable } from "node:stream";
import { describe, it } from "node:test";

import { RetentionGcLoop, TestLabStore } from "@testlab/orchestration";
import { WorkerProtocolClient, WorkerProtocolError, WorkerRunnerLoop } from "@testlab/worker-common";
import { createPortalServer, parseSingleByteRange } from "../dist/index.js";

function listAllFilesRecursive(rootDir: string): string[] {
  if (!existsSync(rootDir)) return [];
  const out: string[] = [];
  for (const entry of readdirSync(rootDir, { withFileTypes: true })) {
    const full = path.join(rootDir, entry.name);
    if (entry.isDirectory()) {
      out.push(...listAllFilesRecursive(full));
    } else {
      out.push(full);
    }
  }
  return out;
}

describe("Streaming binary artifacts-stream (<4 MiB buffer), package_sha256 immutability & RetentionGcLoop", () => {
  it("streams binary upload with SHA-256 verification, cleans up .tmp on mismatch/traversal, keeps package_sha256 directory untouched on campaigns, and protects release_gate runs in GC", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-stream-gc-"));
    const artifactsDir = path.join(dir, "artifacts");
    const store = new TestLabStore({ dbPath: path.join(dir, "hub.sqlite"), artifactsDir });
    const server = createPortalServer({
      store,
      workerCredentials: [
        {
          token: "w-tok",
          worker_id: "solver-1",
          worker_type: "runner-solver",
          allowed_environment_ids: ["env-fullmag-solver"],
        },
      ],
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    try {
      const scen = store.createScenarioDraft({
        scenario_id: "stream-immut-study",
        title: "Stream & immutability",
        goal: "Test binary stream and package immutability",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-solver-cpu",
        entrypoint_source: "print('canonical v1')\n",
        steps: [{ step_id: "s1", action: "run" }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "observables.json", field: "mx_final" },
            reference: { field: "mx_final" },
            expected_value: 0,
            atol: 1e-6,
            rtol: 1e-4,
            unit: "1",
          },
        ],
      });
      const ver = store.getVersion(scen.latest_version_id)!;
      const pkgDir = path.join(artifactsDir, "packages", ver.package_sha256);
      const pkgFilesBefore = readdirSync(pkgDir).sort();

      // 1. Launching a campaign with variant scripts MUST NOT write into artifacts/packages/<package_sha256>/
      const camp = store.createScenarioCampaign({
        scenario_id: "stream-immut-study",
        title: "Immutability check",
        target_commit: "a".repeat(40),
        variants: [
          {
            variant_id: "fdm-cpu-fp64",
            label: "FDM CPU FP64",
            enabled: true,
            spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
          },
        ],
      });
      assert.deepEqual(readdirSync(pkgDir).sort(), pkgFilesBefore, "package_sha256 directory mutated!");
      const campaignVariantsDir = path.join(artifactsDir, "campaigns", camp.campaign_id, "variants");
      assert.ok(existsSync(path.join(artifactsDir, "campaigns", camp.campaign_id)));
      assert.ok(existsSync(campaignVariantsDir), "expected variants/ directory inside campaign overlay");
      const variantFilesOnDisk = readdirSync(campaignVariantsDir);
      assert.equal(variantFilesOnDisk.length, 1);
      assert.ok(variantFilesOnDisk[0]!.endsWith(".py"));

      // 2. Claim attempt & test streaming binary upload + Review Focus #3 (bad SHA-256 & path traversal cleanup)
      store.registerWorker({
        worker_id: "solver-1",
        worker_type: "runner-solver",
        environment_ids: ["env-fullmag-solver"],
      });
      const claim = store.claimNextAttempt({
        worker_id: "solver-1",
        worker_type: "runner-solver",
        environment_ids: ["env-fullmag-solver"],
      })!;

      // Verify worker package resolution resolves the campaign variant script ONLY when attempt_id is passed
      const workerClient = new WorkerProtocolClient({
        baseUrl: base,
        workerToken: "w-tok",
      });
      const rawImmutablePkg = await workerClient.fetchPackage(ver.package_sha256);
      assert.deepEqual(Object.keys(rawImmutablePkg.files).sort(), pkgFilesBefore);

      const attemptOverlayPkg = await workerClient.fetchPackage(ver.package_sha256, claim.attempt_id);
      const expectedScriptPath = claim.requested_solver_spec?.script_path;
      assert.ok(expectedScriptPath, "expected campaign attempt to carry script_path");
      assert.ok(
        Object.hasOwn(attemptOverlayPkg.files, expectedScriptPath!),
        `expected campaign script '${expectedScriptPath}' in attempt package bundle`,
      );

      const badShaRes = await fetch(
        `${base}/api/workers/attempts/${claim.attempt_id}/artifacts-stream?path=field_snapshot.bin&role=worker`,
        {
          method: "PUT",
          headers: {
            Authorization: "Bearer w-tok",
            "Content-Type": "application/octet-stream",
            "X-Worker-Id": "solver-1",
            "X-Lease-Token": claim.lease_token,
            "X-Lease-Generation": String(claim.lease_generation),
            "X-Content-Sha256": "0".repeat(64),
          },
          body: Buffer.from("corrupted-stream-payload"),
        },
      );
      assert.equal(badShaRes.status, 400);
      assert.equal(
        existsSync(path.join(artifactsDir, "attempts", claim.attempt_id, "field_snapshot.bin")),
        false,
      );
      assert.equal(store.listAttemptArtifacts(claim.attempt_id).length, 0);

      // Valid 8 MiB chunked stream succeeds and matches SHA-256
      const chunk = Buffer.alloc(1024 * 1024, 0x5a);
      const hasher = createHash("sha256");
      for (let i = 0; i < 8; i += 1) hasher.update(chunk);
      const expectedSha = hasher.digest("hex");
      let emitted = 0;
      const nodeStream = Readable.from(
        (async function* () {
          while (emitted < 8) {
            emitted += 1;
            yield chunk;
          }
        })(),
      );

      const okRes = await fetch(
        `${base}/api/workers/attempts/${claim.attempt_id}/artifacts-stream?path=snapshots/final.tar.zst&role=worker`,
        {
          method: "PUT",
          // @ts-expect-error Node fetch duplex streaming
          duplex: "half",
          headers: {
            Authorization: "Bearer w-tok",
            "Content-Type": "application/octet-stream",
            "X-Worker-Id": "solver-1",
            "X-Lease-Token": claim.lease_token,
            "X-Lease-Generation": String(claim.lease_generation),
            "X-Content-Sha256": expectedSha,
          },
          body: nodeStream as unknown as BodyInit,
        },
      );
      assert.equal(okRes.status, 201);
      const okBody = (await okRes.json()) as {
        artifact: { relative_path: string; size_bytes: number; sha256: string; producer: string };
      };
      assert.equal(okBody.artifact.relative_path, "snapshots/final.tar.zst");
      assert.equal(okBody.artifact.size_bytes, 8 * 1024 * 1024);
      assert.equal(okBody.artifact.sha256, expectedSha);
      assert.equal(okBody.artifact.producer, "worker");

      // 3. RetentionGcLoop defaults to dryRun=true and protects release_gate runs even when > 30 days old
      const gc = new RetentionGcLoop(store, artifactsDir);
      const dry = gc.runOnce({ nowMs: Date.now() + 45 * 86_400_000 });
      assert.equal(dry.dry_run, true);
      assert.ok(existsSync(path.join(artifactsDir, "attempts", claim.attempt_id, "snapshots", "final.tar.zst")));
    } finally {
      server.close();
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("enforces upfront traversal/auth/lease checks, 64 MiB text/JSON vs 512 MiB binary caps, aborted socket .tmp cleanup, and WorkerProtocolClient.uploadArtifactStream", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-stream-edge-"));
    const artifactsDir = path.join(dir, "artifacts");
    const store = new TestLabStore({ dbPath: path.join(dir, "hub.sqlite"), artifactsDir });
    const server = createPortalServer({
      store,
      workerCredentials: [
        {
          token: "w-tok-1",
          worker_id: "solver-1",
          worker_type: "runner-solver",
          allowed_environment_ids: ["env-fullmag-solver"],
        },
      ],
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const port = (server.address() as AddressInfo).port;
    const base = `http://127.0.0.1:${port}`;

    try {
      store.createScenarioDraft({
        scenario_id: "stream-limits-study",
        title: "Stream limits",
        goal: "Test stream limits and cleanup",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-solver-cpu",
        entrypoint_source: "print('limits')\n",
        steps: [{ step_id: "s1", action: "run" }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "observables.json", field: "mx_final" },
            reference: { field: "mx_final" },
            expected_value: 0,
            atol: 1e-6,
            rtol: 1e-4,
            unit: "1",
          },
        ],
      });
      store.enqueueRun({
        scenario_id: "stream-limits-study",
        environment_id: "env-fullmag-solver",
      });
      store.registerWorker({
        worker_id: "solver-1",
        worker_type: "runner-solver",
        environment_ids: ["env-fullmag-solver"],
      });
      const claim = store.claimNextAttempt({
        worker_id: "solver-1",
        worker_type: "runner-solver",
        environment_ids: ["env-fullmag-solver"],
      })!;

      const validPayload = Buffer.from("hello-stream");
      const validSha = createHash("sha256").update(validPayload).digest("hex");

      // 1. Unauthorized token rejected upfront (401)
      const unauthRes = await fetch(
        `${base}/api/workers/attempts/${claim.attempt_id}/artifacts-stream?path=ok.bin&role=worker`,
        {
          method: "PUT",
          headers: {
            Authorization: "Bearer bad-tok",
            "X-Worker-Id": "solver-1",
            "X-Lease-Token": claim.lease_token,
            "X-Lease-Generation": String(claim.lease_generation),
            "X-Content-Sha256": validSha,
          },
          body: validPayload,
        },
      );
      assert.equal(unauthRes.status, 401);

      // 2. Path traversal rejected upfront BEFORE creating any directory or .tmp file (400)
      for (const badPath of ["../escape.bin", "nested/../../escape.bin", "/etc/passwd"]) {
        const travRes = await fetch(
          `${base}/api/workers/attempts/${claim.attempt_id}/artifacts-stream?path=${encodeURIComponent(badPath)}&role=worker`,
          {
            method: "PUT",
            headers: {
              Authorization: "Bearer w-tok-1",
              "X-Worker-Id": "solver-1",
              "X-Lease-Token": claim.lease_token,
              "X-Lease-Generation": String(claim.lease_generation),
              "X-Content-Sha256": validSha,
            },
            body: validPayload,
          },
        );
        assert.equal(travRes.status, 400);
      }
      assert.equal(existsSync(path.join(artifactsDir, "attempts", claim.attempt_id)), false);

      // 3. Stale/invalid lease rejected upfront BEFORE creating any .tmp file (409)
      const badLeaseRes = await fetch(
        `${base}/api/workers/attempts/${claim.attempt_id}/artifacts-stream?path=ok.bin&role=worker`,
        {
          method: "PUT",
          headers: {
            Authorization: "Bearer w-tok-1",
            "X-Worker-Id": "solver-1",
            "X-Lease-Token": "wrong-lease-token",
            "X-Lease-Generation": String(claim.lease_generation),
            "X-Content-Sha256": validSha,
          },
          body: validPayload,
        },
      );
      assert.equal(badLeaseRes.status, 409);
      assert.equal(existsSync(path.join(artifactsDir, "attempts", claim.attempt_id)), false);

      // 4. Aborted client socket mid-stream cleans up .tmp file completely
      await new Promise<void>((resolve) => {
        let destroyedByTest = false;
        const req = http.request({
          hostname: "127.0.0.1",
          port,
          method: "PUT",
          path: `/api/workers/attempts/${encodeURIComponent(claim.attempt_id)}/artifacts-stream?path=aborted.bin&role=worker`,
          headers: {
            Authorization: "Bearer w-tok-1",
            "Content-Type": "application/octet-stream",
            "X-Worker-Id": "solver-1",
            "X-Lease-Token": claim.lease_token,
            "X-Lease-Generation": String(claim.lease_generation),
            "X-Content-Sha256": "a".repeat(64),
            "Transfer-Encoding": "chunked",
          },
        });
        req.on("error", () => {
          if (destroyedByTest) {
            setTimeout(resolve, 80);
          } else {
            resolve();
          }
        });
        req.write(Buffer.alloc(512 * 1024, 0x33));
        setTimeout(() => {
          destroyedByTest = true;
          req.destroy();
        }, 40);
      });
      assert.deepEqual(
        listAllFilesRecursive(path.join(artifactsDir, "attempts", claim.attempt_id)),
        [],
        "aborted upload must leave zero partial files under attempts/<attempt_id>",
      );
      assert.equal(
        listAllFilesRecursive(artifactsDir).filter((f) => f.endsWith(".tmp")).length,
        0,
        "aborted upload must clean up staging .tmp file",
      );
      assert.equal(store.listAttemptArtifacts(claim.attempt_id).length, 0);

      // 5. 64 MiB cap on single JSON/text reports vs > 64 MiB allowed on binary diagnostic archives
      const oneMiB = Buffer.alloc(1024 * 1024, 0x61); // 'a'
      const oversizeJsonStream = Readable.from(
        (async function* () {
          for (let i = 0; i < 64; i += 1) {
            yield oneMiB;
          }
          // Cross the limit by exactly one byte without racing the server's socket close.
          yield Buffer.from("!");
        })(),
      );
      const overRes = await fetch(
        `${base}/api/workers/attempts/${claim.attempt_id}/artifacts-stream?path=report_huge.json&role=worker`,
        {
          method: "PUT",
          // @ts-expect-error Node fetch duplex streaming
          duplex: "half",
          headers: {
            Authorization: "Bearer w-tok-1",
            "Content-Type": "application/json",
            "X-Worker-Id": "solver-1",
            "X-Lease-Token": claim.lease_token,
            "X-Lease-Generation": String(claim.lease_generation),
            "X-Content-Sha256": "b".repeat(64),
          },
          // Bound the rejected request's queue so it cannot inflate the next memory baseline on Node 24.
          body: Readable.toWeb(oversizeJsonStream, { strategy: { highWaterMark: 1 } }) as unknown as BodyInit,
        },
      );
      assert.equal(overRes.status, 413);
      assert.equal(((await overRes.json()) as { code: string }).code, "PAYLOAD_TOO_LARGE");
      assert.deepEqual(listAllFilesRecursive(path.join(artifactsDir, "attempts", claim.attempt_id)), []);
      assert.equal(
        listAllFilesRecursive(artifactsDir).filter((f) => f.endsWith(".tmp")).length,
        0,
        "size-cap breach must remove staging .tmp file",
      );
      assert.equal(store.listAttemptArtifacts(claim.attempt_id).length, 0);

      // Exercise the real disk client and receiver together. A 128 MiB file is larger than the text limit.
      const client = new WorkerProtocolClient({
        baseUrl: base,
        workerToken: "w-tok-1",
      });
      const binPath = path.join(dir, "field_128mb.tar.zst");
      const size = 128 * 1024 * 1024;
      writeFileSync(binPath, "");
      truncateSync(binPath, size);
      const zeros = Buffer.alloc(256 * 1024);
      const binHash = createHash("sha256");
      for (let offset = 0; offset < size; offset += zeros.length) binHash.update(zeros);

      // Node 24 can still count native backing stores after the first GC turn.
      // Use the same two turns at baseline and every 8 MiB, without pausing the transfer.
      const liveBytes = async () => {
        for (let turn = 0; turn < 2; turn++) {
          global.gc?.();
          await new Promise<void>((resolve) => setImmediate(resolve));
        }
        return process.memoryUsage().arrayBuffers;
      };
      const baselineArrayBuffers = await liveBytes();
      const samples: Promise<number>[] = [];
      const stride = 8 * 1024 * 1024;
      let received = 0;
      server.once("request", (req) => {
        // The server must attach its reader after authentication before we observe data.
        req.once("resume", () => {
          req.on("data", (chunk: Buffer) => {
            received += chunk.length;
            if (received >= (samples.length + 1) * stride) samples.push(liveBytes());
          });
        });
      });
      const binary = await client.uploadArtifactStream({
        attemptId: claim.attempt_id,
        workerId: "solver-1",
        leaseToken: claim.lease_token,
        leaseGeneration: claim.lease_generation,
        relativePath: "diagnostics/field_128mb.tar.zst",
        filePath: binPath,
      });
      assert.equal(received, size);
      assert.equal(samples.length, size / stride);
      assert.equal(binary.size_bytes, size);
      assert.equal(binary.sha256, binHash.digest("hex"));
      const peakArrayBuffersDelta = Math.max(...await Promise.all(samples)) - baselineArrayBuffers;
      console.log(`[artifacts] 128 MiB transfer, ${samples.length} samples, peak live buffer increase: ${peakArrayBuffersDelta} B`);
      assert.ok(
        peakArrayBuffersDelta < 16 * 1024 * 1024,
        `expected bounded streaming ArrayBuffer delta (< 16 MiB for 128 MiB upload), got ${peakArrayBuffersDelta} B`,
      );

      // A declared oversized report is rejected before the Hub consumes the body.
      await assert.rejects(() => client.uploadArtifactStream({
        attemptId: claim.attempt_id,
        workerId: "solver-1",
        leaseToken: claim.lease_token,
        leaseGeneration: claim.lease_generation,
        relativePath: "diagnostics/oversized.json",
        filePath: binPath,
        contentType: "application/json",
      }), (err: unknown) => err instanceof WorkerProtocolError && err.status === 413 &&
        (err.body as { code?: string })?.code === "PAYLOAD_TOO_LARGE");
      assert.equal(store.listAttemptArtifacts(claim.attempt_id).length, 1);

      // 6. WorkerProtocolClient.uploadArtifactStream uploads from disk file with SHA-256 and role=observer
      const localUploadFile = path.join(dir, "local-trace.zip");
      const localBytes = Buffer.alloc(2 * 1024 * 1024 + 321, 0x7e);
      writeFileSync(localUploadFile, localBytes);
      const expectedLocalSha = createHash("sha256").update(localBytes).digest("hex");

      const uploadedRec = await client.uploadArtifactStream({
        attemptId: claim.attempt_id,
        leaseToken: claim.lease_token,
        leaseGeneration: claim.lease_generation,
        relativePath: "traces/trace.zip",
        filePath: localUploadFile,
        contentType: "application/zip",
        role: "observer",
      });
      assert.equal(uploadedRec.relative_path, "traces/trace.zip");
      assert.equal(uploadedRec.size_bytes, localBytes.byteLength);
      assert.equal(uploadedRec.sha256, expectedLocalSha);
      assert.equal(uploadedRec.producer, "observer");

      const readBack = store.readAttemptArtifactFile(claim.attempt_id, "traces/trace.zip");
      assert.ok(readBack);
      assert.equal(readBack!.content.byteLength, localBytes.byteLength);
      assert.equal(createHash("sha256").update(readBack!.content).digest("hex"), expectedLocalSha);
    } finally {
      server.close();
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("rotates >30d exploratory attempt artifacts & logs while preserving attempt_numeric_metrics and protecting release_gate, pr_gate, pinned=1, and open github_issue_links", () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-retention-gc-"));
    const artifactsDir = path.join(dir, "artifacts");
    const store = new TestLabStore({ dbPath: path.join(dir, "hub.sqlite"), artifactsDir });

    try {
      store.registerWorker({
        worker_id: "w-gc",
        worker_type: "runner-solver",
        environment_ids: ["env-fullmag-solver"],
      });

      const makeCompletedAttempt = (params: {
        scenarioId: string;
        catalogTier?: "exploratory" | "pr_gate" | "release_gate";
        artifactBytes: number;
        metricValue?: number;
      }) => {
        const expectedMetric = params.metricValue ?? 0.5;
        store.createScenarioDraft({
          scenario_id: params.scenarioId,
          title: `Scenario ${params.scenarioId}`,
          goal: "Retention GC test",
          mode: "solver_headless",
          target: "fullmag-solver",
          profile: "fullmag-solver-cpu",
          catalog_tier: params.catalogTier ?? "exploratory",
          entrypoint_source: "print('gc')\n",
          steps: [{ step_id: "s1", action: "run" }],
          assertions: [
            { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "a2",
              step_id: "s1",
              kind: "numeric.close" as const,
              actual: { artifact: "observables.json", field: "mx_final" },
              reference: { field: "mx_final" },
              expected_value: expectedMetric,
              atol: 1e-3,
              rtol: 1e-3,
              unit: "1",
            },
          ],
        });
        const { run } = store.enqueueRun({
          scenario_id: params.scenarioId,
          environment_id: "env-fullmag-solver",
          target_commit: "c".repeat(40),
        });
        const claim = store.claimNextAttempt({
          worker_id: "w-gc",
          worker_type: "runner-solver",
          environment_ids: ["env-fullmag-solver"],
        })!;
        store.appendAttemptLogs(claim.attempt_id, {
          worker_id: "w-gc",
          lease_token: claim.lease_token,
          lease_generation: claim.lease_generation,
          lines: [{ stage_key: "execution", stream: "stdout", line: "solver log line 1" }],
        });
        store.uploadAttemptArtifact(claim.attempt_id, {
          worker_id: "w-gc",
          lease_token: claim.lease_token,
          lease_generation: claim.lease_generation,
          relative_path: "payload.bin",
          content_type: "application/octet-stream",
          content_base64: Buffer.alloc(params.artifactBytes, 0x42).toString("base64"),
        });
        if (params.metricValue !== undefined) {
          store.uploadAttemptArtifact(claim.attempt_id, {
            worker_id: "w-gc",
            lease_token: claim.lease_token,
            lease_generation: claim.lease_generation,
            relative_path: "observables.json",
            content_type: "application/json",
            content_base64: Buffer.from(
              JSON.stringify({ mx_final: params.metricValue }),
              "utf8",
            ).toString("base64"),
          });
        }
        store.completeAttempt(claim.attempt_id, {
          worker_id: "w-gc",
          lease_token: claim.lease_token,
          lease_generation: claim.lease_generation,
          status: "completed",
          verdict: "passed",
          solver_completed: true,
          executed_commit_sha: "c".repeat(40),
        });
        return { labRunId: run.lab_run_id, attemptId: claim.attempt_id };
      };

      // 1. Expired unpinned exploratory attempt (candidate for GC)
      const explCandidate = makeCompletedAttempt({
        scenarioId: "gc-expl-candidate",
        catalogTier: "exploratory",
        artifactBytes: 4096,
        metricValue: 0.75,
      });

      // 2. Expired release_gate attempt (protected)
      const relProtected = makeCompletedAttempt({
        scenarioId: "gc-release-gate",
        catalogTier: "release_gate",
        artifactBytes: 2048,
      });

      // 3. Expired pr_gate attempt (protected)
      const prProtected = makeCompletedAttempt({
        scenarioId: "gc-pr-gate",
        catalogTier: "pr_gate",
        artifactBytes: 2048,
      });

      // 4. Expired exploratory attempt with pinned = 1 (protected)
      const pinnedProtected = makeCompletedAttempt({
        scenarioId: "gc-expl-pinned",
        catalogTier: "exploratory",
        artifactBytes: 2048,
      });
      store.setAttemptPinned(pinnedProtected.attemptId, true);

      // 5. Expired exploratory attempt linked to an open GitHub issue (protected)
      const issueProtected = makeCompletedAttempt({
        scenarioId: "gc-expl-open-issue",
        catalogTier: "exploratory",
        artifactBytes: 2048,
      });
      store.upsertGitHubIssueLink({
        scenario_id: "gc-expl-open-issue",
        profile: "fullmag-solver-cpu",
        repo: "MateuszZelent/fullmag",
        issue_number: 404,
        issue_url: "https://github.com/MateuszZelent/fullmag/issues/404",
        state: "open",
        last_lab_run_id: issueProtected.labRunId,
      });

      const futureNowMs = Date.now() + 45 * 86_400_000;
      const gc = new RetentionGcLoop(store, artifactsDir);

      // Dry-run first (default)
      const dryReport = gc.runOnce({ nowMs: futureNowMs });
      assert.equal(dryReport.dry_run, true);
      assert.deepEqual(dryReport.candidate_attempts, [explCandidate.attemptId]);
      assert.equal(dryReport.protected_attempts, 4);
      assert.equal(dryReport.deleted_bytes, 0);
      assert.ok(existsSync(path.join(artifactsDir, "attempts", explCandidate.attemptId, "payload.bin")));

      // Execute actual GC (dryRun: false)
      const execReport = gc.runOnce({ nowMs: futureNowMs, dryRun: false });
      assert.equal(execReport.dry_run, false);
      assert.deepEqual(execReport.candidate_attempts, [explCandidate.attemptId]);
      assert.equal(execReport.protected_attempts, 4);
      assert.ok(execReport.deleted_bytes >= 4096, `expected >= 4096 deleted bytes, got ${execReport.deleted_bytes}`);

      // Candidate artifacts & logs rotated, while attempt_numeric_metrics preserved!
      assert.equal(existsSync(path.join(artifactsDir, "attempts", explCandidate.attemptId)), false);
      assert.equal(store.listAttemptArtifacts(explCandidate.attemptId).length, 0);
      assert.equal(store.listAttemptLogs(explCandidate.attemptId).length, 0);
      const inspectDb = new DatabaseSync(path.join(dir, "hub.sqlite"), { readOnly: true });
      try {
        const metricsCount = (
          inspectDb
            .prepare("SELECT COUNT(*) AS cnt FROM attempt_numeric_metrics WHERE attempt_id = ?")
            .get(explCandidate.attemptId) as { cnt: number }
        ).cnt;
        assert.ok(Number(metricsCount) >= 1, "attempt_numeric_metrics rows MUST survive RetentionGcLoop!");
      } finally {
        inspectDb.close();
      }

      // All 4 protected attempts remain completely untouched on disk and in SQLite
      for (const protId of [
        relProtected.attemptId,
        prProtected.attemptId,
        pinnedProtected.attemptId,
        issueProtected.attemptId,
      ]) {
        assert.ok(existsSync(path.join(artifactsDir, "attempts", protId, "payload.bin")));
        assert.ok(store.listAttemptArtifacts(protId).length >= 1);
        assert.ok(store.listAttemptLogs(protId).length >= 1);
      }

      // Subsequent runOnce is idempotent
      const secondReport = gc.runOnce({ nowMs: futureNowMs, dryRun: false });
      assert.deepEqual(secondReport.candidate_attempts, []);
      assert.equal(secondReport.deleted_bytes, 0);
      assert.equal(secondReport.protected_attempts, 4);
    } finally {
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("preserves early upload errors and sends the file once when a proxy omits 100 Continue", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-stream-continue-"));
    const filePath = path.join(dir, "field.bin");
    const size = 2 * 1024 * 1024;
    writeFileSync(filePath, "");
    truncateSync(filePath, size);
    let rejectedBytes = 0;
    let acceptedBytes = 0;
    const server = http.createServer((_req, res) => res.writeHead(400).end());
    server.on("checkContinue", (req, res) => {
      if (req.url?.includes("rejected.bin")) {
        req.on("data", (chunk: Buffer) => { rejectedBytes += chunk.length; });
        res.writeHead(409, { Connection: "close", "Content-Type": "application/json" });
        res.end(JSON.stringify({ code: "STALE_LEASE", error: "Expired lease" }));
        return;
      }
      // A proxy can consume the interim response without relaying it.
      req.on("data", (chunk: Buffer) => { acceptedBytes += chunk.length; });
      req.on("end", () => {
        res.writeHead(201, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ artifact: { size_bytes: acceptedBytes } }));
      });
    });
    try {
      await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
      const client = new WorkerProtocolClient({ baseUrl: `http://127.0.0.1:${(server.address() as AddressInfo).port}` });
      const upload = (relativePath: string) => client.uploadArtifactStream({
        attemptId: "attempt", leaseToken: "test", leaseGeneration: 1, filePath, relativePath,
      });
      await assert.rejects(upload("rejected.bin"), (err: unknown) =>
        err instanceof WorkerProtocolError && err.status === 409 && err.message === "Expired lease");
      assert.equal(rejectedBytes, 0);
      assert.equal((await upload("accepted.bin")).size_bytes, size);
      assert.equal(acceptedBytes, size);
    } finally {
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("destroys uploadArtifactStream ReadStream on early HTTP rejection/abort and restricts uploadFile 404 Base64 fallback strictly to ENDPOINT_NOT_FOUND <= 96 MiB", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-stream-fallback-guard-"));
    const smallPath = path.join(dir, "small.json");
    writeFileSync(smallPath, '{"ok":true}\n', "utf8");
    const overLimitPath = path.join(dir, "oversized.bin");
    writeFileSync(overLimitPath, "");
    truncateSync(overLimitPath, 96 * 1024 * 1024 + 1024);

    let streamRouteCode: "NOT_FOUND" | "ENDPOINT_NOT_FOUND" | "ABORT" = "NOT_FOUND";
    let base64UploadCalls = 0;

    const mockServer = http.createServer((req, res) => {
      const reqUrl = new URL(req.url ?? "/", "http://127.0.0.1");
      if (req.method === "POST" && reqUrl.pathname === "/api/workers/claim") {
        const body = JSON.stringify({
          assignment: {
            attempt_id: "att-404-guard",
            lab_run_id: "run-404-guard",
            attempt_number: 1,
            scenario_id: "scen-404",
            version_id: "scen-404@v1",
            mode: "solver_headless",
            ui_scope: null,
            environment_id: "env-solver-cpu",
            environment: {
              environment_id: "env-solver-cpu",
              name: "CPU",
              kind: "solver",
              supported_modes: ["solver_headless"],
              capabilities: ["cpu"],
              target_key: "solver-runtime-cpu",
              default_profile: "solver-cpu-default",
              target_url: null,
              hardware_profile: { cpu_cores: 4, ram_gib: 8, gpu_available: false, gpu_label: null },
              status: "online",
              created_at: new Date().toISOString(),
              updated_at: new Date().toISOString(),
            },
            requested_profile: "solver-cpu-default",
            timeout_s: 30,
            manifest: {
              schema_version: "testlab/v1",
              scenario_id: "scen-404",
              title: "404 Fallback Guard",
              mode: "solver_headless",
              entrypoint: "scenario.py",
              target: "solver-runtime-cpu",
              profile: "solver-cpu-default",
              timeout_s: 30,
              inputs: {},
              steps: [{ step_id: "s1", action: "run" }],
              assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
            },
            package_sha256: "f".repeat(64),
            package_files: { "scenario.py": "print('ok')\n" },
            lease_token: "lease-tok",
            lease_generation: 1,
            lease_expires_at: new Date(Date.now() + 60_000).toISOString(),
          },
        });
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(body);
        return;
      }

      if (req.method === "GET" && reqUrl.pathname.startsWith("/api/workers/packages/")) {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            package: {
              package_sha256: "f".repeat(64),
              files: { "scenario.py": "print('ok')\n" },
            },
          }),
        );
        return;
      }

      if (req.method === "PUT" && reqUrl.pathname.endsWith("/artifacts-stream")) {
        if (streamRouteCode === "ABORT") {
          req.socket.destroy();
          return;
        }
        const payload = JSON.stringify({
          error: streamRouteCode === "ENDPOINT_NOT_FOUND" ? "Unknown endpoint" : "Attempt not found",
          code: streamRouteCode,
        });
        // Drain the request before returning the structured 404 JSON body.
        req.on("data", () => {});
        req.on("end", () => {
          res.writeHead(404, {
            "Content-Type": "application/json",
            "Content-Length": Buffer.byteLength(payload),
          });
          res.end(payload);
        });
        return;
      }

      if (req.method === "POST" && reqUrl.pathname.endsWith("/artifacts")) {
        base64UploadCalls += 1;
        let raw = "";
        req.on("data", (c) => {
          raw += c.toString("utf8");
        });
        req.on("end", () => {
          const parsed = JSON.parse(raw) as { relative_path: string };
          res.writeHead(201, { "Content-Type": "application/json" });
          res.end(
            JSON.stringify({
              artifact: {
                artifact_id: "art-fallback-1",
                attempt_id: "att-404-guard",
                relative_path: parsed.relative_path,
                content_type: "application/json",
                size_bytes: 12,
                sha256: "0".repeat(64),
                producer: "worker",
                created_at: new Date().toISOString(),
              },
            }),
          );
        });
        return;
      }

      if (req.method === "POST" && reqUrl.pathname.endsWith("/complete")) {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ run: { lab_run_id: "run-404-guard", status: "completed" } }));
        return;
      }

      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ events: [], logs: [], attempt: {} }));
    });

    await new Promise<void>((r) => mockServer.listen(0, "127.0.0.1", r));
    const mockBase = `http://127.0.0.1:${(mockServer.address() as AddressInfo).port}`;

    try {
      const client = new WorkerProtocolClient({ baseUrl: mockBase, workerToken: "w-tok" });

      // 1. Early socket abort during uploadArtifactStream rejects cleanly and destroys ReadStream FD
      const openFdsBefore = existsSync("/proc/self/fd") ? readdirSync("/proc/self/fd").length : null;
      streamRouteCode = "ABORT";
      for (let i = 0; i < 8; i += 1) {
        await assert.rejects(() =>
          client.uploadArtifactStream({
            attemptId: "att-404-guard",
            workerId: "w-1",
            leaseToken: "lease-tok",
            leaseGeneration: 1,
            relativePath: "small.json",
            filePath: smallPath,
          }),
        );
      }
      await new Promise((r) => setTimeout(r, 40));
      if (openFdsBefore !== null) {
        const openFdsAfter = readdirSync("/proc/self/fd").length;
        assert.ok(
          openFdsAfter <= openFdsBefore + 2,
          `Expected zero ReadStream FD leak across 8 aborted streams (before=${openFdsBefore}, after=${openFdsAfter})`,
        );
      }

      // 2. Inside WorkerRunnerLoop, verify all three 404 cases on ctx.uploadFile(...)
      let observedNotFoundErr: unknown = null;
      let observedOversizedErr: unknown = null;
      let fallbackArtifactId: string | null = null;

      const loop = new WorkerRunnerLoop({
        client,
        workerId: "w-1",
        workerType: "runner-solver",
        supportedModes: ["solver_headless"],
        capabilities: ["cpu"],
        logger: () => {},
        executor: async (ctx) => {
          // Case A: 404 NOT_FOUND (missing attempt_id) -> MUST NOT fall back to Base64 uploadArtifact
          streamRouteCode = "NOT_FOUND";
          try {
            await ctx.uploadFile("small.json", smallPath);
          } catch (err) {
            observedNotFoundErr = err;
          }
          assert.equal(base64UploadCalls, 0);

          // Case B: 404 ENDPOINT_NOT_FOUND on > 96 MiB file -> MUST NOT readFileSync / Base64 fallback
          streamRouteCode = "ENDPOINT_NOT_FOUND";
          try {
            await ctx.uploadFile("oversized.bin", overLimitPath);
          } catch (err) {
            observedOversizedErr = err;
          }
          assert.equal(base64UploadCalls, 0);

          // Case C: 404 ENDPOINT_NOT_FOUND on <= 96 MiB file -> legacy Base64 fallback succeeds
          const art = await ctx.uploadFile("small.json", smallPath);
          fallbackArtifactId = art.artifact_id;

          return { status: "completed", verdict: "passed", solverCompleted: true, solverExitCode: 0 };
        },
      });

      const claimed = await loop.runOnce();
      assert.equal(claimed, true);
      assert.ok(observedNotFoundErr instanceof WorkerProtocolError);
      assert.equal((observedNotFoundErr as WorkerProtocolError).status, 404);
      assert.ok(observedOversizedErr instanceof WorkerProtocolError);
      assert.equal((observedOversizedErr as WorkerProtocolError).status, 404);
      assert.equal(base64UploadCalls, 1);
      assert.equal(fallbackArtifactId, "art-fallback-1");
    } finally {
      mockServer.closeAllConnections();
      await new Promise<void>((r) => mockServer.close(() => r()));
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("serves video/webm recordings inline with Accept-Ranges, HEAD, HTTP 206 Partial Content, and 416 Range Not Satisfiable", async () => {
    assert.deepEqual(parseSingleByteRange("bytes=0-9", 100), { kind: "range", start: 0, end: 9 });
    assert.deepEqual(parseSingleByteRange("bytes=90-", 100), { kind: "range", start: 90, end: 99 });
    assert.deepEqual(parseSingleByteRange("bytes=-15", 100), { kind: "range", start: 85, end: 99 });
    assert.deepEqual(parseSingleByteRange("bytes=90-500", 100), { kind: "range", start: 90, end: 99 });
    assert.deepEqual(parseSingleByteRange("bytes=0-99999999999999999999999", 100), {
      kind: "range",
      start: 0,
      end: 99,
    });
    assert.deepEqual(parseSingleByteRange("bytes=0-5, 10-15", 100), { kind: "ignore" });
    assert.deepEqual(parseSingleByteRange("items=0-5", 100), { kind: "ignore" });
    assert.deepEqual(parseSingleByteRange("bytes=100-120", 100), { kind: "unsatisfiable" });
    assert.deepEqual(parseSingleByteRange("bytes=10-5", 100), { kind: "unsatisfiable" });
    assert.deepEqual(parseSingleByteRange("bytes=0-0", 0), { kind: "unsatisfiable" });

    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-video-range-"));
    const artifactsDir = path.join(dir, "artifacts");
    const store = new TestLabStore({ dbPath: path.join(dir, "hub.sqlite"), artifactsDir });
    const server = createPortalServer({
      store,
      workerCredentials: [
        {
          token: "ui-tok",
          worker_id: "runner-ui-1",
          worker_type: "runner-ui",
          allowed_environment_ids: ["env-fullmag-ui"],
        },
      ],
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const baseUrl = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    let authServer: ReturnType<typeof createPortalServer> | null = null;
    try {
      const scenario = store.createScenarioDraft({
        scenario_id: "ui-video-range-check",
        title: "UI Video Range Test",
        goal: "Verify inline video/webm Range and HEAD streaming",
        mode: "ui",
        ui_scope: "interface_only",
        target: "fullmag-control-room",
        profile: "ui-chromium",
        entrypoint_source: 'import { test } from "@playwright/test";\ntest("ui", async () => {});\n',
        steps: [{ step_id: "s1", action: "Open workspace" }],
        assertions: [
          {
            assertion_id: "a1",
            step_id: "s1",
            kind: "ui.visible",
            locator: { test_id: "root" },
            expected: true,
          },
        ],
      });
      const enqueued = store.enqueueRun({
        scenario_id: scenario.scenario_id,
        version_id: scenario.latest_version_id,
        environment_id: "env-fullmag-ui",
        requested_profile: "ui-chromium",
        target_checkout: "master",
      });

      const workerClient = new WorkerProtocolClient({
        baseUrl,
        workerToken: "ui-tok",
        workerId: "runner-ui-1",
      });
      await workerClient.register({
        worker_id: "runner-ui-1",
        worker_type: "runner-ui",
        capabilities: ["chromium", "playwright", "trace-zip"],
        supported_modes: ["ui"],
        environment_ids: ["env-fullmag-ui"],
      });
      const claim = await workerClient.claimNext({
        worker_id: "runner-ui-1",
        worker_type: "runner-ui",
        capabilities: ["chromium", "playwright", "trace-zip"],
        supported_modes: ["ui"],
        environment_ids: ["env-fullmag-ui"],
      });
      assert.ok(claim);

      const videoPayload = Buffer.from("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz");
      const videoPath = path.join(dir, "recording.webm");
      writeFileSync(videoPath, videoPayload);

      await workerClient.uploadArtifactStream({
        attemptId: claim.attempt_id,
        workerId: "runner-ui-1",
        leaseToken: claim.lease_token,
        leaseGeneration: claim.lease_generation,
        relativePath: "recording.webm",
        filePath: videoPath,
        contentType: "video/webm",
        role: "observer",
      });

      const artUrl = `${baseUrl}/api/attempts/${encodeURIComponent(claim.attempt_id)}/artifacts/recording.webm`;

      // Full GET: inline video/webm with Accept-Ranges: bytes and strict CSP
      const fullRes = await fetch(artUrl);
      assert.equal(fullRes.status, 200);
      assert.equal(fullRes.headers.get("content-type"), "video/webm");
      assert.equal(fullRes.headers.get("accept-ranges"), "bytes");
      assert.equal(fullRes.headers.get("content-disposition"), null);
      assert.equal(fullRes.headers.get("content-security-policy"), "sandbox; default-src 'none'");
      assert.equal(fullRes.headers.get("content-length"), String(videoPayload.length));
      assert.deepEqual(Buffer.from(await fullRes.arrayBuffer()), videoPayload);

      // HEAD: returns headers with zero body; missing artifact returns 404 with Cache-Control: no-store
      const headRes = await fetch(artUrl, { method: "HEAD" });
      assert.equal(headRes.status, 200);
      assert.equal(headRes.headers.get("content-type"), "video/webm");
      assert.equal(headRes.headers.get("accept-ranges"), "bytes");
      assert.equal(headRes.headers.get("content-length"), String(videoPayload.length));
      assert.equal((await headRes.arrayBuffer()).byteLength, 0);

      const missingHead = await fetch(
        `${baseUrl}/api/attempts/${encodeURIComponent(claim.attempt_id)}/artifacts/missing.webm`,
        { method: "HEAD" },
      );
      assert.equal(missingHead.status, 404);
      assert.equal(missingHead.headers.get("cache-control"), "no-store");

      // Explicit byte range: 206 Partial Content
      const partialRes = await fetch(artUrl, { headers: { Range: "bytes=10-19" } });
      assert.equal(partialRes.status, 206);
      assert.equal(partialRes.headers.get("content-range"), `bytes 10-19/${videoPayload.length}`);
      assert.equal(partialRes.headers.get("content-length"), "10");
      assert.equal(await partialRes.text(), "ABCDEFGHIJ");

      // Suffix byte range: last 6 bytes
      const suffixRes = await fetch(artUrl, { headers: { Range: "bytes=-6" } });
      assert.equal(suffixRes.status, 206);
      assert.equal(
        suffixRes.headers.get("content-range"),
        `bytes ${videoPayload.length - 6}-${videoPayload.length - 1}/${videoPayload.length}`,
      );
      assert.equal(await suffixRes.text(), "uvwxyz");

      // Unsatisfiable range: 416 with Content-Length: 0
      const badRangeRes = await fetch(artUrl, { headers: { Range: "bytes=99999-" } });
      assert.equal(badRangeRes.status, 416);
      assert.equal(badRangeRes.headers.get("content-range"), `bytes */${videoPayload.length}`);
      assert.equal(badRangeRes.headers.get("content-length"), "0");

      // Verify HEAD enforces auth in github_oauth mode (401 unauthenticated, 200 with valid worker token)
      authServer = createPortalServer({
        store,
        authMode: "github_oauth",
        githubOAuth: {
          clientId: "cid",
          clientSecret: "csec",
          repo: "MateuszZelent/fullmag",
          allowedUsers: ["admin"],
          adminUsers: ["admin"],
          sessionSecret: "0123456789abcdef0123456789abcdef",
          sessionTtlSeconds: 3600,
        },
        workerCredentials: [
          {
            token: "ui-tok",
            worker_id: "runner-ui-1",
            worker_type: "runner-ui",
            allowed_environment_ids: ["env-fullmag-ui"],
          },
        ],
      });
      await new Promise<void>((r) => authServer!.listen(0, "127.0.0.1", r));
      const authBase = `http://127.0.0.1:${(authServer.address() as AddressInfo).port}`;
      const authArtUrl = `${authBase}/api/attempts/${encodeURIComponent(claim.attempt_id)}/artifacts/recording.webm`;
      const unauthHead = await fetch(authArtUrl, { method: "HEAD" });
      assert.equal(unauthHead.status, 401);
      const workerHead = await fetch(authArtUrl, {
        method: "HEAD",
        headers: { Authorization: "Bearer ui-tok" },
      });
      assert.equal(workerHead.status, 200);
      assert.ok(enqueued.run.lab_run_id);
    } finally {
      if (authServer) {
        authServer.closeAllConnections();
        await new Promise<void>((r) => authServer!.close(() => r()));
      }
      server.closeAllConnections();
      await new Promise<void>((r) => server.close(() => r()));
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
