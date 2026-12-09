"use client";

import { useMemo, useState } from "react";
import {
  ArrowRightLeft,
  ArrowUpRight,
  Box,
  CircleDashed,
  Eye,
  Palette,
  Scissors,
  Settings2,
  SlidersHorizontal,
  Sparkles,
  Square,
  Waves,
} from "lucide-react";

import {
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useDerivedDatasetRegistry,
  type ActiveResultFieldPlane,
  type AnalysisContextStore,
  type AnalyzeSpatialColorbarCorner,
  type AnalyzeSpatialColorbarLayout,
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
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Switch } from "@/shared/ui/Switch";
import { DIRECTION_COLORMAP, isDirectionColormap } from "@/shared/visualization/directionColor";
import { VIEWPORT_3D_QUALITY_PROFILE_LABELS } from "@/shared/viewport3dQualityLabels";

import { ColorField } from "../panels/ObjectVisualizationTargetSection";
import { SCALAR_COLOR_PALETTE_ITEMS } from "../panels/ObjectVisualizationPanelModel";
import { FieldRow } from "../primitives/FieldRow";
import { FormField } from "../primitives/FormField";
import {
  InspectorOverviewFrame,
  type InspectorOverviewSection,
} from "../primitives/InspectorOverviewFrame";
import { InspectorPropertyRow } from "../primitives/InspectorPropertyRow";
import { StatePill } from "../template";
import {
  type PlanarFieldQuantityOption,
} from "./planarFieldLayers";
import { planarColormapGradientCss } from "./planarFormatting";
import { PlanarQualitySection } from "./PlanarPresentationSections";
import { PlanarSectionPlaneSection } from "./PlanarSectionPlaneSection";
import { PlanarSliderRow } from "./PlanarSliderRow";
import {
  PLANAR_RANGE_MODE_ITEMS,
  PLANAR_VECTOR_COLOR_MODE_ITEMS,
  PLANAR_VECTOR_LENGTH_MODE_ITEMS,
  planarRangeForMode,
} from "./presentationSemantics";
import { ViewportClippingSection } from "./ViewportClippingControls";
import {
  VisualizationDisplayPassesControl,
  VisualizationRenderModeControl,
  type VisualizationDisplayPassItem,
} from "./VisualizationInspectorControls";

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

const DEFAULT_VECTOR_COMPONENTS = [
  { value: "x", label: "x component" },
  { value: "y", label: "y component" },
  { value: "z", label: "z component" },
  { value: "magnitude", label: "Magnitude |v|" },
];

const DEFAULT_SCALAR_COMPONENTS = [
  { value: "magnitude", label: "Value", outputKind: "scalar" as const },
];

const QUICK_VECTOR_COMPONENT_OPTIONS = [
  { label: "Dir", value: "direction" },
  { label: "x", value: "x" },
  { label: "y", value: "y" },
  { label: "z", value: "z" },
  { label: "|v|", value: "magnitude" },
] as const;

const VIEW_MODE_OPTIONS = [
  { label: "3D", value: "3d" as const },
  { label: "2D", value: "2d" as const },
];

const COLORBAR_LAYOUT_OPTIONS: readonly { label: string; value: AnalyzeSpatialColorbarLayout }[] = [
  { label: "Right", value: "docked-right" },
  { label: "Bottom", value: "docked-bottom" },
  { label: "Flow", value: "floating" },
];

const COLORBAR_CORNER_OPTIONS: readonly { label: string; value: AnalyzeSpatialColorbarCorner }[] = [
  { label: "Top Left", value: "top-left" },
  { label: "Top Right", value: "top-right" },
  { label: "Bottom Left", value: "bottom-left" },
  { label: "Bottom Right", value: "bottom-right" },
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
  const humanLabel =
    id === "m"
      ? "Magnetization"
      : id.startsWith("analysis:eigen:")
        ? "Eigenmode field (m̃)"
        : id.startsWith("analysis:")
          ? (ref?.label?.split("·")[0]?.trim() || "Analysis field")
          : id;
  return {
    id,
    label: humanLabel,
    unit: id === "m" || id.startsWith("analysis:") ? "1" : isScalar ? "J/m³" : "1",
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

function defaultScalarColormap(current: string): string {
  return isDirectionColormap(current)
    ? SCALAR_COLOR_PALETTE_ITEMS[0]?.value ?? "viridis"
    : current;
}

function formatComponentShort(component: string, vectorQuantity: boolean): string {
  if (!vectorQuantity) return "scalar";
  if (component === "direction") return "direction";
  if (component === "magnitude") return "|v|";
  return component;
}

/**
 * Unified 2D & 3D Visualization Inspector for Analyze Studio.
 *
 * Shares the exact Live 3D Visualization Inspector shell (`fm-inspector` with
 * `data-domain="visualization"`, `StatePill`, `fm-viz-view-switch`,
 * `InspectorOverviewFrame`, `VisualizationDisplayPassesControl`,
 * `VisualizationRenderModeControl`, and `InspectorGroup variant="nav"`),
 * keeping primary layer toggles (Color, Vectors, Alpha/Contours) immediately
 * accessible at the top without scrolling while folding secondary details into
 * concise collapsible navigation sections.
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
  const viewSurface = useAnalysisContextSelector((s) => s.viewSurface, { store });
  const [rangeValidationError, setRangeValidationError] = useState<string | null>(null);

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
      components:
        q.components.length > 0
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
  const vectorQuantity = Boolean(activeQuantity?.vector);

  const effectiveColormap =
    viz.component === "direction" && vectorQuantity
      ? DIRECTION_COLORMAP
      : !vectorQuantity && isDirectionColormap(viz.colormap)
        ? (SCALAR_COLOR_PALETTE_ITEMS[0]?.value ?? "viridis")
        : viz.colormap;

  const paletteItems = vectorQuantity
    ? [{ label: "HSL Direction", value: DIRECTION_COLORMAP }, ...SCALAR_COLOR_PALETTE_ITEMS]
    : SCALAR_COLOR_PALETTE_ITEMS;

  const activeColormapLabel =
    paletteItems.find((item) => item.value === effectiveColormap)?.label ?? effectiveColormap;

  const quickComponentValue = !vectorQuantity
    ? "magnitude"
    : viz.component === "direction" || isDirectionColormap(viz.colormap)
      ? "direction"
      : ["x", "y", "z", "magnitude"].includes(viz.component)
        ? viz.component
        : "magnitude";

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

  const targetLabel =
    activeFieldRef?.label?.split("·")[0]?.trim() ||
    (mode === "3d" ? "3D Visualization" : "2D Visualization");

  const discretizationLabel = (activeFieldRef?.discretization ?? "fem").toUpperCase();
  const vectorsActive = vectorQuantity && viz.showArrows;

  const enabledPassCount =
    mode === "3d"
      ? [viz.showColor, vectorsActive, viz.showMesh, viz.amplitudeAlpha3D].filter(Boolean).length
      : [
          viz.showColor,
          vectorsActive,
          viz.showContours,
          vectorQuantity && viz.showStreamlines,
        ].filter(Boolean).length;

  const handleViewModeChange = (nextMode: "3d" | "2d") => {
    if (nextMode === mode) return;
    if (viewSurface === "charts") {
      store.setSplitMode(nextMode === "3d" ? "split-3d" : "split-2d");
      return;
    }
    store.setViewSurface(nextMode === "3d" ? "analyze-3d" : "analyze-2d");
  };

  const handleQuantityChange = (nextQuantityId: string) => {
    const nextQty = constrainedQuantities.find((q) => q.id === nextQuantityId);
    if (!nextQty) return;
    store.patchSpatialVisualization({
      selectedQuantityId: nextQuantityId,
      component: nextQty.vector ? (viz.component === "direction" ? "direction" : "magnitude") : "magnitude",
      colormap:
        !nextQty.vector && isDirectionColormap(viz.colormap)
          ? (SCALAR_COLOR_PALETTE_ITEMS[0]?.value ?? "viridis")
          : viz.colormap,
      ...(!nextQty.vector ? { showArrows: false, showStreamlines: false } : {}),
    });
  };

  const handleQuickComponentChange = (value: string) => {
    if (!vectorQuantity) return;
    if (value === "direction") {
      store.patchSpatialVisualization({
        component: "direction",
        colormap: DIRECTION_COLORMAP,
      });
      return;
    }
    if (value === "x" || value === "y" || value === "z" || value === "magnitude") {
      store.patchSpatialVisualization({
        component: value,
        colormap: defaultScalarColormap(viz.colormap),
      });
    }
  };

  const updateManualRangeNumber = (field: "min" | "max", value: number | null) => {
    if (value === null || !Number.isFinite(value)) {
      setRangeValidationError("Range limits must be finite SI values.");
      return;
    }
    const nextMin = field === "min" ? value : (viz.rangeMin ?? -1);
    const nextMax = field === "max" ? value : (viz.rangeMax ?? 1);
    if (nextMin >= nextMax) {
      setRangeValidationError("Manual range requires minimum < maximum.");
      return;
    }
    setRangeValidationError(null);
    store.patchSpatialVisualization({
      rangeMode: "manual",
      rangeMin: nextMin,
      rangeMax: nextMax,
    });
  };

  const displayPassItems: readonly VisualizationDisplayPassItem[] =
    mode === "3d"
      ? [
          {
            ariaLabel: "Toggle Color",
            icon: <Square aria-hidden="true" size={13} strokeWidth={1.75} />,
            id: "color",
            label: "Color",
            pressed: viz.showColor,
            onToggle: () => {
              const nextColor = !viz.showColor;
              store.patchSpatialVisualization({
                showColor: nextColor,
                surfaceRenderStyle3D: nextColor
                  ? viz.showMesh
                    ? "surface+edges"
                    : "surface"
                  : "wireframe",
                showMesh: nextColor ? viz.showMesh : true,
              });
            },
          },
          {
            ariaLabel: "Toggle Vectors",
            disabled: !vectorQuantity,
            icon: <ArrowRightLeft aria-hidden="true" size={13} strokeWidth={1.75} />,
            id: "vectors",
            label: "Vectors",
            pressed: vectorsActive,
            onToggle: () => store.patchSpatialVisualization({ showArrows: !viz.showArrows }),
          },
          {
            ariaLabel: "Toggle Alpha",
            icon: <Sparkles aria-hidden="true" size={13} strokeWidth={1.75} />,
            id: "alpha",
            label: "Alpha",
            pressed: viz.amplitudeAlpha3D,
            onToggle: () =>
              store.patchSpatialVisualization({ amplitudeAlpha3D: !viz.amplitudeAlpha3D }),
          },
        ]
      : [
          {
            ariaLabel: "Toggle Color",
            icon: <Square aria-hidden="true" size={13} strokeWidth={1.75} />,
            id: "color",
            label: "Color",
            pressed: viz.showColor,
            onToggle: () => store.patchSpatialVisualization({ showColor: !viz.showColor }),
          },
          {
            ariaLabel: "Toggle Vectors",
            disabled: !vectorQuantity,
            icon: <ArrowRightLeft aria-hidden="true" size={13} strokeWidth={1.75} />,
            id: "vectors",
            label: "Vectors",
            pressed: vectorsActive,
            onToggle: () => store.patchSpatialVisualization({ showArrows: !viz.showArrows }),
          },
          {
            ariaLabel: "Toggle Contours",
            icon: <CircleDashed aria-hidden="true" size={13} strokeWidth={1.75} />,
            id: "contours",
            label: "Contours",
            pressed: viz.showContours,
            onToggle: () => store.patchSpatialVisualization({ showContours: !viz.showContours }),
          },
          {
            ariaLabel: "Toggle Streamlines",
            disabled: !vectorQuantity,
            icon: <Waves aria-hidden="true" size={13} strokeWidth={1.75} />,
            id: "streamlines",
            label: "Streamlines",
            pressed: vectorQuantity && viz.showStreamlines,
            onToggle: () =>
              store.patchSpatialVisualization({ showStreamlines: !viz.showStreamlines }),
          },
        ];

  const rangeModeLabel =
    viz.rangeMode === "auto" ? "Auto" : viz.rangeMode === "symmetric" ? "Sym" : "Manual";
  const qualityProfileLabel = VIEWPORT_3D_QUALITY_PROFILE_LABELS[viz.qualityProfile3D];
  const vectorHint = !vectorQuantity ? "The selected quantity has no vector components." : undefined;

  const surfaceColoringSection: InspectorOverviewSection = {
    id: "surface-coloring",
    title: "Surface Coloring",
    icon: <Palette aria-hidden="true" size={16} strokeWidth={1.75} />,
    summary: `${activeColormapLabel} · ${rangeModeLabel}${mode === "3d" && viz.amplitudeAlpha3D ? " · Alpha" : ""}`,
    defaultOpen: false,
    content: (
      <>
        <div className="fm-inspector-form-field">
          <span className="fm-inspector-form-field__label">Color map</span>
          <div
            aria-label="Color map palette"
            className="fm-planar-cmap-grid"
            data-slot="planar-colormap-grid"
            role="group"
          >
            {paletteItems.map((item) => {
              const selected = effectiveColormap === item.value;
              return (
                <button
                  aria-pressed={selected}
                  className="fm-planar-cmap-card"
                  key={item.value}
                  type="button"
                  onClick={() =>
                    store.patchSpatialVisualization({
                      colormap: item.value,
                      ...(isDirectionColormap(item.value)
                        ? { component: "direction" }
                        : viz.component === "direction"
                          ? { component: "magnitude" }
                          : {}),
                    })
                  }
                >
                  <span
                    aria-hidden="true"
                    className="fm-planar-cmap-card__strip"
                    style={{ background: planarColormapGradientCss(item.value) }}
                  />
                  <span className="fm-planar-cmap-card__label">{item.label}</span>
                </button>
              );
            })}
          </div>
        </div>
        <div className="fm-inspector-form-field">
          <span className="fm-inspector-form-field__label">Range mode</span>
          <SegmentedControl
            aria-label="Range mode"
            columns={3}
            options={PLANAR_RANGE_MODE_ITEMS.map((item) => ({
              label: item.label,
              value: item.value,
            }))}
            value={viz.rangeMode}
            onValueChange={(nextMode) => {
              setRangeValidationError(null);
              const nextRange = planarRangeForMode(nextMode, {
                mode: viz.rangeMode,
                min: viz.rangeMin,
                max: viz.rangeMax,
              });
              store.patchSpatialVisualization({
                rangeMode: nextRange.mode,
                rangeMin: nextRange.min,
                rangeMax: nextRange.max,
              });
            }}
          />
          {rangeValidationError ? (
            <span className="fm-inspector-form-field__hint fm-inspector-form-field__hint--error">
              {rangeValidationError}
            </span>
          ) : null}
        </div>
        {viz.rangeMode === "manual" ? (
          <div className="fm-planar-crop-grid">
            <label className="fm-inspector-form-field">
              <span className="fm-inspector-form-field__label">Range minimum</span>
              <NumericDraftInput
                aria-label="Range minimum"
                commitOnChange
                value={typeof viz.rangeMin === "number" ? viz.rangeMin : null}
                onCommit={(next) => updateManualRangeNumber("min", next)}
              />
            </label>
            <label className="fm-inspector-form-field">
              <span className="fm-inspector-form-field__label">Range maximum</span>
              <NumericDraftInput
                aria-label="Range maximum"
                commitOnChange
                value={typeof viz.rangeMax === "number" ? viz.rangeMax : null}
                onCommit={(next) => updateManualRangeNumber("max", next)}
              />
            </label>
          </div>
        ) : null}
        <PlanarSliderRow
          formatValue={(value) => `${Math.round(value * 100)}%`}
          label="Surface opacity"
          max={1}
          min={0}
          step={0.05}
          value={viz.rasterOpacity}
          onChange={(rasterOpacity) => store.patchSpatialVisualization({ rasterOpacity })}
        />
        {mode === "3d" ? (
          <div className="fm-inspector-form-field">
            <InspectorPropertyRow label="Amplitude Alpha">
              <Switch
                aria-label="Toggle 3D amplitude-proportional alpha transparency"
                checked={viz.amplitudeAlpha3D}
                onCheckedChange={(amplitudeAlpha3D) =>
                  store.patchSpatialVisualization({ amplitudeAlpha3D })
                }
              />
            </InspectorPropertyRow>
            <span className="fm-inspector-form-field__hint">
              Transparency proportional to mode amplitude (0 amplitude becomes transparent).
            </span>
          </div>
        ) : null}
      </>
    ),
  };

  const vectorsSection: InspectorOverviewSection = {
    id: "vectors",
    title: "Vectors",
    icon: <ArrowUpRight aria-hidden="true" size={16} strokeWidth={1.75} />,
    summary: !vectorQuantity
      ? "Scalar field"
      : !viz.showArrows
        ? "Off"
        : `${viz.vectorScale.toFixed(1)}× · ${Math.round(viz.vectorOpacity * 100)}%`,
    defaultOpen: false,
    content: (
      <>
        <InspectorPropertyRow label="Show vectors">
          <Switch
            aria-label="Show vectors"
            checked={vectorsActive}
            disabled={!vectorQuantity}
            onCheckedChange={(showArrows) => store.patchSpatialVisualization({ showArrows })}
          />
        </InspectorPropertyRow>
        <PlanarSliderRow
          disabled={!vectorQuantity}
          formatValue={(value) => `${Math.round(value)}`}
          hint={vectorHint}
          label="Vector density"
          max={8000}
          min={100}
          step={100}
          value={viz.vectorBudget}
          onChange={(vectorBudget) => store.patchSpatialVisualization({ vectorBudget })}
        />
        <PlanarSliderRow
          disabled={!vectorQuantity}
          formatValue={(value) => `${value.toFixed(1)}×`}
          hint={vectorHint}
          label="Vector scale"
          max={3}
          min={0.2}
          step={0.1}
          value={viz.vectorScale}
          onChange={(vectorScale) => store.patchSpatialVisualization({ vectorScale })}
        />
        <PlanarSliderRow
          disabled={!vectorQuantity}
          formatValue={(value) => `${Math.round(value * 100)}%`}
          hint={vectorHint}
          label="Vector opacity"
          max={1}
          min={0}
          step={0.05}
          value={viz.vectorOpacity}
          onChange={(vectorOpacity) => store.patchSpatialVisualization({ vectorOpacity })}
        />
        <PlanarSliderRow
          disabled={!vectorQuantity}
          formatValue={(value) => `${value.toFixed(1)} px`}
          hint={vectorHint}
          label="Vector thickness"
          max={6}
          min={0.2}
          step={0.1}
          value={viz.vectorThickness}
          onChange={(vectorThickness) => store.patchSpatialVisualization({ vectorThickness })}
        />
        <div className="fm-inspector-form-field">
          <span className="fm-inspector-form-field__label">Vector length mode</span>
          <SegmentedControl<string>
            aria-label="Vector length mode"
            columns={2}
            disabled={!vectorQuantity}
            options={PLANAR_VECTOR_LENGTH_MODE_ITEMS.map((item) => ({
              label: item.label,
              value: item.value,
              disabled: !vectorQuantity,
            }))}
            value={viz.vectorLengthMode}
            onValueChange={(value) =>
              store.patchSpatialVisualization({
                vectorLengthMode: value as AnalyzeSpatialVectorLengthMode,
              })
            }
          />
        </div>
        <div className="fm-inspector-form-field">
          <span className="fm-inspector-form-field__label">Vector color mode</span>
          <SegmentedControl<string>
            aria-label="Vector color mode"
            columns={3}
            disabled={!vectorQuantity}
            options={PLANAR_VECTOR_COLOR_MODE_ITEMS.map((item) => ({
              label: item.label,
              value: item.value,
              disabled: !vectorQuantity,
            }))}
            value={viz.vectorColorMode}
            onValueChange={(value) =>
              store.patchSpatialVisualization({
                vectorColorMode: value as AnalyzeSpatialVectorColorMode,
              })
            }
          />
        </div>
        {viz.vectorColorMode === "monochrome" ? (
          <ColorField
            disabled={!vectorQuantity}
            label="Vector color"
            value={viz.vectorMonochromeColor}
            onChange={(vectorMonochromeColor) =>
              store.patchSpatialVisualization({ vectorMonochromeColor })
            }
          />
        ) : null}
      </>
    ),
  };

  const colorbarSection: InspectorOverviewSection = {
    id: "colorbar",
    title: "Colorbar",
    icon: <SlidersHorizontal aria-hidden="true" size={16} strokeWidth={1.75} />,
    summary: !viz.colorbarVisible
      ? "Hidden"
      : viz.colorbarLayout === "docked-right"
        ? "Right"
        : viz.colorbarLayout === "docked-bottom"
          ? "Bottom"
          : "Flow",
    defaultOpen: false,
    content: (
      <>
        <InspectorPropertyRow label="Show colorbar">
          <Switch
            aria-label="Toggle colorbar visibility"
            checked={viz.colorbarVisible}
            onCheckedChange={(colorbarVisible) =>
              store.patchSpatialVisualization({ colorbarVisible })
            }
          />
        </InspectorPropertyRow>
        <div className="fm-inspector-form-field">
          <span className="fm-inspector-form-field__label">Position &amp; Style</span>
          <SegmentedControl<AnalyzeSpatialColorbarLayout>
            aria-label="Colorbar layout"
            columns={3}
            disabled={!viz.colorbarVisible}
            options={COLORBAR_LAYOUT_OPTIONS}
            value={viz.colorbarLayout}
            onValueChange={(colorbarLayout) =>
              store.patchSpatialVisualization({
                colorbarVisible: true,
                colorbarLayout,
              })
            }
          />
        </div>
        {viz.colorbarVisible && viz.colorbarLayout === "floating" ? (
          <div className="fm-inspector-form-field">
            <span className="fm-inspector-form-field__label">
              Floating corner (or drag header)
            </span>
            <SegmentedControl<AnalyzeSpatialColorbarCorner>
              aria-label="Floating colorbar corner"
              columns={2}
              options={COLORBAR_CORNER_OPTIONS}
              value={viz.colorbarFloatingCorner}
              onValueChange={(colorbarFloatingCorner) =>
                store.patchSpatialVisualization({ colorbarFloatingCorner })
              }
            />
          </div>
        ) : null}
      </>
    ),
  };

  const modeSpecificSections: readonly InspectorOverviewSection[] =
    mode === "3d"
      ? [
          {
            id: "clipping",
            title: "Clipping & Section",
            icon: <Scissors aria-hidden="true" size={16} strokeWidth={1.75} />,
            summary: viz.clipEnabled
              ? `${viz.clipAxis.toUpperCase()} · ${viz.clipPositionPercent.toFixed(0)}%`
              : "Off",
            defaultOpen: false,
            content: (
              <>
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
              </>
            ),
          },
          {
            id: "quality",
            title: "Quality & Rendering",
            icon: <Settings2 aria-hidden="true" size={16} strokeWidth={1.75} />,
            summary: `${viz.renderMode3D === "scientific" ? "Scientific" : "Presentation"} · ${qualityProfileLabel}`,
            defaultOpen: false,
            content: (
              <>
                <Viewport3DVisualizationModeControl
                  value={viz.renderMode3D}
                  onValueChange={(renderMode3D) =>
                    store.patchSpatialVisualization({ renderMode3D })
                  }
                />
                <Viewport3DQualityControl
                  id="fm-analyze-3d-quality"
                  value={viz.qualityProfile3D}
                  onChange={(qualityProfile3D) =>
                    store.patchSpatialVisualization({ qualityProfile3D })
                  }
                />
              </>
            ),
          },
        ]
      : [];

  return (
    <aside
      aria-label={
        mode === "3d" ? "Analyze 3D Visualization Inspector" : "Analyze 2D Visualization Inspector"
      }
      className="fm-inspector"
      data-analyze-spatial-inspector={mode}
      data-domain="visualization"
      data-slot="inspector-root"
    >
      <header className="fm-inspector__header" data-slot="inspector-header">
        <div className="fm-inspector__identity" data-slot="inspector-identity">
          <span aria-hidden="true" className="fm-inspector__identity-icon">
            <Eye size={15} />
          </span>
          <div className="fm-inspector__identity-copy">
            <h2 className="fm-inspector__title">Visualization</h2>
            <div className="fm-inspector__subtitle">
              <span>{targetLabel}</span>
            </div>
          </div>
          <StatePill label={mode === "3d" ? "Analyze 3D" : "Analyze 2D"} tone="live" />
        </div>
      </header>

      <div className="fm-inspector__scroll">
        <div className="fm-inspector__body-inner">
          <div className="fm-inspector-panel grid min-w-0 gap-fm-inspector-group">
            <div className="fm-viz-view-switch" data-slot="visualization-view-switch">
              <span className="fm-viz-view-switch__label">View</span>
              <div className="fm-viz-view-switch__control">
                <SegmentedControl<"3d" | "2d">
                  aria-label="Visualization view mode"
                  className="w-full"
                  columns={2}
                  options={VIEW_MODE_OPTIONS}
                  value={mode}
                  onValueChange={handleViewModeChange}
                />
              </div>
            </div>

            <div
              className="fm-object-visualization-overview"
              data-slot="object-visualization-overview"
            >
              <InspectorOverviewFrame
                className="fm-object-visualization-overview__frame"
                metrics={[
                  {
                    label: "Display Passes",
                    value: `${enabledPassCount} enabled`,
                  },
                  {
                    label: "Quantity Source",
                    value: `${activeQuantity?.label ?? activeQuantityId} · ${formatComponentShort(
                      quickComponentValue,
                      vectorQuantity,
                    )}`,
                  },
                  {
                    label: "Dataset",
                    tone: activeFieldRef ? "success" : "neutral",
                    value: `${discretizationLabel} · ${constrainedQuantities.length} ${
                      constrainedQuantities.length === 1 ? "quantity" : "quantities"
                    }`,
                  },
                  {
                    label: mode === "3d" ? "Render Mode" : "Section Plane",
                    tone: "accent",
                    value:
                      mode === "3d"
                        ? viz.renderMode3D === "scientific"
                          ? "Scientific"
                          : "Presentation"
                        : `${viz.plane.toUpperCase()} · ${Math.round(viz.sliceFraction * 100)}%`,
                  },
                ]}
                primary={
                  <div className="grid min-w-0 gap-2">
                    <VisualizationDisplayPassesControl items={displayPassItems} />

                    {mode === "3d" ? (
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
                    ) : null}

                    <FormField
                      disabled={constrainedQuantities.length === 0}
                      label="Quantity"
                      type="select"
                      value={activeQuantityId}
                      onChange={(event) => handleQuantityChange(event.currentTarget.value)}
                    >
                      {constrainedQuantities.map((quantity) => (
                        <option key={quantity.id} value={quantity.id}>
                          {quantity.label} ({quantity.unit || "1"})
                        </option>
                      ))}
                    </FormField>

                    <div className="fm-inspector-form-field">
                      <span className="fm-inspector-form-field__label">Vector component</span>
                      <SegmentedControl<string>
                        aria-label="Vector component"
                        disabled={!vectorQuantity}
                        options={QUICK_VECTOR_COMPONENT_OPTIONS.map((option) => ({
                          label: option.label,
                          value: option.value,
                          disabled: !vectorQuantity,
                        }))}
                        value={quickComponentValue}
                        onValueChange={handleQuickComponentChange}
                      />
                      {!vectorQuantity ? (
                        <span className="fm-inspector-form-field__hint">
                          Scalar field — single component.
                        </span>
                      ) : null}
                    </div>
                  </div>
                }
                primaryClassName="fm-viz-display-card"
                primaryIcon={<Box aria-hidden="true" size={18} strokeWidth={1.5} />}
                primaryTitle="Display"
                sections={[
                  surfaceColoringSection,
                  vectorsSection,
                  colorbarSection,
                  ...modeSpecificSections,
                ]}
                sectionsClassName="fm-viz-nav-sections"
              />
            </div>

            {mode === "2d" ? (
              <div className="fm-viz-nav-sections">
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
              </div>
            ) : null}
          </div>
        </div>
      </div>
    </aside>
  );
}
