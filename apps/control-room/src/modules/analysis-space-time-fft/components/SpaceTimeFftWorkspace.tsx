"use client";

import { Waves } from "lucide-react";
import { useCallback, useMemo, useState, useSyncExternalStore, type JSX } from "react";

import {
  useAnalyzeWorkspaceSelector,
  useAnalyzeWorkspaceStore,
  useDerivedDatasetRegistry,
  type AnalyzeModuleWorkspaceProps,
} from "@/kernel/analysis";
import { useOptionalKernel } from "@/kernel/KernelContext";
import { ModeSetupButton } from "@/shared/analysis/ModeSetupButton";
import { canExtractFftFrequency, extractFftFieldView, fftFieldViewId, readFftField } from "@/shared/analysis/fftFieldOutput";
import { FftSpatialModeView, type FftSpatialPayload } from "@/shared/analysis/FftSpatialModeView";
import { createTrajectoryPostprocessingClient, type TrajectoryComponent } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";

import { cancelSpaceTimeFft, computeSpaceTimeFft, readSpaceTimeFft } from "../computeSpaceTimeInstance";
import type { SpaceTimeFftPublishedOutput } from "../spaceTimeFftModel";
import { SpaceTimeSpectrum } from "@/shared/analysis/SpaceTimeSpectrum";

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
  const [extracting, setExtracting] = useState(false);
  const [profileError, setProfileError] = useState<string | null>(null);
  const data = useMemo(() => output ??
    (instance && registryRevision ? readSpaceTimeFft(instance, registry) : null),
  [instance, output, registry, registryRevision]);
  const parent = instance?.resultDatasetId ? registry.get(instance.resultDatasetId) : null;
  const profile = instance?.views.find((view) =>
    view.viewId === instance.activeViewId && view.kind === "spatial-mode");
  const field = instance && parent && profile ? readFftField(registry, parent, instance, profile) : null;
  const renderProfileAction = (bin: number) => {
    if (!instance || !kernel?.api || !data || !parent || instance.status !== "ready") return null;
    const frequencyHz = data.frequenciesHz[bin];
    if (!canExtractFftFrequency(parent, frequencyHz)) return null;
    const sampleId = `frequency-bin:${bin}`;
    const extract = async (volume: boolean, component?: TrajectoryComponent) => {
      setProfileError(null);
      setExtracting(true);
      try {
        const client = createTrajectoryPostprocessingClient({
          api: kernel.api, sessionless: parent.parentSourceKind !== "active-study", fallbackToLocal: false,
        });
        await extractFftFieldView(workspace, registry, instance, parent, client, { sampleId, frequencyHz }, false, volume, component);
      } catch (error) {
        setProfileError(error instanceof Error ? error.message : String(error));
      } finally {
        setExtracting(false);
      }
    };
    const action = (volume: boolean) => {
      const viewId = fftFieldViewId(sampleId, volume);
      const saved = instance.views.find((view) => view.viewId === viewId);
      const cached = saved && readFftField(registry, parent, instance, saved);
      const label = volume ? "3D volume" : "profile";
      const open = cached && (
        <Button disabled={extracting} size="sm" variant="secondary"
          onClick={() => workspace.selectInstanceView(instance.instanceId, viewId)}>Open {label} · all k</Button>
      );
      if (open && volume !== preferVolume) return open;
      return <>
        {open}
        <ModeSetupButton
          key={`${parent.id}:${viewId}`} parent={parent} frequencyHz={frequencyHz}
          supportsVolume={volumeAvailable} initialVolume={volume} disabled={extracting}
          onCompute={(showVolume, component) => void extract(showVolume, component)}
        >
          {extracting ? "Extracting…" : open ? "Mode settings" : `Extract ${label} · all k`}
        </ModeSetupButton>
      </>;
    };
    const volumeAvailable = (data.result.effective_grid_shape?.[2] ?? 0) > 1;
    const preferVolume = volumeAvailable && instance.committedSnapshot?.params.extractMode3d === true;
    return <>{action(preferVolume)}{volumeAvailable && action(!preferVolume)}</>;
  };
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
      {profileError && <p role="alert">{profileError}</p>}
      {instance && profile && parent && data ? (
        <>
          <div className="flex flex-wrap items-center gap-fm-2 text-xs">
            <Button size="sm" onClick={() => workspace.selectInstanceView(instance.instanceId, "space-time-heatmap")}>
              Back to dispersion
            </Button>
            Spatial Fourier profile at this frequency, including all wavevectors.
          </div>
          <FftSpatialModeView
            view={profile}
            sourceId={parent.parentSourceId}
            payload={field ? registry.getPayload<FftSpatialPayload>(field.payloadLeaseId) : null}
            leaseId={field?.payloadLeaseId}
          />
        </>
      ) : data ? (
        <>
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
          <SpaceTimeSpectrum
            output={data}
            renderProfileAction={renderProfileAction}
            draftFrequencyHz={typeof focus === "number" ? focus : undefined}
            onSelectFrequencyHz={instance && mode === "dispersion_3d"
              ? (hz) => workspace.patchInstanceDraftParams(instance.instanceId, { focusFrequencyHz: hz })
              : undefined}
          />
        </>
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
