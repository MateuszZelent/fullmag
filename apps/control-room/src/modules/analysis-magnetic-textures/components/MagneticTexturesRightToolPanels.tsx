"use client";

import { useContext, type JSX } from "react";
import { Activity, Layers, Presentation, SlidersHorizontal } from "lucide-react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  useAnalysisContextStore,
  type AnalyzeModulePanelProps,
  type AnalyzeRightToolPanelDescriptor,
} from "@/kernel/analysis";
import type { PhasorConvention } from "@/shared/domain/analysis/phasorConventionAdapter";
import type { TopologicalTangentProjection } from "@/shared/domain/analysis/topologicalModes";

import {
  exportTexturesDatasetToJson,
  exportTracksToCsv,
  triggerBrowserBlobDownload,
} from "../magneticTexturesModel";
import { magneticTexturesStore, useMagneticTexturesSelector } from "../magneticTexturesStore";
import { selectTextureExportData } from "../report/textureDataExport";

function parseFiniteNumber(raw: string, fallback: number): number {
  if (raw.trim().length === 0) return fallback;
  const parsed = Number(raw);
  return Number.isFinite(parsed) ? parsed : fallback;
}

function ClassifierRightToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const analysisContext = useAnalysisContextStore();
  const cfg = useMagneticTexturesSelector((s) => s.classifierConfig);

  return (
    <div className="fm-magtex-panel" data-testid="magtex-tool-classifier">
      <section className="fm-magtex-card">
        <h3 className="fm-magtex-card__title">Polar (r, φ) Classifier Parameters</h3>

        <div className="fm-magtex-field-row">
          <label htmlFor="magtex-center-mode">Origin mode</label>
          <select
            id="magtex-center-mode"
            className="fm-magtex-select"
            value={cfg.centerMode}
            onChange={(e) =>
              magneticTexturesStore.patchClassifierConfig({
                centerMode: e.target.value as "auto_core" | "manual",
              })
            }
          >
            <option value="auto_core">Auto equilibrium core center</option>
            <option value="manual">Manual (x₀, y₀)</option>
          </select>
        </div>

        <div className="fm-magtex-field-row">
          <label htmlFor="magtex-projection-select">Tangent projection</label>
          <select
            id="magtex-projection-select"
            className="fm-magtex-select"
            value={cfg.projection}
            onChange={(e) =>
              magneticTexturesStore.patchClassifierConfig({
                projection: e.target.value as TopologicalTangentProjection,
              })
            }
          >
            <option value="tangent_psi">Spherical / stereographic tangent ψ̃</option>
            <option value="mz">Out-of-plane m̃_z</option>
          </select>
        </div>

        <div className="fm-magtex-field-row">
          <label htmlFor="magtex-phasor-select">Phasor convention</label>
          <select
            id="magtex-phasor-select"
            className="fm-magtex-select"
            value={cfg.phasorConvention}
            onChange={(e) =>
              magneticTexturesStore.patchClassifierConfig({
                phasorConvention: e.target.value as PhasorConvention,
              })
            }
          >
            <option value="exp_plus_i_omega_t">exp(+iωt) [m&lt;0 CCW, m&gt;0 CW]</option>
            <option value="exp_minus_i_omega_t">exp(−iωt) [m&gt;0 CCW, m&lt;0 CW]</option>
          </select>
        </div>

        <div className="fm-magtex-field-row">
          <label htmlFor="magtex-rmin-nm">R_min / R_max (nm)</label>
          <div style={{ display: "flex", gap: "var(--fm-space-1)" }}>
            <input
              id="magtex-rmin-nm"
              type="number"
              className="fm-magtex-input"
              style={{ inlineSize: "64px" }}
              value={Number((cfg.rMinM * 1e9).toFixed(1))}
              onChange={(e) => {
                const nm = parseFiniteNumber(e.target.value, cfg.rMinM * 1e9);
                magneticTexturesStore.patchClassifierConfig({
                  rMinM: Math.max(0, nm) * 1e-9,
                });
              }}
            />
            <input
              type="number"
              className="fm-magtex-input"
              style={{ inlineSize: "64px" }}
              aria-label="R_max in nanometers"
              value={Number((cfg.rMaxM * 1e9).toFixed(1))}
              onChange={(e) => {
                const nm = parseFiniteNumber(e.target.value, cfg.rMaxM * 1e9);
                magneticTexturesStore.patchClassifierConfig({
                  rMaxM: Math.max(10, nm) * 1e-9,
                });
              }}
            />
          </div>
        </div>

        <div className="fm-magtex-field-row">
          <label htmlFor="magtex-mmax-input">Max order m_max</label>
          <input
            id="magtex-mmax-input"
            type="number"
            min={2}
            max={16}
            className="fm-magtex-input"
            style={{ inlineSize: "68px" }}
            value={cfg.mMax}
            onChange={(e) => {
              const val = parseFiniteNumber(e.target.value, cfg.mMax);
              magneticTexturesStore.patchClassifierConfig({
                mMax: Math.max(2, Math.min(16, Math.trunc(val))),
              });
            }}
          />
        </div>

        <div className="fm-magtex-field-row">
          <label htmlFor="magtex-grid-nr">Grid (N_r × N_φ)</label>
          <div style={{ display: "flex", gap: "var(--fm-space-1)" }}>
            <input
              id="magtex-grid-nr"
              type="number"
              min={24}
              max={256}
              className="fm-magtex-input"
              style={{ inlineSize: "64px" }}
              value={cfg.nR}
              onChange={(e) => {
                const val = parseFiniteNumber(e.target.value, cfg.nR);
                magneticTexturesStore.patchClassifierConfig({
                  nR: Math.max(24, Math.min(256, Math.trunc(val))),
                });
              }}
            />
            <input
              type="number"
              min={32}
              max={512}
              className="fm-magtex-input"
              style={{ inlineSize: "64px" }}
              aria-label="Azimuthal grid N_phi"
              value={cfg.nPhi}
              onChange={(e) => {
                const val = parseFiniteNumber(e.target.value, cfg.nPhi);
                magneticTexturesStore.patchClassifierConfig({
                  nPhi: Math.max(32, Math.min(512, Math.trunc(val))),
                });
              }}
            />
          </div>
        </div>

        <button
          type="button"
          className="fm-magtex-btn fm-magtex-btn--primary"
          onClick={() => {
            if (kernel?.api) void magneticTexturesStore.reclassifyModes(kernel.api, analysisContext)
              .catch(e=>magneticTexturesStore.patchState({statusMessage:e instanceof Error ? e.message : "Classification failed."}));
          }}
        >
          Reclassify Loaded Modes
        </button>
      </section>
    </div>
  );
}

function DynamicsRightToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const cfg = useMagneticTexturesSelector((s) => s.dynamicsConfig);

  return (
    <div className="fm-magtex-panel" data-testid="magtex-tool-dynamics">
      <section className="fm-magtex-card">
        <h3 className="fm-magtex-card__title">Thiele, Hilbert &amp; 3MS Bicoherence</h3>

        <div className="fm-magtex-field-row">
          <label htmlFor="magtex-savgol-win">Savitzky–Golay window</label>
          <input
            id="magtex-savgol-win"
            type="number"
            min={5}
            max={31}
            step={2}
            className="fm-magtex-input"
            style={{ inlineSize: "68px" }}
            value={cfg.savgolWindow}
            onChange={(e) => {
              const val = parseFiniteNumber(e.target.value, cfg.savgolWindow);
              magneticTexturesStore.patchDynamicsConfig({
                savgolWindow: Math.max(5, Math.trunc(val) | 1),
              });
            }}
          />
        </div>

        <label className="fm-magtex-choice-card">
          <input
            type="checkbox"
            checked={cfg.includeMassTerm}
            onChange={(e) =>
              magneticTexturesStore.patchDynamicsConfig({ includeMassTerm: e.target.checked })
            }
          />
          <span>Include inertial Döring/skyrmion mass term M R̈_c</span>
        </label>

        <div className="fm-magtex-field-row">
          <label htmlFor="magtex-welch-len">Welch 3MS segment length</label>
          <select
            id="magtex-welch-len"
            className="fm-magtex-select"
            value={cfg.welchSegmentLength}
            onChange={(e) => {
              const val = parseFiniteNumber(e.target.value, cfg.welchSegmentLength);
              magneticTexturesStore.patchDynamicsConfig({
                welchSegmentLength: Math.trunc(val),
              });
            }}
          >
            <option value={128}>128 samples</option>
            <option value={256}>256 samples</option>
            <option value={512}>512 samples</option>
          </select>
        </div>

        <div style={{ display: "flex", gap: "var(--fm-space-1-5)", flexWrap: "wrap" }}>
          <button
            type="button"
            className="fm-magtex-btn fm-magtex-btn--primary"
            onClick={() => {
              void magneticTexturesStore.fitThiele(kernel?.api);
            }}
          >
            Fit Thiele
          </button>
          <button
            type="button"
            className="fm-magtex-btn"
            onClick={() => {
              void magneticTexturesStore.computeBicoherence(kernel?.api);
            }}
          >
            Compute 3MS
          </button>
        </div>
      </section>
    </div>
  );
}

function SpatialOverlayRightToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const analysisContext = useAnalysisContextStore();
  const cfg = useMagneticTexturesSelector((s) => s.overlayConfig);

  return (
    <div className="fm-magtex-panel" data-testid="magtex-tool-spatial">
      <section className="fm-magtex-card">
        <h3 className="fm-magtex-card__title">2D / 3D Spatial Texture Overlays</h3>

        <label className="fm-magtex-choice-card">
          <input
            type="checkbox"
            checked={cfg.showCoreOrbit}
            onChange={(e) =>
              magneticTexturesStore.patchOverlayConfig(
                { showCoreOrbit: e.target.checked },
                analysisContext,
              )
            }
          />
          <span>Show gyrotropic core orbit R_c(τ)</span>
        </label>

        <label className="fm-magtex-choice-card">
          <input
            type="checkbox"
            checked={cfg.showDynamicMzZeroContour}
            onChange={(e) =>
              magneticTexturesStore.patchOverlayConfig(
                { showDynamicMzZeroContour: e.target.checked },
                analysisContext,
              )
            }
          />
          <span>Show dynamic m_z(r, τ) = 0 core boundary contour</span>
        </label>

        <label className="fm-magtex-choice-card">
          <input
            type="checkbox"
            checked={cfg.showReferenceRings}
            onChange={(e) =>
              magneticTexturesStore.patchOverlayConfig(
                { showReferenceRings: e.target.checked },
                analysisContext,
              )
            }
          />
          <span>Show r_core and R_max reference rings</span>
        </label>

        <label className="fm-magtex-choice-card">
          <input
            type="checkbox"
            checked={cfg.showVelocityVectors}
            onChange={(e) =>
              magneticTexturesStore.patchOverlayConfig(
                { showVelocityVectors: e.target.checked },
                analysisContext,
              )
            }
          />
          <span>Show instantaneous velocity vectors v(t)</span>
        </label>

        <label className="fm-magtex-choice-card">
          <input
            type="checkbox"
            checked={cfg.enforceNanodisk1To1}
            onChange={(e) =>
              magneticTexturesStore.patchOverlayConfig(
                { enforceNanodisk1To1: e.target.checked },
                analysisContext,
              )
            }
          />
          <span>Enforce strict 1:1 isotropic nanodisk aspect ratio</span>
        </label>
      </section>
    </div>
  );
}

function ExportRightToolPanel(_props: AnalyzeModulePanelProps): JSX.Element {
  const tracks = useMagneticTexturesSelector((s) => s.tracks);
  const events = useMagneticTexturesSelector((s) => s.events);
  const invariants = useMagneticTexturesSelector((s) => s.invariants);
  const provenance = useMagneticTexturesSelector((s) => s.provenance);
  const sourceDatasetLabel = useMagneticTexturesSelector((s) => s.sourceDatasetLabel);
  const selectedTrackIds = useMagneticTexturesSelector((s) => s.selectedTrackIds);
  const spatialSupport = useMagneticTexturesSelector((s) => s.spatialSupport);
  const ownerSourceId = useMagneticTexturesSelector((s) => s.ownerSourceId);
  const selected = selectTextureExportData(tracks, events, selectedTrackIds);

  return (
    <div className="fm-magtex-panel" data-testid="magtex-tool-export">
      <section className="fm-magtex-card">
        <h3 className="fm-magtex-card__title">Scientific Reports &amp; Data Export</h3>
        <button
          type="button"
          className="fm-magtex-btn fm-magtex-btn--primary"
          onClick={() => {
            magneticTexturesStore.patchState({ activeDomain: "report" });
            magneticTexturesStore.patchReportConfig({ dialogOpen: true });
          }}
        >
          Export Presentation (.pptx)…
        </button>
        <button
          type="button"
          className="fm-magtex-btn"
          disabled={!selected.tracks.length}
          onClick={() => {
            const csv = exportTracksToCsv(selected.tracks, spatialSupport);
            triggerBrowserBlobDownload(
              new Blob([csv], { type: "text/csv;charset=utf-8" }),
              "magnetic_texture_tracks_si.csv",
            );
          }}
        >
          Download selected trajectories as SI CSV
        </button>
        <button
          type="button"
          className="fm-magtex-btn"
          disabled={!selected.tracks.length}
          onClick={() => {
            const json = exportTexturesDatasetToJson({
              sourceLabel:sourceDatasetLabel,ownerSourceId,spatialSupport,
              resultId:magneticTexturesStore.getResultId(),selectedTrackIds:selected.tracks.map(t=>t.trackId),
              invariants,tracks:selected.tracks,events:selected.events,provenance,
            });
            triggerBrowserBlobDownload(
              new Blob([json], { type: "application/json;charset=utf-8" }),
              "magnetic_texture_analysis.json",
            );
          }}
        >
          Download Provenance JSON
        </button>
      </section>
    </div>
  );
}

export const MAGNETIC_TEXTURES_RIGHT_TOOL_PANELS: readonly AnalyzeRightToolPanelDescriptor[] = [
  {
    id: "classifier",
    label: "Classifier",
    icon: SlidersHorizontal,
    Component: ClassifierRightToolPanel,
  },
  {
    id: "dynamics",
    label: "Thiele & 3MS",
    icon: Activity,
    Component: DynamicsRightToolPanel,
  },
  {
    id: "spatial",
    label: "Spatial Overlay",
    icon: Layers,
    Component: SpatialOverlayRightToolPanel,
  },
  {
    id: "export",
    label: "Export & PPTX",
    icon: Presentation,
    Component: ExportRightToolPanel,
  },
];
