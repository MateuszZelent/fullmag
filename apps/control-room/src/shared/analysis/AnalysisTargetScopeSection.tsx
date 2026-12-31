"use client";

import { AlertTriangle, Box, CheckCircle2, Crosshair, Layers, ShieldAlert } from "lucide-react";
import { useMemo, type JSX } from "react";

import type {
  AnalysisTargetScope,
  PhysicalRoiBoxM,
  TargetCoordinateFrame,
  TargetWeightRule,
} from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";
import {
  formatAnalysisTelemetryProvenance,
  formatDiscretizationLabel,
  formatPhysicalBoundsSummary,
  formatSimulationProvenanceSummary,
  formatTargetScopeSummary,
  formatWeightRuleLabel,
  isFemNodalCatalog,
  normalizeTargetUiKind,
  resolveMethodSupport,
  validateTargetScope,
  type PostprocessComputeTelemetryWithDevice,
  type ResolvedTargetScopeSummaryWire,
  type SimulationExecutionProvenanceWire,
  type TargetUiSelectionKind,
  type TrajectoryTargetCatalogWire,
} from "@/shared/domain/analysis/targetScopeModel";
import type { TrajectoryOperation } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";
import { Switch } from "@/shared/ui/Switch";
import { cn } from "@/shared/utils/className";

export interface AnalysisTargetScopeSectionProps {
  readonly value: AnalysisTargetScope;
  readonly onChange: (next: AnalysisTargetScope) => void;
  readonly catalog: TrajectoryTargetCatalogWire | null | undefined;
  readonly operation?: TrajectoryOperation;
  readonly gridShape?: readonly [number, number, number];
  readonly axisOrder?: string | null;
  readonly resolvedTarget?: ResolvedTargetScopeSummaryWire | null;
  readonly simulationProvenance?: SimulationExecutionProvenanceWire | null;
  readonly analysisTelemetry?: PostprocessComputeTelemetryWithDevice | null;
  readonly disabled?: boolean;
  readonly className?: string;
}

const DEFAULT_PHYSICAL_ROI: PhysicalRoiBoxM = {
  minM: [0, 0, 0],
  maxM: [100e-9, 100e-9, 20e-9],
  coordinateFrame: "world_cartesian_m",
};

function defaultPhysicalRoiFromCatalog(
  catalog: TrajectoryTargetCatalogWire | null | undefined,
): PhysicalRoiBoxM {
  if (catalog?.bounds_min_m && catalog?.bounds_max_m) {
    return {
      minM: [...catalog.bounds_min_m] as [number, number, number],
      maxM: [...catalog.bounds_max_m] as [number, number, number],
      coordinateFrame: catalog.coordinate_frame ?? "world_cartesian_m",
    };
  }
  return DEFAULT_PHYSICAL_ROI;
}

/**
 * Shared reusable Inspector & module section for `Target` (`target_scope`),
 * reading `target_catalog` from trajectory inspection (Spec 36 §7 & #15).
 *
 * - Supports `Entire magnetic domain`, `All recorded samples`, `Ferromagnet` (by `object_id`),
 *   `Region` (by `region_id` within `object_id`), `Spatial ROI` / `Z-slice` (FDM regular grids),
 *   `Physical ROI` in meters (FDM & FEM), and `Custom selection` (topology-fingerprinted).
 * - Rejects index `roi_box` / `z_range` on `fem_nodal` fail-closed.
 * - Displays active sample/node counts, weighting rule, and separate Simulation vs Analysis provenance.
 */
export function AnalysisTargetScopeSection({
  value,
  onChange,
  catalog,
  operation = "temporal_fft",
  gridShape,
  axisOrder,
  resolvedTarget,
  simulationProvenance,
  analysisTelemetry,
  disabled = false,
  className,
}: AnalysisTargetScopeSectionProps): JSX.Element {
  const femNodal = isFemNodalCatalog(catalog, axisOrder);
  const methodSupport = useMemo(
    () => resolveMethodSupport(catalog, operation),
    [catalog, operation],
  );
  const validation = useMemo(
    () => validateTargetScope(value, catalog, operation, axisOrder),
    [axisOrder, catalog, operation, value],
  );

  const activeUiKind = normalizeTargetUiKind(value);
  const allowedWireKinds = methodSupport?.allowed_target_kinds ?? catalog?.allowed_target_kinds ?? [];
  const supportsIndexRoi = !femNodal && (methodSupport?.supports_index_roi ?? true);
  const supportsPhysicalRoi = methodSupport?.supports_physical_roi ?? true;
  const supportsZSlice = !femNodal && (methodSupport?.supports_z_slice ?? true);

  const legacySampleWarning = supportsIndexRoi
    ? "No verified magnetic mask. All samples in the selected grid range are included."
    : "No verified magnetic mask. All recorded samples are included.";

  const handleKindChange = (nextKind: TargetUiSelectionKind): void => {
    const fp = catalog?.topology_fingerprint ?? undefined;
    const frame: TargetCoordinateFrame = catalog?.coordinate_frame ?? "world_cartesian_m";
    switch (nextKind) {
      case "entire_magnetic_domain":
        onChange({
          kind: "entire_magnetic_domain",
          coordinateFrame: frame,
          ...(fp ? { topologyFingerprint: fp } : {}),
          weightRule: "auto",
        });
        break;
      case "all_recorded_samples":
        onChange({
          kind: "all_recorded_samples",
          weightRule: "uniform_all_recorded_samples",
        });
        break;
      case "ferromagnet": {
        const firstObj = catalog?.objects?.[0];
        onChange({
          kind: "ferromagnet",
          objectId: firstObj?.object_id ?? "",
          ...(firstObj?.name ? { objectLabel: firstObj.name } : {}),
          ...(firstObj?.layer_id ? { layerId: firstObj.layer_id } : {}),
          coordinateFrame: frame,
          ...(fp ? { topologyFingerprint: fp } : {}),
          weightRule: "auto",
        });
        break;
      }
      case "region": {
        const firstRegion = catalog?.regions?.[0];
        onChange({
          kind: "region",
          regionId: firstRegion?.region_id ?? "",
          ...(firstRegion?.name ? { regionLabel: firstRegion.name } : {}),
          ...(firstRegion?.object_id ? { objectId: firstRegion.object_id } : {}),
          coordinateFrame: frame,
          ...(fp ? { topologyFingerprint: fp } : {}),
          weightRule: "auto",
        });
        break;
      }
      case "spatial_roi":
        onChange({
          kind: "spatial_roi",
          roiBox: [0, gridShape?.[0] ?? 16, 0, gridShape?.[1] ?? 16],
          zRange: null,
          ...(fp ? { topologyFingerprint: fp } : {}),
          weightRule: "auto",
        });
        break;
      case "physical_box": {
        const box = defaultPhysicalRoiFromCatalog(catalog);
        onChange({
          kind: "physical_box",
          minM: box.minM,
          maxM: box.maxM,
          coordinateFrame: box.coordinateFrame ?? frame,
          ...(fp ? { topologyFingerprint: fp } : {}),
          weightRule: "auto",
        });
        break;
      }
      case "custom_selection":
        onChange({
          kind: "custom_selection",
          coordinateFrame: frame,
          ...(fp ? { topologyFingerprint: fp } : {}),
          weightRule: "auto",
          customIndices: [],
        });
        break;
    }
  };

  const physicalRoi: PhysicalRoiBoxM | null =
    value.kind === "physical_box"
      ? {
          minM: value.minM,
          maxM: value.maxM,
          coordinateFrame: value.coordinateFrame,
          referenceObjectId: value.referenceObjectId,
        }
      : value.kind === "entire_domain" ||
          value.kind === "entire_magnetic_domain" ||
          value.kind === "ferromagnet" ||
          value.kind === "region"
        ? (value.physicalRoiM ?? null)
        : value.kind === "custom_selection"
          ? (value.physicalRoiM ?? null)
          : null;

  const updatePhysicalRoi = (nextRoi: PhysicalRoiBoxM | null): void => {
    if (value.kind === "physical_box") {
      if (!nextRoi) {
        handleKindChange("entire_magnetic_domain");
        return;
      }
      onChange({
        ...value,
        minM: nextRoi.minM,
        maxM: nextRoi.maxM,
        coordinateFrame: nextRoi.coordinateFrame ?? value.coordinateFrame,
      });
      return;
    }
    if (
      value.kind === "entire_domain" ||
      value.kind === "entire_magnetic_domain" ||
      value.kind === "ferromagnet" ||
      value.kind === "region" ||
      value.kind === "custom_selection"
    ) {
      onChange({
        ...value,
        physicalRoiM: nextRoi,
      });
    }
  };

  const updatePhysicalBoundAxis = (
    end: "minM" | "maxM",
    axisIdx: 0 | 1 | 2,
    meters: number | null,
  ): void => {
    if (meters === null || !Number.isFinite(meters)) return;
    const base = physicalRoi ?? defaultPhysicalRoiFromCatalog(catalog);
    const nextTuple: [number, number, number] = [
      base[end][0],
      base[end][1],
      base[end][2],
    ];
    nextTuple[axisIdx] = meters;
    updatePhysicalRoi({
      ...base,
      [end]: nextTuple,
    });
  };

  const updateWeightRule = (nextRule: TargetWeightRule): void => {
    onChange({
      ...value,
      weightRule: nextRule,
    });
  };

  const simProvText = formatSimulationProvenanceSummary(simulationProvenance);
  const analysisProvText = formatAnalysisTelemetryProvenance(analysisTelemetry);

  const kindOptions: readonly {
    readonly value: TargetUiSelectionKind;
    readonly label: string;
    readonly disabledReason?: string;
  }[] = [
    {
      value: "entire_magnetic_domain",
      label: "Entire magnetic domain",
      disabledReason:
        catalog && !catalog.has_verified_magnetic_domain
          ? "No verified magnetic-domain map in this archive; select All recorded samples."
          : allowedWireKinds.length > 0 && !allowedWireKinds.includes("entire_magnetic_domain")
            ? "Entire magnetic domain is not supported by this method."
            : undefined,
    },
    {
      value: "all_recorded_samples",
      label: "All recorded samples",
      disabledReason:
        allowedWireKinds.length > 0 && !allowedWireKinds.includes("all_recorded_samples")
          ? "All recorded samples is not allowed for this method."
          : undefined,
    },
    {
      value: "ferromagnet",
      label: "Ferromagnet (object)",
      disabledReason:
        catalog && (catalog.objects?.length ?? 0) === 0
          ? "No ferromagnetic objects listed in verified target catalog."
          : undefined,
    },
    {
      value: "region",
      label: "Region",
      disabledReason:
        catalog && (catalog.regions?.length ?? 0) === 0
          ? "No regions listed in verified target catalog."
          : undefined,
    },
    {
      value: "physical_box",
      label: "Physical ROI (m)",
      disabledReason: !supportsPhysicalRoi
        ? "Physical ROI bounds are not supported for this method."
        : undefined,
    },
    {
      value: "spatial_roi",
      label: "Spatial ROI / Z-slice (indices)",
      disabledReason: !supportsIndexRoi
        ? "Index roi_box is rejected on FEM nodal trajectories; use Physical ROI (m)."
        : undefined,
    },
    {
      value: "custom_selection",
      label: "Custom selection",
      disabledReason:
        catalog && !catalog.topology_fingerprint
          ? "Custom selection requires a verified topology fingerprint."
          : undefined,
    },
  ];

  return (
    <section
      aria-label="Target scope"
      className={cn(
        "flex min-w-0 flex-col gap-fm-2 overflow-hidden rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-2",
        className,
      )}
      data-slot="analysis-target-scope-section"
    >
      <div className="flex flex-wrap items-center justify-between gap-fm-1">
        <div className="flex items-center gap-fm-1.5 text-fm-primary">
          <Crosshair size={14} aria-hidden="true" />
          <span className="text-xs font-medium">Target</span>
        </div>
        <div className="flex flex-wrap items-center gap-fm-1">
          {catalog ? (
            <Badge variant="secondary">
              {formatDiscretizationLabel(catalog.discretization)}
            </Badge>
          ) : null}
          <Badge variant={validation.valid ? "success" : "danger"}>
            {validation.valid ? "Valid scope" : `${validation.issues.length} issue(s)`}
          </Badge>
        </div>
      </div>

      {/* Target kind selector */}
      <div className="flex flex-col gap-1">
        <span className="text-[11px] text-fm-secondary">Domain scope</span>
        <Select
          disabled={disabled}
          onValueChange={(val) => handleKindChange(val as TargetUiSelectionKind)}
          value={activeUiKind}
        >
          <SelectTrigger aria-label="Target domain scope" density="compact">
            <SelectValue placeholder="Select target scope" />
          </SelectTrigger>
          <SelectContent>
            {kindOptions.map((opt) => (
              <SelectItem
                disabled={Boolean(opt.disabledReason)}
                key={opt.value}
                value={opt.value}
              >
                {opt.label}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <span className="text-[11px] text-fm-muted">
          {formatTargetScopeSummary(value, catalog)}
        </span>
      </div>

      {/* Ferromagnet object picker (keyed strictly by immutable object_id) */}
      {value.kind === "ferromagnet" ? (
        <div className="flex flex-col gap-1">
          <span className="text-[11px] text-fm-secondary">Ferromagnet object</span>
          <Select
            disabled={disabled || !(catalog?.objects?.length)}
            onValueChange={(objectId) => {
              const matched = (catalog?.objects ?? []).find((o) => o.object_id === objectId);
              onChange({
                ...value,
                objectId,
                ...(matched?.name ? { objectLabel: matched.name } : {}),
                ...(matched?.layer_id ? { layerId: matched.layer_id } : {}),
              });
            }}
            value={value.objectId || undefined}
          >
            <SelectTrigger aria-label="Ferromagnet object" density="compact">
              <SelectValue placeholder="Choose ferromagnet by object_id" />
            </SelectTrigger>
            <SelectContent>
              {(catalog?.objects ?? []).map((obj) => (
                <SelectItem key={obj.object_id} value={obj.object_id}>
                  {obj.name} ({obj.object_id}) · {obj.active_sample_count.toLocaleString()} active
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
      ) : null}

      {/* Region picker (keyed strictly by region_id within object_id) */}
      {value.kind === "region" ? (
        <div className="flex flex-col gap-1">
          <span className="text-[11px] text-fm-secondary">Region</span>
          <Select
            disabled={disabled || !(catalog?.regions?.length)}
            onValueChange={(compositeKey) => {
              const matched = (catalog?.regions ?? []).find(
                (r) => `${r.object_id}::${r.region_id}` === compositeKey,
              );
              if (!matched) return;
              onChange({
                ...value,
                regionId: matched.region_id,
                regionLabel: matched.name,
                objectId: matched.object_id,
              });
            }}
            value={
              value.objectId && value.regionId
                ? `${value.objectId}::${value.regionId}`
                : undefined
            }
          >
            <SelectTrigger aria-label="Region" density="compact">
              <SelectValue placeholder="Choose region" />
            </SelectTrigger>
            <SelectContent>
              {(catalog?.regions ?? []).map((region) => (
                <SelectItem
                  key={`${region.object_id}::${region.region_id}`}
                  value={`${region.object_id}::${region.region_id}`}
                >
                  {region.name} ({region.region_id} ∈ {region.object_id}) ·{" "}
                  {region.active_sample_count.toLocaleString()}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
      ) : null}

      {/* Index Spatial ROI & Z-slice (FDM regular grid only; explicitly blocked on FEM nodal) */}
      {value.kind === "spatial_roi" ? (
        <div className="flex flex-col gap-fm-1.5 rounded-fm-input border border-fm-border-subtle bg-fm-field p-fm-1.5">
          <div className="flex items-center justify-between">
            <span className="text-[11px] font-medium text-fm-primary">
              Index ROI [x₀, x₁) × [y₀, y₁)
            </span>
            {femNodal ? (
              <Badge variant="danger">Unsupported on FEM nodal</Badge>
            ) : null}
          </div>
          <div className="grid grid-cols-2 gap-fm-1">
            {(["x₀", "x₁", "y₀", "y₁"] as const).map((axisLabel, idx) => (
              <div className="flex flex-col gap-0.5" key={axisLabel}>
                <span className="text-[10px] text-fm-muted">{axisLabel}</span>
                <NumericDraftInput
                  aria-label={`ROI ${axisLabel}`}
                  disabled={disabled || !supportsIndexRoi}
                  integer
                  min={0}
                  onCommit={(num) => {
                    if (num === null) return;
                    const next: [number, number, number, number] = [
                      value.roiBox[0],
                      value.roiBox[1],
                      value.roiBox[2],
                      value.roiBox[3],
                    ];
                    next[idx] = num;
                    onChange({ ...value, roiBox: next });
                  }}
                  value={value.roiBox[idx]}
                />
              </div>
            ))}
          </div>
          <div className="flex items-center justify-between pt-1">
            <span className="text-[11px] text-fm-secondary">Z-slice [z₀, z₁)</span>
            <Switch
              aria-label="Enable Z-slice"
              checked={value.zRange != null}
              disabled={disabled || !supportsZSlice}
              onCheckedChange={(checked) =>
                onChange({
                  ...value,
                  zRange: checked ? [0, gridShape?.[2] ?? 1] : null,
                })
              }
            />
          </div>
          {(() => {
            const activeZRange = value.zRange;
            if (!activeZRange) return null;
            return (
              <div className="grid grid-cols-2 gap-fm-1">
                {(["z₀", "z₁"] as const).map((zLabel, idx) => (
                  <div className="flex flex-col gap-0.5" key={zLabel}>
                    <span className="text-[10px] text-fm-muted">{zLabel}</span>
                    <NumericDraftInput
                      aria-label={`Z-slice ${zLabel}`}
                      disabled={disabled || !supportsZSlice}
                      integer
                      min={0}
                      onCommit={(num) => {
                        if (num === null) return;
                        const next: [number, number] = [activeZRange[0], activeZRange[1]];
                        next[idx] = num;
                        onChange({ ...value, zRange: next });
                      }}
                      value={activeZRange[idx]}
                    />
                  </div>
                ))}
              </div>
            );
          })()}
        </div>
      ) : null}

      {/* Physical ROI intersection in meters (available for Entire magnetic domain, Ferromagnet, Region, Physical Box) */}
      {(value.kind === "physical_box" ||
        value.kind === "entire_domain" ||
        value.kind === "entire_magnetic_domain" ||
        value.kind === "ferromagnet" ||
        value.kind === "region") &&
      supportsPhysicalRoi ? (
        <div className="flex flex-col gap-fm-1.5 rounded-fm-input border border-fm-border-subtle bg-fm-field p-fm-1.5">
          <div className="flex items-center justify-between">
            <span className="flex items-center gap-1 text-[11px] font-medium text-fm-primary">
              <Box size={12} aria-hidden="true" />
              Physical ROI bounds (m)
            </span>
            {value.kind !== "physical_box" ? (
              <Switch
                aria-label="Intersect with physical ROI"
                checked={physicalRoi !== null}
                disabled={disabled}
                onCheckedChange={(checked) =>
                  updatePhysicalRoi(checked ? defaultPhysicalRoiFromCatalog(catalog) : null)
                }
              />
            ) : null}
          </div>

          {physicalRoi ? (
            <>
              <SegmentedControl<TargetCoordinateFrame>
                aria-label="Physical ROI coordinate frame"
                columns={2}
                disabled={disabled}
                onValueChange={(frame) =>
                  updatePhysicalRoi({ ...physicalRoi, coordinateFrame: frame })
                }
                options={[
                  { value: "world_cartesian_m", label: "World (m)" },
                  { value: "object_local_m", label: "Object local (m)" },
                ]}
                value={physicalRoi.coordinateFrame ?? "world_cartesian_m"}
              />
              <div className="grid grid-cols-2 gap-fm-1">
                {([
                  ["x min (m)", "minM", 0],
                  ["x max (m)", "maxM", 0],
                  ["y min (m)", "minM", 1],
                  ["y max (m)", "maxM", 1],
                  ["z min (m)", "minM", 2],
                  ["z max (m)", "maxM", 2],
                ] as const).map(([fieldLabel, end, axis]) => (
                  <div className="flex flex-col gap-0.5" key={fieldLabel}>
                    <span className="text-[10px] text-fm-muted">{fieldLabel}</span>
                    <NumericDraftInput
                      aria-label={fieldLabel}
                      disabled={disabled}
                      onCommit={(num) => updatePhysicalBoundAxis(end, axis, num)}
                      value={physicalRoi[end][axis]}
                    />
                  </div>
                ))}
              </div>
              <span className="font-fm-mono text-[10px] text-fm-muted">
                {formatPhysicalBoundsSummary(physicalRoi.minM, physicalRoi.maxM)}
              </span>
            </>
          ) : null}
        </div>
      ) : null}

      {/* FEM nodal reminder when index ROI is disabled */}
      {femNodal ? (
        <div className="flex items-start gap-fm-1.5 rounded-fm-input border border-fm-border-subtle bg-fm-field px-fm-2 py-fm-1.5 text-[11px] text-fm-secondary">
          <Layers size={13} className="mt-0.5 shrink-0 text-fm-info" aria-hidden="true" />
          <span>
            FEM nodal trajectory: index <code className="font-fm-mono">roi_box</code> is rejected;
            clipping uses physical bounds in meters with{" "}
            <span className="font-medium text-fm-primary">
              {formatWeightRuleLabel("fem_p1_lumped_volume_clipped")}
            </span>
            .
          </span>
        </div>
      ) : null}

      {/* Weighting rule selector */}
      <div className="flex flex-col gap-1">
        <span className="text-[11px] text-fm-secondary">Spatial weighting rule</span>
        <Select
          disabled={disabled}
          onValueChange={(val) => updateWeightRule(val as TargetWeightRule)}
          value={value.weightRule ?? "auto"}
        >
          <SelectTrigger aria-label="Spatial weighting rule" density="compact">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="auto">{formatWeightRuleLabel("auto")}</SelectItem>
            <SelectItem value="fdm_uniform_active_mask">
              {formatWeightRuleLabel("fdm_uniform_active_mask")}
            </SelectItem>
            <SelectItem value="fem_p1_lumped_volume_clipped">
              {formatWeightRuleLabel("fem_p1_lumped_volume_clipped")}
            </SelectItem>
            <SelectItem value="uniform_all_recorded_samples">
              {formatWeightRuleLabel("uniform_all_recorded_samples")}
            </SelectItem>
          </SelectContent>
        </Select>
      </div>

      {/* Validation issues (fail-closed) */}
      {validation.issues.length > 0 ? (
        <div
          className="flex flex-col gap-1 rounded-fm-input border border-fm-danger/40 bg-fm-danger/10 p-fm-1.5 text-[11px] text-fm-danger"
          role="alert"
        >
          {validation.issues.map((issue) => (
            <div className="flex items-start gap-1.5" key={`${issue.code}:${issue.field}`}>
              <ShieldAlert size={13} className="mt-0.5 shrink-0" aria-hidden="true" />
              <span className="min-w-0 whitespace-normal [overflow-wrap:anywhere]">{issue.message}</span>
            </div>
          ))}
          {femNodal && value.kind === "spatial_roi" ? (
            <Button
              onClick={() => handleKindChange("physical_box")}
              size="sm"
              variant="secondary"
            >
              Switch to Physical ROI (m)
            </Button>
          ) : null}
        </div>
      ) : null}

      {/* Catalog warnings */}
      {validation.warnings.length > 0 ? (
        <div className="flex flex-col gap-1 rounded-fm-input border border-fm-warning/40 bg-fm-warning/10 p-fm-1.5 text-[11px] text-fm-warning">
          {validation.warnings.map((warn, idx) => (
            <div className="flex items-start gap-1.5" key={`warn:${idx}`}>
              <AlertTriangle size={13} className="mt-0.5 shrink-0" aria-hidden="true" />
              <span className="min-w-0 whitespace-normal [overflow-wrap:anywhere]" title={warn}>
                {catalog?.domain_source === "legacy_samples_only" &&
                  warn === "Archive has no verified target_domains.json; only all_recorded_samples is permitted."
                  ? legacySampleWarning : warn}
              </span>
            </div>
          ))}
        </div>
      ) : null}

      {/* Catalog & Resolved Target Provenance */}
      {catalog || resolvedTarget || simProvText || analysisProvText ? (
        <div className="flex min-w-0 flex-col gap-1 rounded-fm-input border border-fm-border-subtle bg-fm-field p-fm-1.5 text-[11px]">
          {catalog ? (
            <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-0.5 text-fm-secondary">
              <span>Catalog active / total</span>
              <span className="font-fm-mono text-fm-primary">
                {catalog.magnetic_sample_count.toLocaleString()} /{" "}
                {catalog.total_sample_count.toLocaleString()}
              </span>
            </div>
          ) : null}
          {resolvedTarget ? (
            <>
              <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-0.5 text-fm-secondary">
                <span className="flex items-center gap-1">
                  <CheckCircle2 size={12} className="shrink-0 text-fm-success" aria-hidden="true" />
                  Resolved active cells/nodes
                </span>
                <span className="font-fm-mono font-medium text-fm-primary">
                  {resolvedTarget.active_sample_count.toLocaleString()} /{" "}
                  {resolvedTarget.total_sample_count.toLocaleString()}
                </span>
              </div>
              <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-0.5 text-fm-secondary">
                <span>Resolved weight rule</span>
                <span className="break-words text-right text-fm-primary">
                  {formatWeightRuleLabel(resolvedTarget.weighting_rule)}
                </span>
              </div>
              {resolvedTarget.effective_volume_m3 != null ? (
                <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-0.5 text-fm-secondary">
                  <span>{resolvedTarget.discretization === "fem_nodal" ? "Effective FEM volume" : "Effective volume"}</span>
                  <span className="font-fm-mono text-fm-primary">
                    {resolvedTarget.effective_volume_m3.toExponential(3)} m³
                  </span>
                </div>
              ) : null}
              {resolvedTarget.mask_sha256 ? (
                <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-0.5 text-fm-secondary">
                  <span>Mask digest</span>
                  <span className="font-fm-mono text-fm-muted">
                    {resolvedTarget.mask_sha256.slice(0, 12)}
                  </span>
                </div>
              ) : null}
            </>
          ) : null}
          {simProvText ? (
            <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-0.5 border-t border-fm-border-subtle pt-1 text-fm-secondary">
              <span>Simulation execution</span>
              <span className="break-all font-fm-mono text-fm-primary">{simProvText}</span>
            </div>
          ) : null}
          {analysisProvText ? (
            <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-0.5 text-fm-secondary">
              <span>Analysis execution</span>
              <span className="break-all font-fm-mono text-fm-primary">{analysisProvText}</span>
            </div>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
