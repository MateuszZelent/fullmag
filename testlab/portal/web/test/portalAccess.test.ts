import assert from "node:assert/strict";
import { test } from "node:test";

import type { ScenarioDetailRecord } from "@testlab/contracts";
import type { AuthStatusResponse } from "../src/api/client.ts";
import { canDeleteScenario, portalReadOnly } from "../src/model/portalAccess.ts";

const admin = { is_admin: true, rbac_role: "admin" } as AuthStatusResponse;
const draft = {
  catalog_tier: "exploratory", catalog_managed: false, active_version_id: null,
  versions: [{ qualification_status: "draft" }],
} as ScenarioDetailRecord;

test("effective Hub role takes precedence over the stored user and supports older sessions", () => {
  const viewer = { user: { rbac_role: "viewer" }, is_admin: false } as AuthStatusResponse;
  assert.equal(portalReadOnly(viewer), true);
  assert.equal(portalReadOnly({ ...viewer, rbac_role: "viewer", user: null }), true);
  for (const role of ["member", "scientific_reviewer", "admin"] as const) {
    assert.equal(portalReadOnly({ ...viewer, rbac_role: role }), false);
  }
  assert.equal(portalReadOnly({ ...admin, rbac_role: undefined, user: null }), false);
});

test("permanent deletion requires an administrator and an unprotected exploratory scenario", () => {
  assert.equal(canDeleteScenario(admin, draft), true);
  assert.equal(canDeleteScenario(null, draft), false);
  assert.equal(canDeleteScenario({ ...admin, is_admin: false, rbac_role: "member" }, draft), false);
  assert.equal(canDeleteScenario({ ...admin, rbac_role: "viewer" }, draft), false);
  for (const change of [
    { catalog_managed: true }, { catalog_tier: "release_gate" }, { catalog_tier: "pr_gate" },
    { active_version_id: "v1" }, { versions: [...draft.versions, { qualification_status: "qualified" }] },
  ]) assert.equal(canDeleteScenario(admin, { ...draft, ...change } as ScenarioDetailRecord), false);
});
