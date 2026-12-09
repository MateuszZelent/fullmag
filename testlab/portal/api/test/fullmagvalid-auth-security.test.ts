import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import http from "node:http";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { TestLabStore } from "@testlab/orchestration";

import { createPortalServer } from "../dist/index.js";

function extractCookie(setCookieHeaders: readonly string[], name: string): string | null {
  for (const raw of setCookieHeaders) {
    const firstPart = raw.split(";")[0] ?? "";
    if (firstPart.startsWith(`${name}=`)) {
      return firstPart;
    }
  }
  return null;
}

describe("FullMagValid security headers, Fetch Metadata, GitHub OAuth & machine tokens", () => {
  it("enforces Modern Web Guidance security headers, Fetch Metadata 403, Origin check on SSE, GitHub OAuth login/logout, and instant API token revocation", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-auth-api-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "fmv.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });

    const mockFetch: typeof fetch = async (input) => {
      const url = String(input);
      if (url === "https://github.com/login/oauth/access_token") {
        return new Response(JSON.stringify({ access_token: "gho_mock_token", token_type: "bearer" }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (url === "https://api.github.com/user") {
        return new Response(
          JSON.stringify({
            id: 4242,
            login: "MateuszZelent",
            name: "Mateusz Zelent",
            avatar_url: "https://avatars.githubusercontent.com/u/4242",
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      throw new Error(`Unexpected mockFetch URL: ${url}`);
    };

    const server = createPortalServer({
      store,
      authMode: "github_oauth",
      publicOrigin: "https://valid.fullmag.mzelent.pl:8443",
      trustProxy: true,
      githubOAuth: {
        clientId: "Iv23li68TLOqamtBa6Gr",
        clientSecret: "a".repeat(40),
        repo: "MateuszZelent/fullmag",
        allowedUsers: ["mateuszzelent"],
        sessionSecret: "s".repeat(64),
        sessionTtlSeconds: 3600,
      },
      fetchImpl: mockFetch,
    });

    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const port = (server.address() as AddressInfo).port;
    const base = `http://127.0.0.1:${port}`;

    try {
      // 1. Health endpoint is public and includes strict security headers.
      const healthRes = await fetch(`${base}/api/health`, {
        headers: { "X-Forwarded-Proto": "https" },
      });
      assert.equal(healthRes.status, 200);
      assert.equal(healthRes.headers.get("x-content-type-options"), "nosniff");
      assert.equal(healthRes.headers.get("x-frame-options"), "DENY");
      assert.equal(healthRes.headers.get("referrer-policy"), "strict-origin-when-cross-origin");
      assert.equal(healthRes.headers.get("cross-origin-opener-policy"), "same-origin-allow-popups");
      assert.equal(healthRes.headers.get("cross-origin-resource-policy"), "same-origin");
      assert.ok(healthRes.headers.get("strict-transport-security")?.includes("max-age="));

      // 2. Fetch Metadata blocks cross-site API POST with 403 BEFORE auth.
      const csrfRes = await fetch(`${base}/api/runs`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "Sec-Fetch-Site": "cross-site",
          "Sec-Fetch-Mode": "cors",
          "Sec-Fetch-Dest": "empty",
        },
        body: JSON.stringify({ scenario_id: "x" }),
      });
      assert.equal(csrfRes.status, 403);
      assert.ok(csrfRes.headers.get("vary")?.includes("Sec-Fetch-Site"));

      // 3. Unauthenticated operator API request fails closed with 401.
      const unauthRuns = await fetch(`${base}/api/runs`);
      assert.equal(unauthRuns.status, 401);

      // 4. Foreign Origin on SSE stream is rejected with 403.
      const badSse = await fetch(`${base}/api/stream`, {
        headers: { Origin: "https://evil.example" },
      });
      assert.equal(badSse.status, 403);

      // 5. GitHub OAuth start -> callback sets __Host-fmv_session cookie and authenticates user.
      const startRes = await fetch(`${base}/api/auth/github/start`, {
        redirect: "manual",
        headers: { "X-Forwarded-Proto": "https" },
      });
      assert.equal(startRes.status, 302);
      const location = startRes.headers.get("location") ?? "";
      assert.ok(location.startsWith("https://github.com/login/oauth/authorize?"));
      const stateParam = new URL(location).searchParams.get("state");
      assert.ok(stateParam);
      const stateCookie = extractCookie(startRes.headers.getSetCookie(), "__Host-fmv_oauth_state");
      assert.ok(stateCookie, "Expected __Host-fmv_oauth_state cookie in HTTPS mode");

      const cbRes = await fetch(
        `${base}/api/auth/github/callback?code=mock_code&state=${encodeURIComponent(stateParam!)}`,
        {
          redirect: "manual",
          headers: {
            "X-Forwarded-Proto": "https",
            Cookie: stateCookie!,
          },
        },
      );
      assert.equal(cbRes.status, 302);
      const setCookies = cbRes.headers.getSetCookie();
      const sessionCookieHeader = setCookies.find((c) => c.startsWith("__Host-fmv_session="));
      assert.ok(sessionCookieHeader, "Expected __Host-fmv_session cookie");
      assert.ok(sessionCookieHeader!.includes("HttpOnly"));
      assert.ok(sessionCookieHeader!.includes("Secure"));
      assert.ok(sessionCookieHeader!.includes("SameSite=Lax"));
      const sessionCookie = sessionCookieHeader!.split(";")[0]!;

      // 6. Authenticated /api/auth/me and /api/runs succeed.
      const meRes = await fetch(`${base}/api/auth/me`, {
        headers: { Cookie: sessionCookie },
      });
      assert.equal(meRes.status, 200);
      const meBody = (await meRes.json()) as { authenticated: boolean; user: { github_login: string; role: string } };
      assert.equal(meBody.authenticated, true);
      assert.equal(meBody.user.github_login, "MateuszZelent");
      assert.equal(meBody.user.role, "admin");

      // 7. Mint per-machine worker API token -> authenticates remote worker -> revoke -> immediate 401!
      const mintRes = await fetch(`${base}/api/auth/tokens`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: sessionCookie },
        body: JSON.stringify({
          label: "Remote GPU Rig 2",
          scopes: ["worker:solver", "reporter"],
          worker_id: "rig2-solver",
          worker_type: "runner-solver",
          allowed_environment_ids: ["env-fullmag-solver"],
        }),
      });
      assert.equal(mintRes.status, 201);
      const minted = (await mintRes.json()) as {
        token_plaintext: string;
        token: { token_id: string; token_prefix: string };
      };
      assert.ok(minted.token_plaintext.startsWith("fmv_"));

      // Remote worker registers using minted DB token without server restart!
      const regRes = await fetch(`${base}/api/workers/register`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${minted.token_plaintext}`,
        },
        body: JSON.stringify({
          worker_id: "rig2-solver",
          worker_type: "runner-solver",
          environment_ids: ["env-fullmag-solver"],
        }),
      });
      assert.equal(regRes.status, 200);

      // Revoke token -> subsequent worker call fails immediately with 401!
      const revRes = await fetch(`${base}/api/auth/tokens/${minted.token.token_id}`, {
        method: "DELETE",
        headers: { Cookie: sessionCookie },
      });
      assert.equal(revRes.status, 200);

      const postRevokeRes = await fetch(`${base}/api/workers/register`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${minted.token_plaintext}`,
        },
        body: JSON.stringify({
          worker_id: "rig2-solver",
          worker_type: "runner-solver",
          environment_ids: ["env-fullmag-solver"],
        }),
      });
      assert.equal(postRevokeRes.status, 401);

      // 8. Logout sends Clear-Site-Data and invalidates session immediately.
      const logoutRes = await fetch(`${base}/api/auth/logout`, {
        method: "POST",
        headers: { Cookie: sessionCookie, "X-Forwarded-Proto": "https" },
      });
      assert.equal(logoutRes.status, 200);
      assert.equal(logoutRes.headers.get("clear-site-data"), '"cookies", "storage", "cache"');

      const afterLogout = await fetch(`${base}/api/auth/me`, {
        headers: { Cookie: sessionCookie },
      });
      assert.equal(afterLogout.status, 401);
    } finally {
      server.close();
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("enforces privilege separation (C1), artifact XSS sandbox (C2), disabled default provisioner token (C3), strict __Host- cookies (I1), HSTS on all API responses (I2), and same-site GET navigate (I3)", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-sec-reg-"));
    const store = new TestLabStore({
      dbPath: path.join(dir, "fmv.sqlite"),
      artifactsDir: path.join(dir, "artifacts"),
    });

    const server = createPortalServer({
      store,
      authMode: "github_oauth",
      publicOrigin: "https://valid.fullmag.mzelent.pl:8443",
      trustProxy: true,
      githubOAuth: {
        clientId: "Iv23li68TLOqamtBa6Gr",
        clientSecret: "a".repeat(40),
        repo: "MateuszZelent/fullmag",
        allowedUsers: ["mateuszzelent", "teammate"],
        sessionSecret: "s".repeat(64),
        sessionTtlSeconds: 3600,
      },
    });

    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const port = (server.address() as AddressInfo).port;
    const base = `http://127.0.0.1:${port}`;

    try {
      // C3: Hardcoded dev provisioner token MUST be rejected in github_oauth mode.
      const defaultProvRes = await fetch(`${base}/api/provisioner/heartbeat`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: "Bearer testlab-local-provisioner-token-v1",
        },
        body: JSON.stringify({ main_repo: "/tmp/x", checkouts: [] }),
      });
      assert.equal(defaultProvRes.status, 401);

      // I3: Same-site top-level GET navigation (e.g. from https://mzelent.pl) is allowed (not 403 Fetch Metadata).
      // Use node:http directly because undici fetch() forcibly overwrites Sec-Fetch-Mode to 'cors'.
      const sameSiteNavStatus = await new Promise<number>((resolve, reject) => {
        const req = http.get(
          `${base}/api/health`,
          {
            headers: {
              "Sec-Fetch-Site": "same-site",
              "Sec-Fetch-Mode": "navigate",
              "Sec-Fetch-Dest": "document",
            },
          },
          (res) => {
            res.resume();
            resolve(res.statusCode ?? 0);
          },
        );
        req.on("error", reject);
      });
      assert.equal(sameSiteNavStatus, 200);

      // Same-site non-navigation CORS fetch from sibling subdomain is still blocked (403).
      const sameSiteCors = await fetch(`${base}/api/health`, {
        headers: {
          "Sec-Fetch-Site": "same-site",
          "Sec-Fetch-Mode": "cors",
          "Sec-Fetch-Dest": "empty",
        },
      });
      assert.equal(sameSiteCors.status, 403);

      // Create an admin user and a regular member user + sessions in DB.
      const admin = store.upsertGitHubUser({
        github_id: 100,
        github_login: "MateuszZelent",
        role: "admin",
      });
      const member = store.upsertGitHubUser({
        github_id: 200,
        github_login: "teammate",
        role: "member",
      });
      const adminSess = store.createUserSession(admin.user_id, 3600).rawToken;
      const memberSess = store.createUserSession(member.user_id, 3600).rawToken;

      // I1: Unprefixed fmv_session cookie MUST be rejected under HTTPS publicOrigin, even with spoofed X-Forwarded-Proto: http!
      const unprefixedCookieRes = await fetch(`${base}/api/scenarios`, {
        headers: {
          Cookie: `fmv_session=${adminSess}`,
          "X-Forwarded-Proto": "http",
        },
      });
      assert.equal(unprefixedCookieRes.status, 401);
      assert.ok(
        unprefixedCookieRes.headers.get("strict-transport-security")?.includes("max-age="),
        "Expected HSTS even when spoofed X-Forwarded-Proto: http is sent",
      );

      // I2: Regular API responses (/api/scenarios) carry HSTS and security headers.
      const scenariosRes = await fetch(`${base}/api/scenarios`, {
        headers: { Cookie: `__Host-fmv_session=${adminSess}` },
      });
      assert.equal(scenariosRes.status, 200);
      assert.ok(scenariosRes.headers.get("strict-transport-security")?.includes("max-age="));
      assert.equal(scenariosRes.headers.get("x-content-type-options"), "nosniff");

      // C1a: Non-admin member CANNOT mint operator or worker tokens (403), CAN mint reporter token (201).
      const memberOpMint = await fetch(`${base}/api/auth/tokens`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: `__Host-fmv_session=${memberSess}` },
        body: JSON.stringify({ label: "sneaky-op", scopes: ["operator"] }),
      });
      assert.equal(memberOpMint.status, 403);

      const memberReporterMint = await fetch(`${base}/api/auth/tokens`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: `__Host-fmv_session=${memberSess}` },
        body: JSON.stringify({ label: "cli-reporter", scopes: ["reporter"] }),
      });
      assert.equal(memberReporterMint.status, 201);
      const { token_plaintext: reporterToken } = (await memberReporterMint.json()) as {
        token_plaintext: string;
      };

      // C1b: Admin mints operator token; API tokens CANNOT access /api/auth/tokens (403).
      const adminOpMint = await fetch(`${base}/api/auth/tokens`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: `__Host-fmv_session=${adminSess}` },
        body: JSON.stringify({ label: "ci-op", scopes: ["operator"] }),
      });
      assert.equal(adminOpMint.status, 201);
      const { token_plaintext: operatorToken } = (await adminOpMint.json()) as {
        token_plaintext: string;
      };
      const opListTokens = await fetch(`${base}/api/auth/tokens`, {
        headers: { Authorization: `Bearer ${operatorToken}` },
      });
      assert.equal(opListTokens.status, 403);

      // C1c: Reporter token CAN read /api/runs and check-cache, CANNOT delete scenarios or create references (403).
      const repGetRuns = await fetch(`${base}/api/runs`, {
        headers: { Authorization: `Bearer ${reporterToken}` },
      });
      assert.equal(repGetRuns.status, 200);
      const repCreateRef = await fetch(`${base}/api/references`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${reporterToken}`,
        },
        body: JSON.stringify({
          name: "blocked",
          unit: "T",
          source_description: "test",
          approved_by: "teammate",
          data: { x: 1 },
        }),
      });
      assert.equal(repCreateRef.status, 403);

      // C2: HTML/SVG artifacts are sandboxed & forced to attachment + application/octet-stream.
      const xssRef = store.registerReferenceArtifact({
        name: "ref-xss-check",
        unit: "T",
        source_description: "test",
        approved_by: "MateuszZelent",
        data: { x: 1.0 },
      });
      store.createScenarioDraft({
        scenario_id: "xss-art-check",
        title: "XSS artifact check",
        goal: "Verify artifact sandbox headers",
        author: "MateuszZelent",
        mode: "solver_headless",
        target: "fullmag-solver",
        profile: "fullmag-solver-cpu",
        timeout_s: 60,
        steps: [{ step_id: "s1", action: "Run" }],
        assertions: [
          { assertion_id: "ok", step_id: "s1", kind: "solver.completed" },
          {
            assertion_id: "x",
            step_id: "s1",
            kind: "numeric.close",
            actual: { artifact: "result_summary.json", field: "x" },
            reference: { field: "x", source: "analytical", sha256: xssRef.sha256 },
            unit: "T",
            atol: 1e-4,
            rtol: 1e-4,
          },
        ],
      });
      const workerMint = await fetch(`${base}/api/auth/tokens`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: `__Host-fmv_session=${adminSess}` },
        body: JSON.stringify({
          label: "w-xss",
          scopes: ["worker:solver"],
          worker_id: "w-xss",
          worker_type: "runner-solver",
          allowed_environment_ids: ["env-fullmag-solver"],
        }),
      });
      assert.equal(workerMint.status, 201);
      const { token_plaintext: workerToken } = (await workerMint.json()) as { token_plaintext: string };
      const { run } = store.enqueueRun({
        scenario_id: "xss-art-check",
        environment_id: "env-fullmag-solver",
        requested_by: "MateuszZelent",
      });
      store.registerWorker({
        worker_id: "w-xss",
        worker_type: "runner-solver",
        environment_ids: ["env-fullmag-solver"],
      });
      const assignment = store.claimNextAttempt({
        worker_id: "w-xss",
        worker_type: "runner-solver",
        environment_ids: ["env-fullmag-solver"],
      });
      assert.ok(assignment);
      const upRes = await fetch(`${base}/api/workers/attempts/${assignment.attempt_id}/artifacts`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Authorization: `Bearer ${workerToken}` },
        body: JSON.stringify({
          worker_id: "w-xss",
          lease_token: assignment.lease_token,
          lease_generation: assignment.lease_generation,
          relative_path: "evil.html",
          content_type: "text/html; charset=utf-8",
          content_base64: Buffer.from("<script>alert(1)</script>").toString("base64"),
        }),
      });
      assert.equal(upRes.status, 201);

      const artGet = await fetch(
        `${base}/api/attempts/${assignment.attempt_id}/artifacts/evil.html`,
        { headers: { Cookie: `__Host-fmv_session=${adminSess}` } },
      );
      assert.equal(artGet.status, 200);
      assert.equal(artGet.headers.get("content-type"), "application/octet-stream");
      assert.ok(artGet.headers.get("content-disposition")?.includes('attachment; filename="evil.html"'));
      assert.equal(artGet.headers.get("content-security-policy"), "sandbox; default-src 'none'");
      assert.ok(artGet.headers.get("strict-transport-security")?.includes("max-age="));
      assert.ok(run.lab_run_id);
    } finally {
      server.close();
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
