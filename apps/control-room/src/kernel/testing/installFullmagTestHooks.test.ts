import { afterEach, describe, expect, it } from "vitest";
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
  type Viewport3DCameraPoseInput,
  type Viewport3DCameraSnapshot,
} from "./installFullmagTestHooks";

describe("installFullmagTestHooksIfEnabled", () => {
  afterEach(() => {
    clearRegisteredTestHookProviders();
  });

  it("does not expose hooks in production when enableTestHooks is false", () => {
    const fakeWin = { __FULLMAG_CONFIG__: { enableTestHooks: false } } as unknown as Window;
    const cleanup = installFullmagTestHooksIfEnabled(fakeWin, {
      isDev: false,
      getSessionScope: () => ({ session_id: "s1", session_epoch: "1", request_scope_epoch: "api:1" }),
      getSceneRevision: () => 4,
      getViewport3DCamera: () => null,
      setViewport3DCamera: async () => {},
      getWebGLHealth: () => null,
      getCodeMirrorView: () => null,
    });
    expect((fakeWin as unknown as Record<string, unknown>).__FULLMAG_TEST_HOOKS__).toBeUndefined();
    cleanup();
  });

  it("does not expose hooks in production when __FULLMAG_CONFIG__ is absent", () => {
    const fakeWin = {} as unknown as Window;
    const cleanup = installFullmagTestHooksIfEnabled(fakeWin, {
      isDev: false,
      getSessionScope: () => null,
      getSceneRevision: () => null,
    });
    expect((fakeWin as unknown as Record<string, unknown>).__FULLMAG_TEST_HOOKS__).toBeUndefined();
    cleanup();
  });

  it("exposes hooks by default in development unless enableTestHooks is explicitly false", () => {
    const devWin = {} as unknown as Window;
    const cleanupDev = installFullmagTestHooksIfEnabled(devWin, {
      isDev: true,
      getSessionScope: () => null,
      getSceneRevision: () => 1,
    });
    expect((devWin as unknown as { __FULLMAG_TEST_HOOKS__?: { version: string } }).__FULLMAG_TEST_HOOKS__?.version).toBe("1.0.0");
    cleanupDev();
    expect((devWin as unknown as Record<string, unknown>).__FULLMAG_TEST_HOOKS__).toBeUndefined();

    const optedOutDevWin = { __FULLMAG_CONFIG__: { enableTestHooks: false } } as unknown as Window;
    const cleanupOptOut = installFullmagTestHooksIfEnabled(optedOutDevWin, {
      isDev: true,
      getSessionScope: () => null,
      getSceneRevision: () => 1,
    });
    expect((optedOutDevWin as unknown as Record<string, unknown>).__FULLMAG_TEST_HOOKS__).toBeUndefined();
    cleanupOptOut();
  });

  it("exposes read/camera/editor hooks when enableTestHooks is true and cleans up on unmount", () => {
    const fakeWin = { __FULLMAG_CONFIG__: { enableTestHooks: true } } as unknown as Window;
    const cleanup = installFullmagTestHooksIfEnabled(fakeWin, {
      isDev: false,
      getSessionScope: () => ({ session_id: "s1", session_epoch: "2", request_scope_epoch: "api:2" }),
      getSceneRevision: () => 7,
      getViewport3DCamera: () => ({ position: [0, 0, 1], target: [0, 0, 0], up: [0, 1, 0], zoom: 1, projection: "perspective" }),
      setViewport3DCamera: async () => {},
      getWebGLHealth: () => ({ hasContext: true, isContextLost: false, renderer: "ANGLE (SwiftShader)", drawingBuffer: [1440, 900] }),
      getCodeMirrorView: () => null,
    });
    const hooks = (fakeWin as unknown as { __FULLMAG_TEST_HOOKS__: NonNullable<Window["__FULLMAG_TEST_HOOKS__"]> }).__FULLMAG_TEST_HOOKS__;
    expect(hooks.version).toBe("1.0.0");
    expect(hooks.getSceneRevision()).toBe(7);
    expect(hooks.getSessionScope()?.session_epoch).toBe("2");
    expect(hooks.getViewport3DCamera()?.projection).toBe("perspective");
    expect(hooks.getWebGLHealth()?.renderer).toBe("ANGLE (SwiftShader)");
    cleanup();
    expect((fakeWin as unknown as Record<string, unknown>).__FULLMAG_TEST_HOOKS__).toBeUndefined();
  });

  it("registers and unregisters CodeMirror views and Viewport3D providers cleanly", async () => {
    const viewMain = { hasFocus: false, id: "cm-main" };
    const viewAux = { hasFocus: true, id: "cm-aux" };
    const unregisterMain = registerTestHookCodeMirrorView("viewport-main", viewMain, ["script-editor"]);
    const unregisterAux = registerTestHookCodeMirrorView("viewport-aux", viewAux);

    expect(readTestHookCodeMirrorView("viewport-main")).toBe(viewMain);
    expect(readTestHookCodeMirrorView("script-editor")).toBe(viewMain);
    expect(readTestHookCodeMirrorView("viewport-aux")).toBe(viewAux);
    expect(readTestHookCodeMirrorView()).toBe(viewAux);
    expect(readTestHookCodeMirrorView("missing-slot")).toBeNull();

    unregisterAux();
    expect(readTestHookCodeMirrorView()).toBe(viewMain);
    unregisterMain();
    expect(readTestHookCodeMirrorView()).toBeNull();

    let currentPose: Viewport3DCameraSnapshot = {
      position: [1, 2, 3],
      target: [0, 0, 0],
      up: [0, 0, 1],
      zoom: 1,
      projection: "perspective",
    };
    const rafQueue: Array<(ts: number) => void> = [];
    const fakeRafWin = {
      requestAnimationFrame: (cb: (ts: number) => void) => {
        rafQueue.push(cb);
        return rafQueue.length;
      },
    };

    const unregisterViewport = registerTestHookViewport3D("viewport-main", {
      getCamera: () => currentPose,
      setCamera: async (pose: Viewport3DCameraPoseInput) => {
        currentPose = {
          position: [pose.position[0], pose.position[1], pose.position[2]],
          target: [pose.target[0], pose.target[1], pose.target[2]],
          up: pose.up ? [pose.up[0], pose.up[1], pose.up[2]] : currentPose.up,
          zoom: pose.zoom ?? currentPose.zoom,
          projection: pose.projection ?? currentPose.projection,
        };
        await waitForTwoAnimationFrames(fakeRafWin);
      },
      getWebGLHealth: () =>
        extractWebGLContextHealth({
          RENDERER: 0x1f01,
          drawingBufferWidth: 1440,
          drawingBufferHeight: 900,
          isContextLost: () => false,
          getExtension: (name: string) =>
            name === "WEBGL_debug_renderer_info" ? { UNMASKED_RENDERER_WEBGL: 0x9246 } : null,
          getParameter: (pname: number) =>
            pname === 0x9246 ? "ANGLE (Google, SwiftShader)" : "WebKit WebGL",
        }),
    });

    expect(readTestHookViewport3DCamera()?.position).toEqual([1, 2, 3]);
    expect(readTestHookWebGLHealth()).toEqual({
      hasContext: true,
      isContextLost: false,
      renderer: "ANGLE (Google, SwiftShader)",
      drawingBuffer: [1440, 900],
    });

    let settled = false;
    const setPromise = setTestHookViewport3DCamera({
      position: [4, 5, 6],
      target: [0, 1, 0],
      zoom: 2,
      projection: "orthographic",
    }).then(() => {
      settled = true;
    });

    expect(rafQueue.length).toBe(1);
    expect(settled).toBe(false);
    rafQueue.shift()?.(16);
    expect(rafQueue.length).toBe(1);
    expect(settled).toBe(false);
    rafQueue.shift()?.(32);
    await setPromise;
    expect(settled).toBe(true);
    expect(readTestHookViewport3DCamera()).toEqual({
      position: [4, 5, 6],
      target: [0, 1, 0],
      up: [0, 0, 1],
      zoom: 2,
      projection: "orthographic",
    });

    unregisterViewport();
    expect(readTestHookViewport3DCamera()).toBeNull();
    expect(readTestHookWebGLHealth()).toBeNull();
    await expect(
      setTestHookViewport3DCamera({
        position: [0, 0, 1],
        target: [0, 0, 0],
      }),
    ).rejects.toThrow(/not mounted/);

    expect(extractSceneRevisionFromResources(null, null)).toBeNull();
    expect(extractSceneRevisionFromResources({ revision: 9 }, { resources: { scene_revision: 8 } })).toBe(9);
    expect(extractSceneRevisionFromResources({ scene_revision: 4 }, { resources: { scene_revision: 6 } })).toBe(6);
  });
});
