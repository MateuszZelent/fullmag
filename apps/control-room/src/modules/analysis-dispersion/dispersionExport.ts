import { resolveScientificChartPalette } from "@/shared/charts/ScientificEChart";

type ScientificChartPalette = ReturnType<typeof resolveScientificChartPalette>;
import { evalGridGradAndVg } from "@/shared/domain/analysis/magnonicsPhysics";
import {
  canvasToPngBlob,
  downloadBlob,
  downloadExport3DResult,
  export3DModel,
  resolvePlotPngDimensions,
  resolvePlotPngFilename,
  sanitizeExportFilenameStem,
  type Export3DFormat,
  type Export3DResult,
  type Export3DSurfaceGeometryTargetInput,
  type Export3DTargetInput,
  type PlotPngBackground,
  type PlotPngExportOptions,
} from "@/shared/export-3d";

import {
  buildDispersion3DScene,
  formatScientificNumber,
  projectNormalized3D,
  scientificSurfaceHsl,
  type Dispersion3DCamera,
  type DispersionMaterialConfig,
  type DispersionSelectedPoint,
  type ProjectedDispersion3DScene,
  type ResolvedDispersionBundle,
} from "./dispersionModel";

export type Dispersion3DCoordinateMode = "normalized" | "physical";

export interface Dispersion3DRenderOptions {
  readonly background: PlotPngBackground;
  readonly showBaseIfcs: boolean;
  readonly includeAnnotations: boolean;
  readonly includeGizmo: boolean;
  readonly includeColorbar?: boolean;
  readonly camera: Dispersion3DCamera;
  readonly thetaHDeg: number;
}

export interface Dispersion3DExportMeshOptions {
  readonly coordinateMode: Dispersion3DCoordinateMode;
  readonly includeSecondaryBranch: boolean;
  readonly includeF0Plane: boolean;
  readonly includeWireframe: boolean;
  readonly f0GHz: number;
}

export interface Dispersion3DExportRequest extends Dispersion3DExportMeshOptions {
  readonly format: Export3DFormat;
  readonly filename: string;
  readonly material?: DispersionMaterialConfig;
  readonly signal?: AbortSignal;
}

export interface Dispersion3DMeshSummary {
  readonly vertexCount: number;
  readonly triangleCount: number;
  readonly hasSecondaryBranch: boolean;
  readonly suggestedFilenameStem: string;
  readonly summaryMeta: string;
}

const F0_PLANE_RGB: readonly [number, number, number] = [0.74, 0.56, 0.94];

export function defaultDispersionCoordinateMode(
  format: Export3DFormat,
): Dispersion3DCoordinateMode {
  return format === "vtu" || format === "vtu_zip" ? "physical" : "normalized";
}

export function suggestedDispersionFilenameStem(
  bundle: ResolvedDispersionBundle,
  kind: "3d" | "ifc-2d",
  material?: DispersionMaterialConfig,
): string {
  const model = (material?.model ?? bundle.modelMeta.id).replace(/_/g, "-");
  const h0Suffix = material ? `-${Math.round(material.H0_mT)}mT` : "";
  const f0 = bundle.defaultF0GHz.toFixed(1).replace(".", "p");
  const base =
    kind === "3d"
      ? `fullmag-dispersion-3d-${model}${h0Suffix}`
      : `fullmag-dispersion-ifc-2d-${model}-${f0}GHz`;
  return sanitizeExportFilenameStem(base, kind === "3d" ? "fullmag-dispersion-3d" : "fullmag-dispersion-ifc-2d");
}

function triangulateSurfaceGrid(
  kzAxis: Float64Array,
  kyAxis: Float64Array,
  freqGHz: Float64Array,
  nKz: number,
  nKy: number,
  bounds: {
    readonly kzMin: number;
    readonly kzSpan: number;
    readonly kyMin: number;
    readonly kySpan: number;
    readonly fMin: number;
    readonly fSpan: number;
  },
  coordinateMode: Dispersion3DCoordinateMode,
): {
  readonly positions: Float32Array;
  readonly indices: Uint32Array;
  readonly scalars: Float32Array;
} {
  const vertexCount = nKz * nKy;
  const positions = new Float32Array(vertexCount * 3);
  const scalars = new Float32Array(vertexCount);

  for (let j = 0; j < nKy; j += 1) {
    const ky = kyAxis[j]!;
    const row = j * nKz;
    for (let i = 0; i < nKz; i += 1) {
      const idx = row + i;
      const kz = kzAxis[i]!;
      const f = freqGHz[idx]!;
      const safeF = Number.isFinite(f) ? f : bounds.fMin;
      scalars[idx] = safeF;

      if (coordinateMode === "physical") {
        positions[idx * 3] = kz;
        positions[idx * 3 + 1] = ky;
        positions[idx * 3 + 2] = safeF;
      } else {
        positions[idx * 3] = ((kz - bounds.kzMin) / bounds.kzSpan) * 2 - 1;
        positions[idx * 3 + 1] = ((ky - bounds.kyMin) / bounds.kySpan) * 2 - 1;
        positions[idx * 3 + 2] = ((safeF - bounds.fMin) / bounds.fSpan) * 1.45 - 0.55;
      }
    }
  }

  const triList: number[] = [];
  for (let j = 0; j < nKy - 1; j += 1) {
    const row0 = j * nKz;
    const row1 = (j + 1) * nKz;
    for (let i = 0; i < nKz - 1; i += 1) {
      const v00 = row0 + i;
      const v10 = row0 + i + 1;
      const v11 = row1 + i + 1;
      const v01 = row1 + i;
      if (
        !Number.isFinite(freqGHz[v00]) ||
        !Number.isFinite(freqGHz[v10]) ||
        !Number.isFinite(freqGHz[v11]) ||
        !Number.isFinite(freqGHz[v01])
      ) {
        continue;
      }
      triList.push(v00, v10, v11);
      triList.push(v00, v11, v01);
    }
  }

  return {
    positions,
    indices: Uint32Array.from(triList),
    scalars,
  };
}

export function summarizeDispersion3DMesh(
  bundle: ResolvedDispersionBundle,
  options: {
    readonly includeSecondaryBranch: boolean;
    readonly includeF0Plane: boolean;
    readonly material?: DispersionMaterialConfig;
  },
): Dispersion3DMeshSummary {
  const grid = bundle.surfaceGrid;
  const baseVerts = grid.nKz * grid.nKy;
  const baseTris = Math.max(0, grid.nKz - 1) * Math.max(0, grid.nKy - 1) * 2;
  const hasSecondaryBranch = Boolean(
    grid.psswFreqGHz && grid.psswFreqGHz.length === baseVerts,
  );
  const secondaryActive = hasSecondaryBranch && options.includeSecondaryBranch;
  const vertexCount =
    baseVerts + (secondaryActive ? baseVerts : 0) + (options.includeF0Plane ? 4 : 0);
  const triangleCount =
    baseTris + (secondaryActive ? baseTris : 0) + (options.includeF0Plane ? 2 : 0);

  return {
    vertexCount,
    triangleCount,
    hasSecondaryBranch,
    suggestedFilenameStem: suggestedDispersionFilenameStem(bundle, "3d", options.material),
    summaryMeta: `${grid.nKz}×${grid.nKy} grid · ${vertexCount.toLocaleString()} vertices · ${triangleCount.toLocaleString()} triangles · f ∈ [${bundle.fMinGHz.toFixed(2)}, ${bundle.fMaxGHz.toFixed(2)}] GHz`,
  };
}

/**
 * Builds triangulated `Export3DTargetInput[]` meshes from the 3D Dispersion surface
 * (primary f(k_z, k_y), optional secondary branch, and optional f_0 slicing plane)
 * compatible with the shared GLB, glTF, VTU, and VTU.zip 3D exporter.
 */
export function buildDispersion3DExportTargets(
  bundle: ResolvedDispersionBundle,
  options: Dispersion3DExportMeshOptions,
): Export3DTargetInput[] {
  const grid = bundle.surfaceGrid;
  const nKz = grid.nKz;
  const nKy = grid.nKy;
  const kzSpan = Math.max(1e-6, grid.kzMaxRadPerUm - grid.kzMinRadPerUm);
  const kySpan = Math.max(1e-6, grid.kyMaxRadPerUm - grid.kyMinRadPerUm);
  const fMin = grid.fMinGHz;
  const fSpan = Math.max(0.1, grid.fMaxGHz - grid.fMinGHz);
  const bounds = {
    kzMin: grid.kzMinRadPerUm,
    kzSpan,
    kyMin: grid.kyMinRadPerUm,
    kySpan,
    fMin,
    fSpan,
  };

  const primaryMesh = triangulateSurfaceGrid(
    grid.kzAxisRadPerUm,
    grid.kyAxisRadPerUm,
    grid.freqGHz,
    nKz,
    nKy,
    bounds,
    options.coordinateMode,
  );

  const targets: Export3DSurfaceGeometryTargetInput[] = [
    {
      kind: "surface_geometry",
      id: "dispersion-primary",
      name: "dispersion_f_kz_ky",
      positionsM: primaryMesh.positions,
      indices: primaryMesh.indices,
      field: {
        kind: "real",
        quantityId: "frequency_ghz",
        unit: "GHz",
        componentCount: 1,
        location: "vertex",
        values: primaryMesh.scalars,
      },
      appearance: {
        colorMode: "scalar",
        colorPalette: "turbo",
        colorRange: { min: fMin, max: grid.fMaxGHz },
        includeSurface: true,
        includeWireframe: options.includeWireframe,
        opacity: 1,
      },
    },
  ];

  if (
    options.includeSecondaryBranch &&
    grid.psswFreqGHz &&
    grid.psswFreqGHz.length === nKz * nKy
  ) {
    const secondaryMesh = triangulateSurfaceGrid(
      grid.kzAxisRadPerUm,
      grid.kyAxisRadPerUm,
      grid.psswFreqGHz,
      nKz,
      nKy,
      bounds,
      options.coordinateMode,
    );
    targets.push({
      kind: "surface_geometry",
      id: "dispersion-secondary",
      name: sanitizeExportFilenameStem(bundle.secondaryBranchLabel, "secondary_branch"),
      positionsM: secondaryMesh.positions,
      indices: secondaryMesh.indices,
      field: {
        kind: "real",
        quantityId: "frequency_ghz",
        unit: "GHz",
        componentCount: 1,
        location: "vertex",
        values: secondaryMesh.scalars,
      },
      appearance: {
        colorMode: "scalar",
        colorPalette: "turbo",
        colorRange: { min: fMin, max: grid.fMaxGHz },
        includeSurface: true,
        includeWireframe: options.includeWireframe,
        opacity: 0.58,
      },
    });
  }

  if (options.includeF0Plane && Number.isFinite(options.f0GHz)) {
    const zVal =
      options.coordinateMode === "physical"
        ? options.f0GHz
        : ((options.f0GHz - fMin) / fSpan) * 1.45 - 0.55;
    const x0 = options.coordinateMode === "physical" ? grid.kzMinRadPerUm : -1;
    const x1 = options.coordinateMode === "physical" ? grid.kzMaxRadPerUm : 1;
    const y0 = options.coordinateMode === "physical" ? grid.kyMinRadPerUm : -1;
    const y1 = options.coordinateMode === "physical" ? grid.kyMaxRadPerUm : 1;
    targets.push({
      kind: "surface_geometry",
      id: "dispersion-f0-plane",
      name: "f0_slice_plane",
      positionsM: new Float32Array([
        x0, y0, zVal,
        x1, y0, zVal,
        x1, y1, zVal,
        x0, y1, zVal,
      ]),
      indices: new Uint32Array([0, 1, 2, 0, 2, 3]),
      appearance: {
        colorMode: "monochrome",
        monochromeColor: F0_PLANE_RGB,
        includeSurface: true,
        includeWireframe: true,
        opacity: 0.24,
      },
    });
  }

  return targets;
}

export async function buildDispersion3DExportResult(
  bundle: ResolvedDispersionBundle,
  request: Dispersion3DExportRequest,
): Promise<Export3DResult> {
  const targets = buildDispersion3DExportTargets(bundle, request);
  const grid = bundle.surfaceGrid;
  return export3DModel({
    targets,
    options: {
      format: request.format,
      filename: request.filename,
      coordinateScale: "si_m",
      materialStyle: "unlit",
      colorMode: "scalar",
      colorPalette: "turbo",
      colorRange: { min: grid.fMinGHz, max: grid.fMaxGHz },
      includeSurface: true,
      includeWireframe: request.includeWireframe,
      provenance: {
        source: "fullmag-analyze-dispersion-3d",
        provenance_badge: bundle.provenanceBadge,
        model: request.material?.model ?? bundle.modelMeta.id,
        coordinate_mode: request.coordinateMode,
        axes:
          request.coordinateMode === "physical"
            ? { x: "k_z [rad/um]", y: "k_y [rad/um]", z: "f [GHz]" }
            : { x: "normalized k_z [-1,1]", y: "normalized k_y [-1,1]", z: "normalized f [-0.55,0.90]" },
        kz_range_rad_per_um: [grid.kzMinRadPerUm, grid.kzMaxRadPerUm],
        ky_range_rad_per_um: [grid.kyMinRadPerUm, grid.kyMaxRadPerUm],
        frequency_range_ghz: [grid.fMinGHz, grid.fMaxGHz],
        f0_ghz: request.f0GHz,
        ...(request.material
          ? {
              Ms_A_per_m: request.material.Ms,
              Aex_J_per_m: request.material.Aex,
              H0_mT: request.material.H0_mT,
              d_nm: request.material.d_nm,
              theta_H_deg: request.material.theta_H_deg,
            }
          : {}),
      },
      signal: request.signal,
    },
  });
}

export async function exportDispersion3DModelFile(
  bundle: ResolvedDispersionBundle,
  request: Dispersion3DExportRequest,
): Promise<Export3DResult> {
  const result = await buildDispersion3DExportResult(bundle, request);
  downloadExport3DResult(result);
  return result;
}

/**
 * Shared Canvas2D painter for both live `Dispersion3DCanvas` and high-DPI (1×/2×/4×)
 * transparent or viewport-matched PNG export.
 */
export function renderDispersion3DToContext(
  ctx: CanvasRenderingContext2D,
  bundle: ResolvedDispersionBundle,
  scene: ProjectedDispersion3DScene,
  width: number,
  height: number,
  palette: ScientificChartPalette,
  options: Dispersion3DRenderOptions,
): void {
  const accentMauve = palette.series[4] ?? palette.accent;
  const tealTone = palette.series[1] ?? palette.live;
  const peachTone = palette.series[3] ?? palette.warning;

  ctx.clearRect(0, 0, width, height);
  if (options.background === "view") {
    ctx.fillStyle = palette.panelBackground;
    ctx.fillRect(0, 0, width, height);
  }

  if (!bundle.analyticVisible && bundle.isAnalyticModel) {
    ctx.fillStyle = palette.textMuted;
    ctx.font = `12px ${palette.fontFamily}`;
    ctx.textAlign = "center";
    ctx.fillText(
      "ANALYTIC MODEL overlay hidden — toggle visibility or load a 2D dispersion dataset",
      width * 0.5,
      height * 0.5,
    );
    return;
  }

  ctx.save();

  // 1. Base plane box & projected base IFCs
  if (options.includeAnnotations) {
    ctx.strokeStyle = palette.borderSubtle;
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(scene.axes.origin.x, scene.axes.origin.y);
    ctx.lineTo(scene.axes.kzEnd.x, scene.axes.kzEnd.y);
    ctx.moveTo(scene.axes.origin.x, scene.axes.origin.y);
    ctx.lineTo(scene.axes.kyEnd.x, scene.axes.kyEnd.y);
    ctx.moveTo(scene.axes.origin.x, scene.axes.origin.y);
    ctx.lineTo(scene.axes.fEnd.x, scene.axes.fEnd.y);
    ctx.stroke();
  }

  if (options.showBaseIfcs) {
    for (const seg of scene.baseIfcSegments) {
      ctx.beginPath();
      ctx.strokeStyle = seg.isActiveF0 ? accentMauve : palette.borderControl;
      ctx.globalAlpha = seg.isActiveF0 ? 0.92 : 0.42;
      ctx.lineWidth = seg.isActiveF0 ? 1.8 : 0.9;
      ctx.moveTo(seg.a.x, seg.a.y);
      ctx.lineTo(seg.b.x, seg.b.y);
      ctx.stroke();
    }
    ctx.globalAlpha = 1;
  }

  // 2. Dashed ROI box on base plane
  if (options.includeAnnotations && scene.roiBoxCorners.length === 4) {
    ctx.setLineDash([4, 3]);
    ctx.strokeStyle = tealTone;
    ctx.lineWidth = 1.25;
    ctx.beginPath();
    ctx.moveTo(scene.roiBoxCorners[0]!.x, scene.roiBoxCorners[0]!.y);
    for (let i = 1; i < 4; i += 1) {
      ctx.lineTo(scene.roiBoxCorners[i]!.x, scene.roiBoxCorners[i]!.y);
    }
    ctx.closePath();
    ctx.stroke();
    ctx.setLineDash([]);
  }

  // 3. Back-to-front Z-sorted surface quads (fundamental + optional secondary branch)
  for (const quad of scene.quads) {
    const [p0, p1, p2, p3] = quad.pts;
    ctx.beginPath();
    ctx.moveTo(p0.x, p0.y);
    ctx.lineTo(p1.x, p1.y);
    ctx.lineTo(p2.x, p2.y);
    ctx.lineTo(p3.x, p3.y);
    ctx.closePath();
    ctx.fillStyle = scientificSurfaceHsl(
      quad.normFreq,
      quad.isPssw ? 0.36 : 0.86,
      palette.theme,
    );
    ctx.fill();
    ctx.strokeStyle = palette.borderSubtle;
    ctx.globalAlpha = quad.isPssw ? 0.25 : 0.22;
    ctx.lineWidth = 0.5;
    ctx.stroke();
    ctx.globalAlpha = 1;
  }

  // 4. f_0 horizontal slicing plane + highlighted iso-frequency contour on surface
  if (options.includeAnnotations && scene.f0PlaneCorners.length === 4) {
    ctx.beginPath();
    ctx.moveTo(scene.f0PlaneCorners[0]!.x, scene.f0PlaneCorners[0]!.y);
    for (let i = 1; i < 4; i += 1) {
      ctx.lineTo(scene.f0PlaneCorners[i]!.x, scene.f0PlaneCorners[i]!.y);
    }
    ctx.closePath();
    ctx.fillStyle = accentMauve;
    ctx.globalAlpha = 0.1;
    ctx.fill();
    ctx.globalAlpha = 0.65;
    ctx.strokeStyle = accentMauve;
    ctx.setLineDash([5, 3]);
    ctx.lineWidth = 1.1;
    ctx.stroke();
    ctx.setLineDash([]);
    ctx.globalAlpha = 1;
  }

  if (options.includeAnnotations) {
    ctx.strokeStyle = accentMauve;
    ctx.lineWidth = 2.0;
    for (const seg of scene.f0SurfaceContour) {
      ctx.beginPath();
      ctx.moveTo(seg.a.x, seg.a.y);
      ctx.lineTo(seg.b.x, seg.b.y);
      ctx.stroke();
    }
  }

  // 5. Projected 1D simulated dispersion points onto surface
  if (scene.overlaid1DPoints.length > 0) {
    ctx.fillStyle = peachTone;
    ctx.strokeStyle = palette.background;
    ctx.lineWidth = 1;
    for (const item of scene.overlaid1DPoints) {
      ctx.beginPath();
      ctx.arc(item.pt.x, item.pt.y, 3.2, 0, Math.PI * 2);
      ctx.fill();
      ctx.stroke();
    }
  }

  // 6. Selected k* marker
  if (options.includeAnnotations && scene.selectedMarker) {
    ctx.beginPath();
    ctx.arc(scene.selectedMarker.x, scene.selectedMarker.y, 5.2, 0, Math.PI * 2);
    ctx.fillStyle = palette.warning;
    ctx.fill();
    ctx.strokeStyle = palette.background;
    ctx.lineWidth = 1.6;
    ctx.stroke();
  }

  // 7. Axis labels (STIX Two Text italic symbols)
  if (options.includeAnnotations) {
    ctx.fillStyle = palette.textSecondary;
    ctx.font = `italic 12px ${palette.symbolFontFamily}`;
    ctx.textAlign = "left";
    ctx.fillText("k_z (BV)", scene.axes.kzEnd.x + 4, scene.axes.kzEnd.y + 4);
    ctx.fillText("k_y (DE)", scene.axes.kyEnd.x + 4, scene.axes.kyEnd.y + 4);
    ctx.fillText("f (GHz)", scene.axes.fEnd.x - 10, scene.axes.fEnd.y - 6);
  }

  // 8. 3D Slab & H_0 Field Gizmo Inset (top-right corner)
  if (options.includeGizmo) {
    const gizmoSize = 68;
    const gx = width - gizmoSize - 10;
    const gy = 10;
    ctx.fillStyle = palette.background;
    ctx.globalAlpha = 0.85;
    ctx.fillRect(gx, gy, gizmoSize, gizmoSize);
    ctx.globalAlpha = 1;
    ctx.strokeStyle = palette.borderControl;
    ctx.lineWidth = 1;
    ctx.strokeRect(gx, gy, gizmoSize, gizmoSize);

    const gizmoCam = {
      azimuthDeg: options.camera.azimuthDeg,
      elevationDeg: options.camera.elevationDeg,
      zoom: 0.92,
    };
    const gp = (x: number, y: number, z: number) => {
      const p = projectNormalized3D(x, y, z, gizmoSize, gizmoSize, gizmoCam);
      return { x: gx + p.x, y: gy + p.y };
    };
    const slabTop = [
      gp(-0.85, -0.55, 0.12),
      gp(0.85, -0.55, 0.12),
      gp(0.85, 0.55, 0.12),
      gp(-0.85, 0.55, 0.12),
    ];
    ctx.beginPath();
    ctx.moveTo(slabTop[0]!.x, slabTop[0]!.y);
    for (let i = 1; i < 4; i += 1) ctx.lineTo(slabTop[i]!.x, slabTop[i]!.y);
    ctx.closePath();
    ctx.fillStyle = palette.accent;
    ctx.globalAlpha = 0.24;
    ctx.fill();
    ctx.globalAlpha = 0.85;
    ctx.strokeStyle = palette.accent;
    ctx.lineWidth = 1;
    ctx.stroke();
    ctx.globalAlpha = 1;

    const thetaRad = (options.thetaHDeg * Math.PI) / 180;
    const hStart = gp(0, 0, 0.12);
    const hEnd = gp(0.9 * Math.cos(thetaRad), 0, 0.12 + 0.9 * Math.sin(thetaRad));
    ctx.beginPath();
    ctx.strokeStyle = palette.danger;
    ctx.lineWidth = 1.8;
    ctx.moveTo(hStart.x, hStart.y);
    ctx.lineTo(hEnd.x, hEnd.y);
    ctx.stroke();
    ctx.fillStyle = palette.danger;
    ctx.font = `italic 10px ${palette.symbolFontFamily}`;
    ctx.fillText("H₀", hEnd.x + 2, hEnd.y - 2);
  }

  // 9. Frequency colorbar legend badge for exported PNG annotations
  if (options.includeColorbar && options.includeAnnotations) {
    const barW = Math.min(180, Math.max(100, width * 0.28));
    const barH = 10;
    const boxPad = 8;
    const boxW = barW + boxPad * 2;
    const boxH = 38;
    const bx = 10;
    const by = height - boxH - 10;

    ctx.fillStyle = palette.background;
    ctx.globalAlpha = 0.88;
    ctx.fillRect(bx, by, boxW, boxH);
    ctx.globalAlpha = 1;
    ctx.strokeStyle = palette.borderControl;
    ctx.lineWidth = 1;
    ctx.strokeRect(bx, by, boxW, boxH);

    const grad = ctx.createLinearGradient(bx + boxPad, 0, bx + boxPad + barW, 0);
    for (let s = 0; s <= 10; s += 1) {
      const t = s / 10;
      grad.addColorStop(t, scientificSurfaceHsl(t, 1, palette.theme));
    }
    ctx.fillStyle = grad;
    ctx.fillRect(bx + boxPad, by + 6, barW, barH);
    ctx.strokeStyle = palette.borderSubtle;
    ctx.strokeRect(bx + boxPad, by + 6, barW, barH);

    ctx.fillStyle = palette.textSecondary;
    ctx.font = `10px ${palette.fontFamily}`;
    ctx.textBaseline = "top";
    ctx.textAlign = "left";
    ctx.fillText(formatScientificNumber(bundle.fMinGHz, 1, "GHz"), bx + boxPad, by + 20);
    ctx.textAlign = "right";
    ctx.fillText(formatScientificNumber(bundle.fMaxGHz, 1, "GHz"), bx + boxPad + barW, by + 20);
  }

  ctx.restore();
}

export async function renderDispersion3DPngBlob(params: {
  readonly bundle: ResolvedDispersionBundle;
  readonly cssWidth: number;
  readonly cssHeight: number;
  readonly camera: Dispersion3DCamera;
  readonly showPssw: boolean;
  readonly showBaseIfcs: boolean;
  readonly f0GHz: number;
  readonly selectedPoint: DispersionSelectedPoint | null;
  readonly thetaHDeg: number;
  readonly themeAnchor: HTMLElement | null;
  readonly pngOptions: Pick<
    PlotPngExportOptions,
    "background" | "scale" | "annotations" | "orientationGizmo"
  >;
}): Promise<Blob> {
  const { width, height } = resolvePlotPngDimensions(
    params.cssWidth,
    params.cssHeight,
    params.pngOptions.scale,
  );
  const doc = params.themeAnchor?.ownerDocument ?? document;
  const offscreen = doc.createElement("canvas");
  offscreen.width = width;
  offscreen.height = height;
  const ctx = offscreen.getContext("2d");
  if (!ctx) {
    throw new Error("PNG export failed: could not allocate 2D rendering context.");
  }
  const scaleX = width / params.cssWidth;
  const scaleY = height / params.cssHeight;
  ctx.setTransform(scaleX, 0, 0, scaleY, 0, 0);

  const palette = resolveScientificChartPalette(params.themeAnchor);
  const scene = buildDispersion3DScene(
    params.bundle,
    params.cssWidth,
    params.cssHeight,
    params.camera,
    {
      showPssw: params.showPssw,
      showBaseIfcs: params.showBaseIfcs,
      f0GHz: params.f0GHz,
      selectedPoint: params.selectedPoint,
    },
  );
  renderDispersion3DToContext(
    ctx,
    params.bundle,
    scene,
    params.cssWidth,
    params.cssHeight,
    palette,
    {
      background: params.pngOptions.background,
      showBaseIfcs: params.showBaseIfcs,
      includeAnnotations: params.pngOptions.annotations,
      includeGizmo: params.pngOptions.orientationGizmo,
      includeColorbar: true,
      camera: params.camera,
      thetaHDeg: params.thetaHDeg,
    },
  );
  return canvasToPngBlob(offscreen);
}

export async function exportDispersion3DPngFile(params: {
  readonly bundle: ResolvedDispersionBundle;
  readonly cssWidth: number;
  readonly cssHeight: number;
  readonly camera: Dispersion3DCamera;
  readonly showPssw: boolean;
  readonly showBaseIfcs: boolean;
  readonly f0GHz: number;
  readonly selectedPoint: DispersionSelectedPoint | null;
  readonly thetaHDeg: number;
  readonly themeAnchor: HTMLElement | null;
  readonly pngOptions: PlotPngExportOptions;
}): Promise<void> {
  const blob = await renderDispersion3DPngBlob(params);
  downloadBlob(
    blob,
    resolvePlotPngFilename(
      params.pngOptions.filename,
      suggestedDispersionFilenameStem(params.bundle, "3d"),
    ),
  );
}

export interface Ifc2DRenderOptions {
  readonly background: PlotPngBackground;
  readonly showVgArrows: boolean;
  readonly showCaustics: boolean;
  readonly showDmiGhost: boolean;
  readonly selectedPoint: DispersionSelectedPoint | null;
  readonly includeAnnotations: boolean;
}

/**
 * Shared Canvas2D painter for both live `Ifc2DCanvas` and high-DPI (1×/2×/4×) PNG export.
 */
export function renderIfc2DToContext(
  ctx: CanvasRenderingContext2D,
  bundle: ResolvedDispersionBundle,
  width: number,
  height: number,
  palette: ScientificChartPalette,
  options: Ifc2DRenderOptions,
): void {
  const pad = { left: 54, right: 16, top: 16, bottom: 34 };
  const plotW = Math.max(40, width - pad.left - pad.right);
  const plotH = Math.max(40, height - pad.top - pad.bottom);

  const grid = bundle.ifcGrid;
  const kzSpan = Math.max(1e-6, grid.kzMaxRadPerUm - grid.kzMinRadPerUm);
  const kySpan = Math.max(1e-6, grid.kyMaxRadPerUm - grid.kyMinRadPerUm);
  const scaleX = plotW / kzSpan;
  const scaleY = plotH / kySpan;

  const toCanvasX = (kz: number) => pad.left + ((kz - grid.kzMinRadPerUm) / kzSpan) * plotW;
  const toCanvasY = (ky: number) => pad.top + (1 - (ky - grid.kyMinRadPerUm) / kySpan) * plotH;

  const accentMauve = palette.series[4] ?? palette.accent;
  const tealTone = palette.series[1] ?? palette.live;
  const peachTone = palette.series[3] ?? palette.warning;
  const skyTone = palette.series[7] ?? palette.info;

  ctx.clearRect(0, 0, width, height);
  if (options.background === "view") {
    ctx.fillStyle = palette.panelBackground;
    ctx.fillRect(0, 0, width, height);
  }

  if (!bundle.analyticVisible && bundle.isAnalyticModel) {
    ctx.fillStyle = palette.textMuted;
    ctx.font = `12px ${palette.fontFamily}`;
    ctx.textAlign = "center";
    ctx.fillText("ANALYTIC MODEL IFC hidden", width * 0.5, height * 0.5);
    return;
  }

  ctx.strokeStyle = palette.borderSubtle;
  ctx.lineWidth = 1;
  ctx.strokeRect(pad.left, pad.top, plotW, plotH);

  ctx.save();
  ctx.beginPath();
  ctx.rect(pad.left, pad.top, plotW, plotH);
  ctx.clip();

  const zeroX = toCanvasX(0);
  const zeroY = toCanvasY(0);
  ctx.setLineDash([3, 3]);
  ctx.beginPath();
  if (zeroX >= pad.left && zeroX <= pad.left + plotW) {
    ctx.moveTo(zeroX, pad.top);
    ctx.lineTo(zeroX, pad.top + plotH);
  }
  if (zeroY >= pad.top && zeroY <= pad.top + plotH) {
    ctx.moveTo(pad.left, zeroY);
    ctx.lineTo(pad.left + plotW, zeroY);
  }
  ctx.stroke();
  ctx.setLineDash([]);

  for (const contour of bundle.contours) {
    ctx.beginPath();
    ctx.strokeStyle = palette.borderControl;
    ctx.globalAlpha = 0.45;
    ctx.lineWidth = 0.9;
    for (const seg of contour.segments) {
      ctx.moveTo(toCanvasX(seg.a[0]), toCanvasY(seg.a[1]));
      ctx.lineTo(toCanvasX(seg.b[0]), toCanvasY(seg.b[1]));
    }
    ctx.stroke();
  }
  ctx.globalAlpha = 1;

  if (options.showDmiGhost && bundle.nonReciprocity.maxAbsShiftGHz > 1e-3) {
    ctx.beginPath();
    ctx.strokeStyle = skyTone;
    ctx.setLineDash([4, 3]);
    ctx.lineWidth = 1.4;
    for (const seg of bundle.activeF0Contour.segments) {
      ctx.moveTo(toCanvasX(-seg.a[0]), toCanvasY(-seg.a[1]));
      ctx.lineTo(toCanvasX(-seg.b[0]), toCanvasY(-seg.b[1]));
    }
    ctx.stroke();
    ctx.setLineDash([]);
  }

  ctx.beginPath();
  ctx.strokeStyle = accentMauve;
  ctx.lineWidth = 2.1;
  for (const seg of bundle.activeF0Contour.segments) {
    ctx.moveTo(toCanvasX(seg.a[0]), toCanvasY(seg.a[1]));
    ctx.lineTo(toCanvasX(seg.b[0]), toCanvasY(seg.b[1]));
  }
  ctx.stroke();

  if (options.showVgArrows && bundle.activeF0Contour.segments.length > 0) {
    const segs = bundle.activeF0Contour.segments;
    const stride = Math.max(1, Math.floor(segs.length / 18));
    ctx.strokeStyle = tealTone;
    ctx.fillStyle = tealTone;
    ctx.lineWidth = 1.3;
    for (let i = 0; i < segs.length; i += stride) {
      const seg = segs[i]!;
      const kz = 0.5 * (seg.a[0] + seg.b[0]);
      const ky = 0.5 * (seg.a[1] + seg.b[1]);
      const grad = evalGridGradAndVg(grid, kz, ky);
      if (!Number.isFinite(grad.vgMagKmPerS) || grad.vgMagKmPerS < 0.05) continue;
      const nx = grad.vgZKmPerS / scaleX;
      const ny = -grad.vgYKmPerS / scaleY;
      const nMag = Math.hypot(nx, ny);
      if (nMag < 1e-12) continue;
      const ux = nx / nMag;
      const uy = ny / nMag;
      const len = Math.min(22, 10 + grad.vgMagKmPerS * 1.4);
      const sx = toCanvasX(kz);
      const sy = toCanvasY(ky);
      const ex = sx + ux * len;
      const ey = sy + uy * len;
      ctx.beginPath();
      ctx.moveTo(sx, sy);
      ctx.lineTo(ex, ey);
      ctx.stroke();
      const head = 4.5;
      const ang = Math.atan2(ey - sy, ex - sx);
      ctx.beginPath();
      ctx.moveTo(ex, ey);
      ctx.lineTo(ex - head * Math.cos(ang - 0.5), ey - head * Math.sin(ang - 0.5));
      ctx.lineTo(ex - head * Math.cos(ang + 0.5), ey - head * Math.sin(ang + 0.5));
      ctx.closePath();
      ctx.fill();
    }
  }

  if (options.showCaustics && !bundle.caustics.isIsotropic && bundle.caustics.inflections.length > 0) {
    if (bundle.caustics.meanConeHalfAngleDeg != null) {
      const thetaRad = (bundle.caustics.meanConeHalfAngleDeg * Math.PI) / 180;
      const rayLen = Math.hypot(plotW, plotH) * 0.45;
      ctx.strokeStyle = peachTone;
      ctx.globalAlpha = 0.48;
      ctx.setLineDash([4, 4]);
      ctx.lineWidth = 1.2;
      for (const sign of [-1, 1]) {
        const rx = Math.cos(sign * thetaRad) / scaleX;
        const ry = -Math.sin(sign * thetaRad) / scaleY;
        const rMag = Math.hypot(rx, ry) || 1;
        const dx = (rx / rMag) * rayLen;
        const dy = (ry / rMag) * rayLen;
        ctx.beginPath();
        ctx.moveTo(zeroX - dx, zeroY - dy);
        ctx.lineTo(zeroX + dx, zeroY + dy);
        ctx.stroke();
      }
      ctx.setLineDash([]);
      ctx.globalAlpha = 1;
    }

    for (const pt of bundle.caustics.inflections) {
      const cx = toCanvasX(pt.kzRadPerUm);
      const cy = toCanvasY(pt.kyRadPerUm);
      ctx.beginPath();
      ctx.arc(cx, cy, 4.4, 0, Math.PI * 2);
      ctx.fillStyle = peachTone;
      ctx.fill();
      ctx.strokeStyle = palette.background;
      ctx.lineWidth = 1.3;
      ctx.stroke();
    }
  }

  if (options.selectedPoint) {
    const mx = toCanvasX(options.selectedPoint.kzRadPerUm);
    const my = toCanvasY(options.selectedPoint.kyRadPerUm);
    if (mx >= pad.left && mx <= pad.left + plotW && my >= pad.top && my <= pad.top + plotH) {
      ctx.beginPath();
      ctx.arc(mx, my, 5.2, 0, Math.PI * 2);
      ctx.fillStyle = palette.warning;
      ctx.fill();
      ctx.strokeStyle = palette.background;
      ctx.lineWidth = 1.6;
      ctx.stroke();
    }
  }

  ctx.restore();

  if (options.includeAnnotations) {
    ctx.fillStyle = palette.textMuted;
    ctx.font = `11px ${palette.fontFamily}`;
    ctx.textAlign = "center";
    ctx.fillText(formatScientificNumber(grid.kzMinRadPerUm, 1), pad.left, height - 14);
    ctx.fillText("0", zeroX, height - 14);
    ctx.fillText(formatScientificNumber(grid.kzMaxRadPerUm, 1), pad.left + plotW, height - 14);
    ctx.font = `italic 11px ${palette.symbolFontFamily}`;
    ctx.fillText("k_z (rad/μm)", pad.left + plotW * 0.5, height - 3);

    ctx.save();
    ctx.translate(12, pad.top + plotH * 0.5);
    ctx.rotate(-Math.PI / 2);
    ctx.textAlign = "center";
    ctx.font = `italic 11px ${palette.symbolFontFamily}`;
    ctx.fillStyle = palette.textMuted;
    ctx.fillText("k_y (rad/μm)", 0, 0);
    ctx.restore();

    ctx.textAlign = "right";
    ctx.font = `11px ${palette.fontFamily}`;
    ctx.fillText(formatScientificNumber(grid.kyMaxRadPerUm, 1), pad.left - 5, pad.top + 8);
    ctx.fillText("0", pad.left - 5, zeroY + 4);
    ctx.fillText(formatScientificNumber(grid.kyMinRadPerUm, 1), pad.left - 5, pad.top + plotH);
  }
}

export async function exportIfc2DPngFile(params: {
  readonly bundle: ResolvedDispersionBundle;
  readonly cssWidth: number;
  readonly cssHeight: number;
  readonly showVgArrows: boolean;
  readonly showCaustics: boolean;
  readonly showDmiGhost: boolean;
  readonly selectedPoint: DispersionSelectedPoint | null;
  readonly themeAnchor: HTMLElement | null;
  readonly pngOptions: PlotPngExportOptions;
}): Promise<void> {
  const { width, height } = resolvePlotPngDimensions(
    params.cssWidth,
    params.cssHeight,
    params.pngOptions.scale,
  );
  const doc = params.themeAnchor?.ownerDocument ?? document;
  const offscreen = doc.createElement("canvas");
  offscreen.width = width;
  offscreen.height = height;
  const ctx = offscreen.getContext("2d");
  if (!ctx) {
    throw new Error("PNG export failed: could not allocate 2D rendering context.");
  }
  const scaleX = width / params.cssWidth;
  const scaleY = height / params.cssHeight;
  ctx.setTransform(scaleX, 0, 0, scaleY, 0, 0);

  const palette = resolveScientificChartPalette(params.themeAnchor);
  renderIfc2DToContext(ctx, params.bundle, params.cssWidth, params.cssHeight, palette, {
    background: params.pngOptions.background,
    showVgArrows: params.showVgArrows,
    showCaustics: params.showCaustics,
    showDmiGhost: params.showDmiGhost,
    selectedPoint: params.selectedPoint,
    includeAnnotations: params.pngOptions.annotations,
  });
  const blob = await canvasToPngBlob(offscreen);
  downloadBlob(
    blob,
    resolvePlotPngFilename(
      params.pngOptions.filename,
      suggestedDispersionFilenameStem(params.bundle, "ifc-2d"),
    ),
  );
}

