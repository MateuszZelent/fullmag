"use client";

import { useMemo } from "react";
import { Box, Layers, SlidersHorizontal } from "lucide-react";

import {
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useDerivedDatasetRegistry,
  type ActiveResultFieldPlane,
  type AnalysisContextStore,
  type AnalyzeSpatialQuantityOption,
  type AnalyzeSpatialSurfaceStyle3D,
  type AnalyzeSpatialVectorColorMode,
  type AnalyzeSpatialVectorLengthMode,
} from "@/kernel/analysis";
import {
  planarGridResolutionPresets,
  type PlanarSectionGeometry,
  type PlanarSectionPlane,
} from "@/kernel/visualization/planarSectionModel";
import {
  Viewport3DQualityControl,
  Viewport3DVisualizationModeControl,
} from "@/modules/viewport-3d/public";
import { Badge } from "@/shared/ui/Badge";
import { DIRECTION_COLORMAP, isDirectionColormap } from "@/shared/visualization/directionColor";

import { FieldRow } from "../primitives/FieldRow";
import { InspectorGroup } from "../primitives/InspectorGroup";
import {
  type PlanarFieldLayer,
  type PlanarFieldQuantityOption,
  type PlanarLayerState,
} from "./planarFieldLayers";
import { PlanarQualitySection } from "./PlanarPresentationSections";
import { PlanarSectionPlaneSection } from "./PlanarSectionPlaneSection";
import {
  PlanarTargetFieldSection,
  type PlanarLayerPassReasons,
} from "./PlanarTargetFieldSection";
import { ViewportClippingSection } from "./ViewportClippingControls";
import { VisualizationRenderModeControl } from "./VisualizationInspectorControls";

export interface AnalyzeSpatialVisualizationInspectorProps {
  readonly mode: "2d" | "3d";
  readonly store?: AnalysisContextStore;
}

interface GridPayloadShapeLike {
  readonly kind?: string;
  readonly nx?: number;
  readonly ny?: number;
  readonly nz?: number;
  readonly bounds?: readonly [number, number, number, number, number, number];
}

const ANALYZE_VIEW_MASKS: PlanarLayerState = {
  raster: true,
  vectors: true,
  points: false,
  mesh: true,
  boundaries: false,
  bounds: false,
  contours: true,
  probes: true,
  streamlines: true,
};

const DEFAULT_VECTOR_COMPONENTS = [
  { value: "x", label: "x component" },
  { value: "y", label: "y component" },
  { value: "z", label: "z component" },
  { value: "magnitude", label: "Magnitude |v|" },
];

const DEFAULT_SCALAR_COMPONENTS = [
  { value: "magnitude", label: "Value", outputKind: "scalar" as const },
];

function fallbackQuantityFromRef(
  ref: ReturnType<AnalysisContextStore["getSnapshot"]>["activeResultFieldRef"],
): AnalyzeSpatialQuantityOption {
  const id = ref?.quantityId || "m";
  const lower = id.toLowerCase();
  const isScalar =
    lower.includes("dens") ||
    lower.startsWith("e_") ||
    lower === "energy" ||
    lower === "charge" ||
    lower === "q";
  return {
    id,
    label: id === "m" ? "Magnetization" : id,
    unit: id === "m" ? "1" : isScalar ? "J/m³" : "1",
    vector: !isScalar,
    components: isScalar ? DEFAULT_SCALAR_COMPONENTS : DEFAULT_VECTOR_COMPONENTS,
  };
}

function buildSectionGeometryFromPayload(
  payload: GridPayloadShapeLike | null,
  plane: PlanarSectionPlane,
): PlanarSectionGeometry | null {
  if (!payload || payload.kind !== "fdm-grid") return null;
  const nx = Math.max(1, payload.nx ?? 1);
  const ny = Math.max(1, payload.ny ?? 1);
  const nz = Math.max(1, payload.nz ?? 1);
  const bounds = payload.bounds ?? [0, nx * 5e-9, 0, ny * 5e-9, 0, nz * 5e-9];
  const minArr = [bounds[0], bounds[2], bounds[4]] as const;
  const maxArr = [bounds[1], bounds[3], bounds[5]] as const;
  const countArr = [nx, ny, nz] as const;

  const mapping =
    plane === "xy"
      ? { normal: "z" as const, u: "x" as const, v: "y" as const, nIdx: 2, uIdx: 0, vIdx: 1 }
      : plane === "xz"
        ? { normal: "y" as const, u: "x" as const, v: "z" as const, nIdx: 1, uIdx: 0, vIdx: 2 }
        : { normal: "x" as const, u: "y" as const, v: "z" as const, nIdx: 0, uIdx: 1, vIdx: 2 };

  const normalMin = minArr[mapping.nIdx]!;
  const normalMax = maxArr[mapping.nIdx]!;
  const normalExtent = Math.max(1e-12, normalMax - normalMin);
  const layerCount = countArr[mapping.nIdx]!;
  const uCount = countArr[mapping.uIdx]!;
  const vCount = countArr[mapping.vIdx]!;
  const du = Math.max(1e-12, (maxArr[mapping.uIdx]! - minArr[mapping.uIdx]!) / uCount);
  const dv = Math.max(1e-12, (maxArr[mapping.vIdx]! - minArr[mapping.vIdx]!) / vCount);

  return {
    plane,
    normal: mapping.normal,
    u: mapping.u,
    v: mapping.v,
    normalMin,
    normalMax,
    normalExtent,
    layerCount,
    layerSpacing: normalExtent / layerCount,
    nativeResolution: [uCount, vCount],
    cellSpacing: [du, dv],
  };
}

/**
 * Modular, capability-constrained 2D & 3D Visualization Inspector for Analyze Studio.
 *
 * Reuses the exact main-viewport inspector components (`PlanarTargetFieldSection`,
 * `PlanarSectionPlaneSection`, `PlanarQualitySection`, `Viewport3DVisualizationModeControl`,
 * `Viewport3DQualityControl`, `VisualizationRenderModeControl`, and `ViewportClippingSection`)
 * constrained to the quantities and rendering capabilities available in the active
 * Analyze dataset — with zero duplicated inspector UI.
 */
export function AnalyzeSpatialVisualizationInspector({
  mode,
  store: explicitStore,
}: AnalyzeSpatialVisualizationInspectorProps) {
  const store = useAnalysisContextStore(explicitStore);
  const derivedRegistry = useDerivedDatasetRegistry();
  const activeFieldRef = useAnalysisContextSelector((s) => s.activeResultFieldRef, { store });
  const availableQuantities = useAnalysisContextSelector(
    (s) => s.availableSpatialQuantities,
    { store },
  );
  const viz = useAnalysisContextSelector((s) => s.spatialVisualization, { store });

  const constrainedQuantities = useMemo<readonly PlanarFieldQuantityOption[]>(() => {
    const source =
      availableQuantities.length > 0
        ? availableQuantities
        : [fallbackQuantityFromRef(activeFieldRef)];
    return source.map((q) => ({
      id: q.id,
      label: q.label,
      unit: q.unit,
      vector: q.vector,
      components: q.components.length > 0
        ? q.components
        : q.vector
          ? DEFAULT_VECTOR_COMPONENTS
          : DEFAULT_SCALAR_COMPONENTS,
    }));
  }, [activeFieldRef, availableQuantities]);

  const activeQuantityId =
    viz.selectedQuantityId && constrainedQuantities.some((q) => q.id === viz.selectedQuantityId)
      ? viz.selectedQuantityId
      : (constrainedQuantities[0]?.id ?? "m");

  const activeQuantity = constrainedQuantities.find((q) => q.id === activeQuantityId);

  const syntheticLayer = useMemo<PlanarFieldLayer>(() => {
    const effectiveColormap =
      viz.component === "direction" && activeQuantity?.vector
        ? DIRECTION_COLORMAP
        : !activeQuantity?.vector && isDirectionColormap(viz.colormap)
          ? "viridis"
          : viz.colormap;
    const effectiveComponent =
      !activeQuantity?.vector
        ? "magnitude"
        : viz.component === "direction"
          ? "magnitude"
          : viz.component;

    return {
      id: "analyze-active",
      view_scope: { kind: "monitor_target" },
      quantity_id: activeQuantityId,
      component: effectiveComponent as PlanarFieldLayer["component"],
      colormap: effectiveColormap,
      range: {
        mode: viz.rangeMode,
        min: viz.rangeMode === "manual" ? (viz.rangeMin ?? -1) : null,
        max: viz.rangeMode === "manual" ? (viz.rangeMax ?? 1) : null,
      },
      raster_opacity: viz.rasterOpacity,
      visible: true,
      raster_visible: viz.showColor,
      vectors_visible: Boolean(activeQuantity?.vector && viz.showArrows),
      points_visible: false,
      mesh_visible: viz.showMesh,
      contours_visible: viz.showContours,
      streamlines_visible: Boolean(mode === "2d" && activeQuantity?.vector && viz.showStreamlines),
      vector_style: {
        length_mode: viz.vectorLengthMode,
        color_mode: viz.vectorColorMode,
        scale: viz.vectorScale,
        opacity: viz.vectorOpacity,
        thickness: viz.vectorThickness,
        monochrome_color: viz.vectorMonochromeColor,
      },
    };
  }, [activeQuantity, activeQuantityId, mode, viz]);

  const passReasons = useMemo<PlanarLayerPassReasons>(
    () => ({
      points: "Point cloud overlay requires a live session mesh carrier.",
      ...(mode === "2d"
        ? { mesh: "Mesh overlay is available in 3D Visualization mode." }
        : {
            contours: "Nodal contour lines are available in 2D Visualization mode.",
            streamlines: "Streamlines are available in 2D Visualization mode.",
          }),
    }),
    [mode],
  );

  const leasedPayload = useMemo<GridPayloadShapeLike | null>(() => {
    if (!activeFieldRef?.payloadLeaseId) return null;
    const raw = derivedRegistry.getPayload(activeFieldRef.payloadLeaseId);
    if (!raw || typeof raw !== "object") return null;
    return raw as GridPayloadShapeLike;
  }, [activeFieldRef, derivedRegistry]);

  const sectionGeometry = useMemo(
    () => buildSectionGeometryFromPayload(leasedPayload, viz.plane),
    [leasedPayload, viz.plane],
  );

  const resolutionPresets = useMemo(
    () => planarGridResolutionPresets(sectionGeometry),
    [sectionGeometry],
  );

  const handleLayerWrite = (nextLayers: PlanarFieldLayer[]) => {
    const updated = nextLayers[0];
    if (!updated) return;
    const nextQty = constrainedQuantities.find((q) => q.id === updated.quantity_id);
    const nextIsDir = Boolean(nextQty?.vector && isDirectionColormap(updated.colormap));
    const rawComp = String(updated.component);
    const nextComponent = nextIsDir
      ? "direction"
      : rawComp === "x" || rawComp === "y" || rawComp === "z" || rawComp === "magnitude"
        ? rawComp
        : "magnitude";

    store.patchSpatialVisualization({
      selectedQuantityId: updated.quantity_id,
      component: nextComponent,
      colormap: updated.colormap,
      rangeMode: updated.range?.mode ?? "auto",
      rangeMin: updated.range?.min ?? null,
      rangeMax: updated.range?.max ?? null,
      rasterOpacity: updated.raster_opacity,
      showColor: Boolean(updated.raster_visible),
      showArrows: Boolean(nextQty?.vector && updated.vectors_visible),
      showContours: Boolean(updated.contours_visible),
      showStreamlines: Boolean(nextQty?.vector && updated.streamlines_visible),
      showMesh: Boolean(updated.mesh_visible),
      surfaceRenderStyle3D: updated.mesh_visible
        ? updated.raster_visible
          ? "surface+edges"
          : "wireframe"
        : "surface",
      vectorScale: updated.vector_style.scale,
      vectorOpacity: updated.vector_style.opacity,
      vectorThickness: updated.vector_style.thickness,
      vectorLengthMode: updated.vector_style.length_mode as AnalyzeSpatialVectorLengthMode,
      vectorColorMode: updated.vector_style.color_mode as AnalyzeSpatialVectorColorMode,
      vectorMonochromeColor: updated.vector_style.monochrome_color,
    });
  };

  const targetLabel =
    activeFieldRef?.label?.split("·")[0]?.trim() ||
    (mode === "3d" ? "Analyze 3D" : "Analyze 2D");

  return (
    <section
      aria-label={mode === "3d" ? "Analyze 3D Visualization Inspector" : "Analyze 2D Visualization Inspector"}
      className="grid min-w-0 content-start gap-2.5 overflow-y-auto overscroll-contain p-2.5 [scrollbar-gutter:stable]"
      data-analyze-spatial-inspector={mode}
    >
      {/* Constrained capability banner */}
      <div className="grid min-w-0 gap-1 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] px-2.5 py-2">
        <div className="flex min-w-0 flex-wrap items-center justify-between gap-1.5">
          <span className="flex min-w-0 items-center gap-1.5 text-fm-xs font-semibold text-[var(--fm-text-primary)]">
            {mode === "3d" ? (
              <Box
                aria-hidden="true"
                className="h-3.5 w-3.5 shrink-0 text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]"
              />
            ) : (
              <Layers
                aria-hidden="true"
                className="h-3.5 w-3.5 shrink-0 text-[var(--fm-analyze-accent-text,var(--fm-mauve-text))]"
              />
            )}
            <span>{mode === "3d" ? "3D Visualization" : "2D Visualization"}</span>
          </span>
          <Badge variant="accent">
            {constrainedQuantities.length}{" "}
            {constrainedQuantities.length === 1 ? "quantity" : "quantities"}
          </Badge>
        </div>
        <p className="m-0 text-[11px] leading-snug text-[var(--fm-text-muted)]">
          Shared live viewport engine &amp; inspector constrained to saved fields available in this dataset.
        </p>
      </div>

      {/* 3D-specific modular controls imported directly from viewport-3d & inspector/visualization */}
      {mode === "3d" ? (
        <>
          <Viewport3DVisualizationModeControl
            value={viz.renderMode3D}
            onValueChange={(renderMode3D) =>
              store.patchSpatialVisualization({ renderMode3D })
            }
          />
          <InspectorGroup
            collapsible
            defaultOpen
            icon={<SlidersHorizontal aria-hidden="true" size={16} strokeWidth={1.75} />}
            summary={viz.surfaceRenderStyle3D}
            title="Surface & Quality"
            variant="nav"
          >
            <VisualizationRenderModeControl<AnalyzeSpatialSurfaceStyle3D>
              disabled={false}
              options={["surface", "surface+edges", "wireframe"]}
              value={viz.surfaceRenderStyle3D}
              onValueChange={(surfaceRenderStyle3D) =>
                store.patchSpatialVisualization({
                  surfaceRenderStyle3D,
                  showColor: surfaceRenderStyle3D !== "wireframe",
                  showMesh: surfaceRenderStyle3D !== "surface",
                })
              }
            />
            <Viewport3DQualityControl
              id="fm-analyze-3d-quality"
              value={viz.qualityProfile3D}
              onChange={(qualityProfile3D) =>
                store.patchSpatialVisualization({ qualityProfile3D })
              }
            />
          </InspectorGroup>
        </>
      ) : null}

      {/* Shared Quantity, Component, Passes, Color map, Range, and Arrows inspector */}
      <PlanarTargetFieldSection
        allowRemove={false}
        layer={syntheticLayer}
        layers={[syntheticLayer]}
        passReasons={passReasons}
        quantities={constrainedQuantities}
        targetLabel={targetLabel}
        vectorBudget={viz.vectorBudget}
        viewMasks={ANALYZE_VIEW_MASKS}
        onAdd={() => {}}
        onVectorBudgetChange={(vectorBudget) =>
          store.patchSpatialVisualization({ vectorBudget })
        }
        onWrite={handleLayerWrite}
      />

      {/* 2D Section Plane + Quality OR 3D Clipping Section */}
      {mode === "2d" ? (
        <>
          <PlanarSectionPlaneSection
            defaultSlice={{
              plane: viz.plane,
              position_fraction: viz.sliceFraction,
              operator: { kind: "plane_sample" },
            }}
            geometry={sectionGeometry}
            monitors={[]}
            showReductionToggle={false}
            showSourceSelector={false}
            source={{ kind: "default" }}
            onSelectPlane={(nextPlane: ActiveResultFieldPlane) =>
              store.patchSpatialVisualization({ plane: nextPlane })
            }
            patch={(next) => {
              if (next.default_slice) {
                store.patchSpatialVisualization({
                  plane: next.default_slice.plane as ActiveResultFieldPlane,
                  sliceFraction: next.default_slice.position_fraction,
                });
              }
            }}
          />
          <PlanarQualitySection
            capability={{ enabled: true, reasonCode: null }}
            cellSpacing={sectionGeometry?.cellSpacing ?? null}
            discretization={activeFieldRef?.discretization ?? "fdm"}
            interaction={{
              pan_u_m: 0,
              pan_v_m: 0,
              zoom: 1,
            }}
            quality={viz.planarQuality}
            resolution={{
              width: viz.resolutionWidth,
              height: viz.resolutionHeight,
              vector_budget: viz.vectorBudget,
            }}
            resolutionPresets={resolutionPresets}
            patch={(next) => {
              store.patchSpatialVisualization({
                ...(next.quality ? { planarQuality: next.quality } : {}),
                ...(next.resolution
                  ? {
                      resolutionWidth: next.resolution.width,
                      resolutionHeight: next.resolution.height,
                      vectorBudget: next.resolution.vector_budget,
                    }
                  : {}),
              });
            }}
          />
        </>
      ) : (
        <InspectorGroup
          collapsible
          defaultOpen={false}
          icon={<Layers aria-hidden="true" size={16} strokeWidth={1.75} />}
          summary={
            viz.clipEnabled
              ? `${viz.clipAxis.toUpperCase()} · ${viz.clipPositionPercent.toFixed(0)}%`
              : "Off"
          }
          title="Section Clipping"
          variant="nav"
        >
          <ViewportClippingSection
            axis={viz.clipAxis}
            enabled={viz.clipEnabled}
            flipped={viz.clipFlipped}
            hintText="Clips the displayed Analyze 3D field surface without altering stored trajectory data."
            positionPercent={viz.clipPositionPercent}
            statusText="Applies immediately to the Analyze 3D viewer."
            onChange={(patch) =>
              store.patchSpatialVisualization({
                ...(patch.enabled !== undefined ? { clipEnabled: patch.enabled } : {}),
                ...(patch.axis !== undefined ? { clipAxis: patch.axis } : {}),
                ...(patch.position_percent !== undefined
                  ? { clipPositionPercent: patch.position_percent }
                  : {}),
                ...(patch.flipped !== undefined ? { clipFlipped: patch.flipped } : {}),
              })
            }
          />
          {!activeFieldRef ? (
            <FieldRow label="Field" value="Select a time frame or mode to render 3D." />
          ) : null}
        </InspectorGroup>
      )}
    </section>
  );
}
