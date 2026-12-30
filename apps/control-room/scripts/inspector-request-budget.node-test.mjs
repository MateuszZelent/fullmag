import assert from "node:assert/strict";
import test from "node:test";

import {
  countInspectorActionRequests,
  createInspectorRequestBudgetState,
  inspectorVisualizationMutationTarget,
  isInspectorCameraPersistencePatch,
  recordInspectorRequestBudget,
  resetInspectorDocumentBudget,
} from "./lib/inspector-request-budget.mjs";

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


test("keeps independent MicroLab refreshes outside the Inspector action budget", () => {
  const actionRequests = [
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
  const profileRead = "GET /v2/platform/microlab/device";
  const observed = [actionRequests[0], profileRead, ...actionRequests.slice(1)];

  assert.equal(observed.length, 15);
  assert.equal(countInspectorActionRequests(observed), 14);
  assert.equal(countInspectorActionRequests(actionRequests), 14);
  assert.equal(countInspectorActionRequests([...observed, actionRequests[1]]), 15);
  assert.equal(countInspectorActionRequests([
    ...observed, "PUT /v2/platform/microlab/device",
  ]), 15);
  assert.equal(countInspectorActionRequests([
    ...observed, "GET /v2/platform/microlab/device?unexpected=true",
  ]), 15);

  const budget = createInspectorRequestBudgetState();
  resetInspectorDocumentBudget(budget, "magnetic-texture");
  for (let count = 1; count <= 9; count += 1) {
    const result = recordInspectorRequestBudget(budget, {
      method: "GET", requestKey: profileRead, requestLimit: 8,
    });
    assert.equal(result.exceeded, count > 8);
  }
  assert.equal(budget.cumulativeCounts.get(profileRead), 9);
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

test("recognizes only complete, valid camera-only persistence payloads", () => {
  const camera = {
    fov_degrees: 42, orthographic_scale: null, position: [2e-6, 1.4e-6, 2e-6],
    projection: "perspective", target: [0, 0, 0], up: [0, 0, 1],
  };
  assert.equal(isInspectorCameraPersistencePatch({ camera }), true);
  assert.equal(isInspectorCameraPersistencePatch({ camera: { ...camera, projection: "orthographic", orthographic_scale: 2e-6 } }), true);
  for (const patch of [
    null, {}, { camera: {} }, { camera, overrides: [] }, { camera, layers: {} },
    { camera: { ...camera, extra: true } }, { camera: { ...camera, fov_degrees: NaN } },
    { camera: { ...camera, projection: "unknown" } }, { camera: { ...camera, position: [0, 0, 0] } },
    { camera: { ...camera, up: [0, 0, 0] } }, { camera: { ...camera, target: [0, Infinity, 0] } },
    { camera: { ...camera, orthographic_scale: -1 } },
  ]) assert.equal(isInspectorCameraPersistencePatch(patch), false);
});
