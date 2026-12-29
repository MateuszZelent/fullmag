import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import { deflateRawSync } from "node:zlib";

import { TestLabStore } from "@testlab/orchestration";

import { createPortalServer, extractJsonFilesFromZip } from "../dist/index.js";

/** Builds a minimal valid Deflate ZIP archive containing one file for testing artifact extraction. */
function makeMinimalZip(filename: string, content: string): Buffer {
  const nameBuf = Buffer.from(filename, "utf8");
  const rawBuf = Buffer.from(content, "utf8");
  const compBuf = deflateRawSync(rawBuf);

  const localHeader = Buffer.alloc(30 + nameBuf.length);
  localHeader.writeUInt32LE(0x04034b50, 0);
  localHeader.writeUInt16LE(20, 4);
  localHeader.writeUInt16LE(0, 6);
  localHeader.writeUInt16LE(8, 8); // deflate
  localHeader.writeUInt32LE(compBuf.length, 18);
  localHeader.writeUInt32LE(rawBuf.length, 22);
  localHeader.writeUInt16LE(nameBuf.length, 26);
  nameBuf.copy(localHeader, 30);

  const cdOffset = localHeader.length + compBuf.length;
  const cdHeader = Buffer.alloc(46 + nameBuf.length);
  cdHeader.writeUInt32LE(0x02014b50, 0);
  cdHeader.writeUInt16LE(20, 4);
  cdHeader.writeUInt16LE(20, 6);
  cdHeader.writeUInt16LE(8, 10);
  cdHeader.writeUInt32LE(compBuf.length, 20);
  cdHeader.writeUInt32LE(rawBuf.length, 24);
  cdHeader.writeUInt16LE(nameBuf.length, 28);
  cdHeader.writeUInt32LE(0, 42); // local header offset
  nameBuf.copy(cdHeader, 46);

  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(1, 8);
  eocd.writeUInt16LE(1, 10);
  eocd.writeUInt32LE(cdHeader.length, 12);
  eocd.writeUInt32LE(cdOffset, 16);

  return Buffer.concat([localHeader, compBuf, cdHeader, eocd]);
}

describe("FullMagValid v2 HTTP API: Remote Sync, Freshness, CI Artifact Ingest & Git-Aware Issues", () => {
  it("extracts JSON reports from ZIP artifacts via built-in zlib reader", () => {
    const payload = JSON.stringify({ scenario_id: "contract-guard-storage", verdict: "passed" });
    const zip = makeMinimalZip("report.json", payload);
    const files = extractJsonFilesFromZip(zip);
    assert.equal(files.length, 1);
    assert.equal(files[0]?.name, "report.json");
    assert.equal(files[0]?.content, payload);
  });

  it("syncs remote HEAD/diffs/CI artifacts, serves history/matrix/freshness, and prevents closing GitHub Issues on older SHA PASS", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-v2-api-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "fmv.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });

    store.syncDeclarativeCatalog([
      {
        scenario_id: "contract-guard-storage",
        title: "Storage & Preflight Contract Guards",
        goal: "Verify storage resolver and worktree lifecycle guards",
        mode: "solver_headless",
        target: "fullmag-repo-unit",
        profile: "repo-unit-isolated",
        test_level: "unit",
        purposes: ["smoke", "pr_gate"],
        product_area: "storage_build",
        evidence_tier: "source_unit",
        execution_adapter: "repo_command",
        repo_suite_key: "contract-guard-storage",
        watch_paths: ["scripts/fullmag_storage.py", "scripts/worktree_lifecycle.py"],
        steps: [{ step_id: "s1", action: "Run storage contract guards" }],
        assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
      },
    ]);

    const shaOld = "a".repeat(40);
    const shaFail = "b".repeat(40);
    const shaHead = "c".repeat(40);
    const ghMutations: Array<{ method: string; url: string; body: Record<string, unknown> }> = [];

    const artifactZip = makeMinimalZip(
      "contract-guard-storage.json",
      JSON.stringify({
        schema_version: "fullmagvalid/ci-report-v1",
        scenario_id: "contract-guard-storage",
        provider: "github_actions",
        external_run_id: "777001",
        external_run_attempt: 1,
        job_name: "storage-guards (ubuntu-latest)",
        external_job_url: "https://github.com/MateuszZelent/fullmag/actions/runs/777001",
        ref_name: "master",
        commit_sha: shaFail,
        verdict: "failed",
        cases: [{ name: "test_storage_root", status: "failed", message: "boom" }],
      }),
    );

    const mockFetch: typeof fetch = async (input, init) => {
      const url = String(input);
      const method = (init?.method ?? "GET").toUpperCase();
      if (method !== "GET") {
        ghMutations.push({
          method,
          url,
          body: init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : {},
        });
      }

      if (method === "GET" && url.endsWith("/commits/master")) {
        return new Response(
          JSON.stringify({
            sha: shaHead,
            commit: { message: "fix(storage): tighten guard", committer: { date: "2026-12-07T15:00:00Z" } },
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (method === "GET" && url.includes("/branches?")) {
        return new Response(JSON.stringify([{ name: "master", commit: { sha: shaHead } }]), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (method === "GET" && url.includes("/pulls?")) {
        return new Response(
          JSON.stringify([
            {
              number: 42,
              title: "feat: v2 validation",
              head: { sha: shaHead, ref: "antigravity/fullmagvalid-v2" },
              base: { ref: "master" },
              updated_at: "2026-12-07T15:01:00Z",
            },
          ]),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (method === "GET" && url.includes(`/compare/${shaFail}...${shaHead}`)) {
        return new Response(
          JSON.stringify({
            status: "ahead",
            ahead_by: 1,
            behind_by: 0,
            files: [{ filename: "scripts/fullmag_storage.py" }],
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (method === "GET" && url.includes(`/compare/${shaFail}...${shaOld}`)) {
        return new Response(
          JSON.stringify({ status: "behind", ahead_by: 0, behind_by: 2, files: [] }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (method === "GET" && url.includes("/actions/runs?")) {
        return new Response(
          JSON.stringify({
            workflow_runs: [
              {
                id: 777001,
                run_attempt: 1,
                head_sha: shaFail,
                head_branch: "master",
                html_url: "https://github.com/MateuszZelent/fullmag/actions/runs/777001",
                status: "completed",
              },
            ],
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (method === "GET" && url.includes("/actions/runs/777001/artifacts")) {
        return new Response(
          JSON.stringify({
            artifacts: [
              {
                id: 991,
                name: "fullmagvalid-report-storage-guards",
                expired: false,
                archive_download_url:
                  "https://api.github.com/repos/MateuszZelent/fullmag/actions/artifacts/991/zip",
              },
            ],
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (
        method === "GET" &&
        url === "https://api.github.com/repos/MateuszZelent/fullmag/actions/artifacts/991/zip"
      ) {
        return new Response(new Uint8Array(artifactZip), {
          status: 200,
          headers: { "Content-Type": "application/zip" },
        });
      }
      if (method === "POST" && url.endsWith("/issues")) {
        return new Response(
          JSON.stringify({
            number: 901,
            html_url: "https://github.com/MateuszZelent/fullmag/issues/901",
            state: "open",
          }),
          { status: 201, headers: { "Content-Type": "application/json" } },
        );
      }
      if (method === "POST" && url.endsWith("/issues/901/comments")) {
        return new Response(JSON.stringify({ id: 1001 }), { status: 201 });
      }
      if (method === "PATCH" && url.endsWith("/issues/901")) {
        return new Response(JSON.stringify({ number: 901, state: "closed" }), { status: 200 });
      }
      throw new Error(`Unexpected mockFetch ${method} ${url}`);
    };

    const server = createPortalServer({
      store,
      publicOrigin: "https://valid.fullmag.mzelent.pl:8443",
      provisionerToken: "prov-secret",
      githubRemote: { repo: "MateuszZelent/fullmag", token: "gh_read_mock", syncIntervalS: 60 },
      githubIssues: {
        token: "gh_issues_mock",
        repo: "MateuszZelent/fullmag",
        autoBranches: ["master"],
        autoCloseOnPass: true,
        labels: ["fullmagvalid", "regression"],
      },
      fetchImpl: mockFetch,
    });

    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const port = (server.address() as AddressInfo).port;
    const base = `http://127.0.0.1:${port}`;

    try {
      // 1. Trigger remote sync -> pulls master HEAD, PR #42, fullmagvalid-report artifact, AND opens Issue #901 with 'initial-failure' (NOT false 'regression'!)
      const syncRes = await fetch(`${base}/api/remote/sync`, { method: "POST" });
      assert.equal(syncRes.status, 200);
      const syncBody = (await syncRes.json()) as {
        summary: { refs_synced: number; prs_synced: number; ci_reports_ingested: number };
        master: { commit_sha: string } | null;
      };
      assert.equal(syncBody.master?.commit_sha, shaHead);
      assert.equal(syncBody.summary.prs_synced, 1);
      assert.equal(syncBody.summary.ci_reports_ingested, 1);
      assert.equal(ghMutations.length, 1);
      assert.ok((ghMutations[0]?.body.labels as string[]).includes("initial-failure"));
      assert.equal((ghMutations[0]?.body.labels as string[]).includes("regression"), false);

      // 2. Second sync fills diff (shaFail -> shaHead touching scripts/fullmag_storage.py) -> freshness is RED 'needs_rerun'!
      await fetch(`${base}/api/remote/sync`, { method: "POST" });
      const freshRes = await fetch(`${base}/api/scenarios/contract-guard-storage/freshness?ref_name=master`);
      assert.equal(freshRes.status, 200);
      const freshBody = (await freshRes.json()) as { freshness: { status: string; impacting_files: string[] } };
      assert.equal(freshBody.freshness.status, "needs_rerun");
      assert.deepEqual(freshBody.freshness.impacting_files, ["scripts/fullmag_storage.py"]);

      // 3. Direct CI ingest of another failure on shaFail comments on open Issue #901 (no duplicate issue!)
      const ingestFail = await fetch(`${base}/api/ingest/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "contract-guard-storage",
          provider: "github_actions",
          external_run_id: "777002",
          external_run_attempt: 1,
          ref_name: "master",
          commit_sha: shaFail,
          verdict: "failed",
          cases: [{ name: "test_storage_root", status: "failed" }],
        }),
      });
      assert.equal(ingestFail.status, 201);
      assert.equal(ghMutations.length, 2);
      assert.ok(ghMutations[1]?.url.endsWith("/issues/901/comments"));

      // 4. Passing an OLDER commit (shaOld, status='behind') MUST NOT close open Issue #901!
      const ingestOldPass = await fetch(`${base}/api/ingest/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "contract-guard-storage",
          provider: "github_actions",
          external_run_id: "777003",
          external_run_attempt: 1,
          ref_name: "master",
          commit_sha: shaOld,
          verdict: "passed",
          cases: [{ name: "test_storage_root", status: "passed" }],
        }),
      });
      assert.equal(ingestOldPass.status, 201);
      assert.equal(ghMutations.length, 2, "Older commit PASS must NOT comment or close open issue!");

      // 4b. Passing an UNKNOWN commit (compare fails / returns null) MUST ALSO fail closed and NOT close Issue #901!
      const shaUnreachable = "9".repeat(40);
      const ingestUnknownPass = await fetch(`${base}/api/ingest/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "contract-guard-storage",
          provider: "github_actions",
          external_run_id: "777003b",
          external_run_attempt: 1,
          ref_name: "master",
          commit_sha: shaUnreachable,
          verdict: "passed",
          cases: [{ name: "test_storage_root", status: "passed" }],
        }),
      });
      assert.equal(ingestUnknownPass.status, 201);
      assert.equal(ghMutations.length, 2, "Unverified commit ancestry (compare=null) MUST fail closed!");

      // 5. Passing a NEWER commit (shaHead, status='ahead') posts recovery comment AND closes Issue #901!
      const ingestNewPass = await fetch(`${base}/api/ingest/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "contract-guard-storage",
          provider: "github_actions",
          external_run_id: "777004",
          external_run_attempt: 1,
          ref_name: "master",
          commit_sha: shaHead,
          verdict: "passed",
          cases: [{ name: "test_storage_root", status: "passed" }],
        }),
      });
      assert.equal(ingestNewPass.status, 201);
      assert.equal(ghMutations.length, 4);
      assert.equal(ghMutations[3]?.method, "PATCH");
      assert.equal(ghMutations[3]?.body.state, "closed");

      // 6. Freshness is now GREEN 'current'!
      const freshAfter = await fetch(`${base}/api/scenarios/contract-guard-storage/freshness?ref_name=master`);
      const freshAfterBody = (await freshAfter.json()) as { freshness: { status: string } };
      assert.equal(freshAfterBody.freshness.status, "current");

      // 7. Matrix endpoint reflects the current status cleanly
      const matrixRes = await fetch(`${base}/api/matrix?branch=master`);
      assert.equal(matrixRes.status, 200);
      const matrix = (await matrixRes.json()) as {
        summary: { current_count: number; total_scenarios: number };
      };
      assert.equal(matrix.summary.total_scenarios, 1);
      assert.equal(matrix.summary.current_count, 1);

      // 8. Resolving latest_remote_master at enqueue pins shaHead onto the run!
      const enqMaster = await fetch(`${base}/api/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scenario_id: "contract-guard-storage",
          target_ref_kind: "latest_remote_master",
          force_rerun: true,
        }),
      });
      assert.equal(enqMaster.status, 202);
      const enqBody = (await enqMaster.json()) as {
        run: { requested_commit_sha: string; requested_target_kind: string; requested_ref: string };
      };
      assert.equal(enqBody.run.requested_commit_sha, shaHead);
      assert.equal(enqBody.run.requested_target_kind, "latest_remote_master");
      assert.equal(enqBody.run.requested_ref, "master");

      const pinned = await fetch(`${base}/api/runs`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ scenario_id: "contract-guard-storage", target_node_id: "station-42", force_rerun: true }),
      });
      assert.equal(pinned.status, 202);
      assert.equal((await pinned.json()).run.requested_node_id, "station-42");

      // 9. Provisioner remote-snapshot with 60 refs coalesces SSE remote.updated to <=1 event (0 when unchanged)
      const remoteEvents: unknown[] = [];
      const unsubscribe = store.subscribe((msg) => {
        if (msg.type === "remote.updated") remoteEvents.push(msg.payload);
      });
      try {
        const snapshotRefs = Array.from({ length: 60 }, (_, idx) => ({
          ref_name: `feature/test-${idx}`,
          ref_kind: "branch" as const,
          commit_sha: `${idx.toString(16).padStart(4, "0")}${"9".repeat(36)}`,
        }));
        const snap1 = await fetch(`${base}/api/provisioner/remote-snapshot`, {
          method: "POST",
          headers: {
            "Content-Type": "application/json",
            Authorization: "Bearer prov-secret",
          },
          body: JSON.stringify({ refs: snapshotRefs }),
        });
        assert.equal(snap1.status, 200);
        const snap1Body = (await snap1.json()) as { refs_upserted: number; refs_changed: number };
        assert.equal(snap1Body.refs_upserted, 60);
        assert.equal(snap1Body.refs_changed, 60);
        assert.equal(remoteEvents.length, 1);

        const snap2 = await fetch(`${base}/api/provisioner/remote-snapshot`, {
          method: "POST",
          headers: {
            "Content-Type": "application/json",
            Authorization: "Bearer prov-secret",
          },
          body: JSON.stringify({ refs: snapshotRefs }),
        });
        assert.equal(snap2.status, 200);
        const snap2Body = (await snap2.json()) as { refs_changed: number };
        assert.equal(snap2Body.refs_changed, 0);
        assert.equal(remoteEvents.length, 1);
      } finally {
        unsubscribe();
      }
    } finally {
      server.close();
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
