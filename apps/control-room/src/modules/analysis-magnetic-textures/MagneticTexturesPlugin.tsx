"use client";

import { useContext, useEffect, useState, type JSX } from "react";
import { KernelContext } from "@/kernel/KernelContext";
import { useTextureLiveStatusResource } from "@/kernel/resources/textureResources";
import type { TextureAnalysisJobOperationV2, TextureMonitorSummaryV2 } from "@/kernel/api/apiTypes";
import { useSessionResourceIdentity } from "@/kernel/resources/useSessionStatus";
import { sessionRequestScopeKey } from "@/kernel/resources/sessionResourceIdentity";
import type { TrajectoryFormat } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import {
  Atom,
  Grid3X3,
  Orbit,
  Presentation,
  Waves,
} from "lucide-react";

import {
  buildActiveStudySourceId,
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useAnalysisRunCatalogSync,
  type AnalyzeModulePlugin,
  type AnalyzeModuleWorkspaceProps,
} from "@/kernel/analysis";
import {
  liveTextureTracksStore,
  TOGGLE_LIVE_TEXTURE_TRACKS_COMMAND_ID,
} from "@/kernel/resources/textureResources";

import { CoreDomainView } from "./components/CoreDomainView";
import { LatticeDomainView } from "./components/LatticeDomainView";
import { MagneticTexturesLeftPanel } from "./components/MagneticTexturesLeftPanel";
import { MAGNETIC_TEXTURES_RIGHT_TOOL_PANELS } from "./components/MagneticTexturesRightToolPanels";
import { ModesDomainView } from "./components/ModesDomainView";
import { ReportDomainView, captureWorkspaceCanvasBase64 } from "./components/ReportDomainView";
import { WaveguideDomainView } from "./components/WaveguideDomainView";
import { magneticTexturesStore, useMagneticTexturesSelector } from "./magneticTexturesStore";
import { recoverLiveTextureFrames } from "./liveTextureFrameRecovery";
import type { MagneticTexturesDomainId } from "./magneticTexturesTypes";

export const CLASSIFY_TOPOLOGICAL_MODES_COMMAND = "magnetic-textures.classify-modes";
export const COMPARE_DOUBLET_COMMAND = "magnetic-textures.compare-doublet";
export const FIT_THIELE_COMMAND = "magnetic-textures.fit-thiele";
export const COMPUTE_BICOHERENCE_COMMAND = "magnetic-textures.compute-bicoherence";
export const EXPORT_PPTX_COMMAND = "magnetic-textures.export-pptx";

const DOMAIN_TABS: readonly {
  readonly id: MagneticTexturesDomainId;
  readonly label: string;
  readonly Icon: typeof Orbit;
}[] = [
  { id: "core", label: "Core", Icon: Orbit },
  { id: "lattice", label: "Lattice", Icon: Grid3X3 },
  { id: "waveguide", label: "Waveguide", Icon: Waves },
  { id: "modes", label: "Modes", Icon: Atom },
  { id: "report", label: "Report (.pptx)", Icon: Presentation },
];

function LiveTextureFrameSync(): null {
  const kernel = useContext(KernelContext);
  const analysisContext = useAnalysisContextStore();
  const monitorId = useMagneticTexturesSelector(() => magneticTexturesStore.getLiveMonitorId());
  const status = useTextureLiveStatusResource({ enabled: Boolean(monitorId) });
  const { refetch } = status;
  const monitor = status.data?.monitors.find(m => m.monitor_id === monitorId);
  const lastSequence = monitor?.latest_sequence;
  const latestFrameId = monitor?.latest_frame_id;
  useEffect(() => {
    if (!kernel?.api || !monitorId || !latestFrameId || lastSequence == null) return;
    const controller = new AbortController();
    const api = kernel.api;
    void (async () => {
      const previous = magneticTexturesStore.getLastLiveSequence();
      const first = Math.max(previous + 1, lastSequence - 255, 0);
      if (first > previous + 1) {
        magneticTexturesStore.patchState({statusMessage: "Live history has a gap. Some frames are no longer retained."});
      }
      await recoverLiveTextureFrames({
        first, last:lastSequence, signal:controller.signal,
        fetchFrame: sequence => {
          const frameId = sequence === lastSequence ? latestFrameId : monitorId + "-f" + String(sequence).padStart(6, "0");
          return api.analysis.textures.liveFrame(monitorId, frameId, {signal:controller.signal});
        },
        applyFrame: frame => magneticTexturesStore.acceptLiveFrame(frame),
      });
      if (controller.signal.aborted) return;
      magneticTexturesStore.publishSpatialContext(analysisContext);
    })().catch(error => {
      if (!controller.signal.aborted) magneticTexturesStore.patchState({
        statusMessage: error instanceof Error ? error.message : "Could not recover live frames.",
      });
    });
    return () => controller.abort();
  }, [kernel?.api, monitorId, latestFrameId, lastSequence, analysisContext]);
  useEffect(() => {
    if (!monitorId || !kernel?.bus) return;
    return kernel.bus.subscribe("session:status-changed", ({status: connectionStatus}) => {
      if (connectionStatus === "connected") refetch();
    });
  }, [kernel?.bus, monitorId, refetch]);
  return null;
}

export function MagneticTexturesSyncController(): JSX.Element | null {
  useAnalysisRunCatalogSync("analysis.magnetic-textures");
  const kernel = useContext(KernelContext);
  const analysisContext = useAnalysisContextStore();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);

  useEffect(() => {
    if (kernel?.api && magneticTexturesStore.getSnapshot().ownerSourceId !== (activeSource?.id ?? null)) {
      void magneticTexturesStore.stopLive(kernel.api).catch(() => undefined);
    }
    magneticTexturesStore.syncSourceOwner(activeSource, analysisContext);
    if (kernel?.api && activeSource) {
      void magneticTexturesStore.loadSavedTrackReview(kernel.api);
    }
    magneticTexturesStore.publishSpatialContext(analysisContext);
  }, [activeSource, analysisContext, kernel?.api]);

  return activeSource?.kind === "active-study" && kernel?.api ? <LiveTextureFrameSync /> : null;
}

function TextureSourceControls(): JSX.Element {
  const kernel = useContext(KernelContext);
  const analysisContext = useAnalysisContextStore();
  const source = useAnalysisContextSelector(s => s.activeSource);
  const sessionIdentity = useSessionResourceIdentity();
  const liveStatus = useTextureLiveStatusResource({enabled:source?.kind === "active-study"});
  const [trajectoryPath, setTrajectoryPath] = useState("");
  const [trajectoryFormat, setTrajectoryFormat] = useState<TrajectoryFormat>("zarr_v2");
  const [authored, setAuthored] = useState<TextureMonitorSummaryV2 | undefined>();
  const tracks = useMagneticTexturesSelector(s => s.tracks);
  const focusedTrackId = useMagneticTexturesSelector(s => s.focusedTrackId);
  const domain = useMagneticTexturesSelector(s => s.activeDomain);
  const [objectId, setObjectId] = useState("");
  const [monitorId, setMonitorId] = useState("");
  const [parameters, setParameters] = useState("{}");
  const [busy, setBusy] = useState(false);

  const run = async (operation: TextureAnalysisJobOperationV2) => {
    if (!kernel?.api) return;
    setBusy(true);
    try {
      const parsed: unknown = JSON.parse(parameters);
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) throw new Error("Parameters must be a JSON object.");
      await magneticTexturesStore.runAnalysis(kernel.api, operation, {
        ...(parsed as Record<string, unknown>),
        ...(objectId.trim() ? { object_id: objectId.trim() } : {}),
        ...(focusedTrackId && source?.kind !== "folder-batch" ? { track_id: focusedTrackId } : {}),
      });
      magneticTexturesStore.publishSpatialContext(analysisContext);
    } catch (error) {
      magneticTexturesStore.patchState({statusMessage: error instanceof Error ? error.message : "Analysis failed."});
    } finally { setBusy(false); }
  };
  const live = async (start: boolean) => {
    if (!kernel?.api) return;
    try {
      if (start) await magneticTexturesStore.startLive(kernel.api, objectId, monitorId, authored);
      else await magneticTexturesStore.stopLive(kernel.api);
    } catch (error) {
      magneticTexturesStore.patchState({statusMessage: error instanceof Error ? error.message : "Live subscription failed."});
    }
  };
  const operation: TextureAnalysisJobOperationV2 = domain === "lattice" ? "lattice"
    : domain === "waveguide" ? "waveguide" : domain === "modes" ? "classify_modes" : "track";

  return <section className="fm-magtex-card" aria-label="Texture source and analysis">
    <h3 className="fm-magtex-card__title">Measurement source</h3>
    <p>{source?.label ?? "Select a study, saved run or trajectory file."}</p>
    <div style={{display:"flex", gap:"var(--fm-space-2)", flexWrap:"wrap"}}>
      <button type="button" className="fm-magtex-btn" disabled={!sessionIdentity || !kernel?.api}
        onClick={() => {
          if (!sessionIdentity || !kernel?.api) return;
          const sessionId = sessionIdentity.sessionId;
          const scope = sessionRequestScopeKey(sessionIdentity);
          analysisContext.setActiveSource({kind:"active-study", id:buildActiveStudySourceId({
            apiBaseUrl:kernel.api.getBaseUrl(),sessionId,sessionScopeKey:scope,runId:"current"}),
            sessionId,runId:"current",status:"partial",label:"Live session " + sessionId});
        }}>Use current session</button>
    </div>
    <details>
      <summary>Open a trajectory</summary>
      <label>Trajectory path <input value={trajectoryPath} onChange={e=>setTrajectoryPath(e.target.value)} /></label>
      <label>Format <select value={trajectoryFormat} onChange={e=>setTrajectoryFormat(e.target.value as TrajectoryFormat)}>
        <option value="zarr_v2">Zarr v2</option><option value="zarr_v3">Zarr v3</option>
        <option value="zarr_zip">Zarr ZIP</option><option value="hdf5">HDF5</option>
      </select></label>
      <button type="button" className="fm-magtex-btn" disabled={!trajectoryPath.trim()}
        onClick={() => {
          const path = trajectoryPath.trim();
          analysisContext.setActiveSource({kind:"standalone-file",id:"standalone-file:" + path,path,
            format:trajectoryFormat,label:path.split("/").filter(Boolean).at(-1) ?? path});
        }}>Open trajectory</button>
    </details>
    <p data-testid="magtex-measurement-summary" data-track-count={tracks.length}
      data-result-id={magneticTexturesStore.getResultId() ?? ""}>
      {tracks.length} measured tracks
    </p>
    <label>Object ID <input value={objectId} onChange={e => { setObjectId(e.target.value); setAuthored(undefined); }} /></label>
    {source?.kind === "active-study" && <>
      <label>Authored monitor <select value={authored?.monitor_id ?? ""} onChange={e => {
        const monitor = liveStatus.data?.monitors.find(m=>m.monitor_id === e.target.value);
        setAuthored(monitor);
        if (monitor) { setMonitorId(monitor.monitor_id); setObjectId(monitor.object_id ?? ""); }
      }}>
        <option value="">Custom subscription</option>
        {(liveStatus.data?.monitors ?? []).filter(m=>Boolean(m.object_id)).map(m=>
          <option key={m.monitor_id} value={m.monitor_id}>{m.name} · {m.object_id}</option>)}
      </select></label>
      <label>Monitor ID <input value={monitorId} onChange={e => { setMonitorId(e.target.value); setAuthored(undefined); }} /></label>
      <button type="button" className="fm-magtex-btn" disabled={!objectId.trim() || !kernel?.api}
        onClick={() => void live(true)}>Start live</button>
      <button type="button" className="fm-magtex-btn" disabled={!kernel?.api}
        onClick={() => void live(false)}>Stop live</button>
    </>}
    <details>
      <summary>Analysis parameters (JSON)</summary>
      <p>Provide source selections and measured inputs. Waveguide analysis requires its geometry and control data.</p>
      <textarea aria-label="Texture analysis parameters" value={parameters} onChange={e => setParameters(e.target.value)} />
    </details>
    <div style={{display:"flex", gap:"var(--fm-space-2)", flexWrap:"wrap"}}>
      <button type="button" className="fm-magtex-btn" disabled={!source || !kernel?.api || busy}
        onClick={() => void run("track")}>Load tracks</button>
      <button type="button" className="fm-magtex-btn" disabled={!source || !kernel?.api || busy}
        onClick={() => void run(operation)}>Run {operation}</button>
      {domain === "lattice" && <button type="button" className="fm-magtex-btn"
        disabled={!source || !kernel?.api || busy} onClick={() => void run("collective")}>Analyze collective motion</button>}
    </div>
  </section>;
}

export function MagneticTexturesCenterWorkspace(
  _props: AnalyzeModuleWorkspaceProps,
): JSX.Element {
  const analysisContext = useAnalysisContextStore();
  const activeDomain = useMagneticTexturesSelector((s) => s.activeDomain);
  const statusMessage = useMagneticTexturesSelector((s) => s.statusMessage);

  return (
    <div className="fm-magtex-workspace" data-testid="magnetic-textures-workspace">
      <div className="fm-magtex-card__header">
        <div
          className="fm-magtex-nav"
          role="tablist"
          aria-label="Magnetic textures scientific domains"
        >
          {DOMAIN_TABS.map(({ id, label, Icon }) => (
            <button
              key={id}
              type="button"
              role="tab"
              className="fm-magtex-nav-btn"
              aria-selected={activeDomain === id}
              data-testid={`magtex-domain-tab-${id}`}
              onClick={() => magneticTexturesStore.setDomain(id, analysisContext)}
            >
              <Icon size={13} />
              {label}
            </button>
          ))}
        </div>

        <button
          type="button"
          className="fm-magtex-btn fm-magtex-btn--primary"
          data-testid="magtex-toolbar-export-pptx"
          onClick={() => {
            magneticTexturesStore.setDomain("report", analysisContext);
            magneticTexturesStore.patchReportConfig({ dialogOpen: true });
          }}
        >
          <Presentation size={13} />
          Export Presentation (.pptx)
        </button>
      </div>

      <TextureSourceControls />
      {(activeDomain === "lattice" || activeDomain === "modes") && <button type="button" className="fm-magtex-btn"
        onClick={() => void captureWorkspaceCanvasBase64().then(c => magneticTexturesStore.setUiCaptures(c))
          .catch(() => magneticTexturesStore.patchState({statusMessage:"Could not capture the workspace view."}))}>
        Capture current view for report
      </button>}

      {statusMessage ? (
        <div
          className="fm-magtex-card"
          role="status"
          data-testid="magtex-status-banner"
          style={{ padding: "var(--fm-space-2) var(--fm-space-3)" }}
        >
          <span>{statusMessage}</span>
        </div>
      ) : null}

      {activeDomain === "core" ? <CoreDomainView /> : null}
      {activeDomain === "lattice" ? <LatticeDomainView /> : null}
      {activeDomain === "waveguide" ? <WaveguideDomainView /> : null}
      {activeDomain === "modes" ? <ModesDomainView /> : null}
      {activeDomain === "report" ? <ReportDomainView /> : null}
    </div>
  );
}

export const magneticTexturesPlugin: AnalyzeModulePlugin = {
  id: "analysis.magnetic-textures",
  label: "Magnetic Textures",
  icon: Orbit,
  order: 58,
  acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
  acceptsDatasetKinds: [
    "core_trajectory",
    "time_trajectory",
    "eigen_spectrum",
    "fmr_spectrum",
    "stft_spectrogram",
    "folder_sweep_map",
    "folder_overlay_bundle",
    "saved_scalar_trace",
  ],
  supportsBatchFolder: true,
  SyncController: MagneticTexturesSyncController,
  LeftPanel: MagneticTexturesLeftPanel,
  CenterWorkspace: MagneticTexturesCenterWorkspace,
  RightToolPanels: MAGNETIC_TEXTURES_RIGHT_TOOL_PANELS,
  spatialCapabilities: {
    supports2D: true,
    supports3D: true,
    supportsCompareAB: true,
    supportsRoiBrushing: true,
    defaultSplitMode: "split-2d",
  },
  commands: [
    {
      id: TOGGLE_LIVE_TEXTURE_TRACKS_COMMAND_ID,
      title: "Show texture tracks",
      shortTitle: "Texture Tracks",
      group: "analysis.magnetic-textures",
      category: "Analyze",
      scope: "workspace",
      isActive: () => liveTextureTracksStore.getSnapshot().visible,
      run: () => {
        liveTextureTracksStore.toggleVisible();
        return { status: "completed" };
      },
    },
    {
      id: CLASSIFY_TOPOLOGICAL_MODES_COMMAND,
      title: "Classify Topological Spin-Texture Modes",
      shortTitle: "Classify Modes",
      group: "analysis.magnetic-textures",
      category: "Analyze",
      scope: "workspace",
      run: async (ctx) => {
        if (!ctx.api) throw new Error("The analysis API is unavailable.");
        await magneticTexturesStore.reclassifyModes(ctx.api, ctx.analysisContext);
        return { status: "completed" };
      },
    },
    {
      id: COMPARE_DOUBLET_COMMAND,
      title: "Compare Gyroscopic Doublet (Mode A vs B)",
      shortTitle: "Compare Doublet",
      group: "analysis.magnetic-textures",
      category: "Analyze",
      scope: "workspace",
      run: (ctx) => {
        magneticTexturesStore.compareDoublet(ctx.analysisContext, 0);
        return { status: "completed" };
      },
    },
    {
      id: FIT_THIELE_COMMAND,
      title: "Fit Generalized Thiele Trajectory Parameters",
      shortTitle: "Fit Thiele",
      group: "analysis.magnetic-textures",
      category: "Analyze",
      scope: "workspace",
      run: async (ctx) => {
        await magneticTexturesStore.fitThiele(ctx.api);
        return { status: "completed" };
      },
    },
    {
      id: COMPUTE_BICOHERENCE_COMMAND,
      title: "Compute Welch 3-Magnon Scattering Bicoherence",
      shortTitle: "3MS Bicoherence",
      group: "analysis.magnetic-textures",
      category: "Analyze",
      scope: "workspace",
      run: async (ctx) => {
        await magneticTexturesStore.computeBicoherence(ctx.api);
        return { status: "completed" };
      },
    },
    {
      id: EXPORT_PPTX_COMMAND,
      title: "Export Topological Excitation Presentation (.pptx)",
      shortTitle: "Export PPTX",
      group: "analysis.magnetic-textures",
      category: "Analyze",
      scope: "workspace",
      run: async (ctx) => {
        magneticTexturesStore.setDomain("report", ctx.analysisContext);
        magneticTexturesStore.patchReportConfig({ dialogOpen: true });
        if (ctx.source === "test" || ctx.api) {
          await magneticTexturesStore.exportPptxReport(ctx.api);
        }
        return { status: "completed" };
      },
    },
  ],
};

export default magneticTexturesPlugin;
