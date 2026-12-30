"use client";

import { useCallback, useMemo, useSyncExternalStore, type JSX } from "react";
import { AudioWaveform } from "lucide-react";

import {
  useAnalyzeWorkspaceSelector, useAnalyzeWorkspaceStore, useDerivedDatasetRegistry,
  type AnalyzeModuleWorkspaceProps,
} from "@/kernel/analysis";
import { useOptionalKernel } from "@/kernel/KernelContext";
import { SpaceTimeSpectrum } from "@/shared/analysis/SpaceTimeSpectrum";
import type { TrajectoryPostprocessResult } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";

import type { StftPublishedOutput } from "../stftModel";

export interface StftWorkspaceProps extends AnalyzeModuleWorkspaceProps {
  readonly output?: StftPublishedOutput | null;
  readonly onCompute?: () => void;
}

export function StftWorkspace({ instanceId, output, onCompute }: StftWorkspaceProps): JSX.Element {
  const kernel = useOptionalKernel();
  const workspace = useAnalyzeWorkspaceStore(kernel?.analyzeWorkspace);
  const registry = useDerivedDatasetRegistry(kernel?.derivedDatasets);
  const instance = useAnalyzeWorkspaceSelector(
    state => state.instances.find(row => row.instanceId === instanceId), { store: workspace },
  );
  const revision = useSyncExternalStore(
    useCallback(cb => registry.subscribe(cb), [registry]),
    useCallback(() => registry.getRevision(), [registry]),
    useCallback(() => registry.getRevision(), [registry]),
  );
  const result = useMemo(() => {
    if (output) return output.result;
    if (!revision || !instance?.resultDatasetId) return null;
    const dataset = registry.get(instance.resultDatasetId);
    if (!dataset || dataset.producerInstanceId !== instanceId || dataset.outputId !== "stft" ||
        dataset.outputRevision !== instance.resultRevision || dataset.parentSourceId !== instance.sourceId ||
        dataset.datasetKind !== "stft_spectrogram" || dataset.isSynthetic) return null;
    const payload = registry.getPayload<TrajectoryPostprocessResult>(dataset.payloadLeaseId);
    return payload?.operation === "stft" && !payload.synthetic_fallback ? payload : null;
  }, [output, registry, revision, instance, instanceId]);
  if (!result) {
    return (
      <div className="fm-analysis-plots" data-module="analysis.stft">
        <EmptyState
          icon={<AudioWaveform size={22} />}
          heading="Spectrogram STFT"
          description={instance?.lastError ?? (instance?.resultRevision
            ? "The spectrogram is no longer available. Choose Compute in the Inspector to recreate it."
            : "Set the target, segment, hop and time taper in the Inspector, then press Compute.")}
          action={
            onCompute ? (
              <Button variant="primary" size="sm" onClick={onCompute}>
                Compute Spectrogram
              </Button>
            ) : undefined
          }
        />
      </div>
    );
  }

  return (
    <div
      className="fm-analysis-plots"
      data-module="analysis.stft"
      style={{ display: "flex", flexDirection: "column", gap: "var(--fm-space-3)" }}
    >
      <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", flexWrap: "wrap" }}>
        <Badge variant="accent">STFT P(t, f)</Badge>
        <Badge variant="secondary">
          {result.stft_times_s.length} time slices × {result.frequencies_hz.length} frequency bins
        </Badge>
        <Badge variant="default">Target: {output?.appliedTargetScope.kind ?? instance?.committedSnapshot?.targetScope.kind}</Badge>
        {instance && instance.status !== "ready" && <span role="status">
          Showing revision {instance.resultRevision}. Compute to apply changes.
        </span>}
      </div>
      {instance?.lastError && <p role="alert">{instance.lastError}</p>}
      <SpaceTimeSpectrum output={{ outputKind: "stft", result }} />
    </div>
  );
}
