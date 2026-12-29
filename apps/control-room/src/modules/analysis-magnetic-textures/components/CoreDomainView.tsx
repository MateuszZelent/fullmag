"use client";

import { TextureMeasurementPanel } from "./TextureMeasurementPanel";

import { useCallback, useContext, useState, type CSSProperties, type JSX } from "react";
import { AlertCircle, Download } from "lucide-react";

import { useAnalysisContextStore } from "@/kernel/analysis";
import { KernelContext } from "@/kernel/KernelContext";
import {
  ScientificEChart,
  type ResolvedChartThemePalette,
  type ScientificEChartPointSelectParams,
} from "@/shared/charts/ScientificEChart";

import {
  buildCoreTracksChartOption,
  exportTexturesDatasetToJson,
  exportTracksToCsv,
  triggerBrowserBlobDownload,
} from "../magneticTexturesModel";
import { magneticTexturesStore, useMagneticTexturesSelector } from "../magneticTexturesStore";
import { selectTextureExportData } from "../report/textureDataExport";
import type { CoreDynamicsSeriesId, CoreSubViewId } from "../magneticTexturesTypes";

const CORE_SUB_TABS: readonly { readonly id: CoreSubViewId; readonly label: string }[] = [
  { id: "overview", label: "Overview" },
  { id: "topology", label: "Topology" },
  { id: "tracking", label: "Tracking & Events" },
  { id: "morphology", label: "Morphology" },
  { id: "dynamics", label: "Dynamics" },
];

const CORE_SERIES_TABS: readonly { readonly id: CoreDynamicsSeriesId; readonly label: string }[] = [
  { id: "position", label: "Position x, y (nm)" },
  { id: "trajectory", label: "x–y Trajectory (nm)" },
  { id: "velocity", label: "Velocity vₓ, vᵧ (m/s)" },
  { id: "charge", label: "Topological Charge Q" },
  { id: "radius", label: "Core Radius r_core (nm)" },
  { id: "energy", label: "Core Energy E_core (aJ)" },
];

const TRACK_TABLE_LABELS = {
  "--fm-magtex-label-2": '"Frame"',
  "--fm-magtex-label-3": '"t (ns)"',
  "--fm-magtex-label-4": '"x (nm)"',
  "--fm-magtex-label-5": '"y (nm)"',
  "--fm-magtex-label-6": '"v_x (m/s)"',
  "--fm-magtex-label-7": '"v_y (m/s)"',
  "--fm-magtex-label-8": '"Q_local"',
  "--fm-magtex-label-9": '"r_core (nm)"',
  "--fm-magtex-label-10": '"Quality"',
} as CSSProperties;

const EVENT_TABLE_LABELS = {
  "--fm-magtex-label-2": '"Kind"',
  "--fm-magtex-label-3": '"Status"',
  "--fm-magtex-label-4": '"Window (ns)"',
  "--fm-magtex-label-5": '"Before → After"',
  "--fm-magtex-label-6": '"Confidence"',
  "--fm-magtex-label-7": '"Link Override"',
} as CSSProperties;

export function CoreDomainView(): JSX.Element {
  const analysisContext = useAnalysisContextStore();
  const kernel = useContext(KernelContext);
  const [overrideReason, setOverrideReason] = useState("");
  const [pendingLinks, setPendingLinks] = useState<Record<string,string>>({});
  const coreSubView = useMagneticTexturesSelector((s) => s.coreSubView);
  const coreSeriesView = useMagneticTexturesSelector((s) => s.coreSeriesView);
  const tracks = useMagneticTexturesSelector((s) => s.tracks);
  const events = useMagneticTexturesSelector((s) => s.events);
  const eventLinkOverrides = useMagneticTexturesSelector((s) => s.eventLinkOverrides);
  const reviewHistory = useMagneticTexturesSelector(() => magneticTexturesStore.getReviewHistory());
  const hasSavedTrackReview = useMagneticTexturesSelector((s) => s.hasSavedTrackReview);
  const canSaveSelection = useMagneticTexturesSelector(() => magneticTexturesStore.canSaveTrackSelection());
  const selectedTrackIds = useMagneticTexturesSelector((s) => s.selectedTrackIds);
  const spatialSupport = useMagneticTexturesSelector((s) => s.spatialSupport);
  const ownerSourceId = useMagneticTexturesSelector((s) => s.ownerSourceId);
  const focusedTrackId = useMagneticTexturesSelector((s) => s.focusedTrackId);
  const inspectedFrameIndex = useMagneticTexturesSelector((s) => s.inspectedFrameIndex);
  const hasSavedFieldFrames = useMagneticTexturesSelector((s) => s.hasSavedFieldFrames);
  const sourceDatasetLabel = useMagneticTexturesSelector((s) => s.sourceDatasetLabel);
  const invariants = useMagneticTexturesSelector((s) => s.invariants);
  const provenance = useMagneticTexturesSelector((s) => s.provenance);

  const focusedTrack =
    tracks.find((t) => t.trackId === focusedTrackId) ?? tracks[0] ?? null;

  const optionBuilder = useCallback(
    (palette: ResolvedChartThemePalette) =>
      buildCoreTracksChartOption(tracks, coreSeriesView, selectedTrackIds, palette),
    [coreSeriesView, selectedTrackIds, tracks],
  );

  const handleChartPointSelect = useCallback(
    (params: ScientificEChartPointSelectParams) => {
      const seriesPrefix = params.seriesId?.split(":")[0] ?? null;
      const matchedTrack =
        tracks.find((t) => t.trackId === seriesPrefix)?.trackId ??
        focusedTrack?.trackId ??
        null;
      magneticTexturesStore.selectTrackAndFrame(
        { trackId: matchedTrack, frameIndex: tracks.find(t=>t.trackId === matchedTrack)?.points[params.dataIndex]?.sampleIndex ?? params.dataIndex },
        analysisContext,
      );
    },
    [analysisContext, focusedTrack, tracks],
  );

  const handleExportCsv = () => {
    const selected = selectTextureExportData(tracks, events, selectedTrackIds);
    const csv = exportTracksToCsv(selected.tracks, spatialSupport);
    const blob = new Blob([csv], { type: "text/csv;charset=utf-8" });
    triggerBrowserBlobDownload(blob, "magnetic_texture_tracks_si.csv");
  };

  const handleExportJson = () => {
    const selected = selectTextureExportData(tracks, events, selectedTrackIds);
    const json = exportTexturesDatasetToJson({
      sourceLabel: sourceDatasetLabel, ownerSourceId, spatialSupport,
      resultId:magneticTexturesStore.getResultId(), selectedTrackIds:selected.tracks.map(t=>t.trackId),
      invariants, tracks:selected.tracks, events:selected.events, provenance,
    });
    const blob = new Blob([json], { type: "application/json;charset=utf-8" });
    triggerBrowserBlobDownload(blob, "magnetic_texture_analysis.json");
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: "var(--fm-space-3)" }}>
      <div className="fm-magtex-card__header">
        <div className="fm-magtex-nav" role="tablist" aria-label="Core texture sub-views">
          {CORE_SUB_TABS.map((tab) => (
            <button
              key={tab.id}
              type="button"
              role="tab"
              className="fm-magtex-nav-btn"
              aria-selected={coreSubView === tab.id}
              onClick={() => {
                magneticTexturesStore.setCoreSubView(tab.id);
                if (tab.id === "topology") magneticTexturesStore.setCoreSeriesView("charge");
                if (tab.id === "morphology") magneticTexturesStore.setCoreSeriesView("radius");
                if (tab.id === "dynamics") magneticTexturesStore.setCoreSeriesView("velocity");
              }}
            >
              {tab.label}
            </button>
          ))}
        </div>

        <div style={{ display: "flex", gap: "var(--fm-space-1-5)" }}>
          <button
            type="button"
            className="fm-magtex-btn"
            data-testid="magtex-export-csv"
            disabled={!selectedTrackIds.length}
            onClick={handleExportCsv}
          >
            <Download size={12} />
            Export CSV (SI)
          </button>
          <button
            type="button"
            className="fm-magtex-btn"
            data-testid="magtex-export-json"
            disabled={!selectedTrackIds.length}
            onClick={handleExportJson}
          >
            <Download size={12} />
            Export JSON
          </button>
        </div>
      </div>

      {coreSubView === "dynamics" && <TextureMeasurementPanel kind="energy_polarity" />}
      {!hasSavedFieldFrames ? (
        <div
          className="fm-magtex-card"
          role="status"
          data-testid="magtex-no-field-frames-notice"
          style={{ borderColor: "var(--fm-warning)" }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)" }}>
            <AlertCircle size={15} />
            <span>
              <strong>Magnetization field frame unavailable</strong> — load measured spatial modes
              to inspect field vectors. Available scalar measurements remain accessible.
            </span>
          </div>
        </div>
      ) : null}

      <section className="fm-magtex-card fm-magtex-region" aria-label="Multi-core trajectory chart">
        <div className="fm-magtex-card__header">
          <div>
            <h3 className="fm-magtex-card__title">Multi-Texture Trajectory &amp; Kinematics</h3>
            <p className="fm-magtex-card__subtitle">
              Click any sample point to synchronize the active track and inspected frame across 2D/3D spatial viewers.
            </p>
          </div>
          <div className="fm-magtex-nav" role="group" aria-label="Core observable series">
            {CORE_SERIES_TABS.map((s) => (
              <button
                key={s.id}
                type="button"
                className="fm-magtex-nav-btn"
                aria-pressed={coreSeriesView === s.id}
                onClick={() => magneticTexturesStore.setCoreSeriesView(s.id)}
              >
                {s.label}
              </button>
            ))}
          </div>
        </div>

        <div data-testid="magtex-core-chart">
        <ScientificEChart
          ariaLabel="Magnetic texture core dynamics chart"
          height={270}
          optionBuilder={optionBuilder}
          onPointSelect={handleChartPointSelect}
        />
        </div>
      </section>

      {(coreSubView === "overview" || coreSubView === "tracking") && (
        <section className="fm-magtex-card fm-magtex-region" aria-label="Topological event journal">
          <div className="fm-magtex-card__header">
            <h3 className="fm-magtex-card__title">Topological Event Journal</h3>
            <span className="fm-magtex-pill">{events.length} events</span>
          </div>
          {kernel?.api && canSaveSelection && <button type="button" className="fm-magtex-btn" onClick={() => {
            if (kernel?.api) void magneticTexturesStore.saveTrackSelection(kernel.api)
              .catch(e=>magneticTexturesStore.patchState({statusMessage:e instanceof Error ? e.message : "Could not save this review."}));
          }}>Save track selection</button>}
          {kernel?.api && hasSavedTrackReview && <button type="button" className="fm-magtex-btn" onClick={() => {
            if (kernel?.api) void magneticTexturesStore.restoreSavedTrackReview(kernel.api)
              .catch(e=>magneticTexturesStore.patchState({statusMessage:e instanceof Error ? e.message : "Could not restore the saved review."}));
          }}>Restore saved track review</button>}
          {(canSaveSelection || hasSavedTrackReview || Object.keys(eventLinkOverrides).length > 0) && <button type="button" className="fm-magtex-btn" onClick={() => {
            const script = magneticTexturesStore.getTrackReviewPythonScript();
            if (script) triggerBrowserBlobDownload(new Blob([script], {type:"text/x-python;charset=utf-8"}), "magnetic_texture_track_review.py");
          }}>Export review Python</button>}
          {reviewHistory.length > 0 && <details>
            <summary>Track review history ({reviewHistory.length})</summary>
            <ol>{reviewHistory.map((entry, index) => <li key={index}>
              {entry.atIso} · {entry.action} · {entry.eventId} · {entry.correction.reason}
            </li>)}</ol>
          </details>}
          <label>Override explanation <input value={overrideReason} onChange={e=>setOverrideReason(e.target.value)} /></label>
          {kernel?.api && Object.keys(eventLinkOverrides).length > 0 && <button type="button" className="fm-magtex-btn" onClick={() => {
            if (kernel?.api) void magneticTexturesStore.clearEventOverrides(kernel.api)
              .catch(e=>magneticTexturesStore.patchState({statusMessage:e instanceof Error ? e.message : "Could not restore assignments."}));
          }}>Restore original assignments</button>}
          <div
            className="fm-magtex-table-wrap"
            tabIndex={0}
            role="region"
            aria-labelledby="magtex-events-caption"
          >
            <table className="fm-magtex-table" style={EVENT_TABLE_LABELS}>
              <caption id="magtex-events-caption">
                Birth, annihilation, merged-detection, and PBC seam events with non-destructive track link overrides
              </caption>
              <thead>
                <tr>
                  <th scope="col">Event ID</th>
                  <th scope="col">Kind</th>
                  <th scope="col">Status</th>
                  <th scope="col">Window (ns)</th>
                  <th scope="col">Before → After</th>
                  <th scope="col">Confidence</th>
                  <th scope="col">Link Override</th>
                </tr>
              </thead>
              <tbody>
                {events.map((evt) => {
                  const overrideVal = eventLinkOverrides[evt.event_id] ?? "";
                  return (
                    <tr key={evt.event_id}>
                      <th scope="row">{evt.event_id}</th>
                      <td>{evt.kind}</td>
                      <td>
                        <span
                          className={
                            evt.status === "confirmed"
                              ? "fm-magtex-pill fm-magtex-pill--qualified"
                              : "fm-magtex-pill fm-magtex-pill--diagnostic"
                          }
                        >
                          {evt.status}
                        </span>
                      </td>
                      <td className="fm-magtex-mono">
                        {(evt.t_begin_s * 1e9).toFixed(2)} – {(evt.t_end_s * 1e9).toFixed(2)}
                      </td>
                      <td className="fm-magtex-mono">
                        [{evt.before_ids.join(", ") || "∅"}] → [{evt.after_ids.join(", ") || "∅"}]
                      </td>
                      <td className="fm-magtex-mono">
                        {evt.confidence == null ? "—" : (evt.confidence * 100).toFixed(0) + "%"}
                      </td>
                      <td>
                        <select className="fm-magtex-select" aria-label={`Override track link for ${evt.event_id}`}
                          value={pendingLinks[evt.event_id] ?? overrideVal}
                          onChange={e=>setPendingLinks(p=>({...p,[evt.event_id]:e.target.value}))}>
                          <option value="">Select destination</option>
                          {tracks.map(t=><option key={t.trackId} value={t.trackId}>{t.trackId}</option>)}
                        </select>
                        <button type="button" className="fm-magtex-btn" disabled={!kernel?.api || !overrideReason.trim() || !(pendingLinks[evt.event_id] ?? overrideVal)}
                          onClick={() => {
                            if (!kernel?.api) return;
                            void magneticTexturesStore.overrideEventLink(kernel.api, evt.event_id, pendingLinks[evt.event_id] ?? overrideVal, overrideReason)
                              .catch(e=>magneticTexturesStore.patchState({statusMessage:e instanceof Error ? e.message : "Override failed."}));
                          }}>Apply</button>
                        {kernel?.api && overrideVal && <button type="button" className="fm-magtex-btn" onClick={() => {
                          if (kernel?.api) void magneticTexturesStore.undoEventOverride(kernel.api, evt.event_id)
                            .catch(e=>magneticTexturesStore.patchState({statusMessage:e instanceof Error ? e.message : "Could not undo correction."}));
                        }}>Undo</button>}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </section>
      )}

      {focusedTrack ? (
        <section
          className="fm-magtex-card fm-magtex-region"
          aria-label="Focused track frame samples"
        >
          <div className="fm-magtex-card__header">
            <h3 className="fm-magtex-card__title">
              Samples · {focusedTrack.label} ({focusedTrack.points.length} frames)
            </h3>
            <span className="fm-magtex-pill">
              Active frame #{inspectedFrameIndex}
            </span>
          </div>
          <div
            className="fm-magtex-table-wrap"
            tabIndex={0}
            role="region"
            aria-labelledby="magtex-samples-caption"
          >
            <table className="fm-magtex-table" style={TRACK_TABLE_LABELS}>
              <caption id="magtex-samples-caption">
                Time-resolved core coordinates, null-safe velocities, local topological charge, and morphology
              </caption>
              <thead>
                <tr>
                  <th scope="col">Track</th>
                  <th scope="col">Frame</th>
                  <th scope="col">t (ns)</th>
                  <th scope="col">x (nm)</th>
                  <th scope="col">y (nm)</th>
                  <th scope="col">v_x (m/s)</th>
                  <th scope="col">v_y (m/s)</th>
                  <th scope="col">Q_local</th>
                  <th scope="col">r_core (nm)</th>
                  <th scope="col">Quality</th>
                </tr>
              </thead>
              <tbody>
                {focusedTrack.points.slice(0, 60).map((pt) => {
                  const isSelected = pt.sampleIndex === inspectedFrameIndex;
                  return (
                    <tr
                      key={`${pt.trackId}-${pt.sampleIndex}`}
                      tabIndex={0}
                      data-selected={isSelected ? "true" : "false"}
                      style={{ cursor: "pointer" }}
                      onClick={() =>
                        magneticTexturesStore.selectTrackAndFrame(
                          { trackId: pt.trackId, frameIndex: pt.sampleIndex },
                          analysisContext,
                        )
                      }
                      onKeyDown={(e) => {
                        if (e.key === "Enter" || e.key === " ") {
                          e.preventDefault();
                          magneticTexturesStore.selectTrackAndFrame(
                            { trackId: pt.trackId, frameIndex: pt.sampleIndex },
                            analysisContext,
                          );
                        }
                      }}
                    >
                      <th scope="row">{pt.trackId}</th>
                      <td className="fm-magtex-mono">#{pt.sampleIndex}</td>
                      <td className="fm-magtex-mono">{(pt.timeS * 1e9).toFixed(3)}</td>
                      <td className="fm-magtex-mono">
                        {pt.xM !== null ? (pt.xM * 1e9).toFixed(4) : "—"}
                      </td>
                      <td className="fm-magtex-mono">
                        {pt.yM !== null ? (pt.yM * 1e9).toFixed(4) : "—"}
                      </td>
                      <td className="fm-magtex-mono">
                        {pt.vxMS !== null ? pt.vxMS.toFixed(3) : "null"}
                      </td>
                      <td className="fm-magtex-mono">
                        {pt.vyMS !== null ? pt.vyMS.toFixed(3) : "null"}
                      </td>
                      <td className="fm-magtex-mono">
                        {pt.qLocal !== null ? pt.qLocal.toFixed(3) : "—"}
                      </td>
                      <td className="fm-magtex-mono">
                        {pt.radiusM !== null ? (pt.radiusM * 1e9).toFixed(2) : "—"}
                      </td>
                      <td>{pt.qualityCode}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </section>
      ) : null}
    </div>
  );
}
