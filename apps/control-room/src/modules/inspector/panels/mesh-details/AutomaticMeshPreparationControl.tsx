"use client";

import { useId, useState } from "react";
import type { JsonObject, SceneResource } from "@/kernel/api/apiTypes";
import {
  captureAuthoringMutationFence,
  runAuthoringMutationWithHistory,
} from "@/kernel/authoring/authoringHistoryMutation";
import { invalidateAuthoringMutationDependents } from "@/kernel/authoring/authoringMutationInvalidation";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { useKernel } from "@/kernel/KernelContext";
import {
  MESH_SHARED_DOMAIN_REPORT_RESOURCE_KEY,
  MESH_UNIVERSE_POLICY_RESOURCE_KEY,
  SCENE_RESOURCE_KEY,
  publishCommittedSceneResource,
} from "@/kernel/resources/geometryLifecycleResources";
import { Switch } from "@/shared/ui/Switch";
import {
  automaticAlgorithmSummary,
  automaticMeshTargetsMet,
  automaticRefinementSummary,
  buildAutomaticMeshToggleMergePatch,
  extentFromBounds,
  type FreshAutomaticMeshSettings,
} from "./automaticMeshPreparationSettings";
import { useFreshAutomaticMeshSettings } from "./useFreshAutomaticMeshSettings";
import { asRecord, formatLengthSmart } from "../airbox/airboxSpecShared";

export function ResolvedAutomaticMeshSettings({
  prepared,
}: {
  prepared: FreshAutomaticMeshSettings | null;
}) {
  if (!prepared) return <p role="status">Values will appear after FEM preparation.</p>;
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
}: {
  scene: SceneResource | null | undefined;
  sessionScopeKey: string | undefined;
  bodyId?: string;
  disabled?: boolean;
}) {
  const kernel = useKernel();
  const id = useId();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const prepared = useFreshAutomaticMeshSettings(scene);
  const intent = asRecord(scene?.study?.automatic_mesh);
  const airbox = asRecord(intent?.airbox);
  const rawIds = intent?.body_object_ids;
  const bodyIds = Array.isArray(rawIds)
    ? rawIds.filter((value): value is string => typeof value === "string")
    : [];
  const checked = bodyId ? bodyIds.includes(bodyId) : airbox !== null;
  const label = bodyId ? "Automatic body sizing" : "Automatic airbox sizing";
  const revision = scene?.scene_revision ?? scene?.revision;

  async function update(enabled: boolean) {
    if (!scene || !sessionScopeKey || typeof revision !== "number" || busy || disabled) return;
    if (enabled === checked) return;
    setBusy(true);
    setError(null);
    const context = captureAuthoringMutationFence(createCommandContext("inspector", kernel, {
      resourceData: { [SCENE_RESOURCE_KEY]: scene },
      sessionScopeKey,
      sourceDetail: "fem-automatic-mesh",
    }));
    try {
      const patch = buildAutomaticMeshToggleMergePatch({
        bodyId,
        enabled,
        scene,
        prepared,
      });
      const response = await runAuthoringMutationWithHistory(
        context,
        enabled ? "Enable automatic FEM mesh preparation" : "Use prepared FEM mesh settings manually",
        () => kernel.api.model.commitTransaction({
          kind: "merge_patch",
          base_revision: revision,
          merge_patch: patch as JsonObject,
        }, { sessionScopeKey }),
        undefined,
        { expectedSceneRevision: revision },
      );
      if (!context.isCurrentSessionScope?.()) return;
      if (response.committed_scene) {
        publishCommittedSceneResource(
          kernel.resources, response.committed_scene, response.scene_revision,
          undefined, true, sessionScopeKey, kernel.api.resourceCacheScope,
        );
      }
      invalidateAuthoringMutationDependents(kernel.resources, "interaction", response.scene_revision);
      kernel.resources.invalidate(SCENE_RESOURCE_KEY, `automatic-mesh:${response.scene_revision}`);
      kernel.resources.invalidate(MESH_UNIVERSE_POLICY_RESOURCE_KEY, `automatic-mesh:${response.scene_revision}`);
      kernel.resources.invalidate(MESH_SHARED_DOMAIN_REPORT_RESOURCE_KEY, `scene:${response.scene_revision}`);
    } catch (failure) {
      if (context.isCurrentSessionScope?.()) {
        setError(failure instanceof Error ? failure.message : String(failure));
        kernel.resources.invalidate(SCENE_RESOURCE_KEY, `automatic-mesh:${revision}`);
      }
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="space-y-2">
      <div className="flex items-center justify-between gap-2">
        <label htmlFor={id}>{label}</label>
        <Switch
          checked={checked}
          disabled={busy || disabled || typeof revision !== "number" || !sessionScopeKey}
          id={id}
          onCheckedChange={(enabled) => void update(enabled)}
        />
      </div>
      {!checked && !bodyId && (
        <p>FEM can select the box, grading and local refinements. Only padding and minimum size stay fixed.</p>
      )}
      {checked && !bodyId && automaticMeshTargetsMet(prepared) && (
        <p>Turn off to edit the prepared values.</p>
      )}
      {checked && !bodyId && <ResolvedAutomaticMeshSettings prepared={prepared} />}
      {error && <p role="alert">{error}</p>}
    </div>
  );
}
