"use client";

import { Calculator } from "lucide-react";
import type { SceneResource } from "@/kernel/api/apiTypes";
import { useAirboxEstimate } from "@/kernel/resources/useAirboxEstimate";
import { Button } from "@/shared/ui/Button";
import { asTuple3, formatLengthSmart, formatTupleSmart } from "../../panels/airbox/airboxSpecShared";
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
  const { state, request } = useAirboxEstimate(sessionScopeKey, revision);
  const busy = state?.status === "pending";

  function estimateFeedback() {
    if (pendingEdits) return <p role="status">Apply or revert your changes before estimating again.</p>;
    if (busy) return <p role="status">Estimating the boundary field…</p>;
    if (state?.status === "error") return <p role="alert">{state.message}</p>;
    if (state?.status !== "ready") return null;

    const { result } = state;
    const low = asTuple3(result.bounds_min_m);
    const high = asTuple3(result.bounds_max_m);
    const size = low && high && asTuple3(high.map((value, axis) => value - low[axis]));
    const center = size && low && asTuple3(size.map((value, axis) => low[axis] + value / 2));
    if (!result.converged || !size || !center || size.some((value) => value <= 0)) {
      return <p role="alert">No tested box met the boundary tolerance. Review the model and padding.</p>;
    }
    return (
      <div className="space-y-2">
        <div role="status">
          <p>Size {size.map(formatLengthSmart).join(" × ")}</p>
          <p>Center {formatTupleSmart(center)}</p>
        </div>
        <Button
          type="button"
          size="sm"
          onClick={() => patchDraft({
            extentMode: "manual",
            manualSizeM: size,
            hasManualCenter: true,
            manualCenterM: center,
          })}
        >
          Use dimensions
        </Button>
      </div>
    );
  }

  return (
    <div className="space-y-2">
      <AutomaticMeshPreparationControl
        disabled={pendingEdits || busy}
        scene={scene}
        sessionScopeKey={sessionScopeKey}
      />
      {!automatic && (
        <>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            onClick={() => void request()}
            disabled={pendingEdits || busy || !sessionScopeKey || revision === null}
          >
            <Calculator data-icon="inline-start" aria-hidden="true" />
            Estimate airbox size
          </Button>
          {estimateFeedback()}
        </>
      )}
    </div>
  );
}
