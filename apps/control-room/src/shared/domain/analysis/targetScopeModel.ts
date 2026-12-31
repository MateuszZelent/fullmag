import type {
  AnalysisTargetScope,
  PhysicalRoiBoxM,
  TargetCoordinateFrame,
  TargetDiscretizationKind,
  TargetWeightRule,
} from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";
import type {
  PostprocessComputeTelemetry,
  TrajectoryInspectResponse,
  TrajectoryOperation,
  TrajectoryPipelineSpec,
  TrajectoryPostprocessResult,
} from "./trajectoryPostprocessingApi";

/**
 * Canonical Rust wire schema types matching
 * `crates/fullmag-api/src/schemas/trajectory_postprocessing.rs` 1:1.
 *
 * Wire uses `snake_case`; TypeScript UI state uses `AnalysisTargetScope` (`camelCase`).
 */
export type AnalysisTargetKindWire =
  | "entire_magnetic_domain"
  | "all_recorded_samples"
  | "ferromagnet"
  | "region"
  | "custom_selection";

export interface PhysicalRoiBoxMWire {
  readonly min_m: [number, number, number];
  readonly max_m: [number, number, number];
  readonly coordinate_frame?: TargetCoordinateFrame;
  readonly reference_object_id?: string | null;
}

export interface AnalysisTargetScopeWire {
  readonly kind: AnalysisTargetKindWire;
  readonly object_id?: string | null;
  readonly region_id?: string | null;
  readonly layer_id?: string | null;
  readonly physical_roi_m?: PhysicalRoiBoxMWire | null;
  readonly coordinate_frame?: TargetCoordinateFrame;
  readonly topology_fingerprint?: string | null;
  readonly weight_rule?: TargetWeightRule;
  readonly custom_indices?: number[] | null;
}

export interface TargetCatalogObjectEntryWire {
  readonly object_id: string;
  readonly name: string;
  readonly presentation_type?: string | null;
  readonly layer_id?: string | null;
  readonly active_sample_count: number;
  readonly bounds_min_m?: [number, number, number] | null;
  readonly bounds_max_m?: [number, number, number] | null;
  readonly native_grid_shape?: [number, number, number] | null;
  readonly native_cell_size_m?: [number, number, number] | null;
}

export interface TargetCatalogRegionEntryWire {
  readonly region_id: string;
  readonly object_id: string;
  readonly name: string;
  readonly active_sample_count: number;
  readonly bounds_min_m?: [number, number, number] | null;
  readonly bounds_max_m?: [number, number, number] | null;
}

export interface TargetCatalogMethodSupportWire {
  readonly operation: TrajectoryOperation;
  readonly allowed_target_kinds: readonly AnalysisTargetKindWire[];
  readonly supports_index_roi: boolean;
  readonly supports_physical_roi: boolean;
  readonly supports_z_slice: boolean;
  readonly unavailable_reason?: string | null;
}

export interface TrajectoryTargetCatalogWire {
  readonly discretization: TargetDiscretizationKind;
  readonly domain_source: string;
  readonly has_verified_magnetic_domain: boolean;
  readonly topology_fingerprint?: string | null;
  readonly region_legend_fingerprint?: string | null;
  readonly coordinate_frame: TargetCoordinateFrame;
  readonly origin_m?: [number, number, number] | null;
  readonly bounds_min_m?: [number, number, number] | null;
  readonly bounds_max_m?: [number, number, number] | null;
  readonly total_sample_count: number;
  readonly magnetic_sample_count: number;
  readonly default_target_kind: AnalysisTargetKindWire;
  readonly allowed_target_kinds: readonly AnalysisTargetKindWire[];
  readonly supports_index_roi: boolean;
  readonly supports_physical_roi: boolean;
  readonly supports_z_slice: boolean;
  readonly objects: readonly TargetCatalogObjectEntryWire[];
  readonly regions: readonly TargetCatalogRegionEntryWire[];
  readonly method_support: readonly TargetCatalogMethodSupportWire[];
  readonly warnings: readonly string[];
}

export interface SimulationExecutionProvenanceWire {
  readonly discretization: string;
  readonly requested_backend?: string | null;
  readonly resolved_backend?: string | null;
  readonly requested_device?: string | null;
  readonly resolved_device?: string | null;
  readonly precision?: string | null;
}

export interface ResolvedTargetScopeSummaryWire {
  readonly requested_scope: AnalysisTargetScopeWire;
  readonly discretization: TargetDiscretizationKind;
  readonly domain_source: string;
  readonly topology_fingerprint?: string | null;
  readonly total_sample_count: number;
  readonly active_sample_count: number;
  readonly intersected_element_count?: number | null;
  readonly clipped_element_count?: number | null;
  readonly effective_volume_m3?: number | null;
  readonly weighting_rule: TargetWeightRule;
  readonly effective_bounds_min_m?: [number, number, number] | null;
  readonly effective_bounds_max_m?: [number, number, number] | null;
  readonly mask_sha256?: string | null;
}

export interface PostprocessComputeTelemetryWithDevice
  extends PostprocessComputeTelemetry {
  readonly resolved_device?: string | null;
  readonly precision?: string | null;
}

export interface TrajectoryInspectWithTarget extends TrajectoryInspectResponse {
  readonly target_catalog?: TrajectoryTargetCatalogWire | null;
  readonly simulation_provenance?: SimulationExecutionProvenanceWire | null;
}

export interface TrajectoryPipelineSpecWithTarget extends TrajectoryPipelineSpec {
  readonly target_scope?: AnalysisTargetScopeWire | null;
}

export interface TrajectoryPostprocessResultWithTarget
  extends TrajectoryPostprocessResult {
  readonly compute_telemetry?: PostprocessComputeTelemetryWithDevice;
  readonly resolved_target?: ResolvedTargetScopeSummaryWire | null;
  readonly simulation_provenance?: SimulationExecutionProvenanceWire | null;
}

export type TargetScopeValidationCode =
  | "fem_index_roi_unsupported"
  | "fem_z_slice_unsupported"
  | "unverified_magnetic_domain"
  | "target_kind_unsupported"
  | "unknown_target_object"
  | "unknown_target_region"
  | "invalid_physical_roi"
  | "physical_roi_unsupported"
  | "empty_target_intersection"
  | "topology_fingerprint_required"
  | "topology_fingerprint_mismatch"
  | "empty_custom_selection"
  | "invalid_index_roi"
  | "method_unavailable";

export interface TargetScopeValidationIssue {
  readonly code: TargetScopeValidationCode;
  readonly field: "kind" | "objectId" | "regionId" | "physicalRoiM" | "roiBox" | "zRange" | "customIndices" | "topologyFingerprint";
  readonly message: string;
}

export interface TargetScopeValidationResult {
  readonly valid: boolean;
  readonly issues: readonly TargetScopeValidationIssue[];
  readonly warnings: readonly string[];
}

export type TargetUiSelectionKind =
  | "entire_magnetic_domain"
  | "all_recorded_samples"
  | "ferromagnet"
  | "region"
  | "spatial_roi"
  | "physical_box"
  | "custom_selection";

export function normalizeTargetUiKind(scope: AnalysisTargetScope): TargetUiSelectionKind {
  if (scope.kind === "entire_domain" || scope.kind === "entire_magnetic_domain") {
    return "entire_magnetic_domain";
  }
  return scope.kind;
}

export function resolveMethodSupport(
  catalog: TrajectoryTargetCatalogWire | null | undefined,
  operation: TrajectoryOperation,
): TargetCatalogMethodSupportWire | null {
  if (!catalog) return null;
  const matched = (catalog.method_support ?? []).find((entry) => entry.operation === operation);
  if (matched) return matched;
  return {
    operation,
    allowed_target_kinds: catalog.allowed_target_kinds ?? [],
    supports_index_roi: catalog.supports_index_roi,
    supports_physical_roi: catalog.supports_physical_roi,
    supports_z_slice: catalog.supports_z_slice,
    unavailable_reason: null,
  };
}

export function isFemNodalCatalog(
  catalog: TrajectoryTargetCatalogWire | null | undefined,
  axisOrder?: string | null,
): boolean {
  if (catalog) {
    return catalog.discretization === "fem_nodal";
  }
  return axisOrder === "fem_nodal";
}

/** HDF5 without a domain catalog exposes only the recorded samples.
 * No mask, magnetic membership or physical ROI weights can be inferred from shape. */
export function resolveInspectedTargetCatalog(
  inspection: TrajectoryInspectWithTarget | null | undefined,
): TrajectoryTargetCatalogWire | null {
  if (inspection?.target_catalog) return inspection.target_catalog;
  if (inspection?.format !== "hdf5" || inspection.synthetic_fallback) return null;
  const samples = inspection.grid_shape?.reduce((product, n) => product * n, 1);
  return {
    discretization: "sample_only",
    domain_source: "hdf5_samples_only",
    has_verified_magnetic_domain: false,
    coordinate_frame: "world_cartesian_m",
    total_sample_count: samples && Number.isSafeInteger(samples) && samples > 0 ? samples : 0,
    magnetic_sample_count: 0,
    default_target_kind: "all_recorded_samples",
    allowed_target_kinds: ["all_recorded_samples"],
    supports_index_roi: false,
    supports_physical_roi: false,
    supports_z_slice: false,
    objects: [], regions: [], method_support: [],
    warnings: ["No verified magnetic mask in this HDF5 file. Only recorded samples are available."],
  };
}

export function createDefaultTargetScopeFromCatalog(
  catalog: TrajectoryTargetCatalogWire | null | undefined,
): AnalysisTargetScope {
  if (!catalog) {
    return { kind: "entire_magnetic_domain" };
  }
  const topologyFingerprint = catalog.topology_fingerprint ?? undefined;
  const coordinateFrame = catalog.coordinate_frame ?? "world_cartesian_m";
  switch (catalog.default_target_kind) {
    case "all_recorded_samples":
      return {
        kind: "all_recorded_samples",
        weightRule: "uniform_all_recorded_samples",
      };
    case "ferromagnet": {
      const firstObj = (catalog.objects ?? [])[0];
      if (firstObj) {
        return {
          kind: "ferromagnet",
          objectId: firstObj.object_id,
          objectLabel: firstObj.name,
          ...(firstObj.layer_id ? { layerId: firstObj.layer_id } : {}),
          coordinateFrame,
          ...(topologyFingerprint ? { topologyFingerprint } : {}),
          weightRule: "auto",
        };
      }
      return {
        kind: "entire_magnetic_domain",
        coordinateFrame,
        ...(topologyFingerprint ? { topologyFingerprint } : {}),
        weightRule: "auto",
      };
    }
    case "region": {
      const firstRegion = (catalog.regions ?? [])[0];
      if (firstRegion) {
        return {
          kind: "region",
          regionId: firstRegion.region_id,
          regionLabel: firstRegion.name,
          objectId: firstRegion.object_id,
          coordinateFrame,
          ...(topologyFingerprint ? { topologyFingerprint } : {}),
          weightRule: "auto",
        };
      }
      return {
        kind: "entire_magnetic_domain",
        coordinateFrame,
        ...(topologyFingerprint ? { topologyFingerprint } : {}),
        weightRule: "auto",
      };
    }
    case "entire_magnetic_domain":
    default:
      if (
        !catalog.has_verified_magnetic_domain &&
        (catalog.allowed_target_kinds ?? []).includes("all_recorded_samples")
      ) {
        return {
          kind: "all_recorded_samples",
          weightRule: "uniform_all_recorded_samples",
        };
      }
      return {
        kind: "entire_magnetic_domain",
        coordinateFrame,
        ...(topologyFingerprint ? { topologyFingerprint } : {}),
        weightRule: "auto",
      };
  }
}

function toPhysicalRoiWire(
  roi: PhysicalRoiBoxM | null | undefined,
  fallbackFrame?: TargetCoordinateFrame,
): PhysicalRoiBoxMWire | null {
  if (!roi) return null;
  return {
    min_m: [roi.minM[0], roi.minM[1], roi.minM[2]],
    max_m: [roi.maxM[0], roi.maxM[1], roi.maxM[2]],
    coordinate_frame: roi.coordinateFrame ?? fallbackFrame ?? "world_cartesian_m",
    ...(roi.referenceObjectId ? { reference_object_id: roi.referenceObjectId } : {}),
  };
}

function fromPhysicalRoiWire(
  wire: PhysicalRoiBoxMWire | null | undefined,
): PhysicalRoiBoxM | null {
  if (!wire) return null;
  return {
    minM: [wire.min_m[0], wire.min_m[1], wire.min_m[2]],
    maxM: [wire.max_m[0], wire.max_m[1], wire.max_m[2]],
    coordinateFrame: wire.coordinate_frame ?? "world_cartesian_m",
    ...(wire.reference_object_id ? { referenceObjectId: wire.reference_object_id } : {}),
  };
}

/**
 * Converts a TypeScript `AnalysisTargetScope` into the canonical Rust wire
 * `AnalysisTargetScope` schema (5 canonical kinds + optional `physical_roi_m`).
 */
export function toWireTargetScope(
  scope: AnalysisTargetScope,
  catalog?: TrajectoryTargetCatalogWire | null,
): AnalysisTargetScopeWire {
  const defaultFingerprint = catalog?.topology_fingerprint ?? undefined;
  const defaultFrame = catalog?.coordinate_frame ?? "world_cartesian_m";

  switch (scope.kind) {
    case "entire_domain":
    case "entire_magnetic_domain":
      return {
        kind: "entire_magnetic_domain",
        ...(scope.physicalRoiM
          ? { physical_roi_m: toPhysicalRoiWire(scope.physicalRoiM, scope.coordinateFrame ?? defaultFrame) }
          : {}),
        coordinate_frame: scope.coordinateFrame ?? defaultFrame,
        ...(scope.topologyFingerprint ?? defaultFingerprint
          ? { topology_fingerprint: scope.topologyFingerprint ?? defaultFingerprint }
          : {}),
        weight_rule: scope.weightRule ?? "auto",
      };
    case "all_recorded_samples":
      return {
        kind: "all_recorded_samples",
        weight_rule: scope.weightRule ?? "uniform_all_recorded_samples",
      };
    case "ferromagnet":
      return {
        kind: "ferromagnet",
        object_id: scope.objectId,
        ...(scope.layerId ? { layer_id: scope.layerId } : {}),
        ...(scope.physicalRoiM
          ? { physical_roi_m: toPhysicalRoiWire(scope.physicalRoiM, scope.coordinateFrame ?? defaultFrame) }
          : {}),
        coordinate_frame: scope.coordinateFrame ?? defaultFrame,
        ...(scope.topologyFingerprint ?? defaultFingerprint
          ? { topology_fingerprint: scope.topologyFingerprint ?? defaultFingerprint }
          : {}),
        weight_rule: scope.weightRule ?? "auto",
      };
    case "region":
      return {
        kind: "region",
        region_id: scope.regionId,
        ...(scope.objectId ? { object_id: scope.objectId } : {}),
        ...(scope.layerId ? { layer_id: scope.layerId } : {}),
        ...(scope.physicalRoiM
          ? { physical_roi_m: toPhysicalRoiWire(scope.physicalRoiM, scope.coordinateFrame ?? defaultFrame) }
          : {}),
        coordinate_frame: scope.coordinateFrame ?? defaultFrame,
        ...(scope.topologyFingerprint ?? defaultFingerprint
          ? { topology_fingerprint: scope.topologyFingerprint ?? defaultFingerprint }
          : {}),
        weight_rule: scope.weightRule ?? "auto",
      };
    case "physical_box":
      return {
        kind: "entire_magnetic_domain",
        physical_roi_m: {
          min_m: [scope.minM[0], scope.minM[1], scope.minM[2]],
          max_m: [scope.maxM[0], scope.maxM[1], scope.maxM[2]],
          coordinate_frame: scope.coordinateFrame ?? defaultFrame,
          ...(scope.referenceObjectId ? { reference_object_id: scope.referenceObjectId } : {}),
        },
        coordinate_frame: scope.coordinateFrame ?? defaultFrame,
        ...(scope.topologyFingerprint ?? defaultFingerprint
          ? { topology_fingerprint: scope.topologyFingerprint ?? defaultFingerprint }
          : {}),
        weight_rule: scope.weightRule ?? "auto",
      };
    case "spatial_roi":
      return {
        kind: catalog && !catalog.has_verified_magnetic_domain
          ? "all_recorded_samples"
          : "entire_magnetic_domain",
        coordinate_frame: defaultFrame,
        ...(scope.topologyFingerprint ?? defaultFingerprint
          ? { topology_fingerprint: scope.topologyFingerprint ?? defaultFingerprint }
          : {}),
        weight_rule: scope.weightRule ?? "auto",
      };
    case "custom_selection": {
      const physicalRoi =
        scope.physicalRoiM ??
        (scope.minM && scope.maxM
          ? {
              minM: scope.minM,
              maxM: scope.maxM,
              coordinateFrame: scope.coordinateFrame ?? defaultFrame,
              ...(scope.referenceObjectId ? { referenceObjectId: scope.referenceObjectId } : {}),
            }
          : null);
      const customIndices = scope.customIndices ?? scope.nodeIndices;
      return {
        kind: "custom_selection",
        ...(scope.objectId ? { object_id: scope.objectId } : {}),
        ...(scope.regionId ? { region_id: scope.regionId } : {}),
        ...(scope.layerId ? { layer_id: scope.layerId } : {}),
        ...(physicalRoi ? { physical_roi_m: toPhysicalRoiWire(physicalRoi, scope.coordinateFrame ?? defaultFrame) } : {}),
        coordinate_frame: scope.coordinateFrame ?? defaultFrame,
        ...(scope.topologyFingerprint ?? defaultFingerprint
          ? { topology_fingerprint: scope.topologyFingerprint ?? defaultFingerprint }
          : {}),
        weight_rule: scope.weightRule ?? "auto",
        ...(customIndices && customIndices.length > 0 ? { custom_indices: [...customIndices] } : {}),
      };
    }
  }
}

export function fromWireTargetScope(
  wire: AnalysisTargetScopeWire,
  catalog?: TrajectoryTargetCatalogWire | null,
): AnalysisTargetScope {
  const physicalRoiM = fromPhysicalRoiWire(wire.physical_roi_m);
  const common = {
    ...(wire.coordinate_frame ? { coordinateFrame: wire.coordinate_frame } : {}),
    ...(wire.topology_fingerprint ? { topologyFingerprint: wire.topology_fingerprint } : {}),
    ...(wire.weight_rule ? { weightRule: wire.weight_rule } : {}),
  };

  switch (wire.kind) {
    case "all_recorded_samples":
      return {
        kind: "all_recorded_samples",
        ...(wire.weight_rule ? { weightRule: wire.weight_rule } : {}),
      };
    case "ferromagnet": {
      const objectId = wire.object_id ?? "";
      const matched = (catalog?.objects ?? []).find((o) => o.object_id === objectId);
      return {
        kind: "ferromagnet",
        objectId,
        ...(matched?.name ? { objectLabel: matched.name } : {}),
        ...(wire.layer_id ? { layerId: wire.layer_id } : {}),
        ...(physicalRoiM ? { physicalRoiM } : {}),
        ...common,
      };
    }
    case "region": {
      const regionId = wire.region_id ?? "";
      const matched = (catalog?.regions ?? []).find(
        (r) => r.region_id === regionId && (!wire.object_id || r.object_id === wire.object_id),
      );
      return {
        kind: "region",
        regionId,
        ...(matched?.name ? { regionLabel: matched.name } : {}),
        ...(wire.object_id ? { objectId: wire.object_id } : {}),
        ...(wire.layer_id ? { layerId: wire.layer_id } : {}),
        ...(physicalRoiM ? { physicalRoiM } : {}),
        ...common,
      };
    }
    case "custom_selection":
      return {
        kind: "custom_selection",
        ...(wire.object_id ? { objectId: wire.object_id } : {}),
        ...(wire.region_id ? { regionId: wire.region_id } : {}),
        ...(wire.layer_id ? { layerId: wire.layer_id } : {}),
        ...(physicalRoiM ? { physicalRoiM } : {}),
        ...(wire.custom_indices ? { customIndices: [...wire.custom_indices] } : {}),
        ...common,
      };
    case "entire_magnetic_domain":
    default:
      return {
        kind: "entire_magnetic_domain",
        ...(physicalRoiM ? { physicalRoiM } : {}),
        ...common,
      };
  }
}

/**
 * Extracts regular-grid index `roi_box` / `z_range` for `TrajectoryPipelineSpec`.
 * On `fem_nodal`, always returns `{ roi_box: null, z_range: null }` so index ROI
 * is never silently sent on an unstructured mesh.
 */
export function extractWireIndexRoi(
  scope: AnalysisTargetScope,
  catalog?: TrajectoryTargetCatalogWire | null,
  axisOrder?: string | null,
): {
  readonly roi_box: [number, number, number, number] | null;
  readonly z_range: [number, number] | null;
} {
  if (isFemNodalCatalog(catalog, axisOrder)) {
    return { roi_box: null, z_range: null };
  }
  if (scope.kind === "spatial_roi") {
    return {
      roi_box: [
        Math.floor(scope.roiBox[0]),
        Math.floor(scope.roiBox[1]),
        Math.floor(scope.roiBox[2]),
        Math.floor(scope.roiBox[3]),
      ],
      z_range: scope.zRange
        ? [Math.floor(scope.zRange[0]), Math.floor(scope.zRange[1])]
        : null,
    };
  }
  if (scope.kind === "custom_selection") {
    return {
      roi_box: scope.roiBox
        ? [
            Math.floor(scope.roiBox[0]),
            Math.floor(scope.roiBox[1]),
            Math.floor(scope.roiBox[2]),
            Math.floor(scope.roiBox[3]),
          ]
        : null,
      z_range: scope.zRange
        ? [Math.floor(scope.zRange[0]), Math.floor(scope.zRange[1])]
        : null,
    };
  }
  return { roi_box: null, z_range: null };
}

function boxesIntersect(
  aMin: readonly [number, number, number],
  aMax: readonly [number, number, number],
  bMin: readonly [number, number, number],
  bMax: readonly [number, number, number],
): boolean {
  for (let axis = 0; axis < 3; axis += 1) {
    const lo = Math.max(aMin[axis]!, bMin[axis]!);
    const hi = Math.min(aMax[axis]!, bMax[axis]!);
    if (lo >= hi) return false;
  }
  return true;
}

function extractPhysicalRoi(scope: AnalysisTargetScope): PhysicalRoiBoxM | null {
  if (scope.kind === "physical_box") {
    return {
      minM: scope.minM,
      maxM: scope.maxM,
      coordinateFrame: scope.coordinateFrame,
      referenceObjectId: scope.referenceObjectId,
    };
  }
  if (
    scope.kind === "entire_domain" ||
    scope.kind === "entire_magnetic_domain" ||
    scope.kind === "ferromagnet" ||
    scope.kind === "region"
  ) {
    return scope.physicalRoiM ?? null;
  }
  if (scope.kind === "custom_selection") {
    if (scope.physicalRoiM) return scope.physicalRoiM;
    if (scope.minM && scope.maxM) {
      return {
        minM: scope.minM,
        maxM: scope.maxM,
        coordinateFrame: scope.coordinateFrame,
        referenceObjectId: scope.referenceObjectId,
      };
    }
  }
  return null;
}

/**
 * Fail-closed client-side validator mirroring backend TargetScope validation rules
 * (Spec 36 §7 & Stage 1D Target contract).
 */
export function validateTargetScope(
  scope: AnalysisTargetScope,
  catalog: TrajectoryTargetCatalogWire | null | undefined,
  operation: TrajectoryOperation = "temporal_fft",
  axisOrder?: string | null,
): TargetScopeValidationResult {
  const issues: TargetScopeValidationIssue[] = [];
  const warnings: string[] = [];
  const femNodal = isFemNodalCatalog(catalog, axisOrder);
  const methodSupport = resolveMethodSupport(catalog, operation);

  if (catalog?.warnings?.length) {
    warnings.push(...catalog.warnings);
  }

  if (methodSupport?.unavailable_reason) {
    issues.push({
      code: "method_unavailable",
      field: "kind",
      message: methodSupport.unavailable_reason,
    });
  }

  // 1. Index ROI / Z-slice rejection on FEM nodal trajectories (fail-closed, Spec 36 §7).
  const hasIndexRoi =
    scope.kind === "spatial_roi" ||
    (scope.kind === "custom_selection" && scope.roiBox != null);
  const hasZRange =
    (scope.kind === "spatial_roi" && scope.zRange != null) ||
    (scope.kind === "custom_selection" && scope.zRange != null);

  if (hasIndexRoi) {
    if (femNodal || (methodSupport && !methodSupport.supports_index_roi)) {
      issues.push({
        code: "fem_index_roi_unsupported",
        field: "roiBox",
        message:
          "Index roi_box is not supported on FEM nodal or non-grid trajectories; use physical bounds in meters (physical_roi_m) instead.",
      });
    } else {
      const box = scope.kind === "spatial_roi" ? scope.roiBox : scope.roiBox!;
      if (
        !box.every((v) => Number.isFinite(v)) ||
        box[0] < 0 ||
        box[2] < 0 ||
        box[1] <= box[0] ||
        box[3] <= box[2]
      ) {
        issues.push({
          code: "invalid_index_roi",
          field: "roiBox",
          message: "Index ROI box requires finite non-empty intervals [x0, x1) × [y0, y1).",
        });
      }
    }
  }

  if (hasZRange) {
    if (femNodal || (methodSupport && !methodSupport.supports_z_slice)) {
      issues.push({
        code: "fem_z_slice_unsupported",
        field: "zRange",
        message:
          "Index Z-slice [z0, z1) is only supported on regular FDM grids; use a physical Z-slab in meters on FEM nodal meshes.",
      });
    } else {
      const zr = scope.kind === "spatial_roi" ? scope.zRange! : scope.zRange!;
      if (!Number.isFinite(zr[0]) || !Number.isFinite(zr[1]) || zr[0] < 0 || zr[1] <= zr[0]) {
        issues.push({
          code: "invalid_index_roi",
          field: "zRange",
          message: "Z-slice requires a finite non-empty half-open interval [z0, z1).",
        });
      }
    }
  }

  // 2. Wire kind legality against catalog & method support.
  const wireScope = toWireTargetScope(scope, catalog);
  if (catalog) {
    const allowedKinds =
      methodSupport?.allowed_target_kinds ?? catalog.allowed_target_kinds ?? [];
    if (allowedKinds.length > 0 && !allowedKinds.includes(wireScope.kind)) {
      issues.push({
        code: "target_kind_unsupported",
        field: "kind",
        message: `Target "${wireScope.kind}" is not supported for ${operation} on this dataset (${catalog.discretization}).`,
      });
    }

    if (
      (scope.kind === "entire_domain" || scope.kind === "entire_magnetic_domain") &&
      !catalog.has_verified_magnetic_domain
    ) {
      issues.push({
        code: "unverified_magnetic_domain",
        field: "kind",
        message:
          'This archive lacks verified magnetic-domain metadata; explicitly select "All recorded samples" instead of assuming the entire magnetic domain.',
      });
    }
  }

  // 3. Object / Region immutable ID checks + physical bounds lookup for intersection tests.
  let referenceBoundsMin: readonly [number, number, number] | null =
    catalog?.bounds_min_m ?? null;
  let referenceBoundsMax: readonly [number, number, number] | null =
    catalog?.bounds_max_m ?? null;

  if (scope.kind === "ferromagnet") {
    if (!scope.objectId.trim()) {
      issues.push({
        code: "unknown_target_object",
        field: "objectId",
        message: "Select a ferromagnetic object by its immutable object_id.",
      });
    } else if (catalog) {
      const obj = (catalog.objects ?? []).find((entry) => entry.object_id === scope.objectId);
      if (!obj) {
        issues.push({
          code: "unknown_target_object",
          field: "objectId",
          message: `Object "${scope.objectId}" is not present in the verified target catalog for this trajectory.`,
        });
      } else {
        if (obj.bounds_min_m && obj.bounds_max_m) {
          referenceBoundsMin = obj.bounds_min_m;
          referenceBoundsMax = obj.bounds_max_m;
        }
        if (obj.active_sample_count === 0) {
          issues.push({
            code: "empty_target_intersection",
            field: "objectId",
            message: `Object "${obj.name}" (${obj.object_id}) has 0 active samples in this trajectory.`,
          });
        }
      }
    }
  }

  if (scope.kind === "region") {
    if (!scope.regionId.trim()) {
      issues.push({
        code: "unknown_target_region",
        field: "regionId",
        message: "Select a region by its immutable region_id.",
      });
    } else if (catalog) {
      const region = (catalog.regions ?? []).find(
        (entry) =>
          entry.region_id === scope.regionId &&
          (!scope.objectId || entry.object_id === scope.objectId),
      );
      if (!region) {
        issues.push({
          code: "unknown_target_region",
          field: "regionId",
          message: `Region "${scope.regionId}" is not present in the verified target catalog.`,
        });
      } else {
        if (region.bounds_min_m && region.bounds_max_m) {
          referenceBoundsMin = region.bounds_min_m;
          referenceBoundsMax = region.bounds_max_m;
        }
        if (region.active_sample_count === 0) {
          issues.push({
            code: "empty_target_intersection",
            field: "regionId",
            message: `Region "${region.name}" (${region.region_id}) has 0 active samples.`,
          });
        }
      }
    }
  }

  // 4. Physical ROI bounds in meters + non-empty intersection check.
  const physicalRoi = extractPhysicalRoi(scope);
  if (physicalRoi) {
    if (methodSupport && !methodSupport.supports_physical_roi) {
      issues.push({
        code: "physical_roi_unsupported",
        field: "physicalRoiM",
        message: `Physical ROI bounds are not supported for ${operation} on this dataset.`,
      });
    }
    const finiteMin = physicalRoi.minM.every((v) => Number.isFinite(v));
    const finiteMax = physicalRoi.maxM.every((v) => Number.isFinite(v));
    const ordered =
      finiteMin &&
      finiteMax &&
      physicalRoi.minM[0] < physicalRoi.maxM[0] &&
      physicalRoi.minM[1] < physicalRoi.maxM[1] &&
      physicalRoi.minM[2] < physicalRoi.maxM[2];

    if (!ordered) {
      issues.push({
        code: "invalid_physical_roi",
        field: "physicalRoiM",
        message: "Physical ROI requires finite bounds with min < max along x, y, and z (in meters).",
      });
    } else if (
      referenceBoundsMin &&
      referenceBoundsMax &&
      (physicalRoi.coordinateFrame ?? "world_cartesian_m") ===
        (catalog?.coordinate_frame ?? "world_cartesian_m")
    ) {
      if (!boxesIntersect(physicalRoi.minM, physicalRoi.maxM, referenceBoundsMin, referenceBoundsMax)) {
        issues.push({
          code: "empty_target_intersection",
          field: "physicalRoiM",
          message:
            "Physical ROI does not intersect the selected domain bounds (empty intersection is an error; never expands to full domain).",
        });
      }
    }
  }

  // 5. Custom selection topology fingerprint & index verification.
  if (scope.kind === "custom_selection") {
    const providedFp = scope.topologyFingerprint?.trim() || "";
    const catalogFp = catalog?.topology_fingerprint?.trim() || "";
    if (!providedFp) {
      issues.push({
        code: "topology_fingerprint_required",
        field: "topologyFingerprint",
        message:
          "Custom selection requires a verified topology_fingerprint bound to this trajectory revision.",
      });
    } else if (catalogFp && providedFp !== catalogFp) {
      issues.push({
        code: "topology_fingerprint_mismatch",
        field: "topologyFingerprint",
        message: `Topology fingerprint mismatch (${providedFp.slice(0, 12)} ≠ ${catalogFp.slice(0, 12)}). Re-select on the current topology.`,
      });
    }

    const indices = scope.customIndices ?? scope.nodeIndices ?? [];
    if (
      indices.length === 0 &&
      !physicalRoi &&
      !scope.roiBox &&
      !scope.objectId &&
      !scope.regionId
    ) {
      issues.push({
        code: "empty_custom_selection",
        field: "customIndices",
        message: "Custom selection must specify at least one index, object, region, or ROI bound.",
      });
    } else if (
      indices.some((idx) => !Number.isInteger(idx) || idx < 0) ||
      (catalog &&
        catalog.total_sample_count > 0 &&
        indices.some((idx) => idx >= catalog.total_sample_count))
    ) {
      issues.push({
        code: "empty_custom_selection",
        field: "customIndices",
        message: "Custom selection contains out-of-range sample/node indices.",
      });
    }
  } else if (
    "topologyFingerprint" in scope &&
    scope.topologyFingerprint &&
    catalog?.topology_fingerprint &&
    scope.topologyFingerprint !== catalog.topology_fingerprint
  ) {
    issues.push({
      code: "topology_fingerprint_mismatch",
      field: "topologyFingerprint",
      message:
        "Stored target scope topology_fingerprint does not match this dataset revision.",
    });
  }

  return {
    valid: issues.length === 0,
    issues,
    warnings,
  };
}

export function formatWeightRuleLabel(rule: TargetWeightRule): string {
  switch (rule) {
    case "auto":
      return "Auto (discretization default)";
    case "fdm_uniform_active_mask":
      return "FDM uniform active-cell mask";
    case "fem_p1_lumped_volume_clipped":
      return "FEM P1 lumped nodal volume (clipped to ROI)";
    case "uniform_all_recorded_samples":
      return "Uniform over all recorded samples";
  }
}

export function formatDiscretizationLabel(kind: TargetDiscretizationKind | string): string {
  switch (kind) {
    case "fdm":
      return "FDM regular grid";
    case "fdm_multilayer":
      return "FDM multilayer stack";
    case "fem_nodal":
      return "FEM unstructured nodal mesh";
    case "sample_only":
      return "Sample-only trace (no geometry map)";
    default:
      return kind;
  }
}

export function formatPhysicalCoordM(meters: number): string {
  if (!Number.isFinite(meters)) return "—";
  const abs = Math.abs(meters);
  if (abs === 0) return "0 nm";
  if (abs < 1e-6) return `${(meters * 1e9).toFixed(2)} nm`;
  if (abs < 1e-3) return `${(meters * 1e6).toFixed(3)} µm`;
  if (abs < 1) return `${(meters * 1e3).toFixed(3)} mm`;
  return `${meters.toFixed(4)} m`;
}

export function formatPhysicalBoundsSummary(
  minM: readonly [number, number, number] | null | undefined,
  maxM: readonly [number, number, number] | null | undefined,
): string {
  if (!minM || !maxM) return "—";
  return `x: [${formatPhysicalCoordM(minM[0])}, ${formatPhysicalCoordM(maxM[0])}] · y: [${formatPhysicalCoordM(minM[1])}, ${formatPhysicalCoordM(maxM[1])}] · z: [${formatPhysicalCoordM(minM[2])}, ${formatPhysicalCoordM(maxM[2])}]`;
}

export function formatTargetScopeSummary(
  scope: AnalysisTargetScope,
  catalog?: TrajectoryTargetCatalogWire | null,
): string {
  switch (scope.kind) {
    case "entire_domain":
    case "entire_magnetic_domain":
      return scope.physicalRoiM
        ? "Entire magnetic domain ∩ Physical ROI"
        : "Entire magnetic domain";
    case "all_recorded_samples":
      return "All recorded samples";
    case "ferromagnet": {
      const name =
        (catalog?.objects ?? []).find((o) => o.object_id === scope.objectId)?.name ??
        scope.objectLabel ??
        scope.objectId;
      return scope.physicalRoiM
        ? `Ferromagnet: ${name} ∩ Physical ROI`
        : `Ferromagnet: ${name}`;
    }
    case "region": {
      const name =
        (catalog?.regions ?? []).find((r) => r.region_id === scope.regionId)?.name ??
        scope.regionLabel ??
        scope.regionId;
      return scope.physicalRoiM
        ? `Region: ${name} ∩ Physical ROI`
        : `Region: ${name}`;
    }
    case "spatial_roi":
      return scope.zRange
        ? `Spatial ROI [${scope.roiBox.join(",")}] · Z[${scope.zRange[0]},${scope.zRange[1]})`
        : `Spatial ROI [${scope.roiBox.join(",")}]`;
    case "physical_box":
      return `Physical ROI (${formatPhysicalBoundsSummary(scope.minM, scope.maxM)})`;
    case "custom_selection": {
      const count = scope.customIndices?.length ?? scope.nodeIndices?.length ?? 0;
      return count > 0
        ? `Custom selection (${count} items)`
        : "Custom selection";
    }
  }
}

export function formatSimulationProvenanceSummary(
  prov: SimulationExecutionProvenanceWire | null | undefined,
): string | null {
  if (!prov) return null;
  const parts: string[] = [prov.discretization.toUpperCase()];
  if (prov.requested_device || prov.resolved_device) {
    const req = prov.requested_device ?? "auto";
    const res = prov.resolved_device ?? req;
    parts.push(req === res ? res.toUpperCase() : `${req} → ${res.toUpperCase()}`);
  }
  if (prov.resolved_backend) {
    parts.push(prov.resolved_backend);
  }
  if (prov.precision) {
    parts.push(prov.precision);
  }
  return parts.join(" · ");
}

export function formatAnalysisTelemetryProvenance(
  telemetry: PostprocessComputeTelemetryWithDevice | null | undefined,
): string | null {
  if (!telemetry) return null;
  const req = telemetry.requested_device || "auto";
  const res = telemetry.resolved_device ?? telemetry.executed_mode;
  const deviceText = req === res ? res : `${req} → ${res}`;
  const parts = [deviceText, telemetry.backend_label];
  if (telemetry.precision) {
    parts.push(telemetry.precision);
  }
  if (Number.isFinite(telemetry.elapsed_ms)) {
    parts.push(`${telemetry.elapsed_ms.toFixed(1)} ms`);
  }
  return parts.join(" · ");
}

export function isTargetScopeEqual(a: AnalysisTargetScope, b: AnalysisTargetScope): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}
