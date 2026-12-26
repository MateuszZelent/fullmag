"use client";

import { useId, useRef, useState } from "react";
import type { JsonObject, SceneResource } from "@/kernel/api/apiTypes";
import {
  captureAuthoringMutationFence,
  runAuthoringMutationWithHistory,
} from "@/kernel/authoring/authoringHistoryMutation";
import { invalidateAuthoringMutationDependents } from "@/kernel/authoring/authoringMutationInvalidation";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { useKernel } from "@/kernel/KernelContext";
import {
  MESH_SEMANTICS_RESOURCE_KEY,
  MESH_SHARED_DOMAIN_REPORT_RESOURCE_KEY,
  MESH_UNIVERSE_POLICY_RESOURCE_KEY,
  SCENE_RESOURCE_KEY,
  publishCommittedSceneResource,
  resolveObjectMeshPolicyResourceKey,
  useMeshSharedDomainReportResource,
} from "@/kernel/resources/geometryLifecycleResources";
import { Button } from "@/shared/ui/Button";
import { Switch } from "@/shared/ui/Switch";
import {
  automaticAlgorithmSummary,
  automaticMeshTargetsMet,
  automaticRefinementSummary,
  buildAutomaticMeshToggleMergePatch,
  extentFromBounds,
  currentUniverseExtent,
  resolveFreshAutomaticMeshSettings,
  type FreshAutomaticMeshSettings,
  type UniverseExtent,
} from "./automaticMeshPreparationSettings";
import { AirboxSizingDialog } from "./AirboxSizingDialog";
import { asRecord, formatLengthSmart } from "../airbox/airboxSpecShared";

export function ResolvedAutomaticMeshSettings({
  prepared,
}: {
  prepared: FreshAutomaticMeshSettings | null;
}) {
  if (!prepared) return null;
  const extent = extentFromBounds(prepared.automaticMesh.bounds_m);
  if (!extent) return <p role="alert">The preparation report has invalid box dimensions.</p>;
  const lengths = extent.size.map(formatLengthSmart).join(" × ");
  const center = extent.center.map(formatLengthSmart).join(", ");
  const targetsMet = automaticMeshTargetsMet(prepared);
  const airboxSettings = asRecord(prepared.settings.airbox);
  const refinementSummary = automaticRefinementSummary(airboxSettings);
  const algorithmSummary = automaticAlgorithmSummary(prepared.settings);

  return (
    <div className="space-y-1" data-slot="automatic-mesh-resolved-settings">
      <p>
        Box {lengths}. Center [{center}]. {targetsMet
          ? "Preparation targets met."
          : "Tolerance missed. Review the preparation report."}
      </p>
      {algorithmSummary && <p>{algorithmSummary}.</p>}
      {refinementSummary && <p>{refinementSummary}.</p>}
    </div>
  );
}

export function AutomaticMeshPreparationControl({
  scene,
  sessionScopeKey,
  bodyId,
  disabled = false,
  onUseDimensions,
}: {
  scene: SceneResource | null | undefined;
  sessionScopeKey: string | undefined;
  bodyId?: string;
  disabled?: boolean;
  onUseDimensions?: (extent: UniverseExtent) => boolean;
}) {
  const kernel = useKernel();
  const id = useId();
  const mutationCounterRef = useRef(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const intent = asRecord(scene?.study?.automatic_mesh);
  const airbox = asRecord(intent?.airbox);
  const rawIds = intent?.body_object_ids;
  const bodyIds = Array.isArray(rawIds)
    ? rawIds.filter((value): value is string => typeof value === "string")
    : [];
  const checked = bodyId ? bodyIds.includes(bodyId) : airbox !== null;
  // The Airbox dialog also previews the previous bounds in manual mode.
  // Manual bodies only need the scene to opt into automatic sizing.
  const report = useMeshSharedDomainReportResource({ enabled: !bodyId || checked });
  const revision = scene?.scene_revision ?? scene?.revision ?? null;
  const prepared = resolveFreshAutomaticMeshSettings(report.data, revision);
  const previous = asRecord(asRecord(report.data?.report)?.automatic_mesh);
  const locked = busy || disabled || revision === null || !sessionScopeKey;
  const hasMultipleAutomaticScopes = (airbox !== null ? 1 : 0) + bodyIds.length > 1;

  async function update(
    enabled: boolean,
    approvedExtent?: UniverseExtent,
    options?: { allToManual?: boolean },
  ): Promise<boolean> {
    const allToManual = options?.allToManual === true && !enabled;
    if (!scene || !sessionScopeKey || typeof revision !== "number" || busy || disabled) return false;
    if (!allToManual && enabled === checked && !approvedExtent) return false;
    setBusy(true);
    setError(null);
    const context = captureAuthoringMutationFence(createCommandContext("inspector", kernel, {
      resourceData: { [SCENE_RESOURCE_KEY]: scene },
      sessionScopeKey,
      sourceDetail: "fem-automatic-mesh",
    }));
    try {
      const patch = buildAutomaticMeshToggleMergePatch({
        allToManual,
        approvedExtent,
        bodyId,
        enabled,
        scene,
        prepared,
      });
      const response = await runAuthoringMutationWithHistory(
        context,
        enabled ? "Apply automatic FEM mesh preparation" : "Use manual FEM mesh settings",
        () => kernel.api.model.commitTransaction({
          kind: "merge_patch",
          base_revision: revision,
          merge_patch: patch as JsonObject,
        }, { sessionScopeKey }),
        undefined,
        { expectedSceneRevision: revision },
      );
      if (!context.isCurrentSessionScope?.()) return false;
      if (response.committed_scene) {
        publishCommittedSceneResource(
          kernel.resources, response.committed_scene, response.scene_revision,
          undefined, true, sessionScopeKey, kernel.api.resourceCacheScope,
        );
      }
      invalidateAuthoringMutationDependents(kernel.resources, "interaction", response.scene_revision);
      mutationCounterRef.current += 1;
      const token = `automatic-mesh:${response.scene_revision}:${mutationCounterRef.current}`;
      kernel.resources.invalidate(SCENE_RESOURCE_KEY, token);
      kernel.resources.invalidate(MESH_UNIVERSE_POLICY_RESOURCE_KEY, token);
      kernel.resources.invalidate(MESH_SHARED_DOMAIN_REPORT_RESOURCE_KEY, `scene:${response.scene_revision}`);
      kernel.resources.invalidate(MESH_SEMANTICS_RESOURCE_KEY, token);
      const invalidatedBodyIds = allToManual ? bodyIds : bodyId ? [bodyId] : [];
      for (const targetBodyId of invalidatedBodyIds) {
        kernel.resources.invalidate(
          resolveObjectMeshPolicyResourceKey(targetBodyId),
          token,
        );
      }
      return true;
    } catch (failure) {
      if (context.isCurrentSessionScope?.()) {
        setError(failure instanceof Error ? failure.message : String(failure));
        mutationCounterRef.current += 1;
        kernel.resources.invalidate(
          SCENE_RESOURCE_KEY,
          `automatic-mesh:error:${revision}:${mutationCounterRef.current}`,
        );
      }
      return false;
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="space-y-2">
      {bodyId ? (
        <div className="flex flex-wrap items-center justify-between gap-2">
          <label htmlFor={id}>Automatic body sizing</label>
          <div className="flex items-center gap-2">
            {checked && prepared && (
              <>
                <Button type="button" variant="ghost" size="sm" disabled={locked} onClick={() => void update(false)}>
                  Edit manually
                </Button>
                {hasMultipleAutomaticScopes && (
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    disabled={locked}
                    onClick={() => void update(false, undefined, { allToManual: true })}
                  >
                    Edit all manually
                  </Button>
                )}
              </>
            )}
            <Switch
              checked={checked}
              disabled={locked}
              id={id}
              onCheckedChange={(enabled) => void update(enabled)}
            />
          </div>
        </div>
      ) : (
        <>
          <div className="flex flex-wrap items-center gap-2">
            <AirboxSizingDialog
              key={JSON.stringify([sessionScopeKey, revision])}
              mode="mesh"
              sessionScopeKey={sessionScopeKey}
              revision={revision}
              current={currentUniverseExtent(scene, prepared)}
              previous={extentFromBounds(previous?.bounds_m)}
              disabled={disabled}
              saving={busy}
              error={error}
              onApply={extent => update(true, extent)}
              onUseDimensions={checked ? undefined : onUseDimensions}
            />
            {checked && (
              <>
                <Button type="button" variant="ghost" size="sm" disabled={locked} onClick={() => void update(false)}>
                  Edit manually
                </Button>
                {prepared && hasMultipleAutomaticScopes && (
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    disabled={locked}
                    onClick={() => void update(false, undefined, { allToManual: true })}
                  >
                    Edit all manually
                  </Button>
                )}
              </>
            )}
          </div>
          {checked && <ResolvedAutomaticMeshSettings prepared={prepared} />}
        </>
      )}
      {error && <p role="alert">{error}</p>}
    </div>
  );
}
