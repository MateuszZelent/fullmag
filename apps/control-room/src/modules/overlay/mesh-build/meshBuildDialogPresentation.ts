import type { JsonObject } from "@/kernel/api/apiTypes";
import {
  meshBuildPhaseStatusIsActive,
  normalizeMeshBuildPhases,
} from "@/shared/domain/mesh/meshBuildPhases";
import {
  diffMeshPolicies,
  type MeshPolicyDiffRow,
} from "@/shared/domain/mesh/meshPolicyDiff";

export type MeshBuildHeroTone = "default" | "accent" | "success" | "warning" | "muted";
export type MeshBuildHeroIcon = "scope" | "sizing" | "topology" | "current";

export interface MeshBuildHeroCard {
  icon: MeshBuildHeroIcon;
  id: string;
  label: string;
  subline?: string | null;
  tone?: MeshBuildHeroTone;
  value: string;
}

export interface MeshBuildLiveProgress {
  activePhaseLabel: string;
  completedCount: number;
  detail?: string | null;
  percent: number | null;
  totalCount: number;
}

export interface MeshBuildTechnicalDetail {
  label: string;
  value: string;
}

export interface SceneObjectSummary {
  id?: string | null;
  mesh_config?: Record<string, unknown> | null;
  mesh_override?: Record<string, unknown> | null;
  name?: string | null;
  object_mesh?: Record<string, unknown> | null;
}

export function resolveSceneObjectMeshConfig(
  obj: SceneObjectSummary | null | undefined,
): JsonObject | null {
  return (
    asRecord(obj?.object_mesh) ??
    asRecord(obj?.mesh_override) ??
    asRecord(obj?.mesh_config)
  );
}

interface SceneRegionSummary {
  id?: string | null;
  mesh_policy?: Record<string, unknown> | null;
  name?: string | null;
  owner_object_id?: string | null;
  realization_policy?: string | null;
  region_id?: string | null;
}

function asRecord(value: unknown): JsonObject | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as JsonObject)
    : null;
}

function asFiniteNumber(value: unknown): number | null {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim().length > 0) {
    const parsed = Number(value.trim());
    if (Number.isFinite(parsed)) return parsed;
  }
  return null;
}

function asNonEmptyString(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

export function formatMeshLength(meters: number): string {
  const abs = Math.abs(meters);
  if (abs >= 1) return `${Number(meters.toFixed(3))} m`;
  if (abs >= 1e-3) return `${Number((meters * 1e3).toFixed(2))} mm`;
  if (abs >= 1e-6) return `${Number((meters * 1e6).toFixed(2))} µm`;
  if (abs >= 1e-9) return `${Number((meters * 1e9).toFixed(2))} nm`;
  if (abs > 0) return `${meters.toExponential(2)} m`;
  return "0 m";
}

export function resolveObjectDisplayName(
  objectId: string | null | undefined,
  objects: readonly SceneObjectSummary[] | null | undefined,
): string {
  if (!objectId) return "Selected object";
  const found = objects?.find((obj) => obj.id === objectId);
  const name = asNonEmptyString(found?.name);
  if (name) return name;
  return objectId;
}

function formatAirboxSubline(
  scene: Record<string, unknown> | null | undefined,
  universeConfig: JsonObject | null,
): string {
  const study = asRecord(scene?.study);
  if (study?.demag_enabled === false) return "Airbox: Disabled";
  const mode = asNonEmptyString(universeConfig?.mode)?.toLowerCase() ?? "auto";
  if (mode === "manual") {
    const size = universeConfig?.size;
    if (Array.isArray(size) && size.length >= 3) {
      const nums = size.slice(0, 3).map((v) => asFiniteNumber(v));
      if (nums.every((n): n is number => n !== null && n > 0)) {
        const allEqual = nums[0] === nums[1] && nums[1] === nums[2];
        return allEqual
          ? `Airbox: Manual (${formatMeshLength(nums[0]!)})`
          : `Airbox: Manual (${nums.map((n) => formatMeshLength(n!)).join(" × ")})`;
      }
    }
    return "Airbox: Manual box";
  }
  const padding = universeConfig?.padding;
  if (Array.isArray(padding) && padding.length >= 3) {
    const nums = padding.slice(0, 3).map((v) => asFiniteNumber(v));
    if (nums.every((n): n is number => n !== null && n >= 0)) {
      const maxPad = Math.max(...nums.map((n) => n!));
      if (maxPad > 0) {
        return `Airbox: Auto (${formatMeshLength(maxPad)} pad)`;
      }
    }
  }
  return "Airbox: Auto";
}

function resolveEffectiveLength(
  records: readonly (JsonObject | null)[],
  keys: readonly string[],
): number | null {
  for (const record of records) {
    if (!record) continue;
    for (const key of keys) {
      const value = asFiniteNumber(record[key]);
      if (value !== null && value > 0) return value;
    }
  }
  return null;
}

function shortStrategyLabel(strategyRaw: string): string {
  const normalized = strategyRaw.toLowerCase();
  if (normalized === "swept_hex") return "Swept hex";
  if (normalized === "swept_prism" || normalized === "prismatic") return "Swept prism";
  if (normalized === "thin_film_tetrahedral") return "Thin-film tet";
  if (normalized === "free_tetrahedral" || normalized === "tetrahedral") return "Free tet";
  return strategyRaw.replace(/_/g, " ");
}

function resolveStrategyLabel(
  strategyRaw: string | null,
  order: number,
  isMixedAcrossObjects: boolean,
): string {
  const tetLabel = order === 2 ? "Tet10" : "Tet4";
  const normalized = strategyRaw?.toLowerCase() ?? "free_tetrahedral";
  if (normalized === "swept_hex") {
    return isMixedAcrossObjects
      ? `Mixed · Swept hex`
      : `Hex8 · Swept hex`;
  }
  if (normalized === "swept_prism" || normalized === "prismatic") {
    return isMixedAcrossObjects
      ? `Mixed · Swept prism`
      : `Prism6 · Swept prism`;
  }
  if (normalized === "thin_film_tetrahedral") {
    return `${tetLabel} · Thin-film tet`;
  }
  return `${tetLabel} · Free tet`;
}

function resolveMetricNumber(
  record: JsonObject | null | undefined,
  paths: readonly (readonly string[])[],
): number | null {
  for (const path of paths) {
    let cursor: unknown = record;
    for (const segment of path) {
      const next = asRecord(cursor);
      if (!next) {
        cursor = undefined;
        break;
      }
      cursor = next[segment];
    }
    const num = asFiniteNumber(cursor);
    if (num !== null) return num;
  }
  return null;
}

export function buildFemHeroCards(input: {
  currentManifest: JsonObject | null | undefined;
  currentQuality: JsonObject | null | undefined;
  meshRevision: number | null | undefined;
  objectDisplayName?: string | null;
  objectId: string | null;
  objectPolicy?: { config?: unknown; effective_config?: unknown } | null;
  objects?: readonly SceneObjectSummary[] | null;
  regions?: readonly SceneRegionSummary[] | null;
  scene?: Record<string, unknown> | null;
  sharedPolicy?: { config?: unknown; effective_config?: unknown } | null;
  universePolicy?: { config?: unknown; effective_config?: unknown } | null;
}): MeshBuildHeroCard[] {
  const study = asRecord(input.scene?.study);
  const importedMesh = asRecord(study?.shared_domain_mesh_source)?.kind === "explicit";
  const objEffective = asRecord(input.objectPolicy?.effective_config);
  const objConfig = asRecord(input.objectPolicy?.config);
  const sharedEffective = asRecord(input.sharedPolicy?.effective_config);
  const sharedConfig = asRecord(input.sharedPolicy?.config);
  const universeEffective = asRecord(input.universePolicy?.effective_config);
  const universeConfig = asRecord(input.universePolicy?.config);

  const objects = input.objects ?? [];
  const regions = input.regions ?? [];
  const airboxSubline = formatAirboxSubline(
    input.scene,
    universeConfig ?? universeEffective,
  );

  // 1. Scope card
  let scopeValue: string;
  let scopeSubline: string;
  if (input.objectId) {
    scopeValue =
      asNonEmptyString(input.objectDisplayName) ??
      resolveObjectDisplayName(input.objectId, objects);
    const ownedRegionCount = regions.filter(
      (reg) => reg.owner_object_id === input.objectId,
    ).length;
    scopeSubline =
      ownedRegionCount > 0
        ? `Single object · +${ownedRegionCount} ${ownedRegionCount === 1 ? "region" : "regions"}`
        : "Single object mesh";
  } else {
    const objPart = `${objects.length} ${objects.length === 1 ? "object" : "objects"}`;
    const regPart =
      regions.length > 0
        ? ` · +${regions.length} ${regions.length === 1 ? "region" : "regions"}`
        : "";
    scopeValue = `${objPart}${regPart}`;
    scopeSubline = airboxSubline;
  }

  // 2. Effective Sizing card (NEVER "N changes")
  const sizingSources = input.objectId
    ? [objConfig, objEffective, sharedConfig, sharedEffective, universeConfig, universeEffective]
    : [sharedConfig, sharedEffective, universeConfig, universeEffective];
  const hmin = resolveEffectiveLength(sizingSources, [
    "hmin",
    "minimum_element_size",
    "adaptive_h_min",
  ]);
  const hmax = resolveEffectiveLength(sizingSources, [
    "hmax",
    "maximum_element_size",
    "adaptive_h_max",
  ]);
  const airboxHmax = resolveEffectiveLength(
    [universeConfig, universeEffective],
    ["airbox_hmax", "maximum_element_size", "hmax"],
  );
  const growthRate =
    resolveEffectiveLength(sizingSources, [
      "growth_rate",
      "maximum_element_growth_rate",
    ]) ?? null;

  const sizingValue =
    hmin !== null && hmax !== null
      ? `${formatMeshLength(hmin)} → ${formatMeshLength(hmax)}`
      : hmax !== null
        ? `Max ${formatMeshLength(hmax)}`
        : hmin !== null
          ? `Min ${formatMeshLength(hmin)}`
          : "Auto";

  const sizingSubline =
    !input.objectId && airboxHmax !== null
      ? `Airbox max: ${formatMeshLength(airboxHmax)}`
      : growthRate !== null
        ? `Growth rate ${Number(growthRate.toFixed(2))}×`
        : input.objectId && airboxHmax !== null
          ? `Airbox max: ${formatMeshLength(airboxHmax)}`
          : "Inherited policy defaults";

  // 3. Topology & Optimizer card
  const orderNum =
    asFiniteNumber(objConfig?.order) ??
    asFiniteNumber(objEffective?.order) ??
    asFiniteNumber(sharedConfig?.order) ??
    asFiniteNumber(sharedEffective?.order) ??
    1;
  const order = orderNum === 2 ? 2 : 1;

  let topologyValue: string;
  if (input.objectId) {
    const strategy =
      asNonEmptyString(objConfig?.mesh_strategy) ??
      asNonEmptyString(objConfig?.topology) ??
      asNonEmptyString(objEffective?.mesh_strategy) ??
      asNonEmptyString(sharedConfig?.mesh_strategy) ??
      asNonEmptyString(sharedEffective?.mesh_strategy);
    topologyValue = resolveStrategyLabel(strategy, order, false);
  } else {
    const sharedFallbackStrategy =
      asNonEmptyString(sharedConfig?.mesh_strategy) ??
      asNonEmptyString(sharedEffective?.mesh_strategy) ??
      "free_tetrahedral";
    const uniqueStrategies: string[] = [];
    const seen = new Set<string>();
    for (const obj of objects) {
      const cfg = resolveSceneObjectMeshConfig(obj);
      const effective =
        asNonEmptyString(cfg?.mesh_strategy) ??
        asNonEmptyString(cfg?.topology) ??
        sharedFallbackStrategy;
      const key = effective.toLowerCase();
      if (!seen.has(key)) {
        seen.add(key);
        uniqueStrategies.push(effective);
      }
    }
    if (uniqueStrategies.length > 1) {
      const summary =
        uniqueStrategies.length === 2
          ? `${shortStrategyLabel(uniqueStrategies[0]!)} + ${shortStrategyLabel(uniqueStrategies[1]!)}`
          : `${shortStrategyLabel(uniqueStrategies[0]!)} + ${uniqueStrategies.length - 1} more`;
      topologyValue = `Mixed · ${summary}`;
    } else if (uniqueStrategies.length === 1) {
      topologyValue = resolveStrategyLabel(uniqueStrategies[0]!, order, false);
    } else {
      const strategy =
        asNonEmptyString(sharedConfig?.mesh_strategy) ??
        asNonEmptyString(sharedEffective?.mesh_strategy);
      topologyValue = resolveStrategyLabel(strategy, order, false);
    }
  }

  // Tet4 connectivity can carry quadratic geometry and a P2 field independently.
  const geometry = study?.fem_geometry_order;
  const field = study?.fem_magnetization_order;
  const orders = [
    geometry === "quadratic" ? "Geometry P2"
      : geometry === "linear" ? "Geometry P1"
      : geometry === "auto" ? "Geometry auto" : null,
    field === 1 || field === 2 ? `Magnetization P${field}` : null,
  ].filter(Boolean).join(" · ");
  if (!orders) topologyValue = `P${order} ${topologyValue}`;

  const rawOptimize =
    objConfig?.optimize ??
    objEffective?.optimize ??
    sharedConfig?.optimize ??
    sharedEffective?.optimize;
  const optimizeMethod =
    asNonEmptyString(rawOptimize) ??
    asNonEmptyString(objConfig?.optimize_method) ??
    asNonEmptyString(objEffective?.optimize_method) ??
    asNonEmptyString(sharedConfig?.optimize_method) ??
    asNonEmptyString(sharedEffective?.optimize_method);
  const optimizeMethodLower = optimizeMethod?.toLowerCase() ?? "";
  const optimizerSubline =
    rawOptimize === false ||
    optimizeMethodLower === "none" ||
    optimizeMethodLower === "disabled" ||
    optimizeMethodLower === "false"
      ? "Optimizer: Disabled"
      : optimizeMethod && optimizeMethodLower !== "true"
        ? `Optimizer: ${optimizeMethod}`
        : rawOptimize === true
          ? "Optimizer: Enabled"
          : "Optimizer: Default";

  // 4. Current Mesh card
  const manifest = input.currentManifest ?? null;
  const quality = input.currentQuality ?? null;
  const elemCount = resolveMetricNumber(manifest, [
    ["element_count"],
    ["topology_counts", "element_count"],
  ]);
  const nodeCount = resolveMetricNumber(manifest, [
    ["node_count"],
    ["topology_counts", "node_count"],
  ]);
  const sicnP5 = resolveMetricNumber(quality, [
    ["quality", "sicn_p5"],
    ["quality", "sicn", "p05"],
    ["sicn", "p05"],
    ["summary", "sicn_p05"],
  ]);
  const gammaMin = resolveMetricNumber(quality, [
    ["quality", "gamma_min"],
    ["quality", "gamma", "min"],
    ["gamma", "min"],
    ["summary", "gamma_min"],
  ]);

  let currentValue: string;
  let currentSubline: string;
  let currentTone: MeshBuildHeroTone = "default";
  if (manifest && elemCount !== null) {
    currentValue =
      nodeCount !== null
        ? `${Math.round(elemCount).toLocaleString("en-US")} elems · ${Math.round(nodeCount).toLocaleString("en-US")} nodes`
        : `${Math.round(elemCount).toLocaleString("en-US")} elems`;
    const qualityParts: string[] = [];
    if (sicnP5 !== null) qualityParts.push(`SICN p05 ${Number(sicnP5.toFixed(3))}`);
    if (gammaMin !== null) qualityParts.push(`Gamma ${Number(gammaMin.toFixed(3))}`);
    currentSubline =
      qualityParts.length > 0
        ? qualityParts.join(" · ")
        : input.meshRevision != null && input.meshRevision > 0
          ? `Mesh rev ${input.meshRevision}`
          : "Active realized mesh";
  } else if (manifest) {
    currentValue =
      input.meshRevision != null && input.meshRevision > 0
        ? `Mesh rev ${input.meshRevision}`
        : "Active mesh";
    currentSubline = "Will be replaced on rebuild";
  } else {
    currentValue = "First build";
    currentSubline = "No existing mesh";
    currentTone = "muted";
  }

  return [
    {
      icon: "scope",
      id: "scope",
      label: "Scope",
      subline: scopeSubline,
      tone: "accent",
      value: scopeValue,
    },
    {
      icon: "sizing",
      id: "sizing",
      label: "Effective Sizing",
      subline: importedMesh ? "Defined by the supplied mesh" : sizingSubline,
      value: importedMesh ? "From file" : sizingValue,
    },
    {
      icon: "topology",
      id: "topology",
      label: !importedMesh && orders ? `Topology · ${optimizerSubline}` : "Topology & Optimizer",
      subline: importedMesh ? "Preserved from file" : orders || optimizerSubline,
      value: importedMesh ? "Imported topology" : topologyValue,
    },
    {
      icon: "current",
      id: "current",
      label: "Current Mesh",
      subline: currentSubline,
      tone: currentTone,
      value: currentValue,
    },
  ];
}

function normalizePreviousObjectSnapshots(
  raw: unknown,
): Record<string, JsonObject> {
  const result: Record<string, JsonObject> = {};
  if (Array.isArray(raw)) {
    for (const item of raw) {
      const rec = asRecord(item);
      if (!rec) continue;
      const key =
        asNonEmptyString(rec.object_id) ??
        asNonEmptyString(rec.geometry) ??
        asNonEmptyString(rec.geometry_name) ??
        asNonEmptyString(rec.object_name) ??
        asNonEmptyString(rec.id);
      if (key) {
        result[key] = rec;
      }
    }
    return result;
  }
  const map = asRecord(raw);
  if (map) {
    for (const [key, val] of Object.entries(map)) {
      const rec = asRecord(val);
      if (rec) result[key] = rec;
    }
  }
  return result;
}

function normalizePreviousRegionSnapshotEntry(
  rec: JsonObject,
): JsonObject | null {
  const nestedPolicy = asRecord(rec.mesh_policy);
  const realization = asNonEmptyString(rec.realization_policy);
  if (nestedPolicy || realization || "owner_object" in rec || "owner_geometry_name" in rec) {
    const combined: JsonObject = {
      ...(nestedPolicy ?? {}),
      ...(realization ? { realization_policy: realization } : {}),
    };
    return Object.keys(combined).length > 0 ? combined : null;
  }
  return rec;
}

function normalizePreviousRegionSnapshots(
  raw: unknown,
): Record<string, JsonObject> {
  const result: Record<string, JsonObject> = {};
  if (Array.isArray(raw)) {
    for (const item of raw) {
      const rec = asRecord(item);
      if (!rec) continue;
      const regId = asNonEmptyString(rec.region_id) ?? asNonEmptyString(rec.id);
      if (!regId) continue;
      const normalized = normalizePreviousRegionSnapshotEntry(rec);
      if (normalized) {
        result[regId] = normalized;
      }
    }
    return result;
  }
  const map = asRecord(raw);
  if (map) {
    for (const [regId, val] of Object.entries(map)) {
      const rec = asRecord(val);
      if (!rec) continue;
      const normalized = normalizePreviousRegionSnapshotEntry(rec);
      if (normalized) {
        result[regId] = normalized;
      }
    }
  }
  return result;
}

export function buildFemPolicyDiffRows(input: {
  objectDisplayName?: string | null;
  objectId: string | null;
  objectPolicyConfig: JsonObject | null;
  previousSnapshot: JsonObject | null;
  sceneObjects?: readonly SceneObjectSummary[] | null;
  sceneRegions?: readonly SceneRegionSummary[] | null;
  sharedPolicyConfig: JsonObject | null;
  universePolicyConfig: JsonObject | null;
}): MeshPolicyDiffRow[] {
  const previousSnapshot = input.previousSnapshot;
  const rows: MeshPolicyDiffRow[] = [];
  const prevObjects = normalizePreviousObjectSnapshots(previousSnapshot?.objects);
  const prevRegions = normalizePreviousRegionSnapshots(previousSnapshot?.regions);

  if (input.objectId) {
    const targetObj = input.sceneObjects?.find((obj) => obj.id === input.objectId);
    const targetName = asNonEmptyString(targetObj?.name);
    const prevObject =
      prevObjects[input.objectId] ??
      (targetName ? prevObjects[targetName] : undefined) ??
      null;
    rows.push(
      ...diffMeshPolicies({
        current: prevObject,
        draft: input.objectPolicyConfig,
        scope: "object",
        scopeLabel:
          asNonEmptyString(input.objectDisplayName) ??
          resolveObjectDisplayName(input.objectId, input.sceneObjects),
      }),
    );
    return rows.filter((row) => row.state !== "unchanged");
  }

  // Shared domain policy diff
  rows.push(
    ...diffMeshPolicies({
      current: asRecord(previousSnapshot?.shared_domain),
      draft: input.sharedPolicyConfig,
      scope: "shared-domain",
      scopeLabel: "Shared domain",
    }),
  );

  // Airbox / universe policy diff
  rows.push(
    ...diffMeshPolicies({
      current: asRecord(previousSnapshot?.universe),
      draft: input.universePolicyConfig,
      scope: "airbox",
      scopeLabel: "Airbox",
    }),
  );

  // Per-object override diffs: always diff scene objects against normalized
  // canonical_policy_snapshot.objects (array or record, including empty []).
  const sceneObjects = input.sceneObjects ?? [];
  const seenObjectKeys = new Set<string>();
  for (const obj of sceneObjects) {
    const objId = asNonEmptyString(obj.id);
    if (!objId) continue;
    const objName = asNonEmptyString(obj.name);
    let prevCfg: JsonObject | null = null;
    if (prevObjects[objId]) {
      prevCfg = prevObjects[objId]!;
      seenObjectKeys.add(objId);
    } else if (objName && prevObjects[objName]) {
      prevCfg = prevObjects[objName]!;
      seenObjectKeys.add(objName);
    }
    const nextCfg = resolveSceneObjectMeshConfig(obj);
    if (!prevCfg && !nextCfg) continue;
    rows.push(
      ...diffMeshPolicies({
        current: prevCfg,
        draft: nextCfg,
        scope: "object",
        scopeLabel: objName ?? objId,
      }),
    );
  }
  for (const [objKey, prevCfg] of Object.entries(prevObjects)) {
    if (seenObjectKeys.has(objKey)) continue;
    rows.push(
      ...diffMeshPolicies({
        current: prevCfg,
        draft: null,
        scope: "object",
        scopeLabel: objKey,
      }),
    );
  }

  // Per-region mesh policy diffs: always diff scene regions against normalized
  // canonical_policy_snapshot.regions (array or record, including empty []).
  const sceneRegions = input.sceneRegions ?? [];
  const seenRegionIds = new Set<string>();
  for (const reg of sceneRegions) {
    const regId = asNonEmptyString(reg.region_id) ?? asNonEmptyString(reg.id);
    if (!regId) continue;
    seenRegionIds.add(regId);
    const prevReg = prevRegions[regId] ?? null;
    const nextPolicy = asRecord(reg.mesh_policy);
    const nextRealization = asNonEmptyString(reg.realization_policy);
    const nextReg: JsonObject | null =
      nextPolicy || nextRealization
        ? {
            ...(nextPolicy ?? {}),
            ...(nextRealization ? { realization_policy: nextRealization } : {}),
          }
        : null;
    if (!prevReg && !nextReg) continue;
    rows.push(
      ...diffMeshPolicies({
        current: prevReg,
        draft: nextReg,
        scope: "region",
        scopeLabel: asNonEmptyString(reg.name) ?? regId,
      }),
    );
  }
  for (const [regId, prevReg] of Object.entries(prevRegions)) {
    if (seenRegionIds.has(regId)) continue;
    rows.push(
      ...diffMeshPolicies({
        current: prevReg,
        draft: null,
        scope: "region",
        scopeLabel: regId,
      }),
    );
  }

  return rows.filter((row) => row.state !== "unchanged");
}

export function buildLiveMeshBuildProgress(
  activeBuildData: Record<string, unknown> | null | undefined,
): MeshBuildLiveProgress {
  const phases = normalizeMeshBuildPhases(activeBuildData?.mesh_pipeline_status);
  const completedStatuses = new Set([
    "complete",
    "completed",
    "done",
    "ready",
    "success",
    "successful",
  ]);
  const completedCount = phases.filter((phase) =>
    completedStatuses.has(phase.status.toLowerCase()),
  ).length;
  const explicitRunningStatuses = new Set([
    "active",
    "building",
    "generating",
    "running",
    "started",
  ]);
  const explicitActiveIndex = phases.findIndex((phase) =>
    explicitRunningStatuses.has(phase.status.toLowerCase()),
  );
  const activeIndex =
    explicitActiveIndex >= 0
      ? explicitActiveIndex
      : phases.findIndex((phase, index) =>
          meshBuildPhaseStatusIsActive(phase, index, phases),
        );
  const activePhase = activeIndex >= 0 ? phases[activeIndex] : null;
  const totalCount = phases.length;

  const percent =
    activePhase?.progressPercent ??
    (totalCount > 0 && completedCount > 0
      ? Math.round((completedCount / totalCount) * 100)
      : null);

  return {
    activePhaseLabel: activePhase?.label ?? "Submitting mesh build…",
    completedCount,
    detail:
      asNonEmptyString(activePhase?.progressLabel) ??
      asNonEmptyString(activePhase?.detail) ??
      null,
    percent,
    totalCount,
  };
}

export function buildTechnicalDetails(input: {
  commandId: string | null;
  hasBaselinePolicy: boolean;
  manifest: JsonObject | null | undefined;
  meshRevision: number | null | undefined;
  objectId: string | null;
  sceneRevision: number | null | undefined;
}): MeshBuildTechnicalDetail[] {
  const details: MeshBuildTechnicalDetail[] = [];
  if (input.commandId) {
    details.push({ label: "Command", value: input.commandId });
  }
  details.push({
    label: "Target",
    value: input.objectId ? `object:${input.objectId}` : "shared_domain",
  });
  const meshId =
    asNonEmptyString(input.manifest?.mesh_id) ??
    asNonEmptyString(input.manifest?.mesh_name);
  if (meshId) {
    details.push({ label: "Mesh ID", value: meshId });
  }
  if (typeof input.meshRevision === "number") {
    details.push({ label: "Mesh revision", value: `Rev ${input.meshRevision}` });
  }
  if (typeof input.sceneRevision === "number") {
    details.push({ label: "Scene revision", value: `Rev ${input.sceneRevision}` });
  }
  details.push({
    label: "Policy baseline",
    value: input.hasBaselinePolicy
      ? "Captured from last successful build"
      : "No prior build baseline",
  });
  return details;
}
