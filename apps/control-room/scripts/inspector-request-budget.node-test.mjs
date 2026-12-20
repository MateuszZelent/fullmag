import assert from "node:assert/strict";
import test from "node:test";

import {
  createInspectorRequestBudgetState,
  inspectorVisualizationMutationTarget,
  textureMutationRequests,
  recordInspectorRequestBudget,
  resetInspectorDocumentBudget,
} from "./lib/inspector-request-budget.mjs";

test("one independent MicroLab refresh does not consume the texture Apply budget", () => {
  const probe = "GET /v2/platform/microlab/device";
  const apply = [
    "POST /v2/sessions/current/model/transactions",
    "GET /v2/sessions/current/status",
    "GET /v2/sessions/current/simulation/preparation",
    "GET /v2/sessions/current/model/geometry/validation",
    "GET /v2/sessions/current/model/readiness",
    "GET /v2/sessions/current/meshing/meshes/shared-domain/manifest",
    "GET /v2/sessions/current/simulation/solver/status",
    "GET /v2/sessions/current/simulation/stages/execution",
    "GET /v2/sessions/current/model/regions",
    "GET /v2/sessions/current/data/fields",
    "GET /v2/sessions/current/simulation/runs/current",
    "POST /v2/sessions/current/model/script/patch",
    "POST /v2/sessions/current/model/syncs",
    "POST /v2/sessions/current/model/script/analyze",
  ];
  assert.equal(apply.length, 14);
  for (const index of [0, 4, apply.length]) {
    const recorded = Object.freeze([...apply.slice(0, index), probe, ...apply.slice(index)]);
    assert.deepEqual(textureMutationRequests(recorded), apply);
    assert.equal(recorded.length, 15);
  }
  assert.deepEqual(textureMutationRequests(apply), apply);
  for (const extra of [probe, apply[0], apply[1], "POST /v2/platform/microlab/device", probe + "?reload=1"]) {
    assert.deepEqual(textureMutationRequests([probe, ...apply, extra]), [...apply, extra]);
  }
});

test("resets GET budget at a document boundary while retaining cumulative evidence", () => {
  const state = createInspectorRequestBudgetState();
  resetInspectorDocumentBudget(state, "document-1");

  const first = recordInspectorRequestBudget(state, {
    method: "GET",
    requestKey: "GET /v2/sessions/current/model/scene",
    requestLimit: 1,
  });
  assert.deepEqual(first, {
    count: 1,
    cumulativeCount: 1,
    documentId: 1,
    exceeded: false,
    scope: "document",
  });

  resetInspectorDocumentBudget(state, "document-2");
  const second = recordInspectorRequestBudget(state, {
    method: "GET",
    requestKey: "GET /v2/sessions/current/model/scene",
    requestLimit: 1,
  });
  assert.equal(second.count, 1);
  assert.equal(second.cumulativeCount, 2);
  assert.equal(second.documentId, 2);
  assert.equal(second.exceeded, false);
  assert.equal(state.cumulativeCounts.get("GET /v2/sessions/current/model/scene"), 2);
});

test("rejects repeated GETs within one document", () => {
  const state = createInspectorRequestBudgetState();
  resetInspectorDocumentBudget(state, "document-1");

  recordInspectorRequestBudget(state, {
    method: "GET",
    requestKey: "GET /v2/sessions/current/model/scene",
    requestLimit: 1,
  });
  const repeated = recordInspectorRequestBudget(state, {
    method: "GET",
    requestKey: "GET /v2/sessions/current/model/scene",
    requestLimit: 1,
  });

  assert.equal(repeated.count, 2);
  assert.equal(repeated.cumulativeCount, 2);
  assert.equal(repeated.documentId, 1);
  assert.equal(repeated.exceeded, true);
  assert.equal(repeated.scope, "document");
});

test("keeps mutation budgets scenario-scoped across document boundaries", () => {
  const state = createInspectorRequestBudgetState();
  resetInspectorDocumentBudget(state, "document-1");
  const first = recordInspectorRequestBudget(state, {
    method: "POST",
    requestKey: "POST /v2/sessions/current/model/transactions",
    requestLimit: 1,
  });
  resetInspectorDocumentBudget(state, "document-2");
  const second = recordInspectorRequestBudget(state, {
    method: "POST",
    requestKey: "POST /v2/sessions/current/model/transactions",
    requestLimit: 1,
  });

  assert.equal(first.scope, "scenario");
  assert.equal(first.exceeded, false);
  assert.equal(second.scope, "scenario");
  assert.equal(second.count, 2);
  assert.equal(second.cumulativeCount, 2);
  assert.equal(second.exceeded, true);
});


test("attributes each Inspector action using its payload even with a camera write in the same window", () => {
  const colorChanges = ["orientation", "component_x", "solid", "orientation"].map(
    (surface_color_source) => ({
      overrides: [{ scope: "object", scope_id: "film", style: { surface_color_source } }],
    }),
  );
  const camera = { camera: { projection: "orthographic" } };
  const airbox = {
    layers: { airbox: { bounds: { visible: false } } },
    overrides: colorChanges.at(-1).overrides,
  };
  const mutations = [colorChanges[0], camera, ...colorChanges.slice(1), airbox];
  assert.deepEqual(mutations.map(inspectorVisualizationMutationTarget), [
    "Object", null, "Object", "Object", "Object", "Airbox",
  ]);
  assert.equal(inspectorVisualizationMutationTarget({
    overrides: [{ scope: "object", scope_id: "different-object", style: { surface_color_source: "solid" } }],
  }), null);
});
