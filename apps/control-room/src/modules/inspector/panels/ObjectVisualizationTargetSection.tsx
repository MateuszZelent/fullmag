"use client";

import {
  Check,
  RotateCcw,
  Palette,
  ArrowUpRight,
  Eye,
  ArrowRightLeft,
  Box,
  SquareDashed,
} from "lucide-react";
import React, { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import {
  type FieldCatalogResource,
  type FieldMetaResource,
  type QuantityCatalogResource,
} from "@/kernel/api/apiTypes";
import { isFlowMajorTensorDescriptor, normalizeTensorProjection } from "@/kernel/api/tensorFieldProjection";
import { isScalarSpatialQuantityId, resolveCanonicalQuantityId, quantityUnitForColorbar, quantityCatalogEntrySpatialProjections } from "@/kernel/api/quantityIds";
import { primitiveMonoColorForRole } from "@/kernel/visualization/primitiveSurfaceColor";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import {
  SegmentedControl,
} from "@/shared/ui/SegmentedControl";
import { Slider } from "@/shared/ui/Slider";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";
import { Switch } from "@/shared/ui/Switch";
import { controlVariants } from "@/shared/ui/controlVariants";
import { cn } from "@/shared/utils/className";
import {
  type VisualizationGeometryScope,
  type SurfaceColorSource,
  type VisualizationTargetKind,
  type VisualizationTargetPatch,
  type VisualizationTargetRef,
  type VisualizationTargetSettings,
  type ViewportScalarRangeComponent,
  type ViewportScalarRangePolicy,
  visualizationTargetCapabilities,
} from "@/kernel/visualization/ObjectVisualizationController";
import type { Viewport3DRenderedScalarRangeQuery } from "@/modules/viewport-3d/public";
import {
  useFieldMetaResource,
} from "@/kernel/resources/studyRuntimeResources";
import { useVisualizationFieldMeta } from "@/kernel/resources/useVisualizationFieldMeta";
import { artifactSurfaceRangeKey, type ArtifactInspectorFieldBinding } from "@/kernel/visualization/artifactFieldSelection";
import { useViewport3DRenderedScalarRange } from "@/modules/viewport-3d/public";
import {
  AUTHORED_VECTOR_BUDGET_MAX,
  buildVisualizationPanelSections,
  displayPassTogglePatch,
  fieldMetaScopeQueryForVisualizationTarget,
  fieldCatalogQuantityAvailable,
  formatScalarColorbarValueWithDisplayUnit,
  geometryScopeVectorBudgetPatch,
  resolveSurfaceColorSourceItems,
  scalarColorPaletteGradientCss,
  scalarColorPalettePatch,
  scalarColorbarDisplayUnitItems,
  scalarColorbarSupportsDisplayUnits,
  SCALAR_COLOR_PALETTE_ITEMS,
  shouldShowSurfaceFieldColorbar,
  shouldShowVectorFieldColorbar,
  SURFACE_FIELD_PROJECTION_ITEMS,
  surfaceFieldProjectionModePatch,
  surfaceColorSourceFieldMetaComponent,
  vectorColorModeFieldMetaComponent,
  availableVectorAnchorCount,
  resolveVisualizationVectorBudgetValues,
  resolveVisualizationVectorScopeForTarget,
  geometryScopeDisplayPatch,
  groupVisualizationQuantityItems,
  quantitySourcePatch,
  regionVisualizationCarrierSupportsFieldMeta,
  regionVisualizationFieldWarning,
  renderModeDisplayPatch,
  resolveVisualizationDisplayMode,
  type VisualizationDisplayMode,
  type VisualizationVectorBudgetRange,
  type VisualizationVectorScopeIdentity,
  type TargetFieldAvailability,
  type RegionVisualizationCarrier,
  visualizationQuantityItems,
  visualizationQuantitySelectionState,
  type ScalarColorbarDisplayUnit,
  colorPickerInputValue,
} from "./ObjectVisualizationPanelModel";
import { VisualizationVectorAccountingRows } from "./VisualizationVectorAccountingRows";
import { SHARED_VECTOR_COLOR_MODE_ITEMS } from "../visualization/presentationSemantics";
import {
  visualizationSectionDisabledDescription,
} from "./ObjectVisualizationPanelAccessibility";
import {
  VisualizationDisplayPassesControl,
  VisualizationRenderModeControl,
  type VisualizationRenderModeValue,
} from "../visualization/VisualizationInspectorControls";
import { surfaceFieldStatus } from "./ObjectVisualizationHelpers";
import { FeedbackBanner } from "../primitives/FeedbackBanner";
import { FieldRow } from "../primitives/FieldRow";
import { InspectorGroup } from "../primitives/InspectorGroup";
import { colorValueLabel, computedRgbToHex, isThemeColorToken } from "@/shared/color/colorValueLabel";
import { InspectorPropertyRow } from "../primitives/InspectorPropertyRow";

function VisualizationSelectRow({
  disabled,
  items,
  label,
  onValueChange,
  placeholder,
  value,
}: {
  disabled?: boolean;
  items: ReadonlyArray<{ label: string; value: string }>;
  label: string;
  onValueChange: (value: string) => void;
  placeholder?: string;
  value: string;
}) {
  return (
    <InspectorPropertyRow label={label}>
      <Select
        disabled={disabled}
        value={value || undefined}
        onValueChange={onValueChange}
      >
        <SelectTrigger aria-label={label}>
          <SelectValue placeholder={placeholder ?? "Select option"} />
        </SelectTrigger>
        <SelectContent>
          {items.map((item) => (
            <SelectItem key={item.value} value={item.value}>
              {item.label}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    </InspectorPropertyRow>
  );
}

const GEOMETRY_SCOPES = [
  { label: "Surface", value: "surface" },
  { label: "Full", value: "full" },
];

const WIREFRAME_GEOMETRY_SCOPES = [
  { label: "Surface mesh", value: "surface" },
  { label: "Full volume mesh", value: "full" },
];

const RENDER_MODE_VALUES: readonly VisualizationRenderModeValue[] = [
  "surface",
  "surface+edges",
  "wireframe",
  "points",
  "off",
];

type PatchVisualizationTarget = (patchValue: VisualizationTargetPatch) => Promise<void>;
export type IsVisualizationFieldPending = (
  ...fields: Array<keyof VisualizationTargetPatch>
) => boolean;
type SectionDisabled = (
  id: ReturnType<typeof buildVisualizationPanelSections>[number]["id"],
) => boolean;

export function VisualizationDisplayPassesSection({
  artifactInspection = false,
  authoredMagnetizationAvailable = false,
  displaySettings,
  passControlsDisabled,
  patch,
  isFieldPending,
  renderWarning,
  settings,
  target,
  primitiveDisplayToggleVisible,
  presentationRole,
}: {
  artifactInspection?: boolean;
  authoredMagnetizationAvailable?: boolean;
  displaySettings: VisualizationTargetSettings;
  passControlsDisabled: boolean;
  patch: PatchVisualizationTarget;
  isFieldPending: IsVisualizationFieldPending;
  renderWarning: string | null;
  settings: VisualizationTargetSettings;
  target: VisualizationTargetRef;
  primitiveDisplayToggleVisible: boolean;
  presentationRole?: string | null;
}) {
  const capabilities = visualizationTargetCapabilities(target, artifactInspection);
  const vectorsPressed =
    (displaySettings.vectorsVisible ||
      (authoredMagnetizationAvailable &&
        target.kind !== "airbox" &&
        settings.vectorsVisible)) &&
    settings.visible;
  return (
    <div className="grid min-w-0 gap-0" data-slot="visualization-display-passes">
      {renderWarning ? (
        <FeedbackBanner kind="warning" message={renderWarning} />
      ) : null}

      <VisualizationDisplayPassesControl
        items={[
          {
            ariaLabel: "Toggle target visibility",
            disabled: isFieldPending("visible"),
            icon: <Eye size={13} strokeWidth={1.75} aria-hidden="true" />,
            id: "visible",
            label: "Visible",
            pressed: settings.visible,
            onToggle: () => void patch({ visible: !settings.visible }),
          },
          ...(capabilities.showBoundsControl
            ? [{
                ariaLabel: "Toggle target bounds",
                disabled: passControlsDisabled || isFieldPending("boundsVisible"),
                icon: <SquareDashed size={13} strokeWidth={1.75} aria-hidden="true" />,
                id: "bounds",
                label: "Bounds",
                pressed: displaySettings.boundsVisible && displaySettings.visible,
                onToggle: () => void patch(displayPassTogglePatch(settings, "boundsVisible")),
              }]
            : []),
          ...(primitiveDisplayToggleVisible
            ? [{
                ariaLabel: "Toggle monochrome primitive preview",
                disabled: passControlsDisabled || isFieldPending("primitiveVisible"),
                icon: <Box size={13} strokeWidth={1.75} aria-hidden="true" />,
                id: "primitive",
                label: "Primitive",
                pressed: Boolean(displaySettings.primitiveVisible && displaySettings.visible),
                onToggle: () => void patch({ primitiveVisible: !settings.primitiveVisible }),
              }]
            : []),
          ...(capabilities.supportsVectors
            ? [{
                ariaLabel: "Toggle vector field arrows",
                disabled: passControlsDisabled || isFieldPending("vectorsVisible"),
                icon: <ArrowRightLeft size={13} strokeWidth={1.75} aria-hidden="true" />,
                id: "vectors",
                label: "Vectors",
                pressed: vectorsPressed,
                onToggle: () => void patch(displayPassTogglePatch(settings, "vectorsVisible")),
              }]
            : []),
        ]}
      />

      {capabilities.showBoundsControl && settings.boundsVisible ? (
        <NumberField
          disabled={isFieldPending("boundsOpacityPercent") || passControlsDisabled}
          label="Bounds opacity"
          max={100}
          min={0}
          step={1}
          unit="%"
          value={settings.boundsOpacityPercent}
          onChange={(value) => void patch({ boundsOpacityPercent: value })}
        />
      ) : null}

      {primitiveDisplayToggleVisible && settings.primitiveVisible ? (
        <div className="grid min-w-0 gap-fm-inspector-row pt-fm-inspector-row">
          <ColorField
            disabled={isFieldPending("primitiveMonoColor")}
            label="Primitive color"
            value={primitiveMonoColorForRole(presentationRole, settings.primitiveMonoColor ?? settings.shaderMonoColor)}
            onChange={(value) => void patch({ primitiveMonoColor: value })}
          />
          <NumberField
            disabled={isFieldPending("primitiveOpacityPercent")}
            label="Primitive opacity"
            max={100}
            min={0}
            step={1}
            unit="%"
            value={settings.primitiveOpacityPercent ?? 100}
            onChange={(value) =>
              void patch({ primitiveOpacityPercent: value })
            }
          />
          <ViewportPreferenceScopeNote />
        </div>
      ) : primitiveDisplayToggleVisible ? (
        <ViewportPreferenceScopeNote />
      ) : null}
    </div>
  );
}


export function VisualizationRenderModeSection({
  artifactInspection = false,
  staleAirboxPreview = false,
  settings,
  displaySettings,
  passControlsDisabled,
  isFieldPending,
  patch,
  target,
}: {
  artifactInspection?: boolean;
  staleAirboxPreview?: boolean;
  settings: VisualizationTargetSettings;
  displaySettings: VisualizationTargetSettings;
  passControlsDisabled: boolean;
  isFieldPending: IsVisualizationFieldPending;
  patch: PatchVisualizationTarget;
  target: VisualizationTargetRef;
}) {
  const capabilities = visualizationTargetCapabilities(target, artifactInspection);
  // A field-colored surface waits for a quantity before it can draw. Keep its
  // selected mode editable while the user chooses that quantity.
  const currentMode = resolveVisualizationDisplayMode(passControlsDisabled ? displaySettings : settings);
  // A retained FEM mesh can show its edges even when field passes are stale.
  const preview = staleAirboxPreview && target.kind === "airbox";
  const renderModeOptions = RENDER_MODE_VALUES.filter(
    (option) =>
      option === "off" ||
      ((!preview || option === "wireframe") && capabilities.primaryRenderModes.includes(option)),
  );
  const unsupportedCurrentMode =
    currentMode !== "off" &&
    !capabilities.primaryRenderModes.includes(currentMode);
  const applyRenderMode = (value: VisualizationDisplayMode) => {
    const change = renderModeDisplayPatch(value);
    // A requested vector layer also falls back to edges on stale topology.
    if (preview && value === "off") change.vectorsVisible = false;
    void patch(change);
  };

  return (
    <div className="grid min-w-0 gap-1.5">
      {unsupportedCurrentMode ? (
        <FeedbackBanner
          kind="warning"
          message="This saved render mode is not available for this target. Choose a supported mode to replace it."
        />
      ) : null}
      <VisualizationRenderModeControl
        disabled={
          (preview ? !settings.visible : passControlsDisabled) ||
          isFieldPending(
            "renderMode",
            "shaderVisible",
            "wireframeVisible",
            "pointsVisible",
          )
        }
        options={renderModeOptions}
        value={currentMode}
        onValueChange={applyRenderMode}
      />
    </div>
  );
}


export function VisualizationSurfaceColoringSection({
  fieldMetaOverride,
  artifactFieldBinding,
  airboxFieldCarrierIdentity,
  patch,
  patchColor,
  isFieldPending,
  sectionDisabled,
  fieldCatalog,
  fieldCatalogLoading,
  fieldMetaTarget,
  onFieldCatalogRequest,
  regionCarrier,
  settings,
  target,
  authoredMagnetizationAvailable = false,
}: {
  fieldMetaOverride?: ReturnType<typeof useVisualizationFieldMeta>;
  artifactFieldBinding?: ArtifactInspectorFieldBinding;
  airboxFieldCarrierIdentity?: VisualizationVectorScopeIdentity | null;
  patch: PatchVisualizationTarget;
  patchColor: (
    field: "pointColor" | "shaderMonoColor" | "vectorMonoColor" | "wireframeColor",
    value: string,
  ) => void;
  isFieldPending: IsVisualizationFieldPending;
  sectionDisabled: SectionDisabled;
  fieldCatalog: { data: FieldCatalogResource | null; status: string };
  fieldCatalogLoading: boolean;
  fieldMetaTarget: VisualizationTargetRef;
  onFieldCatalogRequest: () => void;
  regionCarrier?: RegionVisualizationCarrier | null;
  settings: VisualizationTargetSettings;
  target: VisualizationTargetRef;
  /** When true and the active quantity is "m" with no backend field, shows the authored texture status. */
  authoredMagnetizationAvailable?: boolean;
}) {
  const colorbarComponent = surfaceColorSourceFieldMetaComponent(
    settings.surfaceColorSource,
    settings.activeQuantityId,
  );
  const scalarRangeComponent: ViewportScalarRangeComponent =
    isScalarSpatialQuantityId(settings.activeQuantityId)
      ? "scalar"
      : colorbarComponent === "x" ||
          colorbarComponent === "y" ||
          colorbarComponent === "z"
        ? colorbarComponent
        : "magnitude";
  const showColorbar = shouldShowSurfaceFieldColorbar(
    settings.surfaceColorSource,
    settings.activeQuantityId,
  );
  const fieldMetaQuantityAvailable =
    !fieldCatalogLoading &&
    fieldCatalogQuantityAvailable(fieldCatalog.data, settings.activeQuantityId);
  const fieldMetaScopeQuery = fieldMetaScopeQueryForVisualizationTarget(
    fieldMetaTarget,
    regionCarrier,
    airboxFieldCarrierIdentity,
  );
  const regionFieldWarning =
    target.kind === "region" ? regionVisualizationFieldWarning(regionCarrier) : null;
  const regionFieldMetaUnavailable =
    target.kind === "region" &&
    !regionVisualizationCarrierSupportsFieldMeta(regionCarrier);
  const showFieldMeta =
    showColorbar &&
    !regionFieldMetaUnavailable &&
    fieldMetaQuantityAvailable;
  const colorbarRangeIdentity = [
    settings.activeQuantityId,
    colorbarComponent ?? "none",
    fieldMetaScopeQuery.scope_kind ?? "full",
    fieldMetaScopeQuery.scope_id ?? "full",
    artifactFieldBinding?.identityKey ?? "",
  ].join(":");
  const historicalSurface = Boolean(artifactFieldBinding?.historical);
  const renderedRange = useViewport3DRenderedScalarRange({
    component: historicalSurface ? colorbarComponent ?? "scalar" : colorbarComponent,
    quantityId: settings.activeQuantityId,
    scopeId: historicalSurface ? artifactFieldBinding?.query?.scope_id : fieldMetaScopeQuery.scope_id,
    scopeKind: historicalSurface ? artifactFieldBinding?.query?.scope_kind : viewportRenderedRangeScopeKind(fieldMetaScopeQuery.scope_kind),
    inspectionKey: historicalSurface ? artifactSurfaceRangeKey(artifactFieldBinding?.expectedOwner ?? null, artifactFieldBinding?.query ?? null, settings.surfaceProjectionMode, artifactFieldBinding?.presentationTarget) ?? "unavailable-artifact-owner" : null,
  });
  const ownFieldMeta = useVisualizationFieldMeta({
    binding: artifactFieldBinding,
    component: colorbarComponent ?? null,
    enabled: showFieldMeta && !fieldMetaOverride,
    quantityId: settings.activeQuantityId,
    ...fieldMetaScopeQuery,
  });
  const fieldMeta = fieldMetaOverride ?? ownFieldMeta;
  const surfaceColoringDisabled =
    sectionDisabled("surface-coloring") &&
    !(authoredMagnetizationAvailable && settings.visible && settings.shaderVisible);
  const manualRangeSummaryActive =
    !historicalSurface &&
    !artifactFieldBinding &&
    !fieldMetaOverride &&
    settings.scalarRangePolicy?.mode === "manual" &&
    typeof settings.scalarRangePolicy.min === "number" &&
    typeof settings.scalarRangePolicy.max === "number" &&
    Number.isFinite(settings.scalarRangePolicy.min) &&
    Number.isFinite(settings.scalarRangePolicy.max) &&
    settings.scalarRangePolicy.min < settings.scalarRangePolicy.max;
  const surfaceSummary = settings.surfaceColorSource === "solid"
    ? "Solid color"
    : `By Quantity • ${settings.activeQuantityId ?? "H_eff"} (${manualRangeSummaryActive ? "Manual" : "Auto"})`;
  return (
    <InspectorGroup
      collapsible
      defaultOpen={false}
      icon={<Palette size={16} strokeWidth={1.75} />}
      summary={surfaceSummary}
      title="Surface Coloring"
      variant="nav"
    >
      {regionFieldWarning ? (
        <FeedbackBanner
          kind="warning"
          message={regionFieldWarning}
        />
      ) : null}
      <VisualizationSelectRow
        disabled={surfaceColoringDisabled}
        items={resolveSurfaceColorSourceItems(settings.activeQuantityId)}
        label="Color source"
        value={settings.surfaceColorSource}
        onValueChange={(nextValue) => {
          const surfaceColorSource = nextValue as SurfaceColorSource;
          if (surfaceColorSource !== "solid") {
            onFieldCatalogRequest();
          }
          void patch({ surfaceColorSource });
        }}
      />
      <VisualizationSelectRow
        disabled={
          isFieldPending("surfaceProjectionMode") ||
          surfaceColoringDisabled ||
          settings.surfaceColorSource === "solid"
        }
        items={SURFACE_FIELD_PROJECTION_ITEMS}
        label="Projection"
        value={settings.surfaceProjectionMode}
        onValueChange={(nextValue) =>
          void patch(surfaceFieldProjectionModePatch(nextValue))
        }
      />
      {showFieldMeta ? (
        <ScalarColorbarControl
          disabled={isFieldPending("scalarColorPalette") || surfaceColoringDisabled}
          allowManualRange={
            !historicalSurface && !artifactFieldBinding && !fieldMetaOverride
          }
          fieldMeta={fieldMeta}
          palette={settings.scalarColorPalette}
          patch={patch}
          quantityId={settings.activeQuantityId}
          rangePreferenceComponent={scalarRangeComponent}
          rangeIdentity={colorbarRangeIdentity}
          renderedRange={renderedRange}
          scalarRangePolicy={
            !historicalSurface && !artifactFieldBinding && !fieldMetaOverride
              ? settings.scalarRangePolicy
              : undefined
          }
          requireRenderedRange={historicalSurface}
          allowCachedRange={!artifactFieldBinding?.historical}
        />
      ) : null}
      {showFieldMeta ? (
        <InspectorPropertyRow label="Viewport colorbar">
          <Switch
            aria-label="Add colorbar to viewport"
            checked={settings.viewportColorbarVisible}
            disabled={isFieldPending("viewportColorbarVisible") || surfaceColoringDisabled}
            onCheckedChange={(checked: boolean) =>
              void patch({ viewportColorbarVisible: checked })
            }
          />
        </InspectorPropertyRow>
      ) : null}
      {settings.surfaceColorSource === "solid" ? (
        <ColorField
          disabled={isFieldPending("shaderMonoColor") || surfaceColoringDisabled}
          label="Solid color"
          value={settings.shaderMonoColor}
          onChange={(value) => patchColor("shaderMonoColor", value)}
        />
      ) : null}
      <NumberField
        disabled={isFieldPending("surfaceOpacityPercent") || surfaceColoringDisabled}
        label="Surface opacity"
        max={100}
        min={0}
        step={1}
        unit="%"
        value={settings.surfaceOpacityPercent}
        onChange={(value) => void patch({ surfaceOpacityPercent: value })}
      />
      <InspectorPropertyRow label="Field status">
        <span className="font-fm-mono text-fm-control text-fm-secondary">
          {authoredMagnetizationAvailable &&
          resolveCanonicalQuantityId(settings.activeQuantityId) === "m" &&
          !fieldCatalogQuantityAvailable(fieldCatalog.data, "m")
            ? "Authored initial texture (m)"
            : surfaceFieldStatus(
                settings.surfaceColorSource,
                fieldCatalog.data,
                fieldCatalog.status,
              )}
        </span>
      </InspectorPropertyRow>
    </InspectorGroup>
  );
}

export function validateManualScalarRangeInput(
  minText: string,
  maxText: string,
): { error: string | null; max: number | null; min: number | null } {
  const min = minText.trim() === "" ? null : Number(minText);
  const max = maxText.trim() === "" ? null : Number(maxText);
  if (
    min === null ||
    max === null ||
    !Number.isFinite(min) ||
    !Number.isFinite(max)
  ) {
    return {
      error: "Enter finite numeric minimum and maximum values.",
      max,
      min,
    };
  }
  if (min >= max) {
    return {
      error: "Minimum must be less than maximum.",
      max,
      min,
    };
  }
  return { error: null, max, min };
}

function ScalarRangeControls({
  disabled,
  metadataRange,
  patch,
  quantityId,
  rangePreferenceComponent,
  renderedRange,
  scalarRangePolicy,
}: {
  disabled: boolean;
  metadataRange: { max: number; min: number } | null;
  patch: PatchVisualizationTarget;
  quantityId: string;
  rangePreferenceComponent: ViewportScalarRangeComponent;
  renderedRange: { max: number; min: number } | null;
  scalarRangePolicy?: ViewportScalarRangePolicy;
}) {
  const manualRange = scalarRangePolicy?.mode === "manual"
    ? validateManualScalarRangeInput(
        String(scalarRangePolicy.min ?? ""),
        String(scalarRangePolicy.max ?? ""),
      )
    : null;
  const manualRangeActive = Boolean(manualRange && !manualRange.error);
  const [rangeModeDraft, setRangeModeDraft] = useState<"auto" | "manual" | null>(null);
  const [minDraft, setMinDraft] = useState(
    manualRangeActive ? String(scalarRangePolicy?.min) : "",
  );
  const [maxDraft, setMaxDraft] = useState(
    manualRangeActive ? String(scalarRangePolicy?.max) : "",
  );
  const [rangeInputError, setRangeInputError] = useState<string | null>(null);
  const minInputRef = useRef<HTMLInputElement | null>(null);
  const maxInputRef = useRef<HTMLInputElement | null>(null);
  const rangeInputErrorId = useId();
  const selectedRangeMode =
    rangeModeDraft ?? (manualRangeActive ? "manual" : "auto");

  const commitManualRange = (min: number, max: number) => {
    if (min >= max || !Number.isFinite(min) || !Number.isFinite(max)) return;
    void patch({
      scalarRangePreference: {
        component: rangePreferenceComponent,
        policy: {
          max,
          min,
          mode: "manual",
          scale: "linear",
          symmetric: false,
        },
        quantityId,
      },
    });
  };

  const updateManualRangeDraft = () => {
    const result = validateManualScalarRangeInput(
      minInputRef.current?.value ?? "",
      maxInputRef.current?.value ?? "",
    );
    setRangeInputError(result.error);
  };

  const applyManualRange = () => {
    const result = validateManualScalarRangeInput(
      minInputRef.current?.value ?? minDraft,
      maxInputRef.current?.value ?? maxDraft,
    );
    setRangeInputError(result.error);
    if (!result.error && result.min !== null && result.max !== null) {
      commitManualRange(result.min, result.max);
    }
  };

  const changeRangeMode = (nextMode: string) => {
    if (nextMode === "auto") {
      setRangeModeDraft("auto");
      setRangeInputError(null);
      void patch({
        scalarRangePreference: {
          component: rangePreferenceComponent,
          policy: {
            max: null,
            min: null,
            mode: "auto",
            scale: "linear",
            symmetric: false,
          },
          quantityId,
        },
      });
      return;
    }
    if (nextMode !== "manual") return;
    setRangeModeDraft("manual");
    const seedRange = manualRangeActive &&
        scalarRangePolicy?.min != null &&
        scalarRangePolicy.max != null
      ? { max: scalarRangePolicy.max, min: scalarRangePolicy.min }
      : renderedRange ?? metadataRange;
    const nextMinText = seedRange ? String(seedRange.min) : "";
    const nextMaxText = seedRange ? String(seedRange.max) : "";
    setMinDraft(nextMinText);
    setMaxDraft(nextMaxText);
    const result = validateManualScalarRangeInput(nextMinText, nextMaxText);
    setRangeInputError(result.error);
  };

  const applyRangeOnEnter = (event: React.KeyboardEvent<HTMLInputElement>) => {
    if (event.key !== "Enter") return;
    event.preventDefault();
    applyManualRange();
  };

  return (
    <>
      <VisualizationSelectRow
        disabled={disabled}
        items={[
          { label: "Auto", value: "auto" },
          { label: "Manual", value: "manual" },
        ]}
        label="Color range"
        value={selectedRangeMode}
        onValueChange={changeRangeMode}
      />
      {selectedRangeMode === "manual" ? (
        <InspectorPropertyRow label="Manual color limits" layout="stacked">
          <div className="grid min-w-0 grid-cols-2 gap-2">
            <label className="grid min-w-0 gap-1 text-fm-control text-fm-secondary">
              <span>Minimum</span>
              <Input
                aria-describedby={rangeInputError ? rangeInputErrorId : undefined}
                aria-invalid={Boolean(rangeInputError)}
                aria-label="Manual color range minimum"
                className={cn("min-w-0 font-fm-mono", controlVariants({ density: "compact" }))}
                disabled={disabled}
                defaultValue={minDraft}
                ref={minInputRef}
                step="any"
                type="number"
                onKeyDown={applyRangeOnEnter}
                onChange={updateManualRangeDraft}
              />
            </label>
            <label className="grid min-w-0 gap-1 text-fm-control text-fm-secondary">
              <span>Maximum</span>
              <Input
                aria-describedby={rangeInputError ? rangeInputErrorId : undefined}
                aria-invalid={Boolean(rangeInputError)}
                aria-label="Manual color range maximum"
                className={cn("min-w-0 font-fm-mono", controlVariants({ density: "compact" }))}
                disabled={disabled}
                defaultValue={maxDraft}
                ref={maxInputRef}
                step="any"
                type="number"
                onKeyDown={applyRangeOnEnter}
                onChange={updateManualRangeDraft}
              />
            </label>
          </div>
          <Button
            disabled={disabled || Boolean(rangeInputError)}
            onClick={applyManualRange}
            size="sm"
            type="button"
            variant="secondary"
          >
            Apply range
          </Button>
          {rangeInputError ? (
            <div id={rangeInputErrorId}>
              <FeedbackBanner kind="warning" message={rangeInputError} />
            </div>
          ) : manualRangeActive ? (
            <p role="note" className="text-fm-control text-fm-secondary">
              Values outside this range are clipped to the nearest color.
            </p>
          ) : (
            <p role="note" className="text-fm-control text-fm-secondary">
              Enter finite limits with minimum below maximum, then apply them. The current data range stays active until then.
            </p>
          )}
        </InspectorPropertyRow>
      ) : null}
    </>
  );
}

export function ScalarColorbarControl({
  allowCachedRange = true,
  allowManualRange = true,
  requireRenderedRange = false,
  disabled,
  fieldMeta,
  palette,
  patch,
  quantityId,
  rangeIdentity,
  rangePreferenceComponent = "magnitude",
  renderedRange,
  scalarRangePolicy,
}: {
  allowCachedRange?: boolean;
  allowManualRange?: boolean;
  requireRenderedRange?: boolean;
  disabled: boolean;
  fieldMeta: ReturnType<typeof useFieldMetaResource>;
  palette: string;
  patch: PatchVisualizationTarget;
  quantityId: string;
  rangeIdentity: string;
  rangePreferenceComponent?: ViewportScalarRangeComponent;
  renderedRange: { max: number; min: number } | null;
  scalarRangePolicy?: ViewportScalarRangePolicy;
}) {
  const [displayUnit, setDisplayUnit] =
    useState<ScalarColorbarDisplayUnit>("");
  const cachedRange = useScalarColorbarRangeCache(rangeIdentity);
  React.useEffect(() => {
    if (
      fieldMeta.data?.stats &&
      typeof fieldMeta.data.stats.min === "number" &&
      typeof fieldMeta.data.stats.max === "number"
    ) {
      rememberScalarColorbarRange(rangeIdentity, fieldMeta.data);
    }
  }, [fieldMeta.data, rangeIdentity]);
  const visibleMeta = fieldMeta.data ?? (allowCachedRange ? cachedRange : null);
  const manualRange = scalarRangePolicy?.mode === "manual"
    ? validateManualScalarRangeInput(
        String(scalarRangePolicy.min ?? ""),
        String(scalarRangePolicy.max ?? ""),
      )
    : null;
  const manualRangeActive =
    allowManualRange && Boolean(manualRange && !manualRange.error);
  const metadataRange =
    typeof visibleMeta?.stats?.min === "number" &&
    Number.isFinite(visibleMeta.stats.min) &&
    typeof visibleMeta.stats.max === "number" &&
    Number.isFinite(visibleMeta.stats.max)
      ? { max: visibleMeta.stats.max, min: visibleMeta.stats.min }
      : null;
  const rangeControlsKey = JSON.stringify([
    rangeIdentity,
    quantityId,
    rangePreferenceComponent,
    scalarRangePolicy?.mode ?? "auto",
    scalarRangePolicy?.min ?? "",
    scalarRangePolicy?.max ?? "",
  ]);
  const stats = manualRangeActive
    ? renderedRange
    : requireRenderedRange
      ? fieldMeta.status === "ready" && visibleMeta && !fieldMeta.error && !fieldMeta.refreshError
        ? renderedRange
        : null
      : renderedRange ?? visibleMeta?.stats;
  const unit =
    visibleMeta?.unit?.trim() ||
    quantityUnitForColorbar(visibleMeta?.quantity_id ?? quantityId);
  const supportsDisplayUnitToggle =
    scalarColorbarSupportsDisplayUnits(unit);
  const displayUnitItems = scalarColorbarDisplayUnitItems(unit);
  const effectiveDisplayUnit =
    displayUnitItems.some((item) => item.value === displayUnit)
      ? displayUnit
      : displayUnitItems[0]?.value ?? "";
  const minLabel =
    typeof stats?.min === "number"
      ? formatScalarColorbarValueWithDisplayUnit(
          stats.min,
          unit,
          effectiveDisplayUnit,
        )
      : null;
  const maxLabel =
    typeof stats?.max === "number"
      ? formatScalarColorbarValueWithDisplayUnit(
          stats.max,
          unit,
          effectiveDisplayUnit,
        )
      : null;
  const dataRange =
    minLabel && maxLabel
      ? `${minLabel} to ${maxLabel}`
      : manualRangeActive
        ? "waiting for the manual range to render"
      : fieldMeta.error || fieldMeta.refreshError
        ? "field range unavailable"
      : fieldMeta.status === "ready"
        ? "range unavailable"
        : "loading field range";
  return (
    <div className="fm-inspector-colorbar-control">
      <VisualizationSelectRow
        disabled={disabled}
        items={SCALAR_COLOR_PALETTE_ITEMS}
        label="Color map"
        value={palette}
        onValueChange={(nextValue) => void patch(scalarColorPalettePatch(nextValue))}
      />
      {supportsDisplayUnitToggle ? (
        <VisualizationSelectRow
          disabled={disabled}
          items={displayUnitItems}
          label="Display unit"
          value={effectiveDisplayUnit}
          onValueChange={(nextValue) =>
            setDisplayUnit(nextValue as ScalarColorbarDisplayUnit)
          }
        />
      ) : null}
      {allowManualRange ? (
        <ScalarRangeControls
          key={rangeControlsKey}
          disabled={disabled}
          metadataRange={metadataRange}
          patch={patch}
          quantityId={quantityId}
          rangePreferenceComponent={rangePreferenceComponent}
          renderedRange={renderedRange}
          scalarRangePolicy={scalarRangePolicy}
        />
      ) : null}
      <div role="img"
        className="fm-inspector-colorbar"
        aria-label={
          minLabel && maxLabel
            ? `Scalar color range: ${visibleMeta?.quantity_id ?? quantityId}, ${minLabel} to ${maxLabel}`
            : "Scalar color map preview waiting for field range"
        }
      >
        <span className="fm-inspector-colorbar__limit">
          {minLabel ?? ""}
        </span>
        <span
          aria-hidden="true"
          className="fm-inspector-colorbar__ramp"
          style={{
            background: scalarColorPaletteGradientCss(palette),
          }}
        />
        <span className="fm-inspector-colorbar__limit">
          {maxLabel ?? ""}
        </span>
      </div>
      <FieldRow
        label={manualRangeActive || requireRenderedRange ? "Rendered range" : "Data range"}
        value={dataRange}
      />
      {manualRangeActive && metadataRange ? (
        <FieldRow
          label="Data range"
          value={`${formatScalarColorbarValueWithDisplayUnit(metadataRange.min, unit, effectiveDisplayUnit)} to ${formatScalarColorbarValueWithDisplayUnit(metadataRange.max, unit, effectiveDisplayUnit)}`}
        />
      ) : null}
      {fieldMeta.error || fieldMeta.refreshError ? <FeedbackBanner kind="error" message={(fieldMeta.error ?? fieldMeta.refreshError)?.message ?? "Field range unavailable"} /> : null}
    </div>
  );
}

const SCALAR_COLORBAR_RANGE_CACHE_MAX = 32;
const scalarColorbarRangeCache = new Map<string, FieldMetaResource>();
const scalarColorbarRangeListeners = new Set<() => void>();

function subscribeScalarColorbarRangeCache(listener: () => void): () => void {
  scalarColorbarRangeListeners.add(listener);
  return () => {
    scalarColorbarRangeListeners.delete(listener);
  };
}

function rememberScalarColorbarRange(
  identity: string,
  data: FieldMetaResource,
): void {
  scalarColorbarRangeCache.delete(identity);
  scalarColorbarRangeCache.set(identity, data);
  while (scalarColorbarRangeCache.size > SCALAR_COLORBAR_RANGE_CACHE_MAX) {
    const oldest = scalarColorbarRangeCache.keys().next().value;
    if (!oldest) break;
    scalarColorbarRangeCache.delete(oldest);
  }
  for (const listener of scalarColorbarRangeListeners) {
    listener();
  }
}

function useScalarColorbarRangeCache(
  identity: string,
): FieldMetaResource | null {
  return React.useSyncExternalStore(
    subscribeScalarColorbarRangeCache,
    () => scalarColorbarRangeCache.get(identity) ?? null,
    () => null,
  );
}

function viewportRenderedRangeScopeKind(
  scopeKind: string | null | undefined,
): Viewport3DRenderedScalarRangeQuery["scopeKind"] {
  switch (scopeKind) {
    case "airbox":
    case "full":
    case "object":
    case "part":
    case "selection":
      return scopeKind;
    default:
      return null;
  }
}

export function VisualizationQuantitySection({
  acDcActive = true,
  conductor,
  elasticSolid = false,
  executionRequired = false,
  fieldCatalog,
  fieldCatalogLoading,
  fieldCatalogError,
  fieldCatalogRefreshWarning,
  quantityCatalog,
  onFieldCatalogRequest,
  patch,
  isFieldPending,
  settings,
  targetFieldAvailability,
  targetKind,
  authoredMagnetizationAvailable = false,
}: {
  acDcActive?: boolean;
  conductor?: boolean;
  elasticSolid?: boolean;
  executionRequired?: boolean;
  fieldCatalog: FieldCatalogResource | null;
  fieldCatalogLoading: boolean;
  fieldCatalogError?: string | null;
  fieldCatalogRefreshWarning?: string | null;
  quantityCatalog: QuantityCatalogResource | null;
  onFieldCatalogRequest: () => void;
  patch: PatchVisualizationTarget;
  isFieldPending: IsVisualizationFieldPending;
  settings: VisualizationTargetSettings;
  targetFieldAvailability?: ReadonlyMap<string, TargetFieldAvailability>;
  targetKind?: VisualizationTargetKind;
  /** When true, injects "Magnetization (initial texture)" as a selectable item. */
  authoredMagnetizationAvailable?: boolean;
}) {
  const quantityItems = visualizationQuantityItems(
    settings.activeQuantityId,
    targetKind,
    fieldCatalog,
    quantityCatalog,
    targetFieldAvailability,
    authoredMagnetizationAvailable,
    conductor,
    acDcActive,
    elasticSolid,
  );
  const groupedQuantityItems = groupVisualizationQuantityItems(quantityItems, quantityCatalog);
  const { selectedValue, summary, status } = visualizationQuantitySelectionState({
    activeQuantityId: settings.activeQuantityId, items: quantityItems,
    loading: fieldCatalogLoading, error: fieldCatalogError, executionRequired,
  });
  const quantityFeedbackId = useId();
  const [quantityMenuOpen, setQuantityMenuOpen] = useState(false);
  const quantityPending = isFieldPending("activeQuantityId");
  const noQuantities = quantityItems.length === 0;
  const selectedQuantity = selectedValue ? quantityCatalog?.quantities.find((entry) =>
    resolveCanonicalQuantityId(entry.id) === resolveCanonicalQuantityId(selectedValue),
  ) : undefined;
  const descriptor = selectedQuantity?.tensor;
  const tensorOptions = quantityCatalogEntrySpatialProjections(selectedQuantity);
  return (
    <>
    <InspectorPropertyRow label="Quantity source" layout="stacked">
      <div className="fm-quantity-source-control flex w-full min-w-0 flex-col gap-1">
      <Select
        disabled={executionRequired || !settings.visible || fieldCatalogLoading || Boolean(fieldCatalogError) || noQuantities}
        open={quantityMenuOpen}
        onOpenChange={(open) => {
          if (!open || !quantityPending) setQuantityMenuOpen(open);
        }}
        value={selectedValue}
        onValueChange={(quantityId) => {
          if (quantityPending) return;
          const patchValue = quantitySourcePatch(settings, quantityId);
          const nextQuantity = quantityCatalog?.quantities.find((entry) => entry.id === quantityId);
          if (isFlowMajorTensorDescriptor(nextQuantity?.tensor)) {
            const options = quantityCatalogEntrySpatialProjections(nextQuantity);
            if (options.length === 0) return;
            patchValue.tensorProjection = options[0].value;
            patchValue.surfaceColorSource = "colormap";
            patchValue.vectorsVisible = false;
          }
          const nextSurfaceColorSource =
            patchValue.surfaceColorSource ?? settings.surfaceColorSource;
          if (nextSurfaceColorSource !== "solid") {
            onFieldCatalogRequest();
          }
          void patch(patchValue);
        }}
      >
        {/* Keep the trigger focusable while saving so closing the menu can
            restore focus. The controlled menu and value guard block reentry. */}
        <SelectTrigger aria-label="Quantity source" aria-describedby={quantityFeedbackId} aria-invalid={Boolean(fieldCatalogError) || undefined} aria-busy={quantityPending || undefined} aria-disabled={quantityPending || undefined}>
          <SelectValue placeholder={summary}>{summary}</SelectValue>
        </SelectTrigger>
        <SelectContent>
          {groupedQuantityItems.length > 1
            ? groupedQuantityItems.map((group) => (
                <SelectGroup key={group.group}>
                  <SelectLabel>{group.label}</SelectLabel>
                  {group.items.map((quantity) => (
                    <SelectItem disabled={quantity.disabled} key={quantity.value} value={quantity.value}>
                      {quantity.label}
                    </SelectItem>
                  ))}
                </SelectGroup>
              ))
            : quantityItems.map((quantity) => (
                <SelectItem disabled={quantity.disabled} key={quantity.value} value={quantity.value}>
                  {quantity.label}
                </SelectItem>
              ))}
        </SelectContent>
      </Select>
      <p id={quantityFeedbackId} role={fieldCatalogError ? "alert" : "status"} className="fm-quantity-source-help m-0 text-fm-help leading-snug text-fm-muted">
        {fieldCatalogError ?? (fieldCatalogRefreshWarning
          ? `Catalog refresh failed: ${fieldCatalogRefreshWarning}. Keeping the last verified catalog for this target.`
          : status === "loading" ? "Loading the field catalog for this target…" : "Only fields supported on this target are listed. Display settings do not start a simulation.")}
      </p>
      </div>
    </InspectorPropertyRow>
    {status === "selected" && selectedQuantity?.unit ? <FieldRow label="Field unit" value={selectedQuantity.unit} /> : null}
    {status === "selected" && authoredMagnetizationAvailable && resolveCanonicalQuantityId(selectedValue ?? "") === "m" && !fieldCatalogQuantityAvailable(fieldCatalog, "m") ? (
      <p role="status" className="fm-quantity-source-empty">Showing authored initial magnetization (m). Build the mesh or grid to materialize discretized solver fields.</p>
    ) : null}
    {status === "execution-required" ? <p role="status" className="fm-quantity-source-empty">Select a source and execution above to load its field catalog. No simulation is started by this selection.</p> : null}
    {status === "unavailable" ? <p role="status">The selected quantity is not available for this target. Choose an available field or check its computation status.</p> : null}
    {status === "empty" ? <p role="status" className="fm-quantity-source-empty">
      {targetKind === "airbox"
        ? "No verified field is available on the Universe sampling mesh. Visible geometry or mesh points alone do not contain field values. Check the selected execution and its sampling domain."
        : "No compatible field is available for this target. Check the selected source, execution status, and sampling domain."}
    </p> : null}
    {isFlowMajorTensorDescriptor(descriptor) ? (
      <>
      <VisualizationSelectRow
        disabled={!settings.visible || isFieldPending("tensorProjection")}
        items={tensorOptions}
        label="Tensor projection"
        placeholder="Select tensor projection"
        value={settings.tensorProjection ?? ""}
        onValueChange={(nextValue) => {
          const tensorProjection = normalizeTensorProjection(nextValue);
          if (tensorProjection && tensorOptions.some((option) => option.value === tensorProjection)) void patch({ tensorProjection, surfaceColorSource: "colormap" });
        }}
      />
      </>
    ) : null}
    </>
  );
}

export function VisualizationPointsSection({
  patch,
  patchColor,
  isFieldPending,
  sectionDisabled,
  settings,
}: {
  patch: PatchVisualizationTarget;
  patchColor: (field: "pointColor", value: string) => void;
  isFieldPending: IsVisualizationFieldPending;
  sectionDisabled: SectionDisabled;
  settings: VisualizationTargetSettings;
}) {
  return (
    <InspectorGroup title="Points">
      <ColorField
        disabled={isFieldPending("pointColor") || sectionDisabled("points")}
        label="Point color"
        value={settings.pointColor}
        onChange={(value) => patchColor("pointColor", value)}
      />
      <NumberField
        disabled={isFieldPending("pointOpacityPercent") || sectionDisabled("points")}
        label="Point opacity"
        max={100}
        min={0}
        step={1}
        unit="%"
        value={settings.pointOpacityPercent}
        onChange={(value) => void patch({ pointOpacityPercent: value })}
      />
    </InspectorGroup>
  );
}

export function VisualizationWireframeSection({
  patchColor,
  patchNumber,
  isFieldPending,
  sectionDisabled,
  settings,
}: {
  patchColor: (field: "wireframeColor", value: string) => void;
  patchNumber: (field: "wireframeOpacityPercent", value: number) => void;
  isFieldPending: IsVisualizationFieldPending;
  sectionDisabled: SectionDisabled;
  settings: VisualizationTargetSettings;
}) {
  return (
    <InspectorGroup title="Wireframe">
      <ColorField disabled={isFieldPending("wireframeColor") || sectionDisabled("wireframe")} label="Wireframe color" value={settings.wireframeColor} onChange={(value) => patchColor("wireframeColor", value)} />
      <NumberField disabled={isFieldPending("wireframeOpacityPercent") || sectionDisabled("wireframe")} label="Wireframe opacity" max={100} min={0} step={1} unit="%" value={settings.wireframeOpacityPercent} onChange={(value) => patchNumber("wireframeOpacityPercent", value)} />
    </InspectorGroup>
  );
}

export function VisualizationVectorsSection({
  authoredMagnetizationAvailable = false,
  fieldMetaOverride,
  inspectionPresentation,
  artifactFieldBinding,
  airboxFieldCarrierIdentity,
  fieldCatalog,
  fieldCatalogLoading,
  fieldMetaTarget,
  meshParts,
  onTogglePartVectors,
  patch,
  patchColor,
  patchNumber,
  isFieldPending,
  regionCarrier,
  sceneCap,
  sectionDisabled,
  settings,
  target,
  targetKind,
  vectorBudgetRange,
  vectorCapacity,
  visualizationRevision,
  vectorTopologyHash,
}: {
  authoredMagnetizationAvailable?: boolean;
  fieldMetaOverride?: ReturnType<typeof useVisualizationFieldMeta>;
  artifactFieldBinding?: ArtifactInspectorFieldBinding;
  airboxFieldCarrierIdentity?: VisualizationVectorScopeIdentity | null;
  fieldCatalog: { data: FieldCatalogResource | null; status: string };
  fieldCatalogLoading: boolean;
  fieldMetaTarget: VisualizationTargetRef;
  meshParts?: ReadonlyArray<{
    actionTargetLabel: string;
    id: string;
    label: string;
    vectorsVisible: boolean;
  }>;
  onTogglePartVectors?: (partId: string, visible: boolean) => void;
  patch: PatchVisualizationTarget;
  patchColor: (field: "vectorMonoColor", value: string) => void;
  patchNumber: (
    field:
      | "vectorAlphaPercent"
      | "vectorBudget"
      | "vectorLengthScale"
      | "vectorSurfaceOffsetScale"
      | "vectorThickness",
    value: number,
  ) => void;
  isFieldPending: IsVisualizationFieldPending;
  regionCarrier?: RegionVisualizationCarrier | null;
  sceneCap: number;
  sectionDisabled: SectionDisabled;
  settings: VisualizationTargetSettings;
  target: VisualizationTargetRef;
  targetKind: VisualizationTargetKind;
  vectorBudgetRange: VisualizationVectorBudgetRange;
  inspectionPresentation?: import("@/modules/viewport-3d/public").Viewport3DArtifactInspectionPresentation | null;
  vectorCapacity: import("@/kernel/visualization/visualizationVectorCapacity").VisualizationVectorCapacityDescriptor | null;
  visualizationRevision: string | number | null;
  vectorTopologyHash: string | null;
}) {
  const supportsVectorSurfaceOffset =
    visualizationTargetCapabilities(target, artifactFieldBinding?.presentationTarget?.kind === "airbox").supportsVectorSurfaceOffset;
  const colorbarComponent = vectorColorModeFieldMetaComponent(
    settings.vectorColorMode,
    settings.activeQuantityId,
  );
  const showColorbar = shouldShowVectorFieldColorbar(
    settings.vectorColorMode,
    settings.activeQuantityId,
  );
  const fieldMetaQuantityAvailable =
    !fieldCatalogLoading &&
    fieldCatalogQuantityAvailable(fieldCatalog.data, settings.activeQuantityId);
  const fieldMetaScopeQuery = fieldMetaScopeQueryForVisualizationTarget(
    fieldMetaTarget,
    regionCarrier,
    airboxFieldCarrierIdentity,
  );
  const regionFieldWarning =
    target.kind === "region" ? regionVisualizationFieldWarning(regionCarrier) : null;
  const regionFieldMetaUnavailable =
    target.kind === "region" &&
    !regionVisualizationCarrierSupportsFieldMeta(regionCarrier);
  const showFieldMeta =
    showColorbar &&
    !regionFieldMetaUnavailable &&
    fieldMetaQuantityAvailable;
  const ownFieldMeta = useVisualizationFieldMeta({
    binding: artifactFieldBinding,
    component: colorbarComponent ?? null,
    enabled: showFieldMeta && !fieldMetaOverride,
    quantityId: settings.activeQuantityId,
    ...fieldMetaScopeQuery,
  });
  const fieldMeta = fieldMetaOverride ?? ownFieldMeta;
  const colorbarRangeIdentity = [
    "vectors",
    settings.activeQuantityId,
    colorbarComponent ?? "none",
    fieldMetaScopeQuery.scope_kind ?? "full",
    fieldMetaScopeQuery.scope_id ?? "full",
    artifactFieldBinding?.identityKey ?? "",
  ].join(":");
  const renderedRange = useViewport3DRenderedScalarRange({
    component: colorbarComponent,
    quantityId: settings.activeQuantityId,
    scopeId: fieldMetaScopeQuery.scope_id,
    scopeKind: viewportRenderedRangeScopeKind(fieldMetaScopeQuery.scope_kind),
  });
  const authoredVectorsAvailable = Boolean(
    authoredMagnetizationAvailable &&
      targetKind !== "airbox" &&
      settings.visible &&
      settings.vectorsVisible,
  );
  const effectiveVectorBudgetRange: VisualizationVectorBudgetRange =
    authoredVectorsAvailable && vectorBudgetRange.max === null
      ? {
          ...vectorBudgetRange,
          max: AUTHORED_VECTOR_BUDGET_MAX,
          min: 0,
          step: 1,
        }
      : vectorBudgetRange;
  const budgetValues = resolveVisualizationVectorBudgetValues({
    range: effectiveVectorBudgetRange,
    requestedBudget: settings.vectorBudget,
    sceneCap,
  });
  const vectorBudgetMax = budgetValues.max ?? 0;
  const vectorBudgetUnavailable = budgetValues.max === null;
  const vectorBudgetValue = budgetValues.normalizedRequested;
  const effectiveAllocation = budgetValues.effective;
  const vectorScope = resolveVisualizationVectorScopeForTarget(
    target,
    airboxFieldCarrierIdentity,
  );
  const vectorsUnavailable =
    sectionDisabled("vectors") && !authoredVectorsAvailable;
  const vectorColorPending = isFieldPending("vectorColorMode");

  const vectorsSummary = settings.geometryScope
    ? `${settings.geometryScope === "surface" ? "Surface" : "Volume"} • Density Auto`
    : "Surface • Density Auto";
  return (
    <InspectorGroup
      collapsible
      defaultOpen={false}
      icon={<ArrowUpRight size={16} strokeWidth={1.75} />}
      summary={vectorsSummary}
      title="Vectors"
      variant="nav"
    >
      <ViewportPreferenceScopeNote />
      <VisualizationRadioGroup
        disabled={vectorsUnavailable || vectorColorPending}
        disabledDescription={visualizationSectionDisabledDescription({
          disabled: vectorsUnavailable || vectorColorPending,
          pending: vectorColorPending,
          requiredPass: "Vectors",
          requiredPassEnabled: settings.vectorsVisible,
          targetVisible: settings.visible,
        })}
        items={[
          ...SHARED_VECTOR_COLOR_MODE_ITEMS,
          { label: "X component", value: "x" },
          { label: "Y component", value: "y" },
          { label: "Z component", value: "z" },
        ]}
        label="Vector coloring"
        value={settings.vectorColorMode}
        onValueChange={(value) => void patch({ vectorColorMode: value })}
      />
      {regionFieldWarning && showColorbar ? (
        <FeedbackBanner kind="warning" message={regionFieldWarning} />
      ) : null}
      {showFieldMeta ? (
        <ScalarColorbarControl
          disabled={vectorsUnavailable || isFieldPending("scalarColorPalette")}
          fieldMeta={fieldMeta}
          palette={settings.scalarColorPalette}
          patch={patch}
          quantityId={settings.activeQuantityId}
          rangeIdentity={colorbarRangeIdentity}
          renderedRange={artifactFieldBinding?.historical ? null : renderedRange}
          allowCachedRange={!artifactFieldBinding?.historical}
        />
      ) : null}
      {showFieldMeta ? (
        <InspectorPropertyRow label="Viewport colorbar">
          <Switch
            aria-label="Add vector colorbar to viewport"
            checked={settings.viewportColorbarVisible}
            disabled={vectorsUnavailable || isFieldPending("viewportColorbarVisible")}
            onCheckedChange={(checked: boolean) =>
              void patch({ viewportColorbarVisible: checked })
            }
          />
        </InspectorPropertyRow>
      ) : null}
      {settings.vectorColorMode === "monochrome" ? (
        <ColorField
          disabled={vectorsUnavailable || isFieldPending("vectorMonoColor")}
          label="Vector color"
          value={settings.vectorMonoColor}
          onChange={(value) => patchColor("vectorMonoColor", value)}
        />
      ) : null}
      <div className="fm-viz-vector-subgroup">
        <NumberField disabled={vectorsUnavailable || isFieldPending("vectorAlphaPercent")} label="Vector opacity" max={100} min={0} step={1} unit="%" value={settings.vectorAlphaPercent} onChange={(value) => patchNumber("vectorAlphaPercent", value)} />
        <NumberField disabled={vectorsUnavailable || isFieldPending("vectorThickness")} label="Thickness" max={8} min={0.1} step={0.1} value={settings.vectorThickness} onChange={(value) => patchNumber("vectorThickness", value)} />
        <NumberField disabled={vectorsUnavailable} label="Arrow length" max={5} min={0.1} step={0.1} unit="×" value={settings.vectorLengthScale} onChange={(value) => patchNumber("vectorLengthScale", value)} />
      </div>
      <div className="fm-viz-vector-subgroup">
        <NumberField
          disabled={vectorsUnavailable || isFieldPending("vectorBudget") || vectorBudgetUnavailable}
          label="Arrow budget"
          max={vectorBudgetMax}
          min={effectiveVectorBudgetRange.min}
          step={effectiveVectorBudgetRange.step}
          value={vectorBudgetValue}
          onChange={(value) => patchNumber("vectorBudget", value)}
        />
      </div>
      <div className="fm-viz-vector-accounting">
        <VisualizationVectorAccountingRows
          ownedCounts={inspectionPresentation}
          anchorKind={vectorBudgetRange.anchorKind}
          availableAnchorCount={availableVectorAnchorCount(vectorBudgetRange)}
          capacity={vectorCapacity}
          currentTopologyHash={vectorTopologyHash}
          exact={vectorBudgetRange.exact}
          expectedGeneration={vectorBudgetRange.generation}
          expectedQuantityId={settings.activeQuantityId}
          expectedScopeId={vectorScope.scopeId}
          expectedScopeKind={vectorScope.scopeKind}
          expectedVisualizationRevision={visualizationRevision}
          effectiveAllocation={effectiveAllocation}
          requestedBudget={budgetValues.requested}
          sceneCap={budgetValues.policyCap}
          targetId={target.id}
          targetKind={targetKind}
        />
      </div>
      <div className="fm-visualization-toggle-grid fm-visualization-toggle-grid--vectors">
        <ToggleButton
          active={settings.vectorCenteringEnabled}
          disabled={vectorsUnavailable || isFieldPending("vectorCenteringEnabled")}
          disabledDescription={visualizationSectionDisabledDescription({
            disabled: vectorsUnavailable || isFieldPending("vectorCenteringEnabled"),
            pending: isFieldPending("vectorCenteringEnabled"),
            requiredPass: "Vectors",
            requiredPassEnabled: settings.vectorsVisible,
            targetVisible: settings.visible,
          })}
          label="Centered arrows"
          onClick={() =>
            void patch({
              vectorCenteringEnabled: !settings.vectorCenteringEnabled,
            })
          }
        />
        {supportsVectorSurfaceOffset && (
          <ToggleButton
            active={settings.vectorSurfaceOffsetEnabled}
            disabled={vectorsUnavailable || isFieldPending("vectorSurfaceOffsetEnabled")}
            disabledDescription={visualizationSectionDisabledDescription({
              disabled: vectorsUnavailable || isFieldPending("vectorSurfaceOffsetEnabled"),
              pending: isFieldPending("vectorSurfaceOffsetEnabled"),
              requiredPass: "Vectors",
              requiredPassEnabled: settings.vectorsVisible,
              targetVisible: settings.visible,
            })}
            label="Lift above surface"
            onClick={() =>
              void patch({
                vectorSurfaceOffsetEnabled:
                  !settings.vectorSurfaceOffsetEnabled,
              })
            }
          />
        )}
      </div>
      {supportsVectorSurfaceOffset && settings.vectorSurfaceOffsetEnabled ? (
        <NumberField disabled={vectorsUnavailable || isFieldPending("vectorSurfaceOffsetScale")} label="Extra surface gap" max={1} min={0} step={0.01} value={settings.vectorSurfaceOffsetScale} onChange={(value) => patchNumber("vectorSurfaceOffsetScale", value)} />
      ) : null}
      {artifactFieldBinding?.historical && settings.geometryScope === "surface" && settings.vectorSurfaceOffsetEnabled ? <FieldRow label="Surface lift" value="Display offset; field sample positions unchanged" /> : null}
      {meshParts && meshParts.length > 1 && onTogglePartVectors && (
        <fieldset className="fm-visualization-part-toggles" aria-label="Object target vector visibility">
          <span className="fm-visualization-part-toggles__label">Object surfaces</span>
          {meshParts.map((part) => (
            <div key={part.id} className="fm-visualization-part-toggle flex items-center justify-between gap-2">
              <div className="min-w-0">
                <span className="block truncate">{part.label}</span>
                <span className="fm-visualization-part-toggle__target block text-xs text-fm-muted">
                  {part.actionTargetLabel}
                </span>
              </div>
              <Switch
                aria-label={`Toggle vectors on ${part.label}`}
                checked={part.vectorsVisible}
                disabled={vectorsUnavailable || isFieldPending("vectorsVisible")}
                onCheckedChange={(checked) => onTogglePartVectors(part.id, checked)}
              />
            </div>
          ))}
        </fieldset>
      )}
    </InspectorGroup>
  );
}

function ViewportPreferenceScopeNote() {
  return (
    <p className="fm-visualization-scope-note" role="note">
      Viewport-only settings. Not saved or shared.
    </p>
  );
}

function displayControlDisabledDescription(
  passControlsDisabled: boolean,
  targetVisible: boolean,
  pending: boolean,
): string | undefined {
  if (!targetVisible) return "Target is hidden.";
  if (pending) return "Saving display changes.";
  return undefined;
}

export function VisualizationGeometryScopeSection({
  passControlsDisabled,
  isFieldPending,
  patch,
  sceneCap,
  settings,
  vectorBudgetRange,
  vectorBudgetRanges,
}: {
  passControlsDisabled: boolean;
  isFieldPending: IsVisualizationFieldPending;
  patch: PatchVisualizationTarget;
  sceneCap: number;
  settings: VisualizationTargetSettings;
  vectorBudgetRange: VisualizationVectorBudgetRange;
  vectorBudgetRanges: Record<
    VisualizationGeometryScope,
    VisualizationVectorBudgetRange
  >;
}) {
  return (
    <InspectorGroup title="Geometry Scope">
      <VisualizationRadioGroup
        disabled={passControlsDisabled || isFieldPending("geometryScope")}
        disabledDescription={displayControlDisabledDescription(passControlsDisabled, settings.visible, isFieldPending("geometryScope"))}
        items={GEOMETRY_SCOPES}
        label="Geometry scope"
        value={settings.geometryScope}
        onValueChange={(value) =>
          void patch({
            ...geometryScopeDisplayPatch(settings, value as VisualizationGeometryScope),
            ...geometryScopeVectorBudgetPatch({
              currentRange:
                vectorBudgetRanges[settings.geometryScope] ?? vectorBudgetRange,
              geometryScope: value as VisualizationGeometryScope,
              nextRange: vectorBudgetRanges[value as VisualizationGeometryScope],
              sceneCap,
              settings,
            }),
          })
        }
      />
    </InspectorGroup>
  );
}

export function VisualizationWireframeGeometryScopeSection({
  passControlsDisabled,
  isFieldPending,
  patch,
  settings,
}: {
  passControlsDisabled: boolean;
  isFieldPending: IsVisualizationFieldPending;
  patch: PatchVisualizationTarget;
  settings: VisualizationTargetSettings;
}) {
  return (
    <InspectorGroup title="Wireframe mesh">
      <SegmentedControl
        aria-label="Wireframe mesh"
        disabled={passControlsDisabled}
        pending={isFieldPending("wireframeGeometryScope")}
        options={WIREFRAME_GEOMETRY_SCOPES}
        value={settings.wireframeGeometryScope}
        onValueChange={(value) =>
          void patch({ wireframeGeometryScope: value as VisualizationGeometryScope })
        }
      />
      <p className="m-0 text-fm-help leading-snug text-fm-muted">
        Surface mesh limits edges to the outside. Full volume mesh includes interior edges.
        During navigation, the viewport shows a lighter surface preview; after movement stops,
        the selected edge set returns.
      </p>
    </InspectorGroup>
  );
}

export function VisualizationOverridesSection({
  childRegionOverrideCount,
  childRegionTargets,
  childRegionPending,
  feedback,
  mutationError,
  mutationStatus,
  onReset,
  onResetChildRegions,
  onRetry,
  resetLabel,
}: {
  childRegionOverrideCount: number;
  childRegionTargets: number;
  childRegionPending: boolean;
  feedback: string | null;
  mutationError: string | null;
  mutationStatus: "acknowledged" | "idle" | "inflight" | "queued" | "rejected" | "retrying";
  onReset: () => void;
  onResetChildRegions: () => void;
  onRetry: () => void;
  resetLabel: string;
}) {
  return (
    <InspectorGroup collapsible defaultOpen={false} title="Diagnostics & overrides">
      <div className="fm-inspector-toolbar">
        <Button size="sm" type="button" variant="ghost" onClick={onReset}>
          <RotateCcw size={12} aria-hidden="true" />
          {resetLabel}
        </Button>
        {childRegionTargets > 0 ? (
          <Button
            size="sm"
            type="button"
            disabled={childRegionPending || childRegionOverrideCount === 0}
            variant="ghost"
            onClick={onResetChildRegions}
          >
            <RotateCcw size={12} aria-hidden="true" />
            Clear child region overrides
          </Button>
        ) : null}
        {mutationStatus === "rejected" ? (
          <Button size="sm" type="button" variant="ghost" onClick={onRetry}>
            Retry display update
          </Button>
        ) : null}
      </div>
      {feedback && <FeedbackBanner kind="error" message={feedback} />}
      {mutationError ? <FeedbackBanner kind="error" message={mutationError} /> : null}
    </InspectorGroup>
  );
}

export function ColorField({
  disabled,
  label,
  value,
  onChange,
}: {
  disabled?: boolean;
  label: string;
  value: string;
  onChange: (value: string) => void;
}) {
  const inputId = useId();
  const swatchRef = useRef<HTMLSpanElement>(null);
  const pickerRef = useRef<HTMLInputElement>(null);
  const themeToken = isThemeColorToken(value);
  const seedPicker = useCallback(() => {
    const hex = swatchRef.current && typeof getComputedStyle === "function"
      ? computedRgbToHex(getComputedStyle(swatchRef.current)?.backgroundColor)
      : null;
    if (hex && pickerRef.current) pickerRef.current.value = hex;
    else if (!themeToken && pickerRef.current) pickerRef.current.value = colorPickerInputValue(value);
  }, [themeToken, value]);
  useEffect(() => {
    seedPicker();
    if (typeof MutationObserver !== "function" || typeof document === "undefined" || !document.documentElement) {
      return undefined;
    }
    const observer = new MutationObserver(seedPicker);
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme"],
    });
    return () => observer.disconnect();
  }, [seedPicker, value]);
  return (
    <InspectorPropertyRow label={label}>
      <div
        className="flex min-w-0 w-full items-center justify-end gap-2"
        data-slot="visualization-color-control"
      >
        <span
          aria-hidden="true"
          className="fm-inspector-color-value__swatch"
          ref={swatchRef}
          style={value ? { background: value } : undefined}
        />
        <Input
          aria-label={`${label} picker`}
          className="fm-viz-color-swatch h-fm-control-sm w-fm-control-sm shrink-0 cursor-pointer rounded-fm-control border border-fm-subtle bg-fm-canvas p-1 disabled:cursor-not-allowed disabled:border-fm-disabled-border disabled:bg-fm-disabled disabled:opacity-100"
          defaultValue={themeToken ? undefined : colorPickerInputValue(value)}
          disabled={disabled}
          id={inputId}
          ref={pickerRef}
          type="color"
          onChange={(event) => onChange(event.currentTarget.value)}
          onFocus={seedPicker}
          onPointerDown={seedPicker}
        />
        <Input
          aria-label={`${label} value`}
          className={cn(
            "min-w-0 flex-1 font-fm-mono",
            controlVariants({ density: "compact" }),
          )}
          disabled={disabled}
          placeholder={colorValueLabel(value)}
          type="text"
          value={themeToken ? "" : value}
          onChange={(event) => onChange(event.currentTarget.value)}
        />
      </div>
    </InspectorPropertyRow>
  );
}

export function NumberField({
  disabled,
  label,
  max = 100,
  min = 0,
  step = 1,
  unit,
  value,
  onChange,
}: {
  disabled?: boolean;
  label: string;
  max?: number;
  min?: number;
  step?: number;
  unit?: string;
  value: number;
  onChange: (value: number) => void;
}) {
  const [draftOverride, setDraftOverride] = useState<number | null>(null);
  const [controlInput, setControlInput] = useState({ value, min, max, step });
  if (
    controlInput.value !== value || controlInput.min !== min ||
    controlInput.max !== max || controlInput.step !== step
  ) {
    setControlInput({ value, min, max, step });
    setDraftOverride(null);
  }
  const displayValue = draftOverride ?? value;
  const pendingCommitFrameRef = useRef<number | null>(null);
  const pendingCommitValueRef = useRef<number | null>(null);
  const onChangeRef = useRef(onChange);

  useLayoutEffect(() => {
    onChangeRef.current = onChange;
  }, [onChange]);

  useLayoutEffect(() => {
    return () => {
      const frame = pendingCommitFrameRef.current;
      if (frame !== null && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(frame);
        pendingCommitFrameRef.current = null;
      }
      pendingCommitValueRef.current = null;
    };
  }, [value, min, max, step]);

  const commitValueInAnimationFrame = (nextValue: number) => {
    pendingCommitValueRef.current = nextValue;
    if (pendingCommitFrameRef.current !== null) return;
    if (typeof requestAnimationFrame !== "function") {
      const valueToCommit = pendingCommitValueRef.current;
      pendingCommitValueRef.current = null;
      if (valueToCommit !== null) onChangeRef.current(valueToCommit);
      return;
    }
    pendingCommitFrameRef.current = requestAnimationFrame(() => {
      pendingCommitFrameRef.current = null;
      const valueToCommit = pendingCommitValueRef.current;
      pendingCommitValueRef.current = null;
      if (valueToCommit !== null) onChangeRef.current(valueToCommit);
    });
  };
  const displayLabel = `${formatNumericControlValue(displayValue, step)}${unit ?? ""}`;

  return (
    <InspectorPropertyRow
      label={
        <span className="flex w-full min-w-0 items-baseline justify-between gap-3">
          <span>{label}</span>
          <output className="shrink-0 font-fm-mono text-fm-control font-semibold text-fm-primary">
            {displayLabel}
          </output>
        </span>
      }
      layout="stacked"
    >
      <Slider
        aria-label={label}
        className="w-full"
        data-slot="visualization-number-control"
        disabled={disabled}
        max={max}
        min={min}
        step={step}
        valueText={(v) => `${formatNumericControlValue(v, step)}${unit ?? ""}`}
        value={[displayValue]}
        onValueChange={([nextValue]: number[]) => {
          if (nextValue !== undefined) setDraftOverride(nextValue);
        }}
        onValueCommit={([nextValue]: number[]) => {
          if (nextValue !== undefined) {
            setDraftOverride(nextValue);
            commitValueInAnimationFrame(nextValue);
          }
        }}
      />
    </InspectorPropertyRow>
  );
}

function formatNumericControlValue(value: number, step: number): string {
  const decimals = step >= 1 ? 0 : Math.min(3, Math.ceil(-Math.log10(step)));
  return value.toFixed(decimals);
}

export function VisualizationToggleButton({
  active,
  disabled,
  disabledDescription,
  label,
  onClick,
}: {
  active: boolean;
  disabled?: boolean;
  disabledDescription?: string;
  label: string;
  onClick: () => void;
}) {
  const descriptionId = useId();
  return (
    <Button
      aria-describedby={disabledDescription ? descriptionId : undefined}
      aria-pressed={active}
      className="fm-visualization-toggle"
      data-active={active}
      disabled={disabled}
      size="sm"
      type="button"
      variant="ghost"
      onClick={onClick}
    >
      {active ? <Check aria-hidden="true" size={12} /> : null}
      {label}
      {disabledDescription ? (
        <span className="fm-visually-hidden" id={descriptionId}>
          {disabledDescription}
        </span>
      ) : null}
    </Button>
  );
}

const ToggleButton = VisualizationToggleButton;

export function VisualizationRadioGroup<T extends string>({
  disabled,
  disabledDescription,
  items,
  label,
  value,
  onValueChange,
}: {
  disabled?: boolean;
  disabledDescription?: string;
  items: Array<{ label: string; value: T }>;
  label: string;
  value: T;
  onValueChange: (next: T) => void;
}) {
  return (
    <InspectorPropertyRow
      description={disabled ? disabledDescription : undefined}
      label={label}
      layout="stacked"
    >
      <SegmentedControl
        aria-label={label}
        className="w-full"
        columns={items.length <= 2 ? 2 : items.length > 4 ? 3 : 4}
        disabled={disabled}
        options={items}
        value={value}
        onValueChange={onValueChange}
      />
    </InspectorPropertyRow>
  );
}
