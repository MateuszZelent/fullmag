"use client";

import type { SceneResource } from "@/kernel/api/apiTypes";
import { asTuple3 } from "../../panels/airbox/airboxSpecShared";
import { AirboxSizingDialog } from "../../panels/mesh-details/AirboxSizingDialog";
import { currentUniverseExtent, type UniverseExtent } from "../../panels/mesh-details/automaticMeshPreparationSettings";
import { AutomaticMeshPreparationControl } from "../../panels/mesh-details/AutomaticMeshPreparationControl";
import type { InspectorRowContext } from "../../template/types";
import { studyBoundaryEquals, universeExtentEquals, type AirboxRootDraft } from "./universeShared";

interface ExtentProps {
  automatic: boolean;
  context: Pick<InspectorRowContext<AirboxRootDraft>, "baseline" | "draft" | "patchDraft">;
  scene: SceneResource | null | undefined;
  sessionScopeKey: string | undefined;
}

export function AirboxExtentControl({ automatic, context, scene, sessionScopeKey }: ExtentProps) {
  const { baseline, draft, patchDraft } = context;
  const pendingEdits = !universeExtentEquals(draft, baseline) || !studyBoundaryEquals(draft, baseline);
  const revision = scene?.scene_revision ?? scene?.revision ?? null;

  function copyDimensions(extent: UniverseExtent) {
    const manualSizeM = asTuple3(extent.size);
    const manualCenterM = asTuple3(extent.center);
    if (pendingEdits || automatic || !manualSizeM || !manualCenterM) return false;
    patchDraft({ extentMode: "manual", manualSizeM, hasManualCenter: true, manualCenterM });
    return true;
  }

  return (
    <div className="space-y-2">
      <AutomaticMeshPreparationControl
        disabled={pendingEdits}
        scene={scene}
        sessionScopeKey={sessionScopeKey}
        onUseDimensions={copyDimensions}
      />
      {!automatic && (
        <AirboxSizingDialog
          key={JSON.stringify([sessionScopeKey, revision])}
          mode="size"
          sessionScopeKey={sessionScopeKey}
          revision={revision}
          current={currentUniverseExtent(scene, null)}
          disabled={pendingEdits}
          onApply={copyDimensions}
        />
      )}
      <div role="status" aria-atomic="true" className={pendingEdits ? undefined : "sr-only"}>
        {pendingEdits && "Apply or revert your changes before estimating again."}
      </div>
    </div>
  );
}
