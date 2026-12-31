import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { PerspectiveCamera, Vector3 } from "three";
import { clearOrientationCameraMomentum } from "../orientation/orientationCameraGesture";
import { snapCameraToDirection, type Direction3 } from "../orientation/cameraOrientation";

import { describe, expect, it, vi } from "vitest";
import { scheduleViewport3DCameraRestCommit } from "./viewport3DCameraRestCommit";

import { commitOrbitCameraEnd, installScaleAwareOrbitChange, normalizeViewport3DOrbitDebugAngles, resolveViewport3DOrbitDebugControlDeltas, resolveViewport3DOrbitDebugStep, resolveViewport3DCameraFit, viewport3DCameraFitChange, resolveViewport3DAutoFitOrbitTarget, resolveViewport3DCameraInteractionOptions, shouldApplyViewport3DOrbitDebugAngles, shouldApplyViewport3DCameraState, shouldAutoFitViewport3DBoundsChange, shouldPreserveViewport3DAutoFitAgainstDefaultCamera, shouldSyncCameraControlsPose, VIEWPORT_3D_ORBIT_DEBUG_LIMITS } from "./CameraControls.model";
import {
  DEFAULT_VIEWPORT_3D_CAMERA_STATE,
  viewport3dStore,
} from "../viewport3dStore";

describe("CameraControls", () => {
  it("commits an unsettled pose before the camera registry's own pagehide flush", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );

    // Without capture the registry would flush first and miss this pose.
    expect(source).toContain(
      'window.addEventListener("pagehide", commitBeforeLeaving, { capture: true })',
    );
  });

  it("uses Drei OrbitControls for stable fixed-up orbit rotation", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain(
      'import { OrbitControls as DreiOrbitControls } from "@react-three/drei"',
    );
    expect(source).toContain("<DreiOrbitControls");
    expect(source).not.toContain("<DreiCameraControls");
    expect(source).not.toContain("<DreiArcballControls");
    expect(source).not.toContain('addEventListener("pointermove"');
    expect(source).not.toContain("lockPointer");
    expect(source).not.toContain("unlockPointer");
    expect(source).not.toContain("useNativeCameraGestures");
  });

  it("configures orbit controls with unrestricted yaw and damped native interaction", () => {
    const options = resolveViewport3DCameraInteractionOptions();
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );
    const orbitControlsStart = source.indexOf("<DreiOrbitControls");
    const orbitControlsBlock = source.slice(
      orbitControlsStart,
      source.indexOf("/>", orbitControlsStart),
    );

    expect(options.dampingFactor).toBeGreaterThan(0);
    expect(options.enableDamping).toBe(true);
    expect(options.enablePan).toBe(true);
    expect(options.enableRotate).toBe(true);
    expect(options.enableZoom).toBe(true);
    expect(options.panSpeed).toBeGreaterThan(options.rotateSpeed);
    expect(options.rotateSpeed).toBeGreaterThan(0);
    expect(options.zoomSpeed).toBeGreaterThan(0);
    expect(orbitControlsBlock).toContain("panSpeed={options.panSpeed}");
  });

  it("delegates wheel zoom and damping to the single Drei OrbitControls owner", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );
    const orbitControlsStart = source.indexOf("<DreiOrbitControls");
    const orbitControlsBlock = source.slice(
      orbitControlsStart,
      source.indexOf("/>", orbitControlsStart),
    );

    expect(source).not.toContain("useSmoothViewport3DWheelZoom");
    expect(orbitControlsBlock).toContain("enableZoom={options.enableZoom}");
    expect(orbitControlsBlock).toContain("enableDamping={options.enableDamping}");
  });

  it("takes over the wheel only for fly steps and leaves every other zoom to OrbitControls", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );
    const listener = source.slice(
      source.indexOf("const onWheel = (event: WheelEvent) => {"),
      source.indexOf('element.addEventListener("wheel", onWheel'),
    );

    // One capture-phase listener; it stops the event only after
    // resolveViewport3DFlyStep returned a step (free camera, or orbit right
    // at its target), and reuses the controls' own gesture callbacks.
    expect(source.match(/addEventListener\("wheel"/g)).toHaveLength(1);
    expect(source).toContain('element.addEventListener("wheel", onWheel, { capture: true, passive: false });');
    expect(listener.indexOf("if (!step) return;")).toBeGreaterThan(-1);
    expect(listener.indexOf("if (!step) return;")).toBeLessThan(listener.indexOf("event.stopImmediatePropagation();"));
    expect(listener).toContain("handleTransitionStart();");
    expect(listener).toContain("handleEnd();");
  });

  it("registers the camera controls diagnostic global only outside production", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );
    const diagnosticStart = source.indexOf(
      'if (process.env.NODE_ENV === "production")',
    );
    const diagnosticBlock = source.slice(
      diagnosticStart,
      source.indexOf("useEffect(() => {", diagnosticStart + 1),
    );

    expect(diagnosticBlock).toContain(
      'if (process.env.NODE_ENV === "production")',
    );
    expect(diagnosticBlock).toContain(
      "window.__FULLMAG_READ_VIEWPORT_3D_CAMERA_CONTROLS__ = readDiagnostics;",
    );
  });

  it("keeps temporary orbit debug isolated from direct orbit pointer rotation", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );

    expect(source).toContain("useFrame((_, deltaSeconds) => {");
    expect(source).toContain("applyViewport3DOrbitDebugCameraAngles");
    expect(source).toContain('tracker.recordDirtyFrame("camera-orbit-debug")');
    expect(source).toContain("orbitDebugCommitRevision");
  });

  it("normalizes temporary orbit debug angles to the requested control range", () => {
    expect(
      normalizeViewport3DOrbitDebugAngles({
        azimuth: -1,
        polar: Math.PI,
      }),
    ).toEqual({
      azimuth: VIEWPORT_3D_ORBIT_DEBUG_LIMITS.azimuthMin,
      polar: Math.PI,
    });

    expect(normalizeViewport3DOrbitDebugAngles(null)).toEqual({
      azimuth: 0,
      polar: Math.PI / 2,
    });
  });

  it("ignores sub-epsilon temporary orbit debug updates", () => {
    expect(
      shouldApplyViewport3DOrbitDebugAngles(
        { azimuth: 0, polar: Math.PI / 2 },
        { azimuth: Math.PI * 2 - 5e-7, polar: Math.PI / 2 },
      ),
    ).toBe(false);
    expect(
      shouldApplyViewport3DOrbitDebugAngles(
        { azimuth: 0, polar: Math.PI / 2 },
        { azimuth: 2e-6, polar: Math.PI / 2 },
      ),
    ).toBe(true);
  });

  it("smoothly steps temporary orbit debug angles toward the target", () => {
    const next = resolveViewport3DOrbitDebugStep({
      currentAngles: { azimuth: 0, polar: 0 },
      deltaSeconds: 1 / 60,
      targetAngles: { azimuth: Math.PI, polar: Math.PI / 2 },
    });

    expect(next.azimuth).toBeGreaterThan(0);
    expect(next.azimuth).toBeLessThan(Math.PI);
    expect(next.polar).toBeGreaterThan(0);
    expect(next.polar).toBeLessThan(Math.PI / 2);
  });

  it("maps absolute temporary orbit debug targets to camera deltas", () => {
    const deltas = resolveViewport3DOrbitDebugControlDeltas({
      currentAngles: { azimuth: 0.5, polar: 1.2 },
      targetAngles: { azimuth: 1.1, polar: 0.7 },
    });

    expect(deltas.azimuth).toBeCloseTo(0.6);
    expect(deltas.polar).toBeCloseTo(-0.5);
  });

  it("keeps a full-turn azimuth target equivalent to zero without snapping the panel value", () => {
    expect(
      shouldApplyViewport3DOrbitDebugAngles(
        { azimuth: 0, polar: Math.PI / 2 },
        { azimuth: Math.PI * 2, polar: Math.PI / 2 },
      ),
    ).toBe(false);
    expect(
      resolveViewport3DOrbitDebugControlDeltas({
        currentAngles: { azimuth: 0, polar: Math.PI / 2 },
        targetAngles: { azimuth: Math.PI * 2, polar: Math.PI / 2 },
      }).azimuth,
    ).toBeCloseTo(0);
  });

  it("keeps temporary orbit debug changes local until the commit revision is requested", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );
    const requestBlock = source.slice(
      source.indexOf('tracker.recordDirtyFrame("camera-orbit-debug-request")') - 480,
      source.indexOf('tracker.recordDirtyFrame("camera-orbit-debug-request")') + 120,
    );
    const frameBlock = source.slice(
      source.indexOf("useFrame((_, deltaSeconds) => {"),
      source.indexOf("const recordOrbitControlFrame = useCallback"),
    );

    expect(requestBlock).not.toContain("commitOrbitCameraEnd");
    expect(frameBlock).toContain("pendingOrbitDebugCommitRevisionRef");
    expect(frameBlock).toContain("commitOrbitCameraEnd({");
  });

  it("does not re-render the debug panel on every camera-controls update event", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );
    const changeBlock = source.slice(
      source.indexOf("const recordOrbitControlFrame = useCallback"),
      source.indexOf("const handleTransitionStart = useCallback"),
    );

    expect(changeBlock).toContain('tracker.recordDirtyFrame("camera-control")');
    expect(changeBlock).not.toContain("onOrbitDebugAnglesChange");
  });

  it("treats orbit transitions as active gestures and commits them after updates settle", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );
    const transitionBlock = source.slice(
      source.indexOf("const handleTransitionStart = useCallback"),
      source.indexOf("const handleEnd = useCallback"),
    );
    const updateBlock = source.slice(
      source.indexOf("const recordOrbitControlFrame = useCallback"),
      source.indexOf("const handleTransitionStart = useCallback"),
    );
    const endBlock = source.slice(
      source.indexOf("const handleEnd = useCallback"),
      source.indexOf("return {", source.indexOf("const handleEnd = useCallback")),
    );
    const controlsStart = source.indexOf("<DreiOrbitControls");
    const controlsBlock = source.slice(
      controlsStart,
      source.indexOf("/>", controlsStart),
    );

    expect(source).toContain("VIEWPORT_3D_CAMERA_CONTROLS_COMMIT_DELAY_MS");
    expect(updateBlock).toContain("cameraGestureEndedRef.current");
    expect(updateBlock).toContain(
      "scheduleCameraControlsPoseCommit(epoch, { restart: true });",
    );
    expect(updateBlock).not.toContain("scheduleCameraControlsPoseCommit();");
    expect(updateBlock).not.toContain("clearCameraControlsPoseCommit();");
    expect(transitionBlock).toContain(
      'beginViewport3DCameraGesture(cameraGestureRef, "orbit")',
    );
    expect(transitionBlock).toContain("onCameraInteractionStart?.(epoch);");
    expect(transitionBlock).toContain("clearCameraControlsPoseCommit();");
    expect(endBlock).toContain(
      "scheduleCameraControlsPoseCommit(epoch, { restart: true });",
    );
    expect(endBlock).not.toContain("beginViewport3DCameraGesture");
    expect(controlsBlock).toContain("onStart={handleTransitionStart}");
    expect(controlsBlock).toContain("onEnd={handleEnd}");
  });

  it("keeps a sustained pointer drag active across debounce commits", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );
    const commitStart = source.indexOf("const commitCameraControlsPose");
    const scheduleStart = source.indexOf(
      "const scheduleCameraControlsPoseCommit",
      commitStart,
    );
    const commitBlock = source.slice(commitStart, scheduleStart);
    const transitionStart = source.indexOf("const handleTransitionStart = useCallback");
    const endStart = source.indexOf("const handleEnd = useCallback", transitionStart);
    const transitionBlock = source.slice(transitionStart, endStart);
    const endBlock = source.slice(endStart, source.indexOf("return {", endStart));

    expect(commitBlock).toContain("cameraGestureEndedRef.current");
    expect(commitBlock).toContain("if (cameraGestureEndedRef.current)");
    expect(commitBlock).toContain("settleViewport3DCameraGesture");
    expect(commitBlock).toContain("onCameraInteractionEnd?.(epoch);");
    expect(transitionBlock).toContain("cameraGestureEndedRef.current = false;");
    expect(endBlock).toContain("cameraGestureEndedRef.current = true;");
  });

  it("does not duplicate Drei OrbitControls invalidation on every change event", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );
    const changeBlock = source.slice(
      source.indexOf("const recordOrbitControlFrame = useCallback"),
      source.indexOf("const handleTransitionStart = useCallback"),
    );

    expect(changeBlock).toContain('tracker.recordDirtyFrame("camera-control")');
    expect(changeBlock).not.toContain("invalidate();");
  });

  it("leaves native orbit ownership to actual HUD hit handlers", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );

    expect(source).not.toContain("isViewport3DImmediatePointerDownRegion");
    expect(source).not.toContain("handlePointerDownCapture");
    expect(source).not.toContain("previousHudControlsEnabledRef");
    expect(source).not.toContain("controls.enabled = false");
  });

  it("does not regress Canvas DPR during orbit interactions", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );
    const orbitControlsStart = source.indexOf("<DreiOrbitControls");
    const orbitControlsBlock = source.slice(
      orbitControlsStart,
      source.indexOf("/>", orbitControlsStart),
    );

    expect(orbitControlsBlock).not.toContain("regress");
    expect(orbitControlsBlock).toContain("enableRotate={options.enableRotate}");
    expect(orbitControlsBlock).toContain("onStart={handleTransitionStart}");
    expect(orbitControlsBlock).toContain("onEnd={handleEnd}");
  });

  it("does not clamp orbit yaw or zoom distance so users can inspect freely", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );
    const orbitControlsStart = source.indexOf("<DreiOrbitControls");
    const orbitControlsBlock = source.slice(
      orbitControlsStart,
      source.indexOf("/>", orbitControlsStart),
    );

    expect(orbitControlsBlock).not.toContain("minAzimuthAngle");
    expect(orbitControlsBlock).not.toContain("maxAzimuthAngle");
    expect(orbitControlsBlock).not.toContain("minPolarAngle");
    expect(orbitControlsBlock).not.toContain("maxPolarAngle");
    expect(orbitControlsBlock).not.toContain("minDistance");
    expect(orbitControlsBlock).not.toContain("maxDistance");
  });

  it("does not feed a stale declarative pose back into orbit controls during gestures", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );
    const targetSyncStart = source.indexOf(
      "if (viewport3DCameraGestureActive(cameraGestureRef)) return;",
      source.indexOf("function useOrbitCameraControlsModel"),
    );
    const targetSyncBlock = source.slice(
      targetSyncStart,
      source.indexOf('tracker.recordDirtyFrame("camera-control-target")',
        source.indexOf("shouldSyncCameraControlsPose({", targetSyncStart)) + 90,
    );
    const orbitControlsStart = source.indexOf("<DreiOrbitControls");
    const orbitControlsBlock = source.slice(
      orbitControlsStart,
      source.indexOf("/>", orbitControlsStart),
    );

    expect(targetSyncBlock).toContain(
      "if (viewport3DCameraGestureActive(cameraGestureRef)) return;",
    );
    expect(targetSyncBlock).toContain(
      "shouldPreserveViewport3DAutoFitAgainstDefaultCamera",
    );
    expect(targetSyncBlock).toContain(
      "const fittedCamera = bounds\n      ? resolveViewport3DCameraFit(bounds, {",
    );
    expect(orbitControlsBlock).not.toContain("target={cameraState.target}");
    expect(targetSyncBlock).toContain(".target.set(");
  });

  it("connects OrbitControls directly to the viewport canvas element", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );
    const hookStart = source.indexOf("function useOrbitCameraControlsModel");
    const hookReturn = source.indexOf("return {", hookStart);
    const hookReturnBlock = source.slice(
      hookReturn,
      source.indexOf("};", hookReturn),
    );
    const orbitControlsStart = source.indexOf("<DreiOrbitControls");
    const orbitControlsBlock = source.slice(
      orbitControlsStart,
      source.indexOf("/>", orbitControlsStart),
    );

    expect(hookReturnBlock).toContain("domElement: gl.domElement");
    expect(orbitControlsBlock).toContain("domElement={domElement}");
  });

  it("skips orbit pose updates for reference-only camera changes", () => {
    expect(
      shouldSyncCameraControlsPose({
        currentPosition: [1, 1, 1],
        currentTarget: [0, 0, 0],
        nextCameraState: {
          position: [1 + 5e-13, 1, 1],
          target: [5e-13, 0, 0],
          up: [0, 0, 1],
        },
      }),
    ).toBe(false);
    expect(
      shouldSyncCameraControlsPose({
        currentPosition: [1, 1, 1],
        currentTarget: [0, 0, 0],
        nextCameraState: {
          position: [1 + 2e-12, 1, 1],
          target: [0, 0, 0],
          up: [0, 0, 1],
        },
      }),
    ).toBe(true);
  });

  it("does not passively apply resource camera state while orbit controls are active", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );
    const cameraResourceBlock = source.slice(
      source.indexOf('tracker.recordDirtyFrame("camera-resource")') - 1200,
      source.indexOf('tracker.recordDirtyFrame("camera-resource")') + 80,
    );

    expect(cameraResourceBlock).toContain(
      "if (viewport3DCameraGestureActive(cameraGestureRef)) return;",
    );
  });

  it("keeps CameraController from echoing resource cameras back into the module store", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );
    const cameraResourceBlock = source.slice(
      source.indexOf('tracker.recordDirtyFrame("camera-resource")') - 320,
      source.indexOf('tracker.recordDirtyFrame("camera-resource")') + 80,
    );

    expect(cameraResourceBlock).not.toContain("viewport3dStore.setCamera(cameraState)");
  });

  it("frames an off-centre object inside a large airbox and retains scene depth", () => {
    const scene = {
      center: [0, 0, 0] as [number, number, number],
      radius: 40e-6,
      size: [40e-6, 40e-6, 56e-6] as [number, number, number],
    };
    const selectionBounds = {
      center: [2e-6, -3e-6, 1e-6] as [number, number, number],
      radius: 2e-6,
      size: [3e-6, 2e-6, 1e-6] as [number, number, number],
    };
    const options = { aspect: 0.5, selectionBounds };
    const fit = resolveViewport3DCameraFit(scene, options);
    const objectOnly = resolveViewport3DCameraFit(selectionBounds, { aspect: 0.5 });
    expect(fit.target).toEqual(selectionBounds.center);
    expect(fit.position).toEqual(objectOnly.position);
    expect(fit.far).toBeGreaterThan(objectOnly.far);
    expect(fit).toMatchObject({ orthographicScale: 12.8e-6 });

    const globalFit = resolveViewport3DCameraFit(scene, { aspect: 0.5 });
    for (const invalid of [null, { ...selectionBounds, radius: 0 },
      { ...selectionBounds, radius: Number.NaN }]) {
      const fallback = { aspect: 0.5, selectionBounds: invalid };
      expect(resolveViewport3DCameraFit(scene, fallback)).toEqual(globalFit);
    }
  });

  it("clears the previous orthographic selection scale on a perspective scene fit", () => {
    const scene = resolveViewport3DCameraFit(null);
    const selection = resolveViewport3DCameraFit(null, {
      selectionBounds: { center: [0, 0, 0], radius: 5e-8, size: [8e-8, 2e-8, 1e-8] },
    });
    const framed = { projection: "orthographic", ...viewport3DCameraFitChange(selection, true) };
    expect(framed.orthographicScale).toBeGreaterThan(0);
    const perspective = { ...framed, projection: "perspective" };
    const restored = { ...perspective, ...viewport3DCameraFitChange(scene, true) };
    expect(restored.projection).toBe("perspective");
    expect(restored.orthographicScale).toBeNull();
    expect(viewport3DCameraFitChange(scene, false)).not.toHaveProperty("orthographicScale");
  });

  it("fits nanoscale micromagnetic bounds without meter-scale clipping", () => {
    const fit = resolveViewport3DCameraFit({
      center: [1e-7, 0, 0],
      radius: 5e-8,
      size: [1e-7, 6e-8, 5e-9],
    });

    expect(fit.target).toEqual([1e-7, 0, 0]);
    expect(fit.position[0]).toBeCloseTo(2.4e-7);
    expect(fit.near).toBeLessThan(1e-8);
    const distance = Math.hypot(...fit.position.map((value, index) => value - fit.target[index]));
    expect(fit.far).toBeGreaterThan(distance + 5e-8);
    expect(fit.far).toBeLessThan(1e-6);
  });

  it("fits narrower viewports and changed FOV without using a fixed camera distance", () => {
    const bounds = {
      center: [1e-7, 0, 0] as [number, number, number],
      radius: 5e-8,
      size: [1e-7, 6e-8, 5e-9] as [number, number, number],
    };
    const defaultFit = resolveViewport3DCameraFit(bounds, {
      aspect: 1,
      fovDegrees: 42,
    });
    const narrowFit = resolveViewport3DCameraFit(bounds, {
      aspect: 0.5,
      fovDegrees: 42,
    });
    const narrowFovFit = resolveViewport3DCameraFit(bounds, {
      aspect: 1,
      fovDegrees: 35,
    });
    const wideFovFit = resolveViewport3DCameraFit(bounds, {
      aspect: 1,
      fovDegrees: 70,
    });
    const fitDistance = (fit: typeof defaultFit) =>
      Math.hypot(
        fit.position[0] - fit.target[0],
        fit.position[1] - fit.target[1],
        fit.position[2] - fit.target[2],
      );

    expect(fitDistance(narrowFit)).toBeGreaterThan(fitDistance(defaultFit));
    expect(fitDistance(narrowFovFit)).toBeGreaterThan(fitDistance(wideFovFit));
  });

  it("adopts the off-center target only for an untouched source camera at its applied fit", () => {
    const fit = resolveViewport3DCameraFit({
      center: [2e-8, -1e-8, 7.5e-9],
      radius: 2.5e-8,
      size: [4e-8, 3e-8, 1e-8],
    }, { aspect: 0.6, fovDegrees: 35 });
    expect(resolveViewport3DAutoFitOrbitTarget({
      cameraState: DEFAULT_VIEWPORT_3D_CAMERA_STATE,
      currentPosition: fit.position,
      fit,
    })).toEqual([2e-8, -1e-8, 7.5e-9]);
    expect(resolveViewport3DAutoFitOrbitTarget({
      cameraState: DEFAULT_VIEWPORT_3D_CAMERA_STATE,
      currentPosition: [fit.position[0] + 1e-8, fit.position[1], fit.position[2]],
      fit,
    })).toBeNull();
    expect(resolveViewport3DAutoFitOrbitTarget({
      cameraState: { ...DEFAULT_VIEWPORT_3D_CAMERA_STATE, target: [1e-8, 0, 0] },
      currentPosition: fit.position,
      fit,
    })).toBeNull();
  });

  it("uses micrometer-scale defaults before resources arrive", () => {
    const fit = resolveViewport3DCameraFit(null);

    expect(fit.position[0]).toBeCloseTo(2.8e-6);
    expect(fit.target).toEqual([0, 0, 0]);
    expect(fit.near).toBeLessThan(1e-7);
  });

  it("auto-fits changed bounds only while the camera is still auto-managed", () => {
    const lastAutoFitCameraState = {
      position: [1, 2, 3] as [number, number, number],
      target: [0, 0, 0] as [number, number, number],
      up: [0, 0, 1] as [number, number, number],
    };

    expect(
      shouldAutoFitViewport3DBoundsChange({
        currentCameraState: lastAutoFitCameraState,
        lastAutoFitCameraState,
        nextBoundsSignature: "next",
        previousBoundsSignature: "previous",
      }),
    ).toBe(true);

    expect(
      shouldAutoFitViewport3DBoundsChange({
        currentCameraState: {
          position: [4, 5, 6],
          target: [0, 0, 0],
          up: [0, 0, 1],
        },
        lastAutoFitCameraState,
        nextBoundsSignature: "next",
        previousBoundsSignature: "previous",
      }),
    ).toBe(false);
  });

  it("does not auto-fit or write the store while a camera gesture is active", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );
    const boundsLogic = source.indexOf("const nextBoundsSignature");
    const fitEffectStart = source.lastIndexOf("useEffect(() => {", boundsLogic);
    const fitEffectEnd = source.indexOf("useEffect(() => {", boundsLogic);
    const fitEffect = source.slice(fitEffectStart, fitEffectEnd);

    expect(fitEffect).toContain(
      "if (viewport3DCameraGestureActive(cameraGestureRef)) {",
    );
    expect(fitEffect).toContain("if (!fitRequested && !resetRequested) return;");
    expect(fitEffect).not.toContain("viewport3dStore.setCamera(nextCamera)");
  });

  it("lets explicit Fit or Reset cancel an active gesture while bounds updates cannot", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );
    const boundsLogic = source.indexOf("const nextBoundsSignature");
    const fitEffectStart = source.lastIndexOf("useEffect(() => {", boundsLogic);
    const fitEffectEnd = source.indexOf("useEffect(() => {", boundsLogic);
    const fitEffect = source.slice(fitEffectStart, fitEffectEnd);

    expect(fitEffect).toContain("const fitRequested =");
    expect(fitEffect).toContain("const resetRequested =");
    expect(fitEffect).toContain("if (!fitRequested && !resetRequested) return;");
    expect(fitEffect).toContain("cancelViewport3DCameraGesture(");
  });

  it("does not let a late default resource camera overwrite an FDM auto-fit", () => {
    const bounds = {
      center: [0, 0, 0] as [number, number, number],
      radius: 2.5e-7,
      size: [5e-7, 5e-7, 5e-7] as [number, number, number],
    };
    const fit = resolveViewport3DCameraFit(bounds);
    const fittedCameraState = {
      position: fit.position,
      target: fit.target,
      up: [0, 0, 1] as [number, number, number],
    };

    expect(
      shouldPreserveViewport3DAutoFitAgainstDefaultCamera({
        appliedCameraState: fittedCameraState,
        autoFittedBoundsSignature: "fdm-grid",
        cameraState: DEFAULT_VIEWPORT_3D_CAMERA_STATE,
        lastAutoFitCameraState: fittedCameraState,
      }),
    ).toBe(true);
  });

  it("still accepts an explicit default camera after the user leaves auto-fit", () => {
    const fittedCameraState = {
      position: [7e-7, 4e-7, 7e-7] as [number, number, number],
      target: [0, 0, 0] as [number, number, number],
      up: [0, 0, 1] as [number, number, number],
    };

    expect(
      shouldPreserveViewport3DAutoFitAgainstDefaultCamera({
        appliedCameraState: {
          position: [1.2e-6, 4e-7, 9e-7],
          target: [0, 0, 0],
          up: [0, 0, 1],
        },
        autoFittedBoundsSignature: "fdm-grid",
        cameraState: DEFAULT_VIEWPORT_3D_CAMERA_STATE,
        lastAutoFitCameraState: fittedCameraState,
      }),
    ).toBe(false);
  });

  it("treats sub-visual camera jitter as the same auto-fit camera", () => {
    const lastAutoFitCameraState = {
      position: [1, 2, 3] as [number, number, number],
      target: [0, 0, 0] as [number, number, number],
      up: [0, 0, 1] as [number, number, number],
    };

    expect(
      shouldAutoFitViewport3DBoundsChange({
        currentCameraState: {
          position: [1 + 2e-8, 2, 3],
          target: [0, 0, 0],
          up: [0, 0, 1],
        },
        lastAutoFitCameraState,
        nextBoundsSignature: "next",
        previousBoundsSignature: "previous",
      }),
    ).toBe(true);
  });

  it("reapplies the same camera state when projection swaps the Three camera", () => {
    const cameraState = {
      position: [1, 2, 3] as [number, number, number],
      target: [0, 0, 0] as [number, number, number],
      up: [0, 0, 1] as [number, number, number],
    };

    expect(
      shouldApplyViewport3DCameraState({
        appliedCamera: "perspective-camera",
        appliedCameraState: cameraState,
        currentCamera: "orthographic-camera",
        nextCameraState: cameraState,
      }),
    ).toBe(true);
  });

  it("writes orbit camera commits into the module store", () => {
    viewport3dStore.resetForTest();
    const onCameraChange = vi.fn();

    commitOrbitCameraEnd({
      cameraPosition: [3, 2, 1],
      controlTarget: [0.5, 0.25, 0],
      onCameraChange,
    });

    expect(viewport3dStore.getSnapshot().camera).toEqual(
      {
        position: [3, 2, 1],
        target: [0.5, 0.25, 0],
        up: [0, 0, 1],
      },
    );
    expect(viewport3dStore.getSnapshot().camera).not.toEqual(
      DEFAULT_VIEWPORT_3D_CAMERA_STATE,
    );
    expect(onCameraChange).toHaveBeenCalledWith({
      position: [3, 2, 1],
      target: [0.5, 0.25, 0],
      up: [0, 0, 1],
    });
  });

  it("does not persist rolled camera up vectors from pointer controls", () => {
    viewport3dStore.resetForTest();
    const onCameraChange = vi.fn();

    commitOrbitCameraEnd({
      cameraPosition: [3, 2, 1],
      controlTarget: [0.5, 0.25, 0],
      onCameraChange,
    });

    expect(viewport3dStore.getSnapshot().camera.up).toEqual([0, 0, 1]);
    expect(onCameraChange).toHaveBeenCalledWith(
      expect.objectContaining({
        up: [0, 0, 1],
      }),
    );
  });

  it("does not accept camera up from orbit-control commit call sites", () => {
    const source = readFileSync(
      new URL("./CameraControls.tsx", import.meta.url),
      "utf8",
    );
    const commitFunctionBlock = source.slice(
      source.indexOf("export function commitOrbitCameraEnd"),
      source.indexOf("export function applyViewport3DWorldUp"),
    );
    const orbitDebugFrameStart = source.indexOf("useFrame((_, deltaSeconds) => {");
    const orbitDebugCommitBlock = source.slice(
      source.indexOf("commitOrbitCameraEnd({", orbitDebugFrameStart),
      source.indexOf("endViewport3DCameraGesture(cameraGestureRef);"),
    );
    const pointerCommitStart = source.indexOf("const commitCameraControlsPose");
    const pointerCommitBlock = source.slice(
      source.indexOf("commitOrbitCameraEnd({", pointerCommitStart),
      source.indexOf("const currentAngles = readViewport3DOrbitDebugAngles"),
    );

    expect(commitFunctionBlock).not.toContain("cameraUp");
    expect(orbitDebugCommitBlock).not.toContain("cameraUp");
    expect(pointerCommitBlock).not.toContain("cameraUp");
  });
});

// Resolve the exact transitive implementation used by Drei rather than the
// newer Three addon, whose dolly event semantics differ.
const requireDrei = createRequire(createRequire(import.meta.url).resolve("@react-three/drei"));
const { OrbitControls: NativeOrbitControls } = requireDrei("three-stdlib") as {
  OrbitControls: new (camera: PerspectiveCamera) => Parameters<typeof installScaleAwareOrbitChange>[0] & {
    dollyOut: (scale: number) => void;
    dispose: () => void;
  };
};

describe("SI-scale OrbitControls notifications", () => {
  it("reports nanometre dolly and pan, preserves native events, and restores update on cleanup", () => {
    const camera = new PerspectiveCamera();
    camera.position.set(0, 0, 100e-9);
    const controls = new NativeOrbitControls(camera);
    const change = vi.fn();
    controls.addEventListener("change", change);
    const radius = camera.position.length();
    controls.dollyOut(0.9);
    expect(camera.position.length()).toBeGreaterThan(radius);
    expect(change).not.toHaveBeenCalled(); // Reproduces the native SI-scale bug.

    const originalUpdate = controls.update;
    let active = true;
    const observeMotion = vi.fn();
    const cleanup = installScaleAwareOrbitChange(controls, 100e-9, () => active, observeMotion);
    controls.dollyOut(0.9);
    expect(change).toHaveBeenCalledTimes(1);
    camera.position.x += 10e-9;
    controls.target.x += 10e-9;
    controls.update();
    expect(change).toHaveBeenCalledTimes(2);
    for (let index = 0; index < 20; index++) controls.update();
    expect(change).toHaveBeenCalledTimes(2); // Idle never starts a render loop.
    expect(observeMotion).toHaveBeenLastCalledWith(false);

    camera.position.set(100e-9, 0, 0);
    controls.update(); // Angular native change must not be duplicated.
    expect(change).toHaveBeenCalledTimes(3);
    active = false;
    controls.dollyOut(0.9);
    expect(change).toHaveBeenCalledTimes(3);
    cleanup();
    expect(controls.update).toBe(originalUpdate);
    controls.dispose();
  });
});

describe("slow-frame orbit rest", () => {
  it("retains the gesture through gaps longer than the commit delay and publishes the settled pose", () => {
    const camera = new PerspectiveCamera();
    camera.up.set(0, 0, 1);
    camera.position.set(100e-9, 200e-9, 300e-9);
    const controls = new NativeOrbitControls(camera);
    controls.enableDamping = true;
    controls.dampingFactor = 0.08;
    let active = true, moving = false;
    let committed = camera.position.clone();
    const commit = vi.fn(() => { active = false; committed = camera.position.clone(); });
    const cleanup = installScaleAwareOrbitChange(controls, 100e-9, () => active, (value) => { moving = value; });
    let cancel: (() => void) | undefined;
    vi.useFakeTimers();
    try {
      controls.setAzimuthalAngle(controls.getAzimuthalAngle() + 0.8);
      expect(moving).toBe(true);
      cancel = scheduleViewport3DCameraRestCommit({ delayMs: 180, isCurrent: () => active,
        isMoving: () => moving, requestFrame: vi.fn(), commit });
      vi.advanceTimersByTime(250); // The next frame has not arrived yet.
      expect(commit).not.toHaveBeenCalled();
      for (let frame = 0; frame < 360 && active; frame += 1) {
        controls.update();
        vi.advanceTimersByTime(250);
      }
      expect(commit).toHaveBeenCalledOnce();
      for (let frame = 0; frame < 120; frame += 1) controls.update();
      expect(camera.position.distanceTo(committed)).toBeLessThan(100e-9 * 1e-6);
    } finally {
      cancel?.();
      cleanup();
      controls.dispose();
      vi.useRealTimers();
    }
  });
});

describe("elapsed-time damping after release", () => {
  it("matches 60 Hz decay on slow frames without accelerating a fresh drag after idle", () => {
    let now = 0;
    const clock = vi.spyOn(performance, "now").mockImplementation(() => now);
    const run = (interval: number, frames: number) => {
      const camera = new PerspectiveCamera();
      camera.position.set(100e-9, 200e-9, 300e-9);
      const controls = new NativeOrbitControls(camera);
      controls.enableDamping = true;
      controls.dampingFactor = 0.08;
      let tail = false;
      const cleanup = installScaleAwareOrbitChange(controls, 100e-9, () => true, vi.fn(), () => tail);
      try {
        now += 60_000; // No prior idle interval may amplify the first drag.
        controls.setAzimuthalAngle(controls.getAzimuthalAngle() + 0.8);
        const drag = camera.position.clone();
        tail = true;
        controls.update(); // Establish the tail clock with one normal step.
        for (let i = 0; i < frames; i++) { now += interval; controls.update(); }
        expect(controls.dampingFactor).toBe(0.08);
        return { drag, settled: camera.position.clone() };
      } finally { cleanup(); controls.dispose(); }
    };
    try {
      const fast = run(1000 / 60, 180);
      const slow = run(250, 12);
      expect(slow.drag.distanceTo(fast.drag)).toBeLessThan(1e-18);
      expect(slow.settled.distanceTo(fast.settled)).toBeLessThan(1e-18);
    } finally { clock.mockRestore(); }
  });

  it("restores the public damping factor when an adapted update throws", () => {
    const camera = new PerspectiveCamera();
    const controls = new NativeOrbitControls(camera);
    controls.enableDamping = true;
    controls.dampingFactor = 0.08;
    const update = vi.fn().mockImplementationOnce(() => false).mockImplementation(() => { throw new Error("update failed"); });
    controls.update = update;
    let now = 0;
    const clock = vi.spyOn(performance, "now").mockImplementation(() => now);
    const cleanup = installScaleAwareOrbitChange(controls, 1, () => true, vi.fn(), () => true);
    try {
      controls.update();
      now = 250;
      expect(() => controls.update()).toThrow("update failed");
      expect(controls.dampingFactor).toBe(0.08);
    } finally { cleanup(); controls.dispose(); clock.mockRestore(); }
  });
});

describe("orientation snaps after a damped orbit", () => {
  it.each<Direction3>([
    [1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1],
  ])("holds the requested axis %j after the previous orbit", (...direction) => {
    const camera = new PerspectiveCamera();
    camera.up.set(0, 0, 1);
    camera.position.set(100e-9, 200e-9, 300e-9);
    const controls = new NativeOrbitControls(camera);
    controls.enableDamping = true;
    controls.dampingFactor = 0.08;
    controls.setAzimuthalAngle(controls.getAzimuthalAngle() + 1);
    const next = snapCameraToDirection({
      position: camera.position.toArray(), target: controls.target.toArray(), up: [0, 0, 1],
    }, direction);
    clearOrientationCameraMomentum(controls);
    camera.position.set(...next.position);
    controls.target.set(...next.target);
    camera.lookAt(...next.target);
    controls.update();
    const applied = camera.position.clone();
    const radius = applied.distanceTo(controls.target);
    const actualDirection = applied.clone().sub(controls.target).normalize();
    // OrbitControls makes pole angles safe by 1e-6 rad; that tiny correction
    // must not turn into a continuing rotation away from the requested axis.
    expect(actualDirection.distanceTo(new Vector3(...direction))).toBeLessThan(2e-6);
    for (let index = 0; index < 120; index++) controls.update();
    expect(camera.position.distanceTo(applied) / radius).toBeLessThan(1e-8);
    expect(controls.enableDamping).toBe(true);
    controls.dispose();
  });

  it("restores damping when the controls update throws", () => {
    const controls = { enableDamping: true, update: () => { throw new Error("update failed"); } };
    expect(() => clearOrientationCameraMomentum(controls)).toThrow("update failed");
    expect(controls.enableDamping).toBe(true);
  });

  it("disables OrbitControls left-drag rotation in active texture gizmo modes while preserving wheel zoom and right-drag pan", () => {
    const unlocked = resolveViewport3DCameraInteractionOptions({ rotateLocked: false });
    expect(unlocked.enableRotate).toBe(true);
    expect(unlocked.enablePan).toBe(true);
    expect(unlocked.enableZoom).toBe(true);

    const locked = resolveViewport3DCameraInteractionOptions({ rotateLocked: true });
    expect(locked.enableRotate).toBe(false);
    expect(locked.enablePan).toBe(true);
    expect(locked.enableZoom).toBe(true);
    expect(locked.enableDamping).toBe(true);
  });
});
