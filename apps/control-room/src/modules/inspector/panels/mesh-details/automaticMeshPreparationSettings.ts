type JsonRecord = Record<string, unknown>;

export interface FreshAutomaticMeshSettings {
  automaticMesh: JsonRecord;
  report: JsonRecord;
  settings: JsonRecord;
  sourceSceneRevision: number;
}

function asRecord(value: unknown): JsonRecord | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as JsonRecord)
    : null;
}

function finiteNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

/**
 * The caller must pass the session-scoped shared-domain report resource. Its
 * resource key also carries the active API/client scope, so another host's
 * report cannot leak into this inspector.
 */
export function resolveFreshAutomaticMeshSettings(
  reportResource: unknown,
  currentRevision: number | null | undefined,
): FreshAutomaticMeshSettings | null {
  const report = asRecord(asRecord(reportResource)?.report);
  const sourceRevision = finiteNumber(report?.source_scene_revision);
  if (!report || sourceRevision === null || sourceRevision !== currentRevision) {
    return null;
  }
  const automaticMesh = asRecord(report.automatic_mesh);
  const settings = asRecord(automaticMesh?.effective_settings);
  if (!automaticMesh || !settings) return null;
  return { automaticMesh, report, settings, sourceSceneRevision: sourceRevision };
}

export function automaticMeshTargetsMet(
  prepared: FreshAutomaticMeshSettings | null,
): boolean {
  if (!prepared) return false;
  const automaticMesh = prepared.automaticMesh;
  if (automaticMesh.status !== "measured") return false;
  const reportStatus = prepared.report.status;
  if (typeof reportStatus === "string" && /unmet|fail|error|degrad/i.test(reportStatus)) {
    return false;
  }
  const extent = asRecord(automaticMesh.extent);
  if (!extent) return true;
  if (extent.status !== undefined && extent.status !== "converged") return false;
  const candidates = Array.isArray(extent.candidates)
    ? extent.candidates.map(asRecord).filter((value): value is JsonRecord => value !== null)
    : [];
  const selectedIndex = finiteNumber(extent.selected_index);
  const selected =
    candidates.find((candidate) => candidate.selected === true) ??
    candidates.find((candidate) => finiteNumber(candidate.index) === selectedIndex);
  return !selected || selected.status === "passed";
}

function hasForcedAirbox(prepared: FreshAutomaticMeshSettings | null): boolean {
  return asRecord(prepared?.automaticMesh.force)?.airbox === true;
}

export function automaticAirboxDraftPatch(
  prepared: FreshAutomaticMeshSettings | null,
): JsonRecord {
  const airbox = asRecord(prepared?.settings.airbox);
  const patch: JsonRecord = {
    hasAirboxHmax: false,
    hasGrowthRate: false,
    hasCurvatureFactor: false,
    hasNarrowGapResolution: false,
    gradingChoice: "auto",
  };
  if (!airbox) return patch;
  const hmax = finiteNumber(airbox.airbox_hmax);
  if (hmax !== null) {
    patch.hasAirboxHmax = true;
    patch.airboxHmaxM = hmax;
  }
  const hmin = finiteNumber(airbox.airbox_hmin);
  if (hmin !== null) {
    patch.hasAirboxHmin = true;
    patch.airboxHminM = hmin;
  } else if (hasForcedAirbox(prepared) && airbox.airbox_hmin === null) {
    patch.hasAirboxHmin = false;
  }
  const growth = finiteNumber(airbox.airbox_growth_rate);
  if (growth !== null) {
    patch.hasGrowthRate = true;
    patch.growthRate = growth;
  }
  if (
    airbox.airbox_grading === "auto" ||
    airbox.airbox_grading === "geometric" ||
    airbox.airbox_grading === "linear"
  ) {
    patch.gradingChoice = airbox.airbox_grading;
  }
  const curvature = finiteNumber(airbox.airbox_curvature_factor);
  if (curvature !== null) {
    patch.hasCurvatureFactor = true;
    patch.curvatureFactor = curvature;
  }
  const narrowResolution = finiteNumber(airbox.gap_cells) ?? finiteNumber(airbox.airbox_narrow_region_resolution);
  if (narrowResolution !== null) {
    patch.hasNarrowGapResolution = true;
    patch.narrowGapResolution = narrowResolution;
  }
  return patch;
}

export function automaticBodyDraftPatch(
  prepared: FreshAutomaticMeshSettings | null,
  bodyId: string,
): JsonRecord | null {
  const allSettings = prepared?.settings;
  const bodies = asRecord(allSettings?.bodies);
  const body = asRecord(bodies?.[bodyId]);
  if (!body) return null;

  const patch: JsonRecord = {};
  const forcedIds = asRecord(prepared?.automaticMesh.force)?.body_object_ids;
  if (Array.isArray(forcedIds) && forcedIds.includes(bodyId)) {
    if (body.minimum_element_size === null) patch.minimumElementSize = null;
    // Forced sizing releases these authored controls. Keep any value the report actually supplies below.
    patch.curvatureFactor = "";
    patch.sizeFromCurvature = "";
    patch.narrowRegions = "";
    patch.narrowRegionResolution = "";
  }
  for (const [source, target] of [
    ["maximum_element_size", "maximumElementSize"],
    ["minimum_element_size", "minimumElementSize"],
  ] as const) {
    const value = finiteNumber(body[source]);
    if (value !== null) patch[target] = value;
  }
  for (const [source, target] of [
    ["maximum_element_growth_rate", "maximumElementGrowthRate"],
    ["curvature_factor", "curvatureFactor"],
    ["size_from_curvature", "sizeFromCurvature"],
    ["narrow_regions", "narrowRegions"],
    ["narrow_region_resolution", "narrowRegionResolution"],
    ["transition_growth", "transitionGrowth"],
    ["algorithm_2d", "algorithm2d"],
  ] as const) {
    const value = body[source];
    if (typeof value === "string" && value.trim()) patch[target] = value.trim();
    else if (typeof value === "number" && Number.isFinite(value)) patch[target] = String(value);
  }
  const transitionDistance = finiteNumber(body.maximum_transition_distance_m);
  if (transitionDistance !== null) patch.transitionDistance = String(transitionDistance);
  for (const [source, target] of [
    ["algorithm_3d", "algorithm3d"],
    ["optimize", "optimize"],
    ["optimize_iterations", "optimizeIterations"],
  ] as const) {
    const value = allSettings?.[source];
    if (typeof value === "string" && value.trim()) patch[target] = value.trim();
    else if (typeof value === "number" && Number.isFinite(value)) patch[target] = String(value);
  }
  return patch;
}

export function hasAutomaticBodyIntent(scene: unknown, bodyId: string): boolean {
  const study = asRecord(asRecord(scene)?.study);
  const intent = asRecord(study?.automatic_mesh);
  const rawIds = intent?.body_object_ids;
  return Array.isArray(rawIds) && rawIds.some((id) => id === bodyId);
}

export function automaticRefinementSummary(value: unknown): string | null {
  const settings = asRecord(value);
  if (!settings) return null;
  const parts: string[] = [];
  const count = finiteNumber(settings.refinement_count);
  if (count !== null) parts.push(`${count.toLocaleString("en-US")} local refinements`);
  const sources = asRecord(settings.refinements_by_source);
  if (sources) {
    const counts = Object.entries(sources)
      .filter((entry): entry is [string, number] => finiteNumber(entry[1]) !== null)
      .sort(([left], [right]) => left.localeCompare(right));
    if (counts.length) {
      parts.push(counts.map(([source, amount]) => `${source.replaceAll("_", " ")} ${amount}`).join(" · "));
    }
  }
  const localMin = finiteNumber(settings.minimum_local_size_m);
  if (localMin !== null) parts.push(`minimum local target ${formatNanometers(localMin)}`);
  const transition = finiteNumber(settings.maximum_transition_distance_m);
  if (transition !== null) parts.push(`largest transition ${formatNanometers(transition)}`);
  const layerCells = finiteNumber(settings.layer_cells);
  if (layerCells !== null) parts.push(`target of ${layerCells} cells through the layer`);
  const gapCells = finiteNumber(settings.gap_cells);
  if (gapCells !== null) parts.push(`target of ${gapCells} cells across gaps`);
  return parts.length ? parts.join(" · ") : null;
}

function formatNanometers(meters: number): string {
  return `${Number((meters * 1e9).toFixed(2))} nm`;
}

function automaticMeshIntentPatch(
  existingAutomaticMesh: unknown,
  bodyId: string | undefined,
  enabled: boolean,
): JsonRecord | null {
  const existing = asRecord(existingAutomaticMesh) ?? {};
  const bodyIds = Array.isArray(existing.body_object_ids)
    ? existing.body_object_ids.filter((id): id is string => typeof id === "string")
    : [];
  const nextBodyIds = bodyId
    ? (enabled
        ? [...new Set([...bodyIds, bodyId])]
        : bodyIds.filter((id) => id !== bodyId))
    : bodyIds;
  const forcedBodyIds = Array.isArray(existing.forced_body_object_ids)
    ? existing.forced_body_object_ids.filter((id): id is string => typeof id === "string")
    : [];
  const selectedBodyIds = new Set(nextBodyIds);
  const nextForcedBodyIds = forcedBodyIds.filter(id => selectedBodyIds.has(id));
  const existingAirbox = asRecord(existing.airbox);
  const otherKeys = Object.keys(existing).filter(
    key => key !== "airbox" && key !== "body_object_ids" && key !== "forced_body_object_ids",
  );
  const airboxRemains = bodyId ? existingAirbox !== null : enabled;
  if (!airboxRemains && nextBodyIds.length === 0 && otherKeys.length === 0) return null;

  const patch: JsonRecord = {};
  if (bodyId) {
    patch.body_object_ids = nextBodyIds.length ? nextBodyIds : null;
    if (nextForcedBodyIds.length !== forcedBodyIds.length) {
      patch.forced_body_object_ids = nextForcedBodyIds.length ? nextForcedBodyIds : null;
    }
  } else {
    patch.airbox = enabled ? (existingAirbox ?? {}) : null;
    if (nextBodyIds.length) patch.body_object_ids = nextBodyIds;
  }
  return patch;
}

function resolvedAirboxPolicyPatch(prepared: FreshAutomaticMeshSettings, config: JsonRecord): JsonRecord {
  const airbox = asRecord(prepared.settings.airbox);
  if (!airbox) return {};
  const forced = hasForcedAirbox(prepared);
  const patch: JsonRecord = {};
  const aliases = {
    airbox_hmax: ["maximum_element_size", "hmax"],
    airbox_hmin: ["minimum_element_size", "hmin"],
    airbox_growth_rate: ["growth_rate", "maximum_element_growth_rate"],
    airbox_grading: ["grading"],
    airbox_curvature_factor: ["curvature_factor"],
    airbox_narrow_region_resolution: ["narrow_region_resolution"],
  };
  for (const [key, otherKeys] of Object.entries(aliases)) {
    const rawValue = airbox[key];
    const value =
      key === "airbox_narrow_region_resolution" && rawValue == null && !forced
        ? airbox.gap_cells
        : rawValue;
    if (typeof value === "number" && Number.isFinite(value)) patch[key] = value;
    else if (key === "airbox_grading" && ["auto", "geometric", "linear"].includes(String(value))) {
      patch[key] = value;
    } else if (forced && value === null) patch[key] = null;
    else continue;

    if (forced) {
      // Merge-patch must remove authored aliases so they cannot restore an ignored limit.
      for (const alias of otherKeys) {
        if (Object.hasOwn(config, alias)) patch[alias] = null;
      }
    }
  }
  return patch;
}

export interface UniverseExtent {
  center: number[];
  size: number[];
}

export function extentFromBounds(value: unknown): UniverseExtent | null {
  if (!Array.isArray(value) || value.length !== 2) return null;
  const [low, high] = value;
  if (
    !Array.isArray(low) || !Array.isArray(high) || low.length !== 3 || high.length !== 3 ||
    ![...low, ...high].every((coordinate) => typeof coordinate === "number" && Number.isFinite(coordinate))
  ) return null;
  const size = high.map((coordinate, axis) => coordinate - low[axis]);
  if (size.some((component) => !Number.isFinite(component) || component <= 0)) return null;
  const center = low.map((coordinate, axis) => coordinate + size[axis] / 2);
  return { center, size };
}

function stableJson(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(stableJson).join(",")}]`;
  const record = asRecord(value);
  if (record) {
    return `{${Object.keys(record).sort().map((key) => `${JSON.stringify(key)}:${stableJson(record[key])}`).join(",")}}`;
  }
  return JSON.stringify(value) ?? "undefined";
}

function universeMeshBase(scene: JsonRecord, study: JsonRecord): JsonRecord {
  const universe = asRecord(scene.universe);
  const studyUniverseMesh = asRecord(study.universe_mesh);
  if (universe && studyUniverseMesh && stableJson(universe) !== stableJson(studyUniverseMesh)) {
    throw new Error("Universe and study universe mesh settings differ. Refresh the scene before changing automatic sizing.");
  }
  return { ...(universe ?? studyUniverseMesh ?? {}) };
}

export function currentUniverseExtent(
  scene: unknown,
  prepared: FreshAutomaticMeshSettings | null,
): UniverseExtent | null {
  const record = asRecord(scene);
  const config = asRecord(record?.universe) ?? asRecord(asRecord(record?.study)?.universe_mesh);
  const size = config?.size;
  const center = config?.center ?? [0, 0, 0];
  if (Array.isArray(size) && size.length === 3 && size.every(value => Number.isFinite(value) && value > 0)
    && Array.isArray(center) && center.length === 3 && center.every(Number.isFinite)) {
    return { size, center };
  }
  return extentFromBounds(prepared?.automaticMesh.bounds_m);
}

export function sameUniverseExtent(current: UniverseExtent | null, proposed: UniverseExtent): boolean {
  if (!current) return false;
  // Ignore only floating-point roundoff in the conversion from bounds to centre and size.
  return proposed.size.every((size, axis) => {
    const tolerance = 32 * Number.EPSILON * Math.max(size, Math.abs(proposed.center[axis]));
    return Math.abs(size - current.size[axis]) <= tolerance &&
      Math.abs(proposed.center[axis] - current.center[axis]) <= tolerance;
  });
}

function resolvedBodyObjectMeshPatch(
  prepared: FreshAutomaticMeshSettings,
  bodyId: string,
  existingObjectMesh: unknown,
): JsonRecord | null {
  const allSettings = prepared.settings;
  const bodies = asRecord(allSettings.bodies);
  const body = asRecord(bodies?.[bodyId]);
  if (!body) return null;

  const base = asRecord(existingObjectMesh) ?? {};
  const next: JsonRecord = {
    ...base,
    mode: "custom",
    // Clear legacy duplicate string aliases so subsequent edits to
    // maximum_element_size / minimum_element_size / maximum_element_growth_rate
    // are never shadowed by stale hmax / hmin / growth_rate keys.
    hmax: "",
    hmin: "",
    growth_rate: "",
  };

  const forcedIds = asRecord(prepared.automaticMesh.force)?.body_object_ids;
  const isForced = Array.isArray(forcedIds) && forcedIds.includes(bodyId);
  if (isForced) {
    if (body.minimum_element_size === null) {
      next.minimum_element_size = null;
    }
    next.curvature_factor = null;
    next.size_from_curvature = null;
    next.narrow_regions = null;
    next.narrow_region_resolution = null;
  }

  const hmax = finiteNumber(body.maximum_element_size);
  if (hmax !== null && hmax > 0) {
    next.maximum_element_size = String(hmax);
  }

  const hmin = finiteNumber(body.minimum_element_size);
  if (hmin !== null && hmin > 0) {
    next.minimum_element_size = String(hmin);
  }

  const growth = finiteNumber(body.maximum_element_growth_rate);
  if (growth !== null && growth > 0) {
    next.maximum_element_growth_rate = String(growth);
  }

  const algorithm3d = finiteNumber(allSettings.algorithm_3d);
  if (algorithm3d !== null) {
    next.algorithm_3d = Math.trunc(algorithm3d);
  }

  if (typeof allSettings.optimize === "string" && allSettings.optimize.trim()) {
    next.optimize = allSettings.optimize.trim();
  } else if (allSettings.optimize === null) {
    next.optimize = null;
  }

  const optimizeIterations = finiteNumber(allSettings.optimize_iterations);
  if (optimizeIterations !== null) {
    next.optimize_iterations = Math.trunc(optimizeIterations);
  }

  return next;
}

function patchObjectsWithPreparedManualMesh(
  sceneRecord: JsonRecord,
  prepared: FreshAutomaticMeshSettings | null,
  targetBodyIds: ReadonlySet<string>,
): unknown[] | null {
  if (!prepared || targetBodyIds.size === 0 || !Array.isArray(sceneRecord.objects)) {
    return null;
  }
  let matched = false;
  const nextObjects = sceneRecord.objects.map((entry) => {
    const obj = asRecord(entry);
    const id = typeof obj?.id === "string" ? obj.id : null;
    if (!obj || !id || !targetBodyIds.has(id)) return entry;
    const resolvedMesh = resolvedBodyObjectMeshPatch(
      prepared,
      id,
      obj.object_mesh ?? obj.mesh_override,
    );
    if (!resolvedMesh) return entry;
    matched = true;
    return {
      ...obj,
      object_mesh: resolvedMesh,
      mesh_override: resolvedMesh,
    };
  });
  return matched ? nextObjects : null;
}

export function buildAutomaticMeshToggleMergePatch({
  allToManual = false,
  approvedExtent,
  bodyId,
  enabled,
  scene,
  prepared,
}: {
  allToManual?: boolean;
  approvedExtent?: UniverseExtent;
  bodyId?: string;
  enabled: boolean;
  scene: unknown;
  prepared: FreshAutomaticMeshSettings | null;
}): JsonRecord {
  const sceneRecord = asRecord(scene) ?? {};
  const study = asRecord(sceneRecord.study) ?? {};

  if (allToManual && !enabled) {
    const existingAuto = asRecord(study.automatic_mesh) ?? {};
    const existingBodyIds = Array.isArray(existingAuto.body_object_ids)
      ? existingAuto.body_object_ids.filter((id): id is string => typeof id === "string")
      : [];
    const studyPatch: JsonRecord = { automatic_mesh: null };
    const patch: JsonRecord = { study: studyPatch };
    const nextObjects = patchObjectsWithPreparedManualMesh(
      sceneRecord,
      prepared,
      new Set(existingBodyIds),
    );
    if (nextObjects) {
      patch.objects = nextObjects;
    }
    if (asRecord(existingAuto.airbox) !== null && prepared) {
      const extent = extentFromBounds(prepared.automaticMesh.bounds_m);
      if (extent) {
        const config = universeMeshBase(sceneRecord, study);
        const mirrorPatch: JsonRecord = {
          ...config,
          mode: "manual",
          size: extent.size,
          center: extent.center,
          ...resolvedAirboxPolicyPatch(prepared, config),
        };
        patch.universe = mirrorPatch;
        studyPatch.universe_mesh = mirrorPatch;
      }
    }
    return patch;
  }

  const automaticMesh = automaticMeshIntentPatch(study.automatic_mesh, bodyId, enabled);
  const studyPatch: JsonRecord = { automatic_mesh: automaticMesh };
  const patch: JsonRecord = { study: studyPatch };
  if (bodyId) {
    if (!enabled) {
      const nextObjects = patchObjectsWithPreparedManualMesh(
        sceneRecord,
        prepared,
        new Set([bodyId]),
      );
      if (nextObjects) {
        patch.objects = nextObjects;
      }
    }
    return patch;
  }

  const config = universeMeshBase(sceneRecord, study);
  if (enabled) {
    if (!approvedExtent || approvedExtent.size.length !== 3 || approvedExtent.center.length !== 3 ||
        approvedExtent.size.some(value => !Number.isFinite(value) || value <= 0) ||
        !approvedExtent.center.every(Number.isFinite)) {
      throw new Error("Review and approve the Universe dimensions before applying automatic sizing.");
    }
    const mirrorPatch: JsonRecord = {
      ...config,
      mode: "manual",
      size: approvedExtent.size,
      center: approvedExtent.center,
      airbox_hmax: null,
      maximum_element_size: null,
      hmax: null,
      airbox_growth_rate: null,
      growth_rate: null,
      airbox_grading: null,
      airbox_curvature_factor: null,
      curvature_factor: null,
      airbox_narrow_region_resolution: null,
      narrow_region_resolution: null,
    };
    patch.universe = mirrorPatch;
    studyPatch.universe_mesh = mirrorPatch;
    // MO-4: clear stale manual study.mesh_defaults AND study.shared_domain_mesh
    // sizing overrides so /meshing/policies/shared-domain, MeshRootSpec,
    // SharedDomainMeshSpec, and MeshBuildDialog never display stale manual hmax
    // alongside active automatic mesh preparation.
    const existingMeshDefaults = asRecord(study.mesh_defaults);
    studyPatch.mesh_defaults = {
      ...(existingMeshDefaults ?? {}),
      hmax: null,
      maximum_element_size: null,
    };
    const existingSharedDomainMesh = asRecord(study.shared_domain_mesh);
    studyPatch.shared_domain_mesh = {
      ...(existingSharedDomainMesh ?? {}),
      hmax: null,
      maximum_element_size: null,
    };
    return patch;
  }

  const extent = extentFromBounds(prepared?.automaticMesh.bounds_m);
  if (!extent || !prepared) return patch;
  const mirrorPatch: JsonRecord = {
    ...config,
    mode: "manual",
    size: extent.size,
    center: extent.center,
    ...resolvedAirboxPolicyPatch(prepared, config),
  };
  patch.universe = mirrorPatch;
  studyPatch.universe_mesh = mirrorPatch;
  return patch;
}

export function automaticAlgorithmSummary(settings: unknown): string | null {
  const record = asRecord(settings);
  if (!record) return null;
  const parts: string[] = [];
  const algorithm = finiteNumber(record.algorithm_3d);
  if (algorithm !== null) parts.push(`Gmsh 3D algorithm ${algorithm}`);
  if (typeof record.optimize === "string" && record.optimize.trim()) {
    const iterations = finiteNumber(record.optimize_iterations);
    parts.push(`optimizer ${record.optimize.trim()}${iterations !== null ? ` (${iterations} iterations)` : ""}`);
  } else if (record.optimize === null) {
    parts.push("optimizer off");
  }
  return parts.length ? parts.join(" · ") : null;
}
