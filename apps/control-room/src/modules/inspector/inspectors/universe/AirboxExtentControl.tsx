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

  const result = !pendingEdits && state?.status === "ready" ? state.result : null;
  const low = result && asTuple3(result.bounds_min_m);
  const high = result && asTuple3(result.bounds_max_m);
  const size = low && high && asTuple3(high.map((value, axis) => value - low[axis]));
  const center = size && low && asTuple3(size.map((value, axis) => low[axis] + value / 2));
  const dimensions = result?.converged && size && center && size.every((value) => value > 0)
    ? { size, center }
    : null;
  let error: string | null = null;
  if (!pendingEdits && state?.status === "error") error = state.message;
  if (result && !dimensions) {
    error = "No tested box met the boundary tolerance. Review the model and padding.";
  }

  function estimateStatus() {
    if (pendingEdits) return <p>Apply or revert your changes before estimating again.</p>;
    if (busy) return <p>Estimating the boundary field…</p>;
    if (!dimensions) return null;
    return (
      <>
        <p>Size {dimensions.size.map(formatLengthSmart).join(" × ")}</p>
        <p>Center {formatTupleSmart(dimensions.center)}</p>
      </>
    );
  }
  const status = estimateStatus();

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
          <div className={status ? undefined : "sr-only"} role="status" aria-atomic="true">
            {status}
          </div>
          {error && <p role="alert">{error}</p>}
          {dimensions && (
            <Button
              type="button"
              size="sm"
              onClick={() => patchDraft({
                extentMode: "manual",
                manualSizeM: dimensions.size,
                hasManualCenter: true,
                manualCenterM: dimensions.center,
              })}
            >
              Use dimensions
            </Button>
          )}
        </>
      )}
    </div>
  );
}
