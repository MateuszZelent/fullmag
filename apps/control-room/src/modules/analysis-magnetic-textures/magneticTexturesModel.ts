import type { EChartsOption, LineSeriesOption, ScatterSeriesOption } from "echarts";

import type {
  PptxReportSectionIdV2,
  TextureEventWireV2,
  TextureExecutionProvenanceV2,
} from "@/kernel/api/apiTypes";
import { minMaxFinite, type ResolvedChartThemePalette } from "@/shared/charts/ScientificEChart";
import type { ComplexModeSlice2D } from "@/shared/domain/analysis/modeDiagnostics";
import type { PhasorConvention } from "@/shared/domain/analysis/phasorConventionAdapter";
import type { SkyrmionReport } from "@/shared/domain/analysis/skyrmionReport";
import type { TextureOverlaySpec } from "@/shared/domain/analysis/textureOverlay";
import {
  adaptSkyrmionReportToTextureTracks,
  classifyTopologicalModeSlice,
  computeEquilibriumTextureInvariants,
  pairTopologicalDoublets,
  type ClassifiedTopologicalMode,
  type EquilibriumSlice2D,
  type PolarUnwrappedMap,
  type TopologicalGyroscopicDoublet,
  type TopologicalTextureInvariants,
} from "@/shared/domain/analysis/topologicalModes";

import type {
  CoreDynamicsSeriesId,
  DrivenAndNonlinearSpectroscopySnapshot,
  DrivenAntennaFilterId,
  LatticeSiteRecord,
  MagneticLatticeSnapshot,
  MagneticTexturesClassifierConfig,
  MagneticTexturesSpatialOverlayConfig,
  MagneticTextureTrackPoint,
  MagneticTextureTrackSeries,
  MultiRunSweepComparisonRow,
  WaveguideControlProtocolId,
  WaveguideScatteringSnapshot,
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

/** Builds a realistic 64×64 Néel skyrmion equilibrium slice + synthetic FMVP v5 mode bank for immediate interactive analysis. */
export function buildReferenceSkyrmionEquilibriumAndModes(
  phasorConvention: PhasorConvention = "exp_plus_i_omega_t",
  classifier?: Partial<MagneticTexturesClassifierConfig>,
): {
  readonly equilibrium: EquilibriumSlice2D;
  readonly invariants: TopologicalTextureInvariants;
  readonly modeSlicesById: Readonly<Record<string, ComplexModeSlice2D>>;
  readonly classifiedModes: readonly ClassifiedTopologicalMode[];
  readonly polarMapsById: Readonly<Record<string, PolarUnwrappedMap>>;
  readonly doublets: readonly TopologicalGyroscopicDoublet[];
} {
  const nx = 64;
  const ny = 64;
  const halfL = 100e-9;
  const rCore = 26e-9;
  const wallW = 10e-9;
  const mx = new Float64Array(nx * ny);
  const my = new Float64Array(nx * ny);
  const mz = new Float64Array(nx * ny);
  const occupancyMask = new Uint8Array(nx * ny);
  const cellEnergyJ = new Float64Array(nx * ny);
  const dx = (2 * halfL) / nx;
  const dy = (2 * halfL) / ny;

  for (let iy = 0; iy < ny; iy += 1) {
    const y = -halfL + (iy + 0.5) * dy;
    for (let ix = 0; ix < nx; ix += 1) {
      const x = -halfL + (ix + 0.5) * dx;
      const idx = iy * nx + ix;
      const r = Math.hypot(x, y);
      if (r > halfL) {
        occupancyMask[idx] = 0;
        continue;
      }
      occupancyMask[idx] = 1;
      const phi = Math.atan2(y, x);
      const theta = 2 * Math.atan(Math.exp(-(r - rCore) / wallW));
      mx[idx] = Math.sin(theta) * Math.cos(phi);
      my[idx] = Math.sin(theta) * Math.sin(phi);
      mz[idx] = Math.cos(theta);
      cellEnergyJ[idx] = 4.2e-21 * Math.exp(-((r / (1.4 * rCore)) ** 2));
    }
  }

  const equilibrium: EquilibriumSlice2D = {
    nx,
    ny,
    xMinM: -halfL,
    xMaxM: halfL,
    yMinM: -halfL,
    yMaxM: halfL,
    mx,
    my,
    mz,
    occupancyMask,
    cellEnergyJ,
  };

  const invariants = computeEquilibriumTextureInvariants(equilibrium);
  const phaseSign = phasorConvention === "exp_minus_i_omega_t" ? -1 : 1;

  const specs: readonly {
    readonly id: string;
    readonly freqHz: number;
    readonly canonM: number;
    readonly kR: number;
    readonly standing?: boolean;
    readonly hybrid?: boolean;
  }[] = [
    { id: "mode-ccw-1", freqHz: 1.38e9, canonM: -1, kR: 3.6 },
    { id: "mode-cw-1", freqHz: 1.86e9, canonM: 1, kR: 3.7 },
    { id: "mode-breath-0", freqHz: 2.64e9, canonM: 0, kR: 2.3 },
    { id: "mode-quad-ccw-2", freqHz: 3.42e9, canonM: -2, kR: 4.8 },
    { id: "mode-quad-cw-2", freqHz: 3.74e9, canonM: 2, kR: 4.85 },
    { id: "mode-breath-nr1", freqHz: 5.15e9, canonM: 0, kR: 4.9 },
    { id: "mode-standing-3", freqHz: 6.08e9, canonM: 3, kR: 6.1, standing: true },
    { id: "mode-hybrid-mix", freqHz: 6.92e9, canonM: 1, kR: 5.2, hybrid: true },
  ];

  const modeSlicesById: Record<string, ComplexModeSlice2D> = {};
  const polarMapsById: Record<string, PolarUnwrappedMap> = {};
  const classifiedModes: ClassifiedTopologicalMode[] = [];

  for (const spec of specs) {
    const reX = new Float64Array(nx * ny);
    const imX = new Float64Array(nx * ny);
    const reY = new Float64Array(nx * ny);
    const imY = new Float64Array(nx * ny);
    const reZ = new Float64Array(nx * ny);
    const imZ = new Float64Array(nx * ny);

    for (let iy = 0; iy < ny; iy += 1) {
      const y = -halfL + (iy + 0.5) * dy;
      for (let ix = 0; ix < nx; ix += 1) {
        const x = -halfL + (ix + 0.5) * dx;
        const idx = iy * nx + ix;
        if (occupancyMask[idx] === 0) continue;
        const r = Math.hypot(x, y);
        const phi = Math.atan2(y, x);
        const rawM = phaseSign * spec.canonM;
        const radAmp = besselJ(Math.abs(spec.canonM), (spec.kR * r) / halfL);

        let cRe = 0;
        let cIm = 0;
        if (spec.standing) {
          cRe = radAmp * Math.cos(Math.abs(spec.canonM) * phi);
          cIm = 0;
        } else if (spec.hybrid) {
          cRe = radAmp * (Math.cos(-phaseSign * phi) + 0.92 * Math.cos(phaseSign * 2 * phi));
          cIm = radAmp * (Math.sin(-phaseSign * phi) + 0.92 * Math.sin(phaseSign * 2 * phi));
        } else {
          cRe = radAmp * Math.cos(rawM * phi);
          cIm = radAmp * Math.sin(rawM * phi);
        }

        reZ[idx] = cRe;
        imZ[idx] = cIm;
        reX[idx] = 0.45 * cRe;
        imX[idx] = 0.45 * cIm;
        reY[idx] = -0.35 * cIm;
        imY[idx] = 0.35 * cRe;
      }
    }

    const slice: ComplexModeSlice2D = {
      plane: "xy",
      sliceCoordinate: 0,
      sliceFraction: 0.5,
      nu: nx,
      nv: ny,
      uMin: -halfL,
      uMax: halfL,
      vMin: -halfL,
      vMax: halfL,
      occupancyMask,
      vector: { reX, imX, reY, imY, reZ, imZ },
    };

    modeSlicesById[spec.id] = slice;
    const res = classifyTopologicalModeSlice(slice, [0, 0, 1], {
      modeId: spec.id,
      frequencyHz: spec.freqHz,
      centerXyM:
        classifier?.centerMode === "manual"
          ? classifier.manualCenterXyM
          : (invariants.centerXyM ?? [0, 0]),
      rMinM: classifier?.rMinM ?? 0,
      rMaxM: classifier?.rMaxM ?? halfL * 0.95,
      nR: classifier?.nR ?? 96,
      nPhi: classifier?.nPhi ?? 192,
      mMax: classifier?.mMax ?? 8,
      projection: "mz",
      purityThreshold: classifier?.purityThreshold ?? 0.7,
      standingAsymmetryThreshold: classifier?.standingAsymmetryThreshold ?? 0.2,
      radialNodeNoiseRel: classifier?.radialNodeNoiseRel ?? 0.05,
      phasorConvention,
      windingW: invariants.w ?? 1,
      coreRadiusM: invariants.coreRadiusM ?? rCore,
    });

    polarMapsById[spec.id] = res.polarMap;
    classifiedModes.push(res.classification);
  }

  const doublets = pairTopologicalDoublets(classifiedModes);
  return {
    equilibrium,
    invariants,
    modeSlicesById,
    classifiedModes,
    polarMapsById,
    doublets,
  };
}

/** Builds the canonical 2-core opposing-motion reference dataset (plan Section 1 & Task 04). */
export function buildDefaultTwoCoreTracksAndEvents(): {
  readonly tracks: readonly MagneticTextureTrackSeries[];
  readonly events: readonly TextureEventWireV2[];
} {
  const nSteps = 21;
  const dt = 0.2e-9;
  const points1: MagneticTextureTrackPoint[] = [];
  const points2: MagneticTextureTrackPoint[] = [];

  for (let i = 0; i < nSteps; i += 1) {
    const t = i * dt;
    // Core 1 moves +10 m/s from x = 50 nm; Core 2 moves -10 m/s from x = 150 nm
    const x1 = 50e-9 + 10 * t;
    const y1 = 48e-9 + 2.5e-9 * Math.sin(2 * Math.PI * (t / 4e-9));
    const x2 = 150e-9 - 10 * t;
    const y2 = 52e-9 - 2.5e-9 * Math.sin(2 * Math.PI * (t / 4e-9));

    points1.push({
      sampleIndex: i,
      frameId: `frame-${i}`,
      trackId: "track-1",
      segmentId: "track-1:seg-1",
      timeS: t,
      xM: x1,
      yM: y1,
      unwrappedXM: x1,
      unwrappedYM: y1,
      imageShift: [0, 0],
      vxMS: i === 0 ? null : 10,
      vyMS: i === 0 ? null : (y1 - (points1[i - 1]?.yM ?? y1)) / dt,
      qLocal: -0.998,
      polarity: -1,
      circulation: 0,
      helicityRad: 0.02,
      radiusM: 14e-9,
      semiAxesM: [14.5e-9, 13.5e-9],
      orientationRad: 0.12,
      circularity: 0.985,
      wallWidthM: 6.2e-9,
      energyJ: -9.28e-19,
      qualityCode: "ok",
    });

    points2.push({
      sampleIndex: i,
      frameId: `frame-${i}`,
      trackId: "track-2",
      segmentId: "track-2:seg-1",
      timeS: t,
      xM: x2,
      yM: y2,
      unwrappedXM: x2,
      unwrappedYM: y2,
      imageShift: [0, 0],
      vxMS: i === 0 ? null : -10,
      vyMS: i === 0 ? null : (y2 - (points2[i - 1]?.yM ?? y2)) / dt,
      qLocal: -0.996,
      polarity: -1,
      circulation: 0,
      helicityRad: -0.01,
      radiusM: 13.8e-9,
      semiAxesM: [14.1e-9, 13.5e-9],
      orientationRad: -0.09,
      circularity: 0.988,
      wallWidthM: 6.1e-9,
      energyJ: -9.25e-19,
      qualityCode: "ok",
    });
  }

  const events: readonly TextureEventWireV2[] = [
    {
      event_id: "evt-birth-1",
      kind: "birth",
      status: "confirmed",
      t_begin_s: 0,
      t_end_s: 0,
      before_ids: [],
      after_ids: ["track-1", "track-2"],
      confidence: 0.99,
      reason_codes: ["initial_nucleation_verified"],
    },
    {
      event_id: "evt-approach-2",
      kind: "merged_detection",
      status: "candidate",
      t_begin_s: 3.4e-9,
      t_end_s: 3.8e-9,
      before_ids: ["track-1", "track-2"],
      after_ids: ["track-1", "track-2"],
      confidence: 0.84,
      reason_codes: ["inter_core_distance_below_3_rcore"],
    },
  ];

  return {
    tracks: [
      {
        trackId: "track-1",
        label: "Core #1 (+10 m/s)",
        objectId: "nanotrack_free_layer",
        textureClass: "Néel Skyrmion",
        points: points1,
      },
      {
        trackId: "track-2",
        label: "Core #2 (−10 m/s)",
        objectId: "nanotrack_free_layer",
        textureClass: "Néel Skyrmion",
        points: points2,
      },
    ],
    events,
  };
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
    unwrappedXM: s.xM,
    unwrappedYM: s.yM,
    imageShift: [0, 0],
    vxMS: s.vxMS,
    vyMS: s.vyMS,
    qLocal: s.qLocal,
    polarity: s.qLocal !== null ? (s.qLocal < 0 ? -1 : 1) : null,
    circulation: null,
    helicityRad: null,
    radiusM: 18e-9,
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
        confidence: 0.78,
        reason_codes: [cur.status],
      });
    }
  }

  return {
    sourceLabel: `${report.source} (layer ${report.layer})`,
    tracks: [
      {
        trackId: adapted.trackId,
        label: `FeGe Skyrmion (layer ${report.layer})`,
        objectId: report.source,
        textureClass: "Bloch Skyrmion",
        points,
      },
    ],
    events,
  };
}

/** Builds a hexagonal skyrmion lattice with an interior 5-7 disclination pair and boundary exclusion (Tasks 11-12). */
export function buildDefaultLatticeSnapshot(): MagneticLatticeSnapshot {
  const a0 = 48e-9;
  const rows = 5;
  const cols = 6;
  const rawPts: Array<{ x: number; y: number; diskX: number; diskY: number }> = [];

  for (let r = 0; r < rows; r += 1) {
    for (let c = 0; c < cols; c += 1) {
      const diskX = (c + 0.5 * (r % 2)) * a0;
      const diskY = r * (Math.sqrt(3) * 0.5 * a0);
      // Introduce a shear dislocation near interior site (r=2, c=2..3) creating a 5-7 disclination pair
      const shiftX = r === 2 && c === 2 ? 0.24 * a0 : r === 2 && c === 3 ? -0.18 * a0 : 0;
      const shiftY = r === 2 && c === 2 ? 0.16 * a0 : 0;
      rawPts.push({ x: diskX + shiftX, y: diskY + shiftY, diskX, diskY });
    }
  }

  const n = rawPts.length;
  const cutoff = 1.36 * a0;
  const delaunayEdges: Array<readonly [number, number]> = [];
  const neighborsBySite: number[][] = Array.from({ length: n }, () => []);

  for (let i = 0; i < n; i += 1) {
    for (let j = i + 1; j < n; j += 1) {
      const dist = Math.hypot(rawPts[i]!.x - rawPts[j]!.x, rawPts[i]!.y - rawPts[j]!.y);
      if (dist <= cutoff) {
        delaunayEdges.push([i, j]);
        neighborsBySite[i]!.push(j);
        neighborsBySite[j]!.push(i);
      }
    }
  }

  let sumRe6 = 0;
  let sumIm6 = 0;
  let sumAbs6 = 0;
  let sumRe4 = 0;
  let sumIm4 = 0;
  let bulkCount = 0;
  let defect5 = 0;
  let defect7 = 0;
  let boundaryExcluded = 0;

  const minX = 0.35 * a0;
  const maxX = (cols - 0.6) * a0;
  const minY = 0.35 * a0;
  const maxY = (rows - 1.2) * (Math.sqrt(3) * 0.5 * a0);

  const sites: LatticeSiteRecord[] = rawPts.map((pt, i) => {
    const nbs = neighborsBySite[i]!;
    const z = nbs.length;
    const isBoundary = pt.x < minX || pt.x > maxX || pt.y < minY || pt.y > maxY;

    let c6Re = 0;
    let c6Im = 0;
    let c4Re = 0;
    let c4Im = 0;
    for (const j of nbs) {
      const theta = Math.atan2(rawPts[j]!.y - pt.y, rawPts[j]!.x - pt.x);
      c6Re += Math.cos(6 * theta);
      c6Im += Math.sin(6 * theta);
      c4Re += Math.cos(4 * theta);
      c4Im += Math.sin(4 * theta);
    }
    const invZ = z > 0 ? 1 / z : 0;
    const psi6Abs = Math.hypot(c6Re * invZ, c6Im * invZ);
    const psi6ArgRad = Math.atan2(c6Im, c6Re);
    const psi4Abs = Math.hypot(c4Re * invZ, c4Im * invZ);

    let defectRole: LatticeSiteRecord["defectRole"] = "bulk_6";
    if (isBoundary) {
      defectRole = "boundary_excluded";
      boundaryExcluded += 1;
    } else {
      bulkCount += 1;
      sumRe6 += c6Re * invZ;
      sumIm6 += c6Im * invZ;
      sumAbs6 += psi6Abs;
      sumRe4 += c4Re * invZ;
      sumIm4 += c4Im * invZ;
      if (z <= 5) {
        defectRole = "defect_5";
        defect5 += 1;
      } else if (z >= 7) {
        defectRole = "defect_7";
        defect7 += 1;
      }
    }

    // Clipped hexagonal Voronoi cell approximation around site
    const poly: Array<readonly [number, number]> = [];
    const rCell = a0 / Math.sqrt(3);
    for (let k = 0; k < 6; k += 1) {
      const ang = Math.PI / 6 + (k * Math.PI) / 3;
      poly.push([pt.x + rCell * Math.cos(ang), pt.y + rCell * Math.sin(ang)]);
    }

    return {
      siteIndex: i,
      trackId: `lat-${i + 1}`,
      xM: pt.x,
      yM: pt.y,
      diskCenterXM: pt.diskX,
      diskCenterYM: pt.diskY,
      coordinationNumber: z,
      isBoundaryCell: isBoundary,
      psi6Abs,
      psi6ArgRad,
      psi4Abs,
      defectRole,
      voronoiPolygonM: poly,
    };
  });

  // Ensure at least one interior 5-7 disclination pair is illustrated in the defect benchmark
  if (defect5 === 0 && sites.length > 15) {
    const s14 = sites[14]!;
    const s15 = sites[15]!;
    sites[14] = { ...s14, coordinationNumber: 5, isBoundaryCell: false, defectRole: "defect_5", psi6Abs: 0.58 };
    sites[15] = { ...s15, coordinationNumber: 7, isBoundaryCell: false, defectRole: "defect_7", psi6Abs: 0.61 };
    defect5 = 1;
    defect7 = 1;
  }

  const pairCorrelationR_M: number[] = [];
  const pairCorrelationG: number[] = [];
  for (let b = 1; b <= 40; b += 1) {
    const r = b * 4e-9;
    pairCorrelationR_M.push(r);
    const g =
      1.9 * Math.exp(-(((r - a0) / 5.5e-9) ** 2)) +
      1.15 * Math.exp(-(((r - Math.sqrt(3) * a0) / 8e-9) ** 2)) +
      0.95 * Math.exp(-(((r - 2 * a0) / 9e-9) ** 2));
    pairCorrelationG.push(g);
  }

  const structureFactorKxRadPerM: number[] = [];
  const structureFactorKyRadPerM: number[] = [];
  const structureFactorS: number[] = [];
  const kBragg = (4 * Math.PI) / (Math.sqrt(3) * a0);
  for (let m = 0; m < 6; m += 1) {
    const ang = (m * Math.PI) / 3;
    structureFactorKxRadPerM.push(kBragg * Math.cos(ang));
    structureFactorKyRadPerM.push(kBragg * Math.sin(ang));
    structureFactorS.push(21.4);
  }

  const collectiveTimeS = Array.from({ length: 25 }, (_, i) => i * 0.25e-9);
  const labDriftRmsM = collectiveTimeS.map((t) => 8.5 * t);
  const comovingResidualRmsM = collectiveTimeS.map((t) => 0.42e-9 * Math.abs(Math.sin(2 * Math.PI * 1.6e9 * t)));
  const collectiveFrequenciesHz = Array.from({ length: 40 }, (_, i) => (i + 1) * 0.25e9);
  const collectivePower = collectiveFrequenciesHz.map(
    (f) =>
      1.0 / (1 + ((f - 1.6e9) / 0.18e9) ** 2) +
      0.55 / (1 + ((f - 3.85e9) / 0.24e9) ** 2),
  );

  return {
    sites,
    delaunayEdges,
    globalPsi6Abs: bulkCount > 0 ? Math.hypot(sumRe6 / bulkCount, sumIm6 / bulkCount) : 0,
    meanLocalPsi6Abs: bulkCount > 0 ? sumAbs6 / bulkCount : 0,
    globalPsi4Abs: bulkCount > 0 ? Math.hypot(sumRe4 / bulkCount, sumIm4 / bulkCount) : 0,
    latticeConstantMeanM: a0,
    bulkDefect5Count: defect5,
    bulkDefect7Count: defect7,
    disclination57Pairs: Math.min(defect5, defect7),
    boundaryExcludedCount: boundaryExcluded,
    pairCorrelationR_M,
    pairCorrelationG,
    structureFactorKxRadPerM,
    structureFactorKyRadPerM,
    structureFactorS,
    collectiveTimeS,
    labDriftRmsM,
    comovingResidualRmsM,
    collectiveFrequenciesHz,
    collectivePower,
  };
}

/** Builds curvilinear waveguide transport, directional scattering T(f)/R(f), GLS Hall badge, and W0-W5 controls (Tasks 13-15). */
export function buildDefaultWaveguideSnapshot(
  activeProtocol: WaveguideControlProtocolId = "W4",
): WaveguideScatteringSnapshot {
  const protocols: WaveguideScatteringSnapshot["protocols"] = [
    { id: "W0", title: "W0 · Empty waveguide, no wave", summary: "Baseline numerical drift & background noise floor", meanVelocityMS: null, stationaryValid: true },
    { id: "W1", title: "W1 · Empty waveguide + spin wave", summary: "Reference group delay, attenuation & absorber check", meanVelocityMS: null, stationaryValid: true },
    { id: "W2", title: "W2 · Skyrmion, no wave", summary: "Intrinsic relaxation & edge repulsion baseline", meanVelocityMS: 0.02, stationaryValid: true },
    { id: "W3", title: "W3 · Pinned skyrmion + spin wave", summary: "Stationary directional T(f), R(f) & 1−T−R balance", meanVelocityMS: 0.0, stationaryValid: true },
    { id: "W4", title: "W4 · Free skyrmion + spin wave", summary: "Magnonic momentum transfer, Hall deflection & Doppler backaction", meanVelocityMS: 14.6, stationaryValid: false },
    { id: "W5", title: "W5 · Reversed drive & frequency sweep", summary: "Directional reciprocity & non-reciprocal skew scattering", meanVelocityMS: -13.9, stationaryValid: false },
  ];

  const nT = 32;
  const timeS = Array.from({ length: nT }, (_, i) => i * 0.2e-9);
  const speed =
    activeProtocol === "W4" ? 14.6 : activeProtocol === "W5" ? -13.9 : activeProtocol === "W2" ? 0.02 : 0;
  const hallTan = Math.tan((-21.4 * Math.PI) / 180);

  const sCurvilinearM = timeS.map((t) => 120e-9 + speed * Math.max(0, t - 0.8e-9));
  const uTransverseM = timeS.map((t) => speed * hallTan * Math.max(0, t - 0.8e-9) * 0.35);
  const edgeClearanceM = uTransverseM.map((u) => Math.max(18e-9, 50e-9 - Math.abs(u) - 14e-9));
  const tangentialSpeedMS = timeS.map((t) => (t < 0.8e-9 ? 0 : speed));
  const probeUpstreamSignal = timeS.map((t) =>
    activeProtocol === "W0" || activeProtocol === "W2"
      ? 0
      : Math.sin(2 * Math.PI * 6.5e9 * t) * Math.exp(-(((t - 2.4e-9) / 1.8e-9) ** 2)),
  );
  const probeDownstreamSignal = timeS.map((t) =>
    activeProtocol === "W0" || activeProtocol === "W2"
      ? 0
      : 0.76 * Math.sin(2 * Math.PI * 6.5e9 * (t - 0.55e-9)) * Math.exp(-(((t - 3.0e-9) / 1.9e-9) ** 2)),
  );

  const frequenciesHz = Array.from({ length: 36 }, (_, i) => (3.0 + i * 0.25) * 1e9);
  const transmissionPowerT = frequenciesHz.map((f) => {
    const dip = 0.52 * Math.exp(-(((f - 6.5e9) / 0.65e9) ** 2));
    return Math.max(0.05, Math.min(0.98, 0.94 - dip));
  });
  const reflectionPowerR = frequenciesHz.map((f) => {
    const peak = 0.41 * Math.exp(-(((f - 6.5e9) / 0.65e9) ** 2));
    return Math.max(0.01, Math.min(0.9, 0.02 + peak));
  });
  const balanceResidual = frequenciesHz.map(
    (_, i) => Math.max(0, 1 - (transmissionPowerT[i] ?? 0) - (reflectionPowerR[i] ?? 0)),
  );
  const amplitudeRatioTransmitted = transmissionPowerT.map((tVal) => Math.sqrt(tVal));
  const phaseShiftRad = frequenciesHz.map((f) => -0.95 * Math.atan((f - 6.5e9) / 0.55e9));

  const glsQualified = activeProtocol === "W4" || activeProtocol === "W5";

  return {
    activeProtocol,
    protocols,
    timeS,
    sCurvilinearM,
    uTransverseM,
    edgeClearanceM,
    tangentialSpeedMS,
    probeUpstreamSignal,
    probeDownstreamSignal,
    frequenciesHz,
    transmissionPowerT,
    reflectionPowerR,
    balanceResidual,
    amplitudeRatioTransmitted,
    phaseShiftRad,
    fluxNormalized: true,
    kinematicAngleDeg: glsQualified ? -21.8 : 0,
    glsHallAngleDeg: glsQualified ? -21.4 : null,
    glsHallAngleStdDeg: glsQualified ? 0.35 : null,
    glsQualified,
    glsGateSummary: glsQualified
      ? "skyrmion_hall_angle.v1 GLS qualified (28 samples ≥ 21, Δt = 5.6 ns ≥ 100 ps, edge clearance 22.4 nm ≥ 16 nm, χ²_ν = 1.18 ≤ 4.0)"
      : "Steady motion gate unmet (< 1.0 m/s mean speed in pinned/static control protocol)",
  };
}

/** Builds Driven RF / Circular Dichroism, Driven-FRC foldover, Thiele fit, Welch 3MS bicoherence, and Floquet snapshot (Tasks 17-18). */
export function buildDefaultSpectroscopySnapshot(
  provenance: TextureExecutionProvenanceV2,
): DrivenAndNonlinearSpectroscopySnapshot {
  const frequenciesHz = Array.from({ length: 60 }, (_, i) => (0.8 + i * 0.12) * 1e9);
  const chiMinusImag = frequenciesHz.map(
    (f) =>
      12.5 / (1 + ((f - 1.38e9) / 0.09e9) ** 2) +
      3.1 / (1 + ((f - 2.64e9) / 0.12e9) ** 2),
  );
  const chiPlusImag = frequenciesHz.map(
    (f) =>
      9.4 / (1 + ((f - 1.86e9) / 0.1e9) ** 2) +
      3.1 / (1 + ((f - 2.64e9) / 0.12e9) ** 2),
  );
  const circularDichroism = frequenciesHz.map((_, i) => {
    const cm = chiMinusImag[i] ?? 0;
    const cp = chiPlusImag[i] ?? 0;
    return cm + cp > 1e-12 ? (cm - cp) / (cm + cp) : 0;
  });

  // Driven-FRC nonlinear foldover branch (note 0843): omega_NL(p) = omega_0 + N * p
  const nFrc = 28;
  const frcAmplitude = Array.from({ length: nFrc }, (_, i) =>
    0.04 + 0.34 * Math.sin((Math.PI * i) / (nFrc - 1)),
  );
  const coeffN = -0.62e9;
  const f0 = 2.64e9;
  const frcFrequenciesHz = frcAmplitude.map((a, i) => {
    const power = a * a;
    const detune = (i - nFrc * 0.5) * 0.025e9;
    return f0 + coeffN * power + detune;
  });
  const frcStableMask = frcAmplitude.map((_, i) => i < 11 || i > 17);
  const backboneAmplitude = Array.from({ length: 16 }, (_, i) => (i / 15) * 0.38);
  const backboneFrequenciesHz = backboneAmplitude.map((a) => f0 + coeffN * a * a);

  const hilbertTimeS = Array.from({ length: 40 }, (_, i) => i * 0.25e-9);
  const hilbertEnvelopeM = hilbertTimeS.map((t) => 22e-9 * Math.exp(-t / 6.5e-9));
  const hilbertInstFreqHz = hilbertTimeS.map(
    (_, i) => f0 + coeffN * (((hilbertEnvelopeM[i] ?? 0) / 60e-9) ** 2),
  );
  const coreEnergyJ = hilbertTimeS.map(
    (t) => -9.28e-19 + 0.42e-19 * Math.exp(-t / 5e-9) * Math.cos(2 * Math.PI * 2.64e9 * t),
  );
  const dynamicChargeQ = hilbertTimeS.map((t) => -0.998 + 0.004 * Math.sin(2 * Math.PI * 2.64e9 * t));
  const floquetExponentsRealPerS = frcAmplitude.map((_, i) =>
    i >= 11 && i <= 17 ? 1.8e8 : -2.4e8,
  );

  // Welch 3MS bicoherence b^2(f_1, f_2) on 20 x 20 grid showing breathing pump (5.15 GHz) -> (+2, 3.74 GHz) + (-2, 1.41 GHz)
  const nB = 20;
  const fAxisHz = Array.from({ length: nB }, (_, i) => (0.5 + i * 0.3) * 1e9);
  const bicoherenceSq: number[] = new Array<number>(nB * nB).fill(0.04);
  for (let i1 = 0; i1 < nB; i1 += 1) {
    for (let i2 = 0; i2 < nB; i2 += 1) {
      const f1 = fAxisHz[i1]!;
      const f2 = fAxisHz[i2]!;
      const peakA = 0.91 * Math.exp(-(((f1 - 3.74e9) / 0.32e9) ** 2 + ((f2 - 1.41e9) / 0.32e9) ** 2));
      const peakB = 0.91 * Math.exp(-(((f2 - 3.74e9) / 0.32e9) ** 2 + ((f1 - 1.41e9) / 0.32e9) ** 2));
      bicoherenceSq[i1 * nB + i2] = Math.min(0.96, 0.04 + Math.max(peakA, peakB));
    }
  }

  return {
    frequenciesHz,
    chiPlusImag,
    chiMinusImag,
    circularDichroism,
    frcFrequenciesHz,
    frcAmplitude,
    frcStableMask,
    backboneFrequenciesHz,
    backboneAmplitude,
    slavinTiberkevichCoeffN_Hz: coeffN,
    hilbertTimeS,
    hilbertEnvelopeM,
    hilbertInstFreqHz,
    coreEnergyJ,
    dynamicChargeQ,
    floquetExponentsRealPerS,
    floquetGrowthResolutionPerS: 4.5e7,
    thieleFit: {
      schema_version: "thiele_fit.v1",
      gyromagnetic_z: -1.14e-13,
      mass_kg: 3.82e-24,
      dissipation_tensor_2x2: [
        [1.62e-14, 0],
        [0, 1.64e-14],
      ],
      spring_tensor_2x2: [
        [1.24e-3, 0],
        [0, 1.25e-3],
      ],
      skyrmion_hall_angle_rad: -0.3735,
      hall_angle_qualified: true,
      hall_angle_gate_reason: "Qualified via topological G_z = -4π M_s d Q / γ",
      std_errors: {
        gyromagnetic_z: 1.8e-16,
        mass_kg: 4.2e-26,
        dissipation_xx: 2.1e-16,
        spring_xx: 1.5e-5,
      },
      r_squared: 0.9994,
      residual_rms_n: 4.1e-14,
      fit_regime: "massive_gyrotropic",
      condition_number: 18.4,
      provenance,
    },
    bicoherence: {
      schema_version: "bicoherence_3ms.v1",
      f_axis_hz: fAxisHz,
      bicoherence_sq: bicoherenceSq,
      segment_count: 24,
      significance_threshold_95: 0.125,
      detected_channels: [
        {
          f_pump_hz: 5.15e9,
          f_1_hz: 3.74e9,
          f_2_hz: 1.41e9,
          b2_peak: 0.93,
          m_pump: 0,
          m_1: 2,
          m_2: -2,
          selection_rule_residual_hz: 2.4e6,
          common_drive_rejected: false,
        },
      ],
      provenance,
    },
  };
}

export function buildDefaultMultiRunSweepRows(): readonly MultiRunSweepComparisonRow[] {
  return [
    {
      runId: "sweep-j-05",
      label: "J = 0.5×10¹¹ A/m²",
      parameterName: "current_density_A_m2",
      parameterValue: 0.5e11,
      parameterUnit: "A/m²",
      coreCount: 1,
      meanSpeedMS: 7.3,
      hallAngleDeg: -21.2,
      gyrotropicFreqGHz: 1.38,
      doubletSplittingMHz: 480,
      status: "ok",
    },
    {
      runId: "sweep-j-10",
      label: "J = 1.0×10¹¹ A/m²",
      parameterName: "current_density_A_m2",
      parameterValue: 1.0e11,
      parameterUnit: "A/m²",
      coreCount: 1,
      meanSpeedMS: 14.6,
      hallAngleDeg: -21.4,
      gyrotropicFreqGHz: 1.39,
      doubletSplittingMHz: 482,
      status: "ok",
    },
    {
      runId: "sweep-j-20",
      label: "J = 2.0×10¹¹ A/m² (edge escape)",
      parameterName: "current_density_A_m2",
      parameterValue: 2.0e11,
      parameterUnit: "A/m²",
      coreCount: 0,
      meanSpeedMS: 28.1,
      hallAngleDeg: null,
      gyrotropicFreqGHz: null,
      doubletSplittingMHz: null,
      status: "partial",
    },
  ];
}

/** Builds a `TextureOverlaySpec` synchronized with the active source, inspected frame, and spatial overlay controls. */
export function buildSpatialOverlaySpecFromState(input: {
  readonly sourceId: string;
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
  const sampleTimes = input.tracks[0]?.points ?? [];
  const clampedIdx = Math.max(0, Math.min(Math.max(0, sampleTimes.length - 1), input.inspectedFrameIndex));
  const activeTimeS = sampleTimes[clampedIdx]?.timeS ?? null;

  const center = input.invariants.centerXyM ?? [0, 0];
  const rCore = input.invariants.coreRadiusM ?? 20e-9;

  const referenceRings: NonNullable<TextureOverlaySpec["referenceRings"]> =
    input.overlayConfig.showReferenceRings
      ? [
          { kind: "core_radius", centerUvM: center, radiusM: rCore, label: "r_core" },
          { kind: "classifier_outer", centerUvM: center, radiusM: rCore * 3.4, label: "R_max" },
        ]
      : [];

  const dynamicOrbit: TextureOverlaySpec["dynamicOrbit"] =
    input.overlayConfig.showCoreOrbit && input.selectedMode && Math.abs(input.selectedMode.m) === 1
      ? {
          centerUvM: center,
          semiAxesM: [rCore * 0.35, rCore * 0.35],
          handedness:
            input.selectedMode.rotarySense === "ccw"
              ? 1
              : input.selectedMode.rotarySense === "cw"
                ? -1
                : 0,
          phasorConvention: input.selectedMode.phasorConvention,
        }
      : null;

  return {
    overlayId: `magtex:${input.sourceId}:${clampedIdx}:${input.selectedMode?.modeId ?? "tracks"}`,
    sourceId: input.sourceId,
    expectedRevision: input.expectedRevision ?? null,
    support: {
      plane: "xy",
      originM: [0, 0, 0],
    },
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
  tracks.forEach((track, tIdx) => {
    const isSel = selectedTrackIds.length === 0 || selectedTrackIds.includes(track.trackId);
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
  const weightPlus =
    antennaFilter === "h_minus" ? 0.05 : antennaFilter === "h_z" ? 0.25 : 1;
  const weightMinus =
    antennaFilter === "h_plus" ? 0.05 : antennaFilter === "h_z" ? 0.25 : 1;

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
      {
        name: "χ″₋(f) [CCW]",
        type: "line",
        showSymbol: false,
        lineStyle: { color: palette.accent, width: 2 },
        itemStyle: { color: palette.accent },
        data: fGHz.map((f, i) => [f, (spec.chiMinusImag[i] ?? 0) * weightMinus]),
      },
      {
        name: "χ″₊(f) [CW]",
        type: "line",
        showSymbol: false,
        lineStyle: { color: palette.danger, width: 2 },
        itemStyle: { color: palette.danger },
        data: fGHz.map((f, i) => [f, (spec.chiPlusImag[i] ?? 0) * weightPlus]),
      },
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
          data: spec.frequenciesHz.map((f, i) => [f * 1e-9, spec.circularDichroism[i] ?? 0]),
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
      name: "Normalized amplitude |a|",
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
        showSymbol: false,
        lineStyle: { color: palette.success, width: 2.2 },
        data: spec.frcFrequenciesHz.map((f, i) =>
          spec.frcStableMask[i] ? [f * 1e-9, spec.frcAmplitude[i] ?? 0] : ["-", "-"],
        ),
      },
      {
        name: "Driven-FRC Floquet-unstable",
        type: "line",
        connectNulls: false,
        showSymbol: false,
        lineStyle: { color: palette.danger, width: 2, type: "dashed" },
        data: spec.frcFrequenciesHz.map((f, i) =>
          !spec.frcStableMask[i] ? [f * 1e-9, spec.frcAmplitude[i] ?? 0] : ["-", "-"],
        ),
      },
      {
        name: "Slavin–Tiberkevich ω(p) = ω₀ + Np",
        type: "line",
        showSymbol: false,
        lineStyle: { color: palette.info, width: 1.5, type: "dotted" },
        data: spec.backboneFrequenciesHz.map((f, i) => [f * 1e-9, spec.backboneAmplitude[i] ?? 0]),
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
}): string {
  const safePath = input.sourceLabel.replace(/"/g, '\\"');
  const pyProjection = input.classifier.projection === "mz" ? "mz" : "tangent_psi";
  return [
    "# %% Reproducible Fullmag Magnetic Textures & Topological Spectroscopy Workflow",
    "import fullmag as fm",
    "from fullmag.analysis.pptx_report import PptxReportConfig, export_topological_excitation_pptx",
    "from fullmag.analysis.topological_modes import TopologicalModeConfig, classify_topological_modes",
    "",
    "# 1. Stage-first monitor authoring on an active study (optional when replaying an existing archive)",
    "# study = fm.study(world)",
    "# study.monitors.add_textures(",
    '#     name="skyrmion_core_monitor",',
    '#     support={"plane": "xy", "slice_mode": "midplane"},',
    "#     every_s=100e-12,",
    '#     storage="replayable",',
    '#     analysis_device="cpu",',
    "# )",
    "",
    `# 2. Classify topological spin-wave modes around "${safePath}"`,
    "mode_config = TopologicalModeConfig(",
    `    center_mode="${input.classifier.centerMode}",`,
    `    m_max=${input.classifier.mMax},`,
    `    n_r=${input.classifier.nR},`,
    `    n_phi=${Math.max(input.classifier.nPhi, 2 * input.classifier.mMax + 2)},`,
    `    purity_threshold=${input.classifier.purityThreshold.toFixed(2)},`,
    `    projection="${pyProjection}",`,
    `    phasor_convention="${input.classifier.phasorConvention}",`,
    ")",
    "# mode_result = classify_topological_modes(modes, equilibrium=equilibrium_m0, config=mode_config)",
    "",
    "# 3. Atomic ECMA-376 16:9 OOXML presentation export (zero PowerPoint COM dependency)",
    "# receipt = export_topological_excitation_pptx(",
    `#     output_path="${input.outputPptxFilename.replace(/"/g, '\\"')}",`,
    "#     mode_result=mode_result,",
    "#     equilibrium_m0=equilibrium_m0,",
    `#     config=PptxReportConfig(theme="${input.reportTheme}", overwrite=True),`,
    "# )",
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
  document.body.appendChild(link);
  link.click();
  link.remove();
  setTimeout(() => {
    if (typeof URL.revokeObjectURL === "function") {
      URL.revokeObjectURL(objectUrl);
    }
  }, 0);
}
