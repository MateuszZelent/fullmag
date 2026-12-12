import { createHash } from "node:crypto";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { describe, it } from "node:test";

import { VALID_TOKEN_SCOPES } from "@testlab/contracts";
import { applyMigrations, seedDefaultEnvironments, TestLabStore } from "../dist/index.js";

describe("Migration 012 v4 additive schema, OAuth rbac_role preservation & token scopes/expiry", () => {
  it("applies 012 without cascading session/token deletion, preserves scientific_reviewer/viewer across OAuth logins, and mints/expires ci:ingest & ui:recorder tokens", () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-mig012-"));
    const dbPath = path.join(dir, "hub.sqlite");
    const store = new TestLabStore({ dbPath, artifactsDir: path.join(dir, "artifacts") });
    try {
      assert.ok(VALID_TOKEN_SCOPES.includes("ci:ingest"));
      assert.ok(VALID_TOKEN_SCOPES.includes("ui:recorder"));

      // 1. Existing user promoted to scientific_reviewer keeps session, token, and rbac_role after subsequent OAuth login
      const user = store.upsertGitHubUser({
        github_id: 77,
        github_login: "physicist-reviewer",
        is_bootstrap_admin: false,
      });
      assert.equal(user.rbac_role, "member");
      const sess = store.createUserSession(user.user_id, 3600);
      const promoted = store.setUserRbacRole(user.user_id, "scientific_reviewer");
      assert.equal(promoted.rbac_role, "scientific_reviewer");
      assert.equal(promoted.role, "member"); // legacy projection satisfies CHECK (role IN ('admin','member'))

      const relogin = store.upsertGitHubUser({
        github_id: 77,
        github_login: "physicist-reviewer",
        is_bootstrap_admin: false,
      });
      assert.equal(relogin.rbac_role, "scientific_reviewer");
      assert.equal(relogin.role, "member");
      assert.ok(store.resolveUserSession(sess.rawToken), "OAuth upsert must never cascade-delete active sessions");

      // Also preserves scientific_reviewer when legacy OAuth caller passes role: "member" without is_bootstrap_admin
      const legacyRelogin = store.upsertGitHubUser({
        github_id: 77,
        github_login: "physicist-reviewer",
        role: "member",
      });
      assert.equal(legacyRelogin.rbac_role, "scientific_reviewer");
      assert.equal(legacyRelogin.role, "member");

      // Viewer role is also preserved across non-admin OAuth login, while bootstrap admin upgrades to admin
      store.setUserRbacRole(user.user_id, "viewer");
      assert.equal(
        store.upsertGitHubUser({ github_id: 77, github_login: "physicist-reviewer", is_bootstrap_admin: false })
          .rbac_role,
        "viewer",
      );
      const upgradedAdmin = store.upsertGitHubUser({
        github_id: 77,
        github_login: "physicist-reviewer",
        is_bootstrap_admin: true,
      });
      assert.equal(upgradedAdmin.rbac_role, "admin");
      assert.equal(upgradedAdmin.role, "admin");

      // 2. Mint ci:ingest and ui:recorder tokens + enforce expires_at (default +90d, explicit ISO, explicit null, expired)
      const ciTok = store.createApiToken({
        owner_user_id: upgradedAdmin.user_id,
        label: "gh-actions-ingest",
        scopes: ["ci:ingest"],
        expires_at: "2099-01-01T00:00:00.000Z",
      });
      assert.deepEqual(ciTok.record.scopes, ["ci:ingest"]);
      assert.equal(ciTok.record.expires_at, "2099-01-01T00:00:00.000Z");
      assert.ok(store.resolveApiToken(ciTok.rawToken));

      const defaultExpTok = store.createApiToken({
        owner_user_id: upgradedAdmin.user_id,
        label: "default-90d-recorder",
        scopes: ["ui:recorder"],
      });
      assert.ok(defaultExpTok.record.expires_at, "Expected default +90d expires_at timestamp");
      const ninetyDaysMs = 90 * 86_400_000;
      const deltaMs = Date.parse(defaultExpTok.record.expires_at!) - Date.parse(defaultExpTok.record.created_at);
      assert.ok(Math.abs(deltaMs - ninetyDaysMs) < 5_000, `Expected +90d delta, got ${deltaMs}`);
      assert.ok(store.resolveApiToken(defaultExpTok.rawToken));

      const nullExpTok = store.createApiToken({
        owner_user_id: upgradedAdmin.user_id,
        label: "non-expiring-internal",
        scopes: ["reporter"],
        expires_at: null,
      });
      assert.equal(nullExpTok.record.expires_at, null);
      assert.ok(store.resolveApiToken(nullExpTok.rawToken));

      const expiredTok = store.createApiToken({
        owner_user_id: upgradedAdmin.user_id,
        label: "expired-recorder",
        scopes: ["ui:recorder"],
        expires_at: "2020-01-01T00:00:00.000Z",
      });
      assert.equal(store.resolveApiToken(expiredTok.rawToken), null);

      // 3. Ruling #5: catalog_tier & archived_at persistence and defaults on createScenarioDraft and syncDeclarativeCatalog
      const draftDefault = store.createScenarioDraft({
        scenario_id: "expl-draft-default",
        title: "Exploratory Draft",
        goal: "Verify default exploratory catalog_tier",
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
            atol: 1e-6,
            rtol: 1e-4,
            unit: "1",
          },
        ],
      });
      assert.equal(draftDefault.catalog_tier, "exploratory");
      assert.equal(draftDefault.archived_at, null);

      const draftRelease = store.createScenarioDraft({
        scenario_id: "rel-gate-draft",
        title: "Release Gate Draft",
        goal: "Verify explicit release_gate catalog_tier",
        mode: "solver_headless",
        target: "fullmag-repo-unit",
        profile: "repo-unit-isolated",
        catalog_tier: "release_gate",
        steps: [{ step_id: "s1", action: "run" }],
        assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
      });
      assert.equal(draftRelease.catalog_tier, "release_gate");

      store.syncDeclarativeCatalog([
        {
          scenario_id: "cat-default-pr-gate",
          title: "Catalog Default PR Gate",
          goal: "Default pr_gate in syncDeclarativeCatalog",
          mode: "solver_headless",
          target: "fullmag-repo-unit",
          profile: "repo-unit-isolated",
          entrypoint_source: "print('ok')\n",
          steps: [{ step_id: "s1", action: "run" }],
          assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
        },
        {
          scenario_id: "cat-explicit-release-gate",
          title: "Catalog Explicit Release Gate",
          goal: "Explicit release_gate in syncDeclarativeCatalog",
          mode: "solver_headless",
          target: "fullmag-repo-unit",
          profile: "repo-unit-isolated",
          catalog_tier: "release_gate",
          entrypoint_source: "print('ok')\n",
          steps: [{ step_id: "s1", action: "run" }],
          assertions: [{ assertion_id: "a1", step_id: "s1", kind: "solver.completed" }],
        },
      ]);
      assert.equal(store.getScenario("cat-default-pr-gate")?.catalog_tier, "pr_gate");
      assert.equal(store.getScenario("cat-explicit-release-gate")?.catalog_tier, "release_gate");

      // 4. Verify all Migration 012 tables, altered columns & indexes exist in SQLite
      const rawDb = new DatabaseSync(dbPath);
      try {
        const tables = (
          rawDb.prepare("SELECT name FROM sqlite_master WHERE type = 'table'").all() as Array<{ name: string }>
        ).map((r) => r.name);
        for (const expected of [
          "provision_jobs",
          "provision_slots",
          "ui_recorder_sessions",
          "scientific_reviews",
          "security_audit_log",
        ]) {
          assert.ok(tables.includes(expected), `Missing table ${expected}`);
        }

        const indexes = (
          rawDb.prepare("SELECT name FROM sqlite_master WHERE type = 'index'").all() as Array<{ name: string }>
        ).map((r) => r.name);
        for (const expectedIdx of [
          "idx_provision_jobs_claim",
          "idx_provision_jobs_lease",
          "idx_security_audit_created",
          "idx_lab_runs_cursor",
        ]) {
          assert.ok(indexes.includes(expectedIdx), `Missing index ${expectedIdx}`);
        }

        const colsOf = (table: string) =>
          (rawDb.prepare(`PRAGMA table_info(${table})`).all() as Array<{ name: string }>).map((c) => c.name);
        assert.ok(colsOf("scenarios").includes("catalog_tier"));
        assert.ok(colsOf("scenarios").includes("archived_at"));
        assert.ok(colsOf("scenarios").includes("archived_by"));
        assert.ok(colsOf("scenario_versions").includes("ui_seed_json"));
        assert.ok(colsOf("scenario_versions").includes("ui_stages_json"));
        assert.ok(colsOf("scenario_versions").includes("ui_guardian_policy_json"));
        assert.ok(colsOf("scenario_versions").includes("webgl_profile"));
        assert.ok(colsOf("lab_runs").includes("functional_verdict"));
        assert.ok(colsOf("lab_runs").includes("visual_hygiene"));
        assert.ok(colsOf("lab_runs").includes("guardian_summary_json"));
        assert.ok(colsOf("run_attempts").includes("functional_verdict"));
        assert.ok(colsOf("run_attempts").includes("visual_hygiene"));
        assert.ok(colsOf("run_attempts").includes("guardian_summary_json"));
        assert.ok(colsOf("run_attempts").includes("stages_provenance_json"));
        assert.ok(colsOf("run_attempts").includes("fem_gpu_receipt_json"));
        assert.ok(colsOf("users").includes("rbac_role"));
        assert.ok(colsOf("api_tokens").includes("expires_at"));
      } finally {
        rawDb.close();
      }
    } finally {
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("upgrades an existing 011 SQLite database in place without cascade-deleting user_sessions or api_tokens and backfills rbac_role", () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-mig011-to-012-"));
    const dbPath = path.join(dir, "upgrade.sqlite");
    const preDb = new DatabaseSync(dbPath);
    const rawSessionToken = "fmvs_pre012_session_token_value_1234567890";
    const rawApiToken = "fmv_pre012_api_token_value_1234567890";
    const now = new Date().toISOString();
    const futureExp = new Date(Date.now() + 3600_000).toISOString();
    try {
      applyMigrations(preDb, { throughMigrationId: "011_multi_gpu_per_uuid_scheduling" });
      seedDefaultEnvironments(preDb);

      preDb
        .prepare(
          `INSERT INTO users (user_id, github_id, github_login, display_name, avatar_url, role, created_at, updated_at, last_login_at)
           VALUES ('usr_pre_admin', 10, 'pre-admin', 'Pre Admin', NULL, 'admin', ?, ?, ?),
                  ('usr_pre_member', 20, 'pre-member', 'Pre Member', NULL, 'member', ?, ?, ?)`,
        )
        .run(now, now, now, now, now, now);

      const sessHash = createHash("sha256").update(rawSessionToken, "utf8").digest("hex");
      preDb
        .prepare(
          `INSERT INTO user_sessions (session_id, user_id, token_hash, expires_at, revoked_at, created_at, last_seen_at)
           VALUES ('ses_pre_1', 'usr_pre_admin', ?, ?, NULL, ?, ?)`,
        )
        .run(sessHash, futureExp, now, now);

      const tokHash = createHash("sha256").update(rawApiToken, "utf8").digest("hex");
      preDb
        .prepare(
          `INSERT INTO api_tokens (token_id, owner_user_id, label, token_prefix, token_hash, scopes_json, worker_id, worker_type, allowed_environments_json, created_at, last_used_at, revoked_at)
           VALUES ('tok_pre_1', 'usr_pre_member', 'pre-012-token', 'fmv_pre012_a', ?, '["reporter"]', NULL, NULL, '[]', ?, NULL, NULL)`,
        )
        .run(tokHash, now);
    } finally {
      preDb.close();
    }

    const store = new TestLabStore({ dbPath, artifactsDir: path.join(dir, "artifacts") });
    try {
      const resolvedSess = store.resolveUserSession(rawSessionToken);
      assert.ok(resolvedSess, "Pre-012 user_sessions row must survive Migration 012 without ON DELETE CASCADE");
      assert.equal(resolvedSess.user.role, "admin");
      assert.equal(resolvedSess.user.rbac_role, "admin");

      const resolvedTok = store.resolveApiToken(rawApiToken);
      assert.ok(resolvedTok, "Pre-012 api_tokens row with NULL expires_at must survive Migration 012");
      assert.equal(resolvedTok.expires_at, null);

      const reloginMember = store.upsertGitHubUser({
        github_id: 20,
        github_login: "pre-member",
        is_bootstrap_admin: false,
      });
      assert.equal(reloginMember.rbac_role, "member");
    } finally {
      store.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
