import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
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
});
