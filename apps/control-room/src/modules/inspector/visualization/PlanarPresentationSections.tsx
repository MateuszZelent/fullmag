"use client";

import { AlertTriangle, Gauge, Grid3X3, Info } from "lucide-react";

import type {
  PlanarFieldSource,
  VisualizationStateResource,
} from "@/kernel/api/apiTypes";
import type { FieldMapCapability } from "@/kernel/visualization/planarCapabilities";
import {
  formatSectionLength,
  resolveEffectiveRasterSmoothing,
  type PlanarRasterSmoothingMode,
  type PlanarResolutionPreset,
} from "@/kernel/visualization/planarSectionModel";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";

import { FieldRow } from "../primitives/FieldRow";
import { FormField } from "../primitives/FormField";
import { InspectorGroup } from "../primitives/InspectorGroup";
import { ColorField } from "../panels/ObjectVisualizationTargetSection";
import {
  PLANAR_QUALITY_ITEMS,
  planarInteractionPatch,
  planarResolutionPatch,
} from "./presentationSemantics";
import { PlanarSliderRow } from "./PlanarSliderRow";

type Planar = NonNullable<VisualizationStateResource["planar"]>;
type PlanarPatch = NonNullable<Parameters<(patch: { planar: Partial<Planar> }) => void>[0]["planar"]>;

export type PlanarFmcsBoundaryMode = "both" | "boundary" | "interior";

const FEM_SHADING_OPTIONS = [
  { label: "Nodal Smooth", value: "smooth" },
  { label: "Flat / Nearest", value: "nearest" },
] as const;

const FMCS_BOUNDARY_MODE_OPTIONS = [
  { label: "Both", value: "both" },
  { label: "Boundary", value: "boundary" },
  { label: "Interior", value: "interior" },
] as const;

function resolveFmcsBoundaryMode(
  layers: Pick<Planar["layers"], "boundaries" | "mesh">,
): PlanarFmcsBoundaryMode {
  if (layers.mesh && layers.boundaries) return "both";
  if (layers.boundaries && !layers.mesh) return "boundary";
  return "interior";
}

function fmcsBoundaryModePatch(
  layers: Planar["layers"],
  mode: PlanarFmcsBoundaryMode,
): PlanarPatch {
  if (mode === "both") return { layers: { ...layers, mesh: true, boundaries: true } };
  if (mode === "boundary") return { layers: { ...layers, mesh: false, boundaries: true } };
  return { layers: { ...layers, mesh: true, boundaries: false } };
}

function presetShortLabel(preset: PlanarResolutionPreset, index: number): string {
  if (preset.label.startsWith("Native")) return "1:1";
  const match = /^(1\/\d+)/.exec(preset.label);
  return match?.[1] ?? (index === 0 ? "1:1" : `${preset.width}×${preset.height}`);
}

export function PlanarWireframeSection({
  disabled = false,
  hasOverride,
  reason,
  style,
  onReset,
  onStyleChange,
}: {
  disabled?: boolean;
  hasOverride: boolean;
  reason?: string;
  style: Planar["wireframe_style"];
  onReset: () => void;
  onStyleChange: (style: Planar["wireframe_style"]) => void;
}) {
  return (
    <InspectorGroup
      collapsible
      defaultOpen
      summary={`${Math.round(style.opacity * 100)}%`}
      title="Wireframe"
      variant="nav"
    >
      <FieldRow
        label="Target style"
        value={reason ?? (hasOverride ? "Target override" : "Global fallback")}
      />
      <ColorField
        disabled={disabled}
        label="Wireframe color"
        value={style.color}
        onChange={(color) => onStyleChange({ ...style, color })}
      />
      <PlanarSliderRow
        disabled={disabled}
        formatValue={(value) => `${Math.round(value * 100)}%`}
        hint={reason}
        label="Wireframe opacity"
        max={1}
        min={0}
        step={0.05}
        value={style.opacity}
        onChange={(opacity) => onStyleChange({ ...style, opacity })}
      />
      <div className="fm-inspector-toolbar">
        <Button
          disabled={disabled || !hasOverride}
          size="sm"
          type="button"
          variant="secondary"
          onClick={onReset}
        >
          Reset wireframe override
        </Button>
      </div>
    </InspectorGroup>
  );
}

export function PlanarPointsSection({
  style,
  patch,
}: {
  style: Planar["point_style"];
  patch: (next: PlanarPatch) => void;
}) {
  return (
    <InspectorGroup
      collapsible
      defaultOpen
      summary={`${style.size.toFixed(1)} px · ${Math.round(style.opacity * 100)}%`}
      title="Points"
      variant="nav"
    >
      <ColorField
        label="Point color"
        value={style.color}
        onChange={(color) => patch({ point_style: { ...style, color } })}
      />
      <PlanarSliderRow
        formatValue={(value) => `${Math.round(value * 100)}%`}
        label="Point opacity"
        max={1}
        min={0}
        step={0.05}
        value={style.opacity}
        onChange={(opacity) => patch({ point_style: { ...style, opacity } })}
      />
      <PlanarSliderRow
        formatValue={(value) => `${value.toFixed(1)} px`}
        label="Point size"
        max={24}
        min={0.5}
        step={0.5}
        value={style.size}
        onChange={(size) => patch({ point_style: { ...style, size } })}
      />
    </InspectorGroup>
  );
}

export function PlanarQualitySection({
  boundariesCapability,
  canOpenMeshQuality = false,
  capability,
  cellSpacing,
  cutElementCount,
  discretization,
  interaction,
  layers,
  meshCodec,
  meshTruncated,
  quality,
  rasterSmoothing = "auto",
  resolution,
  resolutionPresets = [],
  showZoomControl = false,
  onOpenMeshQuality,
  onRasterSmoothingChange,
  patch,
}: {
  boundariesCapability?: FieldMapCapability;
  canOpenMeshQuality?: boolean;
  capability: FieldMapCapability;
  cellSpacing?: readonly [number, number] | null;
  cutElementCount?: number | null;
  discretization?: string | null;
  interaction: Planar["interaction"];
  layers?: Planar["layers"];
  meshCodec?: string | null;
  meshTruncated?: { cap: number; segmentCount: number } | null;
  quality: Planar["quality"];
  rasterSmoothing?: PlanarRasterSmoothingMode;
  resolution: Planar["resolution"];
  resolutionPresets?: readonly PlanarResolutionPreset[];
  showZoomControl?: boolean;
  onOpenMeshQuality?: () => void;
  onRasterSmoothingChange?: (mode: PlanarRasterSmoothingMode) => void;
  patch: (next: PlanarPatch) => void;
}) {
  const hint = capability.enabled
    ? undefined
    : capability.reasonCode === "quantity_not_spatial"
      ? "The selected quantity is not spatially sampleable."
      : capability.reasonCode?.replaceAll("_", " ");
  const normalizedLane = discretization?.trim().toLowerCase();
  const isFem = normalizedLane === "fem" || meshCodec === "fmcs.v4";
  const isFdm = normalizedLane === "fdm" || meshCodec === "fmfg.v1";
  const isFmcsV4 = meshCodec === "fmcs.v4" || boundariesCapability?.enabled === true;
  const activePreset = resolutionPresets.find(
    (preset) => preset.width === resolution.width && preset.height === resolution.height,
  );
  const quickPresets = resolutionPresets.slice(0, 3);
  const effectiveSmoothing = resolveEffectiveRasterSmoothing(rasterSmoothing, discretization);
  const boundaryMode = layers ? resolveFmcsBoundaryMode(layers) : "both";

  const codecLabel = meshCodec === "fmcs.v4"
    ? "FMCS v4"
    : meshCodec === "fmfg.v1"
      ? "FMFG v1"
      : isFem
        ? "FEM"
        : isFdm
          ? "FDM"
          : null;
  const summaryParts = [
    codecLabel,
    isFem && typeof cutElementCount === "number" && cutElementCount > 0
      ? `${cutElementCount.toLocaleString()} el.`
      : activePreset
        ? presetShortLabel(activePreset, resolutionPresets.indexOf(activePreset))
        : `${resolution.width}×${resolution.height}`,
  ].filter(Boolean);

  return (
    <InspectorGroup
      collapsible
      defaultOpen
      icon={<Grid3X3 aria-hidden="true" size={16} strokeWidth={1.75} />}
      summary={summaryParts.join(" · ")}
      title="Mesh & Discretization"
      variant="nav"
    >
      {resolutionPresets.length > 0 ? (
        <>
          <div className="fm-inspector-form-field" data-slot="planar-fdm-resolution-presets">
            <span className="fm-inspector-form-field__label">Native grid</span>
            <SegmentedControl<string>
              aria-label="Native grid preset"
              columns={quickPresets.length >= 3 ? 3 : quickPresets.length === 2 ? 2 : undefined}
              disabled={!capability.enabled}
              options={quickPresets.map((preset, index) => ({
                label: presetShortLabel(preset, index),
                value: `${preset.width}x${preset.height}`,
                disabled: !capability.enabled,
              }))}
              value={activePreset ? `${activePreset.width}x${activePreset.height}` : ""}
              onValueChange={(value) => {
                const preset = resolutionPresets.find((item) => `${item.width}x${item.height}` === value);
                if (preset) patch(planarResolutionPatch(resolution, { width: preset.width, height: preset.height }));
              }}
            />
            <FormField
              disabled={!capability.enabled}
              hint="Pixels covering whole cells are exact area averages."
              label="Grid resolution"
              type="select"
              value={activePreset ? `${activePreset.width}x${activePreset.height}` : "custom"}
              onChange={(event) => {
                const preset = resolutionPresets.find(
                  (item) => `${item.width}x${item.height}` === event.currentTarget.value,
                );
                if (preset) {
                  patch(planarResolutionPatch(resolution, { width: preset.width, height: preset.height }));
                }
              }}
            >
              {activePreset ? null : (
                <option value="custom">Custom ({resolution.width} × {resolution.height})</option>
              )}
              {resolutionPresets.map((preset) => (
                <option key={preset.label} value={`${preset.width}x${preset.height}`}>
                  {preset.label}
                </option>
              ))}
            </FormField>
          </div>
          {cellSpacing ? (
            <FieldRow
              label="Cell size"
              value={`${formatSectionLength(cellSpacing[0])} × ${formatSectionLength(cellSpacing[1])}`}
            />
          ) : null}
        </>
      ) : null}

      {isFem && onRasterSmoothingChange ? (
        <div className="fm-inspector-form-field" data-slot="planar-fem-shading">
          <span className="fm-inspector-form-field__label">FEM field shading</span>
          <SegmentedControl
            aria-label="FEM field shading"
            columns={2}
            disabled={!capability.enabled}
            options={FEM_SHADING_OPTIONS.map((option) => ({
              ...option,
              disabled: !capability.enabled,
            }))}
            value={effectiveSmoothing}
            onValueChange={(value) => onRasterSmoothingChange(value as PlanarRasterSmoothingMode)}
          />
        </div>
      ) : null}

      {isFmcsV4 && layers ? (
        <div className="fm-inspector-form-field" data-slot="planar-fmcs-boundaries">
          <span className="fm-inspector-form-field__label">FMCS v4 boundaries</span>
          <SegmentedControl
            aria-label="FMCS v4 boundaries"
            columns={3}
            disabled={boundariesCapability?.enabled === false}
            options={FMCS_BOUNDARY_MODE_OPTIONS.map((option) => ({
              ...option,
              disabled: boundariesCapability?.enabled === false,
            }))}
            value={boundaryMode}
            onValueChange={(value) => patch(fmcsBoundaryModePatch(layers, value as PlanarFmcsBoundaryMode))}
          />
        </div>
      ) : isFdm && meshCodec === "fmfg.v1" ? (
        <FieldRow label="Boundaries" value="FMFG v1 grid · exact CAD boundaries unavailable" />
      ) : null}

      {meshTruncated ? (
        <p className="fm-planar-degraded-note" role="status">
          <AlertTriangle aria-hidden="true" size={14} />
          <span>
            Mesh overlay capped at {meshTruncated.cap.toLocaleString()} segments ({meshTruncated.segmentCount.toLocaleString()} in section).
          </span>
        </p>
      ) : null}

      {isFem && canOpenMeshQuality && onOpenMeshQuality ? (
        <div className="fm-inspector-toolbar" data-slot="planar-mesh-quality-action">
          <Button
            size="sm"
            type="button"
            variant="secondary"
            onClick={onOpenMeshQuality}
          >
            <Gauge aria-hidden="true" size={14} /> Mesh quality view
          </Button>
        </div>
      ) : null}

      <div className="fm-inspector-form-field">
        <span className="fm-inspector-form-field__label">Render quality</span>
        <SegmentedControl
          aria-label="Render quality"
          columns={2}
          disabled={!capability.enabled}
          options={PLANAR_QUALITY_ITEMS.map((item) => ({
            label: item.label,
            value: item.value,
            disabled: !capability.enabled,
          }))}
          value={quality}
          onValueChange={(value) => patch({ quality: value as Planar["quality"] })}
        />
        {hint ? <span className="fm-inspector-form-field__hint">{hint}</span> : null}
      </div>

      <PlanarSliderRow
        disabled={!capability.enabled}
        formatValue={(value) => `${Math.round(value)} px`}
        label="Resolution width"
        max={2048}
        min={16}
        step={16}
        value={resolution.width}
        onChange={(value) => patch(planarResolutionPatch(resolution, { width: Math.round(value) }))}
      />
      <PlanarSliderRow
        disabled={!capability.enabled}
        formatValue={(value) => `${Math.round(value)} px`}
        label="Resolution height"
        max={2048}
        min={16}
        step={16}
        value={resolution.height}
        onChange={(value) => patch(planarResolutionPatch(resolution, { height: Math.round(value) }))}
      />
      {showZoomControl ? (
        <PlanarSliderRow
          disabled={!capability.enabled}
          formatValue={(value) => `${Math.round(value * 100)}%`}
          label="Interaction zoom"
          max={16}
          min={0.25}
          step={0.25}
          value={interaction.zoom}
          onChange={(zoom) => patch(planarInteractionPatch(interaction, { zoom }))}
        />
      ) : null}
    </InspectorGroup>
  );
}

function presentProvenanceValue(value: string | null | undefined): string | null {
  if (!value) return null;
  const trimmed = value.trim();
  if (!trimmed || trimmed.toLowerCase() === "unknown") return null;
  return trimmed;
}

export function PlanarProvenanceSection({
  meta,
  source,
}: {
  meta: {
    data: {
      canonical_unit?: string;
      component?: string;
      field_backend?: string | null;
      field_device?: string | null;
      field_revision?: string;
      field_precision?: string | null;
      field_source?: string;
      carrier_revision?: string;
      mesh_revision?: string;
      quantity_id?: string;
      sample_token?: string;
      sampling_execution?: string;
      sampling_method?: string;
      source?:
        | {
            kind: "default";
            default_slice_hash: string;
            default_slice_revision: string;
          }
        | {
            kind: "monitor";
            monitor_hash: string;
            monitor_id: string;
            monitor_revision: string;
          };
    } | null;
    status: string;
  };
  source: PlanarFieldSource;
}) {
  const sourceLabel = source.kind === "default" ? "Default" : source.monitorId;
  const sourceRevision = presentProvenanceValue(
    meta.data?.source?.kind === "default"
      ? meta.data.source.default_slice_revision
      : meta.data?.source?.monitor_revision,
  );
  const sourceHash = presentProvenanceValue(
    meta.data?.source?.kind === "default"
      ? meta.data.source.default_slice_hash
      : meta.data?.source?.monitor_hash,
  );
  const optionalRows: Array<{ label: string; mono?: boolean; value: string | null }> = [
    { label: "Source hash", mono: true, value: sourceHash },
    { label: "Source revision", value: sourceRevision },
    { label: "Sample token", mono: true, value: presentProvenanceValue(meta.data?.sample_token) },
    { label: "Quantity", value: presentProvenanceValue(meta.data?.quantity_id) },
    { label: "Component", value: presentProvenanceValue(meta.data?.component) },
    { label: "Unit", value: presentProvenanceValue(meta.data?.canonical_unit) },
    { label: "Field backend", value: presentProvenanceValue(meta.data?.field_backend) },
    { label: "Field device", value: presentProvenanceValue(meta.data?.field_device) },
    { label: "Field precision", value: presentProvenanceValue(meta.data?.field_precision) },
    { label: "Field source", value: presentProvenanceValue(meta.data?.field_source) },
    { label: "Field revision", value: presentProvenanceValue(meta.data?.field_revision) },
    { label: "Carrier revision", value: presentProvenanceValue(meta.data?.carrier_revision) },
    { label: "Mesh revision", value: presentProvenanceValue(meta.data?.mesh_revision) },
    { label: "Sampling execution", value: presentProvenanceValue(meta.data?.sampling_execution) },
    { label: "Sampling", value: presentProvenanceValue(meta.data?.sampling_method) },
  ];

  return (
    <InspectorGroup
      collapsible
      defaultOpen={false}
      icon={<Info aria-hidden="true" size={16} strokeWidth={1.75} />}
      summary={presentProvenanceValue(meta.data?.sampling_method) ?? sourceLabel}
      title="Provenance"
      variant="nav"
    >
      <FieldRow label="Availability" value={meta.status === "error" ? "Unavailable for this source" : meta.status} />
      <FieldRow label="Source" value={sourceLabel} />
      {optionalRows.map((row) =>
        row.value ? <FieldRow key={row.label} label={row.label} mono={row.mono} value={row.value} /> : null,
      )}
    </InspectorGroup>
  );
}
