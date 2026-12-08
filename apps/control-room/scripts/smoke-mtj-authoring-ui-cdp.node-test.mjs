import assert from "node:assert/strict";
import test from "node:test";

import {
  browserLogError,
  mtjAuthoringSmokeFailure,
  startMtjFixtureServer,
} from "./smoke-mtj-authoring-ui-cdp.mjs";

test("MTJ smoke fixture server enforces CRUD, clone-only validation, and 409 conflict", async () => {
  const fixture = await startMtjFixtureServer({ initialPhysicsGraphEnabled: true });
  try {
    const rev0 = fixture.sceneRevision();
    const graphRes = await fetch(`${fixture.baseUrl}/v2/sessions/current/model/physics-graph`);
    assert.equal(graphRes.status, 200);
    const graph = await graphRes.json();
    assert.ok(graph.modules.some((m) => m.id === "known-tunnel" && m.kind === "tunnel_barrier"));
    assert.ok(graph.modules.some((m) => m.id === "future-tunnel" && m.activation === "unsupported"));
    assert.ok(graph.modules.some((m) => m.id === "known-pma" && m.kind === "interfacial_anisotropy"));
    assert.ok(graph.modules.some((m) => m.id === "known-circuit" && m.kind === "external_circuit"));

    // Clone-only validation does not increment scene_revision.
    const valRes = await fetch(`${fixture.baseUrl}/v2/sessions/current/model/mtj-validation`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        candidate: {
          kind: "tunnel_barrier",
          operation: "create",
          resource: { id: "draft-tb", v_breakdown_v: 1.5 },
        },
      }),
    });
    assert.equal(valRes.status, 200);
    const valJson = await valRes.json();
    assert.equal(valJson.semantic.valid, true);
    assert.equal(valJson.execution.status, "semantic_only");
    assert.equal(fixture.sceneRevision(), rev0);

    // Creating a tunnel barrier advances scene_revision.
    const createRes = await fetch(`${fixture.baseUrl}/v2/sessions/current/model/tunnel-barriers`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        base_revision: rev0,
        resource: { id: "added-tb", enabled: true, ra_p_ohm_m2: 1e-11 },
      }),
    });
    assert.equal(createRes.status, 200);
    const rev1 = fixture.sceneRevision();
    assert.equal(rev1, rev0 + 1);

    // Stale base_revision yields HTTP 409 Conflict.
    const conflictRes = await fetch(`${fixture.baseUrl}/v2/sessions/current/model/tunnel-barriers/added-tb`, {
      method: "PATCH",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        base_revision: rev0,
        resource: { id: "added-tb", enabled: true, ra_p_ohm_m2: 2e-11 },
      }),
    });
    assert.equal(conflictRes.status, 409);
    assert.equal(fixture.sceneRevision(), rev1);

    // Delete succeeds on matching resource.
    const delRes = await fetch(`${fixture.baseUrl}/v2/sessions/current/model/tunnel-barriers/added-tb`, {
      method: "DELETE",
    });
    assert.equal(delRes.status, 200);
    assert.equal(fixture.sceneRevision(), rev1 + 1);
  } finally {
    await fixture.close();
  }
});

test("mtjAuthoringSmokeFailure aggregates browser errors and unhandled routes", () => {
  assert.equal(mtjAuthoringSmokeFailure([], []), null);
  assert.equal(browserLogError({ level: "info", text: "ok" }), null);
  assert.equal(
    browserLogError({ level: "error", text: "Boom", url: "http://127.0.0.1/app.js" }),
    "Boom (http://127.0.0.1/app.js)",
  );
  const message = mtjAuthoringSmokeFailure(["Boom"], [{ method: "GET", path: "/v2/missing" }]);
  assert.match(message, /Browser errors \(1\)/);
  assert.match(message, /\/v2\/missing/);
});
