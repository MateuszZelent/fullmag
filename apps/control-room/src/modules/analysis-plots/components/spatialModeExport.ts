import type { ActiveResultFieldRef } from "@/kernel/analysis";
import type { StandaloneField3DGeometry } from "@/modules/viewport-3d/public";
import type { ModeScalarRepresentation } from "@/shared/domain/analysis/modeDiagnostics";
import type { PhasorConvention } from "@/shared/domain/analysis/phasorConventionAdapter";
import {
  downloadExport3DResult,
  export3DModel,
  resolveBoundsFromTargets,
  sanitizeExportFilenameStem,
  summarizeExport3DCapabilities,
  type Export3DColorMode,
  type Export3DComplexRepresentation,
  type Export3DFieldInput,
  type Export3DFormat,
  type Export3DPlotAnnotations,
  type Export3DResult,
  type Export3DScalarPalette,
  type Export3DScalarRange,
  type Export3DTargetInput,
} from "@/shared/export-3d";
import { isDirectionColormap } from "@/shared/visualization/directionColor";
import { normalizeScalarColorPalette } from "@/shared/visualization/scalarColorPalette";

import type { SpatialModeFieldData } from "./spatialModeViewerModel";

export interface SpatialMode3DExportInput {
  readonly data: SpatialModeFieldData;
  readonly geometry: StandaloneField3DGeometry;
  readonly fieldRef: ActiveResultFieldRef | null;
  readonly quantityId: string;
  readonly canonicalUnit: string;
  readonly component: "direction" | "x" | "y" | "z" | "magnitude";
  readonly colormap: string;
  readonly isScalarQuantity: boolean;
  readonly isSavedRealField: boolean;
  readonly representation: ModeScalarRepresentation;
  readonly phaseRad: number;
  readonly explicitRange: readonly [number, number] | null;
  readonly showArrows: boolean;
  readonly showWireframe: boolean;
}

export interface SpatialMode3DExportRequest {
  readonly format: Export3DFormat;
  readonly filename: string;
  readonly includeVectors: boolean;
  readonly includeWireframe: boolean;
  readonly includeAxesAndHud?: boolean;
  readonly labelTheme?: "light" | "dark";
  readonly animate: boolean;
  readonly signal?: AbortSignal;
}

export interface SpatialMode3DExportSummary {
  readonly suggestedFilenameStem: string;
  readonly summaryMeta: string;
  readonly hasVectors: boolean;
  readonly canAnimate: boolean;
  readonly discretizationLabel: string;
  readonly warnings: readonly string[];
}

function resolveSpatialExportPalette(colormap: string): Export3DScalarPalette {
  if (colormap === "twilight") return "twilight";
  return normalizeScalarColorPalette(colormap);
}

function resolveSpatialExportColorMode(
  component: "direction" | "x" | "y" | "z" | "magnitude",
  colormap: string,
  hasVectors: boolean,
): Export3DColorMode {
  if (!hasVectors) return "scalar";
  if (component === "direction" || isDirectionColormap(colormap)) return "orientation";
  if (component === "x" || component === "y" || component === "z") return component;
  return "magnitude";
}

function resolveComplexRepresentation(
  representation: ModeScalarRepresentation,
): Export3DComplexRepresentation {
  switch (representation) {
    case "amplitude":
      return "abs";
    case "phase":
      return "phase";
    case "phasor":
      return "phase_rotated_real";
    case "chirality":
      return "phase_rotated_real";
  }
}

function hasNonZeroImaginaryPart(data: SpatialModeFieldData): boolean {
  const { imX, imY, imZ } = data.vector;
  const n = Math.min(imX.length, imY.length, imZ.length);
  for (let i = 0; i < n; i += 1) {
    if (
      Math.abs(imX[i] ?? 0) > 1e-18 ||
      Math.abs(imY[i] ?? 0) > 1e-18 ||
      Math.abs(imZ[i] ?? 0) > 1e-18
    ) {
      return true;
    }
  }
  return false;
}

function interleaveComplexVector(
  data: SpatialModeFieldData,
  count: number,
): { readonly realValues: Float32Array; readonly imagValues: Float32Array } {
  const realValues = new Float32Array(count * 3);
  const imagValues = new Float32Array(count * 3);
  const { reX, imX, reY, imY, reZ, imZ } = data.vector;
  for (let i = 0; i < count; i += 1) {
    realValues[i * 3] = reX[i] ?? 0;
    realValues[i * 3 + 1] = reY[i] ?? 0;
    realValues[i * 3 + 2] = reZ[i] ?? 0;
    imagValues[i * 3] = imX[i] ?? 0;
    imagValues[i * 3 + 1] = imY[i] ?? 0;
    imagValues[i * 3 + 2] = imZ[i] ?? 0;
  }
  return { realValues, imagValues };
}

export function suggestedSpatialModeFilenameStem(
  input: Pick<SpatialMode3DExportInput, "data" | "fieldRef" | "quantityId">,
  modeLabel: "3d" | "2d" | "compare-ab",
): string {
  const label = input.fieldRef?.label ?? input.data.label ?? input.quantityId;
  const base = `fullmag-analyze-${modeLabel}-${label}`;
  return sanitizeExportFilenameStem(base, `fullmag-analyze-${modeLabel}`);
}

export function buildSpatialMode3DExportTargets(
  input: SpatialMode3DExportInput,
  options: {
    readonly includeVectors: boolean;
    readonly includeWireframe: boolean;
    readonly forcePhasorForAnimation?: boolean;
  },
): Export3DTargetInput[] {
  const { data, geometry } = input;
  const hasVectors = !input.isScalarQuantity && Boolean(geometry.vectorValues);
  const isComplex =
    hasVectors &&
    !input.isSavedRealField &&
    hasNonZeroImaginaryPart(data);

  const colorPalette = resolveSpatialExportPalette(input.colormap);
  const colorMode = resolveSpatialExportColorMode(
    input.component,
    input.colormap,
    hasVectors,
  );
  const colorRange: Export3DScalarRange | null = input.explicitRange
    ? { min: input.explicitRange[0], max: input.explicitRange[1] }
    : null;
  const unit = input.canonicalUnit && input.canonicalUnit !== "1" ? input.canonicalUnit : undefined;

  const location = data.kind === "fdm-grid" ? "cell" : "vertex";
  const entryCount =
    data.kind === "fdm-grid"
      ? data.nx * data.ny * data.nz
      : Math.floor(data.positions.length / 3);

  let field: Export3DFieldInput;
  if (isComplex) {
    const { realValues, imagValues } = interleaveComplexVector(data, entryCount);
    const phasorConvention: PhasorConvention =
      input.fieldRef?.phasorConvention ?? "exp_minus_i_omega_t";
    field = {
      kind: "complex",
      quantityId: input.quantityId,
      unit,
      componentCount: 3,
      location,
      realValues,
      imagValues,
      phasorConvention,
      complexRepresentation: options.forcePhasorForAnimation
        ? "phase_rotated_real"
        : resolveComplexRepresentation(input.representation),
      complexPhaseRad: input.phaseRad,
    };
  } else if (hasVectors && geometry.vectorValues) {
    field = {
      kind: "real",
      quantityId: input.quantityId,
      unit,
      componentCount: 3,
      location,
      values: geometry.vectorValues,
    };
  } else {
    field = {
      kind: "real",
      quantityId: input.quantityId,
      unit,
      componentCount: 1,
      location,
      values: geometry.scalarValues,
    };
  }

  const targetName = sanitizeExportFilenameStem(
    input.fieldRef?.label ?? data.label ?? input.quantityId,
    "spatial_mode",
  );

  if (data.kind === "fdm-grid" && geometry.kind === "fdm-grid") {
    const [x0, x1, y0, y1, z0, z1] = geometry.bounds;
    const dx = Math.max(1e-12, Math.abs(x1 - x0) / Math.max(1, geometry.nx));
    const dy = Math.max(1e-12, Math.abs(y1 - y0) / Math.max(1, geometry.ny));
    const rawDz = Math.abs(z1 - z0) / Math.max(1, geometry.nz);
    const dz = rawDz > 1e-15 ? rawDz : Math.min(dx, dy);
    return [
      {
        kind: "fdm_grid",
        id: "spatial-mode-fdm",
        name: targetName,
        gridShape: [geometry.nx, geometry.ny, geometry.nz],
        cellSizeM: [dx, dy, dz],
        originM: [x0, y0, z0],
        field,
        appearance: {
          colorMode,
          colorPalette,
          colorRange,
          includeSurface: true,
          includeWireframe: options.includeWireframe,
          includeVectors: hasVectors && options.includeVectors,
        },
      },
    ];
  }

  if (data.kind === "fem-surface" && geometry.kind === "fem-surface") {
    const volumeCells = data.quadraticExport ? data.quadraticExport.volumeCells :
      data.tetIndices && data.tetIndices.length >= 4
        ? {
            cellNodes: data.tetIndices,
            cellCount: Math.floor(data.tetIndices.length / 4),
          }
        : null;
    return [
      {
        kind: "fem_mesh",
        id: "spatial-mode-fem",
        name: targetName,
        positionsM: data.quadraticExport ? data.positions : geometry.positions,
        surfaceIndices: data.quadraticExport ? data.triangles : geometry.triangles,
        geometryEdgeVertices: data.quadraticExport?.geometryEdgeVertices,
        volumeCells,
        field,
        appearance: {
          colorMode,
          colorPalette,
          colorRange,
          includeSurface: true,
          includeWireframe: options.includeWireframe,
          includeVectors: hasVectors && options.includeVectors,
        },
      },
    ];
  }

  return [];
}

export function summarizeSpatialMode3DExport(
  input: SpatialMode3DExportInput,
): SpatialMode3DExportSummary {
  const targets = buildSpatialMode3DExportTargets(input, {
    includeVectors: input.showArrows,
    includeWireframe: input.showWireframe,
  });
  const caps = summarizeExport3DCapabilities(targets);
  const discretizationLabel = input.data.kind === "fem-surface" ? "FEM mesh" : "FDM grid";
  const shapeText =
    input.data.kind === "fdm-grid"
      ? `${input.data.nx}×${input.data.ny}×${input.data.nz} cells`
      : `${Math.floor(input.data.positions.length / 3).toLocaleString()} nodes · ${Math.floor(input.data.triangles.length / 3).toLocaleString()} tris`;

  return {
    suggestedFilenameStem: suggestedSpatialModeFilenameStem(input, "3d"),
    summaryMeta: `${discretizationLabel} · ${shapeText} · ${input.quantityId}`,
    hasVectors: caps.supportsVectors,
    canAnimate: caps.supportedAnimationModes.includes("phase_cycle"),
    discretizationLabel,
    warnings: input.data.kind === "fem-surface" && input.data.quadraticExport
      ? [...caps.warnings, input.data.midpointMapSha256
          ? "VTU preserves Tet10 cells and verified P2 edge samples."
          : "VTU preserves Tet10 cells. Edge values interpolate the complex vertex components."]
      : caps.warnings,
  };
}

export async function buildSpatialMode3DExportResult(
  input: SpatialMode3DExportInput,
  request: SpatialMode3DExportRequest,
): Promise<Export3DResult> {
  const initialTargets = buildSpatialMode3DExportTargets(input, {
    includeVectors: request.includeVectors,
    includeWireframe: request.includeWireframe,
  });
  if (initialTargets.length === 0) {
    throw new Error("No exportable 3D spatial geometry is available.");
  }
  const caps = summarizeExport3DCapabilities(initialTargets);
  const canAnimate =
    request.format !== "vtu" &&
    caps.supportedAnimationModes.includes("phase_cycle");
  const shouldAnimate = request.animate && canAnimate;
  const targets = shouldAnimate
    ? buildSpatialMode3DExportTargets(input, {
        includeVectors: request.includeVectors,
        includeWireframe: request.includeWireframe,
        forcePhasorForAnimation: true,
      })
    : initialTargets;

  let plotAnnotations: Export3DPlotAnnotations | null = null;
  if (
    request.includeAxesAndHud &&
    (request.format === "glb" || request.format === "gltf")
  ) {
    const bounds = resolveBoundsFromTargets(targets);
    if (bounds) {
      const maxSpanM = Math.max(bounds.size[0], bounds.size[1], bounds.size[2], 1e-12);
      const scaleToUnit = maxSpanM < 1e-6 ? 1e9 : maxSpanM < 1e-3 ? 1e6 : 1e3;
      const lenUnit = maxSpanM < 1e-6 ? "nm" : maxSpanM < 1e-3 ? "μm" : "mm";
      const freqHz = input.fieldRef?.frequencyHz ?? input.data.frequencyHz ?? null;
      const subtitleParts = [
        `${input.quantityId}${input.canonicalUnit ? ` (${input.canonicalUnit})` : ""}`,
        ...(freqHz != null && Number.isFinite(freqHz)
          ? [`f = ${(freqHz * 1e-9).toFixed(2)} GHz`]
          : []),
      ];
      plotAnnotations = {
        boxMin: bounds.min,
        boxMax: bounds.max,
        xAxis: {
          label: `x (${lenUnit})`,
          domainRange: [bounds.min[0] * scaleToUnit, bounds.max[0] * scaleToUnit],
        },
        yAxis: {
          label: `y (${lenUnit})`,
          domainRange: [bounds.min[1] * scaleToUnit, bounds.max[1] * scaleToUnit],
        },
        zAxis: {
          label: `z (${lenUnit})`,
          domainRange: [bounds.min[2] * scaleToUnit, bounds.max[2] * scaleToUnit],
        },
        ...(input.explicitRange
          ? {
              colorbar: {
                title: input.quantityId,
                min: input.explicitRange[0],
                max: input.explicitRange[1],
                unit: input.canonicalUnit,
                palette: resolveSpatialExportPalette(input.colormap),
              },
            }
          : {}),
        headerTitle: input.fieldRef?.label ?? input.data.label ?? input.quantityId,
        headerSubtitle: subtitleParts.join(" · "),
        labelTheme: request.labelTheme ?? "light",
      };
    }
  }

  return export3DModel({
    targets,
    options: {
      format: request.format,
      filename: request.filename,
      animationMode: request.animate && canAnimate ? "phase_cycle" : "static",
      includeSurface: true,
      includeWireframe: request.includeWireframe,
      includeVectors: request.includeVectors && caps.supportsVectors,
      vtkIncludeVectorData: request.includeVectors && caps.supportsVectors,
      plotAnnotations,
      colorMode: resolveSpatialExportColorMode(
        input.component,
        input.colormap,
        caps.supportsVectors,
      ),
      colorPalette: resolveSpatialExportPalette(input.colormap),
      colorRange: input.explicitRange
        ? { min: input.explicitRange[0], max: input.explicitRange[1] }
        : null,
      provenance: {
        source: "fullmag-analyze-spatial-viewer-3d",
        quantity_id: input.quantityId,
        unit: input.canonicalUnit,
        discretization: input.data.kind,
        representation: input.representation,
        phase_rad: input.phaseRad,
        frequency_hz: input.fieldRef?.frequencyHz ?? input.data.frequencyHz ?? null,
        run_id: input.fieldRef?.runId ?? null,
        stage_id: input.fieldRef?.stageId ?? null,
        label: input.fieldRef?.label ?? input.data.label ?? null,
      },
      signal: request.signal,
    },
  });
}

export async function exportSpatialMode3DModelFile(
  input: SpatialMode3DExportInput,
  request: SpatialMode3DExportRequest,
): Promise<Export3DResult> {
  const result = await buildSpatialMode3DExportResult(input, request);
  downloadExport3DResult(result);
  return result;
}
