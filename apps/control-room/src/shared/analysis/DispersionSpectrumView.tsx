"use client";

import { useMemo, useState, type ReactNode } from "react";

import {
  useAnalyzeWorkspaceStore, useDerivedDatasetRegistry,
  type AnalysisInstance, type DerivedDataset,
} from "@/kernel/analysis";
import { useOptionalKernel } from "@/kernel/KernelContext";
import { createTrajectoryPostprocessingClient, type TrajectoryComponent } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { Button } from "@/shared/ui/Button";

import { dispersionSample, type FieldSample } from "./dispersionMode";
import { extractFftFieldView, fftFieldViewId, readFftField } from "./fftFieldOutput";
import { FftSpatialModeView, type FftSpatialPayload } from "./FftSpatialModeView";
import { ModeSetupButton } from "./ModeSetupButton";
import { SpaceTimeSpectrum } from "./SpaceTimeSpectrum";
import type { SpaceTimeSpectrumData, WavevectorBins } from "./spaceTimeSpectrumMap";

interface Props {
  output: SpaceTimeSpectrumData;
  producer?: AnalysisInstance;
  parent?: DerivedDataset | null;
  linked?: boolean;
  draftFrequencyHz?: number;
  onSelectFrequencyHz?: (hz: number) => void;
  children?: ReactNode;
}

/** Share the producer's fields with a linked Dispersion view without changing its tree selection. */
export function DispersionSpectrumView({ output, producer, parent, linked, children, ...picker }: Props) {
  const kernel = useOptionalKernel();
  const { outputKind, result } = output;
  // Publishing a child updates the producer but preserves the leased map.
  const spectrum = useMemo(() => ({ outputKind, result }), [outputKind, result]);
  const workspace = useAnalyzeWorkspaceStore(kernel?.analyzeWorkspace);
  const registry = useDerivedDatasetRegistry(kernel?.derivedDatasets);
  const [linkedView, setLinkedView] = useState<string | null>(null);
  const [layer3D, setLayer3D] = useState(false);
  const [extracting, setExtracting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const active = linked ? linkedView : producer?.activeViewId;
  const profile = producer?.views.find((view) => view.viewId === active && view.kind === "spatial-mode");
  const cached = (id: string) => {
    const view = producer?.views.find((row) => row.viewId === id);
    return producer && parent && view ? readFftField(registry, parent, producer, view) : null;
  };
  const field = profile && cached(profile.viewId);
  const singleK = Boolean(field?.recipe.spec.mode_wavevector_rad_per_m);
  const depth = output.result.effective_grid_shape?.[2];
  const volume = (depth ?? 0) > 1;
  const canExtract = Boolean(kernel?.api && producer?.status === "ready" && parent && !parent.isSynthetic);
  const select = (id: string) => {
    setError(null);
    setLayer3D(false);
    if (linked) setLinkedView(id);
    else if (producer) workspace.selectInstanceView(producer.instanceId, id);
  };

  const open = async (sample: FieldSample, asVolume: boolean, component?: TrajectoryComponent) => {
    if (!kernel?.api || !producer || !parent || !canExtract || extracting) return;
    const channel = component !== parent.recipe.spec.component ? component : undefined;
    const id = fftFieldViewId(sample.sampleId, asVolume, channel);
    if (cached(id)) return select(id);
    const selection = workspace.get().selection;
    setError(null);
    setExtracting(true);
    try {
      const client = createTrajectoryPostprocessingClient({
        api: kernel.api, sessionless: parent.parentSourceKind !== "active-study", fallbackToLocal: false,
      });
      await extractFftFieldView(workspace, registry, producer, parent, client, sample, false, sample.kBins ? volume : asVolume, channel);
      const state = workspace.get();
      const current = state.instances.find((row) => row.instanceId === producer.instanceId);
      const saved = current?.views.find((row) => row.viewId === id);
      if (linked && state.selection === selection && current && saved && readFftField(registry, parent, current, saved)) {
        select(id);
      }
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setExtracting(false);
    }
  };

  const sampleAt = (bin: number, bins?: WavevectorBins) => dispersionSample(bin, output.result.frequencies_hz[bin], bins);
  const renderActions = (bin: number, bins?: WavevectorBins) => {
    const action = (label: string, sample: FieldSample, asVolume = false) => {
      const viewId = fftFieldViewId(sample.sampleId, asVolume);
      const saved = cached(viewId);
      if (parent && !sample.kBins && !saved) {
        return (
          <ModeSetupButton
            key={viewId} parent={parent} frequencyHz={sample.frequencyHz}
            supportsVolume={volume} initialVolume={asVolume} disabled={extracting}
            onCompute={(showVolume, component) => void open(sample, showVolume, component)}
          >
            Extract {label}
          </ModeSetupButton>
        );
      }
      return (
        <Button
          size="sm" disabled={extracting} variant={sample.kBins ? "primary" : "secondary"}
          title={sample.kBins ? "Project the trajectory onto this signed wavevector at the selected frequency."
            : "Include every wavevector at this frequency."}
          onClick={() => void open(sample, asVolume)}
        >
          {saved ? "Open" : "Extract"} {label}
        </Button>
      );
    };
    const profileAction = (asVolume: boolean) => action(asVolume ? "3D volume · all k" : "profile · all k", sampleAt(bin), asVolume);
    const preferVolume = volume && producer?.committedSnapshot?.params.extractMode3d === true;
    return (
      <div className="flex flex-wrap items-center gap-fm-2 text-xs">
        {bins && action(depth ? "mode · 2D + 3D" : "mode · 2D", sampleAt(bin, bins))}
        {profileAction(preferVolume)}
        {volume && profileAction(!preferVolume)}
        {extracting && <span role="status">Extracting field…</span>}
      </div>
    );
  };

  const switchMode = (asVolume: boolean) => {
    if (!profile?.sampleId) return null;
    const id = fftFieldViewId(profile.sampleId, asVolume);
    const layer = depth === 1;
    const selected = layer ? layer3D === asVolume : profile.viewId === id;
    return (
      <Button size="sm" variant={selected ? "primary" : "secondary"} aria-pressed={selected}
        disabled={!layer && !cached(id)} onClick={() => layer ? setLayer3D(asVolume) : select(id)}>
        {asVolume ? layer ? "3D layer" : "3D" : "2D"}
      </Button>
    );
  };

  return (
    <>
      {error && <p role="alert">{error}</p>}
      <div hidden={Boolean(profile)}>
        <div className="flex min-w-0 flex-col gap-fm-3">
          {children}
          <SpaceTimeSpectrum
            output={spectrum} suspended={Boolean(profile)} {...picker}
            renderProfileAction={canExtract ? renderActions : undefined}
            onPickMode={canExtract ? (bin, bins) => void open(sampleAt(bin, bins), false) : undefined}
          />
        </div>
      </div>
      {profile && parent && (
        <>
          <div className="flex flex-wrap items-center gap-fm-2 text-xs">
            <Button size="sm" onClick={() => select("space-time-heatmap")}>Back to dispersion</Button>
            {singleK ? <>{switchMode(false)}{depth && switchMode(true)}</> :
              field && "Spatial Fourier profile at this frequency, including all wavevectors."}
          </div>
          <FftSpatialModeView
            view={profile} sourceId={parent.parentSourceId}
            payload={field ? registry.getPayload<FftSpatialPayload>(field.payloadLeaseId) : null}
            leaseId={field?.payloadLeaseId}
            showLayer3D={singleK && depth === 1 && layer3D}
          />
        </>
      )}
    </>
  );
}
