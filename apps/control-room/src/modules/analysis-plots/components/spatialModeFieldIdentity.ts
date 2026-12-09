import type { ActiveResultFieldRef } from "@/kernel/analysis";
import { parseCanonicalFieldVectorResourceKey } from "@/kernel/api/fieldQueryIdentity";

export interface SpatialModeFieldRequestIdentity {
  readonly quantityId: string | null;
  readonly stageId?: string;
  readonly snapshotId?: string;
  readonly component?: string;
  readonly scopeKind: string;
  readonly scopeId?: string;
  readonly phaseRad?: number;
  readonly view?: string;
  readonly isComplex: boolean;
}

export function spatialModeFieldFetchKey(
  ref: ActiveResultFieldRef,
  request: SpatialModeFieldRequestIdentity,
): string {
  return JSON.stringify([
    ref.id, ref.runId, ref.generationId, ref.projectId, ref.folderPath,
    ref.fieldId, ref.fieldQuantityId, ref.fieldRevision, ref.fieldResourceKey,
    request,
  ]);
}

function isAnalysisField(value: string | null | undefined): boolean {
  return Boolean(
    value &&
      (value.startsWith("analysis:eigen:") ||
        value.startsWith("analysis:frequency-response:")),
  );
}

/** Resolve a spatial mode ref using its canonical field query before legacy row fields. */
export function resolveSpatialModeFieldRequestIdentity(
  ref: ActiveResultFieldRef,
): SpatialModeFieldRequestIdentity {
  const canonical = ref.fieldResourceKey
    ? parseCanonicalFieldVectorResourceKey(ref.fieldResourceKey)
    : null;
  const quantityId =
    canonical?.quantityId ??
    (isAnalysisField(ref.fieldId)
      ? ref.fieldId!
      : ref.fieldQuantityId ?? ref.quantityId ?? ref.fieldId ?? null);
  const isComplex =
    ref.sourceKind === "eigen-mode" ||
    isAnalysisField(quantityId) ||
    isAnalysisField(ref.fieldId);
  const stageId = canonical?.stageId ?? ref.stageId;
  const snapshotId = canonical?.snapshotId ?? ref.snapshotId;
  return {
    quantityId,
    ...(stageId ? { stageId } : {}),
    ...(snapshotId ? { snapshotId } : {}),
    ...(canonical?.component
      ? { component: canonical.component }
      : ref.component
        ? { component: ref.component }
        : isComplex
          ? { component: "full" }
          : {}),
    scopeKind: canonical?.scopeKind ?? "full",
    ...(canonical?.scopeId ? { scopeId: canonical.scopeId } : {}),
    ...(!isComplex && canonical?.phaseRad != null ? { phaseRad: canonical.phaseRad } : {}),
    ...(isComplex ? { view: "complex" } : canonical?.view ? { view: canonical.view } : {}),
    isComplex,
  };
}
