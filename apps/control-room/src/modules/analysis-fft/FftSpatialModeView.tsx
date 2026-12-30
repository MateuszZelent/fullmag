"use client";

import { useEffect, useMemo } from "react";

import {
  useAnalysisContextStore,
  type ActiveResultFieldRef,
  type AnalysisViewNode,
} from "@/kernel/analysis";
import { SpatialModeViewerPane, resolveSpatialFieldDataFromPayload } from "@/modules/analysis-plots/public";
import type {
  TrajectoryFemMode,
  TrajectoryModeSlice2D,
  TrajectoryModeVolume3D,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

export type FftSpatialPayload = TrajectoryModeSlice2D | TrajectoryModeVolume3D | TrajectoryFemMode;

export function FftSpatialModeView({ view, sourceId, payload, leaseId }: {
  view: AnalysisViewNode;
  sourceId: string;
  payload?: FftSpatialPayload | null;
  leaseId?: string;
}) {
  const store = useAnalysisContextStore();
  const field = useMemo((): ActiveResultFieldRef | null => {
    if (!payload || !view.sampleId || !view.outputRevision || view.frequencyHz == null) return null;
    const fem = "field" in payload;
    return {
      id: `trajectory-mode-slice:fft:${view.datasetId}:${view.sampleId}:r${view.outputRevision}`,
      sourceId,
      sourceKind: "trajectory-mode-slice",
      discretization: fem ? "fem" : "trajectory",
      label: view.label,
      frequencyHz: view.frequencyHz,
      datasetId: view.datasetId ?? undefined,
      datasetRevision: view.outputRevision,
      payloadLeaseId: leaseId,
      component: "dominant",
      representation: "amplitude",
      phasorConvention: "exp_plus_i_omega_t",
      showNodes: true,
      showArrows: fem || "nz" in payload,
      plane: "xy",
      sliceFraction: 0.5,
    };
  }, [leaseId, payload, sourceId, view]);
  const data = useMemo(() => field ? resolveSpatialFieldDataFromPayload(payload, field) : null, [field, payload]);

  useEffect(() => {
    if (leaseId && data && field && store.get().activeResultFieldRef?.id !== field.id) {
      store.setActiveResultFieldRef(field);
      // The previous view may be looking at a different component or plane.
      store.patchSpatialVisualization({ plane: "xy", component: "magnitude", showArrows: field.showArrows });
    }
  }, [data, field, leaseId, store]);

  if (!data || !field) {
    return (
      <p className="p-fm-3 text-xs text-fm-warning" role="status">
        This mode field is unavailable for the selected spectrum revision. Return to Peaks to extract it again.
      </p>
    );
  }

  return (
    <section className="flex flex-col gap-fm-2" data-slot="fft-spatial-mode" data-mode-sample-id={view.sampleId}>
      <div className="flex flex-wrap items-center justify-between gap-fm-2 text-xs">
        <strong className="text-fm-primary">{view.label}</strong>
        <span className="text-fm-secondary">
          Mode field ready · FFT revision {view.outputRevision}
          {payload && "amplitude" in payload && ` · XY · ${payload.component ?? "slice"}`}
        </span>
      </div>
      <div className="h-[clamp(380px,58vh,720px)] min-w-0">
        <SpatialModeViewerPane
          mode="2d"
          primaryData={data}
          primaryFieldRef={field}
          secondaryFieldRef={null}
          overlaySpec={null}
          store={store}
        />
      </div>
    </section>
  );
}
