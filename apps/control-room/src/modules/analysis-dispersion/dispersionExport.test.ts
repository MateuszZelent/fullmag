import { describe, expect, it, vi } from "vitest";

import { createDerivedDatasetRegistry } from "@/kernel/analysis";
import { resolveScientificChartPalette } from "@/shared/charts/ScientificEChart";
import { useNodeBlobFileReader } from "@/shared/export-3d/__tests__/useNodeBlobFileReader";

import {
  buildDispersion3DExportResult,
  buildDispersion3DExportTargets,
  defaultDispersionCoordinateMode,
  renderDispersion3DToContext,
  renderIfc2DToContext,
  summarizeDispersion3DMesh,
} from "./dispersionExport";
import {
  buildDispersion3DScene,
  DEFAULT_DISPERSION_MATERIAL,
  resolveDispersionBundle,
} from "./dispersionModel";

function makeAnalyticBundle(showPssw = true) {
  return resolveDispersionBundle({
    activeSource: null,
    activeDerivedDatasetId: null,
    registry: createDerivedDatasetRegistry(),
    material: { ...DEFAULT_DISPERSION_MATERIAL },
    uiRegime: "dipolar_de_bv",
    analyticOverlayEnabled: true,
    showPssw,
    f0GHz: 15.0,
    pathKind: "de",
    angleDeg: 45,
  });
}

function createSpyCanvasContext() {
  const ops: string[] = [];
  const gradient = { addColorStop: vi.fn() };
  const ctx = {
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    globalAlpha: 1,
    font: "",
    textAlign: "left",
    textBaseline: "alphabetic",
    clearRect: vi.fn(() => ops.push("clearRect")),
    fillRect: vi.fn((...args: number[]) => ops.push(`fillRect:${args.join(",")}`)),
    strokeRect: vi.fn(() => ops.push("strokeRect")),
    beginPath: vi.fn(),
    moveTo: vi.fn(),
    lineTo: vi.fn(),
    closePath: vi.fn(),
    arc: vi.fn(),
    rect: vi.fn(),
    clip: vi.fn(),
    fill: vi.fn(),
    stroke: vi.fn(),
    setLineDash: vi.fn(),
    fillText: vi.fn((text: string) => ops.push(`fillText:${text}`)),
    save: vi.fn(),
    restore: vi.fn(),
    translate: vi.fn(),
    rotate: vi.fn(),
    createLinearGradient: vi.fn(() => gradient),
  } as unknown as CanvasRenderingContext2D;
  return { ctx, ops };
}

describe("Dispersion layer visibility", () => {
  const simulatedPoint = {
    kCoordRadPerUm: 40,
    kxRadPerUm: 40,
    kzRadPerUm: 0,
    kyRadPerUm: -5,
    freqGHz: 4.5,
    intensity: 1,
  };
  const options = { showPssw: false, showBaseIfcs: true, f0GHz: 15, selectedPoint: null };
  const camera = { azimuthDeg: -38, elevationDeg: 28, zoom: 1 };

  it("draws and exports simulation points when the model is hidden", () => {
    const bundle = {
      ...makeAnalyticBundle(false),
      analyticVisible: false,
      simulated1DPoints: [simulatedPoint],
    };
    const scene = buildDispersion3DScene(bundle, 400, 300, camera, options);
    expect(scene.domain.firstAxis).toBe("k_x");
    expect(scene.domain.kMin).toBeLessThan(40);
    expect(scene.domain.kMax).toBeGreaterThan(40);
    expect(scene.clipped1DPointCount).toBe(0);
    expect(scene.overlaid1DPoints).toHaveLength(1);
    expect(scene.quads).toHaveLength(0);
    expect(scene.baseIfcSegments).toHaveLength(0);

    const targets = buildDispersion3DExportTargets(bundle, {
      coordinateMode: "physical",
      includeSecondaryBranch: false,
      includeF0Plane: true,
      includeWireframe: false,
      includeSimulatedPoints: true,
      f0GHz: 15,
    });
    expect(targets.map((target) => target.id)).toEqual(["dispersion-1d-sim-points"]);
  });

  it("can fit high-k simulation points while keeping the reference and can hide points independently", () => {
    const bundle = {
      ...makeAnalyticBundle(false),
      material: { ...DEFAULT_DISPERSION_MATERIAL, referenceAzimuthDeg: 0 },
      simulated1DPoints: [simulatedPoint],
    };
    const clipped = buildDispersion3DScene(bundle, 400, 300, camera, options);
    expect(clipped.clipped1DPointCount).toBe(1);
    const fitted = buildDispersion3DScene(bundle, 400, 300, camera, { ...options, fitSimulatedPoints: true });
    expect(fitted.domain.kMax).toBe(40);
    expect(fitted.quads).not.toHaveLength(0);
    expect(fitted.overlaid1DPoints).toHaveLength(1);
    const noPoints = buildDispersion3DScene(bundle, 400, 300, camera, { ...options, showSimulatedPoints: false });
    expect(noPoints.quads).not.toHaveLength(0);
    expect(noPoints.overlaid1DPoints).toHaveLength(0);
  });
});

describe("dispersionExport (3D model GLB/glTF/VTU/VTU.zip + 2D PNG)", () => {
  useNodeBlobFileReader();

  it("triangulates dispersion surface with optional secondary branch and f0 plane", () => {
    const bundle = makeAnalyticBundle(true);
    const { nKz, nKy } = bundle.surfaceGrid;
    const summary = summarizeDispersion3DMesh(bundle, {
      includeSecondaryBranch: true,
      includeF0Plane: true,
    });
    expect(summary.hasSecondaryBranch).toBe(true);
    expect(summary.vertexCount).toBe(nKz * nKy * 2 + 4);
    expect(summary.triangleCount).toBe((nKz - 1) * (nKy - 1) * 4 + 2);

    const targets = buildDispersion3DExportTargets(bundle, {
      coordinateMode: "physical",
      includeSecondaryBranch: true,
      includeF0Plane: true,
      includeWireframe: false,
      f0GHz: 15.0,
    });
    expect(targets).toHaveLength(3);
    expect(targets.map((t) => t.id)).toEqual([
      "dispersion-primary",
      "dispersion-secondary",
      "dispersion-f0-plane",
    ]);

    const primary = targets[0]!;
    expect(primary.kind).toBe("surface_geometry");
    if (primary.kind === "surface_geometry") {
      expect(primary.positionsM.length).toBe(nKz * nKy * 3);
      expect(primary.indices?.length).toBe((nKz - 1) * (nKy - 1) * 6);
      // Physical mode stores actual (k_z, k_y, f_GHz) coordinates
      expect(primary.positionsM[0]).toBeCloseTo(bundle.surfaceGrid.kzAxisRadPerUm[0]!, 4);
      expect(primary.positionsM[1]).toBeCloseTo(bundle.surfaceGrid.kyAxisRadPerUm[0]!, 4);
      expect(primary.positionsM[2]).toBeCloseTo(bundle.surfaceGrid.freqGHz[0]!, 4);
    }
  });

  it("defaults normalized plot box for GLB/glTF and physical units for VTU/ParaView", () => {
    expect(defaultDispersionCoordinateMode("glb")).toBe("normalized");
    expect(defaultDispersionCoordinateMode("gltf")).toBe("normalized");
    expect(defaultDispersionCoordinateMode("vtu")).toBe("physical");
    expect(defaultDispersionCoordinateMode("vtu_zip")).toBe("physical");
  });

  it("exports valid GLB, glTF, VTU, and VTU.zip 3D models from the 3D dispersion surface", async () => {
    const bundle = makeAnalyticBundle(true);

    const glb = await buildDispersion3DExportResult(bundle, {
      format: "glb",
      filename: "py-dispersion-3d",
      coordinateMode: "normalized",
      includeSecondaryBranch: true,
      includeF0Plane: true,
      includeWireframe: false,
      f0GHz: 15.0,
    });
    expect(glb.filename).toBe("py-dispersion-3d.glb");
    expect(glb.mimeType).toBe("model/gltf-binary");
    // glTF binary magic header "glTF"
    expect(Array.from(glb.bytes.slice(0, 4))).toEqual([0x67, 0x6c, 0x54, 0x46]);
    expect(glb.stats.triangleCount).toBeGreaterThan(100);

    const gltf = await buildDispersion3DExportResult(bundle, {
      format: "gltf",
      filename: "py-dispersion-3d",
      coordinateMode: "normalized",
      includeSecondaryBranch: false,
      includeF0Plane: false,
      includeWireframe: true,
      f0GHz: 15.0,
      material: { ...DEFAULT_DISPERSION_MATERIAL },
    });
    expect(gltf.filename).toBe("py-dispersion-3d.gltf");
    const parsedGltf = JSON.parse(gltf.text ?? "{}") as {
      asset?: { version?: string };
      scenes?: { extras?: { fullmag?: Record<string, unknown> } }[];
      meshes?: unknown[];
    };
    expect(parsedGltf.asset?.version).toBe("2.0");
    expect(parsedGltf.meshes?.length).toBeGreaterThan(0);
    expect(parsedGltf.scenes?.[0]?.extras?.fullmag).toMatchObject({
      source: "fullmag-analyze-dispersion-3d",
      Ms_A_per_m: DEFAULT_DISPERSION_MATERIAL.Ms,
      H0_mT: DEFAULT_DISPERSION_MATERIAL.H0_mT,
    });

    const vtu = await buildDispersion3DExportResult(bundle, {
      format: "vtu",
      filename: "py-dispersion-3d",
      coordinateMode: "physical",
      includeSecondaryBranch: false,
      includeF0Plane: false,
      includeWireframe: false,
      f0GHz: 15.0,
    });
    expect(vtu.filename).toBe("py-dispersion-3d.vtu");
    expect(vtu.text).toContain('<VTKFile type="UnstructuredGrid"');
    expect(vtu.text).toContain('Name="frequency_ghz"');

    const vtuZip = await buildDispersion3DExportResult(bundle, {
      format: "vtu_zip",
      filename: "py-dispersion-3d",
      coordinateMode: "physical",
      includeSecondaryBranch: true,
      includeF0Plane: false,
      includeWireframe: false,
      f0GHz: 15.0,
    });
    expect(vtuZip.filename).toBe("py-dispersion-3d.vtu.zip");
    // Standard ZIP local file header magic PK\x03\x04
    expect(Array.from(vtuZip.bytes.slice(0, 4))).toEqual([0x50, 0x4b, 0x03, 0x04]);
  });

  it("renders 3D dispersion and 2D IFC with transparent vs viewport background and annotation toggles", () => {
    const bundle = makeAnalyticBundle(false);
    const palette = resolveScientificChartPalette(null);
    const camera = { azimuthDeg: -38, elevationDeg: 28, zoom: 1.0 };
    const scene = buildDispersion3DScene(bundle, 520, 320, camera, {
      showPssw: false,
      showBaseIfcs: true,
      f0GHz: 15.0,
      selectedPoint: null,
    });

    const transparent = createSpyCanvasContext();
    renderDispersion3DToContext(transparent.ctx, bundle, scene, 520, 320, palette, {
      background: "transparent",
      showBaseIfcs: true,
      includeAnnotations: false,
      includeGizmo: false,
      includeColorbar: true,
      camera,
      thetaHDeg: 0,
    });
    expect(transparent.ops).toContain("clearRect");
    expect(transparent.ops).not.toContain("fillRect:0,0,520,320");
    expect(transparent.ops.some((op) => op.startsWith("fillText:k_z"))).toBe(false);
    expect(transparent.ops.some((op) => op.startsWith("fillText:H₀"))).toBe(false);

    const annotated = createSpyCanvasContext();
    renderDispersion3DToContext(annotated.ctx, bundle, scene, 520, 320, palette, {
      background: "view",
      showBaseIfcs: true,
      includeAnnotations: true,
      includeGizmo: true,
      includeColorbar: true,
      camera,
      thetaHDeg: 0,
    });
    expect(annotated.ops).toContain("fillRect:0,0,520,320");
    expect(annotated.ops.some((op) => op.startsWith("fillText:k_z"))).toBe(true);
    expect(annotated.ops.some((op) => op.startsWith("fillText:H₀"))).toBe(true);

    const ifcTransparent = createSpyCanvasContext();
    renderIfc2DToContext(ifcTransparent.ctx, bundle, 360, 320, palette, {
      background: "transparent",
      showVgArrows: true,
      showCaustics: true,
      showDmiGhost: false,
      selectedPoint: null,
      includeAnnotations: false,
    });
    expect(ifcTransparent.ops).toContain("clearRect");
    expect(ifcTransparent.ops).not.toContain("fillRect:0,0,360,320");
    expect(ifcTransparent.ops.some((op) => op.startsWith("fillText:k_z"))).toBe(false);
  });

  it("embeds solid 3D axes, numeric tick labels, colorbar, and header into GLB/glTF for PPTX presentations", async () => {
    const bundle = makeAnalyticBundle(false);

    const gltfWithHud = await buildDispersion3DExportResult(bundle, {
      format: "gltf",
      filename: "py-dispersion-pptx",
      coordinateMode: "normalized",
      includeSecondaryBranch: false,
      includeF0Plane: true,
      includeWireframe: false,
      includeAxesAndHud: true,
      labelTheme: "light",
      f0GHz: 15.0,
      material: { ...DEFAULT_DISPERSION_MATERIAL, waveguideWidthNm: 200 },
    });
    const parsed = JSON.parse(gltfWithHud.text ?? "{}") as {
      nodes?: { name?: string; extras?: { fullmag?: Record<string, unknown> } }[];
      meshes?: unknown[];
    };
    const nodeNames = (parsed.nodes ?? []).map((n) => n.name ?? "");
    expect(nodeNames).toContain("fullmag_plot_axes_hud");
    expect(nodeNames).toContain("plot_axes_cage_rods");
    expect(nodeNames).toContain("plot_backwall_grid");
    expect(nodeNames).toContain("x_axis_title");
    expect(nodeNames).toContain("y_axis_title");
    expect(nodeNames).toContain("z_axis_title");
    expect(nodeNames).toContain("plot_colorbar_legend");
    expect(nodeNames).toContain("plot_header_title");

    const hudNode = (parsed.nodes ?? []).find((n) => n.name === "fullmag_plot_axes_hud");
    expect(hudNode?.extras?.fullmag).toMatchObject({
      role: "plot_annotations_hud",
      x_axis: "k_z (rad/μm)",
      y_axis: "k_y (rad/μm)",
      z_axis: "f (GHz)",
    });

    const glbWithHud = await buildDispersion3DExportResult(bundle, {
      format: "glb",
      filename: "py-dispersion-pptx",
      coordinateMode: "normalized",
      includeSecondaryBranch: false,
      includeF0Plane: true,
      includeWireframe: false,
      includeAxesAndHud: true,
      f0GHz: 15.0,
      material: { ...DEFAULT_DISPERSION_MATERIAL },
    });
    expect(Array.from(glbWithHud.bytes.slice(0, 4))).toEqual([0x67, 0x6c, 0x54, 0x46]);
    expect(glbWithHud.stats.meshCount).toBeGreaterThan(15);

    // 3D scene cage & numeric ticks are generated and out-of-range 1D sim points are clipped cleanly
    const scene = buildDispersion3DScene(
      {
        ...bundle,
        simulated1DPoints: [
          { kCoordRadPerUm: 0, kzRadPerUm: 0, kyRadPerUm: 0, freqGHz: 14.5, intensity: 1 },
          { kCoordRadPerUm: 130, kzRadPerUm: 130, kyRadPerUm: 0, freqGHz: 29.0, intensity: 0.5 },
        ],
      },
      520,
      320,
      { azimuthDeg: -38, elevationDeg: 28, zoom: 1.0 },
      { showPssw: false, showBaseIfcs: true, f0GHz: 15.0, selectedPoint: null },
    );
    expect(scene.cage.kzAxis.ticks.length).toBeGreaterThanOrEqual(3);
    expect(scene.cage.kyAxis.ticks.length).toBeGreaterThanOrEqual(3);
    expect(scene.cage.fAxis.ticks.length).toBeGreaterThanOrEqual(3);
    expect(scene.overlaid1DPoints).toHaveLength(1);
    expect(scene.clipped1DPointCount).toBe(1);
  });
});
