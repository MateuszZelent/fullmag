import assert from "node:assert/strict";
import test from "node:test";

import {
  browserLogError,
  mtjAuthoringSmokeFailure,
  startMtjFixtureServer,
} from "./smoke-mtj-authoring-ui-cdp.mjs";

test("MTJ smoke fixture server enforces session bootstrap, CRUD, clone-only validation, and 409 conflict", async () => {
  const fixture = await startMtjFixtureServer({ initialPhysicsGraphEnabled: true });
  try {
    const rev0 = fixture.sceneRevision();
    const sessionsRes = await fetch(`${fixture.baseUrl}/v2/sessions`);
    assert.equal(sessionsRes.status, 200);
    assert.ok(sessionsRes.headers.get("x-fullmag-api-instance"));
    const sessionsJson = await sessionsRes.json();
    assert.equal(sessionsJson.sessions[0].session_id, "mtj-smoke");
    assert.equal(sessionsJson.sessions[0].current, true);

    const statusRes = await fetch(`${fixture.baseUrl}/v2/sessions/mtj-smoke/status`);
    assert.equal(statusRes.status, 200);
    const statusJson = await statusRes.json();
    assert.equal(statusJson.session.session_id, "mtj-smoke");
    assert.ok(statusJson.session.session_epoch);
    assert.ok(statusJson.session.request_scope_epoch);
    assert.equal(statusJson.lifecycle.connectivity, "connected");
    assert.ok(statusJson.capabilities.mtj_authoring.interlayer_exchange);
    assert.ok(statusJson.capabilities.mtj_authoring.voronoi_granular);
    assert.ok(statusJson.capabilities.mtj_authoring.mtj_sweeps);

    const graphRes = await fetch(`${fixture.baseUrl}/v2/sessions/current/model/physics-graph`);
    assert.equal(graphRes.status, 200);
    const graph = await graphRes.json();
    assert.ok(graph.modules.some((m) => m.id === "known-tunnel" && m.kind === "tunnel_barrier"));
    assert.ok(graph.modules.some((m) => m.id === "future-tunnel" && m.activation === "unsupported"));
    assert.ok(graph.modules.some((m) => m.id === "known-pma" && m.kind === "interfacial_anisotropy"));
    assert.ok(graph.modules.some((m) => m.id === "known-circuit" && m.kind === "external_circuit"));

    const tbRes = await fetch(`${fixture.baseUrl}/v2/sessions/current/model/tunnel-barriers`);
    assert.equal(tbRes.status, 200);
    const tbJson = await tbRes.json();
    const knownTb = tbJson.items.find((item) => item.id === "known-tunnel");
    const futureTb = tbJson.items.find((item) => item.id === "future-tunnel");
    assert.equal(knownTb.ra_p, 1.2e-11);
    assert.equal(knownTb.v_breakdown, 1.2);
    assert.equal(futureTb.kind, "unsupported");

    // Clone-only validation does not increment scene_revision.
    const valRes = await fetch(`${fixture.baseUrl}/v2/sessions/current/model/mtj-validation`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        candidate: {
          kind: "tunnel_barrier",
          operation: "create",
          resource: { id: "draft-tb", v_breakdown: 1.5 },
        },
      }),
    });
    assert.equal(valRes.status, 200);
    const valJson = await valRes.json();
    assert.equal(valJson.valid, true);
    assert.equal(valJson.capability_status, "semantic_only");
    assert.deepEqual(valJson.issues, []);
    assert.equal(fixture.sceneRevision(), rev0);

    // Invalid v_breakdown yields valid=false and capability_status=unsupported.
    const badValRes = await fetch(`${fixture.baseUrl}/v2/sessions/current/model/mtj-validation`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        candidate: {
          kind: "tunnel_barrier",
          operation: "create",
          resource: { id: "draft-tb", v_breakdown: 0 },
        },
      }),
    });
    assert.equal(badValRes.status, 200);
    const badValJson = await badValRes.json();
    assert.equal(badValJson.valid, false);
    assert.equal(badValJson.capability_status, "unsupported");
    assert.equal(badValJson.issues[0].code, "invalid_v_breakdown");

    // Creating a tunnel barrier advances scene_revision.
    const createRes = await fetch(`${fixture.baseUrl}/v2/sessions/current/model/tunnel-barriers`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        base_revision: rev0,
        resource: { id: "added-tb", enabled: true, ra_p: 1e-11 },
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
        resource: { id: "added-tb", enabled: true, ra_p: 2e-11 },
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
