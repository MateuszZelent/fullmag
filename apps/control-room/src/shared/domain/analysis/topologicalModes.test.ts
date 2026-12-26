import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

import type { ComplexModeSlice2D } from "./modeDiagnostics";
import { parseSkyrmionReport } from "./skyrmionReport";
import {
  adaptSkyrmionReportToTextureTracks,
  buildContinuousSphericalTangentBasis,
  classifyTopologicalModeSlice,
  computeEquilibriumTextureInvariants,
  evaluatePolarCanvasScalarGrid,
  pairTopologicalDoublets,
  type EquilibriumSlice2D,
} from "./topologicalModes";

/** Simple first-kind integer Bessel J_n(x) series for synthetic nanodisk eigenmode verification. */
function besselJ(nOrder: number, x: number): number {
  const n = Math.abs(Math.trunc(nOrder));
  const sign = nOrder < 0 && n % 2 === 1 ? -1 : 1;
  let term = Math.pow(0.5 * x, n);
  for (let k = 2; k <= n; k += 1) term /= k;
  let sum = term;
  for (let k = 1; k <= 28; k += 1) {
    term *= (-0.25 * x * x) / (k * (n + k));
    sum += term;
    if (Math.abs(term) < 1e-16 * Math.abs(sum)) break;
  }
  return sign * sum;
}

function buildSyntheticDiskSlice(options: {
  readonly nu?: number;
  readonly nv?: number;
  readonly radiusM?: number;
  readonly evaluate: (
    rM: number,
    phiRad: number,
  ) => {
    readonly reX: number;
    readonly imX: number;
    readonly reY?: number;
    readonly imY?: number;
    readonly reZ?: number;
    readonly imZ?: number;
  };
}): ComplexModeSlice2D {
  const nu = options.nu ?? 96;
  const nv = options.nv ?? 96;
  const R = options.radiusM ?? 100e-9;
  const uMin = -R;
  const uMax = R;
  const vMin = -R;
  const vMax = R;
  const du = (uMax - uMin) / nu;
  const dv = (vMax - vMin) / nv;

  const count = nu * nv;
  const occupancyMask = new Uint8Array(count);
  const reX = new Float64Array(count);
  const imX = new Float64Array(count);
  const reY = new Float64Array(count);
  const imY = new Float64Array(count);
  const reZ = new Float64Array(count);
  const imZ = new Float64Array(count);

  for (let iv = 0; iv < nv; iv += 1) {
    const y = vMin + (iv + 0.5) * dv;
    for (let iu = 0; iu < nu; iu += 1) {
      const x = uMin + (iu + 0.5) * du;
      const idx = iv * nu + iu;
      const r = Math.hypot(x, y);
      if (r > R) {
        occupancyMask[idx] = 0;
        continue;
      }
      occupancyMask[idx] = 1;
      const phi = Math.atan2(y, x);
      const val = options.evaluate(r, phi);
      reX[idx] = val.reX;
      imX[idx] = val.imX;
      reY[idx] = val.reY ?? 0;
      imY[idx] = val.imY ?? 0;
      reZ[idx] = val.reZ ?? 0;
      imZ[idx] = val.imZ ?? 0;
    }
  }

  return {
    plane: "xy",
    sliceCoordinate: 0,
    sliceFraction: 0.5,
    nu,
    nv,
    uMin,
    uMax,
    vMin,
    vMax,
    occupancyMask,
    vector: { reX, imX, reY, imY, reZ, imZ },
  };
}

function buildSkyrmionEquilibriumSlice(options: {
  readonly nx?: number;
  readonly ny?: number;
  readonly halfSizeM?: number;
  readonly rCoreM?: number;
  readonly helicityRad?: number;
  readonly windingW?: number;
  readonly corePolarity?: 1 | -1;
}): EquilibriumSlice2D {
  const nx = options.nx ?? 80;
  const ny = options.ny ?? 80;
  const L = options.halfSizeM ?? 100e-9;
  const r0 = options.rCoreM ?? 28e-9;
  const dw = 10e-9;
  const gamma = options.helicityRad ?? 0;
  const w = options.windingW ?? 1;
  const p = options.corePolarity ?? -1;

  const mx = new Float64Array(nx * ny);
  const my = new Float64Array(nx * ny);
  const mz = new Float64Array(nx * ny);
  const dx = (2 * L) / nx;
  const dy = (2 * L) / ny;

  for (let iy = 0; iy < ny; iy += 1) {
    const y = -L + (iy + 0.5) * dy;
    for (let ix = 0; ix < nx; ix += 1) {
      const x = -L + (ix + 0.5) * dx;
      const r = Math.hypot(x, y);
      const phi = Math.atan2(y, x);
      // Smooth skyrmion profile: theta(0) = pi (for p = -1), theta(infty) = 0 (background +z)
      const baseTheta = 2 * Math.atan(Math.exp(-(r - r0) / dw));
      const theta = p < 0 ? baseTheta : Math.PI - baseTheta;
      const psi = w * phi + gamma;
      const idx = iy * nx + ix;
      mx[idx] = Math.sin(theta) * Math.cos(psi);
      my[idx] = Math.sin(theta) * Math.sin(psi);
      mz[idx] = Math.cos(theta);
    }
  }

  return {
    nx,
    ny,
    xMinM: -L,
    xMaxM: L,
    yMinM: -L,
    yMaxM: L,
    mx,
    my,
    mz,
  };
}

describe("topologicalModes pure spectroscopy and invariant engine", () => {
  it("classifies pure Bessel radial/azimuthal modes with purity > 0.99 and exact radial node counts n_r", () => {
    const R = 100e-9;
    // J_1 zeroes: ~3.8317, ~7.0156, ~10.1735. Choosing k*R = 8.6 puts 2 interior zeroes (3.8317, 7.0156 -> n_r = 2)!
    // Wait: at r=0, J_1(0)=0 is at the boundary r=0 (guarded from interior nodes); interior zeroes are at r/R = 3.8317/8.6 = 0.4455 and 7.0156/8.6 = 0.8158!
    const kR = 8.6;
    const ccwSlice = buildSyntheticDiskSlice({
      nu: 120,
      nv: 120,
      radiusM: R,
      evaluate: (r, phi) => {
        // In exp(+i*omega*t), m = -1 (< 0) corresponds to CCW rotation: exp(-i * phi)
        const amp = besselJ(1, (kR * r) / R);
        return {
          reX: amp * Math.cos(-phi),
          imX: amp * Math.sin(-phi),
        };
      },
    });

    const { classification } = classifyTopologicalModeSlice(ccwSlice, [0, 0, 1], {
      modeId: "bessel-nr2-m-1",
      frequencyHz: 4.25e9,
      phasorConvention: "exp_plus_i_omega_t",
      rMinM: 0,
      rMaxM: R * 0.96,
      nR: 128,
      nPhi: 256,
      mMax: 8,
      windingW: 1,
    });

    expect(classification.classificationStatus).toBe("classified");
    expect(classification.purity).toBeGreaterThan(0.99);
    expect(classification.m).toBe(-1);
    expect(classification.rotarySense).toBe("ccw");
    expect(classification.rotaryAsymmetry).toBeGreaterThan(0.99);
    expect(classification.nR).toBe(2);
    expect(classification.radialNodesM).toHaveLength(2);
    expect(classification.mLabPlus).toBe(0);
    expect(classification.mLabMinus).toBe(-2);

    // Breathing mode m = 0 with 1 interior radial node (J_0 zero ~ 2.4048, choose kR = 4.2 -> zero at r/R = 0.572)
    const breathingSlice = buildSyntheticDiskSlice({
      nu: 110,
      nv: 110,
      radiusM: R,
      evaluate: (r) => ({
        reX: 0,
        imX: 0,
        reZ: besselJ(0, (4.2 * r) / R),
        imZ: 0,
      }),
    });

    const breathing = classifyTopologicalModeSlice(breathingSlice, [0, 0, 1], {
      projection: "mz",
      rMaxM: R * 0.96,
      phasorConvention: "exp_plus_i_omega_t",
    }).classification;

    expect(breathing.classificationStatus).toBe("classified");
    expect(breathing.m).toBe(0);
    expect(breathing.rotarySense).toBe("radial");
    expect(breathing.purity).toBeGreaterThan(0.99);
    expect(breathing.nR).toBe(1);
    expect(breathing.rfCoupling.etaZ).toBeGreaterThan(0.02);
    expect(breathing.rfCoupling.etaX).toBe(0);
  });

  it("conjugates rotary sense cleanly across PhasorConvention without double-inversion", () => {
    const R = 100e-9;
    // Spatial phasor exp(+i * 2 * phi):
    //   - Under exp(+i*omega*t): Re[exp(+i(omega*t + 2*phi))] = cos(omega*t + 2*phi) -> CW (m = +2 > 0, A_rot = -1)
    //   - Under exp(-i*omega*t): Re[exp(+i*2*phi)*exp(-i*omega*t)] = cos(2*phi - omega*t) = cos(omega*t - 2*phi) -> CCW (canonical m = -2 < 0, A_rot = +1)
    const spatialPlus2Slice = buildSyntheticDiskSlice({
      nu: 100,
      nv: 100,
      radiusM: R,
      evaluate: (r, phi) => {
        const amp = besselJ(2, (3.2 * r) / R);
        return {
          reX: amp * Math.cos(2 * phi),
          imX: amp * Math.sin(2 * phi),
        };
      },
    });

    const underPlus = classifyTopologicalModeSlice(spatialPlus2Slice, [0, 0, 1], {
      phasorConvention: "exp_plus_i_omega_t",
      rMaxM: R * 0.95,
    }).classification;
    expect(underPlus.m).toBe(2);
    expect(underPlus.rotarySense).toBe("cw");
    expect(underPlus.rotaryAsymmetry).toBeLessThan(-0.99);

    const underMinus = classifyTopologicalModeSlice(spatialPlus2Slice, [0, 0, 1], {
      phasorConvention: "exp_minus_i_omega_t",
      rMaxM: R * 0.95,
    }).classification;
    expect(underMinus.m).toBe(-2);
    expect(underMinus.rotarySense).toBe("ccw");
    expect(underMinus.rotaryAsymmetry).toBeGreaterThan(0.99);
  });

  it("identifies coherent standing waves (|A_rot| < 0.05) and rejects equal m=1,2 mixtures as hybrid_unclassified", () => {
    const R = 100e-9;
    const standingSlice = buildSyntheticDiskSlice({
      nu: 100,
      nv: 100,
      radiusM: R,
      evaluate: (r, phi) => {
        const amp = besselJ(2, (3.1 * r) / R) * Math.cos(2 * phi);
        return { reX: amp, imX: 0 };
      },
    });

    const standing = classifyTopologicalModeSlice(standingSlice, [0, 0, 1], {
      phasorConvention: "exp_plus_i_omega_t",
      rMaxM: R * 0.95,
    }).classification;

    expect(standing.classificationStatus).toBe("classified");
    expect(standing.rotarySense).toBe("standing");
    expect(Math.abs(standing.rotaryAsymmetry)).toBeLessThan(0.05);
    expect(standing.purity).toBeGreaterThan(0.98);
    expect(standing.m).toBe(2);

    // Equal-power mixture of m = -1 and m = -2 -> each has weight ~0.50 < purityThreshold (0.70)
    const hybridSlice = buildSyntheticDiskSlice({
      nu: 100,
      nv: 100,
      radiusM: R,
      evaluate: (r, phi) => {
        const radial = Math.sin((Math.PI * r) / R);
        return {
          reX: radial * (Math.cos(-phi) + Math.cos(-2 * phi)),
          imX: radial * (Math.sin(-phi) + Math.sin(-2 * phi)),
        };
      },
    });

    const hybrid = classifyTopologicalModeSlice(hybridSlice, [0, 0, 1], {
      phasorConvention: "exp_plus_i_omega_t",
      rMaxM: R * 0.95,
      purityThreshold: 0.7,
    }).classification;

    expect(hybrid.classificationStatus).toBe("hybrid_unclassified");
    expect(hybrid.rotarySense).toBe("hybrid");
    expect(hybrid.purity).toBeLessThan(0.7);
    expect(hybrid.topHarmonics.length).toBeGreaterThanOrEqual(3);
  });

  it("extracts Néel and Bloch skyrmion equilibrium invariants and masks pole singularities cleanly", () => {
    const neelSlice = buildSkyrmionEquilibriumSlice({
      helicityRad: 0,
      corePolarity: -1,
      windingW: 1,
    });
    const neelInv = computeEquilibriumTextureInvariants(neelSlice);
    expect(neelInv.q).not.toBeNull();
    expect(neelInv.q!).toBeCloseTo(-1, 1);
    expect(neelInv.trust).toBe("qualified");
    expect(neelInv.p).toBe(-1);
    expect(neelInv.w).toBe(1);
    expect(Math.abs(neelInv.helicityRad ?? 99)).toBeLessThan(0.15);
    expect(neelInv.textureClass).toBe("Néel Skyrmion");

    const blochSlice = buildSkyrmionEquilibriumSlice({
      helicityRad: Math.PI / 2,
      corePolarity: -1,
      windingW: 1,
    });
    const blochInv = computeEquilibriumTextureInvariants(blochSlice);
    expect(blochInv.q!).toBeCloseTo(-1, 1);
    expect(blochInv.c).toBe(1);
    expect(blochInv.textureClass).toBe("Bloch Skyrmion");

    // Verify continuous pole basis at exact north and south poles has zero NaNs and unit orthonormality
    for (const pole of [
      [0, 0, 1],
      [0, 0, -1],
      [1e-8, -1e-8, -1],
    ] as const) {
      const b = buildContinuousSphericalTangentBasis(pole, 1e-4);
      expect(b.poleContinued).toBe(true);
      const dot12 = b.e1[0] * b.e2[0] + b.e1[1] * b.e2[1] + b.e1[2] * b.e2[2];
      expect(Math.abs(dot12)).toBeLessThan(1e-12);
      expect(Math.hypot(...b.e1)).toBeCloseTo(1, 12);
      expect(Math.hypot(...b.e2)).toBeCloseTo(1, 12);
    }

    // Evaluate polar Canvas2D representations without NaNs inside occupied disk
    const modeOnSkyrmion = buildSyntheticDiskSlice({
      nu: 80,
      nv: 80,
      radiusM: 100e-9,
      evaluate: (r, phi) => {
        const eq = buildContinuousSphericalTangentBasis([
          Math.sin(2 * Math.atan(Math.exp(-(r - 28e-9) / 10e-9))) * Math.cos(phi),
          Math.sin(2 * Math.atan(Math.exp(-(r - 28e-9) / 10e-9))) * Math.sin(phi),
          Math.cos(2 * Math.atan(Math.exp(-(r - 28e-9) / 10e-9))),
        ]);
        const env = Math.exp(-(((r - 28e-9) / 14e-9) ** 2));
        return {
          reX: env * eq.e1[0] * Math.cos(-phi),
          imX: env * eq.e1[0] * Math.sin(-phi),
          reY: env * eq.e1[1] * Math.cos(-phi),
          imY: env * eq.e1[1] * Math.sin(-phi),
          reZ: env * eq.e1[2] * Math.cos(-phi),
          imZ: env * eq.e1[2] * Math.sin(-phi),
        };
      },
    });

    const skyrmionModeRes = classifyTopologicalModeSlice(modeOnSkyrmion, neelSlice, {
      centerXyM: [0, 0],
      rMaxM: 90e-9,
      windingW: neelInv.w,
    });
    expect(skyrmionModeRes.classification.m).toBe(-1);
    expect(skyrmionModeRes.classification.mLabPlus).toBe(0);
    expect(skyrmionModeRes.classification.mLabMinus).toBe(-2);

    const phasorGrid = evaluatePolarCanvasScalarGrid(
      skyrmionModeRes.polarMap,
      "phasor",
      Math.PI / 3,
      "exp_plus_i_omega_t",
    );
    expect(phasorGrid.recommendedColormap).toBe("rdbu");
    expect(Number.isFinite(phasorGrid.min)).toBe(true);
    expect(Number.isFinite(phasorGrid.max)).toBe(true);
  });

  it("pairs gyroscopic doublets and losslessly adapts fig3_5.skyrmion.json (151 samples, layer 15)", () => {
    const doublets = pairTopologicalDoublets([
      {
        modeId: "m-ccw",
        frequencyHz: 1.42e9,
        nR: 0,
        m: -1,
        nZ: null,
        classificationStatus: "classified",
      },
      {
        modeId: "m-cw",
        frequencyHz: 1.78e9,
        nR: 0,
        m: 1,
        nZ: null,
        classificationStatus: "classified",
      },
      {
        modeId: "m-hybrid",
        frequencyHz: 2.1e9,
        nR: 0,
        m: 2,
        nZ: null,
        classificationStatus: "hybrid_unclassified",
      },
    ]);

    expect(doublets).toHaveLength(1);
    expect(doublets[0]).toMatchObject({
      nR: 0,
      absM: 1,
      modePlusId: "m-cw",
      modeMinusId: "m-ccw",
    });
    expect(doublets[0]!.splittingHz).toBeCloseTo(0.36e9, 3);

    const fegePath = resolve(
      import.meta.dirname,
      "../../../../../../public_docs/site/_static/tutorials/skyrmion-fege/fig3_5.skyrmion.json",
    );
    const report = parseSkyrmionReport(readFileSync(fegePath, "utf8"));
    const adapted = adaptSkyrmionReportToTextureTracks(report);

    expect(adapted.legacySchema).toBe("fullmag.skyrmion.v1");
    expect(adapted.layerIndex).toBe(15);
    expect(adapted.samples).toHaveLength(151);
    expect(adapted.hasSavedFieldFrames).toBe(false);
    // Sample 0 has null velocity preserved as null (never 0)
    expect(adapted.samples[0]!.vxMS).toBeNull();
    expect(adapted.samples[0]!.vyMS).toBeNull();

    // Plan Task 08 regression checkpoints: t = 5 ns -> x ~= 463.7005 nm, t = 15 ns -> x ~= 431.7653 nm
    const sample5ns = adapted.samples.find((s) => Math.abs(s.timeS - 5e-9) < 0.05e-9);
    const sample15ns = adapted.samples.find((s) => Math.abs(s.timeS - 15e-9) < 0.05e-9);
    expect(sample5ns).toBeDefined();
    expect(sample15ns).toBeDefined();
    expect((sample5ns!.xM ?? 0) * 1e9).toBeCloseTo(463.7005, 2);
    expect((sample15ns!.xM ?? 0) * 1e9).toBeCloseTo(431.7653, 2);
  });
});
