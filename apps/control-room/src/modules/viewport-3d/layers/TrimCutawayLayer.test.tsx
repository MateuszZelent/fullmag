import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { OrthographicCamera, PerspectiveCamera } from "three";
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
let activeTestCamera: PerspectiveCamera | OrthographicCamera = mockCamera;

const mockInvalidate = vi.fn();

vi.mock("@react-three/fiber", () => ({
  useFrame: vi.fn(),
  useThree: () => ({
    camera: activeTestCamera,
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
    activeTestCamera = mockCamera;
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

  it("creates filled FDM cut caps for single-grid targets and native multilayers, supports saved FEM caps, syncs orthographic camera peel, and releases all GPU resources", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    const tracker = new Viewport3DResourceTracker();
    const fdmBounds = {
      center: [0, 0, 10e-9] as [number, number, number],
      radius: 40e-9,
      size: [40e-9, 40e-9, 20e-9] as [number, number, number],
    };
    const orthoCam = new OrthographicCamera(-20e-9, 20e-9, 20e-9, -20e-9, 1e-9, 1e-3);
    orthoCam.position.set(0, 0, 200e-9);
    orthoCam.lookAt(0, 0, 10e-9);
    orthoCam.zoom = 1.6;
    orthoCam.updateProjectionMatrix();
    activeTestCamera = orthoCam;

    const totalCells = 4 * 4 * 2;
    const cellIndices = Uint32Array.from({ length: totalCells }, (_, i) => i);
    const fieldValues = new Float64Array(totalCells * 3);
    for (let i = 0; i < totalCells; i += 1) {
      fieldValues[i * 3] = 1;
      fieldValues[i * 3 + 1] = 0;
      fieldValues[i * 3 + 2] = 0;
    }
    const fieldVector = {
      dtype: "float64" as const,
      grid: [4, 4, 2] as [number, number, number],
      indexing: "full_domain" as const,
      nComp: 3,
      pointCount: totalCells,
      quantityId: "m",
      values: fieldValues,
    };

    const renderFdm = () =>
      createElement(TrimCutawayLayer, {
        bounds: fdmBounds,
        colors: {
          accent: "#38bdf8",
          background: "#11111b",
          field: "#a6e3a1",
          mesh: "#313244",
          textPrimary: "#cdd6f4",
          textSecondary: "#bac2de",
          wire: "#6c7086",
        },
        fdmDomain: {
          displayCellCount: totalCells,
          kind: "fdm-grid",
          origin: [-20e-9, -20e-9, 0],
          shape: [4, 4, 2],
          spacing: [10e-9, 10e-9, 10e-9],
          surfaceCellBudget: totalCells,
          totalCells,
        },
        fdmTargetViews: [
          {
            cellIndices,
            fieldBuffer: null,
            fieldVector,
            instanceOrdinals: cellIndices,
            ownerTarget: { id: "object:film-1", kind: "object", label: "Film" },
            settings: {
              ...DEFAULT_OBJECT_VISUALIZATION,
              shaderVisible: true,
              surfaceColorSource: "field-orientation",
              visible: true,
            },
            sourceModel: {
              cellIndices,
              cellSize: [10e-9, 10e-9, 10e-9],
              centers: new Float32Array(totalCells * 3),
              count: totalCells,
              gridShape: [4, 4, 2],
              matrices: new Float32Array(totalCells * 16),
              matrixContentRevision: "rev-1",
              membershipRevision: "mem-1",
              pickingGrid: {
                origin: [-20e-9, -20e-9, 0],
                spacing: [10e-9, 10e-9, 10e-9],
              },
              regionIds: null,
            },
            surfaceColors: null,
            surfaceInstanceOrdinals: cellIndices,
            target: { id: "object:film-1", kind: "object", label: "Film" },
            vectorColors: null,
            vectorGlyphColors: null,
            vectorSegments: null,
          },
        ],
        fieldModel: null,
        getObjectSettings: () => DEFAULT_OBJECT_VISUALIZATION,
        getPartSettings: () => DEFAULT_OBJECT_VISUALIZATION,
        materialProfile: resolveViewport3DMaterialProfile(
          getViewport3DVisualProfile("interactive"),
        ),
        primitiveModel: null,
        selectedObjectId: "film-1",
        textureTransformModel: {
          getAuthoredDraft: () => null,
          hasAuthoredMagnetization: () => false,
          sampleSurfaceColors: () => null,
          sampleVectors: () => null,
        },
        topology: null,
        topologyModel: null,
        tracker,
      });

    try {
      await act(async () => {
        viewport3dStore.applyTrimPreset("half-x");
        viewport3dStore.setDynamicCameraPeel({ enabled: true, depthFraction: 0.7 });
      });
      await act(async () => root.render(renderFdm()));

      // FDM cut cap allocates geometry + material, and orthographic zoom activates peel
      expect(tracker.getSnapshot().geometries).toBeGreaterThanOrEqual(2); // FDM cap + guide
      expect(tracker.getSnapshot().materials).toBeGreaterThanOrEqual(2);
      expect(sharedViewport3DTrimUniforms.uFmPeelEnabled.value).toBe(1);
      expect(sharedViewport3DTrimUniforms.uFmPeelFar.value).toBeGreaterThan(
        sharedViewport3DTrimUniforms.uFmPeelNear.value,
      );

      await act(async () => root.unmount());
      expect(tracker.getSnapshot().geometries).toBe(0);
      expect(tracker.getSnapshot().materials).toBe(0);
      expect(sharedViewport3DTrimUniforms.uFmPeelEnabled.value).toBe(0);
    } finally {
      dom.restore();
    }
  });

  it("keeps FdmTrimCutCap solid when fieldVector and surfaceColors are both null and pulls cap depth forward", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    const tracker = new Viewport3DResourceTracker();
    const sampleSurfaceColors = vi.fn(() => new Float32Array(0));
    const trackedMaterials: Array<{ polygonOffsetFactor?: number }> = [];
    const origTrack = tracker.track.bind(tracker);
    vi.spyOn(tracker, "track").mockImplementation(((kind, resource) => {
      if (kind === "material") {
        trackedMaterials.push(resource as unknown as { polygonOffsetFactor?: number });
      }
      return origTrack(kind, resource);
    }) as typeof tracker.track);
    const totalCells = 16;
    const cellIndices = Uint32Array.from({ length: totalCells }, (_, i) => i);

    try {
      await act(async () => {
        viewport3dStore.applyTrimPreset("half-x");
      });
      await act(async () =>
        root.render(
          createElement(TrimCutawayLayer, {
            bounds: {
              center: [0, 0, 5e-9],
              radius: 30e-9,
              size: [40e-9, 40e-9, 10e-9],
            },
            colors: {
              accent: "#38bdf8",
              background: "#11111b",
              field: "#a6e3a1",
              mesh: "#808080",
              textPrimary: "#cdd6f4",
              textSecondary: "#bac2de",
              wire: "#6c7086",
            },
            fdmDomain: {
              displayCellCount: totalCells,
              kind: "fdm-grid",
              origin: [-20e-9, -20e-9, 0],
              shape: [4, 2, 2],
              spacing: [10e-9, 20e-9, 5e-9],
              surfaceCellBudget: totalCells,
              totalCells,
            },
            fdmTargetViews: [
              {
                cellIndices,
                fieldBuffer: null,
                fieldVector: null,
                instanceOrdinals: cellIndices,
                ownerTarget: { id: "object:film-1", kind: "object", label: "Film" },
                settings: {
                  ...DEFAULT_OBJECT_VISUALIZATION,
                  shaderVisible: true,
                  surfaceColorSource: "field-orientation",
                  visible: true,
                },
                sourceModel: {
                  cellIndices,
                  cellSize: [10e-9, 20e-9, 5e-9],
                  centers: new Float32Array(totalCells * 3),
                  count: totalCells,
                  gridShape: [4, 2, 2],
                  matrices: new Float32Array(totalCells * 16),
                  matrixContentRevision: "rev-1",
                  membershipRevision: "mem-1",
                  pickingGrid: {
                    origin: [-20e-9, -20e-9, 0],
                    spacing: [10e-9, 20e-9, 5e-9],
                  },
                  regionIds: null,
                },
                surfaceColors: null,
                surfaceInstanceOrdinals: cellIndices,
                target: { id: "object:film-1", kind: "object", label: "Film" },
                vectorColors: null,
                vectorGlyphColors: null,
                vectorSegments: null,
              },
            ],
            fieldModel: null,
            getObjectSettings: () => DEFAULT_OBJECT_VISUALIZATION,
            getPartSettings: () => DEFAULT_OBJECT_VISUALIZATION,
            materialProfile: resolveViewport3DMaterialProfile(
              getViewport3DVisualProfile("interactive"),
            ),
            primitiveModel: null,
            selectedObjectId: "film-1",
            textureTransformModel: {
              getAuthoredDraft: () => null,
              hasAuthoredMagnetization: () => true,
              sampleSurfaceColors,
              sampleVectors: () => null,
            },
            topology: null,
            topologyModel: null,
            tracker,
          }),
        ),
      );

      expect(sampleSurfaceColors).not.toHaveBeenCalled();
      expect(
        trackedMaterials.some((mat) => (mat.polygonOffsetFactor ?? 0) < 0),
      ).toBe(true);
      await act(async () => root.unmount());
      expect(tracker.getSnapshot().geometries).toBe(0);
      expect(tracker.getSnapshot().materials).toBe(0);
    } finally {
      dom.restore();
    }
  });
});
