import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { PerspectiveCamera } from "three";
import { afterEach, describe, expect, it, vi } from "vitest";

import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";
import { DEFAULT_OBJECT_VISUALIZATION } from "@/kernel/visualization/ObjectVisualizationController";

import { Viewport3DResourceTracker } from "../viewport3dDiagnostics";
import { viewport3dStore } from "../viewport3dStore";
import { sharedViewport3DTrimUniforms } from "../viewport3dTrimShader";
import { getViewport3DVisualProfile } from "../viewport3dVisualProfile";
import { resolveViewport3DMaterialProfile } from "./viewport3DMaterialProfile";

const mockCamera = new PerspectiveCamera(45, 1, 1e-9, 1e-3);
mockCamera.position.set(0, 0, 300e-9);
mockCamera.lookAt(0, 0, 0);

const mockInvalidate = vi.fn();

vi.mock("@react-three/fiber", () => ({
  useFrame: vi.fn(),
  useThree: () => ({
    camera: mockCamera,
    gl: {
      domElement: {
        getBoundingClientRect: () => ({ height: 600, left: 0, top: 0, width: 800 }),
      },
    },
  }),
}));

vi.mock("../viewport3dBatchedInvalidate", () => ({
  useBatchedInvalidate: () => mockInvalidate,
}));

import { TrimCutawayLayer } from "./TrimCutawayLayer";

describe("TrimCutawayLayer", () => {
  afterEach(() => {
    viewport3dStore.resetForTest();
    mockInvalidate.mockClear();
  });

  it("allocates zero tracked resources when trim is off, creates textured sphere cap when half-cut, and releases all resources on unmount", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    const tracker = new Viewport3DResourceTracker();
    const sphereBounds = {
      center: [0, 0, 0] as [number, number, number],
      radius: 100e-9,
      size: [200e-9, 200e-9, 200e-9] as [number, number, number],
    };
    const sampleSurfaceColors = vi.fn(({ positionsWorld }: { positionsWorld: Float32Array }) => {
      const colors = new Float32Array(positionsWorld.length);
      colors.fill(0.75);
      return colors;
    });
    const renderLayer = () =>
      createElement(TrimCutawayLayer, {
        bounds: sphereBounds,
        colors: {
          accent: "#38bdf8",
          background: "#11111b",
          field: "#a6e3a1",
          mesh: "#313244",
          textPrimary: "#cdd6f4",
          textSecondary: "#bac2de",
          wire: "#6c7086",
        },
        fieldModel: null,
        getObjectSettings: () => ({
          ...DEFAULT_OBJECT_VISUALIZATION,
          primitiveVisible: true,
          shaderVisible: true,
          visible: true,
        }),
        getPartSettings: () => DEFAULT_OBJECT_VISUALIZATION,
        materialProfile: resolveViewport3DMaterialProfile(
          getViewport3DVisualProfile("interactive"),
        ),
        primitiveModel: {
          draftOverlay: null,
          objects: [
            {
              bounds: sphereBounds,
              csgPreview: null,
              fallbackLabel: "sphere",
              geometryKey: "object:sphere-1",
              kind: "sphere",
              label: "Magnetic Sphere",
              localSize: [200e-9, 200e-9, 200e-9],
              magnetizationTexturePreview: null,
              meshState: "primitive-only",
              objectId: "sphere-1",
              sceneRevision: 1,
            },
          ],
          sceneRevision: 1,
        },
        selectedObjectId: "sphere-1",
        textureTransformModel: {
          getAuthoredDraft: () => null,
          hasAuthoredMagnetization: (id) => id === "sphere-1",
          sampleSurfaceColors,
          sampleVectors: () => null,
        },
        topology: null,
        topologyModel: null,
        tracker,
      });

    try {
      await act(async () => root.render(renderLayer()));
      expect(tracker.getSnapshot().geometries).toBe(0);
      expect(tracker.getSnapshot().materials).toBe(0);
      expect(sharedViewport3DTrimUniforms.uFmTrimMode.value).toBe(0);

      // Enable Half-X trim -> samples interior sphere texture cap and tracks geometry/materials
      await act(async () => {
        viewport3dStore.applyTrimPreset("half-x");
      });
      expect(sharedViewport3DTrimUniforms.uFmTrimMode.value).toBe(1);
      expect(sampleSurfaceColors).toHaveBeenCalledTimes(1);
      expect(tracker.getSnapshot().geometries).toBeGreaterThan(0);
      expect(tracker.getSnapshot().materials).toBeGreaterThan(0);

      // Unmount -> releases every tracked resource and resets shared uniforms
      await act(async () => root.unmount());
      expect(tracker.getSnapshot().geometries).toBe(0);
      expect(tracker.getSnapshot().materials).toBe(0);
      expect(sharedViewport3DTrimUniforms.uFmTrimMode.value).toBe(0);
    } finally {
      dom.restore();
    }
  });
});
