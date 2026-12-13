import assert from "node:assert/strict";
import { afterEach, describe, it } from "node:test";
import {
  clearRegisteredTestHookProviders,
  extractSceneRevisionFromResources,
  extractWebGLContextHealth,
  installFullmagTestHooksIfEnabled,
  readTestHookCodeMirrorView,
  readTestHookViewport3DCamera,
  readTestHookWebGLHealth,
  registerTestHookCodeMirrorView,
  registerTestHookViewport3D,
  setTestHookViewport3DCamera,
  waitForTwoAnimationFrames,
} from "./installFullmagTestHooks.ts";

describe("installFullmagTestHooksIfEnabled (node:test)", () => {
  afterEach(() => {
    clearRegisteredTestHookProviders();
  });

  it("does not expose hooks in production when enableTestHooks is false or omitted", () => {
    const fakeWinFalse = { __FULLMAG_CONFIG__: { enableTestHooks: false } };
    const cleanupFalse = installFullmagTestHooksIfEnabled(fakeWinFalse, {
      isDev: false,
      getSessionScope: () => ({ session_id: "s1", session_epoch: "1", request_scope_epoch: "api:1" }),
      getSceneRevision: () => 4,
      getViewport3DCamera: () => null,
      setViewport3DCamera: async () => {},
      getWebGLHealth: () => null,
      getCodeMirrorView: () => null,
    });
    assert.equal(fakeWinFalse.__FULLMAG_TEST_HOOKS__, undefined);
    cleanupFalse();

    const fakeWinEmpty = {};
    const cleanupEmpty = installFullmagTestHooksIfEnabled(fakeWinEmpty, {
      isDev: false,
      getSessionScope: () => null,
      getSceneRevision: () => null,
    });
    assert.equal(fakeWinEmpty.__FULLMAG_TEST_HOOKS__, undefined);
    cleanupEmpty();
  });

  it("installs in development unless enableTestHooks is explicitly false", () => {
    const devWin = {};
    const cleanupDev = installFullmagTestHooksIfEnabled(devWin, {
      isDev: true,
      getSessionScope: () => ({ session_id: "dev1", session_epoch: "1", request_scope_epoch: "dev:1" }),
      getSceneRevision: () => 3,
    });
    assert.equal(devWin.__FULLMAG_TEST_HOOKS__?.version, "1.0.0");
    assert.equal(devWin.__FULLMAG_TEST_HOOKS__?.getSceneRevision(), 3);
    cleanupDev();
    assert.equal(devWin.__FULLMAG_TEST_HOOKS__, undefined);

    const devOptOutWin = { __FULLMAG_CONFIG__: { enableTestHooks: false } };
    const cleanupOptOut = installFullmagTestHooksIfEnabled(devOptOutWin, {
      isDev: true,
      getSessionScope: () => null,
      getSceneRevision: () => 3,
    });
    assert.equal(devOptOutWin.__FULLMAG_TEST_HOOKS__, undefined);
    cleanupOptOut();
  });

  it("exposes read/camera/editor hooks when enableTestHooks is true and preserves newer hook on stale cleanup", () => {
    const fakeWin = { __FULLMAG_CONFIG__: { enableTestHooks: true } };
    const cleanup1 = installFullmagTestHooksIfEnabled(fakeWin, {
      isDev: false,
      getSessionScope: () => ({ session_id: "s1", session_epoch: "2", request_scope_epoch: "api:2" }),
      getSceneRevision: () => 7,
      getViewport3DCamera: () => ({
        position: [0, 0, 1],
        target: [0, 0, 0],
        up: [0, 1, 0],
        zoom: 1,
        projection: "perspective",
      }),
      setViewport3DCamera: async () => {},
      getWebGLHealth: () => ({
        hasContext: true,
        isContextLost: false,
        renderer: "ANGLE (SwiftShader)",
        drawingBuffer: [1440, 900],
      }),
      getCodeMirrorView: () => null,
    });

    assert.equal(fakeWin.__FULLMAG_TEST_HOOKS__.version, "1.0.0");
    assert.equal(fakeWin.__FULLMAG_TEST_HOOKS__.getSceneRevision(), 7);
    assert.equal(fakeWin.__FULLMAG_TEST_HOOKS__.getSessionScope()?.session_epoch, "2");
    assert.deepEqual(fakeWin.__FULLMAG_TEST_HOOKS__.getWebGLHealth()?.drawingBuffer, [1440, 900]);

    // Simulate overlapping mount before older cleanup runs (StrictMode safety)
    const cleanup2 = installFullmagTestHooksIfEnabled(fakeWin, {
      isDev: false,
      getSessionScope: () => ({ session_id: "s2", session_epoch: "9", request_scope_epoch: "api:9" }),
      getSceneRevision: () => 11,
    });
    cleanup1();
    assert.equal(fakeWin.__FULLMAG_TEST_HOOKS__?.getSceneRevision(), 11);
    cleanup2();
    assert.equal(fakeWin.__FULLMAG_TEST_HOOKS__, undefined);
  });

  it("wires CodeMirror view registry, WebGL health extraction, and 2x requestAnimationFrame camera pose barrier", async () => {
    const viewMain = { hasFocus: false, tag: "main" };
    const viewFocused = { hasFocus: true, tag: "focused" };
    const unsubMain = registerTestHookCodeMirrorView("viewport-main", viewMain, ["script-editor"]);
    const unsubFocused = registerTestHookCodeMirrorView("viewport-aux", viewFocused);

    assert.equal(readTestHookCodeMirrorView("viewport-main"), viewMain);
    assert.equal(readTestHookCodeMirrorView("script-editor"), viewMain);
    assert.equal(readTestHookCodeMirrorView("viewport-aux"), viewFocused);
    assert.equal(readTestHookCodeMirrorView(), viewFocused);
    assert.equal(readTestHookCodeMirrorView("unknown"), null);

    unsubFocused();
    assert.equal(readTestHookCodeMirrorView(), viewMain);
    unsubMain();
    assert.equal(readTestHookCodeMirrorView(), null);

    // WebGL context lost vs unmasked vs fallback renderer
    assert.deepEqual(extractWebGLContextHealth(null), {
      hasContext: false,
      isContextLost: false,
      renderer: "",
      drawingBuffer: [0, 0],
    });
    assert.deepEqual(
      extractWebGLContextHealth({
        RENDERER: 0x1f01,
        drawingBufferWidth: 800,
        drawingBufferHeight: 600,
        isContextLost: () => true,
        getExtension: () => {
          throw new Error("should not query extension when context lost");
        },
        getParameter: () => {
          throw new Error("should not query parameter when context lost");
        },
      }),
      {
        hasContext: true,
        isContextLost: true,
        renderer: "",
        drawingBuffer: [800, 600],
      },
    );
    assert.deepEqual(
      extractWebGLContextHealth({
        RENDERER: 0x1f01,
        drawingBufferWidth: 1920,
        drawingBufferHeight: 1080,
        isContextLost: () => false,
        getExtension: () => null,
        getParameter: (pname) => (pname === 0x1f01 ? "NVIDIA RTX" : null),
      }),
      {
        hasContext: true,
        isContextLost: false,
        renderer: "NVIDIA RTX",
        drawingBuffer: [1920, 1080],
      },
    );

    let pose = {
      position: [1, 1, 1],
      target: [0, 0, 0],
      up: [0, 0, 1],
      zoom: 1,
      projection: "perspective",
    };
    const rafCallbacks = [];
    const fakeRafWin = {
      requestAnimationFrame(cb) {
        rafCallbacks.push(cb);
        return rafCallbacks.length;
      },
    };
    let midFrameCalls = 0;
    const unsubViewport = registerTestHookViewport3D("viewport-main", {
      getCamera: () => pose,
      setCamera: async (next) => {
        pose = {
          position: [...next.position],
          target: [...next.target],
          up: next.up ? [...next.up] : pose.up,
          zoom: next.zoom ?? pose.zoom,
          projection: next.projection ?? pose.projection,
        };
        await waitForTwoAnimationFrames(fakeRafWin, () => {
          midFrameCalls += 1;
        });
      },
      getWebGLHealth: () => ({
        hasContext: true,
        isContextLost: false,
        renderer: "ANGLE (SwiftShader)",
        drawingBuffer: [1440, 900],
      }),
    });

    const fakeWin = { __FULLMAG_CONFIG__: { enableTestHooks: true } };
    const cleanupHooks = installFullmagTestHooksIfEnabled(fakeWin, {
      isDev: false,
      getSessionScope: () => null,
      getSceneRevision: () => null,
    });

    let resolved = false;
    const pending = fakeWin.__FULLMAG_TEST_HOOKS__
      .setViewport3DCamera({
        position: [10, 20, 30],
        target: [1, 2, 3],
        zoom: 1.5,
        projection: "orthographic",
      })
      .then(() => {
        resolved = true;
      });

    assert.equal(rafCallbacks.length, 1);
    assert.equal(resolved, false);
    assert.equal(midFrameCalls, 0);

    rafCallbacks.shift()(16.6);
    assert.equal(midFrameCalls, 1);
    assert.equal(rafCallbacks.length, 1);
    assert.equal(resolved, false);

    rafCallbacks.shift()(33.3);
    await pending;
    assert.equal(resolved, true);
    assert.deepEqual(readTestHookViewport3DCamera(), {
      position: [10, 20, 30],
      target: [1, 2, 3],
      up: [0, 0, 1],
      zoom: 1.5,
      projection: "orthographic",
    });

    cleanupHooks();
    unsubViewport();
    assert.equal(readTestHookViewport3DCamera(), null);
    assert.equal(readTestHookWebGLHealth(), null);
    await assert.rejects(
      () =>
        setTestHookViewport3DCamera({
          position: [0, 0, 1],
          target: [0, 0, 0],
        }),
      /not mounted/,
    );

    assert.equal(extractSceneRevisionFromResources(null, null), null);
    assert.equal(extractSceneRevisionFromResources({ revision: 9 }, { resources: { scene_revision: 8 } }), 9);
    assert.equal(extractSceneRevisionFromResources({ scene_revision: 4 }, { resources: { scene_revision: 6 } }), 6);
  });
});
