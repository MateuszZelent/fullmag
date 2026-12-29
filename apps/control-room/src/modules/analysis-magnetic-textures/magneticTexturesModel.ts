import type { EChartsOption, LineSeriesOption, ScatterSeriesOption } from "echarts";

import type {
  PptxReportSectionIdV2,
  TextureEventWireV2,
  TextureExecutionProvenanceV2,
} from "@/kernel/api/apiTypes";
import { minMaxFinite, type ResolvedChartThemePalette } from "@/shared/charts/ScientificEChart";
import type { SkyrmionReport } from "@/shared/domain/analysis/skyrmionReport";
import type { TextureOverlaySpec, TextureSupportTransform } from "@/shared/domain/analysis/textureOverlay";
import {
  adaptSkyrmionReportToTextureTracks,
  type ClassifiedTopologicalMode,
  type EquilibriumSlice2D,
  type TopologicalTextureInvariants,
} from "@/shared/domain/analysis/topologicalModes";

import type {
  CoreDynamicsSeriesId,
  DrivenAndNonlinearSpectroscopySnapshot,
  DrivenAntennaFilterId,
  MagneticTexturesClassifierConfig,
  MagneticTexturesSpatialOverlayConfig,
  MagneticTextureTrackPoint,
  MagneticTextureTrackSeries,
} from "./magneticTexturesTypes";

export const ALL_PPTX_SECTIONS: readonly {
  readonly id: PptxReportSectionIdV2;
  readonly slideLabel: string;
  readonly title: string;
  readonly description: string;
}[] = [
  {
    id: "title_provenance",
    slideLabel: "Slide 1",
    title: "Title & Execution Provenance",
    description: "Study identity, material parameters, requested vs resolved backend/device, and dataset SHA-256.",
  },
  {
    id: "equilibrium_topology",
    slideLabel: "Slide 2",
    title: "Equilibrium State & Topological Invariants",
    description: "2D m₀ slice, radial m_z(r) profile, and verified Q, trust, P, C, W, γ_hel, R₀, r_core, E_core table.",
  },
  {
    id: "spectrum_multiplets",
    slideLabel: "Slide 3",
    title: "Excitation Spectrum & Azimuthal Multiplets",
    description: "Helical susceptibility χ″±(f), circular dichroism D_CD(f), and f(n_r, m) gyroscopic doublet parabola.",
  },
  {
    id: "classification_table",
    slideLabel: "Slide 4",
    title: "Mode Classification Summary Table",
    description: "Paginated (≤ 14 rows/slide) quantum numbers (n_r, m, n_z), purity Π_m, A_rot, E_ν, α_eff, and Q_factor.",
  },
  {
    id: "mode_deep_dive_cards",
    slideLabel: "Slides 5+",
    title: "Selected Mode / Object 2×2 Deep-Dive Cards",
    description: "Amplitude |m̃|, masked twilight phase, polar (r, φ) unwrapped map, and |c_m(r)| + w_m harmonic spectrum.",
  },
  {
    id: "nonlinear_lattice_waveguide",
    slideLabel: "Slide N−1",
    title: "Nonlinear Thiele, 3MS Bicoherence, Lattice & Waveguide",
    description: "Core orbit, Thiele fit, Welch b²(f₁, f₂) channels, Voronoi 5–7 defects, and waveguide T(f)/R(f).",
  },
  {
    id: "validity_limitations_bibliography",
    slideLabel: "Slide N",
    title: "Validity Scope, Limitations & DOI Bibliography",
    description: "Explicit ANALYTIC MODEL / APPROXIMATE / NOT VERIFIED disclosures, Nyquist tolerances, and primary DOIs.",
  },
];

function besselJ(order: number, x: number): number {
  const n = Math.abs(Math.trunc(order));
  const sign = order < 0 && n % 2 === 1 ? -1 : 1;
  let term = Math.pow(0.5 * x, n);
  for (let k = 2; k <= n; k += 1) term /= k;
  let sum = term;
  for (let k = 1; k <= 24; k += 1) {
    term *= (-0.25 * x * x) / (k * (n + k));
    sum += term;
    if (Math.abs(term) < 1e-15 * Math.abs(sum)) break;
  }
  return sign * sum;
}

export function evaluateAnalyticBesselProfile(
  mOrder: number,
  radiiM: ArrayLike<number>,
  rMaxM: number,
  nR: number,
  targetPeak: number,
): Float64Array {
  const n = radiiM.length;
  const out = new Float64Array(n);
  const absM = Math.abs(mOrder);
  // Approximate boundary root k*R for (n_r, |m|)
  const rootApprox = Math.PI * (nR + 0.5 * absM + 0.75);
  let maxVal = 0;
  for (let i = 0; i < n; i += 1) {
    const r = radiiM[i] ?? 0;
    const v = Math.abs(besselJ(absM, (rootApprox * r) / Math.max(1e-12, rMaxM)));
    out[i] = v;
    if (v > maxVal) maxVal = v;
  }
  const scale = maxVal > 1e-20 ? (targetPeak > 0 ? targetPeak : 1) / maxVal : 1;
  for (let i = 0; i < n; i += 1) {
    out[i] = (out[i] ?? 0) * scale;
  }
  return out;
}

/** Converts a portable `fullmag.skyrmion.v1` JSON report into `MagneticTextureTrackSeries[]` (preserving null velocities and no-field flag). */
export function convertSkyrmionReportToTrackSeries(report: SkyrmionReport): {
  readonly tracks: readonly MagneticTextureTrackSeries[];
  readonly events: readonly TextureEventWireV2[];
  readonly sourceLabel: string;
} {
  const adapted = adaptSkyrmionReportToTextureTracks(report, { trackId: "fege-skyrmion-1" });
  const points: MagneticTextureTrackPoint[] = adapted.samples.map((s) => ({
    sampleIndex: s.sampleIndex,
    frameId: s.frameId,
    trackId: s.trackId,
    segmentId: s.segmentId,
    timeS: s.timeS,
    xM: s.xM,
    yM: s.yM,
    unwrappedXM: null,
    unwrappedYM: null,
    imageShift: [0, 0],
    vxMS: s.vxMS,
    vyMS: s.vyMS,
    qLocal: s.qLocal,
    polarity: null,
    circulation: null,
    helicityRad: null,
    radiusM: null,
    semiAxesM: null,
    orientationRad: null,
    circularity: null,
    wallWidthM: null,
    energyJ: s.energyJ,
    qualityCode: s.qualityCode,
  }));

  const events: TextureEventWireV2[] = [];
  for (let i = 1; i < adapted.samples.length; i += 1) {
    const prev = adapted.samples[i - 1]!;
    const cur = adapted.samples[i]!;
    if (prev.status === "ok" && cur.status !== "ok") {
      events.push({
        event_id: `evt-fege-${i}`,
        kind: cur.status === "topology_lost" ? "annihilation_candidate" : "lost",
        status: "candidate",
        t_begin_s: prev.timeS,
        t_end_s: cur.timeS,
        before_ids: [adapted.trackId],
        after_ids: [],
        confidence: null,
        reason_codes: [cur.status],
      });
    }
  }

  return {
    sourceLabel: `${report.source} (layer ${report.layer})`,
    tracks: [
      {
        trackId: adapted.trackId,
        label: `Portable texture (layer ${report.layer})`,
        objectId: report.source,
        textureClass: "Unresolved",
        points,
      },
    ],
    events,
  };
}

/** Builds a `TextureOverlaySpec` synchronized with the active source, inspected frame, and spatial overlay controls. */
export function buildSpatialOverlaySpecFromState(input: {
  readonly sourceId: string;
  readonly support: TextureSupportTransform;
  readonly interactionKey: string;
  readonly expectedRevision?: string | null;
  readonly tracks: readonly MagneticTextureTrackSeries[];
  readonly selectedTrackIds: readonly string[];
  readonly focusedTrackId: string | null;
  readonly inspectedFrameIndex: number;
  readonly invariants: TopologicalTextureInvariants;
  readonly overlayConfig: MagneticTexturesSpatialOverlayConfig;
  readonly selectedMode: ClassifiedTopologicalMode | null;
  readonly equilibrium?: EquilibriumSlice2D | null;
}): TextureOverlaySpec {
  const activeTimeS = input.tracks.flatMap(t => t.points)
    .find(p => p.sampleIndex === input.inspectedFrameIndex)?.timeS ?? null;

  const center = input.invariants.centerXyM ?? [0, 0];
  const rCore = input.invariants.coreRadiusM;

  const referenceRings: NonNullable<TextureOverlaySpec["referenceRings"]> =
    input.overlayConfig.showReferenceRings && rCore !== null && input.invariants.centerXyM
      ? [{ kind: "core_radius", centerUvM: center, radiusM: rCore, label: "r_core" }]
      : [];

  // A mode orbit requires measured complex field data. No orbit is inferred from a radius.
  const dynamicOrbit: TextureOverlaySpec["dynamicOrbit"] = null;

  return {
    overlayId: `magtex:${input.sourceId}:${input.inspectedFrameIndex}:${input.selectedMode?.modeId ?? "tracks"}`,
    sourceId: input.sourceId,
    interactionKey: input.interactionKey,
    requireExactTime: true,
    expectedRevision: input.expectedRevision ?? null,
    support: input.support,
    tracks: input.tracks.map((track) => ({
      trackId: track.trackId,
      label: track.label,
      objectId: track.objectId,
      textureClass: track.textureClass,
      samples: track.points.map((pt) => ({
        trackId: pt.trackId,
        segmentId: pt.segmentId,
        frameId: pt.frameId,
        timeS: pt.timeS,
        wrappedUvM: pt.xM !== null && pt.yM !== null ? [pt.xM, pt.yM] : null,
        unwrappedUvM:
          pt.unwrappedXM !== null && pt.unwrappedYM !== null ? [pt.unwrappedXM, pt.unwrappedYM] : null,
        imageShift: pt.imageShift,
        velocityUvMS: pt.vxMS !== null && pt.vyMS !== null ? [pt.vxMS, pt.vyMS] : null,
        polarity: pt.polarity,
        qLocal: pt.qLocal,
        radiusM: pt.radiusM,
        axesM: pt.semiAxesM,
        orientationRad: pt.orientationRad,
        qualityCode: pt.qualityCode,
      })),
    })),
    activeTimeS,
    selectedTrackIds: input.selectedTrackIds,
    focusedTrackId: input.focusedTrackId,
    maxTrailSamples: input.overlayConfig.maxTrailSamples,
    showLabels: true,
    showVelocityVectors: input.overlayConfig.showVelocityVectors,
    showUncertainty: input.overlayConfig.showUncertainty,
    showContours: input.overlayConfig.showDynamicMzZeroContour,
    dynamicOrbit,
    equilibriumMzGrid:
      input.overlayConfig.showDynamicMzZeroContour && input.equilibrium
        ? {
            nu: input.equilibrium.nx,
            nv: input.equilibrium.ny,
            uMin: input.equilibrium.xMinM,
            uMax: input.equilibrium.xMaxM,
            vMin: input.equilibrium.yMinM,
            vMax: input.equilibrium.yMaxM,
            m0z: input.equilibrium.mz,
          }
        : null,
    referenceRings,
    enforceIsotropicAspect: input.overlayConfig.enforceNanodisk1To1,
  };
}

/** Builds ECharts option for Core multi-track dynamics without mixing incompatible SI units on one Y axis. */
export function buildCoreTracksChartOption(
  tracks: readonly MagneticTextureTrackSeries[],
  view: CoreDynamicsSeriesId,
  selectedTrackIds: readonly string[],
  palette: ResolvedChartThemePalette,
): EChartsOption {
  const xLabel = view === "trajectory" ? "x (nm)" : "Time t (ns)";
  const yLabel =
    view === "trajectory"
      ? "y (nm)"
      : view === "position"
        ? "Position (nm)"
        : view === "velocity"
          ? "Velocity (m/s)"
          : view === "charge"
            ? "Local topological charge Q"
            : view === "radius"
              ? "Core radius r_core (nm)"
              : "Local core energy (aJ)";

  const series: LineSeriesOption[] = [];
  const selectedIds = new Set(selectedTrackIds);
  tracks.forEach((track, tIdx) => {
    const isSel = selectedIds.size === 0 || selectedIds.has(track.trackId);
    const baseColor = palette.series[tIdx % palette.series.length] ?? palette.accent;
    const width = isSel ? 2.2 : 1.2;

    if (view === "trajectory") {
      series.push({
        id: `${track.trackId}:xy`,
        name: track.label,
        type: "line",
        connectNulls: false,
        showSymbol: track.points.length <= 40,
        symbolSize: 6,
        lineStyle: { color: baseColor, width },
        itemStyle: { color: baseColor },
        data: track.points.map((p) =>
          p.xM !== null && p.yM !== null ? [p.xM * 1e9, p.yM * 1e9] : ["-", "-"],
        ),
      });
    } else if (view === "position") {
      series.push(
        {
          id: `${track.trackId}:x`,
          name: `${track.label} · x`,
          type: "line",
          connectNulls: false,
          showSymbol: track.points.length <= 40,
          symbolSize: 5,
          lineStyle: { color: baseColor, width },
          itemStyle: { color: baseColor },
          data: track.points.map((p) => [p.timeS * 1e9, p.unwrappedXM !== null ? p.unwrappedXM * 1e9 : "-"]),
        },
        {
          id: `${track.trackId}:y`,
          name: `${track.label} · y`,
          type: "line",
          connectNulls: false,
          showSymbol: false,
          lineStyle: { color: baseColor, width, type: "dashed" },
          itemStyle: { color: baseColor },
          data: track.points.map((p) => [p.timeS * 1e9, p.unwrappedYM !== null ? p.unwrappedYM * 1e9 : "-"]),
        },
      );
    } else if (view === "velocity") {
      series.push(
        {
          id: `${track.trackId}:vx`,
          name: `${track.label} · vₓ`,
          type: "line",
          connectNulls: false,
          showSymbol: track.points.length <= 40,
          symbolSize: 5,
          lineStyle: { color: baseColor, width },
          itemStyle: { color: baseColor },
          data: track.points.map((p) => [p.timeS * 1e9, p.vxMS !== null ? p.vxMS : "-"]),
        },
        {
          id: `${track.trackId}:vy`,
          name: `${track.label} · vᵧ`,
          type: "line",
          connectNulls: false,
          showSymbol: false,
          lineStyle: { color: baseColor, width, type: "dashed" },
          itemStyle: { color: baseColor },
          data: track.points.map((p) => [p.timeS * 1e9, p.vyMS !== null ? p.vyMS : "-"]),
        },
      );
    } else if (view === "charge") {
      series.push({
        id: `${track.trackId}:q`,
        name: `${track.label} · Q`,
        type: "line",
        connectNulls: false,
        showSymbol: track.points.length <= 40,
        symbolSize: 5,
        lineStyle: { color: baseColor, width },
        itemStyle: { color: baseColor },
        data: track.points.map((p) => [p.timeS * 1e9, p.qLocal !== null ? p.qLocal : "-"]),
      });
    } else if (view === "radius") {
      series.push({
        id: `${track.trackId}:r`,
        name: `${track.label} · r_core`,
        type: "line",
        connectNulls: false,
        showSymbol: track.points.length <= 40,
        symbolSize: 5,
        lineStyle: { color: baseColor, width },
        itemStyle: { color: baseColor },
        data: track.points.map((p) => [p.timeS * 1e9, p.radiusM !== null ? p.radiusM * 1e9 : "-"]),
      });
    } else {
      series.push({
        id: `${track.trackId}:e`,
        name: `${track.label} · E_core`,
        type: "line",
        connectNulls: false,
        showSymbol: track.points.length <= 40,
        symbolSize: 5,
        lineStyle: { color: baseColor, width },
        itemStyle: { color: baseColor },
        data: track.points.map((p) => [p.timeS * 1e9, p.energyJ !== null ? p.energyJ * 1e18 : "-"]),
      });
    }
  });

  return {
    animation: false,
    backgroundColor: "transparent",
    legend: {
      top: 0,
      textStyle: { color: palette.textSecondary, fontSize: 11 },
    },
    tooltip: {
      trigger: "item",
      backgroundColor: palette.tooltipBackground,
      borderColor: palette.borderControl,
      textStyle: { color: palette.textPrimary, fontFamily: palette.monoFontFamily, fontSize: 11 },
    },
    grid: { left: 64, right: 20, top: 34, bottom: 42 },
    xAxis: {
      type: "value",
      scale: true,
      name: xLabel,
      nameLocation: "middle",
      nameGap: 26,
      axisLine: { lineStyle: { color: palette.borderControl } },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
      axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      nameTextStyle: { color: palette.textSecondary, fontSize: 11 },
    },
    yAxis: {
      type: "value",
      scale: true,
      name: yLabel,
      nameLocation: "middle",
      nameGap: 48,
      axisLine: { lineStyle: { color: palette.borderControl } },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
      axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      nameTextStyle: { color: palette.textSecondary, fontSize: 11 },
    },
    series,
  };
}

/** Builds ECharts option for radial cylindrical harmonic profile `c_{m*}(r)` (Spec 35 §2.3 left panel). */
export function buildRadialHarmonicProfileChartOption(
  mode: ClassifiedTopologicalMode,
  showAnalyticBessel: boolean,
  rMaxM: number,
  palette: ResolvedChartThemePalette,
): EChartsOption {
  const { radiiM, re, im, abs } = mode.dominantProfile;
  const rNm = Array.from(radiiM, (r) => r * 1e9);
  const peak = minMaxFinite(abs)?.max ?? 1;

  const series: LineSeriesOption[] = [
    {
      name: `|c_${mode.m}(r)|`,
      type: "line",
      showSymbol: false,
      lineStyle: { color: palette.accent, width: 2.2 },
      itemStyle: { color: palette.accent },
      data: rNm.map((r, i) => [r, abs[i] ?? 0]),
    },
    {
      name: `Re c_${mode.m}(r)`,
      type: "line",
      showSymbol: false,
      lineStyle: { color: palette.series[1] ?? palette.live, width: 1.5 },
      itemStyle: { color: palette.series[1] ?? palette.live },
      data: rNm.map((r, i) => [r, re[i] ?? 0]),
    },
    {
      name: `Im c_${mode.m}(r)`,
      type: "line",
      showSymbol: false,
      lineStyle: { color: palette.series[5] ?? palette.danger, width: 1.5, type: "dashed" },
      itemStyle: { color: palette.series[5] ?? palette.danger },
      data: rNm.map((r, i) => [r, im[i] ?? 0]),
    },
  ];

  if (showAnalyticBessel) {
    const bessel = evaluateAnalyticBesselProfile(mode.m, radiiM, rMaxM, mode.nR, peak);
    series.push({
      name: `ANALYTIC MODEL |J_${Math.abs(mode.m)}|`,
      type: "line",
      showSymbol: false,
      lineStyle: { color: palette.info, width: 1.5, type: "dotted" },
      itemStyle: { color: palette.info },
      data: rNm.map((r, i) => [r, bessel[i] ?? 0]),
    });
  }

  return {
    animation: false,
    backgroundColor: "transparent",
    legend: { top: 0, textStyle: { color: palette.textSecondary, fontSize: 10 } },
    tooltip: {
      trigger: "axis",
      backgroundColor: palette.tooltipBackground,
      borderColor: palette.borderControl,
      textStyle: { color: palette.textPrimary, fontFamily: palette.monoFontFamily, fontSize: 10 },
    },
    grid: { left: 56, right: 16, top: 34, bottom: 38 },
    xAxis: {
      type: "value",
      name: "Radius r (nm)",
      nameLocation: "middle",
      nameGap: 24,
      axisLine: { lineStyle: { color: palette.borderControl } },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
      axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
    },
    yAxis: {
      type: "value",
      name: "Harmonic amplitude (arb.)",
      nameLocation: "middle",
      nameGap: 42,
      axisLine: { lineStyle: { color: palette.borderControl } },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
      axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
    },
    series,
  };
}

/** Builds ECharts option for normalized azimuthal harmonic weight spectrum `w_m` (Spec 35 §2.3 right panel). */
export function buildAzimuthalWeightsChartOption(
  mode: ClassifiedTopologicalMode,
  palette: ResolvedChartThemePalette,
): EChartsOption {
  const absDom = Math.abs(mode.m);
  return {
    animation: false,
    backgroundColor: "transparent",
    tooltip: {
      trigger: "axis",
      backgroundColor: palette.tooltipBackground,
      borderColor: palette.borderControl,
      textStyle: { color: palette.textPrimary, fontFamily: palette.monoFontFamily, fontSize: 10 },
    },
    grid: { left: 48, right: 16, top: 20, bottom: 38 },
    xAxis: {
      type: "category",
      name: "Azimuthal index m",
      nameLocation: "middle",
      nameGap: 24,
      data: mode.harmonics.map((h) => String(h.m)),
      axisLine: { lineStyle: { color: palette.borderControl } },
      axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
    },
    yAxis: {
      type: "value",
      min: 0,
      max: 1,
      name: "Normalized weight w_m",
      nameLocation: "middle",
      nameGap: 34,
      axisLine: { lineStyle: { color: palette.borderControl } },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
      axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
    },
    series: [
      {
        name: "w_m",
        type: "bar",
        data: mode.harmonics.map((h) => ({
          value: Number(h.weight.toFixed(4)),
          itemStyle: {
            color:
              Math.abs(h.m) === absDom
                ? palette.series[4] ?? palette.accent
                : palette.borderControl,
          },
        })),
      },
    ],
  };
}

/**
 * Builds ECharts multiplet & gyroscopic splitting parabola `f(n_r, m)` (Spec 35 §2.4):
 *   - Pure branches grouped by `n_r = 0, 1, 2, ...`
 *   - `hybrid_unclassified` modes rendered as unconnected hollow diamonds (`emptyDiamond`)
 */
export function buildMultipletDispersionChartOption(
  modes: readonly ClassifiedTopologicalMode[],
  palette: ResolvedChartThemePalette,
): EChartsOption {
  const byNr = new Map<number, ClassifiedTopologicalMode[]>();
  const hybrids: ClassifiedTopologicalMode[] = [];

  for (const mode of modes) {
    if (mode.classificationStatus !== "classified") {
      hybrids.push(mode);
      continue;
    }
    const list = byNr.get(mode.nR) ?? [];
    list.push(mode);
    byNr.set(mode.nR, list);
  }

  const series: (LineSeriesOption | ScatterSeriesOption)[] = [];
  for (const [nr, branchModes] of [...byNr.entries()].sort((a, b) => a[0] - b[0])) {
    const sorted = [...branchModes].sort((a, b) => a.m - b.m);
    const color = palette.series[nr % palette.series.length] ?? palette.accent;
    series.push({
      id: `branch-nr-${nr}`,
      name: `n_r = ${nr}`,
      type: "line",
      symbol: "circle",
      symbolSize: 8,
      lineStyle: { color, width: 2 },
      itemStyle: { color },
      data: sorted.map((m) => [m.m, m.frequencyHz * 1e-9, m.modeId]),
    });
  }

  if (hybrids.length > 0) {
    series.push({
      id: "hybrid-unclassified",
      name: "hybrid_unclassified",
      type: "scatter",
      symbol: "emptyDiamond",
      symbolSize: 10,
      itemStyle: { color: palette.warning, borderWidth: 2 },
      data: hybrids.map((m) => [m.m, m.frequencyHz * 1e-9, m.modeId]),
    });
  }

  return {
    animation: false,
    backgroundColor: "transparent",
    legend: { top: 0, textStyle: { color: palette.textSecondary, fontSize: 11 } },
    tooltip: {
      trigger: "item",
      backgroundColor: palette.tooltipBackground,
      borderColor: palette.borderControl,
      textStyle: { color: palette.textPrimary, fontFamily: palette.monoFontFamily, fontSize: 11 },
    },
    grid: { left: 58, right: 20, top: 34, bottom: 40 },
    xAxis: {
      type: "value",
      minInterval: 1,
      name: "Azimuthal quantum number m",
      nameLocation: "middle",
      nameGap: 26,
      axisLine: { lineStyle: { color: palette.borderControl } },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
      axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
    },
    yAxis: {
      type: "value",
      name: "Frequency f (GHz)",
      nameLocation: "middle",
      nameGap: 42,
      axisLine: { lineStyle: { color: palette.borderControl } },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
      axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
    },
    series,
  };
}

/** Builds Driven RF helical susceptibility & Circular Dichroism ECharts options (separated SI units). */
export function buildDrivenSusceptibilityChartOption(
  spec: DrivenAndNonlinearSpectroscopySnapshot,
  antennaFilter: DrivenAntennaFilterId,
  palette: ResolvedChartThemePalette,
): EChartsOption {
  const fGHz = spec.frequenciesHz.map((f) => f * 1e-9);
  const value = (v: number | undefined) => v != null && Number.isFinite(v) ? v : "-";

  return {
    animation: false,
    backgroundColor: "transparent",
    legend: { top: 0, textStyle: { color: palette.textSecondary, fontSize: 11 } },
    tooltip: {
      trigger: "axis",
      backgroundColor: palette.tooltipBackground,
      borderColor: palette.borderControl,
      textStyle: { color: palette.textPrimary, fontFamily: palette.monoFontFamily, fontSize: 10 },
    },
    grid: { left: 56, right: 18, top: 34, bottom: 38 },
    xAxis: {
      type: "value",
      name: "Drive frequency f (GHz)",
      nameLocation: "middle",
      nameGap: 24,
      axisLine: { lineStyle: { color: palette.borderControl } },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
      axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
    },
    yAxis: {
      type: "value",
      name: "Im susceptibility χ″± (1)",
      nameLocation: "middle",
      nameGap: 40,
      axisLine: { lineStyle: { color: palette.borderControl } },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
      axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
    },
    series: [
      ...(antennaFilter === "all" || antennaFilter === "h_minus" ? [{
        name: "χ″₋(f)", type: "line" as const, showSymbol: false, connectNulls: false,
        lineStyle: { color: palette.accent, width: 2 }, itemStyle: { color: palette.accent },
        data: fGHz.map((f, i) => [f, value(spec.chiMinusImag[i])]),
      }] : []),
      ...(antennaFilter === "all" || antennaFilter === "h_plus" ? [{
        name: "χ″₊(f)", type: "line" as const, showSymbol: false, connectNulls: false,
        lineStyle: { color: palette.danger, width: 2 }, itemStyle: { color: palette.danger },
        data: fGHz.map((f, i) => [f, value(spec.chiPlusImag[i])]),
      }] : []),
    ],
  };
}

export function buildCircularDichroismAndFrcChartOption(
  spec: DrivenAndNonlinearSpectroscopySnapshot,
  kind: "dichroism" | "frc",
  palette: ResolvedChartThemePalette,
): EChartsOption {
  if (kind === "dichroism") {
    return {
      animation: false,
      backgroundColor: "transparent",
      tooltip: {
        trigger: "axis",
        backgroundColor: palette.tooltipBackground,
        borderColor: palette.borderControl,
        textStyle: { color: palette.textPrimary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      grid: { left: 56, right: 18, top: 22, bottom: 38 },
      xAxis: {
        type: "value",
        name: "Frequency f (GHz)",
        nameLocation: "middle",
        nameGap: 24,
        axisLine: { lineStyle: { color: palette.borderControl } },
        splitLine: { lineStyle: { color: palette.borderSubtle } },
        axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      yAxis: {
        type: "value",
        min: -1,
        max: 1,
        name: "Circular dichroism D_CD",
        nameLocation: "middle",
        nameGap: 40,
        axisLine: { lineStyle: { color: palette.borderControl } },
        splitLine: { lineStyle: { color: palette.borderSubtle } },
        axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      },
      series: [
        {
          name: "D_CD(f)",
          type: "line",
          showSymbol: false,
          lineStyle: { color: palette.series[4] ?? palette.accent, width: 2 },
          itemStyle: { color: palette.series[4] ?? palette.accent },
          data: spec.frequenciesHz.map((f, i) => [f * 1e-9,
            Number.isFinite(spec.circularDichroism[i]) ? spec.circularDichroism[i]! : "-"]),
        },
      ],
    };
  }

  return {
    animation: false,
    backgroundColor: "transparent",
    legend: { top: 0, textStyle: { color: palette.textSecondary, fontSize: 10 } },
    tooltip: {
      trigger: "item",
      backgroundColor: palette.tooltipBackground,
      borderColor: palette.borderControl,
      textStyle: { color: palette.textPrimary, fontFamily: palette.monoFontFamily, fontSize: 10 },
    },
    grid: { left: 56, right: 18, top: 34, bottom: 38 },
    xAxis: {
      type: "value",
      scale: true,
      name: "Frequency f (GHz)",
      nameLocation: "middle",
      nameGap: 24,
      axisLine: { lineStyle: { color: palette.borderControl } },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
      axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
    },
    yAxis: {
      type: "value",
      name: "Measured power p",
      nameLocation: "middle",
      nameGap: 40,
      axisLine: { lineStyle: { color: palette.borderControl } },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
      axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
    },
    series: [
      {
        name: "Driven-FRC stable",
        type: "line",
        connectNulls: false,
        showSymbol: true,
        symbolSize: 4,
        lineStyle: { color: palette.success, width: 2.2 },
        data: spec.frcFrequenciesHz.map((f, i) =>
          spec.frcStableMask[i] === true ? [f * 1e-9, spec.frcAmplitude[i] ?? "-"] : ["-", "-"],
        ),
      },
      {
        name: "Driven-FRC unstable",
        type: "line",
        connectNulls: false,
        showSymbol: true,
        symbolSize: 4,
        lineStyle: { color: palette.danger, width: 2, type: "dashed" },
        data: spec.frcFrequenciesHz.map((f, i) =>
          spec.frcStableMask[i] === false ? [f * 1e-9, spec.frcAmplitude[i] ?? "-"] : ["-", "-"],
        ),
      },
      {
        name: "Driven-FRC stability unresolved",
        type: "line",
        connectNulls: false,
        showSymbol: true,
        symbolSize: 4,
        lineStyle: { color: palette.textSecondary, width: 1.5, type: "dotted" },
        data: spec.frcFrequenciesHz.map((f, i) =>
          spec.frcStableMask[i] == null ? [f * 1e-9, spec.frcAmplitude[i] ?? "-"] : ["-", "-"]),
      },
      {
        name: "Slavin–Tiberkevich ω(p) = ω₀ + Np",
        type: "line",
        showSymbol: false,
        lineStyle: { color: palette.info, width: 1.5, type: "dotted" },
        data: spec.backboneFrequenciesHz.map((f, i) => [f * 1e-9, spec.backboneAmplitude[i] ?? "-"]),
      },
    ],
  };
}

/** Exports multi-track trajectories as canonical SI-unit CSV with explicit header units. */
export function exportTracksToCsv(tracks: readonly MagneticTextureTrackSeries[]): string {
  const header = [
    "track_id",
    "segment_id",
    "frame_id",
    "time_s",
    "x_m",
    "y_m",
    "unwrapped_x_m",
    "unwrapped_y_m",
    "vx_m_s",
    "vy_m_s",
    "q_local",
    "polarity",
    "radius_m",
    "energy_J",
    "quality_code",
  ].join(",");

  const rows: string[] = [header];
  const cell = (v: number | string | null | undefined) =>
    v === null || v === undefined ? "" : String(v);

  for (const track of tracks) {
    for (const pt of track.points) {
      rows.push(
        [
          track.trackId,
          pt.segmentId,
          pt.frameId,
          cell(pt.timeS),
          cell(pt.xM),
          cell(pt.yM),
          cell(pt.unwrappedXM),
          cell(pt.unwrappedYM),
          cell(pt.vxMS),
          cell(pt.vyMS),
          cell(pt.qLocal),
          cell(pt.polarity),
          cell(pt.radiusM),
          cell(pt.energyJ),
          pt.qualityCode,
        ].join(","),
      );
    }
  }
  return rows.join("\n");
}

/** Exports tracks, invariants, events, and execution provenance as self-describing JSON. */
export function exportTexturesDatasetToJson(input: {
  readonly sourceLabel: string;
  readonly invariants: TopologicalTextureInvariants;
  readonly tracks: readonly MagneticTextureTrackSeries[];
  readonly events: readonly TextureEventWireV2[];
  readonly provenance: TextureExecutionProvenanceV2;
}): string {
  return JSON.stringify(
    {
      schema: "fullmag.magnetic_textures.v1",
      source: input.sourceLabel,
      provenance: input.provenance,
      invariants: input.invariants,
      tracks: input.tracks,
      events: input.events,
    },
    null,
    2,
  );
}

/** Generates a reproducible canonical `fm.study(...)` + `fullmag.analysis` Python script (no browser required). */
export function buildMagneticTexturesPythonScript(input: {
  readonly sourceLabel: string;
  readonly classifier: MagneticTexturesClassifierConfig;
  readonly reportTheme: "publication_light" | "presentation_dark";
  readonly outputPptxFilename: string;
  readonly analysis?: {
    readonly operation: string;
    readonly parameters: Readonly<Record<string, unknown>>;
    readonly source: { readonly kind: string; readonly path?: string | null; readonly stage_id?: string | null; readonly dataset_id?: string | null };
    readonly referenceSource?: { readonly kind:string; readonly path?:string | null; readonly stage_id?:string | null; readonly dataset_id?:string | null } | null;
    readonly objectId: string | null;
    readonly support: Readonly<Record<string, unknown>> | null;
  } | null;
  readonly selectedModeIds?: readonly string[];
  readonly sections?: readonly PptxReportSectionIdV2[];
}): string {
  const analysis = input.analysis;
  const source = analysis?.source;
  const path = source?.kind === "artifact_path" ? source.path ?? null : null;
  const reference = analysis?.referenceSource;
  const referencePath = reference?.kind === "artifact_path" ? reference.path ?? null : null;
  const payload = {
    operation: analysis?.operation ?? "track", parameters: analysis?.parameters ?? {},
    stage_id: source?.stage_id ?? null, dataset_id: source?.dataset_id ?? null,
    object_id: analysis?.objectId ?? null, support: analysis?.support ?? null,
    reference_stage_id:reference?.stage_id ?? null, reference_dataset_id:reference?.dataset_id ?? null,
    phasor_convention: input.classifier.phasorConvention === "exp_minus_i_omega_t" ? "exp_minus_i_omega_t" : "exp_plus_i_omega_t",
  };
  const literal = (value: unknown) => "json.loads(" + JSON.stringify(JSON.stringify(value)) + ")";
  return [
    "# Reproduce the selected Fullmag magnetic-texture analysis from its original data.",
    "import argparse",
    "import json",
    "from pathlib import Path",
    "from fullmag.analysis.textures.worker import execute_texture_analysis_job",
    "from fullmag.analysis.textures.report_job import export_texture_report",
    "",
    "parser = argparse.ArgumentParser(description='Reproduce a measured magnetic-texture result')",
    "parser.add_argument('--source', " + (path ? "default=" + literal(path) : "required=True") + ", help='Original trajectory or simulation folder')",
    "parser.add_argument('--reference-source', default=" + literal(referencePath) + ", help='Original reference trajectory')",
    "parser.add_argument('--output-json', help='Optional path for the measured result')",
    "parser.add_argument('--pptx', nargs='?', const=" + literal(input.outputPptxFilename) + ", help='Export a verified report')",
    "parser.add_argument('--overwrite', action='store_true')",
    "args = parser.parse_args()",
    "request = " + literal(payload),
    "request['source_path'] = args.source",
    "request['reference_path'] = args.reference_source",
    "result = execute_texture_analysis_job(request)",
    "if args.output_json:",
    "    with Path(args.output_json).open('w' if args.overwrite else 'x', encoding='utf-8') as output:",
    "        json.dump(result, output, indent=2, allow_nan=False)",
    "if args.pptx:",
    "    if not result.get('is_complete', False):",
    "        raise ValueError('An incomplete result cannot be exported as a completed report')",
    "    manifest = dict(result.get('manifest') or {})",
    "    manifest.update(result_id=result['analysis_id'], summary=result.get('summary', {}),",
    "                    mode_classification=result.get('mode_classification'),",
    "                    completeness={'is_complete': result['is_complete'], 'gaps': result.get('gaps', [])})",
    "    receipt = export_texture_report({",
    "        'manifest': manifest, 'samples': result.get('samples', []),",
    "        'output_path': args.pptx, 'theme': " + literal(input.reportTheme) + ",",
    "        'overwrite': args.overwrite, 'include_sections': " + literal(input.sections ?? ALL_PPTX_SECTIONS.map(s => s.id)) + ",",
    "        'selected_mode_ids': " + literal(input.selectedModeIds ?? []) + ",",
    "    })",
    "    print(json.dumps(receipt, indent=2))",
    "else:",
    "    print(json.dumps({'analysis_id': result['analysis_id'], 'is_complete': result['is_complete'],",
    "                      'warnings': result.get('warnings', [])}, indent=2))",
    "",
  ].join("\n");
}

/** Triggers a standard cross-browser Blob file download without pulling in 3D/video encoders. */
export function triggerBrowserBlobDownload(blob: Blob, filename: string): void {
  if (typeof document === "undefined" || typeof URL === "undefined") return;
  if (typeof URL.createObjectURL !== "function") return;
  const objectUrl = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = objectUrl;
  link.download = filename;
  link.rel = "noopener";
  try {
    document.body.appendChild(link);
    link.click();
  } finally {
    link.remove();
    setTimeout(() => {
      if (typeof URL.revokeObjectURL === "function") URL.revokeObjectURL(objectUrl);
    }, 0);
  }
}
