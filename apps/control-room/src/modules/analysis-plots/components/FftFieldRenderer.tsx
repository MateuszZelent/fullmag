"use client";

import { useEffect, useMemo } from "react";

import {
  useAnalysisContextStore,
  type ActiveResultFieldRef,
} from "@/kernel/analysis";
import type { FftSpatialModeViewProps } from "@/shared/analysis/FftSpatialModeView";

import { dispersionDirection } from "./dispersionDirection";
import { SpatialModeViewerPane, resolveDominantVectorComponent, resolveSpatialFieldDataFromPayload } from "./SpatialModeViewerPane";

export function FftFieldRenderer({
  view, sourceId, payload, leaseId, showLayer3D, axisAngleDeg = 0,
}: FftSpatialModeViewProps) {
  const store = useAnalysisContextStore();
  const field = useMemo((): ActiveResultFieldRef | null => {
    if (!payload || !view.sampleId || !view.outputRevision || view.frequencyHz == null) return null;
    const fem = "field" in payload;
    return {
      id: `trajectory-mode-slice:fft:${view.datasetId}:${view.sampleId}:r${view.outputRevision}`,
      sourceId,
      sourceKind: "trajectory-mode-slice",
      discretization: fem ? "fem" : "trajectory",
      label: showLayer3D ? view.label.replace(/ · 2D$/, " · 3D layer") : view.label,
      frequencyHz: view.frequencyHz,
      datasetId: view.datasetId ?? undefined,
      datasetRevision: view.outputRevision,
      payloadLeaseId: leaseId,
      component: "dominant",
      representation: !fem && payload.mode_wavevector_rad_per_m ? "phasor" : "amplitude",
      phasorConvention: "exp_plus_i_omega_t",
      showNodes: true,
      showArrows: fem || "nz" in payload,
      plane: "xy",
      sliceFraction: 0.5,
    };
  }, [leaseId, payload, showLayer3D, sourceId, view]);
  const data = useMemo(() => field ? resolveSpatialFieldDataFromPayload(payload, field) : null, [field, payload]);

  useEffect(() => {
    if (leaseId && data && field && store.get().activeResultFieldRef?.id !== field.id) {
      store.setActiveResultFieldRef(field);
      // The previous view may be looking at a different component or plane.
      // A single travelling wave can have spatially constant magnitude.
      store.patchSpatialVisualization({
        plane: "xy",
        component: field.representation === "phasor" ? resolveDominantVectorComponent(data) : "magnitude",
        showArrows: field.showArrows,
      });
    }
    return () => {
      if (field && store.get().activeResultFieldRef?.id === field.id) store.setActiveResultFieldRef(null);
    };
  }, [data, field, leaseId, store]);

  if (!data || !field) {
    return (
      <p className="p-fm-3 text-xs text-fm-warning" role="status">
        This mode field is unavailable for the selected spectrum revision. Return to the spectrum to extract it again.
      </p>
    );
  }

  const singleK = payload && "mode_wavevector_rad_per_m" in payload && payload.mode_wavevector_rad_per_m;
  const direction = singleK ? dispersionDirection(singleK, axisAngleDeg, payload.ny) : undefined;

  return (
    <section className="flex flex-col gap-fm-2" data-slot="fft-spatial-mode" data-mode-sample-id={view.sampleId}>
      <div className="flex flex-wrap items-center justify-between gap-fm-2 text-xs">
        {singleK ? (
          <strong className="text-fm-primary">
            {"nz" in payload ? `Volume · ${payload.nx} × ${payload.ny} × ${payload.nz}` :
              showLayer3D ? "Single layer" : "XY · thickness average"}
          </strong>
        ) : <strong className="text-fm-primary">{view.label}</strong>}
        <span className="text-fm-secondary">
          Mode field ready · FFT revision {view.outputRevision}
          {payload && "amplitude" in payload && ` · XY · ${payload.component ?? "slice"}`}
        </span>
      </div>
      <div className="h-[clamp(380px,58vh,720px)] min-w-0">
        <SpatialModeViewerPane
          mode={showLayer3D || data.kind === "fem-surface" || data.nz > 1 ? "3d" : "2d"}
          dispersionDirection={direction}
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
