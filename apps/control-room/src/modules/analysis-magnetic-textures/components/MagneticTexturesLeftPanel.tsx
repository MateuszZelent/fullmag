"use client";

import { useContext, useRef, type ChangeEvent, type JSX } from "react";
import { Eye, FileUp, GitCompare, Orbit, Play, RotateCcw } from "lucide-react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  AnalyzeCalculationRunsShelf,
  useAnalysisContextStore,
  type AnalyzeModulePanelProps,
} from "@/kernel/analysis";
import {
  liveTextureTracksStore,
  TOGGLE_LIVE_TEXTURE_TRACKS_COMMAND_ID,
  useLiveTextureTracksPresentation,
} from "@/kernel/resources/textureResources";
import { SKYRMION_MAX_FILE_BYTES } from "@/shared/domain/analysis/skyrmionReport";

import { maxTextureSampleIndex } from "../textureTimeCursor";
import { magneticTexturesStore, useMagneticTexturesSelector } from "../magneticTexturesStore";

function formatTrustBadge(trust: "qualified" | "diagnostic" | "unavailable"): {
  readonly label: "Qualified" | "Diagnostic" | "Unavailable";
  readonly className: string;
} {
  if (trust === "qualified") {
    return { label: "Qualified", className: "fm-magtex-pill fm-magtex-pill--qualified" };
  }
  if (trust === "diagnostic") {
    return { label: "Diagnostic", className: "fm-magtex-pill fm-magtex-pill--diagnostic" };
  }
  return { label: "Unavailable", className: "fm-magtex-pill fm-magtex-pill--unavailable" };
}

function formatHelicityLabel(
  helicityRad: number | null,
  textureClass: string,
): string {
  if (helicityRad === null) return "Unavailable";
  const deg = `${((helicityRad * 180) / Math.PI).toFixed(0)}°`;
  return `${deg} (${textureClass})`;
}

export function MagneticTexturesLeftPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const analysisContext = useAnalysisContextStore();
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const invariants = useMagneticTexturesSelector((s) => s.invariants);
  const followMode = useMagneticTexturesSelector((s) => s.followMode);
  const inspectedFrameIndex = useMagneticTexturesSelector((s) => s.inspectedFrameIndex);
  const tracks = useMagneticTexturesSelector((s) => s.tracks);
  const selectedTrackIds = useMagneticTexturesSelector((s) => s.selectedTrackIds);
  const selectedTrackIdSet = new Set(selectedTrackIds);
  const focusedTrackId = useMagneticTexturesSelector((s) => s.focusedTrackId);
  const trackFilterQuery = useMagneticTexturesSelector((s) => s.trackFilterQuery);
  const filterNr = useMagneticTexturesSelector((s) => s.filterNr);
  const filterM = useMagneticTexturesSelector((s) => s.filterM);
  const filterNz = useMagneticTexturesSelector((s) => s.filterNz);
  const purityThreshold = useMagneticTexturesSelector((s) => s.classifierConfig.purityThreshold);
  const doublets = useMagneticTexturesSelector((s) => s.doublets);
  const sourceDatasetLabel = useMagneticTexturesSelector((s) => s.sourceDatasetLabel);
  const liveTracksVisible = useLiveTextureTracksPresentation().visible;

  const maxFrameIdx = maxTextureSampleIndex(tracks);
  const focusedTrack = tracks.find(t => t.trackId === focusedTrackId);
  const activeTimeS = focusedTrack?.points.find(p => p.sampleIndex === inspectedFrameIndex)?.timeS ?? null;
  const trustBadge = formatTrustBadge(invariants.trust);

  const filteredTracks = tracks.filter((t) => {
    const q = trackFilterQuery.trim().toLowerCase();
    if (!q) return true;
    return (
      t.trackId.toLowerCase().includes(q) ||
      t.label.toLowerCase().includes(q) ||
      t.textureClass.toLowerCase().includes(q)
    );
  });

  const handleToggleLiveTracks = () => {
    if (kernel?.commands) {
      void kernel.commands.execute(TOGGLE_LIVE_TEXTURE_TRACKS_COMMAND_ID, {
        source: "inspector",
      });
    } else {
      liveTextureTracksStore.toggleVisible();
    }
  };

  const handleSkyrmionFileImport = async (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    if (file.size > SKYRMION_MAX_FILE_BYTES) {
      magneticTexturesStore.patchState({
        statusMessage: `File exceeds ${(SKYRMION_MAX_FILE_BYTES / (1024 * 1024)).toFixed(0)} MiB portable report limit.`,
      });
      return;
    }
    try {
      const text = await file.text();
      if (kernel?.api) await magneticTexturesStore.stopLive(kernel.api);
      magneticTexturesStore.loadSkyrmionReportText(text, analysisContext);
    } catch (err) {
      magneticTexturesStore.patchState({
        statusMessage: err instanceof Error ? err.message : "Invalid skyrmion JSON report.",
      });
    }
  };

  return (
    <div className="fm-magtex-panel" data-testid="magnetic-textures-left-panel">
      <AnalyzeCalculationRunsShelf
        moduleId="analysis.magnetic-textures"
        title="Texture & Trajectory Sources"
      />

      <section className="fm-magtex-card" aria-label="Portable skyrmion & dataset controls">
        <div className="fm-magtex-card__header">
          <h3 className="fm-magtex-card__title">Active Source</h3>
          <button
            type="button"
            className="fm-magtex-btn"
            onClick={() => {
              if (kernel?.api) void magneticTexturesStore.stopLive(kernel.api).catch(()=>undefined);
              magneticTexturesStore.resetToDefault();
              magneticTexturesStore.publishSpatialContext(analysisContext);
            }}
            title="Clear the current analysis measurements"
          >
            <RotateCcw size={12} />
            Reset
          </button>
        </div>
        <p className="fm-magtex-card__subtitle" data-testid="magtex-source-label">
          {sourceDatasetLabel}
        </p>
        <div style={{ display: "flex", flexWrap: "wrap", gap: "var(--fm-space-1-5)" }}>
          <button
            type="button"
            className="fm-magtex-btn"
            data-testid="magtex-load-fege-sample"
            onClick={() => {
              if (kernel?.api) void magneticTexturesStore.stopLive(kernel.api).catch(()=>undefined);
              magneticTexturesStore.loadReferenceFeGeSkyrmionSample(analysisContext);
            }}
          >
            <Orbit size={12} />
            Load FeGe (.skyrmion.json)
          </button>
          <button
            type="button"
            className="fm-magtex-btn"
            onClick={() => fileInputRef.current?.click()}
          >
            <FileUp size={12} />
            Import JSON
          </button>
          <input
            ref={fileInputRef}
            type="file"
            accept=".json,application/json"
            style={{ display: "none" }}
            onChange={(e) => {
              void handleSkyrmionFileImport(e);
            }}
          />
        </div>
      </section>

      <section
        className="fm-magtex-card"
        aria-label="Equilibrium topological invariants"
        data-testid="magtex-invariants-strip"
      >
        <div className="fm-magtex-card__header">
          <h3 className="fm-magtex-card__title">Topological Invariants</h3>
          <span className={trustBadge.className} data-testid="magtex-q-trust-pill">
            {trustBadge.label}
          </span>
        </div>
        <div className="fm-magtex-invariants">
          <span className="fm-magtex-invariant-item" title="Berg–Lüscher topological charge Q">
            <span className="fm-magtex-sym">Q</span>
            <span className="fm-magtex-num">
              {invariants.q !== null ? invariants.q.toFixed(3) : "—"}
            </span>
          </span>
          <span className="fm-magtex-invariant-item" title="Core polarity P">
            <span className="fm-magtex-sym">P</span>
            <span className="fm-magtex-num">
              {invariants.p !== null ? (invariants.p > 0 ? "+1" : "−1") : "—"}
            </span>
          </span>
          <span className="fm-magtex-invariant-item" title="Vortex circulation C">
            <span className="fm-magtex-sym">C</span>
            <span className="fm-magtex-num">
              {invariants.c !== null ? (invariants.c > 0 ? "+1" : invariants.c < 0 ? "−1" : "0") : "—"}
            </span>
          </span>
          <span className="fm-magtex-invariant-item" title="Azimuthal winding number W">
            <span className="fm-magtex-sym">W</span>
            <span className="fm-magtex-num">
              {invariants.w !== null ? String(invariants.w) : "—"}
            </span>
          </span>
          <span className="fm-magtex-invariant-item" title="Helicity angle γ_hel">
            <span className="fm-magtex-sym">γ_hel</span>
            <span className="fm-magtex-num">
              {formatHelicityLabel(invariants.helicityRad, invariants.textureClass)}
            </span>
          </span>
          <span className="fm-magtex-invariant-item" title="Characteristic core radius r_core">
            <span className="fm-magtex-sym">r_core</span>
            <span className="fm-magtex-num">
              {invariants.coreRadiusM !== null
                ? `${(invariants.coreRadiusM * 1e9).toFixed(1)} nm`
                : "—"}
            </span>
          </span>
          <span className="fm-magtex-invariant-item" title="Local core energy E_core">
            <span className="fm-magtex-sym">E_core</span>
            <span className="fm-magtex-num">
              {invariants.coreLocalEnergyJ !== null
                ? `${(invariants.coreLocalEnergyJ * 1e18).toFixed(2)} aJ`
                : "—"}
            </span>
          </span>
        </div>
      </section>

      <section className="fm-magtex-card" aria-label="Live tracking and frame playback">
        <div className="fm-magtex-card__header">
          <h3 className="fm-magtex-card__title">Live &amp; Frame Cursor</h3>
          <button
            type="button"
            className="fm-magtex-btn"
            aria-pressed={liveTracksVisible}
            data-testid="magtex-toggle-live-tracks"
            onClick={handleToggleLiveTracks}
          >
            <Eye size={12} />
            Show texture tracks
          </button>
        </div>

        <div className="fm-magtex-nav" role="group" aria-label="Playback follow mode">
          <button
            type="button"
            className="fm-magtex-nav-btn"
            aria-pressed={followMode === "follow_live"}
            onClick={() => magneticTexturesStore.setFollowMode("follow_live", analysisContext)}
          >
            <Play size={11} />
            Follow live
          </button>
          <button
            type="button"
            className="fm-magtex-nav-btn"
            aria-pressed={followMode === "inspect_frame"}
            onClick={() => magneticTexturesStore.setFollowMode("inspect_frame", analysisContext)}
          >
            Inspect frame
          </button>
        </div>

        <div className="fm-magtex-field-row">
          <label htmlFor="magtex-frame-slider">
            Frame <span className="fm-magtex-mono">#{inspectedFrameIndex}</span>
            {activeTimeS !== null ? (
              <span className="fm-magtex-mono"> ({(activeTimeS * 1e9).toFixed(2)} ns)</span>
            ) : null}
          </label>
          <input
            id="magtex-frame-slider"
            type="range"
            min={0}
            max={maxFrameIdx}
            value={Math.min(maxFrameIdx, inspectedFrameIndex)}
            aria-label="Inspect trajectory frame index"
            onChange={(e) =>
              magneticTexturesStore.selectTrackAndFrame(
                { frameIndex: Number(e.target.value) },
                analysisContext,
              )
            }
          />
        </div>
      </section>

      <section className="fm-magtex-card" aria-label="Track and quantum number filter">
        <h3 className="fm-magtex-card__title">Track &amp; Quantum Filter</h3>
        <input
          type="search"
          className="fm-magtex-input"
          placeholder="Filter track_id or texture class…"
          aria-label="Filter tracks"
          value={trackFilterQuery}
          onChange={(e) => magneticTexturesStore.setTrackFilterQuery(e.target.value)}
        />

        <div style={{ display: "flex", flexDirection: "column", gap: "var(--fm-space-1)" }}>
          {filteredTracks.map((track) => {
            const checked = selectedTrackIdSet.has(track.trackId);
            const focused = focusedTrackId === track.trackId;
            const latest = track.points.find(p => p.sampleIndex === inspectedFrameIndex);
            const glyph = latest?.polarity === 1 ? "+" : latest?.polarity === -1 ? "×" : "○";
            return (
              <label
                key={track.trackId}
                className="fm-magtex-choice-card"
                data-selected={focused ? "true" : "false"}
              >
                <input
                  type="checkbox"
                  checked={checked}
                  onChange={() =>
                    magneticTexturesStore.toggleTrackSelection(track.trackId, analysisContext)
                  }
                />
                <div style={{ display: "flex", justifyContent: "space-between", gap: "var(--fm-space-2)" }}>
                  <span className="fm-magtex-mono">
                    [{glyph}] {track.label}
                  </span>
                  <span className="fm-magtex-pill">{track.textureClass}</span>
                </div>
              </label>
            );
          })}
        </div>

        <div className="fm-magtex-field-row">
          <label htmlFor="magtex-filter-nr">
            Quantum <span className="fm-magtex-mono">(n_r, m, n_z)</span>
          </label>
          <div style={{ display: "flex", gap: "var(--fm-space-1)" }}>
            <input
              id="magtex-filter-nr"
              type="number"
              className="fm-magtex-input"
              style={{ inlineSize: "52px" }}
              placeholder="n_r"
              aria-label="Filter radial quantum number n_r"
              value={filterNr ?? ""}
              onChange={(e) =>
                magneticTexturesStore.setQuantumFilter({
                  filterNr: e.target.value === "" ? null : Number(e.target.value),
                })
              }
            />
            <input
              type="number"
              className="fm-magtex-input"
              style={{ inlineSize: "52px" }}
              placeholder="m"
              aria-label="Filter azimuthal quantum number m"
              value={filterM ?? ""}
              onChange={(e) =>
                magneticTexturesStore.setQuantumFilter({
                  filterM: e.target.value === "" ? null : Number(e.target.value),
                })
              }
            />
            <input
              type="number"
              className="fm-magtex-input"
              style={{ inlineSize: "52px" }}
              placeholder="n_z"
              aria-label="Filter thickness quantum number n_z"
              value={filterNz ?? ""}
              onChange={(e) =>
                magneticTexturesStore.setQuantumFilter({
                  filterNz: e.target.value === "" ? null : Number(e.target.value),
                })
              }
            />
          </div>
        </div>

        <div className="fm-magtex-field-row">
          <label htmlFor="magtex-purity-min">
            Purity <span className="fm-magtex-sym">Π_min</span> ={" "}
            <span className="fm-magtex-mono">{purityThreshold.toFixed(2)}</span>
          </label>
          <input
            id="magtex-purity-min"
            type="range"
            min={0.3}
            max={0.95}
            step={0.05}
            value={purityThreshold}
            onChange={(e) =>
              magneticTexturesStore.patchClassifierConfig({
                purityThreshold: Number(e.target.value),
              })
            }
          />
        </div>
      </section>

      {doublets.length > 0 ? (
        <section className="fm-magtex-card" aria-label="Gyroscopic doublets">
          <h3 className="fm-magtex-card__title">Gyroscopic Doublets</h3>
          {doublets.map((d, idx) => (
            <div key={`${d.nR}-${d.absM}`} className="fm-magtex-field-row">
              <span className="fm-magtex-mono">
                (n_r={d.nR}, |m|={d.absM}) Δf={(d.splittingHz * 1e-6).toFixed(0)} MHz
              </span>
              <button
                type="button"
                className="fm-magtex-btn fm-magtex-btn--primary"
                data-testid={`magtex-compare-doublet-${idx}`}
                onClick={() => magneticTexturesStore.compareDoublet(analysisContext, idx)}
              >
                <GitCompare size={12} />
                Mode A vs B
              </button>
            </div>
          ))}
        </section>
      ) : null}
    </div>
  );
}
