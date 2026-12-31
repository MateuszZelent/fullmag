"use client";

import { Waves } from "lucide-react";
import { useCallback, useMemo, useSyncExternalStore, type JSX } from "react";

import {
  useAnalyzeWorkspaceSelector,
  useAnalyzeWorkspaceStore,
  useDerivedDatasetRegistry,
  type AnalyzeModuleWorkspaceProps,
} from "@/kernel/analysis";
import { useOptionalKernel } from "@/kernel/KernelContext";
import { DispersionSpectrumView } from "@/shared/analysis/DispersionSpectrumView";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";

import { cancelSpaceTimeFft, computeSpaceTimeFft, readSpaceTimeFft } from "../computeSpaceTimeInstance";
import type { SpaceTimeFftPublishedOutput } from "../spaceTimeFftModel";

export interface SpaceTimeFftWorkspaceProps extends AnalyzeModuleWorkspaceProps {
  readonly output?: SpaceTimeFftPublishedOutput | null;
  readonly onCompute?: () => void;
}

export function SpaceTimeFftWorkspace({
  output,
  onCompute,
  instanceId,
}: SpaceTimeFftWorkspaceProps): JSX.Element {
  const kernel = useOptionalKernel();
  const workspace = useAnalyzeWorkspaceStore(kernel?.analyzeWorkspace);
  const registry = useDerivedDatasetRegistry(kernel?.derivedDatasets);
  const instance = useAnalyzeWorkspaceSelector(
    (state) => state.instances.find((row) => row.instanceId === instanceId), { store: workspace },
  );
  const registryRevision = useSyncExternalStore(
    useCallback((cb) => registry.subscribe(cb), [registry]),
    useCallback(() => registry.getRevision(), [registry]),
    useCallback(() => registry.getRevision(), [registry]),
  );
  const data = useMemo(() => output ??
    (instance && registryRevision ? readSpaceTimeFft(instance, registry) : null),
  [instance, output, registry, registryRevision]);
  const parent = instance?.resultDatasetId ? registry.get(instance.resultDatasetId) : null;
  const running = Boolean(instance?.activeAttempt);
  const mode = instance?.draftParams.methodId ?? instance?.draftParams.operation;
  const focus = instance?.draftParams.focusFrequencyHz;
  const run = onCompute ?? (instance && kernel?.api
    ? () => void computeSpaceTimeFft(instance.instanceId, workspace, registry, kernel.api)
    : undefined);
  const action = running && instance ? (
    <Button size="sm" onClick={() => cancelSpaceTimeFft(workspace, instance.instanceId)}>Cancel</Button>
  ) : run ? (
    <Button variant="primary" size="sm" onClick={run}>Compute Space-Time FFT</Button>
  ) : undefined;
  return (
    <div
      className="flex h-full min-w-0 flex-col gap-fm-3 overflow-y-auto bg-fm-app p-fm-3"
      data-module="analysis.space-time-fft"
    >
      {instance?.lastError ? <p role="alert">{instance.lastError}</p> : null}
      {data ? (
        <DispersionSpectrumView
          key={parent?.id ?? data.cacheKey}
          output={data}
          producer={instance}
          parent={parent}
          draftFrequencyHz={typeof focus === "number" ? focus : undefined}
          onSelectFrequencyHz={instance && mode === "dispersion_3d"
            ? (hz) => workspace.patchInstanceDraftParams(instance.instanceId, { focusFrequencyHz: hz })
            : undefined}
        >
          <div className="flex flex-wrap items-center gap-fm-2">
            <Badge variant="accent">{data.outputKind === "dsf_3d" ? "S(kx, ky, f)" : "S(k, f)"}</Badge>
            <Badge variant="secondary">
              {data.frequenciesHz.length} frequency bins · {data.k1AxisRadPerM.length} k₁ bins
              {data.hasTwoWavevectorAxes ? ` × ${data.k2AxisRadPerM.length} k₂ bins` : ""}
            </Badge>
            <Badge variant="default">Target: {data.appliedTargetScope.kind.replaceAll("_", " ")}</Badge>
            {action}
          </div>
          {instance?.status !== "ready" && instance ? (
            <p role="status">Showing the last computed spectrum (revision {instance.resultRevision}).
              {mode === "dispersion_3d" && typeof focus === "number"
                ? ` Next slice: ${(focus / 1e9).toFixed(3)} GHz.` : ""}
            </p>
          ) : null}
        </DispersionSpectrumView>
      ) : (
        <EmptyState
          icon={<Waves size={22} />}
          heading={mode === "dispersion_3d" ? "Dispersion · S(kx, ky, f)" : "Dispersion · S(k, f)"}
          description={instance?.resultRevision
            ? "This spectrum is no longer in memory. Compute again to view it."
            : "Select the component, time window and wavevector axes in the Inspector, then compute the spectrum from the recorded trajectory."}
          action={action}
        />
      )}
    </div>
  );
}
