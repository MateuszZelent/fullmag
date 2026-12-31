"use client";

import { useMemo } from "react";

import { DispersionSpectrumView } from "@/shared/analysis/DispersionSpectrumView";
import type { SpaceTimeSpectrumData } from "@/shared/analysis/spaceTimeSpectrumMap";
import type { ParentSpectrum } from "@/shared/analysis/useParentSpectrum";

import { resolveDispersionInstanceCapabilities } from "../dispersionInstanceModel";

export function ParentDispersionView({ instance, producer, dataset, result }: ParentSpectrum) {
  const output = useMemo<SpaceTimeSpectrumData>(() => ({
    outputKind: result.operation === "dispersion_3d" ? "dsf_3d" : "dsf_1d",
    result,
  }), [result]);
  const capabilities = resolveDispersionInstanceCapabilities({
    kind: "parent-space-time-fft",
    parentInstanceId: producer.instanceId,
    outputId: "dsf",
    outputRevision: String(producer.resultRevision),
    outputKind: output.outputKind,
    kAxisCount: output.outputKind === "dsf_3d" ? 2 : 1,
  }, instance.analyticalRefs);
  const view = instance.views.find((row) => row.viewId === instance.activeViewId);
  if (view?.kind === "ifc" && !capabilities.canShowIfc2D) {
    return <p role="status" className="text-xs text-fm-secondary">{capabilities.ifcUnavailableReason}</p>;
  }
  return <DispersionSpectrumView output={output} producer={producer} parent={dataset} linked />;
}
