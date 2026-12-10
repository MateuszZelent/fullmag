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
  type Export3DPlotAnnotations,
  type Export3DResult,
  type Export3DSurfaceGeometryTargetInput,
  type Export3DTargetInput,
  type PlotPngBackground,
  type PlotPngExportOptions,
} from "@/shared/export-3d";

import {
  buildDispersion3DScene,
  projectDispersion3DSimulatedPoint,
  resolveDispersion3DDisplayDomain,
  formatScientificNumber,
  projectNormalized3D,
  scientificSurfaceHsl,
  type Dispersion1DSimulatedPoint,
  type Dispersion3DCamera,
  type Dispersion3DDisplayDomain,
  type DispersionMaterialConfig,
  type DispersionSelectedPoint,
  type Projected2DPoint,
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
  readonly includeSimulatedPoints?: boolean;
  readonly fitSimulatedPoints?: boolean;
  readonly f0GHz: number;
}

export interface Dispersion3DExportRequest extends Dispersion3DExportMeshOptions {
  readonly format: Export3DFormat;
  readonly filename: string;
  /** Embed solid 3D axes, bounding cage, tick labels, colorbar & title banner (PPTX-ready GLB/glTF). */
  readonly includeAxesAndHud?: boolean;
  /** Label card styling for exported 3D plot annotations ("light" for white PPTX slides, "dark" for dark slides). */
  readonly labelTheme?: "light" | "dark";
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
const SIM_POINT_RGB: readonly [number, number, number] = [0.96, 0.68, 0.42];

function buildSimulatedPointOctahedraTarget(
  points: readonly Dispersion1DSimulatedPoint[],
  domain: Dispersion3DDisplayDomain,
  bounds: {
    readonly kzMin: number;
    readonly kzSpan: number;
    readonly kyMin: number;
    readonly kySpan: number;
    readonly fMin: number;
    readonly fSpan: number;
  },
  coordinateMode: Dispersion3DCoordinateMode,
): Export3DSurfaceGeometryTargetInput | null {
  const rx = coordinateMode === "physical" ? bounds.kzSpan * 0.014 : 0.028;
  const ry = coordinateMode === "physical" ? bounds.kySpan * 0.014 : 0.028;
  const rz = coordinateMode === "physical" ? bounds.fSpan * 0.018 : 0.026;

  const positions: number[] = [];
  const indices: number[] = [];
  for (const pt of points) {
    const [kz, ky] = projectDispersion3DSimulatedPoint(pt, domain);
    if (![kz, ky, pt.freqGHz].every(Number.isFinite)) continue;
    if (
      kz < bounds.kzMin - 1e-6 ||
      kz > bounds.kzMin + bounds.kzSpan + 1e-6 ||
      ky < bounds.kyMin - 1e-6 ||
      ky > bounds.kyMin + bounds.kySpan + 1e-6 ||
      pt.freqGHz < bounds.fMin ||
      pt.freqGHz > bounds.fMin + bounds.fSpan
    ) {
      continue;
    }
    const cx =
      coordinateMode === "physical"
        ? kz
        : ((kz - bounds.kzMin) / bounds.kzSpan) * 2 - 1;
    const cy =
      coordinateMode === "physical"
        ? ky
        : ((ky - bounds.kyMin) / bounds.kySpan) * 2 - 1;
    const cz =
      coordinateMode === "physical"
        ? pt.freqGHz
        : ((pt.freqGHz - bounds.fMin) / bounds.fSpan) * 1.45 - 0.55;

    const base = positions.length / 3;
    positions.push(
      cx + rx, cy, cz,
      cx - rx, cy, cz,
      cx, cy + ry, cz,
      cx, cy - ry, cz,
      cx, cy, cz + rz,
      cx, cy, cz - rz,
    );
    indices.push(
      base + 4, base + 0, base + 2,
      base + 4, base + 2, base + 1,
      base + 4, base + 1, base + 3,
      base + 4, base + 3, base + 0,
      base + 5, base + 2, base + 0,
      base + 5, base + 1, base + 2,
      base + 5, base + 3, base + 1,
      base + 5, base + 0, base + 3,
    );
  }
  if (positions.length === 0) return null;
  return {
    kind: "surface_geometry",
    id: "dispersion-1d-sim-points",
    name: "simulated_1d_ridge_points",
    positionsM: Float32Array.from(positions),
    indices: Uint32Array.from(indices),
    appearance: {
      colorMode: "monochrome",
      monochromeColor: SIM_POINT_RGB,
      includeSurface: true,
      includeWireframe: false,
      opacity: 1,
    },
  };
}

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
    readonly displayDomain?: Dispersion3DDisplayDomain;
    readonly pointCount?: number;
  },
): Dispersion3DMeshSummary {
  const grid = bundle.surfaceGrid;
  const domain = options.displayDomain ?? resolveDispersion3DDisplayDomain(bundle, {
    showPssw: options.includeSecondaryBranch,
    showSimulatedPoints: false,
  });
  const pointCount = options.pointCount ?? 0;
  const baseVerts = domain.showSurface ? grid.nKz * grid.nKy : 0;
  const baseTris = domain.showSurface ? Math.max(0, grid.nKz - 1) * Math.max(0, grid.nKy - 1) * 2 : 0;
  const hasSecondaryBranch = Boolean(
    domain.showSurface && grid.psswFreqGHz && grid.psswFreqGHz.length === baseVerts,
  );
  const secondaryActive = hasSecondaryBranch && options.includeSecondaryBranch;
  const includeF0Plane = domain.showSurface && options.includeF0Plane;
  const vertexCount = baseVerts + (secondaryActive ? baseVerts : 0) + (includeF0Plane ? 4 : 0) + pointCount * 6;
  const triangleCount = baseTris + (secondaryActive ? baseTris : 0) + (includeF0Plane ? 2 : 0) + pointCount * 8;
  const geometryLabel = domain.showSurface ? `${grid.nKz}×${grid.nKy} grid` : `${pointCount} simulation points`;

  return {
    vertexCount,
    triangleCount,
    hasSecondaryBranch,
    suggestedFilenameStem: suggestedDispersionFilenameStem(bundle, "3d", options.material),
    summaryMeta: `${geometryLabel} · ${vertexCount.toLocaleString()} vertices · ${triangleCount.toLocaleString()} triangles · f ∈ [${domain.fMin.toFixed(2)}, ${domain.fMax.toFixed(2)}] GHz`,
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
  const domain = getDispersion3DExportDomain(bundle, options);
  const fMin = domain.fMin;
  const fSpan = domain.fMax - fMin;
  const bounds = {
    kzMin: domain.kMin,
    kzSpan: domain.kMax - domain.kMin,
    kyMin: domain.kyMin,
    kySpan: domain.kyMax - domain.kyMin,
    fMin,
    fSpan,
  };

  const targets: Export3DSurfaceGeometryTargetInput[] = [];
  if (domain.showSurface) {
    const primaryMesh = triangulateSurfaceGrid(
      grid.kzAxisRadPerUm,
      grid.kyAxisRadPerUm,
      grid.freqGHz,
      nKz,
      nKy,
      bounds,
      options.coordinateMode,
    );

    targets.push({
      kind: "surface_geometry",
      id: "dispersion-primary",
      name: domain.firstAxis === "k_x" ? "dispersion_f_kx_ky" : "dispersion_f_kz_ky",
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
        colorRange: { min: fMin, max: domain.fMax },
        includeSurface: true,
        includeWireframe: options.includeWireframe,
        opacity: 1,
      },
    });
  }

  if (
    domain.showSurface && options.includeSecondaryBranch &&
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
        colorRange: { min: fMin, max: domain.fMax },
        includeSurface: true,
        includeWireframe: options.includeWireframe,
        opacity: 0.58,
      },
    });
  }

  if (domain.showSurface && options.includeF0Plane && Number.isFinite(options.f0GHz)) {
    const zVal =
      options.coordinateMode === "physical"
        ? options.f0GHz
        : ((options.f0GHz - fMin) / fSpan) * 1.45 - 0.55;
    const x0 = options.coordinateMode === "physical" ? domain.kMin : -1;
    const x1 = options.coordinateMode === "physical" ? domain.kMax : 1;
    const y0 = options.coordinateMode === "physical" ? domain.kyMin : -1;
    const y1 = options.coordinateMode === "physical" ? domain.kyMax : 1;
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

  if (options.includeSimulatedPoints && bundle.simulated1DPoints.length > 0) {
    const simTarget = buildSimulatedPointOctahedraTarget(
      bundle.simulated1DPoints,
      domain,
      bounds,
      options.coordinateMode,
    );
    if (simTarget) {
      targets.push(simTarget);
    }
  }

  return targets;
}

function getDispersion3DExportDomain(
  bundle: ResolvedDispersionBundle,
  options: Dispersion3DExportMeshOptions,
): Dispersion3DDisplayDomain {
  return resolveDispersion3DDisplayDomain(bundle, {
    showPssw: options.includeSecondaryBranch,
    showSimulatedPoints: options.includeSimulatedPoints ?? false,
    fitSimulatedPoints: options.fitSimulatedPoints,
  });
}

function buildDispersion3DPlotAnnotations(
  bundle: ResolvedDispersionBundle,
  request: Dispersion3DExportRequest,
): Export3DPlotAnnotations {
  const domain = getDispersion3DExportDomain(bundle, request);
  const mat = request.material ?? bundle.material;
  const xLabel = `${domain.firstAxis} (rad/μm)`;
  const yLabel = "k_y (rad/μm)";

  const boxMin: readonly [number, number, number] =
    request.coordinateMode === "physical"
      ? [domain.kMin, domain.kyMin, domain.fMin]
      : [-1, -1, -0.55];
  const boxMax: readonly [number, number, number] =
    request.coordinateMode === "physical"
      ? [domain.kMax, domain.kyMax, domain.fMax]
      : [1, 1, 0.9];

  const subtitleParts = [
    `M_s=${Math.round(mat.Ms / 1e3)} kA/m`,
    `A_ex=${Number((mat.Aex * 1e12).toFixed(1))} pJ/m`,
    `μ₀H₀=${Number(mat.H0_mT.toFixed(1))} mT`,
    `d=${Number(mat.d_nm.toFixed(1))} nm`,
  ];
  if (mat.waveguideWidthNm != null && mat.waveguideWidthNm > 0) {
    subtitleParts.push(`w=${Math.round(mat.waveguideWidthNm)} nm`);
  }

  return {
    boxMin,
    boxMax,
    xAxis: {
      label: xLabel,
      domainRange: [domain.kMin, domain.kMax],
    },
    yAxis: {
      label: yLabel,
      domainRange: [domain.kyMin, domain.kyMax],
    },
    zAxis: {
      label: "f (GHz)",
      domainRange: [domain.fMin, domain.fMax],
    },
    colorbar: {
      title: "f (GHz)",
      min: domain.fMin,
      max: domain.fMax,
      unit: "GHz",
      palette: "turbo",
      highlightValue: request.f0GHz,
    },
    headerTitle: `f(${domain.firstAxis}, k_y) · ${bundle.provenanceBadge}`,
    headerSubtitle: domain.showSurface && bundle.isAnalyticModel ? subtitleParts.join(" · ") : "",
    labelTheme: request.labelTheme ?? "light",
  };
}

export async function buildDispersion3DExportResult(
  bundle: ResolvedDispersionBundle,
  request: Dispersion3DExportRequest,
): Promise<Export3DResult> {
  const targets = buildDispersion3DExportTargets(bundle, request);
  const domain = getDispersion3DExportDomain(bundle, request);
  const wantPlotAnnotations =
    Boolean(request.includeAxesAndHud) &&
    (request.format === "glb" || request.format === "gltf");
  return export3DModel({
    targets,
    options: {
      format: request.format,
      filename: request.filename,
      coordinateScale: "si_m",
      materialStyle: "unlit",
      colorMode: "scalar",
      colorPalette: "turbo",
      colorRange: { min: domain.fMin, max: domain.fMax },
      includeSurface: true,
      includeWireframe: request.includeWireframe,
      plotAnnotations: wantPlotAnnotations
        ? buildDispersion3DPlotAnnotations(bundle, request)
        : null,
      provenance: {
        source: "fullmag-analyze-dispersion-3d",
        provenance_badge: bundle.provenanceBadge,
        model: request.material?.model ?? bundle.modelMeta.id,
        coordinate_mode: request.coordinateMode,
        axes:
          request.coordinateMode === "physical"
            ? {
                x: `${domain.firstAxis} [rad/um]`,
                y: "k_y [rad/um]",
                z: "f [GHz]",
              }
            : {
                x: `normalized ${domain.firstAxis} [-1,1]`,
                y: "normalized k_y [-1,1]",
                z: "normalized f [-0.55,0.90]",
              },
        first_axis_range_rad_per_um: [domain.kMin, domain.kMax],
        ...(domain.firstAxis === "k_z" ? { kz_range_rad_per_um: [domain.kMin, domain.kMax] } : {}),
        reference_azimuth_deg: domain.referenceAzimuthDeg,
        ky_range_rad_per_um: [domain.kyMin, domain.kyMax],
        frequency_range_ghz: [domain.fMin, domain.fMax],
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

function drawHudCard(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  fill: string,
  stroke: string,
  alpha = 0.88,
  radius = 6,
): void {
  ctx.save();
  ctx.globalAlpha = alpha;
  ctx.fillStyle = fill;
  if (typeof ctx.roundRect === "function") {
    ctx.beginPath();
    ctx.roundRect(x, y, w, h, radius);
    ctx.fill();
    ctx.globalAlpha = 1;
    ctx.strokeStyle = stroke;
    ctx.lineWidth = 1;
    ctx.stroke();
  } else {
    ctx.fillRect(x, y, w, h);
    ctx.globalAlpha = 1;
    ctx.strokeStyle = stroke;
    ctx.lineWidth = 1;
    ctx.strokeRect(x, y, w, h);
  }
  ctx.restore();
}

function safeMeasureText(
  ctx: CanvasRenderingContext2D,
  text: string,
  fallbackPxPerChar = 6.0,
): number {
  if (typeof ctx.measureText === "function") {
    const m = ctx.measureText(text);
    if (m && Number.isFinite(m.width)) return m.width;
  }
  return text.length * fallbackPxPerChar;
}

function drawAxisArrowHead(
  ctx: CanvasRenderingContext2D,
  from: Projected2DPoint,
  to: Projected2DPoint,
  color: string,
  headLen = 7,
  headWidth = 3.5,
): void {
  const dx = to.x - from.x;
  const dy = to.y - from.y;
  const len = Math.hypot(dx, dy);
  if (len < 1e-3) return;
  const ux = dx / len;
  const uy = dy / len;
  const px = -uy;
  const py = ux;
  ctx.save();
  ctx.fillStyle = color;
  ctx.beginPath();
  ctx.moveTo(to.x, to.y);
  ctx.lineTo(to.x - ux * headLen + px * headWidth, to.y - uy * headLen + py * headWidth);
  ctx.lineTo(to.x - ux * headLen - px * headWidth, to.y - uy * headLen - py * headWidth);
  ctx.closePath();
  ctx.fill();
  ctx.restore();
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
  const axisXColor = palette.danger;
  const axisYColor = tealTone;
  const axisZColor = palette.series[7] ?? palette.info;

  ctx.clearRect(0, 0, width, height);
  if (options.background === "view") {
    ctx.fillStyle = palette.panelBackground;
    ctx.fillRect(0, 0, width, height);
  }

  if (scene.quads.length === 0 && scene.overlaid1DPoints.length === 0) {
    ctx.fillStyle = palette.textMuted;
    ctx.font = `12px ${palette.fontFamily}`;
    ctx.textAlign = "center";
    ctx.fillText(
      "No visible dispersion layer",
      width * 0.5,
      height * 0.5,
    );
    return;
  }

  ctx.save();

  // 1. 3D Bounding Box Cage & Back-Wall Scientific Grid (behind surface)
  if (options.includeAnnotations) {
    ctx.save();
    ctx.strokeStyle = palette.borderSubtle;
    ctx.globalAlpha = 0.45;
    ctx.lineWidth = 0.85;
    ctx.setLineDash([2, 3]);
    ctx.beginPath();
    for (const seg of scene.cage.backGridSegments) {
      ctx.moveTo(seg.a.x, seg.a.y);
      ctx.lineTo(seg.b.x, seg.b.y);
    }
    ctx.stroke();
    ctx.setLineDash([]);

    ctx.strokeStyle = palette.borderControl;
    ctx.globalAlpha = 0.6;
    ctx.lineWidth = 1;
    ctx.beginPath();
    for (const edge of scene.cage.backEdges) {
      ctx.moveTo(edge.a.x, edge.a.y);
      ctx.lineTo(edge.b.x, edge.b.y);
    }
    ctx.stroke();
    ctx.restore();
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

  // 5. Projected in-bounds 1D simulated dispersion points onto surface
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

  // 7. Color-coded 3D Axes, Arrowheads, Numeric Tick Marks & Axis Titles (in front of surface)
  if (options.includeAnnotations) {
    const axis1Label = `${scene.domain.firstAxis} (rad/μm)`;
    const axis2Label = "k_y (rad/μm)";

    const drawAxisWithTicks = (
      axis: ProjectedDispersion3DScene["cage"]["kzAxis"],
      color: string,
      title: string,
      isVertical = false,
    ) => {
      ctx.save();
      ctx.strokeStyle = color;
      ctx.lineWidth = 1.6;
      ctx.beginPath();
      ctx.moveTo(axis.start.x, axis.start.y);
      ctx.lineTo(axis.end.x, axis.end.y);
      ctx.stroke();
      drawAxisArrowHead(ctx, axis.start, axis.end, color);

      // Tick notches & numeric values
      ctx.font = `10px ${palette.monoFontFamily}`;
      ctx.textBaseline = "middle";
      for (const tick of axis.ticks) {
        ctx.strokeStyle = color;
        ctx.lineWidth = 1.1;
        ctx.beginPath();
        ctx.moveTo(tick.anchor.x, tick.anchor.y);
        ctx.lineTo(tick.tickEnd.x, tick.tickEnd.y);
        ctx.stroke();

        ctx.fillStyle = palette.textSecondary;
        const align = isVertical
          ? tick.labelPos.x <= tick.anchor.x
            ? "right"
            : "left"
          : "center";
        ctx.textAlign = align;
        const lx =
          align === "right"
            ? Math.max(34, tick.labelPos.x)
            : align === "left"
              ? Math.min(width - 34, tick.labelPos.x)
              : Math.max(18, Math.min(width - 18, tick.labelPos.x));
        const ly = Math.max(12, Math.min(height - 12, tick.labelPos.y));
        ctx.fillText(tick.label, lx, ly);
      }

      // Axis title with physical units
      ctx.fillStyle = color;
      ctx.font = `italic 600 11px ${palette.symbolFontFamily}`;
      ctx.textAlign = isVertical ? "center" : "center";
      ctx.textBaseline = "middle";
      const tx = Math.max(42, Math.min(width - 42, axis.titlePos.x));
      const ty = Math.max(14, Math.min(height - 14, axis.titlePos.y));
      ctx.fillText(title, tx, ty);
      ctx.restore();
    };

    drawAxisWithTicks(scene.cage.kzAxis, axisXColor, axis1Label, false);
    drawAxisWithTicks(scene.cage.kyAxis, axisYColor, axis2Label, false);
    drawAxisWithTicks(scene.cage.fAxis, axisZColor, "f (GHz)", true);

    // 7b. Top-left Scientific Telemetry HUD Badge (model, material, camera, 1D sim range hint)
    const mat = bundle.material;
    const wgSuffix =
      mat.waveguideWidthNm != null && mat.waveguideWidthNm > 0
        ? ` · w=${Math.round(mat.waveguideWidthNm)} nm`
        : "";
    const line1 = scene.domain.showSurface && bundle.isAnalyticModel
      ? `${bundle.modelMeta.shortName} model · d=${formatScientificNumber(mat.d_nm, 1)} nm · μ₀H₀=${formatScientificNumber(mat.H0_mT, 0)} mT${wgSuffix}`
      : bundle.provenanceBadge;
    const line2 =
      scene.clipped1DPointCount > 0
        ? `Az ${Math.round(options.camera.azimuthDeg)}° · El ${Math.round(options.camera.elevationDeg)}° · ${scene.clipped1DPointCount} points outside view`
        : `Az ${Math.round(options.camera.azimuthDeg)}° · El ${Math.round(options.camera.elevationDeg)}° · ${scene.domain.firstAxis} ∈ [${formatScientificNumber(scene.domain.kMin, 0)}, ${formatScientificNumber(scene.domain.kMax, 0)}] rad/μm`;

    ctx.save();
    ctx.font = `600 10px ${palette.fontFamily}`;
    const w1 = safeMeasureText(ctx, line1, 5.8);
    ctx.font = `10px ${palette.monoFontFamily}`;
    const w2 = safeMeasureText(ctx, line2, 5.8);
    const hudW = Math.min(width - 96, Math.max(w1, w2) + 16);
    const hudH = 34;
    drawHudCard(ctx, 10, 10, hudW, hudH, palette.background, palette.borderControl, 0.84, 6);
    ctx.textAlign = "left";
    ctx.textBaseline = "top";
    ctx.fillStyle = palette.textPrimary;
    ctx.font = `600 10px ${palette.fontFamily}`;
    ctx.fillText(line1, 18, 15, hudW - 16);
    ctx.fillStyle = scene.clipped1DPointCount > 0 ? palette.warning : palette.textMuted;
    ctx.font = `10px ${palette.monoFontFamily}`;
    ctx.fillText(line2, 18, 29, hudW - 16);
    ctx.restore();

    // 7c. Bottom-left Viewport-style 3D Orientation Axis Triad HUD (k_z, k_y, f)
    const triadSize = 74;
    const tx0 = 10;
    const ty0 = height - triadSize - 10;
    drawHudCard(ctx, tx0, ty0, triadSize, triadSize, palette.background, palette.borderControl, 0.84, 8);
    const triadCam = {
      azimuthDeg: options.camera.azimuthDeg,
      elevationDeg: options.camera.elevationDeg,
      zoom: 1.12,
    };
    const tp = (x: number, y: number, z: number) => {
      const p = projectNormalized3D(x, y, z, triadSize, triadSize, triadCam);
      return { x: tx0 + p.x, y: ty0 + p.y, depth: p.depth };
    };
    const tOrigin = tp(0, 0, 0);
    const triadAxes = [
      {
        end: tp(0.96, 0, 0),
        color: axisXColor,
        tag: scene.domain.firstAxis,
      },
      { end: tp(0, 0.96, 0), color: axisYColor, tag: "k_y" },
      { end: tp(0, 0, 0.96), color: axisZColor, tag: "f" },
    ].sort((a, b) => b.end.depth - a.end.depth);

    ctx.save();
    for (const ax of triadAxes) {
      ctx.strokeStyle = ax.color;
      ctx.lineWidth = 2;
      ctx.beginPath();
      ctx.moveTo(tOrigin.x, tOrigin.y);
      ctx.lineTo(ax.end.x, ax.end.y);
      ctx.stroke();

      ctx.beginPath();
      ctx.arc(ax.end.x, ax.end.y, 7.5, 0, Math.PI * 2);
      ctx.fillStyle = ax.color;
      ctx.fill();
      ctx.fillStyle = palette.background;
      ctx.font = `700 8px ${palette.monoFontFamily}`;
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText(ax.tag, ax.end.x, ax.end.y + 0.5);
    }
    ctx.restore();
  }

  // 8. 3D Slab & H_0 Field Gizmo Inset (top-right corner)
  if (options.includeGizmo && scene.domain.showSurface && bundle.isAnalyticModel) {
    const gizmoSize = 68;
    const gx = width - gizmoSize - 10;
    const gy = 10;
    drawHudCard(ctx, gx, gy, gizmoSize, gizmoSize, palette.background, palette.borderControl, 0.85, 8);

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
    ctx.textAlign = "left";
    ctx.textBaseline = "alphabetic";
    ctx.fillText("H₀", hEnd.x + 2, hEnd.y - 2);
  }

  // 9. Frequency Colorbar Legend HUD (bottom-right, visible in both live 3D view & PNG export)
  if (scene.domain.showSurface && options.includeColorbar && options.includeAnnotations) {
    const barW = Math.min(164, Math.max(96, width * 0.26));
    const barH = 9;
    const boxPad = 8;
    const boxW = barW + boxPad * 2;
    const boxH = 42;
    const bx = width - boxW - 10;
    const by = height - boxH - 10;

    drawHudCard(ctx, bx, by, boxW, boxH, palette.background, palette.borderControl, 0.86, 6);

    ctx.fillStyle = palette.textMuted;
    ctx.font = `600 9px ${palette.monoFontFamily}`;
    ctx.textAlign = "left";
    ctx.textBaseline = "top";
    ctx.fillText("f (GHz)", bx + boxPad, by + 4);

    const barTop = by + 16;
    const grad = ctx.createLinearGradient(bx + boxPad, 0, bx + boxPad + barW, 0);
    for (let s = 0; s <= 10; s += 1) {
      const t = s / 10;
      grad.addColorStop(t, scientificSurfaceHsl(t, 1, palette.theme));
    }
    ctx.fillStyle = grad;
    ctx.fillRect(bx + boxPad, barTop, barW, barH);
    ctx.strokeStyle = palette.borderSubtle;
    ctx.lineWidth = 1;
    ctx.strokeRect(bx + boxPad, barTop, barW, barH);

    // Active f0 slice marker on colorbar
    const fSpan = Math.max(1e-6, scene.domain.fMax - scene.domain.fMin);
    const f0Frac = Math.max(0, Math.min(1, (bundle.defaultF0GHz - scene.domain.fMin) / fSpan));
    const f0X = bx + boxPad + f0Frac * barW;
    ctx.strokeStyle = accentMauve;
    ctx.lineWidth = 2;
    ctx.beginPath();
    ctx.moveTo(f0X, barTop - 2);
    ctx.lineTo(f0X, barTop + barH + 2);
    ctx.stroke();

    ctx.fillStyle = palette.textSecondary;
    ctx.font = `9px ${palette.monoFontFamily}`;
    ctx.textBaseline = "top";
    ctx.textAlign = "left";
    ctx.fillText(formatScientificNumber(scene.domain.fMin, 1), bx + boxPad, barTop + barH + 3);
    ctx.textAlign = "center";
    ctx.fillText(
      formatScientificNumber(0.5 * (scene.domain.fMin + scene.domain.fMax), 1),
      bx + boxPad + barW * 0.5,
      barTop + barH + 3,
    );
    ctx.textAlign = "right";
    ctx.fillText(formatScientificNumber(scene.domain.fMax, 1), bx + boxPad + barW, barTop + barH + 3);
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
  readonly showSimulatedPoints?: boolean;
  readonly fitSimulatedPoints?: boolean;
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
      showSimulatedPoints: params.showSimulatedPoints,
      fitSimulatedPoints: params.fitSimulatedPoints,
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
  readonly showSimulatedPoints?: boolean;
  readonly fitSimulatedPoints?: boolean;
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
  readonly showHeatmap?: boolean;
  readonly showContours?: boolean;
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

  if (
    options.showHeatmap !== false && bundle.simulatedIfcSliceValues &&
    bundle.simulatedIfcSliceValues.length === grid.nKz * grid.nKy &&
    grid.nKz >= 2 &&
    grid.nKy >= 2
  ) {
    const cellW = plotW / Math.max(1, grid.nKz - 1);
    const cellH = plotH / Math.max(1, grid.nKy - 1);
    for (let j = 0; j < grid.nKy; j++) {
      const cy = toCanvasY(grid.kyAxisRadPerUm[j]!) - cellH * 0.5;
      const row = j * grid.nKz;
      for (let i = 0; i < grid.nKz; i++) {
        const w = bundle.simulatedIfcSliceValues[row + i] ?? 0;
        if (w <= 0.02) continue;
        const logNorm = Math.max(0, Math.min(1, (Math.log10(Math.max(1e-4, w)) + 4) / 4));
        const cx = toCanvasX(grid.kzAxisRadPerUm[i]!) - cellW * 0.5;
        ctx.fillStyle = scientificSurfaceHsl(logNorm, 0.52, palette.theme);
        ctx.fillRect(cx, cy, cellW + 0.75, cellH + 0.75);
      }
    }
  }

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

  for (const contour of options.showContours === false ? [] : bundle.contours) {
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

  if (options.showContours !== false) {
    ctx.beginPath();
    ctx.strokeStyle = accentMauve;
    ctx.lineWidth = 2.1;
    for (const seg of bundle.activeF0Contour.segments) {
      ctx.moveTo(toCanvasX(seg.a[0]), toCanvasY(seg.a[1]));
      ctx.lineTo(toCanvasX(seg.b[0]), toCanvasY(seg.b[1]));
    }
    ctx.stroke();
  }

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
    ctx.fillText(
      bundle.isAnalyticModel ? "k_z (rad/μm)" : "k_x (rad/μm)",
      pad.left + plotW * 0.5,
      height - 3,
    );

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
  readonly showHeatmap?: boolean;
  readonly showContours?: boolean;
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
    showHeatmap: params.showHeatmap,
    showContours: params.showContours,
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

