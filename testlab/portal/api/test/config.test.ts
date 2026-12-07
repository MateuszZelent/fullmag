import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { loadPortalConfig } from "../dist/index.js";

describe("FullMagValid portal config (FULLMAGVALID_* with TESTLAB_* fallback)", () => {
  it("prefers FULLMAGVALID_* variables over legacy TESTLAB_* variables", () => {
    const cfg = loadPortalConfig({
      FULLMAGVALID_HOST: "127.0.0.1",
      TESTLAB_HOST: "0.0.0.0",
      FULLMAGVALID_PORT: "4180",
      TESTLAB_PORT: "8080",
      FULLMAGVALID_DB_PATH: "F:\\FullMagValid\\data\\fullmagvalid.sqlite",
      TESTLAB_DB_PATH: "/var/lib/testlab/db/testlab.sqlite",
      FULLMAGVALID_ARTIFACTS_DIR: "F:\\FullMagValid\\artifacts",
      FULLMAGVALID_PUBLIC_ORIGIN: "https://valid.fullmag.mzelent.pl:8443",
    });
    assert.equal(cfg.host, "127.0.0.1");
    assert.equal(cfg.port, 4180);
    assert.equal(cfg.dbPath, "F:\\FullMagValid\\data\\fullmagvalid.sqlite");
    assert.equal(cfg.artifactsDir, "F:\\FullMagValid\\artifacts");
    assert.equal(cfg.publicOrigin, "https://valid.fullmag.mzelent.pl:8443");
    assert.equal(cfg.authMode, "disabled");
  });

  it("falls back to legacy TESTLAB_* variables when FULLMAGVALID_* are absent", () => {
    const cfg = loadPortalConfig({
      TESTLAB_HOST: "127.0.0.1",
      TESTLAB_PORT: "9090",
      TESTLAB_DB_PATH: "/tmp/legacy.sqlite",
      TESTLAB_ARTIFACTS_DIR: "/tmp/legacy-artifacts",
      TESTLAB_SOLVER_WORKER_TOKEN: "tok-solver-1",
    });
    assert.equal(cfg.host, "127.0.0.1");
    assert.equal(cfg.port, 9090);
    assert.equal(cfg.dbPath, "/tmp/legacy.sqlite");
    assert.equal(cfg.artifactsDir, "/tmp/legacy-artifacts");
    assert.equal(cfg.workerCredentials.length, 1);
    assert.equal(cfg.workerCredentials[0]?.token, "tok-solver-1");
  });

  it("fails closed when FULLMAGVALID_AUTH_MODE=github_oauth lacks required OAuth/session secrets", () => {
    assert.throws(
      () =>
        loadPortalConfig({
          FULLMAGVALID_AUTH_MODE: "github_oauth",
          FULLMAGVALID_PUBLIC_ORIGIN: "https://valid.fullmag.mzelent.pl:8443",
        }),
      /FULLMAGVALID_GITHUB_CLIENT_ID|FULLMAGVALID_SESSION_SECRET/,
    );

    assert.throws(
      () =>
        loadPortalConfig({
          FULLMAGVALID_AUTH_MODE: "github_oauth",
          FULLMAGVALID_PUBLIC_ORIGIN: "https://valid.fullmag.mzelent.pl:8443",
          FULLMAGVALID_GITHUB_CLIENT_ID: "cid",
          FULLMAGVALID_GITHUB_CLIENT_SECRET: "csec",
          FULLMAGVALID_SESSION_SECRET: "short",
        }),
      /32/,
    );
  });

  it("loads complete github_oauth and GitHub Issues configuration", () => {
    const cfg = loadPortalConfig({
      FULLMAGVALID_AUTH_MODE: "github_oauth",
      FULLMAGVALID_PUBLIC_ORIGIN: "https://valid.fullmag.mzelent.pl:8443/",
      FULLMAGVALID_GITHUB_CLIENT_ID: "gh-client-id",
      FULLMAGVALID_GITHUB_CLIENT_SECRET: "gh-client-secret",
      FULLMAGVALID_SESSION_SECRET: "a".repeat(48),
      FULLMAGVALID_GITHUB_REPO: "MateuszZelent/fullmag",
      FULLMAGVALID_GITHUB_ISSUES_TOKEN: "github_pat_example",
      FULLMAGVALID_GH_AUTO_BRANCHES: "master, main, release/*",
      FULLMAGVALID_GH_AUTO_CLOSE: "1",
    });
    assert.equal(cfg.authMode, "github_oauth");
    assert.equal(cfg.publicOrigin, "https://valid.fullmag.mzelent.pl:8443");
    assert.equal(cfg.githubOAuth?.clientId, "gh-client-id");
    assert.equal(cfg.githubOAuth?.repo, "MateuszZelent/fullmag");
    assert.equal(cfg.githubIssues?.token, "github_pat_example");
    assert.deepEqual(cfg.githubIssues?.autoBranches, ["master", "main", "release/*"]);
    assert.equal(cfg.githubIssues?.autoCloseOnPass, true);
  });
});
