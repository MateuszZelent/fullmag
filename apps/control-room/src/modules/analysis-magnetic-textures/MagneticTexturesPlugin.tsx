"use client";

import { resolveTextureWorkspaceScope } from "./textureWorkspaceScope";

import { useContext, useEffect, useRef, useState, type JSX } from "react";
import { KernelContext } from "@/kernel/KernelContext";
import { textureInteractions } from "@/kernel/resources/textureInteraction";
import { textureStatusMatchesSession, useTextureLiveStatusResource } from "@/kernel/resources/textureResources";
import type { TextureAnalysisJobOperationV2, TextureMonitorSummaryV2 } from "@/kernel/api/apiTypes";
import { useSessionResourceIdentity } from "@/kernel/resources/useSessionStatus";
import { analyzeSessionTabs } from "@/kernel/layout/analyzeSessionTabs";
import { analyzeShellState } from "@/kernel/layout/analyzeShellState";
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
  ANALYZE_VIEWPORT_MODULE_ID,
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
import { TextureJobResourceMonitors } from "./TextureJobResourceMonitors";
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

export function LiveTextureFrameSync(): null {
  const kernel = useContext(KernelContext);
  const analysisContext = useAnalysisContextStore();
  const identity = useSessionResourceIdentity();
  const scope = sessionRequestScopeKey(identity);
  const monitorId = useMagneticTexturesSelector(() => magneticTexturesStore.getLiveMonitorId());
  const subscriptionId = useMagneticTexturesSelector(() => magneticTexturesStore.getLiveSubscriptionId());
  const owned = Boolean(scope && scope === magneticTexturesStore.getLiveScopeKey());
  const status = useTextureLiveStatusResource({ enabled: Boolean(monitorId && subscriptionId && owned) });
  const { refetch } = status;
  const requestedSubscription = useRef<string | null>(null);
  const [reconnected, setReconnected] = useState(0);
  const monitor = owned && status.data && textureStatusMatchesSession(status.data, identity)
    ? status.data.monitors.find(m => m.monitor_id === monitorId && m.subscription_id === subscriptionId)
    : undefined;
  const hasMonitor = Boolean(monitor);
  const lastSequence = monitor?.latest_sequence;
  const latestFrameId = monitor?.latest_frame_id;
  const monitorStatus = monitor?.status;
  const monitorWarnings = monitor?.warnings?.join(" · ") ?? "";
  const statusError = status.error ?? status.refreshError;

  // A new subscription may reuse the monitor ID. Refresh once even when the
  // cached status still describes its previous subscription.
  useEffect(() => {
    if (!subscriptionId || !owned) {
      requestedSubscription.current = null;
      return;
    }
    if (requestedSubscription.current === subscriptionId) return;
    requestedSubscription.current = subscriptionId;
    refetch();
  }, [owned, refetch, subscriptionId]);

  useEffect(() => {
    if (!kernel?.api || !monitorId || !subscriptionId || !scope || !owned) return;
    if (statusError) {
      magneticTexturesStore.failLiveMonitor(subscriptionId, statusError.message);
      return;
    }
    if (monitorStatus === "faulted") {
      magneticTexturesStore.failLiveMonitor(subscriptionId, monitorWarnings || "Texture monitor failed.");
      return;
    }
    if (!hasMonitor || !latestFrameId || lastSequence == null) return;
    magneticTexturesStore.resumeLiveMonitor(subscriptionId);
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
        fetchFrame: async sequence => {
          const frameId = sequence === lastSequence ? latestFrameId : monitorId + "-f" + String(sequence).padStart(6, "0");
          const frame = await api.analysis.textures.liveFrame(monitorId, frameId, {
            sessionScopeKey:scope, signal:controller.signal,
          });
          if (frame.monitor_id !== monitorId || frame.frame_id !== frameId || frame.sequence !== sequence) {
            throw new Error("The returned texture frame does not match the requested monitor and sequence.");
          }
          return frame;
        },
        applyFrame: frame => magneticTexturesStore.acceptLiveFrame(frame, subscriptionId, scope),
      });
      if (!controller.signal.aborted) {
        magneticTexturesStore.restoreLiveSpatialSelection();
        magneticTexturesStore.publishSpatialContext(analysisContext);
      }
    })().catch(error => {
      if (!controller.signal.aborted) magneticTexturesStore.failLiveMonitor(subscriptionId,
        error instanceof Error ? error.message : "Could not recover live frames.");
    });
    return () => controller.abort();
  }, [kernel?.api, monitorId, subscriptionId, scope, owned, hasMonitor,
    latestFrameId, lastSequence, monitorStatus, monitorWarnings, statusError, analysisContext, reconnected]);
  useEffect(() => {
    if (!monitorId || !subscriptionId || !kernel?.bus || !owned) return;
    return kernel.bus.subscribe("session:status-changed", ({status: connectionStatus}) => {
      if (connectionStatus === "connected") {
        // A terminal frame can fail in transit without ever advancing the sequence.
        setReconnected(value => value + 1);
        refetch();
      }
    });
  }, [kernel?.bus, monitorId, subscriptionId, owned, refetch]);
  return null;
}

export function MagneticTexturesSyncController(): JSX.Element | null {
  useAnalysisRunCatalogSync("analysis.magnetic-textures");
  const kernel = useContext(KernelContext);
  const analysisContext = useAnalysisContextStore();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);

  useEffect(() => textureInteractions.subscribe(interaction => {
    magneticTexturesStore.acceptSpatialInteraction(interaction, analysisContext);
  }), [analysisContext]);

  useEffect(() => {
    if (kernel?.api && magneticTexturesStore.getSnapshot().ownerSourceId !== (activeSource?.id ?? null)) {
      void magneticTexturesStore.stopLive(kernel.api).catch(() => undefined);
    }
    magneticTexturesStore.syncSourceOwner(activeSource, analysisContext);
    magneticTexturesStore.restoreLiveSpatialSelection();
    if (kernel?.api && activeSource) {
      void magneticTexturesStore.loadSavedTrackReview(kernel.api);
    }
    magneticTexturesStore.publishSpatialContext(analysisContext);
  }, [activeSource, analysisContext, kernel?.api]);

  return <>
    <TextureJobResourceMonitors observer={magneticTexturesStore.jobObserver} />
    {activeSource?.kind === "active-study" && kernel?.api ? <LiveTextureFrameSync /> : null}
  </>;
}

function TextureSourceControls(): JSX.Element {
  const kernel = useContext(KernelContext);
  const analysisContext = useAnalysisContextStore();
  const source = useAnalysisContextSelector(s => s.activeSource);
  const sessionIdentity = useSessionResourceIdentity({ allowNonLive: true });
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
      if (start) await magneticTexturesStore.startLive(
        kernel.api, objectId, monitorId, authored, sessionRequestScopeKey(sessionIdentity),
      );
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
          // Keep the independent Analyze tab intact and return to the live workspace
          // before publishing a source that requires live session resources.
          analyzeSessionTabs.deactivate();
          analysisContext.setActiveSource({kind:"active-study", id:buildActiveStudySourceId({
            apiBaseUrl:kernel.api.getBaseUrl(),sessionId,sessionScopeKey:scope,runId:"current"}),
            sessionId,runId:"current",status:"partial",label:"Live session " + sessionId});
          analysisContext.setActiveModuleId("analysis.magnetic-textures");
          analyzeShellState.setLeftDrawerView("analyze-module");
          kernel.layout.setActiveViewportMainModule(ANALYZE_VIEWPORT_MODULE_ID);
          kernel.layout.setFocusedSlot("viewport-main");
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
      data-time-count={tracks.reduce((n, track) => Math.max(n, track.points.length), 0)}
      data-latest-time-s={tracks.reduce((t, track) => Math.max(t, track.points.at(-1)?.timeS ?? 0), 0)}
      data-result-id={magneticTexturesStore.getResultId() ?? ""}>
      {tracks.length} measured tracks
    </p>
    <label>Object ID <input value={objectId} onChange={e => { setObjectId(e.target.value); setAuthored(undefined); }} /></label>
    {source?.kind === "active-study" && <>
      <label>Authored monitor <select aria-label="Authored monitor" value={authored?.monitor_id ?? ""} onChange={e => {
        const monitor = liveStatus.data?.monitors.find(m=>m.monitor_id === e.target.value);
        setAuthored(monitor);
        if (monitor) { setMonitorId(monitor.monitor_id); setObjectId(monitor.object_id ?? ""); }
      }}>
        <option value="">Custom subscription</option>
        {(liveStatus.data?.monitors ?? []).filter(m=>Boolean(m.object_id)).map(m=>
          <option key={m.monitor_id} value={m.monitor_id}>{m.name} · {m.object_id}</option>)}
      </select></label>
      <label>Monitor ID <input value={monitorId} onChange={e => { setMonitorId(e.target.value); setAuthored(undefined); }} /></label>
      <button type="button" className="fm-magtex-btn" disabled={!objectId.trim() || !kernel?.api || !sessionIdentity}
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
  const kernel = useContext(KernelContext);
  const canSaveSettings = useMagneticTexturesSelector(() => magneticTexturesStore.canSaveWorkspaceSettings());
  const analysisHistory = useMagneticTexturesSelector(() => magneticTexturesStore.getAnalysisHistory());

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

        {kernel?.api && canSaveSettings && <button type="button" className="fm-magtex-btn" onClick={() => {
          if (kernel?.api) void magneticTexturesStore.saveWorkspaceSettings(kernel.api)
            .catch(error => magneticTexturesStore.patchState({statusMessage:error instanceof Error ? error.message : "Could not save workspace settings."}));
        }}>Save workspace settings</button>}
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
      {kernel?.api && analysisHistory.length > 0 && <details className="fm-magtex-card">
        <summary>Saved analysis recipes ({analysisHistory.length})</summary>
        <p>Recalculate only when the physical source and execution still match.</p>
        <ol>{analysisHistory.map(recipe => <li key={recipe.recordId}>
          {recipe.recordedAt} · {recipe.operation} · {recipe.resultId}{" "}
          <button type="button" className="fm-magtex-btn" disabled={!recipe.parameters} onClick={() => {
            if (kernel?.api) void magneticTexturesStore.replayAnalysisRecipe(kernel.api, recipe.recordId)
              .catch(error => magneticTexturesStore.patchState({statusMessage:error instanceof Error ? error.message : "Could not replay the recipe."}));
          }}>Recalculate</button>
          {!recipe.parameters && <span> Inputs cannot be stored safely. Enter them again.</span>}
        </li>)}</ol>
      </details>}
      {(activeDomain === "lattice" || activeDomain === "modes") && <button type="button" className="fm-magtex-btn"
        disabled={!magneticTexturesStore.getUiCaptureIdentity()}
        onClick={() => {
          const identity = magneticTexturesStore.getUiCaptureIdentity();
          if (!identity) return;
          void captureWorkspaceCanvasBase64().then(c => magneticTexturesStore.setUiCaptures(c, identity))
            .catch(() => magneticTexturesStore.patchState({statusMessage:"Could not capture the workspace view."}));
        }}>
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
      title: "Compute Welch Bicoherence of Track X",
      shortTitle: "Track X Bicoherence",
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
          const scope = ctx.api ? await resolveTextureWorkspaceScope(ctx.api) : null;
          await magneticTexturesStore.exportPptxReport(ctx.api, undefined, undefined, scope);
        }
        return { status: "completed" };
      },
    },
  ],
};

export default magneticTexturesPlugin;
