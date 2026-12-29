"use client";

import { TextureMeasurementPanel } from "./TextureMeasurementPanel";
import { bicoherenceSignalLabel, measurementRecord } from "../textureDomainMeasurements";
import { RecordedTextureModesPanel } from "./RecordedTextureModesPanel";
import { DrivenTextureEvidencePanel } from "./DrivenTextureEvidencePanel";

import {
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type JSX,
  type MouseEvent,
} from "react";
import type { EChartsOption } from "echarts";
import { Download, GitCompare, RefreshCw, Sparkles } from "lucide-react";

import { KernelContext } from "@/kernel/KernelContext";
import { useAnalysisContextStore } from "@/kernel/analysis";
import {
  resolveScientificChartPalette,
  ScientificEChart,
  type ResolvedChartThemePalette,
  type ScientificEChartPointSelectParams,
} from "@/shared/charts/ScientificEChart";
import { useThemeRevision } from "@/shared/charts/useThemeRevision";
import type { ModeScalarRepresentation } from "@/shared/domain/analysis/modeDiagnostics";
import {
  evaluatePolarCanvasScalarGrid,
  type ClassifiedTopologicalMode,
} from "@/shared/domain/analysis/topologicalModes";

import {
  buildAzimuthalWeightsChartOption,
  buildCircularDichroismAndFrcChartOption,
  buildDrivenSusceptibilityChartOption,
  buildMultipletDispersionChartOption,
  buildRadialHarmonicProfileChartOption,
  triggerBrowserBlobDownload,
} from "../magneticTexturesModel";
import { magneticTexturesStore, useMagneticTexturesSelector } from "../magneticTexturesStore";
import { isGyrotropicCandidate } from "../textureBatchAnalysis";
import { threeMagnonChannelLabel } from "../magneticTexturesData";
import type { DrivenAntennaFilterId, ModesRegimeTabId } from "../magneticTexturesTypes";

const POLAR_REPS: readonly { readonly id: ModeScalarRepresentation; readonly label: string }[] = [
  { id: "amplitude", label: "|m̃| Amplitude" },
  { id: "phase", label: "arg(ψ̃) Masked Phase" },
  { id: "phasor", label: "Re[ψ̃ e^(±iτ)] Phasor" },
  { id: "chirality", label: "Stokes s₃ Chirality" },
];

const REGIME_TABS: readonly { readonly id: ModesRegimeTabId; readonly label: string }[] = [
  { id: "eigensolve", label: "Mode Profiles & RF Selection Rules" },
  { id: "driven", label: "Frequency-Driven & Circular Dichroism" },
  { id: "nonlinear", label: "Nonlinear, Thiele, 3MS Bicoherence & Floquet" },
];

const ANTENNA_FILTERS: readonly { readonly id: DrivenAntennaFilterId; readonly label: string }[] = [
  { id: "all", label: "All drives" },
  { id: "h_minus", label: "h₋ (CCW)" },
  { id: "h_plus", label: "h₊ (CW)" },
  { id: "h_z", label: "h_z (Breathing)" },
  { id: "h_x", label: "h_x (Linear)" },
  { id: "h_y", label: "h_y (Linear)" },
];

const MODE_TABLE_LABELS = {
  "--fm-magtex-label-2": '"f (GHz)"',
  "--fm-magtex-label-3": '"(n_r, m, n_z)"',
  "--fm-magtex-label-4": '"Family"',
  "--fm-magtex-label-5": '"Π_m"',
  "--fm-magtex-label-6": '"A_rot"',
  "--fm-magtex-label-7": '"Sense"',
  "--fm-magtex-label-8": '"η_x / η_z"',
  "--fm-magtex-label-9": '"Status"',
} as CSSProperties;

const BICOHERENCE_TABLE_LABELS = {
  "--fm-magtex-label-2": '"f₁ + f₂ (GHz)"',
  "--fm-magtex-label-3": '"m_p → m₁ + m₂"',
  "--fm-magtex-label-4": '"b² peak"',
  "--fm-magtex-label-5": '"Δf residual"',
  "--fm-magtex-label-6": '"Common-drive guard"',
} as CSSProperties;

function modeSourceLabel(mode: ClassifiedTopologicalMode): string {
  switch (mode.sourceKind) {
    case "modal_eigen": return "Eigenmode";
    case "driven_response": return "Driven response";
    case "spatial_fft": return "Spatial FFT";
    case "phase_reconstruction": return "Phase reconstruction";
    default: return "Source unspecified";
  }
}

function formatModeFamilyLabel(mode: ClassifiedTopologicalMode): string {
  if (mode.classificationStatus !== "classified") return "Hybrid / Multi-harmonic";
  if (mode.m === 0) return mode.nR === 0 ? "Fundamental Breathing" : `Radial Breathing (n_r=${mode.nR})`;
  if (isGyrotropicCandidate(mode)) return `Gyrotropic candidate (${mode.rotarySense.toUpperCase()})`;
  return `Azimuthal |m|=${Math.abs(mode.m)} (${mode.rotarySense.toUpperCase()})`;
}

/** Pure mathematical [0..255] byte LUTs for Viridis, cyclic Twilight, and diverging RdBu (zero hex/rgb literals). */
function sampleColormapBytes(
  kind: "inferno" | "twilight" | "rdbu",
  value: number,
  maxAbs: number,
  maskAlpha = 1,
): readonly [number, number, number, number] {
  if (!Number.isFinite(value)) return [24, 24, 36, 95];

  if (kind === "twilight") {
    // Cyclic twilight-inspired smooth phase wheel on [-pi, pi] with amplitude mask
    const u = ((value + Math.PI) / (2 * Math.PI) + 1) % 1;
    const angle = 2 * Math.PI * u;
    const r = Math.round(30 + maskAlpha * (115 + 95 * Math.cos(angle - 0.65)));
    const g = Math.round(30 + maskAlpha * (95 + 85 * Math.cos(angle - 2.35)));
    const b = Math.round(44 + maskAlpha * (121 + 80 * Math.cos(angle + 0.85)));
    return [
      Math.max(0, Math.min(255, r)),
      Math.max(0, Math.min(255, g)),
      Math.max(0, Math.min(255, b)),
      255,
    ];
  }

  if (kind === "rdbu") {
    const scale = maxAbs > 1e-20 ? Math.max(-1, Math.min(1, value / maxAbs)) : 0;
    if (scale >= 0) {
      const t = scale;
      return [
        Math.round(240 - 25 * t),
        Math.round(240 - 155 * t),
        Math.round(244 - 160 * t),
        255,
      ];
    }
    const t = -scale;
    return [
      Math.round(240 - 165 * t),
      Math.round(240 - 115 * t),
      Math.round(244 - 15 * t),
      255,
    ];
  }

  // Sequential perceptually monotonic ramp on [0, 1]
  const t = maxAbs > 1e-20 ? Math.max(0, Math.min(1, value / maxAbs)) : 0;
  const r = Math.round(68 + 185 * Math.pow(t, 1.55));
  const g = Math.round(12 + 215 * Math.pow(t, 0.88));
  const b = Math.round(84 + 90 * Math.sin(Math.PI * Math.min(0.86, t)) - 45 * t * t);
  return [
    Math.max(0, Math.min(255, r)),
    Math.max(0, Math.min(255, g)),
    Math.max(0, Math.min(255, b)),
    255,
  ];
}

function formatMeasured(value: number | null | undefined, digits: number): string {
  return typeof value === "number" && Number.isFinite(value) ? value.toExponential(digits) : "—";
}

export function ModesDomainView(): JSX.Element {
  const kernel = useContext(KernelContext);
  const analysisContext = useAnalysisContextStore();
  const themeRevision = useThemeRevision();

  const polarMap = useMagneticTexturesSelector((s) => s.polarMap);
  const polarRepresentation = useMagneticTexturesSelector((s) => s.polarRepresentation);
  const chiralityAvailable = !!polarMap && polarMap.stokesS3.some(Number.isFinite);
  const visiblePolarRepresentation = polarRepresentation === "chirality" && !chiralityAvailable
    ? "phase" : polarRepresentation;
  const classifiedModes = useMagneticTexturesSelector((s) => s.classifiedModes);
  const selectedModeId = useMagneticTexturesSelector((s) => s.selectedModeId);
  const filterNr = useMagneticTexturesSelector((s) => s.filterNr);
  const filterM = useMagneticTexturesSelector((s) => s.filterM);
  const filterNz = useMagneticTexturesSelector((s) => s.filterNz);
  const classifierConfig = useMagneticTexturesSelector((s) => s.classifierConfig);
  const modesRegimeTab = useMagneticTexturesSelector((s) => s.modesRegimeTab);
  const antennaFilter = useMagneticTexturesSelector((s) => s.antennaFilter);
  const spectroscopy = useMagneticTexturesSelector((s) => s.spectroscopy);
  const measuredSignal = useMagneticTexturesSelector((s) =>
    measurementRecord(s.measurementResults.bicoherence?.summary.bicoherence_evidence).signal_kind);
  const invariants = useMagneticTexturesSelector((s) => s.invariants);

  const phaseClock = kernel?.analysisFieldOverlay?.phaseClock ?? null;
  const clockPhaseRad = useSyncExternalStore(
    useCallback((cb) => (phaseClock ? phaseClock.subscribe(cb) : () => {}), [phaseClock]),
    () => phaseClock?.getLivePhaseRad() ?? null,
    () => null,
  );
  const [manualPhaseRad, setManualPhaseRad] = useState(0);
  const effectivePhaseRad = clockPhaseRad ?? manualPhaseRad;

  const polarCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const bicoherenceCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const dragStartYRef = useRef<number | null>(null);
  const [polarHoverReadout, setPolarHoverReadout] = useState<string | null>(null);

  const filteredModes = useMemo(
    () =>
      classifiedModes.filter((m) => {
        if (filterNr !== null && m.nR !== filterNr) return false;
        if (filterM !== null && m.m !== filterM) return false;
        if (filterNz !== null && (m.nZ ?? 0) !== filterNz) return false;
        return true;
      }),
    [classifiedModes, filterM, filterNr, filterNz],
  );

  const selectedMode =
    classifiedModes.find((m) => m.modeId === selectedModeId) ??
    filteredModes[0] ??
    classifiedModes[0] ??
    null;

  // Render Polar (r, phi) Unwrapped Canvas2D Map
  useEffect(() => {
    const canvas = polarCanvasRef.current;
    if (!canvas || !polarMap) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const palette = resolveScientificChartPalette(canvas);
    const evaluated = evaluatePolarCanvasScalarGrid(
      polarMap,
      visiblePolarRepresentation,
      effectivePhaseRad,
      classifierConfig.phasorConvention,
    );

    const { nR, nPhi } = polarMap;
    const w = canvas.width;
    const h = canvas.height;
    const img = ctx.createImageData(w, h);
    const maxAbs = Math.max(Math.abs(evaluated.min), Math.abs(evaluated.max), 1e-20);

    for (let py = 0; py < h; py += 1) {
      // Top of canvas = r_max, bottom = r_min
      const ir = Math.min(
        nR - 1,
        Math.max(0, Math.floor(((h - 1 - py) / Math.max(1, h - 1)) * (nR - 1))),
      );
      for (let px = 0; px < w; px += 1) {
        const ip = Math.min(
          nPhi - 1,
          Math.max(0, Math.floor((px / Math.max(1, w - 1)) * (nPhi - 1))),
        );
        const flatIdx = ip * nR + ir;
        const val = evaluated.values[flatIdx] ?? Number.NaN;
        const mask = evaluated.amplitudeMask[flatIdx] ?? 1;
        const [r, g, b, a] = sampleColormapBytes(
          evaluated.recommendedColormap,
          val,
          maxAbs,
          mask,
        );
        const dst = (py * w + px) * 4;
        img.data[dst] = r;
        img.data[dst + 1] = g;
        img.data[dst + 2] = b;
        img.data[dst + 3] = a;
      }
    }
    ctx.putImageData(img, 0, 0);

    // Draw dashed horizontal lines for r_core and radial node radii r_1..r_{n_r}
    const rMin = polarMap.rMinM;
    const rMax = Math.max(rMin + 1e-12, polarMap.rMaxM);
    const rToPy = (rM: number) =>
      h - 1 - ((rM - rMin) / (rMax - rMin)) * (h - 1);

    ctx.save();
    ctx.setLineDash([5, 4]);
    ctx.lineWidth = 1.4;
    if (invariants.coreRadiusM !== null && invariants.coreRadiusM <= rMax) {
      const pyCore = rToPy(invariants.coreRadiusM);
      ctx.strokeStyle = palette.warning;
      ctx.beginPath();
      ctx.moveTo(0, pyCore);
      ctx.lineTo(w, pyCore);
      ctx.stroke();
      ctx.fillStyle = palette.warning;
      ctx.font = `600 10px ${palette.monoFontFamily}`;
      ctx.fillText("r_core", 6, Math.max(12, pyCore - 4));
    }

    if (selectedMode) {
      ctx.strokeStyle = palette.info;
      selectedMode.radialNodesM.forEach((rNode, idx) => {
        const pyNode = rToPy(rNode);
        ctx.beginPath();
        ctx.moveTo(0, pyNode);
        ctx.lineTo(w, pyNode);
        ctx.stroke();
        ctx.fillStyle = palette.info;
        ctx.font = `600 10px ${palette.monoFontFamily}`;
        ctx.fillText(`r_${idx + 1}`, w - 32, Math.max(12, pyNode - 4));
      });
    }
    ctx.restore();
  }, [
    classifierConfig.phasorConvention,
    effectivePhaseRad,
    invariants.coreRadiusM,
    polarMap,
    visiblePolarRepresentation,
    selectedMode,
    themeRevision,
  ]);

  // Render 2D Welch 3MS Bicoherence Heatmap Canvas2D
  useEffect(() => {
    if (modesRegimeTab !== "nonlinear") return;
    const canvas = bicoherenceCanvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const palette = resolveScientificChartPalette(canvas);
    const bic = spectroscopy.bicoherence;
    const nB = bic.f_axis_hz.length;
    if (nB === 0) return;

    const w = canvas.width;
    const h = canvas.height;
    const img = ctx.createImageData(w, h);
    for (let py = 0; py < h; py += 1) {
      const i2 = Math.min(nB - 1, Math.max(0, Math.floor(((h - 1 - py) / Math.max(1, h - 1)) * nB)));
      for (let px = 0; px < w; px += 1) {
        const i1 = Math.min(nB - 1, Math.max(0, Math.floor((px / Math.max(1, w - 1)) * nB)));
        const val = bic.bicoherence_sq[i1 * nB + i2] ?? 0;
        const [r, g, b, a] = sampleColormapBytes("inferno", val, 1.0);
        const dst = (py * w + px) * 4;
        img.data[dst] = r;
        img.data[dst + 1] = g;
        img.data[dst + 2] = b;
        img.data[dst + 3] = a;
      }
    }
    ctx.putImageData(img, 0, 0);

    // Highlight 95% significance peaks
    ctx.save();
    ctx.strokeStyle = palette.danger;
    ctx.lineWidth = 1.6;
    const fMin = bic.f_axis_hz[0] ?? 0;
    const fMax = Math.max(fMin + 1, bic.f_axis_hz[nB - 1] ?? 1);
    for (const ch of bic.detected_channels) {
      const cx = ((ch.f_1_hz - fMin) / (fMax - fMin)) * w;
      const cy = h - ((ch.f_2_hz - fMin) / (fMax - fMin)) * h;
      ctx.beginPath();
      ctx.arc(cx, cy, 8, 0, Math.PI * 2);
      ctx.stroke();
    }
    ctx.restore();
  }, [modesRegimeTab, spectroscopy.bicoherence, themeRevision]);

  const handlePolarMouseMove = (event: MouseEvent<HTMLCanvasElement>) => {
    const canvas = polarCanvasRef.current;
    if (!canvas || !polarMap) return;
    const rect = canvas.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    const uFrac = Math.max(0, Math.min(1, (event.clientX - rect.left) / rect.width));
    const vFrac = Math.max(0, Math.min(1, 1 - (event.clientY - rect.top) / rect.height));
    const ip = Math.min(polarMap.nPhi - 1, Math.floor(uFrac * polarMap.nPhi));
    const ir = Math.min(polarMap.nR - 1, Math.floor(vFrac * polarMap.nR));
    const phi = polarMap.phiRad[ip] ?? 0;
    const r = polarMap.radiiM[ir] ?? 0;
    const x = polarMap.centerXyM[0] + r * Math.cos(phi);
    const y = polarMap.centerXyM[1] + r * Math.sin(phi);
    const amp = polarMap.vectorAmplitude[ip * polarMap.nR + ir] ?? 0;
    setPolarHoverReadout(
      `r = ${(r * 1e9).toFixed(1)} nm, φ = ${((phi * 180) / Math.PI).toFixed(0)}°, x = ${(x * 1e9).toFixed(1)} nm, y = ${(y * 1e9).toFixed(1)} nm, |ψ̃| = ${amp.toExponential(2)}`,
    );
  };

  const handlePolarMouseDown = (event: MouseEvent<HTMLCanvasElement>) => {
    dragStartYRef.current = event.clientY;
  };

  const handlePolarMouseUp = (event: MouseEvent<HTMLCanvasElement>) => {
    const startY = dragStartYRef.current;
    dragStartYRef.current = null;
    const canvas = polarCanvasRef.current;
    if (startY === null || !canvas || !polarMap) return;
    if (Math.abs(event.clientY - startY) < 10) return;
    const rect = canvas.getBoundingClientRect();
    if (rect.height <= 0) return;
    const f0 = Math.max(0, Math.min(1, 1 - (startY - rect.top) / rect.height));
    const f1 = Math.max(0, Math.min(1, 1 - (event.clientY - rect.top) / rect.height));
    const lo = Math.min(f0, f1);
    const hi = Math.max(f0, f1);
    const span = polarMap.rMaxM - polarMap.rMinM;
    const nextRMin = polarMap.rMinM + lo * span;
    const nextRMax = Math.max(nextRMin + 12e-9, polarMap.rMinM + hi * span);
    magneticTexturesStore.patchClassifierConfig({ rMinM: nextRMin, rMaxM: nextRMax }, true);
  };

  const handleExportPolarPng = () => {
    const canvas = polarCanvasRef.current;
    if (!canvas) return;
    canvas.toBlob((blob) => {
      if (blob) {
        triggerBrowserBlobDownload(blob, `polar_mode_${selectedMode?.modeId ?? "map"}.png`);
      }
    }, "image/png");
  };

  const radialProfileOptionBuilder = useCallback(
    (palette: ResolvedChartThemePalette) =>
      selectedMode
        ? buildRadialHarmonicProfileChartOption(
            selectedMode,
            classifierConfig.showAnalyticBesselOverlay,
            classifierConfig.rMaxM,
            palette,
          )
        : ({} as EChartsOption),
    [classifierConfig.rMaxM, classifierConfig.showAnalyticBesselOverlay, selectedMode],
  );

  const weightsOptionBuilder = useCallback(
    (palette: ResolvedChartThemePalette) =>
      selectedMode ? buildAzimuthalWeightsChartOption(selectedMode, palette) : ({} as EChartsOption),
    [selectedMode],
  );

  const multipletOptionBuilder = useCallback(
    (palette: ResolvedChartThemePalette) =>
      buildMultipletDispersionChartOption(filteredModes, palette),
    [filteredModes],
  );

  const handleMultipletPointSelect = useCallback(
    (params: ScientificEChartPointSelectParams) => {
      const tuple = Array.isArray(params.value) ? params.value : null;
      const modeId = typeof tuple?.[2] === "string" ? tuple[2] : null;
      if (modeId) {
        magneticTexturesStore.selectMode(modeId, analysisContext);
      }
    },
    [analysisContext],
  );

  const drivenChiOptionBuilder = useCallback(
    (palette: ResolvedChartThemePalette) =>
      buildDrivenSusceptibilityChartOption(spectroscopy, antennaFilter, palette),
    [antennaFilter, spectroscopy],
  );

  const dichroismOptionBuilder = useCallback(
    (palette: ResolvedChartThemePalette) =>
      buildCircularDichroismAndFrcChartOption(spectroscopy, "dichroism", palette),
    [spectroscopy],
  );

  const frcOptionBuilder = useCallback(
    (palette: ResolvedChartThemePalette) =>
      buildCircularDichroismAndFrcChartOption(spectroscopy, "frc", palette),
    [spectroscopy],
  );

  const hilbertOptionBuilder = useCallback(
    (palette: ResolvedChartThemePalette): EChartsOption => ({
      animation: false,
      backgroundColor: "transparent",
      tooltip: {
        trigger: "axis",
        backgroundColor: palette.tooltipBackground,
        borderColor: palette.borderControl,
        textStyle: { color: palette.textPrimary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      grid: { left: 56, right: 16, top: 20, bottom: 38 },
      xAxis: {
        type: "value",
        name: "Ringdown time t (ns)",
        nameLocation: "middle",
        nameGap: 24,
        axisLine: { lineStyle: { color: palette.borderControl } },
        splitLine: { lineStyle: { color: palette.borderSubtle } },
        axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      yAxis: {
        type: "value",
        scale: true,
        name: "Instantaneous f_inst(t) (GHz)",
        nameLocation: "middle",
        nameGap: 42,
        axisLine: { lineStyle: { color: palette.borderControl } },
        splitLine: { lineStyle: { color: palette.borderSubtle } },
        axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      series: [
        {
          name: "Hilbert f_inst(t)",
          type: "line",
          showSymbol: false,
          lineStyle: { color: palette.live, width: 2 },
          data: spectroscopy.hilbertTimeS.map((t, i) => [
            t * 1e9,
            Number.isFinite(spectroscopy.hilbertInstFreqHz[i]) ? spectroscopy.hilbertInstFreqHz[i]! * 1e-9 : "-",
          ]),
        },
      ],
    }),
    [spectroscopy],
  );

  // Bipolar rotary asymmetry bar fill geometry: [-1 (CW) .. 0 (Standing) .. +1 (CCW)]
  // Under exp(+i*omega*t): m < 0 (CCW) has A_rot < 0; map CCW -> right (+), CW -> left (-)
  const signedRotaryDisplay = selectedMode
    ? selectedMode.rotarySense === "ccw"
      ? Math.abs(selectedMode.rotaryAsymmetry)
      : selectedMode.rotarySense === "cw"
        ? -Math.abs(selectedMode.rotaryAsymmetry)
        : 0
    : 0;
  const meterLeftPct = signedRotaryDisplay >= 0 ? 50 : 50 + signedRotaryDisplay * 50;
  const meterWidthPct = Math.abs(signedRotaryDisplay) * 50;

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: "var(--fm-space-3)" }}>
      {(modesRegimeTab === "eigensolve" || modesRegimeTab === "driven") && <RecordedTextureModesPanel />}
      <DrivenTextureEvidencePanel />
      {modesRegimeTab === "eigensolve" && <TextureMeasurementPanel kind="branches" />}
      {modesRegimeTab === "nonlinear" && <TextureMeasurementPanel kind="bicoherence" />}
      <div className="fm-magtex-grid-2">
        <section
          className="fm-magtex-card fm-magtex-region"
          aria-label="Polar r-phi unwrapped mode map"
        >
          <div className="fm-magtex-card__header">
            <div>
              <h3 className="fm-magtex-card__title">
                Polar (r, φ) Unwrapped Map ·{" "}
                {selectedMode ? `${formatModeFamilyLabel(selectedMode)} · ${modeSourceLabel(selectedMode)}` : "No mode"}
              </h3>
              <p className="fm-magtex-card__subtitle">
                Azimuthal order m appears as |m| vertical phase stripes; radial order n_r counts interior nodal lines.
              </p>
            </div>
            <button
              type="button"
              className="fm-magtex-btn"
              onClick={handleExportPolarPng}
              title="Export polar (r, φ) map as PNG"
            >
              <Download size={12} />
              PNG
            </button>
          </div>

          <div className="fm-magtex-nav" role="group" aria-label="Polar scalar representation">
            {POLAR_REPS.map((rep) => (
              <button
                key={rep.id}
                type="button"
                className="fm-magtex-nav-btn"
                aria-pressed={visiblePolarRepresentation === rep.id}
                disabled={rep.id === "chirality" && !chiralityAvailable}
                title={rep.id === "chirality" && !chiralityAvailable ? "Local Stokes data are unavailable for this profile." : undefined}
                onClick={() => magneticTexturesStore.setPolarRepresentation(rep.id)}
              >
                {rep.label}
              </button>
            ))}
          </div>

          {visiblePolarRepresentation === "phasor" ? (
            <div className="fm-magtex-field-row">
              <label htmlFor="magtex-polar-phase">
                Phase <span className="fm-magtex-mono">τ = {effectivePhaseRad.toFixed(2)} rad</span>
              </label>
              <input
                id="magtex-polar-phase"
                type="range"
                min={0}
                max={Number((2 * Math.PI).toFixed(3))}
                step={0.08}
                value={manualPhaseRad}
                onChange={(e) => setManualPhaseRad(Number(e.target.value))}
              />
            </div>
          ) : null}

          <div className="fm-magtex-canvas-box">
            <canvas
              ref={polarCanvasRef}
              width={420}
              height={220}
              data-testid="magtex-polar-unwrapped-canvas"
              style={{ display: "block", inlineSize: "100%", blockSize: "auto", cursor: "crosshair" }}
              onMouseMove={handlePolarMouseMove}
              onMouseLeave={() => setPolarHoverReadout(null)}
              onMouseDown={handlePolarMouseDown}
              onMouseUp={handlePolarMouseUp}
            />
          </div>

          <div className="fm-magtex-field-row">
            <span className="fm-magtex-mono" style={{ fontSize: "var(--fm-font-size-2xs)" }}>
              {polarHoverReadout ??
                `Window [${(classifierConfig.rMinM * 1e9).toFixed(1)}, ${(classifierConfig.rMaxM * 1e9).toFixed(1)}] nm · Drag vertically to crop [R_min, R_max]`}
            </span>
            <button
              type="button"
              className="fm-magtex-btn"
              onClick={() => {
                if (kernel?.api) void magneticTexturesStore.reclassifyModes(kernel.api, analysisContext)
                  .catch(e=>magneticTexturesStore.patchState({statusMessage:e instanceof Error ? e.message : "Classification failed."}));
              }}
            >
              <RefreshCw size={11} />
              Reclassify
            </button>
          </div>
        </section>

        <section
          className="fm-magtex-card fm-magtex-region"
          aria-label="Cylindrical harmonic profiles and rotary asymmetry"
        >
          <div className="fm-magtex-card__header">
            <h3 className="fm-magtex-card__title">
              Cylindrical Harmonics c_m(r) &amp; Weights w_m
            </h3>
            <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-1-5)" }}>
              {classifierConfig.showAnalyticBesselOverlay ? (
                <span className="fm-magtex-pill fm-magtex-pill--analytic">ANALYTIC MODEL</span>
              ) : null}
              <label style={{ display: "inline-flex", alignItems: "center", gap: "var(--fm-space-1)" }}>
                <input
                  type="checkbox"
                  checked={classifierConfig.showAnalyticBesselOverlay}
                  onChange={(e) =>
                    magneticTexturesStore.patchClassifierConfig(
                      { showAnalyticBesselOverlay: e.target.checked },
                      false,
                    )
                  }
                />
                <span>Bessel J_|m|</span>
              </label>
            </div>
          </div>

          <div className="fm-magtex-grid-2">
            <ScientificEChart
              ariaLabel="Radial cylindrical harmonic profile c_m(r)"
              height={185}
              optionBuilder={radialProfileOptionBuilder}
            />
            <ScientificEChart
              ariaLabel="Normalized azimuthal harmonic weight spectrum w_m"
              height={185}
              optionBuilder={weightsOptionBuilder}
            />
          </div>

          {selectedMode ? (
            <div style={{ display: "flex", flexDirection: "column", gap: "var(--fm-space-1)" }}>
              <div className="fm-magtex-field-row">
                <span className="fm-magtex-mono">
                  Π_|{selectedMode.m}| = {selectedMode.purity.toFixed(3)} · A_rot ={" "}
                  {selectedMode.rotaryAsymmetry.toFixed(3)} ({selectedMode.rotarySense.toUpperCase()})
                </span>
                <span className="fm-magtex-pill">
                  {selectedMode.phasorConvention === "exp_plus_i_omega_t"
                    ? "exp(+iωt): m<0 CCW, m>0 CW"
                    : "exp(−iωt): m>0 CCW, m<0 CW"}
                </span>
              </div>
              <div
                className="fm-magtex-asymmetry-meter"
                role="meter"
                aria-label="Rotary asymmetry CW to Standing to CCW"
                aria-valuemin={-1}
                aria-valuemax={1}
                aria-valuenow={Number(signedRotaryDisplay.toFixed(3))}
              >
                <div className="fm-magtex-asymmetry-meter__center" />
                <div
                  className="fm-magtex-asymmetry-meter__fill"
                  style={{
                    insetInlineStart: `${meterLeftPct.toFixed(1)}%`,
                    inlineSize: `${meterWidthPct.toFixed(1)}%`,
                  }}
                />
              </div>
              <div
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  fontSize: "var(--fm-font-size-2xs)",
                  color: "var(--fm-text-muted)",
                }}
              >
                <span>CW (−1)</span>
                <span>Standing (0)</span>
                <span>CCW (+1)</span>
              </div>
            </div>
          ) : null}
        </section>
      </div>

      <section
        className="fm-magtex-card fm-magtex-region"
        aria-label="Azimuthal multiplet dispersion parabola"
      >
        <div className="fm-magtex-card__header">
          <div>
            <h3 className="fm-magtex-card__title">
              Azimuthal Multiplet &amp; Gyroscopic Splitting Dispersion f(n_r, m)
            </h3>
            <p className="fm-magtex-card__subtitle">
              Solid branches group pure radial families n_r; hollow diamonds denote hybrid_unclassified modes (Π_m &lt; Π_min).
            </p>
          </div>
          <button
            type="button"
            className="fm-magtex-btn fm-magtex-btn--primary"
            data-testid="magtex-modes-compare-doublet-btn"
            onClick={() => magneticTexturesStore.compareDoublet(analysisContext, 0)}
          >
            <GitCompare size={12} />
            Compare Gyroscopic Doublet (Mode A vs B · 1:1)
          </button>
        </div>

        <ScientificEChart
          ariaLabel="Multiplet frequency f(n_r, m) dispersion chart"
          height={240}
          optionBuilder={multipletOptionBuilder}
          onPointSelect={handleMultipletPointSelect}
        />
      </section>

      <section className="fm-magtex-card fm-magtex-region" aria-label="Excitation regime diagnostics">
        <div className="fm-magtex-nav" role="tablist" aria-label="Spectroscopy excitation regimes">
          {REGIME_TABS.map((tab) => (
            <button
              key={tab.id}
              type="button"
              role="tab"
              className="fm-magtex-nav-btn"
              aria-selected={modesRegimeTab === tab.id}
              data-testid={`magtex-regime-tab-${tab.id}`}
              onClick={() => magneticTexturesStore.setModesRegimeTab(tab.id)}
            >
              {tab.label}
            </button>
          ))}
        </div>

        {modesRegimeTab === "eigensolve" ? (
          <div className="fm-magtex-grid-2">
            <div className="fm-magtex-card">
              <h4 className="fm-magtex-card__title">Uniform RF Selection Rules</h4>
              <p className="fm-magtex-card__subtitle">
                Continuous spherical/stereographic tangent frame projects lab-frame uniform RF couplings:
                in-plane linear/circular drives excite <span className="fm-magtex-mono">m_lab,± = m ± W = ±1</span>{" "}
                gyrotropic/azimuthal modes, while out-of-plane <span className="fm-magtex-mono">h_z</span>{" "}
                selectively excites <span className="fm-magtex-mono">m = 0</span> radial breathing branches.
              </p>
            </div>
            <div className="fm-magtex-card">
              <h4 className="fm-magtex-card__title">Symplectic Krein / Verba–Körber Ellipticity</h4>
              <p className="fm-magtex-card__subtitle">
                Selected mode <span className="fm-magtex-mono">{selectedMode?.modeId ?? "—"}</span>:{" "}
                <span className="fm-magtex-mono">
                  η_x = {formatMeasured(selectedMode?.rfCoupling.etaX, 2)}, η_y ={" "}
                  {formatMeasured(selectedMode?.rfCoupling.etaY, 2)}, η_z ={" "}
                  {formatMeasured(selectedMode?.rfCoupling.etaZ, 2)}
                </span>
                .
              </p>
            </div>
          </div>
        ) : null}

        {modesRegimeTab === "driven" ? (
          <div style={{ display: "flex", flexDirection: "column", gap: "var(--fm-space-3)" }}>
            <div className="fm-magtex-nav" role="group" aria-label="Antenna polarization filter">
              {ANTENNA_FILTERS.map((af) => (
                <button
                  key={af.id}
                  type="button"
                  className="fm-magtex-nav-btn"
                  aria-pressed={antennaFilter === af.id}
                  onClick={() => magneticTexturesStore.setAntennaFilter(af.id)}
                >
                  {af.label}
                </button>
              ))}
            </div>
            {(antennaFilter === "h_x" || antennaFilter === "h_y" || antennaFilter === "h_z") &&
              <p>Linear and longitudinal response channels are unavailable in this circular-response result.</p>}
            <div className="fm-magtex-grid-2">
              <ScientificEChart
                ariaLabel="Helical imaginary susceptibility chi_plus and chi_minus"
                height={220}
                optionBuilder={drivenChiOptionBuilder}
              />
              <ScientificEChart
                ariaLabel="Circular dichroism asymmetry D_CD(f)"
                height={220}
                optionBuilder={dichroismOptionBuilder}
              />
            </div>
            <ScientificEChart
              ariaLabel="Driven-FRC nonlinear foldover and Slavin-Tiberkevich backbone"
              height={220}
              optionBuilder={frcOptionBuilder}
            />
          </div>
        ) : null}

        {modesRegimeTab === "nonlinear" ? (
          <div style={{ display: "flex", flexDirection: "column", gap: "var(--fm-space-3)" }}>
            <div className="fm-magtex-grid-2">
              <div className="fm-magtex-card">
                <div className="fm-magtex-card__header">
                  <h4 className="fm-magtex-card__title">Generalized Thiele Trajectory Fit</h4>
                  <button
                    type="button"
                    className="fm-magtex-btn fm-magtex-btn--primary"
                    data-testid="magtex-fit-thiele-btn"
                    onClick={() => {
                      void magneticTexturesStore.fitThiele(kernel?.api);
                    }}
                  >
                    <Sparkles size={12} />
                    Fit Thiele
                  </button>
                </div>
                <div className="fm-magtex-invariants">
                  <span className="fm-magtex-invariant-item">
                    <span className="fm-magtex-sym">G_z</span>
                    <span className="fm-magtex-num">
                      {spectroscopy.hasThieleFit && spectroscopy.thieleFit.gyromagnetic_z !== null
                        ? `${spectroscopy.thieleFit.gyromagnetic_z.toExponential(2)} N·s/m`
                        : "—"}
                    </span>
                  </span>
                  <span className="fm-magtex-invariant-item">
                    <span className="fm-magtex-sym">M</span>
                    <span className="fm-magtex-num">
                      {spectroscopy.hasThieleFit && spectroscopy.thieleFit.mass_kg !== null
                        ? `${spectroscopy.thieleFit.mass_kg.toExponential(2)} kg`
                        : spectroscopy.hasThieleFit && spectroscopy.thieleFit.fit_regime === "massless_steady_or_driven"
                          ? "Massless model" : "—"}
                    </span>
                  </span>
                  <span className="fm-magtex-invariant-item">
                    <span className="fm-magtex-sym">D_xx</span>
                    <span className="fm-magtex-num">
                      {spectroscopy.hasThieleFit && spectroscopy.thieleFit.dissipation_tensor_2x2 != null
                        ? `${spectroscopy.thieleFit.dissipation_tensor_2x2[0][0].toExponential(2)} N·s/m` : "—"}
                    </span>
                  </span>
                  <span className="fm-magtex-invariant-item">
                    <span className="fm-magtex-sym">R²</span>
                    <span className="fm-magtex-num">
                      {spectroscopy.hasThieleFit && spectroscopy.thieleFit.r_squared != null
                        ? spectroscopy.thieleFit.r_squared.toFixed(4) : "—"}
                    </span>
                  </span>
                </div>
                <p className="fm-magtex-card__subtitle">
                  {spectroscopy.hasThieleFit ? spectroscopy.thieleFit.hall_angle_gate_reason ?? "Fit available." : "No trajectory fit loaded."}
                  {Number.isFinite(spectroscopy.floquetGrowthResolutionPerS)
                    ? ` Floquet growth floor ${(spectroscopy.floquetGrowthResolutionPerS * 1e-6).toFixed(1)} μs⁻¹.` : ""}
                </p>
              </div>

              <div className="fm-magtex-card">
                <h4 className="fm-magtex-card__title">
                  Hilbert Instantaneous Frequency Backbone f_inst(t)
                </h4>
                <ScientificEChart
                  ariaLabel="Hilbert instantaneous frequency f_inst(t)"
                  height={190}
                  optionBuilder={hilbertOptionBuilder}
                />
              </div>
            </div>

            <div className="fm-magtex-grid-2">
              <div className="fm-magtex-card">
                <div className="fm-magtex-card__header">
                  <h4 className="fm-magtex-card__title">
                    Welch bicoherence b²(f₁, f₂)
                  </h4>
                </div>
                <div className="fm-magtex-canvas-box">
                  <canvas
                    ref={bicoherenceCanvasRef}
                    width={280}
                    height={200}
                    data-testid="magtex-bicoherence-canvas"
                    style={{ display: "block", inlineSize: "100%", blockSize: "auto" }}
                  />
                </div>
                <p className="fm-magtex-card__subtitle">
                  {bicoherenceSignalLabel(measuredSignal)} · K = {spectroscopy.bicoherence.segment_count} segments · 95% null threshold ={" "}
                  {spectroscopy.bicoherence.significance_threshold_95.toFixed(3)}
                </p>
              </div>

              <div className="fm-magtex-card">
                <h4 className="fm-magtex-card__title">
                  Phase-coupled frequency triplets
                </h4>
                <div
                  className="fm-magtex-table-wrap"
                  tabIndex={0}
                  role="region"
                  aria-labelledby="magtex-3ms-caption"
                >
                  <table className="fm-magtex-table" style={BICOHERENCE_TABLE_LABELS}>
                    <caption id="magtex-3ms-caption">
                      Phase-coupled candidates above the significance threshold. Further evidence is needed to establish three-magnon scattering.
                    </caption>
                    <thead>
                      <tr>
                        <th scope="col">f_pump (GHz)</th>
                        <th scope="col">f₁ + f₂ (GHz)</th>
                        <th scope="col">m_p → m₁ + m₂</th>
                        <th scope="col">b² peak</th>
                        <th scope="col">Δf residual</th>
                        <th scope="col">Interpretation</th>
                      </tr>
                    </thead>
                    <tbody>
                      {spectroscopy.bicoherence.detected_channels.map((ch) => (
                        <tr
                          key={`3ms-${ch.f_pump_hz}-${ch.f_1_hz}-${ch.f_2_hz}-${ch.m_1 ?? "na"}-${ch.m_2 ?? "na"}`}
                        >
                          <th scope="row">{(ch.f_pump_hz * 1e-9).toFixed(2)}</th>
                          <td className="fm-magtex-mono">
                            {(ch.f_1_hz * 1e-9).toFixed(2)} + {(ch.f_2_hz * 1e-9).toFixed(2)}
                          </td>
                          <td className="fm-magtex-mono">
                            {ch.m_pump ?? "?"} → ({ch.m_1 ?? "?"}) + ({ch.m_2 ?? "?"})
                          </td>
                          <td className="fm-magtex-mono">{ch.b2_peak.toFixed(3)}</td>
                          <td className="fm-magtex-mono">
                            {(ch.selection_rule_residual_hz * 1e-6).toFixed(1)} MHz
                          </td>
                          <td>
                            <span className="fm-magtex-pill fm-magtex-pill--diagnostic">
                              {threeMagnonChannelLabel(ch)}
                            </span>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </div>
            </div>
          </div>
        ) : null}
      </section>

      <section
        className="fm-magtex-card fm-magtex-region"
        aria-label="Topological mode classification table"
      >
        <div className="fm-magtex-card__header">
          <h3 className="fm-magtex-card__title">
            Mode Classification Table ({filteredModes.length} modes)
          </h3>
          <span className="fm-magtex-pill">
            Π_min = {classifierConfig.purityThreshold.toFixed(2)}
          </span>
        </div>
        <div
          className="fm-magtex-table-wrap"
          tabIndex={0}
          role="region"
          aria-labelledby="magtex-modes-table-caption"
        >
          <table className="fm-magtex-table" style={MODE_TABLE_LABELS}>
            <caption id="magtex-modes-table-caption">
              Classified radial and azimuthal quantum numbers (n_r, m, n_z), purity Π_m, rotary asymmetry A_rot, and uniform RF weights
            </caption>
            <thead>
              <tr>
                <th scope="col">Mode ID</th>
                <th scope="col">f (GHz)</th>
                <th scope="col">(n_r, m, n_z)</th>
                <th scope="col">Family</th>
                <th scope="col">Π_m</th>
                <th scope="col">A_rot</th>
                <th scope="col">Sense</th>
                <th scope="col">η_x / η_z</th>
                <th scope="col">Status</th>
              </tr>
            </thead>
            <tbody>
              {filteredModes.map((mode) => {
                const isSelected = mode.modeId === selectedMode?.modeId;
                return (
                  <tr
                    key={mode.modeId}
                    tabIndex={0}
                    data-selected={isSelected ? "true" : "false"}
                    style={{ cursor: "pointer" }}
                    onClick={() => magneticTexturesStore.selectMode(mode.modeId, analysisContext)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" || e.key === " ") {
                        e.preventDefault();
                        magneticTexturesStore.selectMode(mode.modeId, analysisContext);
                      }
                    }}
                  >
                    <th scope="row">{mode.modeId}</th>
                    <td className="fm-magtex-mono">{(mode.frequencyHz * 1e-9).toFixed(3)}</td>
                    <td className="fm-magtex-mono">
                      ({mode.nR}, {mode.m}, {mode.nZ ?? "2D"})
                    </td>
                    <td>{formatModeFamilyLabel(mode)} · {modeSourceLabel(mode)}</td>
                    <td className="fm-magtex-mono">{mode.purity.toFixed(3)}</td>
                    <td className="fm-magtex-mono">{mode.rotaryAsymmetry.toFixed(3)}</td>
                    <td className="fm-magtex-mono">{mode.rotarySense.toUpperCase()}</td>
                    <td className="fm-magtex-mono">
                      {formatMeasured(mode.rfCoupling.etaX, 1)} / {formatMeasured(mode.rfCoupling.etaZ, 1)}
                    </td>
                    <td>
                      <span
                        className={
                          mode.classificationStatus === "classified"
                            ? "fm-magtex-pill fm-magtex-pill--qualified"
                            : "fm-magtex-pill fm-magtex-pill--diagnostic"
                        }
                      >
                        {mode.classificationStatus}
                      </span>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      </section>
    </div>
  );
}
