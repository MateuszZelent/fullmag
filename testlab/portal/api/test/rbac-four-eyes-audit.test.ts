import assert from "node:assert/strict";
import { once } from "node:events";
import { mkdtempSync, rmSync } from "node:fs";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { applyMigrations, evaluateReleaseQualification, TestLabStore } from "@testlab/orchestration";
import { createPortalServer, loadPortalConfig } from "../dist/index.js";

describe("4-tier RBAC, Four-Eyes criteria approval, soft archive, security_audit_log & HTTP rate limiting", () => {
  it("blocks viewer mutations, enforces reviewer !== author on pr_gate criteria changes, blocks destructive DELETE on catalog/qualified scenarios, logs audit events, and returns 429 on sync flood", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-rbac-4e-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "hub.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    const server = createPortalServer({
      store,
      authMode: "github_oauth",
      publicOrigin: "https://valid.fullmag.mzelent.pl:8443",
      trustProxy: true,
      rateLimits: { remoteSyncBurst: 2, remoteSyncRefillPerSec: 0.01 },
      githubOAuth: {
        clientId: "cid",
        clientSecret: "csec",
        repo: "MateuszZelent/fullmag",
        allowedUsers: ["lead-admin", "author-dev", "sci-rev", "read-viewer"],
        adminUsers: ["lead-admin"],
        sessionSecret: "s".repeat(64),
        sessionTtlSeconds: 3600,
      },
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    try {
      const admin = store.upsertGitHubUser({ github_id: 1, github_login: "lead-admin", is_bootstrap_admin: true });
      const author = store.upsertGitHubUser({ github_id: 2, github_login: "author-dev" });
      const reviewer = store.upsertGitHubUser({ github_id: 3, github_login: "sci-rev" });
      store.setUserRbacRole(reviewer.user_id, "scientific_reviewer");
      const viewer = store.upsertGitHubUser({ github_id: 4, github_login: "read-viewer" });
      store.setUserRbacRole(viewer.user_id, "viewer");

      const hdr = (uid: string) => ({
        "Content-Type": "application/json",
        "X-Forwarded-Proto": "https",
        Cookie: `__Host-fmv_session=${store.createUserSession(uid, 3600).rawToken}`,
      });

      // 1. Viewer can GET /api/scenarios (200) but CANNOT POST /api/runs or create scenarios (403)
      assert.equal((await fetch(`${base}/api/scenarios`, { headers: hdr(viewer.user_id) })).status, 200);
      assert.equal(
        (await fetch(`${base}/api/scenarios`, { method: "POST", headers: hdr(viewer.user_id), body: "{}" })).status,
        403,
      );

      // 2. Destructive DELETE on a pr_gate scenario is forbidden for member (403) and blocked when qualified; soft archive by admin succeeds and writes security_audit_log
      store.syncDeclarativeCatalog([
        {
          scenario_id: "cat-gate-protected",
          title: "Protected Gate",
          goal: "Cannot hard delete",
          mode: "solver_headless",
          target: "fullmag-repo-unit",
          profile: "repo-unit-isolated",
          catalog_tier: "pr_gate",
          entrypoint_source: "print('ok')\n",
          steps: [{ step_id: "s1", action: "run" }],
          assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
        },
      ]);
      const delMember = await fetch(`${base}/api/scenarios/cat-gate-protected`, {
        method: "DELETE",
        headers: hdr(author.user_id),
      });
      assert.equal(delMember.status, 403);
      const delAdmin = await fetch(`${base}/api/scenarios/cat-gate-protected`, {
        method: "DELETE",
        headers: hdr(admin.user_id),
      });
      assert.equal(delAdmin.status, 409); // catalog_managed / qualified history protected

      const archAdmin = await fetch(`${base}/api/scenarios/cat-gate-protected/archive`, {
        method: "POST",
        headers: hdr(admin.user_id),
        body: "{}",
      });
      assert.equal(archAdmin.status, 200);

      // 3. Four-Eyes Principle: author creates v2 relaxing criteria -> self-review rejected (403/400), independent scientific_reviewer review unlocks activation
      const v2 = store.createScenarioVersion("cat-gate-protected", {
        author: author.user_id,
        title: "Relaxed tolerance",
        goal: "Needs 4-eyes",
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
            atol: 0.05,
            rtol: 0,
            unit: "1",
          },
        ],
      });
      store.markVersionQualifiedForTest(v2.version_id);

      const selfRev = await fetch(`${base}/api/versions/${v2.version_id}/reviews`, {
        method: "POST",
        headers: hdr(author.user_id),
        body: JSON.stringify({ review_kind: "criteria_change_approval", rationale: "self approve" }),
      });
      assert.equal(selfRev.status, 403);

      const actWithoutRev = await fetch(`${base}/api/scenarios/cat-gate-protected/activate`, {
        method: "POST",
        headers: hdr(author.user_id),
        body: JSON.stringify({ version_id: v2.version_id, criteria_review_approved: true }),
      });
      assert.equal(actWithoutRev.status, 409);

      const okRev = await fetch(`${base}/api/versions/${v2.version_id}/reviews`, {
        method: "POST",
        headers: hdr(reviewer.user_id),
        body: JSON.stringify({ review_kind: "criteria_change_approval", rationale: "Verified physics bound" }),
      });
      assert.equal(okRev.status, 201);

      const actWithRev = await fetch(`${base}/api/scenarios/cat-gate-protected/activate`, {
        method: "POST",
        headers: hdr(reviewer.user_id),
        body: JSON.stringify({ version_id: v2.version_id }),
      });
      assert.equal(actWithRev.status, 200);

      // 4. Rate limiter returns 429 on 3rd rapid POST /api/remote/sync, and audit log recorded actions
      await fetch(`${base}/api/remote/sync`, { method: "POST", headers: hdr(author.user_id) });
      await fetch(`${base}/api/remote/sync`, { method: "POST", headers: hdr(author.user_id) });
      const thirdSync = await fetch(`${base}/api/remote/sync`, { method: "POST", headers: hdr(author.user_id) });
      assert.equal(thirdSync.status, 429);

      const auditRes = await fetch(`${base}/api/admin/audit-log`, { headers: hdr(admin.user_id) });
      assert.equal(auditRes.status, 200);
      const { entries } = (await auditRes.json()) as { entries: Array<{ action: string }> };
      assert.ok(entries.some((e) => e.action === "scenario.archived"));
      assert.ok(entries.some((e) => e.action === "version.scientific_review_created"));
    } finally {
      server.close();
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("enforces FULLMAGVALID_ADMIN_USERS OAuth promotion, PATCH /api/admin/users/:id/role, 365d HTTP token expiry cap, admin self-review block, Retry-After & SSE limits, and release-receipt archive/version filtering", async () => {
    const cfg = loadPortalConfig({
      FULLMAGVALID_AUTH_MODE: "github_oauth",
      FULLMAGVALID_PUBLIC_ORIGIN: "https://valid.fullmag.mzelent.pl:8443",
      FULLMAGVALID_GITHUB_CLIENT_ID: "cid",
      FULLMAGVALID_GITHUB_CLIENT_SECRET: "csec",
      FULLMAGVALID_SESSION_SECRET: "s".repeat(48),
      FULLMAGVALID_ADMIN_USERS: "  Lead-Admin , Physics-Chair  ",
    });
    assert.deepEqual(cfg.githubOAuth?.adminUsers, ["lead-admin", "physics-chair"]);

    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-rbac-ext-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "hub.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });

    const mockFetch: typeof fetch = async (input) => {
      const url = String(input);
      if (url === "https://github.com/login/oauth/access_token") {
        return new Response(JSON.stringify({ access_token: "gho_admin_tok" }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (url === "https://api.github.com/user") {
        return new Response(
          JSON.stringify({ id: 901, login: "Physics-Chair", name: "Physics Chair" }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      throw new Error(`Unexpected URL: ${url}`);
    };

    const server = createPortalServer({
      store,
      authMode: "github_oauth",
      publicOrigin: "https://valid.fullmag.mzelent.pl:8443",
      trustProxy: true,
      fetchImpl: mockFetch,
      rateLimits: {
        authStartBurst: 2,
        authStartRefillPerSec: 0.01,
        campaignBurst: 1,
        campaignRefillPerSec: 0.01,
        maxSsePerPrincipal: 2,
      },
      githubOAuth: {
        clientId: "cid",
        clientSecret: "csec",
        repo: "MateuszZelent/fullmag",
        allowedUsers: ["member-user", "viewer-user"],
        adminUsers: ["physics-chair"],
        sessionSecret: "s".repeat(64),
        sessionTtlSeconds: 3600,
      },
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    try {
      // 1. OAuth login for user listed in FULLMAGVALID_ADMIN_USERS promotes to rbac_role = 'admin'
      const start1 = await fetch(`${base}/api/auth/github/start`, {
        redirect: "manual",
        headers: { "X-Forwarded-Proto": "https", "X-Forwarded-For": "203.0.113.10" },
      });
      assert.equal(start1.status, 302);
      const stateParam = new URL(start1.headers.get("location")!).searchParams.get("state")!;
      const stateCookie = start1.headers
        .getSetCookie()
        .map((c) => c.split(";")[0]!)
        .find((c) => c.startsWith("__Host-fmv_oauth_state="))!;
      const cbRes = await fetch(
        `${base}/api/auth/github/callback?code=ok&state=${encodeURIComponent(stateParam)}`,
        {
          redirect: "manual",
          headers: { "X-Forwarded-Proto": "https", Cookie: stateCookie },
        },
      );
      assert.equal(cbRes.status, 302);
      const chairCookie = cbRes.headers
        .getSetCookie()
        .map((c) => c.split(";")[0]!)
        .find((c) => c.startsWith("__Host-fmv_session="))!;

      const meChair = await fetch(`${base}/api/auth/me`, {
        headers: { "X-Forwarded-Proto": "https", Cookie: chairCookie },
      });
      const meBody = (await meChair.json()) as {
        is_admin: boolean;
        user: { user_id: string; rbac_role: string; role: string };
      };
      assert.equal(meBody.is_admin, true);
      assert.equal(meBody.user.rbac_role, "admin");
      assert.equal(meBody.user.role, "admin");

      // Auth start rate limiter triggers 429 + Retry-After on 3rd burst from same IP
      const start2 = await fetch(`${base}/api/auth/github/start`, {
        redirect: "manual",
        headers: { "X-Forwarded-Proto": "https", "X-Forwarded-For": "203.0.113.10" },
      });
      assert.equal(start2.status, 302);
      const start3 = await fetch(`${base}/api/auth/github/start`, {
        redirect: "manual",
        headers: { "X-Forwarded-Proto": "https", "X-Forwarded-For": "203.0.113.10" },
      });
      assert.equal(start3.status, 429);
      assert.ok(Number(start3.headers.get("retry-after") ?? "0") >= 1);

      // 2. Viewer cannot POST /api/runs (403) or PATCH /api/admin/users/:id/role (403), CAN POST /api/runs/check-cache (200)
      const member = store.upsertGitHubUser({ github_id: 902, github_login: "member-user" });
      const viewer = store.upsertGitHubUser({ github_id: 903, github_login: "viewer-user" });
      store.setUserRbacRole(viewer.user_id, "viewer");
      const hdr = (uid: string) => ({
        "Content-Type": "application/json",
        "X-Forwarded-Proto": "https",
        Cookie: `__Host-fmv_session=${store.createUserSession(uid, 3600).rawToken}`,
      });
      const chairHdr = {
        "Content-Type": "application/json",
        "X-Forwarded-Proto": "https",
        Cookie: chairCookie,
      };

      assert.equal(
        (await fetch(`${base}/api/runs/check-cache`, { method: "POST", headers: hdr(viewer.user_id), body: '{"items":[]}' }))
          .status,
        200,
      );
      assert.equal(
        (await fetch(`${base}/api/runs`, { method: "POST", headers: hdr(viewer.user_id), body: '{"scenario_id":"x"}' }))
          .status,
        403,
      );
      assert.equal(
        (
          await fetch(`${base}/api/admin/users/${member.user_id}/role`, {
            method: "PATCH",
            headers: hdr(member.user_id),
            body: JSON.stringify({ rbac_role: "admin" }),
          })
        ).status,
        403,
      );
      assert.equal(
        (await fetch(`${base}/api/admin/audit-log`, { headers: hdr(member.user_id) })).status,
        403,
      );

      // Admin promotes member -> scientific_reviewer via PATCH /api/admin/users/:user_id/role
      const rolePatch = await fetch(`${base}/api/admin/users/${member.user_id}/role`, {
        method: "PATCH",
        headers: chairHdr,
        body: JSON.stringify({ rbac_role: "scientific_reviewer" }),
      });
      assert.equal(rolePatch.status, 200);
      const roleBody = (await rolePatch.json()) as { user: { rbac_role: string } };
      assert.equal(roleBody.user.rbac_role, "scientific_reviewer");

      // 3. Ruling #1: HTTP POST /api/auth/tokens rejects > 365 days or null expires_at, accepts <= 365 days
      const overCapTok = await fetch(`${base}/api/auth/tokens`, {
        method: "POST",
        headers: hdr(member.user_id),
        body: JSON.stringify({ label: "too-long", scopes: ["reporter"], expires_in_days: 400 }),
      });
      assert.equal(overCapTok.status, 400);

      const overCapIsoTok = await fetch(`${base}/api/auth/tokens`, {
        method: "POST",
        headers: chairHdr,
        body: JSON.stringify({
          label: "too-long-iso",
          scopes: ["reporter"],
          expires_at: new Date(Date.now() + 400 * 86_400_000).toISOString(),
        }),
      });
      assert.equal(overCapIsoTok.status, 400);

      const validCapTok = await fetch(`${base}/api/auth/tokens`, {
        method: "POST",
        headers: hdr(member.user_id),
        body: JSON.stringify({ label: "ok-180d", scopes: ["reporter"], expires_in_days: 180 }),
      });
      assert.equal(validCapTok.status, 201);

      // 4. Even an admin CANNOT self-approve their own criteria change on release_gate
      const commitSha = "a".repeat(40);
      store.syncDeclarativeCatalog([
        {
          scenario_id: "rel-gate-4e",
          title: "Release Gate 4-Eyes",
          goal: "Verify release gate 4-eyes & archive filtering",
          mode: "solver_headless",
          target: "fullmag-repo-unit",
          profile: "repo-unit-isolated",
          catalog_tier: "release_gate",
          entrypoint_source: "print('v1')\n",
          steps: [{ step_id: "s1", action: "run" }],
          assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
        },
      ]);
      store.ingestExternalReport({
        scenario_id: "rel-gate-4e",
        provider: "github_actions",
        external_run_id: "77001",
        external_run_attempt: 1,
        ref_name: "master",
        commit_sha: commitSha,
        verdict: "passed",
        cases: [{ name: "unit_ok", status: "passed" }],
      });
      assert.equal(evaluateReleaseQualification(store, { gitCommit: commitSha }).ok, true);

      const chairV2 = store.createScenarioVersion("rel-gate-4e", {
        author: meBody.user.user_id,
        title: "Chair v2 criteria change",
        goal: "Admin self-review must fail",
        steps: [{ step_id: "s1", action: "run" }],
        assertions: [
          { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "a2",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "observables.json", field: "mx" },
            reference: { field: "mx" },
            expected_value: 0,
            atol: 0.1,
            rtol: 0,
            unit: "1",
          },
        ],
      });
      store.markVersionQualifiedForTest(chairV2.version_id);

      const adminSelfRev = await fetch(`${base}/api/versions/${chairV2.version_id}/reviews`, {
        method: "POST",
        headers: chairHdr,
        body: JSON.stringify({ review_kind: "criteria_change_approval", rationale: "I am admin" }),
      });
      assert.equal(adminSelfRev.status, 403);

      // Independent promoted scientific_reviewer approves chairV2 -> activation succeeds!
      const indepRev = await fetch(`${base}/api/versions/${chairV2.version_id}/reviews`, {
        method: "POST",
        headers: hdr(member.user_id),
        body: JSON.stringify({ review_kind: "criteria_change_approval", rationale: "Independent review" }),
      });
      assert.equal(indepRev.status, 201);

      const chairAct = await fetch(`${base}/api/versions/${chairV2.version_id}/activate`, {
        method: "POST",
        headers: chairHdr,
        body: JSON.stringify({}),
      });
      assert.equal(chairAct.status, 200);

      // Carried Ledger Pointer (Task 7): v1 passing run CANNOT satisfy release qualification now that v2 is active!
      const afterSuperseded = evaluateReleaseQualification(store, { gitCommit: commitSha });
      assert.equal(afterSuperseded.ok, false);

      // And archiving the last release_gate scenario excludes it from active release gates
      store.archiveScenario("rel-gate-4e", meBody.user.user_id);
      const afterArchived = evaluateReleaseQualification(store, { gitCommit: commitSha });
      assert.equal(afterArchived.ok, false);
      assert.equal(afterArchived.blocked_gates[0]?.reason, "NO_RELEASE_GATE_SCENARIOS");

      // 5. Campaign rate limiter (429 + Retry-After) and SSE maxSsePerPrincipal (max 2)
      store.createScenarioDraft({
        scenario_id: "expl-camp-limit",
        title: "Campaign Rate Limit Check",
        goal: "Test campaign rate limit",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-solver-cpu",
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
            atol: 1e-3,
            rtol: 0,
            unit: "1",
          },
        ],
      });
      const camp1 = await fetch(`${base}/api/studies/expl-camp-limit/campaigns`, {
        method: "POST",
        headers: hdr(member.user_id),
        body: JSON.stringify({
          title: "Camp 1",
          variants: [
            {
              variant_id: "fdm-cpu",
              label: "FDM CPU",
              enabled: true,
              spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
            },
          ],
        }),
      });
      assert.equal(camp1.status, 201);
      const camp2 = await fetch(`${base}/api/studies/expl-camp-limit/campaigns`, {
        method: "POST",
        headers: hdr(member.user_id),
        body: JSON.stringify({
          title: "Camp 2",
          variants: [
            {
              variant_id: "fdm-cpu",
              label: "FDM CPU",
              enabled: true,
              spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
            },
          ],
        }),
      });
      assert.equal(camp2.status, 429);
      assert.ok(Number(camp2.headers.get("retry-after") ?? "0") >= 1);

      // Wait until the server has actually released the first SSE slot.
      const firstStream = new AbortController();
      const otherStreams = new AbortController();
      const sseHeaders = hdr(viewer.user_id);
      const connect = (signal: AbortSignal) => fetch(`${base}/api/stream`, { headers: sseHeaders, signal });
      try {
        const request = once(server, "request");
        assert.equal((await connect(firstStream.signal)).status, 200);
        const [, firstResponse] = await request;
        assert.equal((await connect(otherStreams.signal)).status, 200);
        assert.equal((await connect(otherStreams.signal)).status, 429);
        const closed = once(firstResponse, "close", { signal: AbortSignal.timeout(3000) });
        firstStream.abort();
        await closed;
        assert.equal((await connect(otherStreams.signal)).status, 200);
      } finally {
        firstStream.abort();
        otherStreams.abort();
      }

      // Verify audit log contains role update, token creation, review, activation, and archive
      const auditRes = await fetch(`${base}/api/admin/audit-log?limit=50`, { headers: chairHdr });
      assert.equal(auditRes.status, 200);
      const { entries } = (await auditRes.json()) as { entries: Array<{ action: string }> };
      for (const expectedAction of [
        "user.role_updated",
        "api_token.created",
        "version.scientific_review_created",
        "version.activated",
        "scenario.archived",
      ]) {
        assert.ok(entries.some((e) => e.action === expectedAction), `Missing audit action ${expectedAction}`);
      }
    } finally {
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("blocks Four-Eyes bypasses via POST /api/scenarios/:id/rollback on never-activated or criteria-changing gate targets and via operator API-token author spoofing", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-rbac-4e-bypass-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "hub.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    const server = createPortalServer({
      store,
      authMode: "github_oauth",
      publicOrigin: "https://valid.fullmag.mzelent.pl:8443",
      trustProxy: true,
      githubOAuth: {
        clientId: "cid",
        clientSecret: "csec",
        repo: "MateuszZelent/fullmag",
        allowedUsers: ["lead-admin", "peer-reviewer", "regular-dev"],
        adminUsers: ["lead-admin"],
        sessionSecret: "s".repeat(64),
        sessionTtlSeconds: 3600,
      },
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    try {
      const admin = store.upsertGitHubUser({ github_id: 11, github_login: "lead-admin", is_bootstrap_admin: true });
      const peerReviewer = store.upsertGitHubUser({ github_id: 12, github_login: "peer-reviewer" });
      store.setUserRbacRole(peerReviewer.user_id, "scientific_reviewer");
      const dev = store.upsertGitHubUser({ github_id: 13, github_login: "regular-dev" });

      const hdr = (uid: string) => ({
        "Content-Type": "application/json",
        "X-Forwarded-Proto": "https",
        Cookie: `__Host-fmv_session=${store.createUserSession(uid, 3600).rawToken}`,
      });

      store.syncDeclarativeCatalog([
        {
          scenario_id: "gate-no-bypass",
          title: "Gate No Bypass",
          goal: "Prevent rollback and API-token author-spoofing bypasses",
          mode: "solver_headless",
          target: "fullmag-repo-unit",
          profile: "repo-unit-isolated",
          catalog_tier: "pr_gate",
          entrypoint_source: "print('v1')\n",
          steps: [{ step_id: "s1", action: "run" }],
          assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
        },
      ]);

      // Finding #2: Admin mints operator API token and tries to spoof `author: dev.user_id` on POST /api/scenarios/:id/versions
      // and POST /api/scenarios so admin can self-approve via browser session.
      const mintOp = await fetch(`${base}/api/auth/tokens`, {
        method: "POST",
        headers: hdr(admin.user_id),
        body: JSON.stringify({ label: "admin-cli-op", scopes: ["operator"] }),
      });
      assert.equal(mintOp.status, 201);
      const { token_plaintext: adminOpToken } = (await mintOp.json()) as { token_plaintext: string };

      // Operator API token (rbacRole === 'member') cannot create a pr_gate scenario (403)
      const tokenGateAttempt = await fetch(`${base}/api/scenarios`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${adminOpToken}`,
        },
        body: JSON.stringify({
          scenario_id: "spoofed-gate-denied",
          author: dev.user_id,
          title: "Spoofed Gate Denied",
          goal: "API tokens cannot escalate catalog_tier",
          mode: "solver_headless",
          target: "fullmag-repo-unit",
          profile: "repo-unit-isolated",
          catalog_tier: "pr_gate",
          steps: [{ step_id: "s1", action: "run" }],
          assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
        }),
      });
      assert.equal(tokenGateAttempt.status, 403);

      const spoofScenRes = await fetch(`${base}/api/scenarios`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${adminOpToken}`,
        },
        body: JSON.stringify({
          scenario_id: "spoofed-gate-draft",
          author: dev.user_id,
          title: "Spoofed Draft",
          goal: "Must bind author to token owner",
          mode: "solver_headless",
          target: "fullmag-repo-unit",
          profile: "repo-unit-isolated",
          steps: [{ step_id: "s1", action: "run" }],
          assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
        }),
      });
      assert.equal(spoofScenRes.status, 201);
      assert.equal(store.getScenario("spoofed-gate-draft")?.author, admin.user_id);

      const spoofVerRes = await fetch(`${base}/api/scenarios/gate-no-bypass/versions`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${adminOpToken}`,
        },
        body: JSON.stringify({
          author: dev.user_id,
          title: "Spoofed v2 relaxing criteria",
          goal: "Must bind created_by to admin.user_id",
          steps: [{ step_id: "s1", action: "run" }],
          assertions: [
            { assertion_id: "a1", step_id: "s1", kind: "solver.completed" },
            {
              assertion_id: "a2",
              step_id: "s1",
              kind: "numeric.close",
              actual: { artifact: "observables.json", field: "mx" },
              reference: { field: "mx" },
              expected_value: 0,
              atol: 0.25,
              rtol: 0,
              unit: "1",
            },
          ],
        }),
      });
      assert.equal(spoofVerRes.status, 201);
      const { version: v2Spoofed } = (await spoofVerRes.json()) as {
        version: { version_id: string; created_by: string };
      };
      assert.equal(v2Spoofed.created_by, admin.user_id);
      store.markVersionQualifiedForTest(v2Spoofed.version_id);

      // Admin's browser session MUST be rejected (403) when trying to review v2Spoofed!
      const adminSpoofSelfReview = await fetch(`${base}/api/versions/${v2Spoofed.version_id}/reviews`, {
        method: "POST",
        headers: hdr(admin.user_id),
        body: JSON.stringify({ review_kind: "criteria_change_approval", rationale: "self review after token spoof" }),
      });
      assert.equal(adminSpoofSelfReview.status, 403);

      // Finding #1a: Admin/reviewer CANNOT bypass /activate 409 by calling POST /api/scenarios/:id/rollback with never-activated v2Spoofed!
      const bypassRollbackNeverActive = await fetch(`${base}/api/scenarios/gate-no-bypass/rollback`, {
        method: "POST",
        headers: hdr(admin.user_id),
        body: JSON.stringify({ target_version_id: v2Spoofed.version_id }),
      });
      assert.equal(bypassRollbackNeverActive.status, 409);
      assert.equal(store.getScenario("gate-no-bypass")?.active_version_id, "gate-no-bypass@v1");

      // Peer reviewer approves v2Spoofed -> legitimate activation of v2Spoofed succeeds (200)
      const peerRevV2 = await fetch(`${base}/api/versions/${v2Spoofed.version_id}/reviews`, {
        method: "POST",
        headers: hdr(peerReviewer.user_id),
        body: JSON.stringify({ review_kind: "criteria_change_approval", rationale: "Peer approved v2" }),
      });
      assert.equal(peerRevV2.status, 201);

      const actV2 = await fetch(`${base}/api/versions/${v2Spoofed.version_id}/activate`, {
        method: "POST",
        headers: hdr(admin.user_id),
        body: JSON.stringify({}),
      });
      assert.equal(actV2.status, 200);
      assert.equal(store.getScenario("gate-no-bypass")?.active_version_id, v2Spoofed.version_id);

      // Finding #1b: Rolling back from v2Spoofed to previously-active v1 changes criteria on pr_gate ->
      // MUST require Four-Eyes scientific_reviews against current active v2Spoofed and record criteria_changed = true!
      const unreviewedCriteriaRollback = await fetch(`${base}/api/scenarios/gate-no-bypass/rollback`, {
        method: "POST",
        headers: hdr(admin.user_id),
        body: JSON.stringify({ target_version_id: "gate-no-bypass@v1" }),
      });
      assert.equal(unreviewedCriteriaRollback.status, 409);

      const revRollbackToV1 = await fetch(`${base}/api/versions/gate-no-bypass@v1/reviews`, {
        method: "POST",
        headers: hdr(peerReviewer.user_id),
        body: JSON.stringify({ review_kind: "criteria_change_approval", rationale: "Restore strict v1 criteria" }),
      });
      assert.equal(revRollbackToV1.status, 201);

      const reviewedRollback = await fetch(`${base}/api/scenarios/gate-no-bypass/rollback`, {
        method: "POST",
        headers: hdr(admin.user_id),
        body: JSON.stringify({ target_version_id: "gate-no-bypass@v1" }),
      });
      assert.equal(reviewedRollback.status, 200);
      const rbBody = (await reviewedRollback.json()) as {
        scenario: { active_version_id: string };
        activation: { criteria_changed: boolean };
      };
      assert.equal(rbBody.scenario.active_version_id, "gate-no-bypass@v1");
      assert.equal(rbBody.activation.criteria_changed, true);
    } finally {
      server.close();
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("blocks unauthorized catalog_tier/catalog_managed creation or downgrade via POST /api/scenarios and POST /api/scenarios/:id/versions, strips HTTP catalog_managed, and validates hygiene guards", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-rbac-tier-guard-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "hub.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });
    const server = createPortalServer({
      store,
      authMode: "github_oauth",
      publicOrigin: "https://valid.fullmag.mzelent.pl:8443",
      trustProxy: true,
      githubOAuth: {
        clientId: "cid",
        clientSecret: "csec",
        repo: "MateuszZelent/fullmag",
        allowedUsers: ["lead-admin", "sci-rev", "regular-member"],
        adminUsers: ["lead-admin"],
        sessionSecret: "s".repeat(64),
        sessionTtlSeconds: 3600,
      },
    });
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    try {
      const admin = store.upsertGitHubUser({ github_id: 21, github_login: "lead-admin", is_bootstrap_admin: true });
      const reviewer = store.upsertGitHubUser({ github_id: 22, github_login: "sci-rev" });
      store.setUserRbacRole(reviewer.user_id, "scientific_reviewer");
      const member = store.upsertGitHubUser({ github_id: 23, github_login: "regular-member" });

      const hdr = (uid: string, extra: Record<string, string> = {}) => ({
        "Content-Type": "application/json",
        "X-Forwarded-Proto": "https",
        Cookie: `__Host-fmv_session=${store.createUserSession(uid, 3600).rawToken}`,
        ...extra,
      });

      store.syncDeclarativeCatalog([
        {
          scenario_id: "rel-gate-immutable",
          title: "Release Gate Immutable",
          goal: "Must not be downgraded by draft version creation",
          mode: "solver_headless",
          target: "fullmag-repo-unit",
          profile: "repo-unit-isolated",
          catalog_tier: "release_gate",
          entrypoint_source: "print('v1')\n",
          steps: [{ step_id: "s1", action: "run" }],
          assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
        },
        {
          scenario_id: "pr-gate-immutable",
          title: "PR Gate Immutable",
          goal: "Must not be downgraded by draft version creation",
          mode: "solver_headless",
          target: "fullmag-repo-unit",
          profile: "repo-unit-isolated",
          catalog_tier: "pr_gate",
          entrypoint_source: "print('v1')\n",
          steps: [{ step_id: "s1", action: "run" }],
          assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
        },
      ]);

      // 1. Member and scientific_reviewer cannot create release_gate, pr_gate, or catalog_managed scenarios (403)
      for (const actor of [member, reviewer]) {
        const createRel = await fetch(`${base}/api/scenarios`, {
          method: "POST",
          headers: hdr(actor.user_id),
          body: JSON.stringify({
            scenario_id: `unauth-rel-${actor.github_login}`,
            title: "Unauthorized Release Gate",
            goal: "Should fail 403",
            mode: "solver_headless",
            target: "fullmag-repo-unit",
            profile: "repo-unit-isolated",
            catalog_tier: "release_gate",
            steps: [{ step_id: "s1", action: "run" }],
            assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
          }),
        });
        assert.equal(createRel.status, 403);
        assert.equal(store.getScenario(`unauth-rel-${actor.github_login}`), null);

        const createManaged = await fetch(`${base}/api/scenarios`, {
          method: "POST",
          headers: hdr(actor.user_id),
          body: JSON.stringify({
            scenario_id: `unauth-managed-${actor.github_login}`,
            title: "Unauthorized Managed Flag",
            goal: "Should fail 403",
            mode: "solver_headless",
            target: "fullmag-repo-unit",
            profile: "repo-unit-isolated",
            catalog_managed: true,
            steps: [{ step_id: "s1", action: "run" }],
            assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
          }),
        });
        assert.equal(createManaged.status, 403);
        assert.equal(store.getScenario(`unauth-managed-${actor.github_login}`), null);
      }

      // 2. Member and scientific_reviewer cannot downgrade release_gate / pr_gate or clear catalog_managed via POST /api/scenarios/:id/versions (403)
      for (const actor of [member, reviewer]) {
        for (const gateId of ["rel-gate-immutable", "pr-gate-immutable"]) {
          const downgradeRes = await fetch(`${base}/api/scenarios/${gateId}/versions`, {
            method: "POST",
            headers: hdr(actor.user_id),
            body: JSON.stringify({
              title: "Attempted Downgrade",
              goal: "Try to downgrade gate to exploratory",
              catalog_tier: "exploratory",
              catalog_managed: false,
              steps: [{ step_id: "s1", action: "run" }],
              assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
            }),
          });
          assert.equal(downgradeRes.status, 403);
        }
      }
      assert.equal(store.getScenario("rel-gate-immutable")?.catalog_tier, "release_gate");
      assert.equal(store.getScenario("rel-gate-immutable")?.catalog_managed, true);
      assert.equal(store.getScenario("pr-gate-immutable")?.catalog_tier, "pr_gate");
      assert.equal(store.getScenario("pr-gate-immutable")?.catalog_managed, true);

      // 3. Admin CAN create a release_gate scenario, while catalog_managed is unconditionally stripped on HTTP create and version endpoints
      const adminCreateGate = await fetch(`${base}/api/scenarios`, {
        method: "POST",
        headers: hdr(admin.user_id),
        body: JSON.stringify({
          scenario_id: "admin-created-gate",
          title: "Admin Gate",
          goal: "Admin creates pr_gate; catalog_managed stripped",
          mode: "solver_headless",
          target: "fullmag-repo-unit",
          profile: "repo-unit-isolated",
          catalog_tier: "pr_gate",
          catalog_managed: true,
          steps: [{ step_id: "s1", action: "run" }],
          assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
        }),
      });
      assert.equal(adminCreateGate.status, 201);
      assert.equal(store.getScenario("admin-created-gate")?.catalog_tier, "pr_gate");
      assert.equal(store.getScenario("admin-created-gate")?.catalog_managed, false);

      // Admin creating a new version on declarative catalog scenario with catalog_managed: false NEVER overwrites catalog_managed
      const adminVerManagedStrip = await fetch(`${base}/api/scenarios/rel-gate-immutable/versions`, {
        method: "POST",
        headers: hdr(admin.user_id),
        body: JSON.stringify({
          title: "Admin v2 on managed gate",
          goal: "catalog_managed must remain true",
          target: "fullmag-repo-unit",
          profile: "repo-unit-isolated",
          catalog_managed: false,
          steps: [{ step_id: "s1", action: "run" }],
          assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
        }),
      });
      assert.equal(adminVerManagedStrip.status, 201);
      assert.equal(store.getScenario("rel-gate-immutable")?.catalog_managed, true);
      assert.equal(store.getScenario("rel-gate-immutable")?.catalog_tier, "release_gate");

      // Direct store.createScenarioVersion defense-in-depth: rejects invalid catalog_tier, blocks unauthenticated downgrade, and hashes catalog_tier in idempotency key
      assert.throws(
        () =>
          store.createScenarioVersion("admin-created-gate", {
            title: "Bad tier",
            goal: "Invalid tier",
            target: "fullmag-repo-unit",
            profile: "repo-unit-isolated",
            // @ts-expect-error testing runtime invalid catalog_tier
            catalog_tier: "invalid_tier",
            steps: [{ step_id: "s1", action: "run" }],
            assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
          }),
        /Nieprawidłowa wartość catalog_tier/,
      );
      assert.throws(
        () =>
          store.createScenarioVersion("rel-gate-immutable", {
            title: "Direct store downgrade blocked",
            goal: "No admin options",
            target: "fullmag-repo-unit",
            profile: "repo-unit-isolated",
            catalog_tier: "exploratory",
            catalog_managed: false,
            steps: [{ step_id: "s1", action: "run" }],
            assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
          }),
        /wymaga autoryzacji administratora/,
      );

      // Admin explicit tier promotion logs scenario.catalog_tier_updated and enforces payloadHash on Idempotency-Key
      const adminPromote = await fetch(`${base}/api/scenarios/admin-created-gate/versions`, {
        method: "POST",
        headers: hdr(admin.user_id, { "Idempotency-Key": "idem-tier-hash-1" }),
        body: JSON.stringify({
          title: "Promoted to release_gate",
          goal: "Admin promotion",
          target: "fullmag-repo-unit",
          profile: "repo-unit-isolated",
          catalog_tier: "release_gate",
          steps: [{ step_id: "s1", action: "run" }],
          assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
        }),
      });
      assert.equal(adminPromote.status, 201);
      assert.equal(store.getScenario("admin-created-gate")?.catalog_tier, "release_gate");

      const idemConflict = await fetch(`${base}/api/scenarios/admin-created-gate/versions`, {
        method: "POST",
        headers: hdr(admin.user_id, { "Idempotency-Key": "idem-tier-hash-1" }),
        body: JSON.stringify({
          title: "Promoted to release_gate",
          goal: "Admin promotion",
          target: "fullmag-repo-unit",
          profile: "repo-unit-isolated",
          catalog_tier: "pr_gate",
          steps: [{ step_id: "s1", action: "run" }],
          assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
        }),
      });
      assert.equal(idemConflict.status, 409);

      const auditEntries = store.listSecurityAuditLog({ limit: 50 });
      assert.ok(auditEntries.some((e) => e.action === "scenario.catalog_tier_mutation_denied"));
      assert.ok(
        auditEntries.some(
          (e) =>
            e.action === "scenario.catalog_tier_updated" &&
            e.target_id === "admin-created-gate" &&
            e.metadata.catalog_tier === "release_gate",
        ),
      );

      // Hygiene checks (M1, M2, M3, M4):
      // M3: non-integer limit on GET /api/runs returns 400
      const fractionalLimit = await fetch(`${base}/api/runs?limit=2.5`, { headers: hdr(member.user_id) });
      assert.equal(fractionalLimit.status, 400);

      // M2: applyMigrations throws on unknown throughMigrationId
      const { DatabaseSync } = await import("node:sqlite");
      const memDb = new DatabaseSync(":memory:");
      try {
        assert.throws(
          () => applyMigrations(memDb, { throughMigrationId: "999_nonexistent_migration" }),
          /Unknown throughMigrationId/,
        );
      } finally {
        memDb.close();
      }

      // M4: long variant/sweep labels preserve -${jobIndex} in campaign script filenames without collision
      store.createScenarioDraft({
        scenario_id: "long-label-campaign-study",
        title: "Long Label Study",
        goal: "Verify persistCampaignScriptInternal preserves -jobIndex suffix",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-solver-cpu",
        source_kind: "fullmag_python",
        entrypoint_source: "B_EXT = 0.1\nprint(B_EXT)\n",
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
            atol: 1e-3,
            rtol: 1e-3,
            unit: "1",
          },
        ],
      });
      const longPrefix = "very_long_variant_and_sweep_label_stem_".repeat(3); // 117 chars
      const longCamp = store.createScenarioCampaign({
        scenario_id: "long-label-campaign-study",
        title: "Long Label Sweep",
        include_mumax3_oracle: false,
        sweep_param_name: "B_EXT",
        sweep_points: [
          { label: `${longPrefix}_ptA`, value: 0.1 },
          { label: `${longPrefix}_ptB`, value: 0.2 },
        ],
        variants: [
          {
            variant_id: "fdm_cpu_double_long_variant_identifier_prefix",
            label: "FDM CPU FP64 Long",
            enabled: true,
            spec: { engine: "fullmag", discretization: "fdm", device: "cpu", precision: "double" },
          },
        ],
      });
      const variantNodes = longCamp.nodes.filter((n) => n.kind === "variant_run");
      assert.equal(variantNodes.length, 2);
      assert.match(variantNodes[0]!.spec?.script_path ?? "", /-1\.py$/);
      assert.match(variantNodes[1]!.spec?.script_path ?? "", /-2\.py$/);
      assert.notEqual(variantNodes[0]!.spec?.script_path, variantNodes[1]!.spec?.script_path);

      // M1: readOracleCacheSeries returns null (never throws ValidationError or leaks raw pointer JSON) on invalid/missing __disk_ref_v1
      const refRunId = variantNodes[0]!.lab_run_id!;
      const refAttemptId = variantNodes[0]!.attempt_id!;
      const rawDb = new DatabaseSync(path.join(dir, "hub.sqlite"));
      try {
        rawDb
          .prepare(
            `INSERT INTO oracle_result_cache (
              oracle_cache_key, script_sha256, oracle_version, gpu_arch,
              lab_run_id, attempt_id, observables_json, series_json, created_at
            ) VALUES (?, ?, 'mumax3.10', 'sm_89', ?, ?, '{}', ?, ?)`,
          )
          .run(
            "bad-ptr-traversal",
            "1".repeat(64),
            refRunId,
            refAttemptId,
            '{"__disk_ref_v1":true,"relative_path":"../escape.json","sha256":"' + "2".repeat(64) + '"}',
            new Date().toISOString(),
          );
        rawDb
          .prepare(
            `INSERT INTO oracle_result_cache (
              oracle_cache_key, script_sha256, oracle_version, gpu_arch,
              lab_run_id, attempt_id, observables_json, series_json, created_at
            ) VALUES (?, ?, 'mumax3.10', 'sm_89', ?, ?, '{}', ?, ?)`,
          )
          .run(
            "bad-ptr-malformed",
            "3".repeat(64),
            refRunId,
            refAttemptId,
            '{"__disk_ref_v1": "broken"}',
            new Date().toISOString(),
          );
      } finally {
        rawDb.close();
      }
      assert.equal(store.readOracleCacheSeries("bad-ptr-traversal"), null);
      assert.equal(store.readOracleCacheSeries("bad-ptr-malformed"), null);
    } finally {
      server.closeAllConnections();
      server.close();
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
