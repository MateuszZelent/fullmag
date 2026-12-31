import {
  MODEL_GEOMETRY_DIAGNOSTICS_PATH,
  MODEL_GEOMETRY_VALIDATION_PATH,
  MODEL_READINESS_PATH,
} from "@/kernel/api/apiPaths";
import type {
  AuthoringTransactionRequest,
  DomainMetaResource,
  JsonObject,
  MeshSharedDomainConfigResource,
  MeshUniverseConfigResource,
  SceneResource,
} from "@/kernel/api/apiTypes";
import { runAuthoringMutationWithHistory } from "@/kernel/authoring/authoringHistoryMutation";
import { invalidateAuthoringMutationDependents } from "@/kernel/authoring/authoringMutationInvalidation";
import { useKernel } from "@/kernel/KernelContext";
import * as geometryLifecycleResources from "@/kernel/resources/geometryLifecycleResources";
import * as meshPolicyResourceCache from "@/kernel/resources/meshPolicyResourceCache";

import {
  buildAirboxMeshPolicyReplaceRequest,
  draftFromEffectiveUniverseMeshPolicyResource,
  draftFromUniverseMeshPolicyResource,
  rebaseAirboxMeshPolicyDraft,
} from "../../panels/airbox/airboxMeshPolicyDraft";
import {
  buildSharedDomainPolicyConfig,
  draftFromEffectiveSharedDomainResource,
  draftFromSharedDomainResource,
  type SharedDomainPolicyDraft,
} from "../../panels/mesh-details/sharedDomainMeshPolicyDraft";
import {
  asNumber,
  asRecord,
  asString,
  buildSafeMutationContext,
  estimateSceneFdmGridShape,
  SESSION_STATUS_KEY,
  snapSevenSmooth,
} from "./meshShared";

function positiveIntegerTuple(value: unknown): [number, number, number] | null {
  if (!Array.isArray(value) || value.length < 3) return null;
  const x = asNumber(value[0]);
  const y = asNumber(value[1]);
  const z = asNumber(value[2]);
  const tuple = [x, y, z] as const;
  if (tuple.some((component) => component === null || component <= 0 || !Number.isInteger(component))) {
    return null;
  }
  return [x!, y!, z!];
}

function hasFdmObjectGrid(fdm: Record<string, unknown> | null): boolean {
  return [fdm?.per_object_grid, fdm?.per_magnet].some((value) => {
    const grids = asRecord(value);
    return grids !== null && Object.keys(grids).length > 0;
  });
}

export function inactiveFdmSizingDraftPatch(
  nextMode: MeshRootDraft["sizingMode"],
  baseline: MeshRootDraft,
): Partial<MeshRootDraft> {
  return nextMode === "cell_size"
    ? {
        fftSmoothSnap: baseline.fftSmoothSnap,
        gridCountX: baseline.gridCountX,
        gridCountY: baseline.gridCountY,
        gridCountZ: baseline.gridCountZ,
      }
    : { cellSizeM: baseline.cellSizeM };
}

const MIN_NARROW_REGION_RESOLUTION = 0.1;
const MAX_NARROW_REGION_RESOLUTION = 2.0;
const DEFAULT_NARROW_REGION_RESOLUTION = 0.5;

function clampNarrowRegionResolution(value: number): number {
  if (!Number.isFinite(value)) return DEFAULT_NARROW_REGION_RESOLUTION;
  return Math.min(
    MAX_NARROW_REGION_RESOLUTION,
    Math.max(MIN_NARROW_REGION_RESOLUTION, value),
  );
}

export interface MeshRootDraft {
  lane: "fdm" | "fem";
  zStackMode: "single_3d" | "multilayer";
  sizingMode: "cell_size" | "cell_count";
  cellSizeM: readonly [number, number, number];
  gridCountX: number;
  gridCountY: number;
  gridCountZ: number;
  fftSmoothSnap: boolean;
  hmaxM: number;
  hminM: number;
  growthRate: number;
  curvatureFactor: number;
  narrowRegionResolution: number;
  enableNarrowRegionRefinement: boolean;
  elementsAcrossThickness: number;
  optimizeMethod: string;
  optimizeQuality: boolean;
  order: "1" | "2";
}

export function buildMeshRootBaseline(input: {
  domainGrid: DomainMetaResource["grid"] | null | undefined;
  femActive: boolean;
  multilayerAvailable: boolean;
  sceneData: SceneResource | null | undefined;
  sharedPolicyData: MeshSharedDomainConfigResource | null | undefined;
  universePolicyData: MeshUniverseConfigResource | null | undefined;
}): MeshRootDraft {
  const {
    domainGrid: grid,
    femActive,
    multilayerAvailable,
    sceneData,
    sharedPolicyData,
    universePolicyData,
  } = input;

  const studyRec = asRecord(asRecord(sceneData)?.study);
  const fdmRec = asRecord(studyRec?.fdm);
  const demagRec = asRecord(fdmRec?.demag);
  const authoredCell = Array.isArray(fdmRec?.default_cell)
    ? (fdmRec.default_cell as unknown[]).map(asNumber)
    : [];
  const spacing = grid?.spacing ?? [4e-9, 4e-9, 2e-9];
  const shape = grid?.shape ?? [128, 64, 1];
  const authoredGridShape = positiveIntegerTuple(fdmRec?.grid_shape);
  const hasAuthoredCell = authoredCell.length >= 3 &&
    authoredCell.slice(0, 3).every((component) => component !== null && component > 0);
  const hasObjectGrid = hasFdmObjectGrid(fdmRec);
  // Legacy UI count requests were stored in demag.common_cells only when no
  // canonical spacing or per-magnet spacing existed. Preserve real FFT counts.
  const legacyCommonCells = !hasAuthoredCell && !hasObjectGrid
    ? positiveIntegerTuple(
        Array.isArray(demagRec?.common_cells)
          ? demagRec.common_cells
          : Array.isArray(demagRec?.common_cells_xy)
            ? [...demagRec.common_cells_xy.slice(0, 2), 1]
            : null,
      )
    : null;
  const commonCells = authoredGridShape ?? legacyCommonCells ?? [];

  const sharedCfg =
    asRecord(sharedPolicyData?.config) ??
    asRecord(asRecord(sharedPolicyData)?.effective_config);
  const universeCfg =
    asRecord(universePolicyData?.config) ??
    asRecord(universePolicyData?.effective_config);
  const sharedNarrowRegions = asNumber(sharedCfg?.narrow_regions);
  const sharedNarrowResolution = asNumber(sharedCfg?.narrow_region_resolution);

  const optRaw = sharedCfg?.optimize;
  const optimizeMethod =
    typeof optRaw === "string" && optRaw.trim().length > 0
      ? optRaw.trim()
      : "Netgen";
  const optimizeQuality =
    typeof optRaw === "string"
      ? optRaw.trim().length > 0
      : sharedCfg?.optimize_quality !== false;

  const demagMode = asString(demagRec?.mode);
  const demagStrategy = asString(demagRec?.strategy);
  const isMultilayer =
    demagMode === "two_d_stack" ||
    demagStrategy === "multilayer_convolution" ||
    multilayerAvailable;

  return {
    cellSizeM: [
      authoredCell[0] && authoredCell[0] > 0
        ? authoredCell[0]
        : spacing[0] && spacing[0] > 0
          ? spacing[0]
          : 4e-9,
      authoredCell[1] && authoredCell[1] > 0
        ? authoredCell[1]
        : spacing[1] && spacing[1] > 0
          ? spacing[1]
          : 4e-9,
      authoredCell[2] && authoredCell[2] > 0
        ? authoredCell[2]
        : spacing[2] && spacing[2] > 0
          ? spacing[2]
          : 2e-9,
    ],
    curvatureFactor:
      asNumber(sharedCfg?.curvature_factor) ??
      asNumber(universeCfg?.airbox_curvature_factor) ??
      0.35,
    elementsAcrossThickness:
      sharedNarrowRegions !== null && sharedNarrowRegions > 0
        ? Math.max(1, Math.round(sharedNarrowRegions))
        : 2,
    enableNarrowRegionRefinement:
      (sharedNarrowRegions ?? 0) > 0 || (sharedNarrowResolution ?? 0) > 0,
    fftSmoothSnap: typeof demagRec?.explain === "boolean" ? demagRec.explain : true,
    gridCountX:
      commonCells[0] && commonCells[0] > 0
        ? commonCells[0]
        : shape[0] && shape[0] > 0
          ? shape[0]
          : 128,
    gridCountY:
      commonCells[1] && commonCells[1] > 0
        ? commonCells[1]
        : shape[1] && shape[1] > 0
          ? shape[1]
          : 64,
    gridCountZ:
      commonCells[2] && commonCells[2] > 0
        ? commonCells[2]
        : shape[2] && shape[2] > 0
          ? shape[2]
          : 1,
    growthRate:
      asNumber(sharedCfg?.growth_rate) ??
      asNumber(sharedCfg?.maximum_element_growth_rate) ??
      asNumber(universeCfg?.airbox_growth_rate) ??
      1.3,
    hmaxM:
      asNumber(sharedCfg?.hmax) ??
      asNumber(sharedCfg?.maximum_element_size) ??
      asNumber(universeCfg?.airbox_hmax) ??
      5e-9,
    hminM:
      asNumber(sharedCfg?.hmin) ??
      asNumber(sharedCfg?.minimum_element_size) ??
      asNumber(universeCfg?.airbox_hmin) ??
      2e-9,
    lane: femActive ? "fem" : "fdm",
    narrowRegionResolution: clampNarrowRegionResolution(
      sharedNarrowResolution ??
        asNumber(universeCfg?.airbox_narrow_region_resolution) ??
        DEFAULT_NARROW_REGION_RESOLUTION,
    ),
    optimizeMethod,
    optimizeQuality,
    order: asNumber(sharedCfg?.order) === 2 ? "2" : "1",
    sizingMode:
      authoredGridShape || (legacyCommonCells && !authoredCell[0])
        ? "cell_count"
        : "cell_size",
    zStackMode: isMultilayer ? "multilayer" : "single_3d",
  };
}

export function hasAuthoredSceneFdmSizing(sceneData: unknown): boolean {
  const studyRec = asRecord(asRecord(sceneData)?.study);
  const fdmRec = asRecord(studyRec?.fdm);
  const demagRec = asRecord(fdmRec?.demag);
  const hasCell =
    Array.isArray(fdmRec?.default_cell) &&
    fdmRec.default_cell.length >= 3 &&
    fdmRec.default_cell.every((v) => (asNumber(v) ?? 0) > 0);
  const hasObjectGrid = hasFdmObjectGrid(fdmRec);
  const hasLegacyCount = !hasCell && !hasObjectGrid && (
    positiveIntegerTuple(demagRec?.common_cells) !== null ||
    (Array.isArray(demagRec?.common_cells_xy) &&
      positiveIntegerTuple([...demagRec.common_cells_xy.slice(0, 2), 1]) !== null)
  );
  const hasCount = positiveIntegerTuple(fdmRec?.grid_shape) !== null || hasLegacyCount;
  return hasCell || hasObjectGrid || hasCount;
}

export function resolveEffectiveFdmGridShape(
  sceneData: unknown,
  draft: MeshRootDraft,
): [number, number, number] {
  if (draft.sizingMode === "cell_count") {
    return [
      draft.fftSmoothSnap
        ? snapSevenSmooth(draft.gridCountX)
        : Math.max(1, Math.round(draft.gridCountX)),
      draft.fftSmoothSnap
        ? snapSevenSmooth(draft.gridCountY)
        : Math.max(1, Math.round(draft.gridCountY)),
      Math.max(1, Math.round(draft.gridCountZ)),
    ];
  }
  return (
    estimateSceneFdmGridShape(sceneData, draft.cellSizeM, draft.fftSmoothSnap) ?? [
      draft.gridCountX,
      draft.gridCountY,
      draft.gridCountZ,
    ]
  );
}

export function isMeshRootFdmDraftModified(
  draft: MeshRootDraft,
  base: MeshRootDraft,
): boolean {
  const sizingModified =
    draft.sizingMode === "cell_count"
      ? draft.fftSmoothSnap !== base.fftSmoothSnap ||
        draft.gridCountX !== base.gridCountX ||
        draft.gridCountY !== base.gridCountY ||
        draft.gridCountZ !== base.gridCountZ
      : draft.cellSizeM[0] !== base.cellSizeM[0] ||
        draft.cellSizeM[1] !== base.cellSizeM[1] ||
        draft.cellSizeM[2] !== base.cellSizeM[2];
  return draft.sizingMode !== base.sizingMode || draft.zStackMode !== base.zStackMode || sizingModified;
}

export async function persistMeshRootFdmPolicy(input: {
  draft: MeshRootDraft;
  kernel: ReturnType<typeof useKernel>;
  sceneData: SceneResource | null | undefined;
  sessionScopeKey: string | undefined;
  universePolicyData?: MeshUniverseConfigResource | null | undefined;
}): Promise<SceneResource | null> {
  const { draft, kernel, sceneData, sessionScopeKey } = input;
  const reqOptions = sessionScopeKey ? { sessionScopeKey } : undefined;
  const nx = draft.fftSmoothSnap
    ? snapSevenSmooth(draft.gridCountX)
    : Math.max(1, Math.round(draft.gridCountX));
  const ny = draft.fftSmoothSnap
    ? snapSevenSmooth(draft.gridCountY)
    : Math.max(1, Math.round(draft.gridCountY));
  const nz = Math.max(1, Math.round(draft.gridCountZ));

  const studyRec = asRecord(asRecord(sceneData)?.study);
  const existingFdm = asRecord(studyRec?.fdm) ?? {};
  const existingDemag = asRecord(existingFdm.demag) ?? {};
  const hasExistingDefaultCell = Array.isArray(existingFdm.default_cell) &&
    existingFdm.default_cell.length >= 3 &&
    existingFdm.default_cell.every((value) => (asNumber(value) ?? 0) > 0);
  const hasExistingObjectGrid = hasFdmObjectGrid(existingFdm);
  const hasLegacyUiCellCount =
    existingFdm.grid_shape == null && !hasExistingDefaultCell && !hasExistingObjectGrid &&
    (positiveIntegerTuple(existingDemag.common_cells) !== null ||
      (Array.isArray(existingDemag.common_cells_xy) &&
        positiveIntegerTuple([...existingDemag.common_cells_xy.slice(0, 2), 1]) !== null));
  const demagStrategy =
    draft.zStackMode === "multilayer" ? "multilayer_convolution" : "single_grid";
  const demagMode = draft.zStackMode === "multilayer" ? "two_d_stack" : "three_d";

  const fdmPatch: JsonObject = {
    ...(existingFdm as JsonObject),
    default_cell: draft.sizingMode === "cell_size" ? [...draft.cellSizeM] : null,
    grid_shape: draft.sizingMode === "cell_count" ? [nx, ny, nz] : null,
    demag: {
      ...(existingDemag as JsonObject),
      ...(hasLegacyUiCellCount
        ? { common_cells: null, common_cells_xy: null }
        : {}),
      explain: draft.fftSmoothSnap,
      mode: demagMode,
      strategy: demagStrategy,
    },
  };

  const baseRevision =
    asNumber(asRecord(sceneData)?.revision) ??
    asNumber(asRecord(sceneData)?.scene_revision) ??
    0;
  const mutationCtx = buildSafeMutationContext(
    kernel,
    sessionScopeKey,
    "mesh.root.fdm",
  );
  const committed = await runAuthoringMutationWithHistory(
    mutationCtx,
    "Update FDM discretization policy",
    async (prep) => {
      const tx: AuthoringTransactionRequest = {
        base_revision: prep.baseRevision ?? baseRevision,
        kind: "merge_patch",
        merge_patch: {
          study: {
            fdm: fdmPatch,
          },
        },
      };
      return kernel.api.model.commitTransaction(tx, reqOptions);
    },
  );
  const committedScene = asRecord(committed)?.committed_scene as
    | SceneResource
    | undefined;
  if (
    committedScene &&
    geometryLifecycleResources.publishCommittedSceneResource
  ) {
    const committedRev =
      asNumber(asRecord(committedScene)?.revision) ?? `w5:${Date.now()}`;
    geometryLifecycleResources.publishCommittedSceneResource(
      kernel.resources,
      committedScene,
      committedRev,
      undefined,
      true,
      sessionScopeKey ?? null,
      kernel.api.resourceCacheScope,
    );
  }
  invalidateAuthoringMutationDependents(
    kernel.resources,
    "geometry",
    `w5:${Date.now()}`,
  );
  kernel.resources.invalidate(
    geometryLifecycleResources.SCENE_RESOURCE_KEY,
    `w5:${Date.now()}`,
  );
  kernel.resources.invalidate(SESSION_STATUS_KEY, `w5:${Date.now()}`);
  return committedScene ?? null;
}

export async function applyMeshRootFemPolicy(input: {
  draft: MeshRootDraft;
  kernel: ReturnType<typeof useKernel>;
  sessionScopeKey: string | undefined;
  sharedPolicyData: MeshSharedDomainConfigResource | null | undefined;
  universePolicyData: MeshUniverseConfigResource | null | undefined;
}): Promise<void> {
  const { draft, kernel, sessionScopeKey, sharedPolicyData, universePolicyData } =
    input;
  const reqOptions = sessionScopeKey ? { sessionScopeKey } : undefined;

  const clampedNarrowResolution = clampNarrowRegionResolution(
    draft.narrowRegionResolution,
  );
  const baseShared = draftFromSharedDomainResource(sharedPolicyData ?? null);
  const nextSharedDraft: SharedDomainPolicyDraft = {
    ...baseShared,
    authoredPresent: true,
    curvatureFactor: String(draft.curvatureFactor),
    growthRate: String(draft.growthRate),
    hMax: String(draft.hmaxM),
    hMin: String(draft.hminM),
    narrowRegionResolution: draft.enableNarrowRegionRefinement
      ? String(clampedNarrowResolution)
      : "",
    optimize: draft.optimizeQuality,
    optimizeMethod: draft.optimizeMethod || "Netgen",
    order: draft.order,
  };
  const builtShared = buildSharedDomainPolicyConfig(nextSharedDraft);
  if (!builtShared.ok) {
    throw new Error(builtShared.error);
  }
  const configPayload: JsonObject = {
    ...builtShared.config,
    narrow_regions: draft.enableNarrowRegionRefinement
      ? Math.max(1, Math.round(draft.elementsAcrossThickness))
      : 0,
  };
  delete configPayload.elements_across_thickness;
  delete configPayload.anisotropy_limit;
  delete configPayload.enable_narrow_region_refinement;
  if (!draft.enableNarrowRegionRefinement) {
    delete configPayload.narrow_region_resolution;
  }

  const nextShared = await kernel.api.meshing.sharedDomain.replacePolicy(
    { config: configPayload },
    reqOptions,
  );
  const nextRev =
    typeof nextShared?.revision === "number"
      ? nextShared.revision
      : `w5:${Date.now()}`;

  if (sessionScopeKey && nextShared && typeof nextShared.revision === "number") {
    meshPolicyResourceCache.publishCommittedMeshPolicyResource?.(
      kernel.resources,
      geometryLifecycleResources.MESH_SHARED_DOMAIN_POLICY_RESOURCE_KEY,
      sessionScopeKey,
      nextShared,
      kernel.api.resourceCacheScope,
    );
  }

  const uniResource: MeshUniverseConfigResource =
    universePolicyData ?? {
      config: null,
      effective_config: null,
      revision: 0,
    };
  if (uniResource.config !== null && uniResource.config !== undefined) {
    const baseUniDraft = draftFromUniverseMeshPolicyResource(uniResource);
    const existingAirboxHmax = asNumber(baseUniDraft.airboxHmax);
    const existingUniNarrow = asNumber(baseUniDraft.narrowRegionResolution);
    const desiredUniNarrow = draft.enableNarrowRegionRefinement
      ? clampedNarrowResolution
      : null;
    const narrowResolutionChanged =
      desiredUniNarrow !== null &&
      (existingUniNarrow === null ||
        Math.abs(desiredUniNarrow - existingUniNarrow) > 1e-12);
    // Backend rejects `airbox_narrow_region_resolution` unless `airbox_hmax`
    // (maximum_element_size) is explicitly configured on the universe policy.
    // Only write universe policy when narrowRegionResolution actually changed,
    // and rebase expected_revision to the freshly committed mesh revision to avoid 409.
    if (
      existingAirboxHmax !== null &&
      existingAirboxHmax > 0 &&
      narrowResolutionChanged
    ) {
      const rebasedUniResource: MeshUniverseConfigResource = {
        ...uniResource,
        revision:
          typeof nextShared?.revision === "number"
            ? nextShared.revision
            : uniResource.revision,
      };
      const uniDraft = rebaseAirboxMeshPolicyDraft(
        {
          ...baseUniDraft,
          narrowRegionResolution: String(desiredUniNarrow),
        },
        rebasedUniResource,
      );
      const builtUni = buildAirboxMeshPolicyReplaceRequest(uniDraft, {
        lane: "fem",
      });
      const builtConfig =
        !("error" in builtUni) && builtUni.request
          ? asRecord(builtUni.request.config)
          : null;
      const requestAirboxHmax = asNumber(builtConfig?.airbox_hmax);
      if (
        !("error" in builtUni) &&
        builtUni.request &&
        requestAirboxHmax !== null &&
        requestAirboxHmax > 0
      ) {
        const nextUni = await kernel.api.meshing.replaceUniversePolicy(
          builtUni.request,
          reqOptions,
        );
        const nextUniRev =
          typeof nextUni?.revision === "number" ? nextUni.revision : nextRev;
        if (sessionScopeKey && nextUni && typeof nextUni.revision === "number") {
          meshPolicyResourceCache.publishCommittedMeshPolicyResource?.(
            kernel.resources,
            geometryLifecycleResources.MESH_UNIVERSE_POLICY_RESOURCE_KEY,
            sessionScopeKey,
            nextUni,
            kernel.api.resourceCacheScope,
          );
        }
        kernel.resources.invalidate(
          geometryLifecycleResources.MESH_UNIVERSE_POLICY_RESOURCE_KEY,
          nextUniRev,
        );
      }
    }
  }

  kernel.resources.invalidate(
    geometryLifecycleResources.MESH_SHARED_DOMAIN_POLICY_RESOURCE_KEY,
    nextRev,
  );
  kernel.resources.invalidate(
    geometryLifecycleResources.MESH_UNIVERSE_POLICY_RESOURCE_KEY,
    nextRev,
  );
  kernel.resources.invalidate(
    geometryLifecycleResources.MESH_SEMANTICS_RESOURCE_KEY,
    nextRev,
  );
  kernel.resources.invalidate(
    MODEL_GEOMETRY_VALIDATION_PATH,
    `mesh-policy:shared-domain:${String(nextRev)}`,
  );
  kernel.resources.invalidate(
    MODEL_GEOMETRY_DIAGNOSTICS_PATH,
    `mesh-policy:shared-domain:${String(nextRev)}`,
  );
  kernel.resources.invalidate(
    MODEL_READINESS_PATH,
    `mesh-policy:shared-domain:${String(nextRev)}`,
  );
  kernel.resources.invalidate(
    geometryLifecycleResources.SCENE_RESOURCE_KEY,
    `mesh-policy:shared-domain:${String(nextRev)}`,
  );
  kernel.resources.invalidate(
    SESSION_STATUS_KEY,
    `mesh-policy:shared-domain:${String(nextRev)}`,
  );
}

export function buildEffectiveFemDefaultsPatch(
  sharedPolicyData: MeshSharedDomainConfigResource | null | undefined,
  universePolicyData: MeshUniverseConfigResource | null | undefined,
  fallbackHmaxM?: number | null,
): Partial<MeshRootDraft> {
  const sharedEffective = asRecord(asRecord(sharedPolicyData)?.effective_config);
  const effShared = draftFromEffectiveSharedDomainResource(
    sharedPolicyData
      ? {
          config: sharedEffective ?? sharedPolicyData.config ?? null,
          effective_config: sharedEffective ?? null,
          revision: sharedPolicyData.revision,
        }
      : null,
  );
  const uniResource: MeshUniverseConfigResource =
    universePolicyData ?? {
      config: null,
      effective_config: null,
      revision: 0,
    };
  const effUni = draftFromEffectiveUniverseMeshPolicyResource({
    ...uniResource,
    config: uniResource.effective_config ?? uniResource.config ?? null,
  });
  const patch: Partial<MeshRootDraft> = {
    optimizeMethod: effShared.optimizeMethod || "Netgen",
    optimizeQuality: effShared.optimize,
    order: effShared.order === "2" ? "2" : "1",
  };
  const fallbackPositiveHmax =
    typeof fallbackHmaxM === "number" &&
    Number.isFinite(fallbackHmaxM) &&
    fallbackHmaxM > 0
      ? fallbackHmaxM
      : null;
  const hmax =
    asNumber(effShared.hMax) ??
    asNumber(effUni.airboxHmax) ??
    fallbackPositiveHmax ??
    5e-9;
  const hmin = asNumber(effShared.hMin) ?? asNumber(effUni.airboxHmin);
  const growth =
    asNumber(effShared.growthRate) ?? asNumber(effUni.airboxGrowthRate);
  const curv =
    asNumber(effShared.curvatureFactor) ?? asNumber(effUni.curvatureFactor);
  const narrow =
    asNumber(effShared.narrowRegionResolution) ??
    asNumber(effUni.narrowRegionResolution);
  patch.hmaxM = hmax > 0 ? hmax : 5e-9;
  if (hmin !== null && hmin > 0) patch.hminM = hmin;
  if (growth !== null && growth > 0) patch.growthRate = growth;
  if (curv !== null && curv > 0) patch.curvatureFactor = curv;
  const effNarrowRegions = asNumber(
    sharedEffective?.narrow_regions ?? asRecord(sharedPolicyData?.config)?.narrow_regions,
  );
  if (narrow !== null && narrow > 0) {
    patch.narrowRegionResolution = clampNarrowRegionResolution(narrow);
    patch.enableNarrowRegionRefinement = true;
  }
  if (effNarrowRegions !== null && effNarrowRegions > 0) {
    patch.elementsAcrossThickness = Math.max(1, Math.round(effNarrowRegions));
    patch.enableNarrowRegionRefinement = true;
  }
  return patch;
}
