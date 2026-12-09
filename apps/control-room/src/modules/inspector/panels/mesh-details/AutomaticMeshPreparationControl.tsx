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
  SCENE_RESOURCE_KEY,
  publishCommittedSceneResource,
  useMeshSharedDomainReportResource,
} from "@/kernel/resources/geometryLifecycleResources";
import { Switch } from "@/shared/ui/Switch";
import { asRecord, formatLengthSmart } from "../airbox/airboxSpecShared";

export function AutomaticMeshPreparationControl({
  scene,
  sessionScopeKey,
  bodyId,
}: {
  scene: SceneResource | null | undefined;
  sessionScopeKey: string | undefined;
  bodyId?: string;
}) {
  const kernel = useKernel();
  const id = useId();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const intent = asRecord(scene?.study?.automatic_mesh);
  const airbox = asRecord(intent?.airbox);
  const rawIds = intent?.body_object_ids;
  const bodyIds = Array.isArray(rawIds)
    ? rawIds.filter((value): value is string => typeof value === "string")
    : [];
  const checked = bodyId ? bodyIds.includes(bodyId) : airbox !== null;
  const label = bodyId ? "Automatic body sizing" : "Automatic airbox sizing";
  const revision = scene?.scene_revision ?? scene?.revision;
  const preparation = useMeshSharedDomainReportResource({
    enabled: checked && !bodyId,
  });
  const result = asRecord(asRecord(preparation.data?.report)?.automatic_mesh);
  const bounds = result?.bounds_m;
  const lengths = Array.isArray(bounds) && bounds.length === 2 &&
    Array.isArray(bounds[0]) && Array.isArray(bounds[1]) &&
    [...bounds[0], ...bounds[1]].every((value) => typeof value === "number")
    ? bounds[1].map((high, axis) => formatLengthSmart(high - bounds[0][axis])).join(" × ")
    : null;

  async function update(enabled: boolean) {
    if (!scene || !sessionScopeKey || typeof revision !== "number" || busy) return;
    if (enabled === checked) return;
    setBusy(true);
    setError(null);
    let nextBodies = bodyIds;
    if (bodyId) {
      nextBodies = enabled ? [...bodyIds, bodyId] : bodyIds.filter((value) => value !== bodyId);
    }
    const nextAirbox = bodyId ? airbox : enabled ? {} : null;
    const patch: JsonObject = {
      automatic_mesh: nextAirbox === null && nextBodies.length === 0
        ? null
        : { airbox: nextAirbox as JsonObject | null, body_object_ids: nextBodies.sort() },
    };
    const context = captureAuthoringMutationFence(createCommandContext("inspector", kernel, {
      resourceData: { [SCENE_RESOURCE_KEY]: scene },
      sessionScopeKey,
      sourceDetail: "fem-automatic-mesh",
    }));
    try {
      const response = await runAuthoringMutationWithHistory(
        context,
        label,
        () => kernel.api.model.commitTransaction({
          kind: "merge_patch",
          base_revision: revision,
          merge_patch: { study: patch },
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
          disabled={busy || typeof revision !== "number" || !sessionScopeKey}
          id={id}
          onCheckedChange={(enabled) => void update(enabled)}
        />
      </div>
      {checked && <p>Applied during FEM preparation before Solve.</p>}
      {checked && !bodyId && result && lengths && (
        <p>Last prepared box {lengths}. {result.status === "measured" ? "Targets met." : "Some targets were missed."}</p>
      )}
      {error && <p role="alert">{error}</p>}
    </div>
  );
}
