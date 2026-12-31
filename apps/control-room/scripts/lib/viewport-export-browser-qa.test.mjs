import assert from "node:assert/strict";
import { test } from "vitest";

import {
  matchesExportQualityRoute,
  readStableViewportPngReference,
  readViewportInspectorState,
} from "./viewport-export-browser-qa.mjs";

test("export visits Quality without changing the session, selection, API pin or other panels", () => {
  const path = "http://127.0.0.1:3100/session/S~disk/3dview/airbox/visualization";
  const before = path + "?fullmag_api_instance=a&right=export&hide=left&hide=right#test";
  const quality = path + "?fullmag_api_instance=a&right=view%3Aquality&hide=left#test";
  assert.ok(matchesExportQualityRoute(path, path + "?right=view%3Aquality"));
  assert.ok(matchesExportQualityRoute(before, quality));
  for (const changed of [
    quality.replace("S~disk", "B~disk"), quality.replace("airbox", "objects/film"),
    quality.replace("instance=a", "instance=b"), quality.replace("hide=left", "hide=right"),
    quality.replace("quality", "appearance"), quality.replace("#test", "&right=export#test"),
  ]) assert.equal(matchesExportQualityRoute(before, changed), false, changed);
});

function makePage({ context, open, selectedTab }) {
  const button = {
    getAttribute(name) {
      if (name === "data-active") return "true";
      if (name === "aria-pressed") return String(open);
      return null;
    },
  };
  const rail = {
    querySelector(selector) {
      return selector === `[data-rail-item="${context}"]` ? button : null;
    },
  };
  const tabs = {
    async count() {
      return 1;
    },
    first() {
      return {
        async innerText() {
          return selectedTab;
        },
      };
    },
  };
  const region = {
    async waitFor({ state }) {
      assert.equal(state, "attached");
    },
    locator(selector) {
      assert.equal(selector, '[role="tab"][aria-selected="true"]');
      return tabs;
    },
  };
  return {
    locator(selector) {
      if (selector === '.fm-side-rail[data-side="right"]') {
        return { waitFor: async () => undefined };
      }
      assert.ok(selector === '[aria-label="3D Export"]' || selector === '[aria-label="3D View Settings"]');
      return region;
    },
    async evaluate(callback, selector) {
      const previousDocument = globalThis.document;
      globalThis.document = {
        querySelector(query) {
          assert.equal(query, selector);
          return rail;
        },
      };
      try {
        return callback(selector);
      } finally {
        if (previousDocument === undefined) delete globalThis.document;
        else globalThis.document = previousDocument;
      }
    },
  };
}

test("readViewportInspectorState preserves the selected export mode while the panel is collapsed", async () => {
  const state = await readViewportInspectorState(
    makePage({ context: "export", open: false, selectedTab: "3D model" }),
  );

  assert.deepEqual(state, { context: "export", open: false, section: "3D model" });
});

test("readViewportInspectorState preserves the selected view section while the panel is collapsed", async () => {
  const state = await readViewportInspectorState(
    makePage({ context: "view", open: false, selectedTab: "Appearance" }),
  );

  assert.deepEqual(state, { context: "view", open: false, section: "Appearance" });
});


function referenceWithRed(red) {
  return { decoded: { width: 1, height: 1, data: Uint8Array.of(red, 70, 180, 190) } };
}

test("PNG framing uses two matching unaligned captures, not the first transitional raster", async () => {
  const first = referenceWithRed(80);
  const settled = referenceWithRed(58);
  const chosen = referenceWithRed(58);
  const samples = [first, settled, chosen];
  const labels = [];
  const result = await readStableViewportPngReference(async (label) => {
    labels.push(label);
    return samples.shift();
  });
  assert.equal(result.reference, chosen);
  assert.equal(result.attempts, 3);
  assert.equal(labels.length, 3);
});

test("PNG framing fails when the unaligned reference keeps changing", async () => {
  let index = 0;
  await assert.rejects(
    () => readStableViewportPngReference(async () => referenceWithRed((index += 20))),
    /did not stabilize before axis framing after 6 captures/,
  );
  assert.equal(index, 120);
});
